//! Writing things to disk: single files and whole collections.
use crate::audio;
use crate::cache::{Cache, Kind};
use crate::core::{guess_ext, idx};
use crate::model::hsl_to_rgb;
use crate::raster::Scene;
use crate::source::write_file;
use anyhow::{Result, anyhow, bail};
use rayon::prelude::*;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sound {
    Ogg,
    Flac,
    Wav,
}
impl Sound {
    pub const ALL: [Sound; 3] = [Sound::Ogg, Sound::Flac, Sound::Wav];
    pub fn ext(self) -> &'static str {
        match self {
            Sound::Ogg => "ogg",
            Sound::Flac => "flac",
            Sound::Wav => "wav",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Sound::Ogg => "OGG (small, plays everywhere)",
            Sound::Flac => "FLAC (exact, about three times larger)",
            Sound::Wav => "WAV (exact, uncompressed)",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum What {
    Json(Kind),
    Csv(Kind),
    Sprites,
    Textures,
    Models,
    Sounds(Sound),
    Music(Sound),
    /// Unpacked files as they are, archives split into their entries.
    Raw(u8),
}

#[derive(Default)]
pub struct Progress {
    pub done: AtomicUsize,
    pub total: AtomicUsize,
    pub missing: AtomicUsize,
    pub cancel: AtomicBool,
    pub finished: AtomicBool,
    pub errors: Mutex<Vec<String>>,
    pub result: Mutex<Option<Result<PathBuf>>>,
}

/// Makes text safe as a file name on Windows, macOS and Linux.
pub fn safe_name(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let s: String = s.trim().trim_end_matches('.').chars().take(100).collect();
    let base = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let port = |p: &str| base.strip_prefix(p).is_some_and(|n| n.len() == 1 && n.chars().all(|c| c.is_ascii_digit()));
    if ["CON", "PRN", "AUX", "NUL"].contains(&base.as_str()) || port("COM") || port("LPT") { format!("_{s}") } else { s }
}
pub fn file_name(id: u32, name: &str, ext: &str) -> String {
    let n = safe_name(name);
    if n.is_empty() { format!("{id}.{ext}") } else { format!("{id} - {n}.{ext}") }
}

pub fn sound_file(c: &Cache, index: u8, id: u32, title: &str, f: Sound) -> Result<Vec<u8>> {
    let pieces = c.sound_pieces(index, id)?;
    let album = if index == idx::MUSIC { "RuneScape Original Soundtrack" } else { "RuneScape Sound Effects" };
    let tags = [("TITLE", title), ("ALBUM", album), ("GENRE", "Game"), ("COPYRIGHT", "Jagex Ltd.")];
    match f {
        Sound::Ogg => audio::write_ogg(&pieces, &tags),
        Sound::Flac => audio::write_flac(&audio::decode(&pieces)?, &tags),
        Sound::Wav => Ok(audio::write_wav(&audio::decode(&pieces)?)),
    }
}

pub fn run(c: &Cache, what: What, ids: Option<Vec<u32>>, dir: &Path, p: &Progress) -> Result<PathBuf> {
    // Shared by all kinds: go over the ids, count, collect errors, stop when asked.
    let each = |list: Vec<(u32, String)>, threads: usize, f: &(dyn Fn(u32, &str) -> Result<()> + Sync)| -> Result<()> {
        p.total.store(list.len(), Relaxed);
        rayon::ThreadPoolBuilder::new().num_threads(threads).build()?.install(|| {
            list.par_iter().for_each(|(id, name)| {
                if p.cancel.load(Relaxed) {
                    return;
                }
                if let Err(e) = f(*id, name) {
                    let e = format!("{id}: {e:#}");
                    if e.contains("is not in this cache") {
                        p.missing.fetch_add(1, Relaxed);
                    } else {
                        p.errors.lock().unwrap().push(e);
                    }
                }
                p.done.fetch_add(1, Relaxed);
            })
        });
        Ok(())
    };
    let keep = |id: u32| ids.as_ref().is_none_or(|l| l.contains(&id));
    let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
    let threads = (cores / 2).max(1);
    let listed = |index: u8| -> Result<Vec<(u32, String)>> {
        Ok(c.index_rows(index)?.into_iter().filter(|r| keep(r.id)).map(|r| (r.id, r.internal)).collect())
    };
    let out = match what {
        What::Json(k) => {
            let rows = c.list(k)?;
            p.total.store(1, Relaxed);
            let all = c.all_raw(k)?;
            let list: Vec<Value> = all
                .into_par_iter()
                .filter(|(id, _)| keep(*id) && !p.cancel.load(Relaxed))
                .filter_map(|(id, d)| {
                    let m = match k.schema().decode(&d) {
                        Ok(m) => c.readable(k, m),
                        Err(e) => {
                            p.errors.lock().unwrap().push(format!("{id}: {e:#}"));
                            return None;
                        }
                    };
                    let mut o = Map::new();
                    o.insert("id".into(), json!(id));
                    let r = &rows[rows.binary_search_by_key(&id, |r| r.id).ok()?];
                    if !r.internal.is_empty() {
                        o.insert("internal_name".into(), json!(r.internal));
                    }
                    o.extend(m);
                    Some(Value::Object(o))
                })
                .collect();
            let path = dir.join(format!("{}.json", k.key()));
            write_file(&path, &serde_json::to_vec_pretty(&list)?)?;
            p.done.store(1, Relaxed);
            path
        }
        What::Csv(k) => {
            let rows = c.list(k)?;
            p.total.store(1, Relaxed);
            let all: Vec<(u32, Map<String, Value>)> = c
                .all_raw(k)?
                .into_par_iter()
                .filter(|(id, _)| keep(*id))
                .filter_map(|(id, d)| Some((id, c.readable(k, k.schema().decode(&d).ok()?))))
                .collect();
            let mut cols: Vec<&str> = vec![];
            let mut known = std::collections::HashSet::new();
            for (_, m) in &all {
                for (n, v) in m {
                    if !v.is_object() && !v.is_array() && n != "name" && known.insert(n.as_str()) {
                        cols.push(n);
                    }
                }
            }
            cols.sort();
            let cell = |s: &str| if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() };
            let mut t = format!("id,name,internal_name,{}\n", cols.join(","));
            for (id, m) in &all {
                let Ok(i) = rows.binary_search_by_key(id, |r| r.id) else { continue };
                t += &format!("{id},{},{}", cell(&rows[i].name), cell(&rows[i].internal));
                for col in &cols {
                    t.push(',');
                    match m.get(*col) {
                        Some(Value::String(s)) => t += &cell(s),
                        Some(v) => t += &v.to_string(),
                        None => {}
                    }
                }
                t.push('\n');
            }
            let path = dir.join(format!("{}.csv", k.key()));
            write_file(&path, t.as_bytes())?;
            p.done.store(1, Relaxed);
            path
        }
        What::Sprites => {
            let d = dir.join("sprites");
            each(listed(idx::SPRITES)?, threads, &|id, name| {
                let frames = c.sprite(id)?;
                for (i, f) in frames.iter().enumerate().filter(|(_, f)| f.w > 0 && f.h > 0) {
                    let n = if frames.len() == 1 { name.to_string() } else { format!("{name} {i}") };
                    write_file(&d.join(file_name(id, &n, "png")), &f.png()?)?;
                }
                Ok(())
            })?;
            d
        }
        What::Textures => {
            let d = dir.join("textures");
            each(listed(idx::TEXTURES_DDS)?, threads, &|id, _| {
                write_file(&d.join(format!("{id}.png")), &c.texture(id, 4096)?.png()?)
            })?;
            d
        }
        What::Models => {
            let d = dir.join("models");
            each(listed(idx::MODELS)?, threads, &|id, name| {
                write_file(&d.join(file_name(id, name, "glb")), &glb(&c.scene(c.model(id)?, 1024))?)
            })?;
            d
        }
        What::Sounds(f) => {
            let d = dir.join("sounds");
            each(listed(idx::SOUNDS)?, threads, &|id, name| {
                write_file(&d.join(file_name(id, name, f.ext())), &sound_file(c, idx::SOUNDS, id, name, f)?)
            })?;
            d
        }
        What::Music(f) => {
            let d = dir.join("music");
            let mut used = std::collections::HashMap::new();
            let mut list = vec![];
            for t in c.tracks()?.into_iter().filter(|t| keep(t.id)) {
                // Some titles are used twice; upper and lower case count as equal on Windows.
                let n = used.entry(safe_name(&t.name).to_lowercase()).and_modify(|n| *n += 1).or_insert(1);
                list.push((t.id, if *n > 1 { format!("{} ({n})", t.name) } else { t.name }));
            }
            each(list, threads.min(3), &|id, name| {
                write_file(&d.join(format!("{}.{}", safe_name(name), f.ext())), &sound_file(c, idx::MUSIC, id, name, f)?)
            })?;
            d
        }
        What::Raw(index) => {
            let d = dir.join(format!("index {index}"));
            let table = c.table(index)?;
            let list = table.files.keys().filter(|i| keep(**i)).map(|i| (*i, String::new())).collect();
            each(list, threads, &|id, _| {
                let e = c.entries(index, id)?;
                if let [(0, one)] = &e[..] {
                    return write_file(&d.join(format!("{id}.{}", guess_ext(one))), one);
                }
                for (n, x) in e.iter() {
                    write_file(&d.join(id.to_string()).join(format!("{n}.{}", guess_ext(x))), x)?;
                }
                Ok(())
            })?;
            d
        }
    };
    if p.cancel.load(Relaxed) {
        bail!("stopped");
    }
    Ok(out)
}

/// One self-contained glTF binary, opens in Blender, Windows 3D Viewer and most engines.
pub fn glb(s: &Scene) -> Result<Vec<u8>> {
    let m = &s.model;
    if m.parts.is_empty() {
        bail!("this model has nothing to draw");
    }
    let mut bin: Vec<u8> = vec![];
    let mut views = vec![];
    let mut access = vec![];
    let mut add = |bin: &mut Vec<u8>, data: Vec<u8>, target: Option<u32>| -> usize {
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let mut v = json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": data.len()});
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        bin.extend(data);
        views.push(v);
        views.len() - 1
    };
    // One tile is 512 units wide. The game is left-handed, glTF right-handed: mirror z.
    const SCALE: f32 = 1.0 / 512.0;
    let pos: Vec<[f32; 3]> = m.verts.iter().map(|v| [v.pos[0] * SCALE, v.pos[1] * SCALE, -v.pos[2] * SCALE]).collect();
    let range = |f: fn(f32, f32) -> f32, z: f32| pos.iter().fold([z; 3], |a, p| std::array::from_fn(|i| f(a[i], p[i])));
    let floats = |f: &mut dyn Iterator<Item = f32>| f.flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
    let n = pos.len();
    let v = add(&mut bin, floats(&mut pos.iter().flatten().copied()), Some(34962));
    access.push(json!({"bufferView": v, "componentType": 5126, "count": n, "type": "VEC3", "min": range(f32::min, f32::MAX), "max": range(f32::max, f32::MIN)}));
    let normals = m.verts.iter().flat_map(|v| {
        let l = v.normal.iter().map(|x| x * x).sum::<f32>().sqrt();
        if l < 1e-3 { [0.0, 1.0, 0.0] } else { [v.normal[0] / l, v.normal[1] / l, -v.normal[2] / l] }
    });
    let v = add(&mut bin, floats(&mut { normals }), Some(34962));
    access.push(json!({"bufferView": v, "componentType": 5126, "count": n, "type": "VEC3"}));
    let v = add(&mut bin, floats(&mut m.verts.iter().flat_map(|v| v.uv)), Some(34962));
    access.push(json!({"bufferView": v, "componentType": 5126, "count": n, "type": "VEC2"}));
    let linear = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    let colours = m.verts.iter().flat_map(|v| {
        let c = hsl_to_rgb(v.hsl).map(linear);
        [c[0], c[1], c[2], v.alpha as f32 / 255.0]
    });
    let v = add(&mut bin, floats(&mut { colours }), Some(34962));
    access.push(json!({"bufferView": v, "componentType": 5126, "count": n, "type": "VEC4"}));

    let (mut prims, mut mats, mut texs, mut images) = (vec![], vec![], vec![], vec![]);
    for p in &m.parts {
        let index: Vec<u8> = p.index.as_chunks::<3>().0.iter().flat_map(|t| [t[0], t[2], t[1]]).flat_map(|i| i.to_le_bytes()).collect();
        let v = add(&mut bin, index, Some(34963));
        access.push(json!({"bufferView": v, "componentType": 5125, "count": p.index.len(), "type": "SCALAR"}));
        let mut mat = json!({"name": format!("material {}", p.material), "doubleSided": true, "pbrMetallicRoughness": {"metallicFactor": 0.0, "roughnessFactor": 0.9}});
        let surface = s.surfaces.get(&p.material);
        if let Some(sf) = surface {
            if let Some(t) = &sf.texture {
                let mut img = t.0[0].clone();
                if sf.material.alpha == 0 {
                    img.px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
                }
                images.push(json!({"bufferView": add(&mut bin, img.png()?, None), "mimeType": "image/png"}));
                texs.push(json!({"source": images.len() - 1, "sampler": 0}));
                mat["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index": texs.len() - 1});
            }
            if sf.material.alpha == 1 {
                mat["alphaMode"] = json!("MASK");
                mat["alphaCutoff"] = json!(sf.material.cutoff as f32 / 255.0);
            } else if sf.material.alpha == 2 {
                mat["alphaMode"] = json!("BLEND");
            }
        }
        mats.push(mat);
        let mut attr = json!({"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2});
        // Vertex colours would wrongly tint materials that ignore them.
        if surface.is_none_or(|s| s.material.tinted) {
            attr["COLOR_0"] = json!(3);
        }
        prims.push(json!({"attributes": attr, "indices": access.len() - 1, "material": mats.len() - 1}));
    }
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let mut doc = json!({
        "asset": {"version": "2.0", "generator": "RuneScape Cache Studio"},
        "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": prims}], "materials": mats,
        "accessors": access, "bufferViews": views, "buffers": [{"byteLength": bin.len()}],
    });
    if !images.is_empty() {
        doc["images"] = json!(images);
        doc["textures"] = json!(texs);
        doc["samplers"] = json!([{"wrapS": 10497, "wrapT": 10497}]);
    }
    let mut text = serde_json::to_vec(&doc)?;
    while text.len() % 4 != 0 {
        text.push(b' ');
    }
    let total = u32::try_from(28 + text.len() + bin.len()).map_err(|_| anyhow!("model too large"))?;
    let mut out = b"glTF\x02\0\0\0".to_vec();
    out.extend(total.to_le_bytes());
    out.extend((text.len() as u32).to_le_bytes());
    out.extend(b"JSON");
    out.extend(text);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(bin);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_work_everywhere() {
        assert_eq!(safe_name("Who? What: \"A/B\"."), "Who_ What_ _A_B_");
        assert_eq!(safe_name("con.txt"), "_con.txt");
        assert_eq!(safe_name("COMBAT"), "COMBAT");
        assert_eq!(file_name(5, "  ", "png"), "5.png");
    }
}
