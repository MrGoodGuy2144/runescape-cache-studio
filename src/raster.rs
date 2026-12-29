//! Draws models in software, so every computer shows the same picture and no 3D driver is needed.
use crate::image2d::Img;
use crate::model::{Material, Model, hsl_to_rgb};
use crate::particles::{Face, Source, Sprite};
use rayon::prelude::*;
use std::collections::HashMap;

pub struct Surface {
    pub material: Material,
    pub texture: Option<MipMap>,
}
/// A texture with its smaller versions, largest first.
pub struct MipMap(pub Vec<Img>);
impl MipMap {
    pub fn new(i: Img) -> Self {
        let mut v = vec![i];
        while v[v.len() - 1].w.min(v[v.len() - 1].h) > 4 {
            v.push(v[v.len() - 1].half());
        }
        Self(v)
    }
}
/// A model with everything needed to draw it.
pub struct Scene {
    pub model: Model,
    pub surfaces: HashMap<i32, std::sync::Arc<Surface>>,
    pub centre: [f32; 3],
    pub radius: f32,
    /// Height of the ground it stands on.
    pub floor: f32,
    /// Kinds of particles its emitters let loose.
    pub sparks: HashMap<u32, std::sync::Arc<Source>>,
    /// What walks, when the model wears more than that.
    pub legs: Option<std::sync::Arc<Model>>,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
    pub zoom: f32,
    pub pan: [f32; 2],
    pub textures: bool,
    pub wire: bool,
    /// Where it looks along x and z, from the middle of the model.
    pub aim: [f32; 2],
    /// How far the model has gone over the ground.
    pub ground: [f32; 2],
    /// A bigger patch of ground when there is no sky.
    pub wide: bool,
}
impl Default for Camera {
    fn default() -> Self {
        Self { yaw: 0.45, pitch: 0.2, roll: 0.0, zoom: 1.0, pan: [0.0; 2], textures: true, wire: false, aim: [0.0; 2], ground: [0.0; 2], wide: false }
    }
}
impl Camera {
    /// From the world to the camera, without moving.
    pub fn turn(&self, p: [f32; 3]) -> [f32; 3] {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = (-self.pitch).sin_cos(); // positive looks down from above
        let (sr, cr) = self.roll.sin_cos();
        let (x, z) = (p[0] * cy + p[2] * sy, p[2] * cy - p[0] * sy);
        let y = p[1] * cp - z * sp;
        [x * cr - y * sr, y * cr + x * sr, z * cp + p[1] * sp]
    }
    /// The way back.
    pub fn back(&self, [x, y, z]: [f32; 3]) -> [f32; 3] {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = (-self.pitch).sin_cos();
        let (sr, cr) = self.roll.sin_cos();
        let (x, y) = (x * cr + y * sr, y * cr - x * sr);
        let (y, z) = (y * cp + z * sp, z * cp - y * sp);
        [x * cy - z * sy, y, x * sy + z * cy]
    }
}

impl Scene {
    pub fn new(model: Model, surfaces: HashMap<i32, std::sync::Arc<Surface>>) -> Self {
        let (lo, hi) = model.bounds();
        let centre = std::array::from_fn(|i| (lo[i] + hi[i]) / 2.0);
        let used = model.parts.iter().flat_map(|p| &p.index);
        let radius = used
            .map(|i| {
                let p = model.verts[*i as usize].pos;
                (0..3).map(|a| (p[a] - centre[a]).powi(2)).sum::<f32>()
            })
            .fold(1.0, f32::max)
            .sqrt();
        // Nothing but particles, such as smoke: look at the place they come from.
        if let (true, Some(e)) = (model.parts.iter().all(|p| p.index.is_empty()), model.emitters.first()) {
            let at = model.verts[e.at[0] as usize].pos;
            return Self { model, surfaces, centre: at, radius: 400.0, floor: at[1], sparks: HashMap::new(), legs: None };
        }
        Self { model, surfaces, centre, radius, floor: lo[1], sparks: HashMap::new(), legs: None }
    }
    /// Seconds that particles stay on the ground it has left, at most two.
    pub fn trail(&self) -> f32 {
        self.sparks.values().map(|s| s.lasts()).fold(0.0, f32::max).min(2.0)
    }
    /// Another model with the same materials, seen from another place.
    pub fn with(&self, model: Model, centre: [f32; 3], radius: f32) -> Scene {
        Scene { model, surfaces: self.surfaces.clone(), centre, radius, floor: 0.0, sparks: HashMap::new(), legs: None }
    }

    /// The point in the middle of the picture.
    pub(crate) fn middle(&self, cam: &Camera) -> [f32; 3] {
        [self.centre[0] + cam.aim[0], self.centre[1], self.centre[2] + cam.aim[1]]
    }
    /// Transparent background, `aa` is the number of samples per side of a pixel.
    pub fn render(&self, w: usize, h: usize, cam: &Camera, aa: usize) -> Img {
        self.render_posed(w, h, cam, aa, None, &[])
    }
    /// The same with other positions and normals for the vertices, and with particles.
    pub fn render_posed(&self, w: usize, h: usize, cam: &Camera, aa: usize, pose: Option<&[([f32; 3], [f32; 3])]>, sprites: &[Sprite]) -> Img {
        self.draw(w.max(1), h.max(1), cam, aa.max(1), pose, sprites)
    }

    /// Parts with their materials, and whether they are see-through; those come last.
    pub(crate) fn ordered(&self) -> Vec<(Option<&Surface>, &crate::model::Part, bool)> {
        let glass = |s: Option<&Surface>, p: &crate::model::Part| match s.map_or(0, |s| s.material.alpha) {
            2 => true,
            // Plain colours can be see-through as well.
            0 => p.index.first().is_some_and(|i| (1..250).contains(&self.model.verts[*i as usize].alpha)),
            _ => false,
        };
        let mut parts: Vec<_> = self.model.parts.iter().map(|p| (self.surfaces.get(&p.material).map(|s| &**s), p)).map(|(s, p)| (s, p, glass(s, p))).collect();
        parts.sort_by_key(|p| p.2);
        parts
    }
    /// The particles as they lie on a picture of this size, the farthest first.
    pub(crate) fn dots(&self, [w, h]: [usize; 2], cam: &Camera, sprites: &[Sprite]) -> Vec<Dot<'_>> {
        let (sy, cy) = cam.yaw.sin_cos();
        let (sp, cp) = (-cam.pitch).sin_cos(); // positive looks down from above
        let (sr, cr) = cam.roll.sin_cos();
        let turn = |p: [f32; 3]| {
            let (x, z) = (p[0] * cy + p[2] * sy, p[2] * cy - p[0] * sy);
            let y = p[1] * cp - z * sp;
            [x * cr - y * sr, y * cr + x * sr, z * cp + p[1] * sp]
        };
        let (dist, middle) = (self.radius * 3.6, self.middle(cam));
        let scale = w.min(h) as f32 * 0.5 * 3.4 * cam.zoom;
        // Particles, the farthest first.
        let mut dots: Vec<(f32, Dot)> = sprites
            .iter()
            .filter(|_| !cam.wire)
            .filter_map(|s| {
                let project = |p: [f32; 3]| {
                    let q = turn(std::array::from_fn(|i| p[i] - middle[i]));
                    let iz = 1.0 / (q[2] + dist).max(self.radius * 0.05);
                    [w as f32 * (0.5 + cam.pan[0]) + q[0] * iz * scale, h as f32 * (0.5 + cam.pan[1]) - q[1] * iz * scale, iz]
                };
                let p = project(s.pos);
                if p[2] * self.radius * 0.2 > 1.0 {
                    return None;
                }
                let px = p[2] * scale * 0.5;
                let (sin, cos) = s.angle.sin_cos();
                let (r, u) = (s.size[0] * px, s.size[1] * px);
                // Half its width and height on the screen; up is negative there.
                let (x, y) = match s.face {
                    Face::Camera => ([cos * r, sin * r, 0.0], [sin * u, -cos * u, 0.0]),
                    Face::Along(way) => {
                        let v = turn(way);
                        let len = v.iter().map(|x| x * x).sum::<f32>().sqrt();
                        let flat = v[0].hypot(v[1]);
                        if flat < 1e-3 * len.max(1.0) {
                            ([cos * r, sin * r, 0.0], [sin * u, -cos * u, 0.0])
                        } else {
                            let d = [v[0] / flat, -v[1] / flat];
                            let u = u * (flat / len).max(0.05);
                            ([-d[1] * r, d[0] * r, 0.0], [d[0] * u, d[1] * u, 0.0])
                        }
                    }
                    Face::Flat([right, up]) => {
                        let axis = |a: f32, b: f32, size: f32| {
                            let e = project(std::array::from_fn(|i| s.pos[i] + (right[i] * a + up[i] * b) * size * 0.5));
                            [e[0] - p[0], e[1] - p[1], e[2] - p[2]]
                        };
                        (axis(cos, sin, s.size[0]), axis(-sin, cos, s.size[1]))
                    }
                };
                let surface = self.surfaces.get(&s.material).filter(|_| cam.textures);
                let across = x[0].hypot(x[1]).max(y[0].hypot(y[1])).max(0.5) * 2.0;
                let map = surface.and_then(|s| s.texture.as_ref());
                let level = map.map_or(0, |t| ((t.0[0].w as f32 * s.tile[2] / across).max(1.0).log2() as usize).min(t.0.len() - 1));
                Dot::new(p, x, y, s, map.map(|t| &t.0[level]), level).map(|d| (if s.sort == s.pos { p[2] } else { project(s.sort)[2] }, d))
            })
            .collect();
        dots.sort_by(|a, b| a.0.total_cmp(&b.0));
        dots.into_iter().map(|d| d.1).collect()
    }

    /// Edges are found with `aa` x `aa` samples in each pixel, but colours are mostly worked out
    /// once per pixel. Particles come last, on the finished pixels.
    fn draw(&self, out_w: usize, out_h: usize, cam: &Camera, aa: usize, pose: Option<&[([f32; 3], [f32; 3])]>, sprites: &[Sprite]) -> Img {
        let (w, h) = (out_w * aa, out_h * aa);
        let (sy, cy) = cam.yaw.sin_cos();
        let (sp, cp) = (-cam.pitch).sin_cos(); // positive looks down from above
        let (sr, cr) = cam.roll.sin_cos();
        let turn = |p: [f32; 3]| {
            let (x, z) = (p[0] * cy + p[2] * sy, p[2] * cy - p[0] * sy);
            let y = p[1] * cp - z * sp;
            [x * cr - y * sr, y * cr + x * sr, z * cp + p[1] * sp]
        };
        let (dist, middle) = (self.radius * 3.6, self.middle(cam));
        let scale = w.min(h) as f32 * 0.5 * 3.4 * cam.zoom;
        let light = {
            let l = [-0.45f32, 0.75, -0.6];
            let n = l.iter().map(|x| x * x).sum::<f32>().sqrt();
            l.map(|x| x / n)
        };
        let verts: Vec<V> = self
            .model
            .verts
            .par_iter()
            .enumerate()
            .map(|(i, v)| {
                let (pos, normal) = pose.and_then(|p| p.get(i).copied()).unwrap_or((v.pos, v.normal));
                let q = turn(std::array::from_fn(|i| pos[i] - middle[i]));
                let iz = 1.0 / (q[2] + dist).max(self.radius * 0.05);
                let n = turn(normal);
                let d = (0..3).map(|i| n[i] * light[i]).sum::<f32>();
                let len = n.iter().map(|x| x * x).sum::<f32>().sqrt();
                let shade = if len < 0.01 { 1.0 } else { 0.62 + 0.55 * (d / len).max(-0.35) };
                let c = hsl_to_rgb(v.hsl);
                V {
                    p: [
                        w as f32 * (0.5 + cam.pan[0]) + q[0] * iz * scale,
                        h as f32 * (0.5 + cam.pan[1]) - q[1] * iz * scale,
                        iz,
                    ],
                    uv: v.uv,
                    c: [c[0], c[1], c[2], v.alpha as f32 / 255.0],
                    shade,
                    facing: n[2],
                }
            })
            .collect();

        // See-through parts are drawn last.
        let parts = self.ordered();
        let band_rows = BAND * aa;
        let behind = 1.0 / (self.radius * 0.05);
        let mut tris: Vec<Tri> = vec![];
        let mut solid = 0;
        for (surface, part, blend) in &parts {
            let tex = surface.filter(|_| cam.textures).and_then(|s| s.texture.as_ref());
            let mat = surface.map(|s| s.material);
            // Nothing that reaches behind the camera.
            let there = |t: &&[u32; 3]| t.iter().all(|i| verts[*i as usize].p[2] < behind);
            tris.par_extend(part.index.as_chunks::<3>().0.par_iter().filter(there).filter_map(|t| Tri::new(t.map(|i| &verts[i as usize]), tex, mat, *blend, h)));
            if !blend {
                solid = tris.len();
            }
        }
        let mut bands: Vec<Vec<u32>> = vec![vec![]; out_h.div_ceil(BAND)];
        for (i, t) in tris.iter().enumerate() {
            bands[t.rows[0] / band_rows..=(t.rows[1] - 1) / band_rows].iter_mut().for_each(|b| b.push(i as u32));
        }
        let dots = self.dots([out_w, out_h], cam, sprites);
        // The game lights and tone-maps its scenes: lift the mid tones.
        let tone: Vec<u8> = (0..=4096).map(|i| ((i as f32 / 4096.0).powf(0.8) * 255.0) as u8).collect();

        let mut img = Img::new(out_w, out_h);
        img.px.par_chunks_mut(out_w * 4 * BAND).enumerate().for_each(|(band, out)| {
            let y0 = band * band_rows;
            let out_rows = out.len() / (out_w * 4);
            let rows = out_rows * aa;
            // The columns in which there is anything at all.
            let mut wide = (out_w, 0);
            for i in &bands[band] {
                let c = tris[*i as usize].columns(w);
                wide = (wide.0.min(c.start / aa), wide.1.max(c.end.div_ceil(aa)));
            }
            for d in dots.iter().filter(|d| !d.lines(band * BAND, out_rows).is_empty()) {
                let c = d.columns(out_w);
                if !c.is_empty() {
                    wide = (wide.0.min(c.start), wide.1.max(c.end));
                }
            }
            let wide = wide.0..wide.1.min(out_w);
            if wide.is_empty() {
                return;
            }
            let mut room = ROOM.take();
            let Room { depth, front, many, known, layer } = &mut room;
            let fine = wide.start * aa..wide.end * aa;
            wipe(depth, w, rows, &fine, 0.0);
            // First only which triangle is in front, then the colours of what can be seen.
            wipe(front, w, rows, &fine, 0);
            let split = bands[band].partition_point(|i| (*i as usize) < solid);
            for i in &bands[band][..split] {
                let t = &tris[*i as usize];
                t.pixels(y0, rows, w, cam.wire, |x, y, at| {
                    let di = (y - y0) * w + x;
                    let z = t.depth(at) * t.bias;
                    if z > depth[di] && (!t.holes || t.is_there(at)) {
                        (depth[di], front[di]) = (z, i + 1);
                    }
                });
            }
            let light = |c: [f32; 4], shade: f32| -> [u8; 3] { std::array::from_fn(|i| tone[((c[i] * shade).clamp(0.0, 1.0) * 4096.0) as usize]) };
            let shade = |i: u32, x: f32, y: f32| -> [u8; 4] {
                let t = &tris[i as usize - 1];
                let (c, l) = t.colour(t.place(x, y));
                let [r, g, b] = light(c, l);
                [r, g, b, 255]
            };
            if aa > 1 {
                wipe(many, w, rows, &fine, [0; 4]);
            }
            if aa == 1 {
                for (y, x) in (0..out_rows).flat_map(|y| wide.clone().map(move |x| (y, x))) {
                    let di = y * w + x;
                    if front[di] > 0 {
                        out[di * 4..di * 4 + 4].copy_from_slice(&shade(front[di], x as f32 + 0.5, (y0 + y) as f32 + 0.5));
                    }
                }
            } else {
                let px = &mut *many;
                for (y, x) in (0..out_rows).flat_map(|y| wide.clone().map(move |x| (y, x))) {
                    let at = |k: usize| (y * aa + k / aa) * w + x * aa + k % aa;
                    let first = front[at(0)];
                    if (1..aa * aa).all(|k| front[at(k)] == first) {
                        if first > 0 {
                            let half = aa as f32 * 0.5;
                            let c = shade(first, (x * aa) as f32 + half, (y0 + y * aa) as f32 + half);
                            (0..aa * aa).for_each(|k| px[at(k)] = c);
                        }
                        continue;
                    }
                    for k in 0..aa * aa {
                        let i = front[at(k)];
                        if i == 0 {
                            continue;
                        }
                        // The same triangle in this pixel has its colour already.
                        px[at(k)] = match (0..k).find(|q| front[at(*q)] == i) {
                            Some(q) => px[at(q)],
                            None => shade(i, (x * aa + k % aa) as f32 + 0.5, (y0 + y * aa + k / aa) as f32 + 0.5),
                        };
                    }
                }
            }
            let px: &mut [[u8; 4]] = if aa == 1 { out.as_chunks_mut::<4>().0 } else { &mut *many };
            // Colours of the triangle in hand, one for each pixel.
            if aa > 1 && split < bands[band].len() {
                wipe(known, out_w, out_rows, &wide, (0, [0.0; 4]));
            }
            for i in &bands[band][split..] {
                let t = &tris[*i as usize];
                t.pixels(y0, rows, w, cam.wire, |x, y, at| {
                    let di = (y - y0) * w + x;
                    let z = t.depth(at) * t.bias;
                    if z <= depth[di] || t.holes && !t.is_there(at) {
                        return;
                    }
                    let work = || {
                        let (c, l) = t.colour(at);
                        let [r, g, b] = light(c, l).map(|v| v as f32);
                        [r, g, b, c[3]]
                    };
                    let c = if aa == 1 {
                        work()
                    } else {
                        let k = &mut known[(y - y0) / aa * out_w + x / aa];
                        if k.0 != i + 1 {
                            *k = (i + 1, work());
                        }
                        k.1
                    };
                    if c[3] < 0.004 {
                        return;
                    }
                    over(&mut px[di], [c[0], c[1], c[2]], c[3]);
                    if c[3] > 0.5 {
                        depth[di] = z;
                    }
                });
            }
            if aa > 1 {
                shrink(many, out, out_w, aa, &wide);
            }
            paint_dots(&dots, out, layer, &Depth { all: depth, aa, w: out_w }, band * BAND, out_rows, out_w);
            ROOM.set(room);
        });
        img
    }
}
/// Lines of the picture that are drawn together.
const BAND: usize = 16;

/// Memory for a band, kept by each thread: getting it anew for every picture takes long.
#[derive(Default)]
struct Room {
    depth: Vec<f32>,
    front: Vec<u32>,
    many: Vec<[u8; 4]>,
    known: Vec<(u32, [f32; 4])>,
    layer: Vec<[f32; 4]>,
}
thread_local! {
    static ROOM: std::cell::Cell<Room> = std::cell::Cell::default();
}
/// Makes the columns that will be used empty; the others keep whatever they had.
fn wipe<T: Copy>(v: &mut Vec<T>, w: usize, rows: usize, wide: &std::ops::Range<usize>, with: T) {
    v.resize(w * rows, with);
    v.chunks_exact_mut(w).for_each(|r| r[wide.clone()].fill(with));
}

/// The mean of the samples of each pixel.
fn shrink(many: &[[u8; 4]], out: &mut [u8], w: usize, aa: usize, wide: &std::ops::Range<usize>) {
    let out = out.as_chunks_mut::<4>().0;
    for (y, x) in (0..out.len() / w).flat_map(|y| wide.clone().map(move |x| (y, x))) {
        let at = |k: usize| many[(y * aa + k / aa) * w * aa + x * aa + k % aa];
        let o = &mut out[y * w + x];
        let first = at(0);
        if (1..aa * aa).all(|k| at(k) == first) {
            *o = first;
            continue;
        }
        let mut s = [0u32; 4];
        for k in 0..aa * aa {
            let p = at(k);
            let a = p[3] as u32;
            (0..3).for_each(|c| s[c] += p[c] as u32 * a);
            s[3] += a;
        }
        if s[3] > 0 {
            *o = [(s[0] / s[3]) as u8, (s[1] / s[3]) as u8, (s[2] / s[3]) as u8, (s[3] / (aa * aa) as u32) as u8];
        }
    }
}

/// A corner on the screen.
struct V {
    p: [f32; 3], // screen x, y and 1/depth
    uv: [f32; 2],
    c: [f32; 4],
    shade: f32,
    facing: f32,
}
/// A triangle ready to be drawn.
struct Tri<'a> {
    v: [&'a V; 3],
    inv: f32,
    rows: [usize; 2],
    tex: Option<&'a Img>,
    tint: f32,
    see_through: bool,
    /// Cut-out texture: solid from here on.
    cutoff: Option<f32>,
    /// Some of its pixels may be missing.
    holes: bool,
    bias: f32,
}
impl<'a> Tri<'a> {
    fn new(v: [&'a V; 3], tex: Option<&'a MipMap>, mat: Option<Material>, blend: bool, h: usize) -> Option<Self> {
        let [a, b, c] = v;
        let area = (b.p[0] - a.p[0]) * (c.p[1] - a.p[1]) - (c.p[0] - a.p[0]) * (b.p[1] - a.p[1]);
        if area.abs() < 1e-6 || !area.is_finite() {
            return None;
        }
        let top = a.p[1].min(b.p[1]).min(c.p[1]).max(0.0) as usize;
        let end = (a.p[1].max(b.p[1]).max(c.p[1]).ceil().max(0.0) as usize).min(h);
        if top >= end {
            return None;
        }
        // Texture level from how many texels fall on one pixel.
        let tex = tex.filter(|_| mat.is_some()).map(|t| {
            let (p, q) = ([b.uv[0] - a.uv[0], b.uv[1] - a.uv[1]], [c.uv[0] - a.uv[0], c.uv[1] - a.uv[1]]);
            let texels = (p[0] * q[1] - p[1] * q[0]).abs() * (t.0[0].w * t.0[0].h) as f32;
            let level = ((texels / area.abs()).log2() * 0.5 + 0.3).clamp(0.0, (t.0.len() - 1) as f32);
            &t.0[level as usize]
        });
        let cutoff = mat.filter(|m| m.alpha == 1 && tex.is_some()).map(|m| m.cutoff as f32 / 255.0);
        Some(Self {
            v,
            inv: 1.0 / area,
            rows: [top, end],
            tex,
            tint: mat.map_or(0.0, |m| m.tint),
            see_through: mat.is_some_and(|m| m.alpha == 2),
            cutoff,
            holes: cutoff.is_some() || !blend && v.iter().any(|v| v.c[3] < 0.004),
            // Thin things have a front and a back in the same place: let the front win.
            bias: if a.facing + b.facing + c.facing > 0.0 { 0.997 } else { 1.0 },
        })
    }
    fn columns(&self, w: usize) -> std::ops::Range<usize> {
        let [a, b, c] = self.v.map(|v| v.p[0]);
        (a.min(b).min(c).max(0.0) as usize).min(w)..(a.max(b).max(c).ceil().max(0.0) as usize).min(w)
    }
    /// Shares of the three corners in a point.
    #[inline]
    fn place(&self, x: f32, y: f32) -> [f32; 3] {
        let [a, b, c] = self.v.map(|v| &v.p);
        let u = ((b[0] - x) * (c[1] - y) - (c[0] - x) * (b[1] - y)) * self.inv;
        let v = ((c[0] - x) * (a[1] - y) - (a[0] - x) * (c[1] - y)) * self.inv;
        [u, v, 1.0 - u - v]
    }
    #[inline]
    fn depth(&self, at: [f32; 3]) -> f32 {
        at[0] * self.v[0].p[2] + at[1] * self.v[1].p[2] + at[2] * self.v[2].p[2]
    }
    /// Calls `f` for the pixels inside, in the rows from `y0` on.
    #[inline]
    fn pixels(&self, y0: usize, rows: usize, w: usize, wire: bool, mut f: impl FnMut(usize, usize, [f32; 3])) {
        let [a, b, c] = self.v.map(|v| &v.p);
        let lo = a[0].min(b[0]).min(c[0]).max(0.0);
        let hi = a[0].max(b[0]).max(c[0]).min(w as f32);
        // How the shares change with x.
        let (du, dv) = ((b[1] - c[1]) * self.inv, (c[1] - a[1]) * self.inv);
        let slope = [du, dv, -du - dv];
        for y in self.rows[0].max(y0)..self.rows[1].min(y0 + rows) {
            let fy = y as f32 + 0.5;
            let first = self.place(lo, fy);
            let (mut from, mut to) = (lo, hi);
            for (e, d) in first.into_iter().zip(slope) {
                if d > 1e-9 {
                    from = from.max(lo - e / d);
                } else if d < -1e-9 {
                    to = to.min(lo - e / d);
                }
            }
            // One more on both sides, the exact test follows.
            for x in (from - 1.5).max(0.0) as usize..((to + 1.5).max(0.0) as usize).min(w) {
                let step = x as f32 + 0.5 - lo;
                let mut at: [f32; 3] = std::array::from_fn(|i| first[i] + slope[i] * step);
                if at[0].min(at[1]).min(at[2]) < 1e-3 {
                    // Neighbours must agree about their common side.
                    at = self.place(x as f32 + 0.5, fy);
                }
                if at[0] < 0.0 || at[1] < 0.0 || at[2] < 0.0 || wire && !self.edge(at) {
                    continue;
                }
                f(x, y, at);
            }
        }
    }
    /// Less than a pixel from one of the sides.
    fn edge(&self, at: [f32; 3]) -> bool {
        let [a, b, c] = self.v;
        let e = |k: f32, p: &V, q: &V| k / self.inv.abs() / ((p.p[0] - q.p[0]).hypot(p.p[1] - q.p[1])).max(0.01);
        e(at[0], b, c).min(e(at[1], a, c)).min(e(at[2], a, b)) <= 1.0
    }
    /// Shares corrected for the distance.
    #[inline]
    fn deep(&self, at: [f32; 3]) -> [f32; 3] {
        let z = 1.0 / self.depth(at);
        [at[0] * self.v[0].p[2] * z, at[1] * self.v[1].p[2] * z, at[2] * self.v[2].p[2] * z]
    }
    #[inline]
    fn uv(&self, k: [f32; 3]) -> [f32; 2] {
        let [a, b, c] = self.v.map(|v| &v.uv);
        [k[0] * a[0] + k[1] * b[0] + k[2] * c[0], k[0] * a[1] + k[1] * b[1] + k[2] * c[1]]
    }
    fn is_there(&self, at: [f32; 3]) -> bool {
        let k = self.deep(at);
        if let (Some(t), Some(least)) = (self.tex, self.cutoff) {
            let uv = self.uv(k);
            if sample(t, uv[0], uv[1])[3] < least {
                return false;
            }
        }
        k[0] * self.v[0].c[3] + k[1] * self.v[1].c[3] + k[2] * self.v[2].c[3] >= 0.004
    }
    /// Colour without light, and the light.
    #[inline]
    fn colour(&self, at: [f32; 3]) -> ([f32; 4], f32) {
        let k = self.deep(at);
        let [a, b, c] = self.v;
        let mut col: [f32; 4] = std::array::from_fn(|i| k[0] * a.c[i] + k[1] * b.c[i] + k[2] * c.c[i]);
        if let Some(t) = self.tex {
            let uv = self.uv(k);
            let p = sample(t, uv[0], uv[1]);
            for i in 0..3 {
                col[i] = (1.0 + (col[i] - 1.0) * self.tint) * p[i];
            }
            if self.see_through {
                col[3] *= p[3];
            }
        }
        let shade = k[0] * a.shade + k[1] * b.shade + k[2] * c.shade;
        // Textures are as bright as they should be: this takes back the lift of the mid tones,
        // which is for the colours of models.
        if self.tex.is_some() && self.tint < 1.0 && shade > 0.0 {
            for v in &mut col[..3] {
                let x = (*v * shade).clamp(0.0, 1.0);
                *v = (x * (x.sqrt().sqrt() * (1.0 - self.tint) + self.tint)) / shade;
            }
        }
        (col, shade)
    }
}
/// Lays a colour (0 to 255) over a pixel.
#[inline]
fn over(o: &mut [u8], c: [f32; 3], k: f32) {
    let under = o[3] as f32 / 255.0 * (1.0 - k);
    let total = k + under;
    for i in 0..3 {
        o[i] = ((c[i] * k + o[i] as f32 * under) / total) as u8;
    }
    o[3] = (total * 255.0) as u8;
}

/// A particle on the screen: a small picture with two directions.
pub(crate) struct Dot<'a> {
    pub p: [f32; 3],
    pub x: [f32; 3],
    pub y: [f32; 3],
    inv: f32,
    pub glow: bool,
    pub tile: [f32; 4],
    pub colour: [f32; 4],
    /// Which of the smaller versions of its texture.
    pub level: usize,
    pub material: i32,
    pub tex: Option<&'a Img>,
}
impl<'a> Dot<'a> {
    fn new(p: [f32; 3], mut x: [f32; 3], mut y: [f32; 3], s: &Sprite, tex: Option<&'a Img>, level: usize) -> Option<Self> {
        // Never thinner than a pixel, or it would flicker.
        for v in [&mut x, &mut y] {
            let l = v[0].hypot(v[1]);
            if l > 1e-4 && l < 0.6 {
                (v[0], v[1]) = (v[0] * 0.6 / l, v[1] * 0.6 / l);
            }
        }
        let area = x[0] * y[1] - x[1] * y[0];
        (area.abs() > 1e-3 && area.is_finite()).then_some(Self { p, x, y, inv: 1.0 / area, glow: s.glow, tile: s.tile, colour: s.colour, level, material: s.material, tex })
    }
    /// The pixels of a line it may cover.
    fn span(&self, y: usize, w: usize) -> std::ops::Range<usize> {
        let dy = y as f32 + 0.5 - self.p[1];
        let (mut lo, mut hi) = (0.0f32, w as f32);
        // Right and up must be between -1 and 1; both change evenly along the line.
        for (step, at) in [(self.y[1] * self.inv, -dy * self.y[0] * self.inv), (-self.x[1] * self.inv, dy * self.x[0] * self.inv)] {
            if step.abs() < 1e-9 {
                if at.abs() > 1.0 {
                    return 0..0;
                }
                continue;
            }
            let (a, b) = ((-1.0 - at) / step, (1.0 - at) / step);
            (lo, hi) = (lo.max(a.min(b) + self.p[0] - 0.5), hi.min(a.max(b) + self.p[0] + 0.5));
        }
        if hi <= lo { 0..0 } else { lo.ceil() as usize..(hi.ceil() as usize).min(w) }
    }
    /// All columns it may touch.
    fn columns(&self, w: usize) -> std::ops::Range<usize> {
        let r = self.x[0].abs() + self.y[0].abs();
        ((self.p[0] - r).max(0.0) as usize).min(w)..((self.p[0] + r).ceil().max(0.0) as usize).min(w)
    }
    fn lines(&self, y0: usize, rows: usize) -> std::ops::Range<usize> {
        let reach = self.x[1].abs() + self.y[1].abs();
        ((self.p[1] - reach).max(y0 as f32) as usize).max(y0)..((self.p[1] + reach).ceil().max(0.0) as usize).min(y0 + rows)
    }
    /// The same dot when only every `step`th pixel is looked at.
    fn coarse(&self, step: usize) -> Self {
        let k = 1.0 / step as f32;
        let small = |v: [f32; 3]| [v[0] * k, v[1] * k, v[2]];
        let p = small(self.p);
        Self { p: [p[0] + 0.5, p[1] + 0.5, p[2]], x: small(self.x), y: small(self.y), inv: self.inv * (step * step) as f32, ..*self }
    }
    /// How many pixels may lie between two looks without anything getting lost: about one pixel
    /// of its picture.
    fn step(&self) -> usize {
        let Some(t) = self.tex else { return 1 };
        let one = |v: [f32; 3], part: f32, n: usize| v[0].hypot(v[1]) * 2.0 / (part * n as f32);
        match one(self.x, self.tile[2], t.w).min(one(self.y, self.tile[3], t.h)) {
            m if m >= 7.0 => 8,
            m if m >= 3.5 => 4,
            m if m >= 1.8 => 2,
            _ => 1,
        }
    }
    /// Nearest and farthest 1/depth.
    fn reach(&self) -> [f32; 2] {
        let r = self.x[2].abs() + self.y[2].abs();
        [self.p[2] - r, self.p[2] + r]
    }
    /// Its light in a point, how much of the picture it covers, and how much of the colours
    /// behind stays. `seen` tells from its depth which part of it is not hidden.
    #[inline]
    fn at(&self, dx: f32, dy: f32, seen: impl FnOnce(f32) -> f32) -> Option<([f32; 3], f32, f32)> {
        let (u, v) = ((dx * self.y[1] - dy * self.y[0]) * self.inv, (dy * self.x[0] - dx * self.x[1]) * self.inv);
        if u.abs() > 1.0 || v.abs() > 1.0 {
            return None;
        }
        let part = seen(self.p[2] + u * self.x[2] + v * self.y[2]);
        if part <= 0.0 {
            return None;
        }
        let mut c = self.colour;
        match self.tex {
            Some(t) => {
                let place = |v: f32, i: usize, n: usize| {
                    // Not to the very edge: the next picture of the texture begins there.
                    let half = (0.5 / n as f32).min(self.tile[i + 2] * 0.5);
                    (self.tile[i] + ((v * 0.5 + 0.5) * self.tile[i + 2]).clamp(half, self.tile[i + 2] - half)) * n as f32 - 0.5
                };
                let p = inside(t, place(u, 0, t.w), place(-v, 1, t.h));
                (0..4).for_each(|i| c[i] *= p[i]);
            }
            // Without a picture they are round.
            None => c[3] *= ((1.0 - u.hypot(v)) * self.x[0].hypot(self.x[1]).max(1.0)).clamp(0.0, 1.0),
        }
        c[3] *= part;
        if c[3] <= 0.002 {
            return None;
        }
        let light = [c[0] * c[3], c[1] * c[3], c[2] * c[3]];
        Some(if self.glow { (light, light[0].max(light[1]).max(light[2]).min(1.0), 1.0) } else { (light, c[3], 1.0 - c[3]) })
    }
}

/// Depth of all samples of a band.
struct Depth<'a> {
    all: &'a [f32],
    aa: usize,
    w: usize,
}
impl Depth<'_> {
    /// Part of a pixel in which something at this depth is in front.
    #[inline]
    fn seen(&self, x: usize, y: usize, z: f32) -> f32 {
        let aa = self.aa;
        let n = (0..aa * aa).filter(|k| z > self.all[(y * aa + k / aa) * self.w * aa + x * aa + k % aa]).count();
        n as f32 / (aa * aa) as f32
    }
    /// Part of a pixel that shows the model.
    #[inline]
    fn model(&self, x: usize, y: usize) -> f32 {
        1.0 - self.seen(x, y, f32::MIN_POSITIVE)
    }
    /// Farthest and nearest of the model in a block of pixels, and whether there is none of it
    /// in some places.
    fn range(&self, x: std::ops::Range<usize>, y: std::ops::Range<usize>) -> ([f32; 2], bool) {
        let (mut r, mut open) = ([f32::MAX, 0.0f32], false);
        for y in y.start * self.aa..y.end * self.aa {
            for z in &self.all[y * self.w * self.aa + x.start * self.aa..y * self.w * self.aa + x.end * self.aa] {
                if *z > 0.0 {
                    r = [r[0].min(*z), r[1].max(*z)];
                } else {
                    open = true;
                }
            }
        }
        (r, open)
    }
}

/// Several dots on top of each other: their light, how much of the colours behind stays, and
/// how much of the background still shows.
#[derive(Clone, Copy)]
struct Veil([f32; 5]);
impl Veil {
    const NONE: Self = Self([0.0, 0.0, 0.0, 1.0, 1.0]);
    #[inline]
    fn add(&mut self, (light, cover, keep): ([f32; 3], f32, f32)) {
        let v = &mut self.0;
        *v = [light[0] + v[0] * keep, light[1] + v[1] * keep, light[2] + v[2] * keep, v[3] * keep, v[4] * (1.0 - cover)];
    }
    #[inline]
    fn put(&mut self, front: &Self) {
        let (v, f) = (&mut self.0, &front.0);
        *v = [f[0] + v[0] * f[3], f[1] + v[1] * f[3], f[2] + v[2] * f[3], v[3] * f[3], v[4] * f[4]];
    }
    #[inline]
    fn mix(&self, to: &Self, k: f32) -> Self {
        Self(std::array::from_fn(|i| self.0[i] + (to.0[i] - self.0[i]) * k))
    }
    /// Between four corners.
    #[inline]
    fn between(c: &[Self; 4], x: f32, y: f32) -> Self {
        c[0].mix(&c[1], x).mix(&c[2].mix(&c[3], x), y)
    }
    #[inline]
    fn over(&self, o: &mut [f32; 4]) {
        let v = &self.0;
        *o = [v[0] + o[0] * v[3], v[1] + o[1] * v[3], v[2] + o[2] * v[3], 1.0 - (1.0 - o[3]) * v[4]];
    }
}

/// Paints all dots on a band, the farthest first. Big soft ones are looked at in a coarse grid
/// with even steps in between; there can be hundreds of them in the same place.
fn paint_dots(dots: &[Dot], px: &mut [u8], layer: &mut Vec<[f32; 4]>, depth: &Depth, y0: usize, rows: usize, w: usize) {
    let here: Vec<&Dot> = dots.iter().filter(|d| !d.lines(y0, rows).is_empty()).collect();
    let across = |d: &Dot| d.columns(w);
    let (from, to) = here.iter().map(|d| across(d)).filter(|r| !r.is_empty()).fold((w, 0), |a, r| (a.0.min(r.start), a.1.max(r.end)));
    if from >= to {
        return;
    }
    // Colours that are already multiplied by how solid they are.
    layer.resize(w * rows, [0.0; 4]);
    for y in 0..rows {
        for x in from..to {
            let p = &px[(y * w + x) * 4..][..4];
            let k = p[3] as f32 / 255.0;
            layer[y * w + x] = [p[0] as f32 / 255.0 * k, p[1] as f32 / 255.0 * k, p[2] as f32 / 255.0 * k, k];
        }
    }
    let mut rest = &here[..];
    while let Some(d) = rest.first() {
        let soft = d.step() > 1;
        let (run, next) = rest.split_at(rest.iter().position(|d| (d.step() > 1) != soft).unwrap_or(rest.len()));
        rest = next;
        let lines = run.iter().map(|d| d.lines(y0, rows)).fold((y0 + rows, y0), |a, r| (a.0.min(r.start), a.1.max(r.end)));
        let wide = run.iter().map(|d| across(d)).fold((w, 0), |a, r| (a.0.min(r.start), a.1.max(r.end)));
        let all: usize = run.iter().map(|d| across(d).len() * d.lines(y0, rows).len()).sum();
        if soft && wide.0 < wide.1 && all > 2 * (lines.1 - lines.0) * (wide.1 - wide.0) {
            paint_soft(run, layer, depth, [y0, rows, w], lines.0..lines.1, wide.0..wide.1);
            continue;
        }
        for d in run {
            for y in d.lines(y0, rows) {
                let dy = y as f32 + 0.5 - d.p[1];
                for x in d.span(y, w) {
                    if let Some((light, cover, keep)) = d.at(x as f32 + 0.5 - d.p[0], dy, |z| depth.seen(x, y - y0, z)) {
                        let o = &mut layer[(y - y0) * w + x];
                        *o = [light[0] + o[0] * keep, light[1] + o[1] * keep, light[2] + o[2] * keep, cover + o[3] * (1.0 - cover)];
                    }
                }
            }
        }
    }
    for y in 0..rows {
        for x in from..to {
            let c = layer[y * w + x];
            if c[3] > 0.0 {
                let k = 255.0 / c[3];
                px[(y * w + x) * 4..][..4].copy_from_slice(&[(c[0] * k + 0.5) as u8, (c[1] * k + 0.5) as u8, (c[2] * k + 0.5) as u8, (c[3] * 255.0 + 0.5) as u8]);
            }
        }
    }
}
fn paint_soft(run: &[&Dot], layer: &mut [[f32; 4]], depth: &Depth, [y0, rows, w]: [usize; 3], lines: std::ops::Range<usize>, wide: std::ops::Range<usize>) {
    let g = run.iter().map(|d| d.step()).min().unwrap_or(1);
    // Corners of the grid, as if nothing were in front.
    let (cw, ch) = (w / g + 2, rows / g + 2);
    let mut grid = vec![Veil::NONE; cw * ch];
    for d in run {
        let d = d.coarse(g);
        for y in d.lines(y0 / g, ch) {
            let dy = y as f32 + 0.5 - d.p[1];
            for x in d.span(y, cw) {
                if let Some(v) = d.at(x as f32 + 0.5 - d.p[0], dy, |_| 1.0) {
                    grid[(y - y0 / g) * cw + x].add(v);
                }
            }
        }
    }
    let reach = run.iter().map(|d| d.reach()).fold([f32::MAX, f32::MIN], |a, r| [a[0].min(r[0]), a[1].max(r[1])]);
    // What lies on the model in a block: layers with even steps in between, and dots that go
    // through its surface just there.
    enum Part<'a, 'b> {
        Even([Veil; 4]),
        Exact(&'a Dot<'b>),
    }
    let mut parts: Vec<Part> = vec![];
    for by in (lines.start - y0) / g..(lines.end - y0).div_ceil(g) {
        let ys = by * g..((by + 1) * g).min(rows);
        for bx in wide.start / g..wide.end.div_ceil(g) {
            let xs = bx * g..((bx + 1) * g).min(w);
            let c = by * cw + bx;
            let free = [grid[c], grid[c + 1], grid[c + cw], grid[c + cw + 1]];
            if free.iter().all(|v| v.0[4] == 1.0 && v.0[3] == 1.0) {
                continue;
            }
            let ([back, front], open) = depth.range(xs.clone(), ys.clone());
            if front == 0.0 || reach[0] > front {
                // Nothing in the way.
                even(&free, layer, w, g, &xs, &ys);
                continue;
            }
            parts.clear();
            if reach[1] > back {
                let mid = [(bx * g + g / 2) as f32, (y0 + by * g + g / 2) as f32];
                for d in run {
                    let r = d.reach();
                    if r[1] <= back || (0..2).any(|i| (mid[i] - d.p[i]).abs() > d.x[i].abs() + d.y[i].abs() + g as f32) {
                        continue;
                    }
                    if r[0] <= front {
                        parts.push(Part::Exact(d));
                        continue;
                    }
                    if !matches!(parts.last(), Some(Part::Even(_))) {
                        parts.push(Part::Even([Veil::NONE; 4]));
                    }
                    if let Some(Part::Even(c)) = parts.last_mut() {
                        for (k, v) in c.iter_mut().enumerate() {
                            let (x, y) = ((bx + k % 2) * g, y0 + (by + k / 2) * g);
                            if let Some(a) = d.at(x as f32 - d.p[0], y as f32 - d.p[1], |_| 1.0) {
                                v.add(a);
                            }
                        }
                    }
                }
            }
            if let ([Part::Even(c)], false) = (&parts[..], open) {
                even(c, layer, w, g, &xs, &ys);
                continue;
            }
            if parts.is_empty() && !open {
                continue; // all hidden
            }
            for y in ys.clone() {
                for x in xs.clone() {
                    let (kx, ky) = (((x - bx * g) as f32 + 0.5) / g as f32, ((y - by * g) as f32 + 0.5) / g as f32);
                    let solid = if open { depth.model(x, y) } else { 1.0 };
                    let mut v = Veil::NONE;
                    if solid > 0.0 {
                        for p in &parts {
                            match p {
                                Part::Even(c) => v.put(&Veil::between(c, kx, ky)),
                                Part::Exact(d) => {
                                    let seen = |z: f32| (depth.seen(x, y, z) - 1.0 + solid) / solid;
                                    if let Some(a) = d.at(x as f32 + 0.5 - d.p[0], (y0 + y) as f32 + 0.5 - d.p[1], seen) {
                                        v.add(a);
                                    }
                                }
                            }
                        }
                    }
                    if solid < 1.0 {
                        v = Veil::between(&free, kx, ky).mix(&v, solid);
                    }
                    v.over(&mut layer[y * w + x]);
                }
            }
        }
    }
}
/// Lays a block with even steps between its corners over the picture.
fn even(corners: &[Veil; 4], layer: &mut [[f32; 4]], w: usize, g: usize, xs: &std::ops::Range<usize>, ys: &std::ops::Range<usize>) {
    let [a, b, c, d] = corners;
    for y in ys.clone() {
        let k = ((y - ys.start) as f32 + 0.5) / g as f32;
        let (l, r) = (a.mix(c, k), b.mix(d, k));
        let step: [f32; 5] = std::array::from_fn(|i| (r.0[i] - l.0[i]) / g as f32);
        for (n, o) in layer[y * w + xs.start..y * w + xs.end].iter_mut().enumerate() {
            let n = n as f32 + 0.5;
            Veil(std::array::from_fn(|i| l.0[i] + step[i] * n)).over(o);
        }
    }
}
/// Bilinear, for places in pixels that are certainly not negative by more than half a pixel.
#[inline]
fn inside(t: &Img, x: f32, y: f32) -> [f32; 4] {
    let (x, y) = (x.max(0.0), y.max(0.0));
    let (x0, y0) = ((x as usize).min(t.w - 1), (y as usize).min(t.h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let (x1, y1) = ((x0 + 1).min(t.w - 1), (y0 + 1).min(t.h - 1));
    let px = t.px.as_chunks::<4>().0;
    let (a, b, c, d) = (px[y0 * t.w + x0], px[y0 * t.w + x1], px[y1 * t.w + x0], px[y1 * t.w + x1]);
    let k = [(1.0 - fx) * (1.0 - fy) / 255.0, fx * (1.0 - fy) / 255.0, (1.0 - fx) * fy / 255.0, fx * fy / 255.0];
    std::array::from_fn(|i| a[i] as f32 * k[0] + b[i] as f32 * k[1] + c[i] as f32 * k[2] + d[i] as f32 * k[3])
}

/// Bilinear, repeating.
fn sample(t: &Img, u: f32, v: f32) -> [f32; 4] {
    let (x, y) = (u.rem_euclid(1.0) * t.w as f32 - 0.5, v.rem_euclid(1.0) * t.h as f32 - 0.5);
    let (fx, fy) = (x - x.floor(), y - y.floor());
    let (x0, y0) = ((x.floor() as isize).rem_euclid(t.w as isize) as usize, (y.floor() as isize).rem_euclid(t.h as isize) as usize);
    let (x1, y1) = ((x0 + 1) % t.w, (y0 + 1) % t.h);
    let g = |x: usize, y: usize| -> [f32; 4] {
        let i = (y * t.w + x) * 4;
        let p: &[u8; 4] = t.px[i..i + 4].try_into().unwrap();
        p.map(|v| v as f32)
    };
    let (a, b, c, d) = (g(x0, y0), g(x1, y0), g(x0, y1), g(x1, y1));
    let k = [(1.0 - fx) * (1.0 - fy) / 255.0, fx * (1.0 - fy) / 255.0, (1.0 - fx) * fy / 255.0, fx * fy / 255.0];
    std::array::from_fn(|i| a[i] * k[0] + b[i] * k[1] + c[i] * k[2] + d[i] * k[3])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Part, Vertex};
    #[test]
    fn nearer_triangle_wins() {
        let v = |x: f32, y: f32, z: f32, hsl| Vertex { pos: [x, y, z], hsl, alpha: 255, ..Default::default() };
        let red = 7 << 7 | 63;
        let model = Model {
            verts: vec![v(-9., -9., 0., 127), v(9., -9., 0., 127), v(0., 9., 0., 127), v(-9., -9., -3., red), v(9., -9., -3., red), v(0., 9., -3., red)],
            parts: vec![Part { material: -1, index: vec![3, 4, 5] }, Part { material: -1, index: vec![0, 1, 2] }],
            ..Default::default()
        };
        let s = Scene::new(model, HashMap::new());
        let cam = Camera { yaw: 0.0, pitch: 0.0, ..Default::default() };
        let i = s.render(40, 40, &cam, 1);
        let mid = &i.px[(20 * 40 + 20) * 4..][..4];
        assert!(mid[0] > 200 && mid[1] < 30 && mid[3] == 255, "{mid:?}");
        assert_eq!(i.px[3], 0);
        assert_eq!(s.render(40, 40, &cam, 2).w, 40);
    }
}
