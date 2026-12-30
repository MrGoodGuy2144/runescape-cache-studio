//! Writing things to disk: single files and whole collections.
use crate::anim::{Animation, IDENTITY, Mat, Motion, Rest, mul, shift, split};
use crate::audio;
use crate::backdrop::Backdrop;
use crate::cache::{Cache, Kind};
use crate::core::{guess_ext, idx};
use crate::image2d::Img;
use crate::palette::Palette;
use crate::particles::Cloud;
use crate::model::{Model, Vertex, hsl_to_rgb};
use crate::travel::{self, Travel, whole};
use crate::raster::{Camera, Scene};
use crate::source::write_file;
use anyhow::{Result, anyhow, bail};
use rayon::prelude::*;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};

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
    Interfaces,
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
    /// Stopped because the disk was nearly full.
    pub full: AtomicBool,
    /// Bytes to leave free; 0 stands for the usual amount.
    pub reserve: AtomicU64,
    /// Which part of a larger export this is.
    pub step: Mutex<String>,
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

/// Exports stop when less than this is free.
const LEAST_FREE: u64 = 1_500_000_000;
/// Free bytes on the disk that holds a folder, which need not exist yet.
pub fn free_space(dir: &Path) -> Option<u64> {
    #[cfg(target_arch = "wasm32")]
    return Some(u64::MAX).filter(|_| dir.is_dir());
    #[cfg(not(target_arch = "wasm32"))]
    dir.ancestors().find(|d| d.is_dir()).and_then(|d| fs4::available_space(d).ok())
}

/// One part of an export: its name, what it is, and which numbers (None: all).
pub type Step = (String, What, Option<Vec<u32>>);

/// Several exports one after the other. One that fails does not stop the rest.
pub fn run_all(c: &Cache, steps: Vec<Step>, dir: &Path, p: &Progress) -> Result<PathBuf> {
    let n = steps.len();
    let mut last = Ok(dir.to_path_buf());
    for (i, (name, what, ids)) in steps.into_iter().enumerate() {
        if n > 1 {
            *p.step.lock().unwrap() = format!("{} of {n}, {name}", i + 1);
        }
        p.done.store(0, Relaxed);
        p.total.store(0, Relaxed);
        last = run(c, what, ids, dir, p);
        if p.cancel.load(Relaxed) {
            break;
        }
        if let (Err(e), true) = (&last, n > 1) {
            p.errors.lock().unwrap().push(format!("{name}: {e:#}"));
        }
    }
    if p.full.load(Relaxed) {
        bail!("stopped, because less than 1.5 GB is free on this disk; what was finished is kept");
    }
    if p.cancel.load(Relaxed) {
        bail!("stopped");
    }
    if n == 1 { last } else { Ok(dir.to_path_buf()) }
}

/// Names of the parts of `everything`.
pub const PARTS: [&str; 7] = ["Game data", "Music", "Sound effects", "3D models", "Sprites", "Textures", "Interfaces"];
/// Everything that can be looked at in the program, or some of its parts.
pub fn everything(csv: bool, f: Sound, parts: [bool; 7]) -> Vec<Step> {
    let data = Kind::ALL.into_iter().map(|k| (0, k.plural(), if csv { What::Csv(k) } else { What::Json(k) }));
    let rest = [(1, What::Music(f)), (2, What::Sounds(f)), (3, What::Models), (4, What::Sprites), (5, What::Textures), (6, What::Interfaces)];
    data.chain(rest.map(|(i, w)| (i, PARTS[i], w))).filter(|x| parts[x.0]).map(|(_, n, w)| (n.to_string(), w, None)).collect()
}

pub fn run(c: &Cache, what: What, ids: Option<Vec<u32>>, dir: &Path, p: &Progress) -> Result<PathBuf> {
    // Checked before the first file and then every so often.
    let room = |n: usize| {
        if n % 50 == 0 && free_space(dir).is_some_and(|f| f < match p.reserve.load(Relaxed) { 0 => LEAST_FREE, r => r }) {
            p.full.store(true, Relaxed);
            p.cancel.store(true, Relaxed);
        }
    };
    room(0);
    // Never replace an earlier file by half a one.
    let go_on = || if p.cancel.load(Relaxed) { Err(anyhow!("stopped")) } else { Ok(()) };
    go_on()?;
    // Shared by all kinds: go over the ids, count, collect errors, stop when asked.
    let each = |list: Vec<(u32, String)>, threads: usize, f: &(dyn Fn(u32, &str) -> Result<()> + Sync)| -> Result<()> {
        p.total.store(list.len(), Relaxed);
        crate::sys::pool(rayon::ThreadPoolBuilder::new().num_threads(threads))?.install(|| {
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
                room(p.done.fetch_add(1, Relaxed) + 1);
            })
        });
        Ok(())
    };
    let keep = |id: u32| ids.as_ref().is_none_or(|l| l.contains(&id));
    let cores = crate::sys::thread::available_parallelism().map_or(2, |n| n.get());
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
            go_on()?;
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
                .filter_map(|(id, d)| match k.schema().decode(&d) {
                    Ok(m) => Some((id, c.readable(k, m))),
                    Err(e) => {
                        p.errors.lock().unwrap().push(format!("{id}: {e:#}"));
                        None
                    }
                })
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
            go_on()?;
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
        What::Interfaces => {
            let d = dir.join("interfaces");
            each(listed(idx::INTERFACES)?, threads, &|id, _| {
                write_file(&d.join(format!("{id}.png")), &crate::interface::Interface::new(c, id)?.draw(c, false).img.png()?)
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
    glb_moving(s, &[])
}
/// The same with animations and their names. Every bone of the game becomes one joint.
/// Animations of another kind than the first are left out, they move other bones.
pub fn glb_moving(s: &Scene, anims: &[(&Animation, &str)]) -> Result<Vec<u8>> {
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

    let mut rig = None;
    if let Some((a, _)) = anims.first() {
        let rest = Rest::new(m);
        // Joints in use, and the middle of what each one moves.
        let of = |v: &Vertex| if a.is_skeletal() { if v.skin[0].1 == 0 { [(u16::MAX, 255), (0, 0), (0, 0), (0, 0)] } else { v.skin } } else { [(v.bone, 255), (0, 0), (0, 0), (0, 0)] };
        let mut joints: BTreeMap<u16, ([f64; 3], f64)> = BTreeMap::new();
        for v in &m.verts {
            for (b, w) in of(v).into_iter().filter(|x| x.1 > 0) {
                let j = joints.entry(b).or_default();
                (0..3).for_each(|i| j.0[i] += v.pos[i] as f64 * w as f64);
                j.1 += w as f64;
            }
        }
        let number: HashMap<u16, u16> = joints.keys().enumerate().map(|(i, b)| (*b, i as u16)).collect();
        let list: Vec<(u16, [f32; 3])> = joints.iter().map(|(b, (p, w))| (*b, p.map(|x| (x / w) as f32))).collect();
        let ids = m.verts.iter().flat_map(|v| of(v).map(|(b, w)| if w > 0 { number[&b] } else { 0 })).flat_map(u16::to_le_bytes).collect();
        let v = add(&mut bin, ids, Some(34962));
        access.push(json!({"bufferView": v, "componentType": 5123, "count": n, "type": "VEC4"}));
        let v = add(&mut bin, m.verts.iter().flat_map(|v| of(v).map(|x| x.1)).collect(), Some(34962));
        access.push(json!({"bufferView": v, "componentType": 5121, "normalized": true, "count": n, "type": "VEC4"}));
        let flip = |p: [f32; 3]| [p[0] * SCALE, p[1] * SCALE, -p[2] * SCALE];
        let inverse = list.iter().flat_map(|(_, c)| {
            let c = flip(*c);
            [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -c[0], -c[1], -c[2], 1.0]
        });
        let v = add(&mut bin, floats(&mut { inverse }), None);
        access.push(json!({"bufferView": v, "componentType": 5126, "count": list.len(), "type": "MAT4"}));
        let bind = access.len() - 1;

        let (mut clocks, mut poses, mut names): (Vec<usize>, Vec<Vec<Vec<Mat>>>, Vec<String>) = Default::default();
        for (a, name) in anims.iter().filter(|x| x.0.is_skeletal() == a.is_skeletal()) {
            let steps = ((a.length * 25.0).ceil() as usize).clamp(1, 5000);
            let times: Vec<f32> = (0..=steps).map(|i| a.length * i as f32 / steps as f32).collect();
            let v = add(&mut bin, floats(&mut times.iter().copied()), None);
            access.push(json!({"bufferView": v, "componentType": 5126, "count": times.len(), "type": "SCALAR", "min": [0.0], "max": [a.length]}));
            clocks.push(access.len() - 1);
            poses.push(times.par_iter().map(|t| a.bones(&rest, t.min(a.length - 1e-4))).collect());
            // Programs tell them apart by name.
            let name = if name.is_empty() { format!("animation {}", a.id) } else { name.to_string() };
            names.push(if names.contains(&name) { format!("{name} {}", a.id) } else { name });
        }
        let mut nodes = vec![];
        let mut done: Vec<(Vec<_>, Vec<_>)> = vec![(vec![], vec![]); clocks.len()];
        for (i, (b, c)) in list.iter().enumerate() {
            let moves: Vec<Vec<_>> = poses
                .iter()
                .map(|poses| {
                    let mut last = [0.0, 0.0, 0.0, 1.0];
                    poses
                        .iter()
                        .map(|p| {
                            let mut m = mul(p.get(*b as usize).unwrap_or(&IDENTITY), &shift(*c));
                            // Mirrored like the model itself.
                            for (r, k) in [(0, 2), (1, 2), (2, 0), (2, 1), (2, 3)] {
                                m[r][k] = -m[r][k];
                            }
                            let (t, mut q, s) = split(&m);
                            if (0..4).map(|i| q[i] * last[i]).sum::<f32>() < 0.0 {
                                q = q.map(|x| -x);
                            }
                            last = q;
                            (t.map(|x| x * SCALE), q, s)
                        })
                        .collect()
                })
                .collect();
            let name = if *b == u16::MAX || (*b == 0 && !a.is_skeletal()) { "still".into() } else { format!("bone {b}") };
            let start = moves[0][0];
            nodes.push(json!({"name": name, "translation": start.0, "rotation": start.1, "scale": start.2}));
            let mut channel = |path: &str, ty: &str, all: Vec<Vec<Vec<f32>>>| {
                // What one animation moves the others must put back.
                if all.iter().flatten().all(|d| d.iter().zip(&all[0][0]).all(|(a, b)| (a - b).abs() < 1e-6)) {
                    return;
                }
                for ((data, clock), (channels, samplers)) in all.iter().zip(&clocks).zip(&mut done) {
                    let v = add(&mut bin, floats(&mut data.iter().flatten().copied()), None);
                    access.push(json!({"bufferView": v, "componentType": 5126, "count": data.len(), "type": ty}));
                    samplers.push(json!({"input": clock, "output": access.len() - 1, "interpolation": "LINEAR"}));
                    channels.push(json!({"sampler": samplers.len() - 1, "target": {"node": i + 2, "path": path}}));
                }
            };
            channel("translation", "VEC3", moves.iter().map(|m| m.iter().map(|m| m.0.to_vec()).collect()).collect());
            channel("rotation", "VEC4", moves.iter().map(|m| m.iter().map(|m| m.1.to_vec()).collect()).collect());
            channel("scale", "VEC3", moves.iter().map(|m| m.iter().map(|m| m.2.to_vec()).collect()).collect());
        }
        let moves: Vec<_> = names.iter().zip(done).filter(|(_, d)| !d.0.is_empty()).map(|(n, (channels, samplers))| json!({"name": n, "channels": channels, "samplers": samplers})).collect();
        rig = Some((nodes, bind, (!moves.is_empty()).then(|| json!(moves))));
    }

    let (mut prims, mut mats, mut texs, mut images) = (vec![], vec![], vec![], vec![]);
    for p in &m.parts {
        let index: Vec<u8> = p.index.as_chunks::<3>().0.iter().flat_map(|t| [t[0], t[2], t[1]]).flat_map(|i| i.to_le_bytes()).collect();
        let v = add(&mut bin, index, Some(34963));
        access.push(json!({"bufferView": v, "componentType": 5125, "count": p.index.len(), "type": "SCALAR"}));
        let indices = access.len() - 1;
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
        if rig.is_some() {
            attr["JOINTS_0"] = json!(4);
            attr["WEIGHTS_0"] = json!(5);
        }
        // Vertex colours would wrongly tint materials that ignore them.
        let tint = surface.map_or(1.0, |s| s.material.tint);
        if tint >= 1.0 {
            attr["COLOR_0"] = json!(3);
        } else if tint > 0.0 {
            // Some count only partly: those get weaker colours of their own.
            let weaker = m.verts.iter().flat_map(|v| {
                let c = hsl_to_rgb(v.hsl).map(|c| linear(1.0 + (c - 1.0) * tint));
                [c[0], c[1], c[2], v.alpha as f32 / 255.0]
            });
            let v = add(&mut bin, floats(&mut { weaker }), Some(34962));
            access.push(json!({"bufferView": v, "componentType": 5126, "count": n, "type": "VEC4"}));
            attr["COLOR_0"] = json!(access.len() - 1);
        }
        prims.push(json!({"attributes": attr, "indices": indices, "material": mats.len() - 1}));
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
    if let Some((joints, bind, moves)) = rig {
        let numbers: Vec<usize> = (2..joints.len() + 2).collect();
        let mut nodes = vec![json!({"mesh": 0, "skin": 0, "name": "model"}), json!({"name": "bones", "children": numbers})];
        nodes.extend(joints);
        doc["nodes"] = json!(nodes);
        doc["scenes"] = json!([{"nodes": [0, 1]}]);
        doc["skins"] = json!([{"joints": numbers, "skeleton": 1, "inverseBindMatrices": bind}]);
        if let Some(m) = moves {
            doc["animations"] = m;
        }
    }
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

/// Only the shape, for 3D printers: one tile is 40 mm, z points up.
pub fn stl(m: &Model, pose: Option<&[([f32; 3], [f32; 3])]>) -> Result<Vec<u8>> {
    let mut out = vec![0u8; 84];
    let title = b"RuneScape Cache Studio";
    out[..title.len()].copy_from_slice(title);
    let at = |i: u32| {
        let p = pose.map_or(m.verts[i as usize].pos, |p| p[i as usize].0);
        [p[0], p[2], p[1]].map(|x| x * 40.0 / 512.0)
    };
    let mut n = 0u32;
    for t in m.parts.iter().flat_map(|p| p.index.as_chunks::<3>().0) {
        let [a, b, c] = [t[0], t[2], t[1]].map(at);
        let (u, v): ([f32; 3], [f32; 3]) = (std::array::from_fn(|i| b[i] - a[i]), std::array::from_fn(|i| c[i] - a[i]));
        let k = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        let l = k.iter().map(|x| x * x).sum::<f32>().sqrt();
        if l == 0.0 || !l.is_finite() {
            continue; // no surface at all
        }
        out.extend(k.map(|x| x / l).iter().chain(&a).chain(&b).chain(&c).flat_map(|x| x.to_le_bytes()));
        out.extend([0, 0]);
        n += 1;
    }
    if n == 0 {
        bail!("this model has nothing to draw");
    }
    out[80..84].copy_from_slice(&n.to_le_bytes());
    Ok(out)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum PictureKind {
    #[default]
    Png,
    Webp,
    Jpg,
}
impl PictureKind {
    pub const ALL: [(Self, &str, &str); 3] = [
        (Self::Png, "PNG", "Exact, can be transparent, and every program opens it"),
        (Self::Webp, "WebP", "Exact and can be transparent, in a smaller file; some older programs cannot open it"),
        (Self::Jpg, "JPG", "The smallest files, but not exact and never transparent"),
    ];
    pub fn ext(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Webp => "webp",
            Self::Jpg => "jpg",
        }
    }
    pub fn name(self) -> &'static str {
        Self::ALL.into_iter().find(|k| k.0 == self).map_or("", |k| k.1)
    }
}
/// What is behind the model in a picture.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum Behind {
    /// Floor and sky, and nothing where there is none.
    #[default]
    Around,
    /// The same, on the plain background of the window.
    Shown,
    Nothing,
    Colour,
}
impl Behind {
    pub const ALL: [(Self, &str, &str); 4] = [
        (Self::Around, "Floor and sky", "Those chosen for the 3D view; transparent where there are none"),
        (Self::Shown, "As shown", "With the floor and sky of the 3D view, or its plain background"),
        (Self::Nothing, "Transparent", "Only the model, even when the 3D view has a floor or sky"),
        (Self::Colour, "One colour", "Only the model, on the colour next to this"),
    ];
}
/// How pictures are saved.
#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PictureLook {
    pub kind: PictureKind,
    /// Of JPG files, up to 100.
    pub quality: u8,
    /// Width to height.
    pub shape: [u32; 2],
    /// The longer side.
    pub size: u32,
    /// Samples per side of a pixel.
    pub smooth: u32,
    pub behind: Behind,
    pub colour: [u8; 3],
    /// Without the empty space around the model.
    pub cut: bool,
}
impl Default for PictureLook {
    fn default() -> Self {
        Self { kind: PictureKind::Png, quality: 90, shape: [1, 1], size: 1600, smooth: 2, behind: Behind::Around, colour: [255; 3], cut: false }
    }
}
impl PictureLook {
    pub const SIZES: [u32; 7] = [500, 1000, 1600, 1920, 2560, 3840, 5000];
    pub const SHAPES: [([u32; 2], &str); 5] = [([1, 1], "Square"), ([4, 3], "4:3"), ([16, 9], "Wide 16:9"), ([3, 4], "3:4"), ([9, 16], "Tall 9:16")];
    pub const SMOOTH: [(u32, &str, &str); 3] = [(1, "Hard", "Every point is the model or not, with steps along the edges"), (2, "Smooth", "Good for most pictures"), (4, "Smoothest", "Takes longer to save")];
    pub const QUALITIES: [(u8, &str); 3] = [(75, "Small file"), (90, "Normal"), (100, "Best")];
    /// Width and height, also when something strange stands in the settings file.
    pub fn sides(&self) -> [usize; 2] {
        let long = self.size.clamp(16, 8000) as u64;
        let most = self.shape[0].max(self.shape[1]).max(1) as u64;
        self.shape.map(|s| (long * s as u64 / most).max(16) as usize)
    }
}

/// The colour comes behind everything that is see-through.
fn fill(img: &mut Img, back: [u8; 3]) {
    for p in img.px.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        (0..3).for_each(|c| p[c] = ((p[c] as u32 * a + back[c] as u32 * (255 - a)) / 255) as u8);
        p[3] = 255;
    }
}
/// Only the part with something in it, and a little space around that.
fn cut(img: Img) -> Img {
    let there = |x: usize, y: usize| img.px[(y * img.w + x) * 4 + 3] > 0;
    let (mut lo, mut hi) = ([img.w, img.h], [0, 0]);
    for y in 0..img.h {
        if let Some(a) = (0..img.w).find(|x| there(*x, y)) {
            let b = (0..img.w).rfind(|x| there(*x, y)).unwrap_or(a);
            lo = [lo[0].min(a), lo[1].min(y)];
            hi = [hi[0].max(b + 1), y + 1];
        }
    }
    if hi[1] == 0 {
        return img;
    }
    let edge = img.w.max(img.h) / 100;
    let (x0, y0) = (lo[0].saturating_sub(edge), lo[1].saturating_sub(edge));
    let (x1, y1) = ((hi[0] + edge).min(img.w), (hi[1] + edge).min(img.h));
    let mut out = Img::new(x1 - x0, y1 - y0);
    for (y, line) in out.px.chunks_exact_mut((x1 - x0) * 4).enumerate() {
        let from = ((y0 + y) * img.w + x0) * 4;
        line.copy_from_slice(&img.px[from..from + line.len()]);
    }
    out
}
/// A single picture of the model, in the position and with the particles of this moment.
/// `back` is the plain background of the window.
#[allow(clippy::too_many_arguments)]
pub fn picture(s: &Scene, pose: Option<&[([f32; 3], [f32; 3])]>, dots: &[crate::particles::Sprite], cam: &Camera, how: PictureLook, back: [u8; 3], around: &Backdrop) -> Result<Vec<u8>> {
    let [w, h] = how.sides();
    let mut img = s.render_posed(w, h, cam, how.smooth.clamp(1, 4) as usize, pose, dots);
    if matches!(how.behind, Behind::Around | Behind::Shown) {
        around.paint(&mut img, s, cam);
    }
    if how.cut {
        img = cut(img);
    }
    match how.behind {
        Behind::Colour => fill(&mut img, how.colour),
        Behind::Shown => fill(&mut img, back),
        _ if how.kind == PictureKind::Jpg => fill(&mut img, back),
        _ => {}
    }
    let (w, h) = (img.w as u32, img.h as u32);
    let mut out = vec![];
    match how.kind {
        PictureKind::Png => return img.png(),
        PictureKind::Webp => image::codecs::webp::WebPEncoder::new_lossless(&mut out).encode(&img.px, w, h, image::ExtendedColorType::Rgba8)?,
        PictureKind::Jpg => {
            let rgb: Vec<u8> = img.px.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, how.quality.clamp(1, 100)).encode(&rgb, w, h, image::ExtendedColorType::Rgb8)?
        }
    }
    Ok(out)
}

/// How moving pictures are made.
#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct GifLook {
    /// Pictures in a second.
    pub fps: u32,
    /// Width and height.
    pub size: u32,
    pub quality: GifQuality,
    /// Of the animation: 0.5 is half as fast.
    pub speed: f32,
    /// The camera goes round once, while the animation repeats as often as fits.
    pub turn: bool,
    /// Not the camera goes round but the model, before a floor and sky that stand still.
    pub spin: bool,
    /// Seconds that takes, about.
    pub turn_seconds: f32,
    /// Start again at the end.
    pub repeat: bool,
    /// Nothing but the model: no floor, no sky, no background.
    pub transparent: bool,
    /// Chosen below the 3D view, with units per second along x and z.
    #[serde(skip)]
    /// On the spot the speed only tells how fast particles are left behind.
    pub go: (Travel, [f32; 2]),
}
impl Default for GifLook {
    fn default() -> Self {
        Self { fps: 25, size: 500, quality: GifQuality::Normal, speed: 1.0, turn: false, spin: false, turn_seconds: 4.0, repeat: true, transparent: false, go: Default::default() }
    }
}
impl GifLook {
    /// Programs that show them slow down when it is more than 50.
    pub const FPS: [u32; 6] = [10, 15, 20, 25, 30, 50];
    pub const SPEEDS: [f32; 7] = [0.1, 0.25, 0.5, 0.75, 1.0, 1.5, 2.0];
    pub const TURNS: [f32; 6] = [2.0, 4.0, 6.0, 8.0, 12.0, 16.0];
    pub const SIZES: [u32; 6] = [250, 350, 500, 750, 1000, 1200];
    /// Whatever stands in the settings file: something that works.
    fn sane(self) -> Self {
        let speed = if self.speed.is_finite() { self.speed.clamp(0.05, 10.0) } else { 1.0 };
        Self { speed, fps: self.fps.clamp(1, 50), size: self.size.clamp(16, 2000), ..self }
    }
    /// How long the turn takes when something lasts `once`: whole repeats of it, or it would
    /// jump at the end.
    fn turn_time(self, once: Option<f32>) -> f32 {
        let want = if self.turn_seconds.is_finite() { self.turn_seconds.clamp(0.5, 60.0) } else { 4.0 };
        once.map_or(want, |l| (want / l).round().max(1.0) * l)
    }
    /// How many pictures, and how long each is shown in hundredths of a second. Together they
    /// take as long as the animation, as exactly as a GIF can.
    fn times(self, length: f32) -> Vec<u32> {
        let all = ((length * 100.0).round() as u32).max(2);
        let n = ((length * self.fps as f32).round() as u32).clamp(1, 1000).min(all / 2);
        (0..n as u64).map(|i| delay(all as u64, n as u64, i)).collect()
    }
}
/// How long the picture `i` of `n` is shown when all together take `all`: whole numbers without
/// an error that grows.
pub(crate) fn delay(all: u64, n: u64, i: u64) -> u32 {
    ((all * (i + 1) + n / 2) / n - (all * i + n / 2) / n) as u32
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum GifQuality {
    Small,
    #[default]
    Normal,
    Best,
}
impl GifQuality {
    pub const ALL: [(Self, &str, &str); 3] = [
        (Self::Small, "Small file", "64 colours, without mixing them"),
        (Self::Normal, "Normal", "The same 256 colours for all of its pictures"),
        (Self::Best, "Best", "256 new colours for every picture and the smoothest edges; takes longer to save"),
    ];
    /// How many colours a palette has. One more is needed for "as before".
    pub(crate) fn colours(self) -> usize {
        if self == GifQuality::Small { 63 } else { 255 }
    }
    /// Whether colours in between are mixed from two others.
    pub(crate) fn mixes(self) -> bool {
        self != GifQuality::Small
    }
}

/// Writes one picture after the other into a GIF.
pub(crate) struct GifWriter<W: std::io::Write> {
    enc: gif::Encoder<W>,
    transparent: bool,
    /// What can be seen so far.
    seen: Vec<[u8; 3]>,
}
impl<W: std::io::Write> GifWriter<W> {
    /// `common` are the colours of all pictures that come without their own. When it is
    /// transparent, points with an alpha of 0 are left out, otherwise alpha does not matter.
    pub fn new(out: W, size: [u16; 2], common: Option<&Palette>, repeat: bool, transparent: bool) -> Result<Self> {
        let common = common.map(|p| p.bytes()).unwrap_or_default();
        let mut enc = gif::Encoder::new(out, size[0], size[1], &common)?;
        if repeat {
            enc.set_repeat(gif::Repeat::Infinite)?;
        }
        Ok(Self { enc, transparent, seen: vec![] })
    }
    /// `index` has the numbers of the colours in `p`, which are written with the picture when they
    /// are its own. It is shown for so many hundredths of a second.
    pub fn push(&mut self, img: &Img, p: &Palette, own: bool, index: Vec<u8>, delay: u32) -> Result<()> {
        let mut f = if self.transparent { alone(img, p, index) } else { changes(&mut self.seen, img, p, own, index) };
        f.delay = delay as u16;
        f.palette = own.then(|| p.bytes());
        Ok(self.enc.write_frame(&f)?)
    }
    pub fn finish(self) -> Result<W> {
        Ok(self.enc.into_inner()?)
    }
}

/// A looping picture of an animation, or of the model turning round once.
#[allow(clippy::too_many_arguments)]
pub fn gif(s: &Scene, anim: Option<(&dyn Motion, &Rest)>, cam: &Camera, how: GifLook, back: [u8; 3], around: &Backdrop, particles: bool, p: &Progress) -> Result<Vec<u8>> {
    let how = how.sane();
    let once = anim.map(|a| a.0.length()).or((particles && !s.sparks.is_empty()).then_some(crate::particles::LOOP)).map(|l| l / how.speed);
    let speed = how.go.1.map(|v| v * how.speed);
    let go = if speed == [0.0; 2] || anim.is_none() { Travel::Spot } else { how.go.0 };
    let turn = (how.turn && go != Travel::Past) || anim.is_none();
    let mut length = if turn { how.turn_time(once) } else { once.unwrap_or(crate::particles::LOOP) };
    let path = (go == Travel::Past).then(|| {
        let more = if particles { s.trail() } else { 0.0 };
        travel::Path::new(s, cam, 1.0, speed).trailing(speed[0].hypot(speed[1]) * more / how.speed)
    });
    let mut far = speed.map(|v| v * length);
    let spin = turn && how.spin;
    if let Some(p) = &path {
        length = p.length() / speed[0].hypot(speed[1]);
    } else if let (Travel::Across, Some(unit), false) = (go, around.repeat(), how.transparent || spin) {
        // A few more steps when the ground then fits to its beginning.
        let most = if turn { 1 } else { (8.0 / length) as usize };
        let (n, d) = whole(speed, length, unit, most);
        (length, far) = (length * n as f32, d);
    }
    let cloud = particles.then(|| Cloud::new(s, anim));
    let (size, best) = (how.size as usize, how.quality == GifQuality::Best);
    let colours = how.quality.colours();
    let times = how.times(length);
    let n = times.len();
    p.total.store(n, Relaxed);
    let draw = |i: usize, size: usize, aa: usize| {
        let k = i as f32 / n as f32;
        let time = k * length % once.unwrap_or(length) * how.speed;
        let dots = cloud.as_ref().map(|c| c.at(time, how.go.1)).unwrap_or_default();
        let turned = Camera { yaw: cam.yaw + if turn { k * std::f32::consts::TAU } else { 0.0 }, ..*cam };
        let turned = match (&path, go) {
            (Some(p), _) => p.camera(&turned, p.from + p.length() * k),
            (_, Travel::Across) => Camera { ground: far.map(|v| v * k), ..turned },
            _ => turned,
        };
        let pose = anim.map(|(a, r)| a.pose(&s.model, r, time));
        let mut img = s.render_posed(size, size, &turned, aa, pose.as_deref(), &dots);
        if how.transparent {
            all_or_nothing(&mut img);
            return img;
        }
        // A model that turns looks as if the camera went round it; only what is behind stays.
        let ground = match go {
            // It then runs in a circle, back to where it began.
            Travel::Across => {
                let (sin, cos) = (k * std::f32::consts::TAU).sin_cos();
                [far[0] * sin + far[1] * (1.0 - cos), far[1] * sin - far[0] * (1.0 - cos)].map(|v| v / std::f32::consts::TAU)
            }
            _ => cam.ground,
        };
        around.paint(&mut img, s, &if spin { Camera { ground, ..*cam } } else { turned });
        fill(&mut img, back);
        img
    };
    // One set of colours for the whole film is calmer; one for each picture is closer.
    let look: Vec<_> = (0..if best { 0 } else { n.min(16) }).into_par_iter().map(|i| draw(i * n / n.min(16), size / 2, 1)).collect();
    let keep = (!how.transparent).then_some(back);
    let palette = (!best).then(|| Palette::new(&look, keep, colours));
    drop(look);
    let mut to = GifWriter::new(vec![], [size as u16; 2], palette.as_ref(), how.repeat, how.transparent)?;
    // A few at a time: drawing uses all cores, memory stays small.
    for part in (0..n).collect::<Vec<_>>().chunks(16) {
        let pictures: Vec<_> = part
            .par_iter()
            .map(|i| {
                if p.cancel.load(Relaxed) {
                    return None;
                }
                let img = draw(*i, size, if best { 3 } else { 2 });
                let own = palette.is_none().then(|| Palette::new(std::slice::from_ref(&img), keep, colours));
                let index = own.as_ref().or(palette.as_ref()).map(|p| p.index(&img, how.quality.mixes())).unwrap_or_default();
                p.done.fetch_add(1, Relaxed);
                Some((img, own, index))
            })
            .collect::<Option<_>>()
            .ok_or_else(|| anyhow!("stopped"))?;
        for (i, (img, own, index)) in part.iter().zip(pictures) {
            let c = own.as_ref().or(palette.as_ref()).ok_or_else(|| anyhow!("no colours"))?;
            to.push(&img, c, own.is_some(), index, times[*i])?;
        }
    }
    to.finish()
}
/// A point of a GIF is there or not. The edges of the model become sharp; where something is
/// see-through further away from them, such as smoke and glows, some of the points are left out.
fn all_or_nothing(img: &mut Img) {
    const ORDER: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let (w, h) = (img.w, img.h);
    let was: Vec<u8> = img.px.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
    for (n, p) in img.px.as_chunks_mut::<4>().0.iter_mut().enumerate().filter(|p| (1..255).contains(&p.1[3])) {
        let (x, y) = (n % w, n / w);
        let near = (y.saturating_sub(1)..(y + 2).min(h)).flat_map(|v| (x.saturating_sub(1)..(x + 2).min(w)).map(move |u| v * w + u));
        let (low, high) = near.fold((255, 0), |a, i| (a.0.min(was[i]), a.1.max(was[i])));
        let least = if high > 250 && low < 100 { 128 } else { ORDER[y % 4 * 4 + x % 4] as u32 * 16 + 8 };
        p[3] = if p[3] as u32 >= least { 255 } else { 0 };
    }
    img.px.as_chunks_mut::<4>().0.iter_mut().filter(|p| p[3] == 0).for_each(|p| *p = [0; 4]);
}
/// A whole picture with nothing around it. It goes away before the next one, because points that
/// are there cannot be taken back.
fn alone(img: &Img, p: &Palette, index: Vec<u8>) -> gif::Frame<'static> {
    let (w, none) = (img.w, p.unused());
    let there = |n: usize| img.px[n * 4 + 3] > 0;
    let (mut left, mut right, mut top, mut end) = (w, 0, img.h, 0);
    for n in (0..index.len()).filter(|n| there(*n)) {
        (left, right, top, end) = (left.min(n % w), right.max(n % w + 1), top.min(n / w), end.max(n / w + 1));
    }
    if right == 0 {
        (left, right, top, end) = (0, 1, 0, 1);
    }
    let buffer: Vec<u8> = (top..end).flat_map(|y| y * w + left..y * w + right).map(|n| if there(n) { index[n] } else { none }).collect();
    gif::Frame { left: left as u16, top: top as u16, width: (right - left) as u16, height: (end - top) as u16, transparent: Some(none), dispose: gif::DisposalMethod::Background, buffer: buffer.into(), ..Default::default() }
}
/// Only what differs from the picture before. Viewers have to unpack every point that is in the
/// file, and with whole pictures big ones are too slow for many frames per second.
fn changes(seen: &mut Vec<[u8; 3]>, img: &Img, p: &Palette, own: bool, mut index: Vec<u8>) -> gif::Frame<'static> {
    let (w, h) = (img.w, img.h);
    let first = seen.is_empty();
    if first {
        *seen = index.iter().map(|i| p.colour(*i)).collect();
        return gif::Frame { width: w as u16, height: h as u16, buffer: index.into(), ..Default::default() };
    }
    let same = p.unused();
    let (mut left, mut right, mut top, mut end) = (w, 0, h, 0);
    for (n, (i, was)) in index.iter_mut().zip(seen.iter_mut()).enumerate() {
        let (new, want) = (p.colour(*i), [img.px[n * 4], img.px[n * 4 + 1], img.px[n * 4 + 2]]);
        // The colour that is there may be as good as the new one.
        if *was == new || own && Palette::apart(*was, want) <= Palette::apart(new, want) + 12.0 {
            *i = same;
            continue;
        }
        *was = new;
        let (x, y) = (n % w, n / w);
        (left, right, top, end) = (left.min(x), right.max(x + 1), top.min(y), end.max(y + 1));
    }
    if right == 0 {
        // Nothing moved, but the time must pass.
        (left, right, top, end) = (0, 1, 0, 1);
    }
    let buffer: Vec<u8> = (top..end).flat_map(|y| &index[y * w + left..y * w + right]).copied().collect();
    gif::Frame { left: left as u16, top: top as u16, width: (right - left) as u16, height: (end - top) as u16, transparent: Some(same), buffer: buffer.into(), ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gifs_last_as_long_as_they_should() {
        for fps in GifLook::FPS {
            for length in [0.02, 0.6, 2.4, 7.77, 60.0] {
                let t = GifLook { fps, ..Default::default() }.times(length);
                assert!((t.iter().sum::<u32>() as f32 / 100.0 - length).abs() < 0.011, "{fps} {length}");
                assert!(t.iter().all(|t| *t >= 2) && t.len() <= 1000);
                assert!(length < 0.5 || length > 20.0 || (t.len() as f32 - length * fps as f32).abs() <= 1.0);
            }
        }
        assert!(serde_json::from_str::<GifLook>("{\"fps\":0}").unwrap().sane().fps == 1);
    }
    #[test]
    fn turns_take_whole_repeats() {
        let g = GifLook { turn: true, turn_seconds: 4.0, ..Default::default() };
        assert!((g.turn_time(Some(0.72)) - 4.32).abs() < 1e-4);
        assert_eq!((g.turn_time(Some(9.0)), g.turn_time(None)), (9.0, 4.0));
        assert_eq!(GifLook { turn_seconds: f32::NAN, ..g }.turn_time(None), 4.0);
    }
    #[test]
    fn nothing_around_the_model() {
        use image::AnimationDecoder;
        let v = |x: f32, y: f32, hsl| crate::model::Vertex { pos: [x, y, 0.0], normal: [0.3, 0.2, -1.0], hsl, alpha: 255, ..Default::default() };
        let part = crate::model::Part { material: -1, index: vec![0, 1, 2] };
        let s = Scene::new(Model { verts: vec![v(-50.0, 0.0, 960), v(50.0, 0.0, 22000), v(0.0, 90.0, 44000)], parts: vec![part], ..Default::default() }, Default::default());
        let floor = Backdrop { floor: Some(std::sync::Arc::new(crate::backdrop::Floor::Plain([200; 3]))), sky: None, grid: true };
        for (quality, _, _) in GifQuality::ALL {
            let how = GifLook { fps: 10, size: 90, quality, transparent: true, ..Default::default() };
            let d = gif(&s, None, &Camera::default(), how, [9, 8, 7], &floor, false, &Progress::default()).unwrap();
            let f = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(d)).unwrap().into_frames().collect_frames().unwrap();
            assert_eq!(f.len(), 40);
            for (i, f) in f.iter().enumerate() {
                // The same shape as a single picture has: nothing is left of the ones before.
                let cam = Camera { yaw: Camera::default().yaw + i as f32 / 40.0 * std::f32::consts::TAU, ..Default::default() };
                let one = s.render(90, 90, &cam, if quality == GifQuality::Best { 3 } else { 2 });
                let wrong = f.buffer().pixels().zip(one.px.as_chunks::<4>().0).filter(|(a, b)| a.0[3] != 0 && a.0[3] != 255 || (a.0[3] > 0) != (b[3] >= 128) && (b[3] == 0 || b[3] == 255)).count();
                assert!(wrong == 0 && f.buffer().get_pixel(0, 0).0[3] == 0, "{quality:?}, picture {i}: {wrong}");
            }
        }
    }
    #[test]
    fn pictures_as_asked() {
        let v = |x: f32, y: f32| crate::model::Vertex { pos: [x, y, 0.0], normal: [0.3, 0.2, -1.0], hsl: 960, alpha: 255, ..Default::default() };
        let part = crate::model::Part { material: -1, index: vec![0, 1, 2] };
        let s = Scene::new(Model { verts: vec![v(-50.0, 0.0), v(50.0, 0.0), v(0.0, 90.0)], parts: vec![part], ..Default::default() }, Default::default());
        let sky = Backdrop { floor: None, sky: Some(std::sync::Arc::new(crate::backdrop::Sky::Plain([1, 2, 250]))), grid: false };
        let small = PictureLook { size: 160, ..Default::default() };
        let make = |how: PictureLook, around: &Backdrop| {
            let d = picture(&s, None, &[], &Camera::default(), how, [9, 8, 7], around).unwrap();
            let kind = image::guess_format(&d).unwrap();
            assert!(kind.extensions_str().contains(&how.kind.ext()), "{kind:?}");
            image::load_from_memory(&d).unwrap().to_rgba8()
        };
        let none = Backdrop::default();
        // As it was before there were settings.
        let plain = make(small, &none);
        assert!(plain.as_raw() == &s.render(160, 160, &Camera::default(), 2).px && plain.dimensions() == (160, 160));
        for (shape, size) in [([16, 9], (160, 90)), ([9, 16], (90, 160)), ([0, 0], (16, 16))] {
            assert_eq!(make(PictureLook { shape, ..small }, &none).dimensions(), size);
        }
        let corner = |behind, kind, around: &Backdrop| make(PictureLook { behind, kind, colour: [250, 20, 30], ..small }, around).get_pixel(0, 0).0;
        for kind in [PictureKind::Png, PictureKind::Webp] {
            assert_eq!(corner(Behind::Around, kind, &none)[3], 0);
            assert_eq!(corner(Behind::Around, kind, &sky), [1, 2, 250, 255]);
            assert_eq!(corner(Behind::Shown, kind, &none), [9, 8, 7, 255]);
            assert_eq!(corner(Behind::Nothing, kind, &sky)[3], 0);
            assert_eq!(corner(Behind::Colour, kind, &sky), [250, 20, 30, 255]);
        }
        let near = |a: [u8; 4], b: [u8; 3]| (0..3).all(|i| a[i].abs_diff(b[i]) < 6);
        assert!(near(corner(Behind::Nothing, PictureKind::Jpg, &sky), [9, 8, 7]) && near(corner(Behind::Colour, PictureKind::Jpg, &none), [250, 20, 30]));
        // Cut off: all of the model is left, and one point of space.
        let less = make(PictureLook { cut: true, ..small }, &none);
        let count = |i: &image::RgbaImage| i.pixels().filter(|p| p.0[3] > 0).count();
        assert!(count(&less) == count(&plain) && less.width() < 160 && less.height() < 160);
        assert!((0..less.width()).all(|x| less.get_pixel(x, 0).0[3] == 0) && (0..less.width()).any(|x| less.get_pixel(x, 1).0[3] > 0));
        assert_eq!(make(PictureLook { cut: true, ..small }, &sky).dimensions(), (160, 160), "a sky is not empty");
    }
    #[test]
    fn slower_gifs_last_longer() {
        use image::AnimationDecoder;
        /// Moves to the right, one step in each second.
        struct Slide;
        impl Motion for Slide {
            fn key(&self) -> u32 {
                1
            }
            fn length(&self) -> f32 {
                2.0
            }
            fn pose(&self, m: &Model, _: &Rest, t: f32) -> Vec<([f32; 3], [f32; 3])> {
                assert!((0.0..2.0).contains(&t), "{t}");
                m.verts.iter().map(|v| ([v.pos[0] + t.floor() * 30.0, v.pos[1], v.pos[2]], v.normal)).collect()
            }
        }
        let v = |x: f32, y: f32| crate::model::Vertex { pos: [x, y, 0.0], normal: [0.0, 0.0, -1.0], hsl: 960, alpha: 255, ..Default::default() };
        let part = crate::model::Part { material: -1, index: vec![0, 1, 2] };
        let s = Scene::new(Model { verts: vec![v(-50.0, 0.0), v(50.0, 0.0), v(0.0, 90.0)], parts: vec![part], ..Default::default() }, Default::default());
        let rest = Rest::new(&s.model);
        for speed in [0.25, 1.0, 2.0] {
            let how = GifLook { fps: 10, size: 60, speed, ..Default::default() };
            let d = gif(&s, Some((&Slide, &rest)), &Camera::default(), how, [9, 8, 7], &Default::default(), false, &Progress::default()).unwrap();
            let f = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(d)).unwrap().into_frames().collect_frames().unwrap();
            let n = (20.0 / speed) as usize;
            assert_eq!(f.len(), n);
            assert!(f[0].buffer() == f[n / 2 - 1].buffer() && f[0].buffer() != f[n / 2 + 1].buffer(), "the step comes in the middle");
        }
    }
    #[test]
    fn the_model_turns_or_the_camera() {
        use image::AnimationDecoder;
        let v = |x: f32, y: f32| crate::model::Vertex { pos: [x, y, 0.0], normal: [0.0, 0.0, -1.0], hsl: 960, alpha: 255, ..Default::default() };
        let part = crate::model::Part { material: -1, index: vec![0, 1, 2] };
        let s = Scene::new(Model { verts: vec![v(-60.0, 0.0), v(60.0, 0.0), v(0.0, 90.0)], parts: vec![part], ..Default::default() }, Default::default());
        let film = |spin, around: &Backdrop, transparent| {
            let how = GifLook { fps: 10, size: 120, spin, transparent, quality: GifQuality::Best, ..Default::default() };
            let d = gif(&s, None, &Camera { pitch: 0.4, yaw: 0.3, ..Default::default() }, how, [9, 8, 7], around, false, &Progress::default()).unwrap();
            image::codecs::gif::GifDecoder::new(std::io::Cursor::new(d)).unwrap().into_frames().collect_frames().unwrap()
        };
        let floor = Backdrop { grid: true, ..Default::default() };
        // The model itself looks the same both ways.
        let (a, b) = (film(false, &floor, true), film(true, &floor, true));
        assert!(a.len() == 40 && a.iter().zip(&b).all(|(a, b)| a.buffer() == b.buffer()));
        // Beside it, where no picture has the model, the floor turns or stands still.
        let near = |x: i32, y: i32| (-3..=3).flat_map(move |dx| (-3..=3).map(move |dy| (x + dx, y + dy))).filter(|(x, y)| (0..120).contains(x) && (0..120).contains(y));
        let model_there: Vec<bool> = (0..120 * 120).map(|i| a.iter().any(|f| f.buffer().get_pixel(i % 120, i / 120).0[3] > 0)).collect();
        let beside: Vec<_> = (0..120 * 120).map(|i| (i % 120, i / 120)).filter(|(x, y)| near(*x, *y).all(|(x, y)| !model_there[(y * 120 + x) as usize])).map(|(x, y)| (x as u32, y as u32)).collect();
        let moves = |f: &[image::Frame]| f.iter().filter(|x| beside.iter().any(|(px, py)| x.buffer().get_pixel(*px, *py).0.iter().zip(f[0].buffer().get_pixel(*px, *py).0).any(|(a, b)| a.abs_diff(b) > 12))).count();
        let (camera, model) = (film(false, &floor, false), film(true, &floor, false));
        assert!(moves(&camera) > 30 && moves(&model) == 0, "{} {} at {} points", moves(&camera), moves(&model), beside.len());
        assert!(model[0].buffer() != model[10].buffer());
    }
    #[test]
    fn runs_over_the_ground() {
        use image::AnimationDecoder;
        struct Still;
        impl Motion for Still {
            fn key(&self) -> u32 {
                1
            }
            fn length(&self) -> f32 {
                0.6
            }
            fn pose(&self, m: &Model, _: &Rest, _: f32) -> Vec<([f32; 3], [f32; 3])> {
                m.verts.iter().map(|v| (v.pos, v.normal)).collect()
            }
        }
        let v = |x: f32, y: f32| crate::model::Vertex { pos: [x, y, 0.0], normal: [0.0, 0.0, -1.0], hsl: 960, alpha: 255, ..Default::default() };
        let part = crate::model::Part { material: -1, index: vec![0, 1, 2] };
        let s = Scene::new(Model { verts: vec![v(-150.0, 0.0), v(150.0, 0.0), v(0.0, 500.0)], parts: vec![part], ..Default::default() }, Default::default());
        let rest = Rest::new(&s.model);
        let floor = Backdrop { grid: true, ..Default::default() };
        let film = |go, around: &Backdrop, transparent| {
            let how = GifLook { fps: 20, size: 120, go: (go, [0.0, -512.0 / 0.6]), transparent, ..Default::default() };
            let d = gif(&s, Some((&Still, &rest)), &Camera { pitch: 0.4, ..Default::default() }, how, [9, 8, 7], around, false, &Progress::default()).unwrap();
            image::codecs::gif::GifDecoder::new(std::io::Cursor::new(d)).unwrap().into_frames().collect_frames().unwrap()
        };
        let differ = |a: &image::Frame, b: &image::Frame| a.buffer().pixels().zip(b.buffer().pixels()).filter(|(a, b)| a != b).count();
        // The ground moves, a little with each picture and also from the last to the first.
        let f = film(Travel::Across, &floor, false);
        assert_eq!(f.len(), 12);
        assert!((0..12).all(|i| differ(&f[i], &f[(i + 1) % 12]) > 50));
        assert!(film(Travel::Spot, &floor, false).windows(2).all(|w| differ(&w[0], &w[1]) == 0));
        // Turning while it runs: in a circle, without a jump at the end.
        let how = GifLook { fps: 20, size: 120, go: (Travel::Across, [0.0, -512.0 / 0.6]), turn: true, spin: true, turn_seconds: 3.0, ..Default::default() };
        let d = gif(&s, Some((&Still, &rest)), &Camera { pitch: 0.4, ..Default::default() }, how, [9, 8, 7], &floor, false, &Progress::default()).unwrap();
        let f = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(d)).unwrap().into_frames().collect_frames().unwrap();
        let steps: Vec<_> = (0..f.len()).map(|i| differ(&f[i], &f[(i + 1) % f.len()])).collect();
        assert!(steps.iter().all(|s| *s > 50) && steps[f.len() - 1] < steps.iter().max().unwrap() * 3 / 2, "{steps:?}");
        // It comes and goes.
        let f = film(Travel::Past, &Backdrop::default(), true);
        let seen: Vec<_> = f.iter().map(|f| f.buffer().pixels().filter(|p| p.0[3] > 0).count()).collect();
        assert!(seen.iter().max().unwrap() > &300 && *seen.last().unwrap() == 0, "{seen:?}");
    }
    /// Pictures with only the changes look like the whole ones.
    #[test]
    fn changes_add_up() {
        let mut seen = vec![];
        let mut shown = vec![[0u8; 3]; 40 * 30];
        for k in 0..5usize {
            let mut img = Img::new(40, 30);
            for (n, p) in img.px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (x, y) = (n % 40, n / 40);
                *p = if (5 + k * 3..12 + k * 3).contains(&x) && (8..20).contains(&y) { [200, (x * 6) as u8, (y * 8) as u8, 255] } else { [30, 31, 32, 255] };
            }
            let p = Palette::new(std::slice::from_ref(&img), Some([30, 31, 32]), 255);
            let index = p.index(&img, true);
            let f = changes(&mut seen, &img, &p, true, index);
            assert!(k == 0 || f.width < 14 && f.height == 12 && f.top == 8);
            for (n, i) in f.buffer.iter().enumerate().filter(|i| Some(*i.1) != f.transparent) {
                shown[(f.top as usize + n / f.width as usize) * 40 + f.left as usize + n % f.width as usize] = p.colour(*i);
            }
            assert!(shown == seen && shown.iter().zip(img.px.as_chunks::<4>().0).all(|(a, b)| (0..3).all(|c| a[c].abs_diff(b[c]) < 14)));
        }
    }
    #[test]
    fn gif_follows_the_settings() {
        use image::AnimationDecoder;
        let v = |x: f32, y: f32, hsl| crate::model::Vertex { pos: [x, y, 0.0], normal: [0.3, 0.2, -1.0], hsl, alpha: 255, ..Default::default() };
        let part = crate::model::Part { material: -1, index: vec![0, 1, 2] };
        let s = Scene::new(Model { verts: vec![v(-50.0, 0.0, 960), v(50.0, 0.0, 22000), v(0.0, 90.0, 44000)], parts: vec![part], ..Default::default() }, Default::default());
        // The best ones keep colours of earlier pictures, so more than 256 can be seen at once.
        for (quality, most) in [(GifQuality::Small, 64), (GifQuality::Normal, 256), (GifQuality::Best, 90 * 90)] {
            let (how, p) = (GifLook { fps: 10, size: 90, quality, ..Default::default() }, Progress::default());
            let make = |p: &Progress| gif(&s, None, &Camera::default(), how, [9, 8, 7], &Default::default(), false, p);
            let d = make(&p).unwrap();
            assert!(p.done.load(Relaxed) == 40 && p.total.load(Relaxed) == 40);
            p.cancel.store(true, Relaxed);
            assert!(make(&p).is_err(), "can be stopped");
            let f = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(d)).unwrap().into_frames().collect_frames().unwrap();
            assert_eq!(f.len(), (crate::particles::LOOP * 10.0).round() as usize);
            for f in &f {
                let seen: std::collections::HashSet<_> = f.buffer().pixels().map(|p| p.0).collect();
                assert!(f.buffer().dimensions() == (90, 90) && seen.len() <= most && seen.contains(&[9, 8, 7, 255]), "{quality:?} {}", seen.len());
            }
        }
    }
    /// The files are the same as those of version 1.23.0.
    #[test]
    fn gifs_as_ever() {
        let v = |x: f32, y: f32, hsl| crate::model::Vertex { pos: [x, y, 0.0], normal: [0.3, 0.2, -1.0], hsl, alpha: 255, ..Default::default() };
        let part = crate::model::Part { material: -1, index: vec![0, 1, 2] };
        let s = Scene::new(Model { verts: vec![v(-50.0, 0.0, 960), v(50.0, 0.0, 22000), v(0.0, 90.0, 44000)], parts: vec![part], ..Default::default() }, Default::default());
        let floor = Backdrop { floor: Some(std::sync::Arc::new(crate::backdrop::Floor::Plain([120, 110, 90]))), sky: None, grid: true };
        // Another computer may round differently while it draws; then there is nothing to compare.
        let drawn = (0..40).fold(0, |c, i| {
            let cam = Camera { yaw: Camera::default().yaw + i as f32 / 40.0 * std::f32::consts::TAU, ..Default::default() };
            let mut img = s.render(90, 90, &cam, 2);
            floor.paint(&mut img, &s, &cam);
            crc32fast::hash(&img.px) ^ u32::rotate_left(c, 1)
        });
        let mut all = vec![];
        for (quality, _, _) in GifQuality::ALL {
            for (transparent, repeat, fps) in [(false, true, 10), (true, true, 10), (false, false, 15)] {
                let how = GifLook { fps, size: 90, quality, transparent, repeat, turn_seconds: 1.3, ..Default::default() };
                all.push(crc32fast::hash(&gif(&s, None, &Camera::default(), how, [9, 8, 7], &floor, false, &Progress::default()).unwrap()));
            }
        }
        const DRAWN: u32 = 0x7a67_1e69;
        const FILES: [u32; 9] = [0xb70d_aa73, 0x66e8_6d7d, 0x72be_c8cf, 0x2fbb_424c, 0x7bf5_9502, 0x3be3_d414, 0xb62f_e07f, 0xbd29_0ce4, 0x4fd3_bf63];
        if drawn != DRAWN {
            println!("drawn differently here ({drawn:#x}), files are {all:#x?}");
            return;
        }
        assert_eq!(all, FILES);
    }
    #[test]
    fn names_work_everywhere() {
        assert_eq!(safe_name("Who? What: \"A/B\"."), "Who_ What_ _A_B_");
        assert_eq!(safe_name("con.txt"), "_con.txt");
        assert_eq!(safe_name("COMBAT"), "COMBAT");
        assert_eq!(file_name(5, "  ", "png"), "5.png");
    }
}
