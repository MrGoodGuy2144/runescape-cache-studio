//! Models from and for other programs.
use super::forge::{check, pack};
use super::Raw;
use crate::model::{Model, hsl_to_rgb};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::collections::HashMap;
use std::fmt::Write;

/// A file of the add-on. Only the pose it was saved in: `animVertices` has the others.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Blender {
    use_vertex_colours: bool,
    /// In 1/128 of a tile: east, down, north.
    vertices: Option<Vec<Vec<f64>>>,
    faces: Option<Vec<Vec<i64>>>,
    vertex_colours: Option<Vec<Vec<f64>>>,
    /// Three for each face.
    vertex_colour_index: Option<Vec<i64>>,
    face_colours: Option<Vec<Vec<f64>>>,
    face_colour_index: Option<Vec<i64>>,
}

/// The JSON file of the plugin's add-on for Blender.
pub fn blender(d: &[u8]) -> Result<Raw> {
    let b: Blender = serde_json::from_slice(d).context("this is not a model of the Blender add-on")?;
    let (Some(verts), Some(faces)) = (b.vertices, b.faces) else { bail!("this is not a model of the Blender add-on: it has no vertices or faces") };
    let verts = verts.iter().enumerate().map(|(i, v)| match v[..] {
        [x, y, z] => Ok([x * 4.0, -y * 4.0, z * 4.0].map(|v| v as f32)),
        _ => bail!("corner {i} needs three numbers"),
    });
    let verts = verts.collect::<Result<Vec<_>>>()?;
    // Down becomes up, which turns every face round, so two of its corners change places.
    const ORDER: [usize; 3] = [0, 2, 1];
    let triangles = faces.iter().enumerate().map(|(i, f)| {
        ensure!(f.len() == 3, "face {i} has {} corners instead of three", f.len());
        let f = ORDER.map(|k| u32::try_from(f[k]).ok().filter(|v| (*v as usize) < verts.len()));
        match f {
            [Some(a), Some(b), Some(c)] => Ok([a, b, c]),
            _ => bail!("face {i} refers to a corner that does not exist"),
        }
    });
    let triangles = triangles.collect::<Result<Vec<_>>>()?;
    let (list, index, each) = if b.use_vertex_colours { (b.vertex_colours, b.vertex_colour_index, 3) } else { (b.face_colours, b.face_colour_index, 1) };
    let list = list.unwrap_or_default().iter().enumerate().map(|(i, c)| colour(c).with_context(|| format!("colour {i}"))).collect::<Result<Vec<_>>>()?;
    let index = index.unwrap_or_default();
    ensure!(index.len() >= triangles.len() * each, "{} faces need {} colours, but there are {}", triangles.len(), triangles.len() * each, index.len());
    let find = |at: usize| usize::try_from(index[at]).ok().and_then(|i| list.get(i)).copied().with_context(|| format!("face {} refers to a colour that does not exist", at / each));
    let (mut colours, mut alpha) = (vec![], vec![]);
    for i in 0..triangles.len() {
        let mut c = [(0, 0); 3];
        for (to, k) in c.iter_mut().zip(ORDER) {
            *to = find(if each == 3 { i * 3 + k } else { i })?;
        }
        colours.push(c.map(|c| c.0));
        alpha.push((c.iter().map(|c| c.1 as u32).sum::<u32>() / 3) as u8);
    }
    let r = Raw { verts, faces: triangles, colours, alpha };
    check(&r)?;
    Ok(r)
}
/// Hue (the other way round), lightness, saturation and how solid it is, all from 0 to 1.
fn colour(c: &[f64]) -> Result<(u16, u8)> {
    let (h, l, s, a) = match *c {
        [h, l, s] => (h, l, s, 1.0),
        [h, l, s, a, ..] => (h, l, s, a),
        _ => bail!("has {} numbers instead of four", c.len()),
    };
    ensure!([h, l, s, a].iter().all(|x| x.is_finite()), "is not a number");
    let to = |v: f64, most: f64| (v.clamp(0.0, 1.0) * most) as u16;
    let hue = (63.0 - h.clamp(0.0, 1.0) * 63.0) as u16;
    Ok((pack(hue, to(s, 7.0), to(l, 127.0)), (a.clamp(0.0, 1.0) * 255.0).round() as u8))
}

/// OBJ with colours at the corners.
pub fn obj(m: &Model, pose: Option<&[([f32; 3], [f32; 3])]>) -> Result<Vec<u8>> {
    if let Some(p) = pose {
        ensure!(p.len() == m.verts.len(), "this pose belongs to another model");
    }
    // One tile is one unit. The game is left-handed, OBJ right-handed: mirror z.
    let flip = |p: [f32; 3], k: f32| [p[0] * k, p[1] * k, -p[2] * k];
    let (mut corners, mut normals, mut faces) = (String::new(), String::new(), String::new());
    let (mut known, mut ways): (HashMap<([u32; 3], u16), usize>, HashMap<[u32; 3], usize>) = Default::default();
    let mut n = 0;
    for (i, p) in m.parts.iter().enumerate() {
        let name = if p.material < 0 { "plain".to_string() } else { format!("material_{}", p.material) };
        writeln!(faces, "g part_{}_{name}", i + 1)?;
        for t in p.index.as_chunks::<3>().0 {
            let mut at = [[0; 2]; 3];
            for (to, k) in at.iter_mut().zip([0, 2, 1]) {
                let v = &m.verts[t[k] as usize];
                let (pos, normal) = pose.map_or((v.pos, v.normal), |p| p[t[k] as usize]);
                ensure!(pos.iter().chain(&normal).all(|x| x.is_finite()), "this model has corners without a place");
                let next = known.len() + 1;
                let a = *known.entry((pos.map(f32::to_bits), v.hsl)).or_insert(next);
                if a == next {
                    let ([x, y, z], [r, g, b]) = (flip(pos, 1.0 / 512.0), hsl_to_rgb(v.hsl));
                    writeln!(corners, "v {x:.6} {y:.6} {z:.6} {r:.4} {g:.4} {b:.4}")?;
                }
                let l = normal.iter().map(|x| x * x).sum::<f32>().sqrt();
                let w = if l > 1e-3 { flip(normal, 1.0 / l) } else { [0.0, 1.0, 0.0] };
                let next = ways.len() + 1;
                let b = *ways.entry(w.map(f32::to_bits)).or_insert(next);
                if b == next {
                    writeln!(normals, "vn {:.4} {:.4} {:.4}", w[0], w[1], w[2])?;
                }
                *to = [a, b];
            }
            let [a, b, c] = at;
            writeln!(faces, "f {}//{} {}//{} {}//{}", a[0], a[1], b[0], b[1], c[0], c[1])?;
            n += 1;
        }
    }
    ensure!(n > 0, "this model has nothing to draw");
    Ok(format!("# RuneScape Cache Studio, one unit is one game tile\n{corners}{normals}{faces}").into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::forge::from_raw;

    /// A triangle on the ground seen from above, in the numbers of the add-on.
    const FLAT: &str = r#"{"useVertexColours": false, "vertices": [[0,0,0],[0,0,128],[128,-64,0]], "faces": [[0,1,2]],
        "faceColours": [[0.5, 0.5, 1.0, 1.0], [0.0, 0.25, 0.0, 0.5]], "faceColourIndex": [1], "vertexColours": [], "vertexColourIndex": [],
        "priorities": [0], "clientTicks": [0], "animVertices": [[[9,9,9]]]}"#;

    #[test]
    fn from_blender() {
        let r = blender(FLAT.as_bytes()).unwrap();
        assert_eq!(r.verts, [[0.0; 3], [0.0, 0.0, 512.0], [512.0, 256.0, 0.0]]);
        assert_eq!((r.faces[0], r.colours[0], r.alpha[0]), ([0, 2, 1], [pack(63, 0, 31); 3], 128));
        let many = FLAT.replace("\"useVertexColours\": false", "\"useVertexColours\": true").replace("\"vertexColours\": []", "\"vertexColours\": [[1,0,0,1],[0.5,0.5,0.5,1],[0,1,1,0]]").replace("\"vertexColourIndex\": []", "\"vertexColourIndex\": [0,1,2]");
        let r = blender(many.as_bytes()).unwrap();
        // The colours change places with their corners.
        assert_eq!((r.colours[0], r.alpha[0]), ([pack(0, 0, 0), pack(63, 7, 127), pack(31, 3, 63)], 170));
    }
    #[test]
    fn faces_look_outwards() {
        // The top of a box. In the old game's numbers up is less than nothing, and
        // (b - a) x (c - a) looks away from the solid: here it is 0, -100, 0. The plugin's own OBJ
        // export says the same: it turns the model over and leaves the order of the corners alone.
        let r = blender(br#"{"vertices": [[0,-10,0],[10,-10,0],[0,-10,10]], "faces": [[0,1,2]], "faceColours": [[0,0,0,1]], "faceColourIndex": [0]}"#).unwrap();
        assert_eq!(from_raw(&r).unwrap().verts[0].normal, [0.0, 1.0, 0.0]);
    }
    #[test]
    fn broken_files() {
        for (from, to) in [
            ("[0,1,2]", "[0,1,3]"),
            ("[0,1,2]", "[0,1,-1]"),
            ("[0,1,2]", "[0,1]"),
            ("[0,1,2]", "[0,1,2.5]"),
            ("[0,0,128]", "[0,0]"),
            ("[0,0,128]", "[0,0,1e300]"),
            ("[0,0,128]", "[0,0,null]"),
            ("\"faceColourIndex\": [1]", "\"faceColourIndex\": [2]"),
            ("\"faceColourIndex\": [1]", "\"faceColourIndex\": [-1]"),
            ("\"faceColourIndex\": [1]", "\"faceColourIndex\": []"),
            ("[0.0, 0.25, 0.0, 0.5]", "[0.0]"),
            ("\"faces\": [[0,1,2]]", "\"faces\": []"),
            ("\"faces\"", "\"other\""),
            ("\"vertices\"", "\"other\""),
            ("}", ""),
        ] {
            let bad = FLAT.replace(from, to);
            assert_ne!(bad, FLAT);
            let e = format!("{:#}", blender(bad.as_bytes()).map(|_| ()).expect_err(to));
            assert!(e.len() > 10, "{e}");
        }
        assert!(blender(b"").is_err() && blender(&[0xff, 0, 1]).is_err());
        let strange = FLAT.replace("[0.0, 0.25, 0.0, 0.5]", "[-3.0, 9.0, 2.0, 7.0]");
        assert!(blender(strange.as_bytes()).is_ok(), "colours out of range are cut off");
        // Lists from a saved scene are not trusted either.
        for r in [Raw { verts: vec![[0.0; 3]], faces: vec![[0, 0, 5]], ..Default::default() }, Raw { verts: vec![[f32::NAN; 3]], faces: vec![[0; 3]], ..Default::default() }, Raw { verts: vec![[0.0; 3]], faces: vec![[0; 3]], colours: vec![[1; 3]; 2], ..Default::default() }] {
            assert!(from_raw(&r).is_err());
        }
    }
    #[test]
    fn to_obj() {
        let m = from_raw(&blender(FLAT.as_bytes()).unwrap()).unwrap();
        let text = String::from_utf8(obj(&m, None).unwrap()).unwrap();
        let of = |t: &str, start: &str| t.lines().filter(|l| l.starts_with(start)).map(String::from).collect::<Vec<_>>();
        let v = of(&text, "v ");
        assert_eq!(v.len(), 3);
        assert_eq!(v[0].split(' ').count(), 7);
        assert!(v.iter().any(|v| v.starts_with("v 1.000000 0.500000 -0.000000") || v.starts_with("v 1.000000 0.500000 0.000000")) && v.iter().any(|v| v.contains(" -1.000000 ")), "{v:?}");
        assert_eq!(of(&text, "f "), ["f 1//1 2//1 3//1"]);
        // Its faces look where its normals do, also in the mirrored world of these files.
        let p: Vec<Vec<f32>> = v.iter().map(|v| v.split(' ').skip(1).take(3).map(|x| x.parse().unwrap()).collect()).collect();
        let n: Vec<f32> = of(&text, "vn ")[0].split(' ').skip(1).map(|x| x.parse().unwrap()).collect();
        let (a, b): (Vec<f32>, Vec<f32>) = ((0..3).map(|i| p[1][i] - p[0][i]).collect(), (0..3).map(|i| p[2][i] - p[0][i]).collect());
        let g = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        assert!((0..3).map(|i| g[i] * n[i]).sum::<f32>() > 0.0);
        let pose: Vec<_> = m.verts.iter().map(|v| (v.pos.map(|x| x + 512.0), v.normal)).collect();
        assert!(of(std::str::from_utf8(&obj(&m, Some(&pose)).unwrap()).unwrap(), "v ")[0].starts_with("v 1.000000 1.000000 -1.000000"));
        assert!(obj(&m, Some(&pose[1..])).is_err() && obj(&Model::default(), None).is_err());
    }
}
