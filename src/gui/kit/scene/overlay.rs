//! What is painted above the picture: marks that help, and the signs above the heads.
use super::*;
use crate::gui::kit::keys;
use crate::kit::marks::{Hook, Sign};

/// The eyes with the place of their picture.
#[derive(Clone, Copy)]
pub(super) struct Lens {
    pub r: Rect,
    pub eye: [f32; 3],
    axes: [[f32; 3]; 3],
    wide: f32,
}
impl Lens {
    pub fn new(r: Rect, v: View) -> Self {
        Self { r, eye: v.eye, axes: card::Look::axes(v.yaw, v.pitch), wide: v.wide.max(0.01) }
    }
    pub fn ray(&self, p: Pos2) -> [f32; 3] {
        street::ray(self.r, self.axes, self.wide, p)
    }
    /// How far to the right, up and ahead something is.
    fn seen(&self, p: [f32; 3]) -> [f32; 3] {
        let d = minus(p, self.eye);
        let on = |a: [f32; 3]| (0..3).map(|i| a[i] * d[i]).sum::<f32>();
        [on(self.axes[1]), on(self.axes[2]), on(self.axes[0])]
    }
    fn flat(&self, [x, y, z]: [f32; 3]) -> Pos2 {
        self.r.center() + vec2(x, -y) * (self.r.height() / (2.0 * self.wide * z))
    }
    /// Where a point is in the picture, when it is in front of the eyes.
    pub fn to(&self, p: [f32; 3]) -> Option<Pos2> {
        let v = self.seen(p);
        (v[2] > 20.0).then(|| self.flat(v))
    }
    /// A line, cut where it goes behind the eyes.
    fn line(&self, a: [f32; 3], b: [f32; 3]) -> Option<[Pos2; 2]> {
        const NEAR: f32 = 20.0;
        let (a, b) = (self.seen(a), self.seen(b));
        if a[2] <= NEAR && b[2] <= NEAR {
            return None;
        }
        let cut = |a: [f32; 3], b: [f32; 3]| {
            let t = if a[2] < NEAR { (NEAR - a[2]) / (b[2] - a[2]) } else { 0.0 };
            self.flat(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t))
        };
        Some([cut(a, b), cut(b, a)])
    }
    /// The point on a level floor.
    pub fn on_floor(&self, p: Pos2, high: f32) -> Option<[f32; 3]> {
        let way = self.ray(p);
        let t = (high - self.eye[1]) / way[1];
        (t > 0.0 && t < 300.0 * TILE).then(|| std::array::from_fn(|i| self.eye[i] + way[i] * t))
    }
}

/// Where the camera goes while the scene plays.
pub(super) fn course(s: &Setup, f: &dyn Facts) -> Vec<[f32; 3]> {
    let (Some(first), Some(last)) = (s.camera.first(), s.camera.last()) else { return vec![] };
    if s.camera.len() < 2 {
        return vec![];
    }
    // Only those it looks at.
    let who: Vec<u32> = s.camera.iter().filter_map(|k| if let Act::Camera(c) = &k.act { c.follow.map(|f| f.actor) } else { None }).collect();
    let some = Setup { camera: s.camera.clone(), actors: s.actors.iter().filter(|a| who.contains(&a.id)).cloned().collect(), ..Default::default() };
    let n = (s.camera.len() * 16).min(400);
    let mut p = Play::default();
    (0..=n).filter_map(|i| Some(p.at(&some, first.tick + (last.tick - first.tick) * i as f64 / n as f64, f).camera?.eye)).collect()
}
/// All signs with the pixel or point they hang on, the farthest first.
pub(super) fn signs(s: &Scene, marks: Option<&Marks>, l: &Lens) -> Vec<(Sign, [f32; 2])> {
    let (Some(marks), Some(stock)) = (marks, &s.stock) else { return vec![] };
    let mut out = vec![];
    for a in &s.state.actors {
        if a.text.is_none() && a.overhead == Default::default() && a.health.is_none() && a.hits.is_empty() {
            continue;
        }
        let high = stock.height(&a.source).unwrap_or(900.0) * a.scale;
        let up = |h: f32| [a.pos[0], a.pos[1] + h, a.pos[2]];
        let (Some(head), Some(body)) = (l.to(up(high)), l.to(up(high / 2.0))) else { continue };
        let far = l.seen(a.pos)[2];
        out.extend(marks.signs(a).into_iter().map(|m| {
            let p = if matches!(m.hook, Hook::Head) { head } else { body };
            (far, m, [p.x, p.y])
        }));
    }
    out.sort_by(|a, b| b.0.total_cmp(&a.0));
    out.into_iter().map(|o| (o.1, o.2)).collect()
}
/// The knob in front of the main actor that turns it: where it is in the picture, and its angle.
pub(super) fn handle(k: &Kit, l: &Lens) -> Option<(Pos2, f32)> {
    if !(k.scene.look.overlays && k.scene.look.rings) {
        return None;
    }
    let a = k.scene.state.actors.iter().find(|a| Some(a.id) == k.main)?;
    let r = reach(a.scale) + 0.35 * TILE;
    Some((l.to([a.pos[0] + a.facing.sin() * r, a.pos[1] + 12.0, a.pos[2] + a.facing.cos() * r])?, a.facing))
}
fn reach(scale: f32) -> f32 {
    TILE * 0.75 * scale.clamp(0.5, 6.0)
}

impl Scene {
    pub(super) fn paint_signs(&mut self, ctx: &egui::Context, paint: &egui::Painter, l: &Lens, signs: &[(Sign, [f32; 2])], now: f64) {
        let k = l.r.height() / 800.0;
        for (s, at) in signs {
            let t = self.pictures.entry(s.key).or_insert_with(|| (crate::gui::work::to_texture(ctx, "sign", &s.img), now));
            t.1 = now;
            let r = Rect::from_min_size(egui::pos2(at[0] + s.at[0] * k, at[1] + s.at[1] * k), vec2(s.size[0], s.size[1]) * k);
            paint.image(t.0.id(), r, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE.gamma_multiply(s.alpha));
        }
        self.pictures.retain(|_, t| now - t.1 < 10.0);
    }
}
/// Everything that helps and is not in films.
pub(super) fn paint(paint: &egui::Painter, k: &Kit, l: &Lens, accent: Color32) {
    let s = &k.scene;
    let look = &s.look;
    let world = s.land.known().filter(|_| !s.on_stage());
    // A little above the ground, so that it is about where one sees it.
    let ground = |level: u8, x: f32, z: f32| world.map_or(0.0, |w| w.stand(level, x, z)) + 8.0;
    let line = |a, b, w: f32, c: Color32| {
        if let Some(p) = l.line(a, b) {
            paint.line_segment(p, egui::Stroke::new(w + 2.0, Color32::from_black_alpha(90)));
            paint.line_segment(p, egui::Stroke::new(w, c));
        }
    };
    if look.tile && s.drag.is_none() && let Some((_, _, Some(p))) = &s.under {
        let [x, z] = edit::tile_of(*p).map(|v| v as f32 * TILE);
        let near = |x: f32, z: f32| {
            let h = ground(0, x, z);
            // On upper floors and roofs as high as the mouse.
            [x, if (h - p[1]).abs() < 260.0 { h } else { p[1] + 8.0 }, z]
        };
        let c = [near(x, z), near(x + TILE, z), near(x + TILE, z + TILE), near(x, z + TILE)];
        (0..4).for_each(|i| line(c[i], c[(i + 1) % 4], 1.5, Color32::from_white_alpha(200)));
    }
    if look.paths {
        for a in k.setup.actors.iter().filter(|a| k.picked.contains(&a.id)) {
            let colour = a.colour.map_or(accent, |c| Color32::from_rgb(c[0], c[1], c[2]));
            for key in k.setup.keys(Some(a.id), Track::Move) {
                let Act::Move(w) = &key.act else { continue };
                // The one of this time stands out.
                let on = timeline::movement(k, a.id).is_some_and(|m| m.2 == key.tick.to_bits());
                let colour = if on { colour } else { colour.gamma_multiply(0.45) };
                let mut way: Vec<[f32; 3]> = w.path.iter().map(|t| t.map(|v| (v as f32 + 0.5) * TILE)).map(|p| [p[0], ground(w.level, p[0], p[1]), p[1]]).collect();
                if w.looping && way.len() > 2 {
                    way.push(way[0]);
                }
                for p in way.windows(2) {
                    let Some([a, b]) = l.line(p[0], p[1]) else { continue };
                    paint.line_segment([a, b], egui::Stroke::new(if on { 2.5 } else { 1.5 }, colour));
                    let d = b - a;
                    // Arrows only where there is room for them.
                    if d.length() > 16.0 {
                        let (n, m) = (d.normalized(), a + d * 0.5);
                        paint.add(egui::Shape::convex_polygon(vec![m + n * 5.0, m - n * 4.0 + n.rot90() * 4.5, m - n * 4.0 - n.rot90() * 4.5], colour, egui::Stroke::NONE));
                    }
                }
                for (i, p) in way.iter().enumerate() {
                    if let Some(p) = l.to(*p).filter(|p| l.r.contains(*p)) {
                        let end = i == 0 || i + 1 == way.len();
                        paint.circle(p, if end { 4.5 } else { 2.5 }, if i == 0 { Color32::WHITE } else { colour }, egui::Stroke::new(1.0, Color32::from_black_alpha(160)));
                    }
                }
            }
        }
    }
    if look.camera && !(s.through && s.state.camera.is_some()) {
        let blue = Color32::from_rgb(96, 178, 255);
        s.course.windows(2).for_each(|p| line(p[0], p[1], 1.5, blue));
        for key in &k.setup.camera {
            let Act::Camera(c) = &key.act else { continue };
            // Where one that follows is was worked out for the way.
            let v = c.view;
            if c.follow.is_none() && length(minus(v.eye, l.eye)) > TILE / 2.0 {
                camera(&line, v, if k.keys.iter().any(|a| a.1 == Track::Camera && a.2 == key.tick.to_bits()) { accent } else { blue });
            }
        }
        // Not around one's own eyes.
        if let Some(v) = s.state.camera.filter(|v| length(minus(v.eye, l.eye)) > TILE / 2.0) {
            camera(&line, v, Color32::WHITE);
        }
    }
    for a in &s.state.actors {
        let on = k.picked.contains(&a.id);
        if on && look.rings {
            let r = reach(a.scale);
            let at = |i: usize, r: f32| {
                let t = i as f32 * PI / 16.0;
                [a.pos[0] + t.sin() * r, a.pos[1] + 12.0, a.pos[2] + t.cos() * r]
            };
            let main = k.main == Some(a.id);
            let c = if main { accent } else { Color32::WHITE };
            (0..32).for_each(|i| line(at(i, r), at(i + 1, r), 2.0, c));
            if main && let Some((p, f)) = handle(k, l) {
                line([a.pos[0] + f.sin() * r, a.pos[1] + 12.0, a.pos[2] + f.cos() * r], [a.pos[0] + f.sin() * (r + 0.35 * TILE), a.pos[1] + 12.0, a.pos[2] + f.cos() * (r + 0.35 * TILE)], 2.0, c);
                paint.circle(p, 6.0, c, egui::Stroke::new(1.5, Color32::BLACK));
            }
        }
        if look.names && let Some(who) = k.setup.actor(a.id) {
            let high = s.stock.as_ref().and_then(|t| t.height(&a.source)).unwrap_or(900.0) * a.scale;
            // Not above everybody in a crowd that is far away.
            let v = l.seen(a.pos);
            if (on || v[2] < 40.0 * TILE) && let Some(p) = l.to([a.pos[0], a.pos[1] + high + 60.0, a.pos[2]]).filter(|p| l.r.contains(*p)) {
                // Signs begin there.
                let up = if a.text.is_some() || a.health.is_some() || a.overhead != Default::default() { 34.0 * l.r.height() / 800.0 } else { 0.0 };
                let g = paint.layout_no_wrap(keys::name(who), FontId::proportional(12.5), if on { accent } else { Color32::WHITE });
                let at = Align2::CENTER_BOTTOM.anchor_size(p - vec2(0.0, up), g.size() + vec2(10.0, 4.0));
                paint.rect_filled(at, 4.0, Color32::from_black_alpha(130));
                paint.galley(at.min + vec2(5.0, 2.0), g, Color32::WHITE);
            }
        }
    }
}
/// A small pyramid for a camera.
fn camera(line: &impl Fn([f32; 3], [f32; 3], f32, Color32), v: View, c: Color32) {
    let [ahead, right, up] = card::Look::axes(v.yaw, v.pitch);
    let far = 260.0;
    let h = v.wide.clamp(0.1, 1.0) * far;
    let at = |x: f32, y: f32| std::array::from_fn(|i| v.eye[i] + ahead[i] * far + right[i] * x * h * 1.6 + up[i] * y * h);
    let p = [at(-1.0, -1.0), at(1.0, -1.0), at(1.0, 1.0), at(-1.0, 1.0)];
    for i in 0..4 {
        line(v.eye, p[i], 1.0, c);
        line(p[i], p[(i + 1) % 4], 1.5, c);
    }
    line(p[2], at(0.0, 1.5), 1.5, c);
    line(p[3], at(0.0, 1.5), 1.5, c);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn there_and_back() {
        let l = Lens::new(Rect::from_min_size(egui::pos2(100.0, 50.0), vec2(800.0, 450.0)), View { eye: [500.0, 1500.0, -900.0], yaw: 0.4, pitch: -0.5, wide: 0.62 });
        let p = egui::pos2(333.0, 280.0);
        let at = l.on_floor(p, 20.0).unwrap();
        assert!((at[1] - 20.0).abs() < 0.5 && l.to(at).unwrap().distance(p) < 0.1);
        // Behind the eyes is nothing, and lines end in front of them.
        let back = [l.eye[0] - 3000.0 * 0.4f32.sin(), l.eye[1], l.eye[2] - 3000.0];
        assert!(l.to(back).is_none() && l.line(back, back).is_none());
        let [a, _] = l.line(at, back).unwrap();
        assert!(a.distance(p) < 0.1);
    }
    #[test]
    fn shape_of_a_film() {
        let r = Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 400.0));
        let b = letterbox(r, [1080, 1920]);
        assert!((b.width() - 225.0).abs() < 0.1 && b.height() == 400.0 && b.center() == r.center());
        assert!((letterbox(r, [3000, 1000]).height() - 1000.0 / 3.0).abs() < 0.1);
    }
}
