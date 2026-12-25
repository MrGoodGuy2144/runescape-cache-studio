//! Draws models in software, so every computer shows the same picture and no 3D driver is needed.
use crate::image2d::Img;
use crate::model::{Material, Model, hsl_to_rgb};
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
}
impl Default for Camera {
    fn default() -> Self {
        Self { yaw: 0.45, pitch: 0.2, roll: 0.0, zoom: 1.0, pan: [0.0; 2], textures: true, wire: false }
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
        Self { model, surfaces, centre, radius, floor: lo[1] }
    }
    /// Another model with the same materials, seen from another place.
    pub fn with(&self, model: Model, centre: [f32; 3], radius: f32) -> Scene {
        Scene { model, surfaces: self.surfaces.clone(), centre, radius, floor: 0.0 }
    }

    /// Transparent background, `aa` is the number of samples per side of a pixel.
    pub fn render(&self, w: usize, h: usize, cam: &Camera, aa: usize) -> Img {
        self.render_posed(w, h, cam, aa, None)
    }
    /// The same with other positions and normals for the vertices.
    pub fn render_posed(&self, w: usize, h: usize, cam: &Camera, aa: usize, pose: Option<&[([f32; 3], [f32; 3])]>) -> Img {
        let (w, h) = (w.max(1), h.max(1));
        let big = self.draw(w * aa, h * aa, cam, pose);
        if aa == 1 {
            return big;
        }
        let mut out = Img::new(w, h);
        out.px.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
            for x in 0..w {
                let mut s = [0u32; 4];
                for dy in 0..aa {
                    for dx in 0..aa {
                        let i = ((y * aa + dy) * w * aa + x * aa + dx) * 4;
                        let a = big.px[i + 3] as u32;
                        for c in 0..3 {
                            s[c] += big.px[i + c] as u32 * a;
                        }
                        s[3] += a;
                    }
                }
                if s[3] > 0 {
                    for c in 0..3 {
                        row[x * 4 + c] = (s[c] / s[3]) as u8;
                    }
                    row[x * 4 + 3] = (s[3] / (aa * aa) as u32) as u8;
                }
            }
        });
        out
    }

    fn draw(&self, w: usize, h: usize, cam: &Camera, pose: Option<&[([f32; 3], [f32; 3])]>) -> Img {
        let (sy, cy) = cam.yaw.sin_cos();
        let (sp, cp) = (-cam.pitch).sin_cos(); // positive looks down from above
        let (sr, cr) = cam.roll.sin_cos();
        let turn = |p: [f32; 3]| {
            let (x, z) = (p[0] * cy + p[2] * sy, p[2] * cy - p[0] * sy);
            let y = p[1] * cp - z * sp;
            [x * cr - y * sr, y * cr + x * sr, z * cp + p[1] * sp]
        };
        let dist = self.radius * 3.6;
        let scale = w.min(h) as f32 * 0.5 * 3.4 * cam.zoom;
        let light = {
            let l = [-0.45f32, 0.75, -0.6];
            let n = l.iter().map(|x| x * x).sum::<f32>().sqrt();
            l.map(|x| x / n)
        };
        struct V {
            p: [f32; 3], // screen x, y and 1/depth
            uv: [f32; 2],
            c: [f32; 4],
            shade: f32,
            facing: f32,
        }
        let verts: Vec<V> = self
            .model
            .verts
            .par_iter()
            .enumerate()
            .map(|(i, v)| {
                let (pos, normal) = pose.and_then(|p| p.get(i).copied()).unwrap_or((v.pos, v.normal));
                let q = turn(std::array::from_fn(|i| pos[i] - self.centre[i]));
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
        let mut parts: Vec<_> = self.model.parts.iter().map(|p| (self.surfaces.get(&p.material).map(|s| &**s), p)).collect();
        let glass = |s: &Option<&Surface>, p: &crate::model::Part| match s.map_or(0, |s| s.material.alpha) {
            2 => true,
            // Plain colours can be see-through as well.
            0 => p.index.first().is_some_and(|i| (1..250).contains(&self.model.verts[*i as usize].alpha)),
            _ => false,
        };
        parts.sort_by_key(|(s, p)| glass(s, p));

        const BAND: usize = 32;
        let mut img = Img::new(w, h);
        img.px.par_chunks_mut(w * 4 * BAND).enumerate().for_each(|(band, px)| {
            let y0 = band * BAND;
            let rows = px.len() / (w * 4);
            let mut depth = vec![0f32; w * rows];
            for (surface, part) in &parts {
                let tex = surface.filter(|_| cam.textures).and_then(|s| s.texture.as_ref());
                let mat = surface.map(|s| s.material);
                let blend = glass(surface, part);
                for t in part.index.as_chunks::<3>().0 {
                    let [a, b, c] = t.map(|i| &verts[i as usize]);
                    let ymin = a.p[1].min(b.p[1]).min(c.p[1]);
                    let ymax = a.p[1].max(b.p[1]).max(c.p[1]);
                    if ymax < y0 as f32 || ymin >= (y0 + rows) as f32 {
                        continue;
                    }
                    let area = (b.p[0] - a.p[0]) * (c.p[1] - a.p[1]) - (c.p[0] - a.p[0]) * (b.p[1] - a.p[1]);
                    if area.abs() < 1e-6 || !area.is_finite() {
                        continue;
                    }
                    let xmin = a.p[0].min(b.p[0]).min(c.p[0]).max(0.0) as usize;
                    let xmax = (a.p[0].max(b.p[0]).max(c.p[0]).ceil().max(0.0) as usize).min(w);
                    let top = (ymin.max(y0 as f32) as usize).max(y0);
                    let end = (ymax.ceil().max(0.0) as usize).min(y0 + rows);
                    let inv = 1.0 / area;
                    // Thin things have a front and a back in the same place: let the front win.
                    let bias = if a.facing + b.facing + c.facing > 0.0 { 0.997 } else { 1.0 };
                    // Texture level from how many texels fall on one pixel.
                    let tex = tex.map(|t| {
                        let (p, q) = ([b.uv[0] - a.uv[0], b.uv[1] - a.uv[1]], [c.uv[0] - a.uv[0], c.uv[1] - a.uv[1]]);
                        let texels = (p[0] * q[1] - p[1] * q[0]).abs() * (t.0[0].w * t.0[0].h) as f32;
                        let level = ((texels / area.abs()).log2() * 0.5 + 0.3).clamp(0.0, (t.0.len() - 1) as f32);
                        &t.0[level as usize]
                    });
                    for y in top..end {
                        let fy = y as f32 + 0.5;
                        for x in xmin..xmax {
                            let fx = x as f32 + 0.5;
                            let u = ((b.p[0] - fx) * (c.p[1] - fy) - (c.p[0] - fx) * (b.p[1] - fy)) * inv;
                            let v = ((c.p[0] - fx) * (a.p[1] - fy) - (a.p[0] - fx) * (c.p[1] - fy)) * inv;
                            let t = 1.0 - u - v;
                            if u < 0.0 || v < 0.0 || t < 0.0 {
                                continue;
                            }
                            if cam.wire {
                                // Distance to the nearest edge in pixels.
                                let e = |k: f32, p: &V, q: &V| {
                                    k * area.abs() / ((p.p[0] - q.p[0]).hypot(p.p[1] - q.p[1])).max(0.01)
                                };
                                if e(u, b, c).min(e(v, a, c)).min(e(t, a, b)) > 1.0 {
                                    continue;
                                }
                            }
                            let iz = u * a.p[2] + v * b.p[2] + t * c.p[2];
                            let di = (y - y0) * w + x;
                            if iz * bias <= depth[di] {
                                continue;
                            }
                            let (pu, pv, pt) = (u * a.p[2] / iz, v * b.p[2] / iz, t * c.p[2] / iz);
                            let mut col: [f32; 4] = std::array::from_fn(|i| pu * a.c[i] + pv * b.c[i] + pt * c.c[i]);
                            if let (Some(tex), Some(m)) = (tex, mat) {
                                let s = pu * a.uv[0] + pv * b.uv[0] + pt * c.uv[0];
                                let r = pu * a.uv[1] + pv * b.uv[1] + pt * c.uv[1];
                                let p = sample(tex, s, r);
                                if m.alpha == 1 && p[3] * 255.0 < m.cutoff as f32 {
                                    continue;
                                }
                                for i in 0..3 {
                                    col[i] = if m.tinted { col[i] * p[i] } else { p[i] };
                                }
                                if m.alpha == 2 {
                                    col[3] *= p[3];
                                }
                            }
                            if col[3] < 0.004 {
                                continue;
                            }
                            let shade = pu * a.shade + pv * b.shade + pt * c.shade;
                            let o = &mut px[di * 4..di * 4 + 4];
                            let k = if blend { col[3] } else { 1.0 };
                            let under = o[3] as f32 / 255.0 * (1.0 - k);
                            let total = k + under;
                            for i in 0..3 {
                                // Lift the mid tones: the game lights and tone-maps its scenes.
                                let v = (col[i] * shade).clamp(0.0, 1.0).powf(0.8) * 255.0;
                                o[i] = ((v * k + o[i] as f32 * under) / total) as u8;
                            }
                            o[3] = (total * 255.0) as u8;
                            if k > 0.5 {
                                depth[di] = iz * bias;
                            }
                        }
                    }
                }
            }
        });
        img
    }
}

/// Bilinear, repeating.
fn sample(t: &Img, u: f32, v: f32) -> [f32; 4] {
    let (x, y) = (u.rem_euclid(1.0) * t.w as f32 - 0.5, v.rem_euclid(1.0) * t.h as f32 - 0.5);
    let (fx, fy) = (x - x.floor(), y - y.floor());
    let (x0, y0) = ((x.floor() as isize).rem_euclid(t.w as isize) as usize, (y.floor() as isize).rem_euclid(t.h as isize) as usize);
    let (x1, y1) = ((x0 + 1) % t.w, (y0 + 1) % t.h);
    let g = |x: usize, y: usize, c: usize| t.px[(y * t.w + x) * 4 + c] as f32;
    std::array::from_fn(|c| {
        let top = g(x0, y0, c) * (1.0 - fx) + g(x1, y0, c) * fx;
        let low = g(x0, y1, c) * (1.0 - fx) + g(x1, y1, c) * fx;
        (top * (1.0 - fy) + low * fy) / 255.0
    })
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
