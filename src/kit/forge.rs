//! Makes one model of several parts.
use super::{Forged, Light, Part, Raw, Shape, Source};
use crate::cache::{Cache, Kind, num};
use crate::model::{Model, Vertex};
use crate::outfit::{self, Wardrobe};
use anyhow::{Context, Error, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, Weak};

/// Units of 1/128 of a tile.
const FINE: f32 = 4.0;
/// Material of what has only plain colours, in the swaps of a part.
pub const PLAIN: u16 = u16::MAX;
/// How far each part lies above the one before with `Forged::priority`, and the most it can be.
const ABOVE: (f32, f32) = (0.75, 15.0);

/// Lights to start from, as the plugin has them.
pub const LIGHTS: [(&str, Light); 5] = [
    ("None", light(128.0, 4000.0, [-50.0, 10.0, -50.0])),
    ("Default", light(64.0, 768.0, [-50.0, 10.0, -50.0])),
    ("Actor", light(64.0, 850.0, [-30.0, 50.0, -30.0])),
    ("SpotAnim", light(64.0, 850.0, [-50.0, 75.0, -50.0])),
    ("Dynamic", light(100.0, 850.0, [-10.0, 10.0, -10.0])),
];
/// From the numbers of the old game: there more contrast is a weaker sun.
const fn light(ambient: f32, contrast: f32, from: [f32; 3]) -> Light {
    Light { ambient: ambient / 64.0, sun: 768.0 / contrast, from }
}

/// All parts that are not hidden as one model, in units with the feet at 0.
pub fn forge(c: &Cache, f: &Forged) -> Result<Model> {
    let (m, bad) = build(f, &mut |s| shape(c, s).map(Arc::new));
    if let Some((_, e)) = bad.into_iter().next() {
        return Err(e);
    }
    ensure!(!m.parts.is_empty() || !m.emitters.is_empty(), "nothing to forge: add a part, or show a hidden one");
    Ok(m)
}
/// The same with the models from elsewhere, without the parts that cannot be read: those are listed
/// with their place.
pub fn build(f: &Forged, load: &mut dyn FnMut(&Shape) -> Result<Arc<Model>>) -> (Model, Vec<(usize, Error)>) {
    let (mut list, mut bad) = (vec![], vec![]);
    for (i, p) in f.parts.iter().enumerate().filter(|(_, p)| !p.hidden) {
        match load(&p.shape) {
            Ok(m) => list.push((p, m)),
            Err(e) => bad.push((i, e.context(format!("part {} ({})", i + 1, p.name)))),
        }
    }
    let mut whole = Model { scenery: !list.is_empty() && list.iter().all(|l| l.1.scenery), ..Default::default() };
    let (mut places, mut riders) = (vec![], vec![]);
    for (i, (p, m)) in list.iter().enumerate() {
        let mut m = Model::clone(m);
        swap(&mut m, &p.colours, &p.materials);
        place(&mut m, p);
        if f.priority {
            raise(&mut m, (i as f32 * ABOVE.0).min(ABOVE.1));
        }
        // Parts of the same thing must hang together when it moves. Others only touch by chance.
        let at = (p.tiles, p.fine, p.scale, p.turn);
        let own: Option<Vec<u16>> = (!places.contains(&at)).then(|| m.verts.iter().map(|v| v.bone).collect());
        let first = whole.verts.len();
        // The light as well, just like `Cache::config_model` does it.
        if own.is_some() || m.scenery { whole.merge(m) } else { whole.join(m) }
        if let Some(b) = own {
            whole.verts[first..].iter_mut().zip(b).for_each(|(v, b)| v.bone = b);
        }
        places.push(at);
        if let Some(n) = p.rides {
            riders.push((first..whole.verts.len(), n));
        }
    }
    hang(&mut whole, &riders);
    let k = if f.scale.is_finite() { f.scale.abs() } else { 1.0 };
    whole.verts.iter_mut().for_each(|v| v.pos = v.pos.map(|x| x * k));
    (whole, bad)
}

/// So many bones can be chosen for a part that hangs on others.
pub const SPOTS: u8 = 6;
/// Ties whole pieces to one bone each of all the rest: the one with most of what is close to them.
fn hang(m: &mut Model, riders: &[(std::ops::Range<usize>, u8)]) {
    if riders.is_empty() {
        return;
    }
    let mut used = vec![false; m.verts.len()];
    m.parts.iter().flat_map(|p| &p.index).for_each(|i| used[*i as usize] = true);
    let body: Vec<Vertex> = m.verts.iter().enumerate().filter(|(i, _)| used[*i] && !riders.iter().any(|r| r.0.contains(i))).map(|v| *v.1).collect();
    for (all, n) in riders {
        let own: Vec<[f32; 3]> = all.clone().filter(|i| used[*i]).map(|i| m.verts[i].pos).collect();
        let far = |a: [f32; 3], b: [f32; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>();
        // Bones of both kinds of animations, and how much of them is close.
        let (mut old, mut new) = (BTreeMap::<u16, f32>::new(), BTreeMap::<u16, f32>::new());
        for p in own.iter().step_by(own.len() / 400 + 1) {
            let near = |f: &dyn Fn(&Vertex) -> bool| body.iter().filter(|v| f(v)).map(|v| (far(v.pos, *p), v)).min_by(|a, b| a.0.total_cmp(&b.0));
            let weight = |d: f32| 1.0 / (d + 64.0);
            if let Some((d, v)) = near(&|v| v.bone > 0) {
                *old.entry(v.bone).or_default() += weight(d);
            }
            if let Some((d, v)) = near(&|v| v.skin[0].1 > 0) {
                v.skin.iter().filter(|s| s.1 > 0).for_each(|s| *new.entry(s.0).or_default() += weight(d) * s.1 as f32);
            }
        }
        let pick = |l: BTreeMap<u16, f32>| {
            let mut l: Vec<_> = l.into_iter().collect();
            l.sort_by(|a, b| b.1.total_cmp(&a.1));
            (!l.is_empty()).then(|| l[*n as usize % l.len()].0)
        };
        let (old, new) = (pick(old), pick(new));
        for v in &mut m.verts[all.clone()] {
            v.bone = old.unwrap_or(0);
            v.skin = [(new.unwrap_or(0), if new.is_some() { 255 } else { 0 }), (0, 0), (0, 0), (0, 0)];
        }
    }
}

/// The model of a part, before anything is done to it.
pub fn shape(c: &Cache, s: &Shape) -> Result<Model> {
    match s {
        Shape::Model(id) | Shape::Thing(Source::Model(id)) => c.model(*id),
        Shape::Mesh(r) => from_raw(r),
        Shape::Thing(s) => match s {
            Source::Person(l) => Ok(outfit::model(c, &*wardrobe(c)?, l)?.0),
            Source::Forged(_) => bail!("a forged model cannot be a part of another one"),
            s => kind(s).map(|(k, id)| c.config_model(k, id)).context("this has no model")?,
        },
    }
}
fn kind(s: &Source) -> Option<(Kind, u32)> {
    Some(match s {
        Source::Item(i) => (Kind::Item, *i),
        Source::Npc(i) => (Kind::Npc, *i),
        Source::Object(i) => (Kind::Object, *i),
        Source::Effect(i) => (Kind::Effect, *i),
        _ => return None,
    })
}
/// The clothes of a cache. Reading them takes a moment, so the last ones are kept.
pub fn wardrobe(c: &Cache) -> Result<outfit::Shared> {
    static LAST: Mutex<Option<(Weak<dyn crate::source::Source>, outfit::Shared)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, w)) = last.as_ref().filter(|l| l.0.upgrade().is_some_and(|s| Arc::ptr_eq(&s, &c.src))) {
        return Ok(w.clone());
    }
    let w = Arc::new(Wardrobe::load(c)?);
    *last = Some((Arc::downgrade(&c.src), w.clone()));
    Ok(w)
}

fn number(material: i32) -> u16 {
    u16::try_from(material).unwrap_or(PLAIN)
}
fn swap(m: &mut Model, colours: &[(u16, u16)], materials: &[(u16, u16)]) {
    m.recolour(colours, &[]);
    for p in &mut m.parts {
        if let Some((_, to)) = materials.iter().find(|x| x.0 == number(p.material)) {
            p.material = if *to == PLAIN { -1 } else { *to as i32 };
        }
    }
}
/// First turned, around x, then z, then y. Then made larger along the axes of the world, then moved.
fn place(m: &mut Model, p: &Part) {
    let r = turned(p.turn);
    let s = p.scale.map(|s| s as f32 / 128.0);
    let by: [f32; 3] = std::array::from_fn(|i| p.tiles[i] as f32 * crate::world::TILE + p.fine[i] as f32 * FINE);
    let mirrored = s.iter().filter(|s| **s < 0.0).count() % 2 == 1;
    for v in &mut m.verts {
        let q = times(&r, v.pos);
        v.pos = std::array::from_fn(|i| q[i] * s[i] + by[i]);
        let n = times(&r, v.normal);
        let long = length(n);
        if long < 1e-6 {
            continue;
        }
        // What gets longer along an axis looks less along it.
        let to: [f32; 3] = std::array::from_fn(|i| n[i] * if s[i] < 0.0 { -1.0 } else { 1.0 } * (s[(i + 1) % 3] * s[(i + 2) % 3]).abs());
        let l = length(to);
        // Pressed flat, some look nowhere: those stay as they are.
        let k = if l > 1e-9 { long / l } else { 1.0 };
        let to = if l > 1e-9 { to } else { n };
        v.normal = to.map(|x| x * if p.invert { -k } else { k });
    }
    if mirrored != p.invert {
        m.parts.iter_mut().for_each(|p| p.index.as_chunks_mut::<3>().0.iter_mut().for_each(|t| t.swap(1, 2)));
    }
    if mirrored {
        // Or the sparks would fly the other way.
        m.emitters.iter_mut().for_each(|e| e.at.swap(1, 2));
    }
}
type Turn = [[f32; 3]; 3];
fn times(m: &Turn, v: [f32; 3]) -> [f32; 3] {
    m.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
}
/// Up goes to the north, north to the east, and up to the east.
fn turned([x, y, z]: [f32; 3]) -> Turn {
    let of = |d: f32| {
        let d = if d.is_finite() { d.rem_euclid(360.0) } else { 0.0 };
        // Quarters exactly, so that what fitted together still does.
        match d {
            0.0 => (0.0, 1.0),
            90.0 => (1.0, 0.0),
            180.0 => (0.0, -1.0),
            270.0 => (-1.0, 0.0),
            d => d.to_radians().sin_cos(),
        }
    };
    let ((sx, cx), (sy, cy), (sz, cz)) = (of(x), of(y), of(z));
    let x = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
    let y = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
    let z = [[cz, sz, 0.0], [-sz, cz, 0.0], [0.0, 0.0, 1.0]];
    let mul = |a: &Turn, b: &Turn| -> Turn { std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum())) };
    mul(&y, &mul(&z, &x))
}
fn length(v: [f32; 3]) -> f32 {
    v.iter().map(|x| x * x).sum::<f32>().sqrt()
}
fn less(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
/// Everything a little outwards, corners at the same place in the same direction.
fn raise(m: &mut Model, by: f32) {
    if by == 0.0 {
        return;
    }
    let key = |v: &Vertex| v.pos.map(f32::to_bits);
    let mut way: HashMap<[u32; 3], [f32; 3]> = HashMap::new();
    for v in &m.verts {
        let w = way.entry(key(v)).or_default();
        (0..3).for_each(|i| w[i] += v.normal[i]);
    }
    for v in &mut m.verts {
        let w = way[&key(v)];
        let l = length(w);
        if l > 1e-3 {
            v.pos = std::array::from_fn(|i| v.pos[i] + w[i] / l * by);
        }
    }
}
/// The packed colour that comes nearest.
pub fn rgb_to_hsl(c: [f32; 3]) -> u16 {
    let c = c.map(|x| if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.0 });
    let (hi, lo) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    let (l, d) = ((hi + lo) / 2.0, hi - lo);
    let (mut h, mut s) = (0.0, 0.0);
    if d > 1e-5 {
        s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-5);
        h = match hi {
            x if x == c[0] => (c[1] - c[2]) / d,
            x if x == c[1] => (c[2] - c[0]) / d + 2.0,
            _ => (c[0] - c[1]) / d + 4.0,
        };
        h = (h / 6.0).rem_euclid(1.0);
    }
    pack((h * 63.0).round() as u16, (s.min(1.0) * 7.0).round() as u16, (l * 127.0).round() as u16)
}
pub fn pack(h: u16, s: u16, l: u16) -> u16 {
    h.min(63) << 10 | s.min(7) << 7 | l.min(127)
}
/// Hue up to 63, saturation up to 7, lightness up to 127.
pub fn unpack(c: u16) -> [u16; 3] {
    [c >> 10, c >> 7 & 7, c & 127]
}
/// The colours and the materials something is drawn with and how many triangles have them, most used
/// first. No material is `PLAIN`.
pub fn colours_of(m: &Model) -> [Vec<(u16, usize)>; 2] {
    let mut all: [BTreeMap<u16, usize>; 2] = Default::default();
    for p in &m.parts {
        *all[1].entry(number(p.material)).or_default() += p.index.len() / 3;
        for t in p.index.as_chunks::<3>().0 {
            let c = t.map(|i| m.verts[i as usize].hsl);
            for (_, x) in c.iter().enumerate().filter(|(i, x)| !c[..*i].contains(x)) {
                *all[0].entry(*x).or_default() += 1;
            }
        }
    }
    all.map(|a| {
        let mut v: Vec<_> = a.into_iter().collect();
        v.sort_by_key(|x| std::cmp::Reverse(x.1));
        v
    })
}

/// A model from numbers that may come from anywhere.
pub fn from_raw(r: &Raw) -> Result<Model> {
    check(r)?;
    let at = |i: u32| r.verts[i as usize];
    // Edges stay sharp, round things round: only faces that look about the same way share a light.
    let faces: Vec<[f32; 3]> = r.faces.iter().map(|f| cross(less(at(f[1]), at(f[0])), less(at(f[2]), at(f[0])))).collect();
    let mut around: Vec<Vec<u32>> = vec![vec![]; r.verts.len()];
    r.faces.iter().enumerate().for_each(|(n, f)| f.iter().for_each(|i| around[*i as usize].push(n as u32)));
    let mut known: HashMap<(u32, u16, u8, [u32; 3]), u32> = HashMap::new();
    let mut m = Model::default();
    let mut index = Vec::with_capacity(r.faces.len() * 3);
    for (n, f) in r.faces.iter().enumerate() {
        let (own, alpha) = (faces[n], r.alpha.get(n).copied().unwrap_or(255));
        for (k, i) in f.iter().enumerate() {
            let near = &around[*i as usize];
            let mut sum = [0.0f32; 3];
            for o in near.iter().map(|o| faces[*o as usize]) {
                let dot: f32 = (0..3).map(|a| o[a] * own[a]).sum();
                if near.len() > 64 || dot >= 0.45 * length(o) * length(own) {
                    (0..3).for_each(|a| sum[a] += o[a]);
                }
            }
            let l = length(sum);
            let normal = if l > 0.0 && l.is_finite() { sum.map(|x| x / l) } else { [0.0; 3] };
            let hsl = r.colours.get(n).map_or(0, |c| c[k]);
            index.push(*known.entry((*i, hsl, alpha, normal.map(f32::to_bits))).or_insert_with(|| {
                m.verts.push(Vertex { pos: at(*i), normal, hsl, alpha, ..Default::default() });
                m.verts.len() as u32 - 1
            }));
        }
    }
    // Faces that let light through are drawn apart from the others, and those nobody sees not at all.
    let (mut solid, mut glass) = (vec![], vec![]);
    for t in index.as_chunks::<3>().0 {
        match m.verts[t[0] as usize].alpha {
            0 => {}
            1..250 => glass.extend(t),
            _ => solid.extend(t),
        }
    }
    m.parts = [solid, glass].into_iter().filter(|i| !i.is_empty()).map(|index| crate::model::Part { material: -1, index }).collect();
    Ok(m)
}
/// Whether all numbers of an imported model fit together.
pub fn check(r: &Raw) -> Result<()> {
    ensure!(!r.verts.is_empty() && !r.faces.is_empty(), "this model has no faces");
    ensure!(r.verts.len() <= 4_000_000 && r.faces.len() <= 4_000_000, "this model is too large");
    ensure!(r.verts.iter().flatten().all(|x| x.is_finite() && x.abs() < 1e7), "a corner of this model is much too far away");
    if let Some(f) = r.faces.iter().position(|f| f.iter().any(|i| *i as usize >= r.verts.len())) {
        bail!("face {f} refers to a corner that does not exist");
    }
    ensure!(r.colours.is_empty() || r.colours.len() == r.faces.len(), "{} faces, but colours for {}", r.faces.len(), r.colours.len());
    ensure!(r.alpha.is_empty() || r.alpha.len() == r.faces.len(), "{} faces, but transparency for {}", r.faces.len(), r.alpha.len());
    Ok(())
}

fn numbers(v: Option<&Value>) -> Vec<u32> {
    v.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64).map(|x| x as u32).collect()
}
fn pairs(m: &Map<String, Value>, k: &str) -> Vec<(u16, u16)> {
    let one = |v: &Value| Some((v["from"].as_u64()? as u16, v["to"].as_u64()? as u16));
    m.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(one).collect()).unwrap_or_default()
}
/// The properties that tell what something is made of, and its models. Follows `Cache::config_model`.
fn made_of(c: &Cache, kind: Kind, id: u32, depth: u8) -> Result<(Map<String, Value>, Vec<u32>)> {
    let m = c.config(kind, id)?;
    let mut ids: Vec<u32> = match kind {
        Kind::Object => {
            let all = m.get("models").and_then(Value::as_array).map_or(&[][..], |a| a);
            all.iter().find(|g| g["shape"] == 10).or(all.first()).map(|g| numbers(g.get("models"))).unwrap_or_default()
        }
        _ => num(&m, "model").into_iter().chain(numbers(m.get("models"))).collect(),
    };
    if ids.is_empty() && depth < 3 {
        let of = ["note_of", "lent_of", "bound_of", "shard_of"].iter().filter(|_| kind == Kind::Item).find_map(|k| num(&m, k));
        if let Some(f) = of {
            return made_of(c, kind, f, depth + 1);
        }
        for f in crate::stages::forms(kind, &m).into_iter().filter(|f| *f != id) {
            if let Ok(x) = made_of(c, kind, f, depth + 1) {
                return Ok(x);
            }
        }
    }
    ids.dedup();
    ensure!(!ids.is_empty(), "this one has no model");
    Ok((m, ids))
}
/// Size and place that belong to a thing.
fn sized(kind: Kind, m: &Map<String, Value>) -> Part {
    let of = |k: &str| num(m, k).map_or(128, |v| v as i32);
    let near = |k: &str| m.get(k).and_then(Value::as_i64).unwrap_or(0) as i32;
    let mut p = Part::default();
    if matches!(kind, Kind::Npc | Kind::Effect) {
        p.scale = [of("scale_xz"), of("scale_y"), of("scale_xz")];
    } else {
        p.scale = [of("scale_x"), of("scale_y"), of("scale_z")];
    }
    if kind == Kind::Object {
        p.fine = [near("offset_x"), -near("offset_y"), near("offset_z")];
        if m.contains_key("mirrored") {
            p.scale[2] = -p.scale[2];
        }
    }
    p
}
/// Models with the colours of the thing they belong to, and whether some of these cannot be right.
fn pieces(c: &Cache, m: &Map<String, Value>, ids: &[u32], name: &str, like: Part) -> Result<Vec<Part>> {
    let (recolour, retexture) = (pairs(m, "recolour"), pairs(m, "retexture"));
    let to = |list: &[(u16, u16)], x: u16| list.iter().find(|p| p.0 == x).map_or(x, |p| p.1);
    let parts = ids
        .iter()
        .enumerate()
        .map(|(n, id)| {
            let model = c.model(*id)?;
            let [colours, materials] = colours_of(&model);
            Ok(Part {
                name: if ids.len() > 1 { format!("{name} {}", n + 1) } else { name.into() },
                shape: Shape::Model(*id),
                colours: colours.iter().map(|x| (x.0, to(&recolour, x.0))).filter(|x| x.0 != x.1).collect(),
                materials: materials.iter().map(|x| (x.0, to(&retexture, x.0))).filter(|x| x.0 != x.1).collect(),
                ..like.clone()
            })
        })
        .collect::<Result<_>>()?;
    Ok(parts)
}
fn called(c: &Cache, s: &Source) -> String {
    match (s, kind(s)) {
        (_, Some((k, id))) => {
            let (target, name) = match k {
                Kind::Item => ("item", "Item"),
                Kind::Npc => ("npc", "NPC"),
                Kind::Object => ("object", "Object"),
                _ => ("effect", "Effect"),
            };
            c.name_of(target, id as i64).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("{name} {id}"))
        }
        (Source::Model(id), _) => c.internal("model", *id).filter(|n| !n.is_empty()).map_or_else(|| format!("Model {id}"), |n| crate::cache::nice(&n)),
        _ => "Person".into(),
    }
}
/// What something is made of, with its colours, for the anvil.
pub fn parts_of(c: &Cache, s: &Source) -> Result<Vec<Part>> {
    if let Some((k, id)) = kind(s) {
        let (m, ids) = made_of(c, k, id, 0)?;
        let parts = pieces(c, &m, &ids, &called(c, s), sized(k, &m))?;
        // A single model can stay the object it is, and look right.
        return Ok(parts);
    }
    match s {
        Source::Forged(_) => bail!("the parts of a forged model are in the scene, not in the game"),
        Source::Model(id) => Ok(vec![Part { name: called(c, s), shape: Shape::Model(*id), ..Default::default() }]),
        s => Ok(vec![whole(c, s)?]),
    }
}
/// The same as a single part.
pub fn whole(c: &Cache, s: &Source) -> Result<Part> {
    ensure!(!matches!(s, Source::Forged(_)), "a forged model cannot be a part of another one");
    let like = match kind(s) {
        Some((k, id)) => sized(k, &made_of(c, k, id, 0)?.0),
        None => Part::default(),
    };
    Ok(Part { name: called(c, s), shape: if let Source::Model(id) = s { Shape::Model(*id) } else { Shape::Thing(s.clone()) }, ..like })
}
/// An item as a man or woman wears it. Some exist for one of them only.
pub fn worn_parts(c: &Cache, item: u32, woman: bool) -> Result<Vec<Part>> {
    let m = c.config(Kind::Item, item)?;
    let of = |sex: &str| -> Vec<u32> { ["", "_2", "_3"].iter().filter_map(|n| num(&m, &format!("{sex}_model{n}"))).collect() };
    let sexes = if woman { ["female", "male"] } else { ["male", "female"] };
    let Some(sex) = sexes.into_iter().find(|s| !of(s).is_empty()) else { bail!("this item cannot be worn") };
    let o = |k: &str| m.get(&format!("{sex}_offset")).and_then(|o| o[k].as_f64()).unwrap_or(0.0) as f32;
    // The game counts height downwards.
    let fine = [o("x"), -o("y"), o("z")].map(|x| (x / FINE).round() as i32);
    pieces(c, &m, &of(sex), &called(c, &Source::Item(item)), Part { fine, ..Default::default() })
}

/// A saved list of parts.
#[derive(Serialize, Deserialize)]
struct List {
    version: u32,
    #[serde(default)]
    model: Forged,
}
pub fn save_parts(f: &Forged) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec_pretty(&List { version: super::VERSION, model: Forged { id: 0, ..f.clone() } })?)
}
pub fn read_parts(d: &[u8]) -> Result<Forged> {
    super::known(d, "list of parts")?;
    let mut l: List = serde_json::from_slice(d).context("this is not a list of parts")?;
    l.model.mend();
    for p in &l.model.parts {
        if let Shape::Mesh(r) = &p.shape {
            check(r).with_context(|| format!("part {}", p.name))?;
        }
    }
    Ok(Forged { id: 0, ..l.model })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::hsl_to_rgb;
    use std::collections::HashSet;
    use crate::particles::Emitter;

    /// A box with corners at -1 and 1 times its size, looking outwards.
    fn cube(size: [f32; 3]) -> Arc<Model> {
        let verts = (0..8).map(|i| [0, 1, 2].map(|a| if i >> a & 1 == 1 { size[a] } else { -size[a] })).collect();
        let mut faces = vec![];
        for a in 0..3u32 {
            let (b, c) = ((a + 1) % 3, (a + 2) % 3);
            let (lo, hi) = ([0, 1 << b, 1 << b | 1 << c, 1 << c], 1 << a);
            faces.extend([[lo[0] | hi, lo[1] | hi, lo[2] | hi], [lo[0] | hi, lo[2] | hi, lo[3] | hi], [lo[0], lo[2], lo[1]], [lo[0], lo[3], lo[2]]]);
        }
        let colours = (0..12).map(|i| [i * 100; 3]).collect();
        Arc::new(from_raw(&Raw { verts, faces, colours, alpha: vec![] }).unwrap())
    }
    fn make(parts: Vec<Part>, m: &Arc<Model>) -> Model {
        let (m, bad) = build(&Forged { parts, ..Default::default() }, &mut |_| Ok(m.clone()));
        assert!(bad.is_empty());
        m
    }
    fn middle(m: &Model) -> [f32; 3] {
        let (lo, hi) = m.bounds();
        std::array::from_fn(|i| (lo[i] + hi[i]) / 2.0)
    }
    /// How many triangles and how many normals look away from the middle.
    fn outward(m: &Model) -> (usize, usize) {
        let mid = middle(m);
        let (mut faces, mut normals) = (0, 0);
        for t in m.parts.iter().flat_map(|p| p.index.as_chunks::<3>().0) {
            let v = t.map(|i| m.verts[i as usize]);
            let n = cross(less(v[1].pos, v[0].pos), less(v[2].pos, v[0].pos));
            let away = less(std::array::from_fn(|i| v.iter().map(|v| v.pos[i]).sum::<f32>() / 3.0), mid);
            faces += ((0..3).map(|i| n[i] * away[i]).sum::<f32>() > 0.0) as usize;
            normals += v.iter().filter(|v| (0..3).map(|i| v.normal[i] * n[i]).sum::<f32>() > 0.0).count();
        }
        (faces, normals)
    }

    #[test]
    fn mirror_and_invert() {
        let c = cube([10.0, 20.0, 30.0]);
        assert_eq!((outward(&c), c.verts.len()), ((12, 36), 36), "every triangle has a colour of its own");
        for scale in [[128, 128, 128], [-128, 128, 128], [128, -64, 128], [-128, -128, 128], [-300, -128, -20]] {
            for turn in [[0.0; 3], [90.0, 0.0, 180.0], [20.0, 70.0, 33.0]] {
                let p = Part { scale, turn, tiles: [1, 0, -2], ..Default::default() };
                assert_eq!(outward(&make(vec![p.clone()], &c)), (12, 36), "{scale:?} {turn:?}");
                // Face and light look the other way together.
                assert_eq!(outward(&make(vec![Part { invert: true, ..p }], &c)), (0, 36), "{scale:?} {turn:?}");
            }
        }
    }
    #[test]
    fn turned_then_scaled_then_moved() {
        let m = Arc::new(Model { verts: vec![Vertex { pos: [0.0, 0.0, 100.0], normal: [0.0, 0.0, 1.0], ..Default::default() }], parts: vec![crate::model::Part { material: -1, index: vec![0; 3] }], ..Default::default() });
        let at = |p: Part| make(vec![p], &m).verts[0].pos;
        // North goes to the east and is made longer there.
        assert_eq!(at(Part { turn: [0.0, 90.0, 0.0], scale: [256, 128, 1], tiles: [1, 2, 0], fine: [0, 0, -3], ..Default::default() }), [712.0, 1024.0, -12.0]);
        assert_eq!(at(Part { turn: [0.0, 450.0, 0.0], ..Default::default() }), [100.0, 0.0, 0.0]);
        // Forward goes down when up goes to the north, and then stays there when it is turned.
        assert_eq!(at(Part { turn: [90.0, 90.0, 0.0], ..Default::default() }), [0.0, -100.0, 0.0]);
        // Leaning comes before turning.
        assert_eq!(at(Part { turn: [-90.0, 90.0, 90.0], ..Default::default() }), [0.0, 0.0, -100.0]);
        let (whole, _) = build(&Forged { parts: vec![Part { tiles: [0, 1, 0], ..Default::default() }], scale: 0.5, ..Default::default() }, &mut |_| Ok(m.clone()));
        assert_eq!(whole.verts[0].pos, [0.0, 256.0, 50.0]);
    }
    #[test]
    fn normals_of_uneven_scales() {
        // A slope that looks up and to the east, made four times as wide, looks more up.
        let s = 0.5f32.sqrt();
        let m = Arc::new(Model { verts: vec![Vertex { normal: [s, s, 0.0], ..Default::default() }, Vertex::default()], ..Default::default() });
        let n = |scale| make(vec![Part { scale, ..Default::default() }], &m).verts.iter().map(|v| v.normal).collect::<Vec<_>>();
        let a = n([512, 128, 128]);
        assert!((a[0][1] / a[0][0] - 4.0).abs() < 1e-3 && (length(a[0]) - 1.0).abs() < 1e-4);
        assert_eq!(a[1], [0.0; 3], "what has no direction gets none");
        assert!(n([-128, 128, 128])[0][0] < 0.0);
        assert!(n([0, 0, 128])[0].iter().all(|x| x.is_finite()), "pressed flat");
    }
    #[test]
    fn colours_materials_and_order() {
        let c = cube([10.0; 3]);
        let p = Part { colours: vec![(100, 200), (200, 300)], materials: vec![(PLAIN, 7)], ..Default::default() };
        let m = make(vec![p, Part { hidden: true, ..Default::default() }, Part { tiles: [1, 0, 0], ..Default::default() }], &c);
        assert_eq!((m.parts.len(), m.parts[0].material, m.parts[1].material), (2, 7, -1));
        let [colours, materials] = colours_of(&Model { parts: vec![m.parts[0].clone()], ..m.clone() });
        assert!(colours.len() == 11 && colours.iter().any(|x| *x == (300, 2)) && colours.iter().any(|x| *x == (200, 1)), "each is swapped once: {colours:?}");
        assert_eq!(materials, [(7, 12)]);
        // One that cannot be read does not spoil the others.
        let f = Forged { parts: vec![Part { shape: Shape::Model(1), name: "gone".into(), ..Default::default() }, Part::default()], ..Default::default() };
        let (m, bad) = build(&f, &mut |s| if *s == Shape::Model(1) { bail!("no such model") } else { Ok(c.clone()) });
        assert_eq!((m.triangles(), bad.len(), bad[0].0, format!("{:#}", bad[0].1)), (12, 1, 0, "part 1 (gone): no such model".into()));
    }
    #[test]
    fn seams_and_sparks() {
        let mut a = Model::clone(&cube([10.0; 3]));
        a.verts.iter_mut().for_each(|v| v.bone = 5);
        let first = a.verts.len() as u32;
        a.verts.extend([[0.0, 9.0, 0.0], [0.0, 9.0, 1.0], [1.0, 9.0, 0.0]].map(|pos| Vertex { pos, ..Default::default() }));
        a.emitters.push(Emitter { kind: 3, at: [first, first + 1, first + 2] });
        let mut b = a.clone();
        b.verts.iter_mut().for_each(|v| v.bone = 9);
        let (a, b) = (Arc::new(a), Arc::new(b));
        let bones = |second: Part| {
            let f = Forged { parts: vec![Part::default(), Part { shape: Shape::Model(1), ..second }], ..Default::default() };
            let m = build(&f, &mut |s| Ok(if *s == Shape::Model(1) { b.clone() } else { a.clone() })).0;
            (m.verts.last().unwrap().bone, m.verts[a.verts.len()].bone, m)
        };
        assert_eq!(bones(Part::default()).1, 5, "what belongs together moves together");
        let (_, bone, m) = bones(Part { tiles: [0, 2, 0], scale: [-128, 128, 128], ..Default::default() });
        assert_eq!(bone, 9);
        // It goes up with its part, and its triangle still looks up.
        let t = m.emitters[1].at.map(|i| m.verts[i as usize].pos);
        assert_eq!(t[0], [0.0, 1033.0, 0.0]);
        assert!(cross(less(t[1], t[0]), less(t[2], t[0]))[1] > 0.0);
        // Turned over exactly, two halves still touch each other.
        assert_eq!(bones(Part { turn: [0.0, 180.0, 0.0], ..Default::default() }).1, 9);
    }
    #[test]
    fn later_parts_lie_above() {
        let c = cube([10.0; 3]);
        let f = Forged { parts: vec![Part::default(); 3], priority: true, ..Default::default() };
        let m = build(&f, &mut |_| Ok(c.clone())).0;
        let n = c.verts.len();
        let far: Vec<f32> = (0..3).map(|k| m.verts[k * n..(k + 1) * n].iter().map(|v| length(v.pos)).fold(0.0, f32::max)).collect();
        assert!(far[1] > far[0] + 0.5 && far[2] > far[1] + 0.5, "{far:?}");
        let key = |v: &Vertex| v.pos.map(f32::to_bits);
        assert_eq!(m.verts[n..n * 2].iter().map(key).collect::<HashSet<_>>().len(), 8, "no gaps between the sides");
    }
    #[test]
    fn scenery_among_others() {
        let mut a = Model::clone(&cube([10.0; 3]));
        a.verts.iter_mut().for_each(|v| v.hsl = 64);
        let b = Arc::new(a.clone());
        a.scenery = true;
        let a = Arc::new(a);
        let make = |n: usize| build(&Forged { parts: vec![Part::default(), Part { shape: Shape::Model(1), ..Default::default() }][..n].to_vec(), ..Default::default() }, &mut |s| Ok(if *s == Shape::Model(1) { b.clone() } else { a.clone() })).0;
        let (one, two) = (make(1), make(2));
        assert!(one.scenery && one.verts[0].hsl == 64);
        assert!(!two.scenery && two.verts[0].hsl == 64 && two.verts.last().unwrap().hsl == 64);
    }
    #[test]
    fn packed_colours() {
        for c in (0..=u16::MAX).step_by(7) {
            let [h, s, l] = unpack(c);
            assert_eq!(pack(h, s, l), c);
            let (a, b) = (hsl_to_rgb(c), hsl_to_rgb(rgb_to_hsl(hsl_to_rgb(c))));
            assert!((0..3).all(|i| (a[i] - b[i]).abs() < 0.02), "{c}: {a:?} {b:?}");
        }
        assert_eq!(rgb_to_hsl([f32::NAN, 0.0, 0.0]), 0);
    }
    #[test]
    fn lists_of_parts() {
        let raw = Raw { verts: vec![[0.0; 3]; 3], faces: vec![[0, 1, 2]], ..Default::default() };
        let mut f = Forged { id: 4, name: "Thing".into(), parts: vec![Part { shape: Shape::Mesh(Arc::new(raw.clone())), colours: vec![(1, 2)], ..Default::default() }], light: Some(LIGHTS[2].1), scale: 2.0, priority: true };
        let back = read_parts(&save_parts(&f).unwrap()).unwrap();
        assert_eq!(back, Forged { id: 0, ..f.clone() });
        f.parts[0].shape = Shape::Mesh(Arc::new(Raw { faces: vec![[0, 1, 3]], ..raw }));
        assert!(read_parts(&save_parts(&f).unwrap()).is_err());
        for bad in ["", "[]", "{}", r#"{"version": 99, "model": {}}"#, r#"{"version": 1, "model": {"parts": 5}}"#] {
            assert!(read_parts(bad.as_bytes()).is_err(), "{bad}");
        }
    }
    /// RSCT_CACHE=folder cargo test --lib -- --ignored forge::tests::things
    #[test]
    #[ignore]
    fn things_of_the_game() {
        let c = Cache::new(crate::source::open_dir(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").as_ref()).unwrap(), None);
        // Faces and normals of the game's own models agree with ours.
        let (mut same, mut all) = (0, 0);
        for kind in [Kind::Npc, Kind::Object, Kind::Item, Kind::Effect] {
            let source = |id| match kind {
                Kind::Npc => Source::Npc(id),
                Kind::Object => Source::Object(id),
                Kind::Item => Source::Item(id),
                _ => Source::Effect(id),
            };
            let (mut n, mut sizes) = (0, 0);
            for r in c.list(kind).unwrap().iter().step_by(797) {
                let (Ok(want), Ok(parts)) = (c.config_model(kind, r.id), parts_of(&c, &source(r.id))) else { continue };
                if want.triangles() == 0 {
                    continue;
                }
                sizes += (parts[0].scale != [128; 3]) as usize;
                let plain = parts.iter().map(|p| Part { scale: [128; 3], fine: [0; 3], ..p.clone() }).collect();
                let got = forge(&c, &Forged { parts: plain, ..Default::default() }).unwrap();
                assert_eq!((got.triangles(), got.verts.len()), (want.triangles(), want.verts.len()), "{kind:?} {}", r.id);
                if kind != Kind::Object {
                    let of = |m: &Model| (m.verts.iter().map(|v| (v.pos.map(f32::to_bits), v.hsl, v.bone, v.normal.map(|n| (n * 1000.0).round() as i32))).collect::<Vec<_>>(), m.parts.iter().map(|p| p.material).collect::<Vec<_>>());
                    let used: HashSet<u32> = want.parts.iter().flat_map(|p| p.index.clone()).collect();
                    let (a, b) = (of(&got), of(&want));
                    assert!(a.1 == b.1 && used.iter().all(|i| a.0[*i as usize] == b.0[*i as usize]), "{kind:?} {}", r.id);
                }
                for t in want.parts.iter().flat_map(|p| p.index.as_chunks::<3>().0) {
                    let v = t.map(|i| want.verts[i as usize]);
                    let g = cross(less(v[1].pos, v[0].pos), less(v[2].pos, v[0].pos));
                    same += ((0..3).map(|i| g[i] * v[0].normal[i]).sum::<f32>() > 0.0) as usize;
                    all += 1;
                }
                n += 1;
            }
            println!("{kind:?}: {n} the same in pieces, {sizes} with a size of their own");
            assert!(n > 5);
        }
        println!("{same} of {all} faces look where their light comes from");
        assert!(same * 10 > all * 9);
        let hans = parts_of(&c, &Source::Npc(0)).unwrap();
        assert!(hans.len() > 1 && hans[1].name == "Hans 2" && whole(&c, &Source::Npc(0)).unwrap().name == "Hans");
        let l = outfit::Look::default();
        let p = parts_of(&c, &Source::Person(Box::new(l.clone()))).unwrap();
        assert!(p.len() == 1 && forge(&c, &Forged { parts: p, ..Default::default() }).unwrap().triangles() > 500);
        let t = crate::sys::Instant::now();
        shape(&c, &Shape::Thing(Source::Person(Box::new(l)))).unwrap();
        println!("a person again takes {:?}", t.elapsed());
        // Torva platebody.
        for woman in [false, true] {
            let got = forge(&c, &Forged { parts: worn_parts(&c, 20139, woman).unwrap(), ..Default::default() }).unwrap();
            let want = c.worn_model(20139, woman).unwrap();
            assert!((0..3).all(|i| (got.bounds().0[i] - want.bounds().0[i]).abs() < 3.0) && got.triangles() == want.triangles());
        }
        assert!(worn_parts(&c, 995, false).is_err() && parts_of(&c, &Source::Forged(1)).is_err() && parts_of(&c, &Source::Npc(9_999_999)).is_err());
    }
}

#[cfg(test)]
mod hats {
    use super::*;
    use crate::raster::Camera;
    /// A piece moves with the bone below it, whatever bones it had, and wherever it is in the list.
    #[test]
    fn hangs_on_what_it_touches() {
        let at = |y: f32, bone: u16, skin: [(u16, u8); 4]| {
            let v = |x: f32, z: f32| Vertex { pos: [x, y, z], bone, skin, ..Default::default() };
            Model { verts: vec![v(0.0, 0.0), v(50.0, 0.0), v(0.0, 50.0)], parts: vec![crate::model::Part { material: -1, index: vec![0, 1, 2] }], ..Default::default() }
        };
        let none = [(0, 0); 4];
        let mut body = at(0.0, 3, [(30, 255), (0, 0), (0, 0), (0, 0)]);
        body.merge(at(1000.0, 7, [(70, 200), (30, 55), (0, 0), (0, 0)]));
        let models = [at(1050.0, 5, none), body];
        let part = |i: u32, rides| Part { shape: Shape::Model(i), rides, ..Default::default() };
        let bones = |parts: Vec<Part>| {
            let (m, bad) = build(&Forged { parts, ..Default::default() }, &mut |s| Ok(Arc::new(if let Shape::Model(i) = s { models[*i as usize].clone() } else { panic!() })));
            assert!(bad.is_empty());
            m.verts.iter().map(|v| (v.bone, v.skin[0])).collect::<Vec<_>>()
        };
        assert_eq!(bones(vec![part(0, Some(0)), part(1, None)])[..4], [(7, (70, 255)), (7, (70, 255)), (7, (70, 255)), (3, (30, 255))]);
        assert_eq!(bones(vec![part(1, None), part(0, Some(0))])[6], (7, (70, 255)));
        assert_eq!(bones(vec![part(1, None), part(0, Some(1))])[6].1, (30, 255), "the next closest");
        assert_eq!(bones(vec![part(1, None), part(0, None)])[6], (5, (0, 0)));
        // With nothing to hang on it stays still.
        assert_eq!(bones(vec![part(0, Some(0))])[0], (0, (0, 0)));
    }
    /// A hat on somebody of another kind, while they walk. RSCT_CACHE=folder RSCT_OUT=folder
    #[test]
    #[ignore]
    fn hat_on_a_vampyre() {
        let c = Cache::new(crate::source::open_dir(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").as_ref()).unwrap(), None);
        let num = |n: &str, or: &str| -> Vec<f32> { std::env::var(n).unwrap_or(or.into()).split(',').map(|v| v.parse().unwrap()).collect() };
        let npc = num("RSCT_NPC", "32908")[0] as u32;
        let mut parts = parts_of(&c, &Source::Npc(npc)).unwrap();
        let body = forge(&c, &Forged { parts: parts.clone(), ..Default::default() }).unwrap();
        let ext = |m: &Model| [0, 1, 2].map(|i| m.verts.iter().fold((f32::MAX, f32::MIN), |a, v| (a.0.min(v.pos[i]), a.1.max(v.pos[i]))));
        println!("body {:?}, parts {:?}", ext(&body), parts.iter().map(|p| (&p.name, &p.shape, p.scale)).collect::<Vec<_>>());
        let mut hat = worn_parts(&c, 1050, false).unwrap();
        println!("hat {:?}", ext(&forge(&c, &Forged { parts: hat.clone(), ..Default::default() }).unwrap()));
        let (fine, scale, turn) = (num("RSCT_FINE", "0,0,0"), num("RSCT_SCALE", "128")[0], num("RSCT_TURN", "0,0,0"));
        for h in &mut hat {
            (h.fine, h.scale, h.turn) = ([0, 1, 2].map(|i| fine[i] as i32), [scale as i32; 3], [turn[0], turn[1], turn[2]]);
            h.rides = Some(num("RSCT_SPOT", "0")[0] as u8);
        }
        parts.extend(hat);
        let m = forge(&c, &Forged { parts, ..Default::default() }).unwrap();
        let (a, b) = (body.verts.len(), m.verts.len());
        println!("tied to bone {} and skin {:?}", m.verts[a].bone, m.verts[a].skin[0]);
        let mut bones = BTreeMap::<u16, Vec<[f32; 3]>>::new();
        body.verts.iter().filter(|v| v.skin[0].1 > 200).for_each(|v| bones.entry(v.skin[0].0).or_default().push(v.pos));
        for (b, l) in &bones {
            let e = [0, 1, 2].map(|i| (l.iter().map(|p| p[i]).fold(f32::MAX, f32::min) as i32, l.iter().map(|p| p[i]).fold(f32::MIN, f32::max) as i32));
            println!("bone {b}: {} corners {e:?}", l.len());
        }
        let walk = c.own_animations(Kind::Npc, npc);
        println!("animations {walk:?}");
        let rest = crate::anim::Rest::new(&m);
        let scene = c.scene(m.clone(), 512);
        let mut out = crate::image2d::Img::new(1600, 800);
        for k in 0..8 {
            let an = c.animation(walk[num("RSCT_ANIM", "1")[0] as usize].1).unwrap();
            let t = an.length * k as f32 / 8.0;
            // The first two as it stands without an animation.
            let pose = if k < 2 { m.verts.iter().map(|v| (v.pos, v.normal)).collect() } else { an.pose(&m, &rest, t) };
            if k == 0 { println!("skeletal {} length {}", an.is_skeletal(), an.length); }
            // The hat keeps its shape.
            let d = |p: &dyn Fn(usize) -> [f32; 3]| less(p(a), p(b - 1)).map(|v| v * v).iter().sum::<f32>().sqrt();
            println!("{t:.2}: size {:.1} -> {:.1}, first corner at {:?}", d(&|i| m.verts[i].pos), d(&|i| pose[i].0), pose[a].0);
            let cam = Camera { yaw: if k % 2 == 0 { 0.5 } else { 2.2 }, pitch: 0.1, zoom: num("RSCT_ZOOM", "1")[0], pan: [num("RSCT_PAN", "0,0")[0], num("RSCT_PAN", "0,0")[1]], ..Default::default() };
            let img = scene.render_posed(400, 400, &cam, 2, Some(&pose), &[]);
            for y in 0..400 { for x in 0..400 { let (i, j) = ((y * 400 + x) * 4, ((y + k / 4 * 400) * 1600 + x + k % 4 * 400) * 4); let al = img.px[i + 3] as u32; for q in 0..3 { out.px[j + q] = ((img.px[i + q] as u32 * al + 70 * (255 - al)) / 255) as u8; } out.px[j + 3] = 255; } }
        }
        std::fs::write(std::path::Path::new(&std::env::var_os("RSCT_OUT").unwrap()).join("hat.png"), out.png().unwrap()).unwrap();
    }
}
