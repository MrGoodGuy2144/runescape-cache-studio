//! What is around a model in the 3D view: the game's ground below it and one of its skies behind it.
use crate::cache::{Cache, nice};
use crate::core::{Reader, idx};
use crate::image2d::Img;
use crate::model::{Model, Part, Vertex};
use crate::raster::{Camera, MipMap, Scene};
use anyhow::{Result, anyhow};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

pub(crate) const TILE: f32 = 512.0;
const UNDERLAYS: u32 = 1;
const OVERLAYS: u32 = 4;
pub(crate) const SKIES: u32 = 29;

/// A kind of ground, as the map uses it.
#[derive(Clone, Debug, PartialEq)]
pub struct Ground {
    pub name: String,
    pub material: u32,
    pub colour: [u8; 3],
    /// Size of one repeat of the texture; a tile is 512.
    pub size: f32,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SkyBox {
    pub name: String,
    pub model: u32,
}

fn ground(d: &[u8], over: bool) -> Option<Ground> {
    let mut r = Reader::new(d);
    let mut g = Ground { name: String::new(), material: 0xffff, colour: [255; 3], size: TILE };
    loop {
        match (r.u8().ok()?, over) {
            (0, _) => break,
            (1, _) => g.colour = [r.u8().ok()?, r.u8().ok()?, r.u8().ok()?],
            (2, false) | (3, true) => g.material = r.u16().ok()? as u32,
            (3, false) | (9, true) => g.size = r.u16().ok()? as f32 * 4.0,
            (7, true) => drop(r.take(3).ok()?),
            (11 | 14 | 16, true) => drop(r.take(1).ok()?),
            (13, true) => drop(r.take(3).ok()?),
            (4 | 5, false) | (5 | 8 | 10 | 12, true) => {}
            _ => break, // the rest is about blending and water
        }
    }
    (g.material != 0xffff).then_some(g)
}

/// Every textured ground of the map, once for each material, in its most used colour.
pub fn grounds(c: &Cache) -> Result<Vec<Ground>> {
    let mut by: BTreeMap<u32, HashMap<([u8; 3], u32), usize>> = BTreeMap::new();
    for (archive, over) in [(UNDERLAYS, false), (OVERLAYS, true)] {
        for (_, d) in c.entries(idx::CONFIG, archive)?.iter() {
            if let Some(g) = ground(d, over) {
                *by.entry(g.material).or_default().entry((g.colour, g.size as u32)).or_default() += 1;
            }
        }
    }
    let mut out: Vec<Ground> = by
        .into_iter()
        .filter(|(m, _)| c.material(*m).is_ok_and(|m| m.texture.is_some()))
        .map(|(material, uses)| {
            let ((colour, size), _) = uses.into_iter().max_by_key(|(k, n)| (*n, *k)).unwrap();
            let name = c.internal("material", material).unwrap_or_else(|| format!("material {material}"));
            Ground { name: nice(&name.replace('_', " ").to_lowercase()), material, colour, size: size as f32 }
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// The model of the dome in the settings of a sky.
pub(crate) fn dome_of(d: &[u8]) -> Option<u32> {
    let mut r = Reader::new(d);
    let mut model = None;
    while let Ok(op) = r.u8() {
        let ok = match op {
            1 | 2 | 6 => r.u16().is_ok(),
            3 | 4 => r.u8().is_ok(),
            5 => {
                let a = r.u16().unwrap_or(0) as u32;
                model = Some(if a & 0x8000 != 0 { (a & 0x7fff) << 16 | r.u16().unwrap_or(0) as u32 } else { a });
                true
            }
            _ => false,
        };
        if !ok {
            break;
        }
    }
    model
}
/// The skies that have a dome, once each.
pub fn skies(c: &Cache) -> Result<Vec<SkyBox>> {
    let mut out: Vec<SkyBox> = vec![];
    for (id, d) in c.entries(idx::CONFIG, SKIES)?.iter() {
        let model = dome_of(d);
        if let Some(model) = model.filter(|m| !out.iter().any(|s| s.model == *m)) {
            let name = c.internal("model", model).unwrap_or_else(|| format!("Sky {id}"));
            out.push(SkyBox { name: nice(&name.replace('_', " ").to_lowercase()), model });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

pub enum Floor {
    Plain([u8; 3]),
    /// Smaller and smaller versions with their final colours, and the size of one repeat.
    Texture(Vec<Tile>, f32),
}
impl Floor {
    pub fn ground(c: &Cache, g: &Ground) -> Result<Self> {
        let m = c.material(g.material)?;
        let t = m.texture.ok_or_else(|| anyhow!("this ground has no texture"))?;
        let tint = (m.old || m.tint >= 0.5).then(|| g.colour.map(|c| c as f32 / 255.0));
        // Tint, light from above and the same lift as for models, worked out once.
        let table: [Vec<f32>; 3] = std::array::from_fn(|i| (0..256).map(|v| (v as f32 / 255.0 * tint.map_or(1.0, |t| t[i]) * 1.1).min(1.0).powf(0.8) * 255.0).collect());
        let map = MipMap::new(c.texture(t, 512)?.opaque());
        let tiles = map.0.into_iter().map(|i| Tile { w: i.w, h: i.h, px: i.px.as_chunks::<4>().0.iter().map(|p| std::array::from_fn(|c| table[c][p[c] as usize])).collect() });
        Ok(Floor::Texture(tiles.collect(), g.size.clamp(64.0, 8192.0)))
    }
}
pub struct Tile {
    pub(crate) w: usize,
    pub(crate) h: usize,
    pub(crate) px: Vec<[f32; 3]>,
}
impl Tile {
    /// Bilinear, repeating.
    fn at(&self, u: f32, v: f32) -> [f32; 3] {
        let (x, y) = ((u - u.floor()) * self.w as f32, (v - v.floor()) * self.h as f32);
        let (fx, fy) = (x.fract(), y.fract());
        let next = |i: usize, n: usize| if i + 1 >= n { 0 } else { i + 1 };
        let (x0, y0) = ((x as usize).min(self.w - 1), (y as usize).min(self.h - 1));
        let (x1, y1) = (next(x0, self.w), next(y0, self.h));
        let [a, b, c, d] = [self.px[y0 * self.w + x0], self.px[y0 * self.w + x1], self.px[y1 * self.w + x0], self.px[y1 * self.w + x1]];
        std::array::from_fn(|i| (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + d[i] * fx) * fy)
    }
}
pub enum Sky {
    Plain([u8; 3]),
    /// Right, left, up, down, front, back.
    Cube(Box<[Img; 6]>),
}
/// Right and up of each face of the cube, and where it looks.
const FACES: [[[f32; 3]; 3]; 6] = [
    [[0., 0., -1.], [0., 1., 0.], [1., 0., 0.]],
    [[0., 0., 1.], [0., 1., 0.], [-1., 0., 0.]],
    [[1., 0., 0.], [0., 0., -1.], [0., 1., 0.]],
    [[1., 0., 0.], [0., 0., 1.], [0., -1., 0.]],
    [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
    [[-1., 0., 0.], [0., 1., 0.], [0., 0., -1.]],
];
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl Sky {
    /// Looks at a dome from its middle in six directions.
    pub fn dome(c: &Cache, model: u32, size: usize) -> Result<Self> {
        let whole = c.scene(Model { scenery: true, ..c.model(model)? }, 1024);
        let m = &whole.model;
        let near = 1.0;
        let mut faces = FACES.map(|f| {
            let mut out = Model::default();
            for p in &m.parts {
                let mut index = vec![];
                for t in p.index.as_chunks::<3>().0 {
                    // Not lit: skies glow by themselves.
                    let v = t.map(|i| {
                        let mut v = m.verts[i as usize];
                        // Bright green stands for "no colour" on skies: show the texture as it is.
                        if p.material >= 0 && matches!(v.hsl >> 7, 158 | 159) {
                            v.hsl = 127;
                        }
                        Vertex { pos: f.map(|a| dot(a, v.pos)), normal: [0.0; 3], ..v }
                    });
                    let cut = clip(&v, near);
                    let first = out.verts.len() as u32;
                    for k in 1..cut.len().saturating_sub(1) as u32 {
                        index.extend([first, first + k, first + k + 1]);
                    }
                    out.verts.extend(cut);
                }
                out.parts.push(Part { material: p.material, index });
            }
            // A camera in the origin that sees a quarter turn.
            let s = whole.with(out, [0.0, 0.0, 3.6], 1.0);
            let cam = Camera { yaw: 0.0, pitch: 0.0, zoom: 1.0 / 3.4, ..Default::default() };
            let mut i = s.render(size, size, &cam, 1);
            fill(&mut i);
            i
        });
        // Nothing below at all: go on with the colour the sides end in.
        let low: [u32; 3] = std::array::from_fn(|c| {
            let row = |i: &Img| i.px[(i.h - 1) * i.w * 4..].iter().skip(c).step_by(4).map(|v| *v as u32).sum::<u32>() / i.w as u32;
            [0, 1, 4, 5].iter().map(|k| row(&faces[*k])).sum::<u32>() / 4
        });
        for p in faces[3].px.as_chunks_mut::<4>().0 {
            if p[3] == 0 {
                *p = [low[0] as u8, low[1] as u8, low[2] as u8, 255];
            }
        }
        Ok(Sky::Cube(Box::new(faces)))
    }
    fn at(&self, d: [f32; 3]) -> [f32; 3] {
        match self {
            Sky::Plain(c) => c.map(|c| c as f32),
            Sky::Cube(f) => {
                let a = d.map(f32::abs);
                let n = if a[0] >= a[1] && a[0] >= a[2] { (d[0] < 0.0) as usize } else if a[1] >= a[2] { 2 + (d[1] < 0.0) as usize } else { 4 + (d[2] < 0.0) as usize };
                let [r, u, l] = FACES[n].map(|x| dot(x, d));
                let i = &f[n];
                let edge = |v: f32, s: usize| ((v / l * 0.5 + 0.5) * s as f32 - 0.5).clamp(0.0, s as f32 - 1.001);
                let (x, y) = (edge(r, i.w), edge(-u, i.h));
                let (fx, fy) = (x.fract(), y.fract());
                let g = |x: usize, y: usize, c: usize| i.px[(y * i.w + x) * 4 + c] as f32;
                let (x, y) = (x as usize, y as usize);
                std::array::from_fn(|c| (g(x, y, c) * (1.0 - fx) + g(x + 1, y, c) * fx) * (1.0 - fy) + (g(x, y + 1, c) * (1.0 - fx) + g(x + 1, y + 1, c) * fx) * fy)
            }
        }
    }
}
/// Domes are often open at the bottom: carry the colours above on downwards.
fn fill(i: &mut Img) {
    let total: u64 = i.px.as_chunks::<4>().0.iter().map(|p| p[3] as u64).sum();
    if total == 0 {
        return;
    }
    let mean: [u64; 3] = std::array::from_fn(|c| i.px.as_chunks::<4>().0.iter().map(|p| p[c] as u64 * p[3] as u64).sum::<u64>() / total);
    for y in 0..i.h {
        for x in 0..i.w {
            let at = (y * i.w + x) * 4;
            let a = i.px[at + 3] as u32;
            if a < 255 {
                for c in 0..3 {
                    // A little to both sides as well, or it would become stripes.
                    let above = |x: usize| i.px[((y - 1) * i.w + x) * 4 + c] as u32;
                    let under = if y > 0 { (above(x.saturating_sub(9)) + above(x) * 2 + above((x + 9).min(i.w - 1)) + 1) / 4 } else { mean[c] as u32 };
                    i.px[at + c] = ((i.px[at + c] as u32 * a + under * (255 - a)) / 255) as u8;
                }
                i.px[at + 3] = 255;
            }
        }
    }
}
/// The part of a triangle in front of the camera.
fn clip(t: &[Vertex; 3], near: f32) -> Vec<Vertex> {
    let mut out = vec![];
    for i in 0..3 {
        let (a, b) = (t[i], t[(i + 1) % 3]);
        let (x, y) = (a.pos[2] >= near, b.pos[2] >= near);
        if x {
            out.push(a);
        }
        if x != y {
            let k = (near - a.pos[2]) / (b.pos[2] - a.pos[2]);
            let mix = |p: f32, q: f32| p + (q - p) * k;
            let mut v = if k < 0.5 { a } else { b };
            v.pos = std::array::from_fn(|i| mix(a.pos[i], b.pos[i]));
            v.uv = std::array::from_fn(|i| mix(a.uv[i], b.uv[i]));
            v.alpha = mix(a.alpha as f32, b.alpha as f32) as u8;
            out.push(v);
        }
    }
    out
}

#[derive(Clone, Default)]
pub struct Backdrop {
    pub floor: Option<Arc<Floor>>,
    pub sky: Option<Arc<Sky>>,
    /// Lines around the tiles, on the floor or without one.
    pub grid: bool,
}
impl Backdrop {
    pub fn is_empty(&self) -> bool {
        self.floor.is_none() && self.sky.is_none() && !self.grid
    }
    /// Where the ground begins to fade, and where it ends.
    pub(crate) fn reach(&self, s: &Scene, cam: &Camera) -> (f32, f32) {
        match (self.sky.is_some(), cam.wide) {
            (true, _) => (TILE * 25.0 + s.radius * 8.0, TILE * 90.0 + s.radius * 30.0),
            (_, true) => (s.radius * 6.0 + TILE, s.radius * 14.0 + TILE * 2.5),
            _ => (s.radius * 1.6 + TILE, s.radius * 3.2 + TILE * 2.5),
        }
    }
    /// After how many units the ground looks the same again; nothing if it always does.
    pub fn repeat(&self) -> Option<f32> {
        let size = match self.floor.as_deref() {
            Some(Floor::Texture(_, size)) => Some(size.round() as u32),
            _ => None,
        };
        let (size, tile) = (size, self.grid.then_some(TILE as u32));
        let (a, b) = (size.or(tile)?, tile.or(size)?);
        let (mut x, mut y) = (a, b);
        while y > 0 {
            (x, y) = (y, x % y);
        }
        Some((a / x * b) as f32)
    }
    /// Paints floor and sky wherever the picture of the model lets them through.
    pub fn paint(&self, img: &mut Img, s: &Scene, cam: &Camera) {
        self.paint_blocks(img, s, cam, 1);
    }
    /// The same, worked out once for each block of pixels: quicker, for moving pictures.
    pub fn paint_blocks(&self, img: &mut Img, s: &Scene, cam: &Camera, block: usize) {
        if self.is_empty() || img.w == 0 {
            return;
        }
        let (w, h) = (img.w as f32, img.h as f32);
        let scale = w.min(h) * 0.5 * 3.4 * cam.zoom;
        let (sy, cy) = cam.yaw.sin_cos();
        let (sp, cp) = (-cam.pitch).sin_cos();
        let (sr, cr) = cam.roll.sin_cos();
        // From the camera to the world: the way the model is turned, backwards.
        let back = |[x, y, z]: [f32; 3]| {
            let (x, y) = (x * cr + y * sr, y * cr - x * sr);
            let (y, z) = (y * cp + z * sp, z * cp - y * sp);
            [x * cy - z * sy, y, x * sy + z * cy]
        };
        let eye = back([0.0, 0.0, -s.radius * 3.6]);
        let middle = s.middle(cam);
        let eye: [f32; 3] = std::array::from_fn(|i| eye[i] + middle[i]);
        let up = eye[1] - s.floor;
        // Under a sky the ground goes on to the horizon, otherwise it is a round patch.
        let (solid, end) = self.reach(s, cam);
        // Lines that can be seen on this floor; one colour for all of it, so that they stay calm.
        let (line, strong) = self.floor.as_ref().map_or((128.0, 0.7), |f| if f.brightness() > 95.0 { (10.0, 0.6) } else { (235.0, 0.5) });
        let wide = img.w;
        let half = block as f32 / 2.0;
        let under = |x: usize, y: usize| -> [f32; 4] {
                let d = back([(x as f32 + half - w * (0.5 + cam.pan[0])) / scale, (h * (0.5 + cam.pan[1]) - y as f32 - half) / scale, 1.0]);
                let sky = || {
                    self.sky.as_ref().map_or([0.0; 4], |s| {
                        let c = s.at(d);
                        [c[0], c[1], c[2], 1.0]
                    })
                };
                let mut under = None;
                if (self.floor.is_some() || self.grid) && d[1] < -1e-6 && up > 0.0 {
                    let t = up / -d[1];
                    let at = [eye[0] + d[0] * t, eye[2] + d[2] * t];
                    let far = (at[0] - middle[0]).hypot(at[1] - middle[2]);
                    let at = [at[0] + cam.ground[0], at[1] + cam.ground[1]];
                    let fade = 1.0 - ((far - solid) / (end - solid)).clamp(0.0, 1.0);
                    if fade > 0.0 {
                        // World units one pixel covers, along the slope of the ground.
                        let len = dot(d, d).sqrt();
                        let step = t / scale * block as f32 * (len / -d[1]).sqrt();
                        let (mut c, mut a) = self.floor.as_ref().map_or(([line; 3], 0.0), |f| (f.at(at, step), 1.0));
                        if self.grid {
                            let k = strong * lines(at, step);
                            c = c.map(|c| c + (line - c) * k);
                            a += (1.0 - a) * k;
                        }
                        let a = a * fade * fade * (3.0 - 2.0 * fade);
                        // The sky is only looked up where it shows through.
                        let u = if a > 0.999 { [0.0; 4] } else { sky() };
                        let all = a + u[3] * (1.0 - a);
                        if all > 0.0 {
                            let [r, g, b] = std::array::from_fn(|i| (c[i] * a + u[i] * u[3] * (1.0 - a)) / all);
                            under = Some([r, g, b, all]);
                        }
                    }
                }
                under.unwrap_or_else(sky)
        };
        img.px.par_chunks_mut(wide * 4 * block).enumerate().for_each(|(n, rows)| {
            let count = rows.len() / (wide * 4);
            for x in (0..wide).step_by(block) {
                let mut u = None;
                for y in 0..count {
                    for p in rows[(y * wide + x) * 4..(y * wide + (x + block).min(wide)) * 4].as_chunks_mut::<4>().0 {
                        if p[3] == 255 {
                            continue;
                        }
                        let u = *u.get_or_insert_with(|| under(x, n * block));
                        let a = p[3] as f32 / 255.0;
                        let all = a + u[3] * (1.0 - a);
                        if all > 0.0 {
                            for i in 0..3 {
                                p[i] = ((p[i] as f32 * a + u[i] * u[3] * (1.0 - a)) / all) as u8;
                            }
                            p[3] = (all * 255.0 + 0.5) as u8;
                        }
                    }
                }
            }
        });
    }
}
impl Floor {
    /// Average brightness, 0 to 255.
    pub(crate) fn brightness(&self) -> f32 {
        let c = match self {
            Floor::Plain(c) => c.map(|c| c as f32),
            // The smallest version is one or a few pixels.
            Floor::Texture(map, _) => map.last().and_then(|t| t.px.first()).copied().unwrap_or_default(),
        };
        c[0] * 0.3 + c[1] * 0.59 + c[2] * 0.11
    }
    /// Colour at a place on the ground.
    fn at(&self, p: [f32; 2], step: f32) -> [f32; 3] {
        match self {
            Floor::Plain(c) => c.map(|c| c as f32),
            Floor::Texture(map, size) => {
                let level = (step / size * map[0].w as f32).max(1.0).log2().min((map.len() - 1) as f32);
                let (a, k) = (level as usize, level.fract());
                let (u, v) = (p[0] / size, p[1] / size);
                let x = map[a].at(u, v);
                if k < 0.02 || a + 1 >= map.len() {
                    return x;
                }
                let y = map[a + 1].at(u, v);
                std::array::from_fn(|i| x[i] * (1.0 - k) + y[i] * k)
            }
        }
    }
}

/// How much of a pixel the edge of a tile covers. Fades out where tiles get too small to see.
fn lines(p: [f32; 2], step: f32) -> f32 {
    // The model stands in the middle of a tile.
    let line = p.map(|v| v / TILE + 0.5).map(|v| (v - v.round()).abs() * TILE / step);
    (1.2 - line[0].min(line[1])).clamp(0.0, 1.0) * (TILE / step / 6.0).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scene() -> Scene {
        let v = |x: f32, y: f32| Vertex { pos: [x, y, 0.0], alpha: 255, ..Default::default() };
        Scene::new(Model { verts: vec![v(-50.0, 0.0), v(50.0, 0.0), v(0.0, 100.0)], parts: vec![Part { material: -1, index: vec![0, 1, 2] }], ..Default::default() }, Default::default())
    }
    #[test]
    fn floor_and_sky() {
        let s = scene();
        let b = Backdrop { floor: Some(Arc::new(Floor::Plain([200, 0, 0]))), sky: Some(Arc::new(Sky::Plain([0, 0, 200]))), grid: false };
        let cam = Camera { yaw: 0.3, pitch: 0.1, ..Default::default() };
        let mut i = Img::new(60, 60);
        b.paint(&mut i, &s, &cam);
        assert!(i.px.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        assert_eq!(i.px[..3], [0, 0, 200], "sky at the top");
        // Blocks cover everything as well, also when the size does not fit.
        let mut j = Img::new(61, 59);
        b.paint_blocks(&mut j, &s, &cam, 2);
        assert!(j.px.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        assert_eq!(i.px[(59 * 60 + 30) * 4..][..3], [200, 0, 0], "floor at the bottom");
        // From below there is no floor.
        let mut i = Img::new(60, 60);
        b.paint(&mut i, &s, &Camera { pitch: -0.9, ..cam });
        assert!(i.px.as_chunks::<4>().0.iter().all(|p| p[0] == 0));
    }
    #[test]
    fn floor_lies_under_the_model() {
        // The foot of the model must be drawn where the floor says it is.
        let s = scene();
        let cam = Camera { yaw: 0.7, pitch: 0.5, roll: 0.2, pan: [0.1, -0.05], ..Default::default() };
        let draw = |floor: Option<Floor>, grid| {
            let mut i = Img::new(400, 400);
            Backdrop { floor: floor.map(Arc::new), sky: None, grid }.paint(&mut i, &s, &Camera { zoom: 0.1, ..cam });
            i
        };
        let near = |i: &Img, c: u8| i.px.as_chunks::<4>().0.iter().filter(|p| p[3] == 255 && p[0].abs_diff(c) < 3).count();
        let alone = draw(None, true);
        assert!(alone.px.as_chunks::<4>().0.iter().any(|p| p[3] > 0));
        // On a floor most of it stays as it was, with dark lines on light and light lines on dark.
        for (c, darker) in [(220, true), (30, false)] {
            let (bare, both) = (draw(Some(Floor::Plain([c; 3])), false), draw(Some(Floor::Plain([c; 3])), true));
            assert!(near(&both, c) * 2 > near(&bare, c) && near(&both, c) < near(&bare, c));
            assert!(both.px.as_chunks::<4>().0.iter().any(|p| p[3] == 255 && if darker { p[0] < c - 60 } else { p[0] > c + 60 }));
        }
    }
    #[test]
    fn cube_faces_meet() {
        // Each face shows its own direction in the middle.
        let c = std::array::from_fn(|k| {
            let mut i = Img::new(4, 4);
            i.px.fill(k as u8 * 40);
            i
        });
        let s = Sky::Cube(Box::new(c));
        for (k, f) in FACES.iter().enumerate() {
            assert_eq!(s.at(f[2])[0], k as f32 * 40.0);
        }
    }
    #[test]
    fn near_plane() {
        let v = |z: f32| Vertex { pos: [z, 0.0, z], ..Default::default() };
        assert_eq!(clip(&[v(2.0), v(3.0), v(4.0)], 1.0).len(), 3);
        assert_eq!(clip(&[v(0.0), v(3.0), v(4.0)], 1.0).len(), 4);
        assert_eq!(clip(&[v(0.0), v(0.5), v(4.0)], 1.0).len(), 3);
        assert!(clip(&[v(0.0), v(0.5), v(-4.0)], 1.0).is_empty());
    }
}
