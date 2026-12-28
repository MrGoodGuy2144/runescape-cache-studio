//! Street view: stands in the world of the game, looks around and walks through it.
use super::map::{MapView, pack};
use super::work::{Task, take};
use super::{App, Page, accent};
use crate::backdrop::Sky;
use crate::cache::{Cache, Kind};
use crate::gpu::street as card;
use crate::map::SIDE;
use crate::world::{Air, Block, TILE, What, World, hit};
use anyhow::Result;
use gilrs::Button;
use eframe::egui::{self, Align2, Color32, FontId, Key, PointerButton, Rect, Sense, pos2, vec2};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

/// Height of the eyes above the feet.
const EYES: f32 = 860.0;
/// Units in a second.
const PACE: f32 = TILE * 5.0;
/// What one can step up.
const STEP: f32 = 330.0;
/// Tiles one can see, least and most.
const FAR: std::ops::RangeInclusive<u32> = 24..=200;

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct StreetLook {
    /// Tiles one can see.
    pub distance: u32,
    pub people: bool,
    pub shadows: bool,
    pub fly: bool,
}
impl Default for StreetLook {
    fn default() -> Self {
        Self { distance: 64, people: true, shadows: true, fly: false }
    }
}

type At = (u8, u8);
#[derive(Default)]
pub struct Street {
    world: Option<Result<Arc<World>>>,
    world_task: Option<Task<Result<Arc<World>>>>,
    /// The map says where to stand.
    pub goto: bool,
    /// Feet, in units, and where they are on their way to.
    pub feet: [f32; 3],
    walk: Option<[f32; 2]>,
    /// Smoothly follows the height of the feet.
    high: f32,
    pub yaw: f32,
    pub pitch: f32,
    /// Half the height of the picture at distance one.
    wide: f32,
    pub blocks: HashMap<At, Option<Arc<Block>>>,
    tasks: Vec<(At, Task<Result<Block>>)>,
    missing: usize,
    air: Option<Air>,
    sky: Option<(u32, Option<Arc<Sky>>)>,
    sky_task: Option<(u32, Task<Result<Arc<Sky>>>)>,
    /// Keeps it on the card.
    pub card: Arc<card::Street>,
    /// Just arrived: look for room once the place is there.
    fresh: bool,
    save: bool,
    moving: bool,
    /// What the mouse points at.
    under: Option<(egui::Pos2, What)>,
}
impl Street {
    pub fn busy(&self) -> bool {
        self.goto || self.fresh || self.world_task.is_some() || !self.tasks.is_empty() || self.sky_task.is_some() || self.missing > 0
    }
    fn square(&self) -> At {
        let n = |v: f32, most: f32| (v / TILE / SIDE as f32).clamp(0.0, most) as u8;
        (n(self.feet[0], 127.0), n(self.feet[2], 255.0))
    }
    pub fn eye(&self) -> [f32; 3] {
        [self.feet[0], self.high + EYES, self.feet[2]]
    }
    fn list(&self) -> impl Iterator<Item = &Arc<Block>> {
        self.blocks.values().flatten()
    }
    /// Reads what comes into sight and forgets what is far away.
    fn load(&mut self, ctx: &egui::Context, world: &Arc<World>, far: f32) {
        let mut i = 0;
        while i < self.tasks.len() {
            match self.tasks[i].1.poll() {
                None => i += 1,
                Some(r) => {
                    let (at, _) = self.tasks.swap_remove(i);
                    self.blocks.insert(at, r.ok().and_then(|r| r.ok()).map(Arc::new));
                }
            }
        }
        let side = SIDE as f32 * TILE;
        let feet = self.feet;
        // Tiles to the nearest edge of a square.
        let away = |(x, y): At| {
            let d = |v: f32, n: u8| (n as f32 * side - v).max(v - (n as f32 + 1.0) * side).max(0.0);
            d(feet[0], x).hypot(d(feet[2], y)) / TILE
        };
        let before = self.blocks.len();
        self.blocks.retain(|at, _| away(*at) < far + 32.0);
        if self.blocks.len() < before {
            let w = world.clone();
            std::thread::spawn(move || w.tidy());
        }
        let mid = self.square();
        let n = (far / SIDE as f32).ceil() as i32;
        let mut want: Vec<At> = (-n..=n).flat_map(|i| (-n..=n).map(move |j| (mid.0 as i32 + i, mid.1 as i32 + j))).filter(|(x, y)| (0..128).contains(x) && (0..256).contains(y)).map(|(x, y)| (x as u8, y as u8)).filter(|at| away(*at) < far && !self.blocks.contains_key(at)).collect();
        self.missing = want.len();
        want.retain(|at| !self.tasks.iter().any(|t| t.0 == *at));
        want.sort_by(|a, b| away(*a).total_cmp(&away(*b)));
        // Each of them uses several threads already.
        for at in want.into_iter().take(2usize.saturating_sub(self.tasks.len())) {
            let w = world.clone();
            self.tasks.push((at, Task::new(ctx, move || w.block(at))));
        }
    }
    /// Light and sky of the place, changing slowly from one part of the world to the next.
    fn weather(&mut self, ctx: &egui::Context, world: &Arc<World>, dt: f32) -> bool {
        let Some(want) = self.blocks.get(&self.square()).and_then(|b| b.as_ref()).map(|b| b.air) else { return false };
        let now = self.air.get_or_insert(want);
        let k = 1.0 - (-dt * 1.5f32).exp();
        let mix = |a: [f32; 3], b: [f32; 3]| std::array::from_fn(|i| if (a[i] - b[i]).abs() < 0.003 { b[i] } else { a[i] + (b[i] - a[i]) * k });
        let next = Air { sun: mix(now.sun, want.sun), fog: mix(now.fog, want.fog), ..want };
        let changed = next != *now;
        *now = next;
        if let Some((id, t)) = &self.sky_task {
            if let Some(r) = t.poll() {
                self.sky = Some((*id, r.ok().and_then(|r| r.ok())));
                self.sky_task = None;
            }
        }
        match want.sky {
            Some(id) if self.sky.as_ref().is_none_or(|s| s.0 != id) && self.sky_task.is_none() => {
                let w = world.clone();
                self.sky_task = Some((id, Task::new(ctx, move || w.sky(id, 512).ok_or_else(|| anyhow::anyhow!("no sky")))));
            }
            None => self.sky = None,
            _ => {}
        }
        changed
    }
    /// Puts the feet on what is below them.
    fn settle(&mut self, world: &World, level: Option<u8>) {
        let [x, y, z] = self.feet;
        if let Some(l) = level {
            self.feet[1] = world.stand(l, x, z);
            return;
        }
        let from = y + STEP;
        self.feet[1] = match hit(self.list(), [x, from, z], [0.0, -1.0, 0.0], 40.0 * TILE, false, true) {
            Some(h) if h.normal[1] > 0.5 => from - h.far,
            Some(_) => y,
            // Nothing known below: the ground as the files have it.
            None => world.stand(world.floor_of([x, y, z]), x, z),
        };
    }
}

/// The middle, for those without a mouse.
pub fn cross(paint: &egui::Painter, c: egui::Pos2) {
    for (w, colour) in [(4.0, Color32::from_black_alpha(160)), (2.0, Color32::WHITE)] {
        for d in [vec2(1.0, 0.0), vec2(-1.0, 0.0), vec2(0.0, 1.0), vec2(0.0, -1.0)] {
            paint.line_segment([c + d * (5.0 - w * 0.5), c + d * (12.0 + w * 0.5)], egui::Stroke::new(w, colour));
        }
    }
}
/// Distances to what is around these eyes, in eight directions.
fn room(b: &Arc<Block>, eye: [f32; 3], yaw: f32) -> [f32; 8] {
    std::array::from_fn(|i| {
        let (s, c) = (yaw + i as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
        hit([b].into_iter(), eye, [s, 0.0, c], 20.0 * TILE, false, false).map_or(20.0, |h| h.far / TILE)
    })
}

/// The person at the mouse while a place is chosen.
pub fn figure(p: &egui::Painter, at: egui::Pos2) {
    let (c, line) = (Color32::from_rgb(255, 196, 40), egui::Stroke::new(1.5, Color32::BLACK));
    p.add(egui::Shape::ellipse_filled(at, vec2(7.0, 3.0), Color32::from_black_alpha(110)));
    p.rect(Rect::from_min_max(at + vec2(-5.0, -20.0), at + vec2(5.0, -1.0)), 4.0, c, line, egui::StrokeKind::Outside);
    p.circle(at + vec2(0.0, -26.0), 5.5, c, line);
}

impl App {
    pub(super) fn street_options(&mut self, ui: &mut egui::Ui) {
        let s = &mut self.settings.street;
        ui.menu_button(format!("Distance: {}", s.distance), |ui| {
            ui.set_width(250.0);
            ui.label("Draw distance in tiles");
            ui.spacing_mut().slider_width = 180.0;
            // Rebuilt only when the mouse lets go, not for every step on the way.
            let id = ui.scope_id().with("distance");
            let mut now = ui.data(|d| d.get_temp(id)).unwrap_or(s.distance);
            let r = ui.add(egui::Slider::new(&mut now, FAR).step_by(8.0));
            if r.dragged() {
                ui.data_mut(|d| d.insert_temp(id, now));
            } else {
                ui.data_mut(|d| d.remove::<u32>(id));
                s.distance = now;
            }
            ui.horizontal(|ui| {
                for (tiles, name) in [(40, "Near"), (64, "Normal"), (112, "Far"), (200, "Farthest")] {
                    if ui.selectable_label(s.distance == tiles, name).clicked() {
                        s.distance = tiles;
                    }
                }
            });
            ui.label(egui::RichText::new("The game shows about as much as Normal. Farther loads longer and is less smooth. Farthest needs about 3 GB of memory and 1.6 GB on the graphics card.").weak());
        });
        ui.checkbox(&mut s.people, "People").on_hover_text("People and monsters at their known places, most of them from the RuneScape Wiki. They stand still");
        ui.checkbox(&mut s.shadows, "Shadows");
        ui.checkbox(&mut s.fly, "Fly").on_hover_text("Move freely, also up and down with E and Q");
    }

    pub(super) fn street_view(&mut self, ui: &mut egui::Ui, m: &mut MapView, cache: &Arc<Cache>, save: bool, open: &mut Option<(Page, u32)>) {
        let (r, resp) = ui.allocate_exact_size(ui.available_size().max(vec2(50.0, 50.0)), Sense::click_and_drag());
        m.size = r.size();
        let Some(mut s) = m.street.take() else { return };
        let ctx = ui.ctx().clone();
        let paint = ui.painter_at(r);
        paint.rect_filled(r, 0.0, Color32::from_rgb(12, 14, 18));
        let message = |text: String| {
            paint.text(r.center(), Align2::CENTER_CENTER, text, FontId::proportional(15.0), Color32::WHITE);
        };
        if self.card.is_none() || !s.card.works() {
            s.goto = false;
            message("Street view needs a graphics card with OpenGL 3.3".into());
            m.street = Some(s);
            return;
        }
        if s.world.is_none() && s.world_task.is_none() {
            let c = cache.clone();
            let fine = if self.settings.quality == super::detail::Quality::Best { 512 } else { 256 };
            s.world_task = Some(Task::new(&ctx, move || World::new(c, fine).map(Arc::new)));
            (s.wide, s.pitch) = (0.62, -0.04);
        }
        if let Some(w) = take(&mut s.world_task) {
            s.world = Some(w);
        }
        let world = match &s.world {
            Some(Ok(w)) => w.clone(),
            Some(Err(e)) => {
                s.goto = false;
                message(format!("The world cannot be read: {e:#}"));
                m.street = Some(s);
                return;
            }
            None => {
                message("Getting ready...".into());
                m.street = Some(s);
                return;
            }
        };
        let look = self.settings.street;
        let far = look.distance.clamp(*FAR.start(), *FAR.end()) as f32;
        let (dt, now) = ui.input(|i| (i.stable_dt.min(0.1), i.time));
        if std::mem::take(&mut s.goto) {
            let want = (m.mid[0].max(0.0) as u32, m.mid[1].max(0.0) as u32, m.level);
            match world.near(want) {
                Some((x, y, l)) => {
                    let old = s.feet;
                    s.feet = [(x as f32 + 0.5) * TILE, 0.0, (y as f32 + 0.5) * TILE];
                    s.settle(&world, Some(l));
                    s.high = s.feet[1];
                    s.walk = None;
                    s.fresh = true;
                    m.level = l;
                    if (old[0] - s.feet[0]).abs().max((old[2] - s.feet[2]).abs()) > 64.0 * TILE {
                        s.air = None;
                    }
                }
                None if s.feet == [0.0; 3] => {
                    self.say("There is nothing to stand on here", true);
                    return;
                }
                None => self.say("There is nothing to stand on there", true),
            }
        }

        // The way one looks.
        if resp.dragged() {
            let k = 2.0 * s.wide / r.height();
            let d = resp.drag_delta() * k;
            s.yaw = (s.yaw - d.x).rem_euclid(std::f32::consts::TAU);
            s.pitch = (s.pitch + d.y).clamp(-1.5, 1.5);
        }
        if resp.hovered() {
            let (wheel, pinch) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta()));
            s.wide = (s.wide / ((wheel * 0.003).exp() * pinch)).clamp(0.08, 1.0);
        }
        let pad = self.pad.now.clone();
        let aim = self.pad.on.then(|| r.center());
        let typing = ui.memory(|m| m.focused().is_some());
        let mut go = [0.0f32; 3];
        let mut fast = 1.0;
        s.moving = false;
        if !typing {
            ui.input(|i| {
                let k = |keys: &[Key]| keys.iter().any(|k| i.key_down(*k)) as u8 as f32;
                if i.modifiers.command || i.modifiers.alt {
                    return;
                }
                go[0] = k(&[Key::W, Key::ArrowUp]) - k(&[Key::S, Key::ArrowDown]);
                go[1] = k(&[Key::D]) - k(&[Key::A]);
                go[2] = k(&[Key::E]) - k(&[Key::Q]);
                s.yaw = (s.yaw + (k(&[Key::ArrowRight]) - k(&[Key::ArrowLeft])) * dt * 1.6).rem_euclid(std::f32::consts::TAU);
                s.moving = k(&[Key::ArrowRight, Key::ArrowLeft]) > 0.0;
                fast = if i.modifiers.shift { 3.0 } else { 1.0 };
            });
        }
        go[0] += pad.left[1];
        go[1] += pad.left[0];
        if pad.fast {
            fast = 3.0;
        }
        let pull = pad.triggers[1] - pad.triggers[0];
        if look.fly {
            go[2] += pull;
        } else {
            s.wide = (s.wide * (-pull * dt * 1.6).exp()).clamp(0.08, 1.0);
        }
        // Slower when looking at something far away.
        let turn = dt * 2.6 * (s.wide / 0.62).min(1.0);
        s.yaw = (s.yaw + pad.right[0] * turn).rem_euclid(std::f32::consts::TAU);
        s.pitch = (s.pitch + pad.right[1] * turn * 0.7).clamp(-1.5, 1.5);
        s.moving |= pad.right != [0.0; 2] || pad.triggers != [0.0; 2];
        let [ahead, right, up] = card::Look::axes(s.yaw, s.pitch);
        let before = s.feet;
        let pace = PACE * dt * fast;
        if go != [0.0; 3] {
            s.walk = None;
        }
        // Nobody walks while the ground is still missing.
        let ready = s.blocks.contains_key(&s.square());
        if look.fly {
            for i in 0..3 {
                s.feet[i] += (ahead[i] * go[0] + right[i] * go[1] + if i == 1 { go[2] } else { 0.0 }) * pace * 2.0;
            }
            s.walk = None;
        } else if ready {
            let (sin, cos) = s.yaw.sin_cos();
            let mut d = [sin * go[0] + cos * go[1], cos * go[0] - sin * go[1]];
            let l = d[0].hypot(d[1]);
            if l > 1.0 {
                d = d.map(|v| v / l);
            }
            let mut d = d.map(|v| v * pace);
            if let Some(to) = s.walk {
                let left = [to[0] - s.feet[0], to[1] - s.feet[2]];
                let l = left[0].hypot(left[1]);
                // Long ways do not take longer.
                let p = (pace * 1.6).max(l * dt * 2.5);
                if l <= p {
                    (d, s.walk) = (left, None);
                } else {
                    d = left.map(|v| v / l * p);
                }
            }
            if d != [0.0; 2] {
                // Small steps, so that no stair is missed.
                let n = (d[0].hypot(d[1]) / 120.0).ceil().clamp(1.0, 12.0);
                for _ in 0..n as usize {
                    s.feet[0] += d[0] / n;
                    s.feet[2] += d[1] / n;
                    s.settle(&world, None);
                }
            }
        }
        s.feet[0] = s.feet[0].clamp(TILE, (128 * SIDE - 1) as f32 * TILE);
        s.feet[2] = s.feet[2].clamp(TILE, (256 * SIDE - 1) as f32 * TILE);
        let gap = s.feet[1] - s.high;
        s.high = if look.fly || gap.abs() < 2.0 { s.feet[1] } else { s.high + gap * (1.0 - (-dt * 11.0).exp()) };
        if before != s.feet {
            m.level = world.floor_of(s.feet);
            m.mid = [s.feet[0] / TILE, s.feet[2] / TILE];
        }

        s.load(&ctx, &world, far);
        if s.fresh && s.blocks.contains_key(&s.square()) {
            s.fresh = false;
            if let Some(Some(b)) = s.blocks.get(&s.square()).cloned() {
                let free = |r: &[f32; 8], far: f32, n: usize| r.iter().filter(|d| **d > far).count() >= n;
                let here = s.feet;
                let mut around = room(&b, s.eye(), s.yaw);
                // Not inside of a rock or a wall: the nearest place that is not.
                let mut near: Vec<(i32, i32)> = (-6..=6).flat_map(|i| (-6..=6).map(move |j| (i, j))).collect();
                near.sort_by_key(|(i, j)| i * i + j * j);
                let stuck = !free(&around, 1.5, 3);
                for (i, j) in near.into_iter().skip(1).filter(|_| stuck) {
                    let (x, z) = (here[0] + i as f32 * TILE, here[2] + j as f32 * TILE);
                    if world.near(((x / TILE) as u32, (z / TILE) as u32, m.level)) != Some(((x / TILE) as u32, (z / TILE) as u32, m.level)) {
                        continue;
                    }
                    s.feet = [x, world.stand(m.level, x, z), z];
                    s.high = s.feet[1];
                    around = room(&b, s.eye(), s.yaw);
                    if free(&around, 2.5, 5) {
                        break;
                    }
                }
                if stuck && !free(&around, 2.5, 5) {
                    s.feet = here;
                    s.high = here[1];
                }
                m.mid = [s.feet[0] / TILE, s.feet[2] / TILE];
                // Nobody wants to begin with the nose at a wall.
                if around[0] < 2.0 || stuck {
                    let best = (0..8).max_by(|a, b| around[*a].total_cmp(&around[*b])).unwrap_or(0);
                    s.yaw = (s.yaw + best as f32 * std::f32::consts::FRAC_PI_4).rem_euclid(std::f32::consts::TAU);
                }
                ctx.request_repaint();
            }
        }
        let changing = s.weather(&ctx, &world, dt);
        let still = before == s.feet && s.high == s.feet[1] && s.walk.is_none() && !s.moving && !changing;
        let eye = s.eye();
        // Through this point of the picture.
        let ray = |p: egui::Pos2| {
            let (x, y) = ((p.x - r.center().x) / r.height() * 2.0 * s.wide, (r.center().y - p.y) / r.height() * 2.0 * s.wide);
            let d: [f32; 3] = std::array::from_fn(|i| ahead[i] + right[i] * x + up[i] * y);
            let l = d.iter().map(|v| v * v).sum::<f32>().sqrt();
            d.map(|v| v / l)
        };

        // The small map lies above the picture.
        let small = Rect::from_min_size(r.left_bottom() + vec2(10.0, -190.0), vec2(180.0, 180.0));
        let on_map = resp.hover_pos().is_some_and(|p| small.contains(p));
        if s.blocks.values().any(|b| b.is_some()) {
            let air = s.air.unwrap_or_default();
            let (fast, best) = (self.settings.quality == super::detail::Quality::Fast, self.settings.quality == super::detail::Quality::Best);
            let px = ctx.pixels_per_point() * if fast { 0.6 } else { 1.0 };
            let keep = std::mem::take(&mut s.save) | save;
            let frame = card::Look {
                world: world.clone(),
                blocks: s.list().cloned().collect(),
                people: look.people,
                eye,
                yaw: s.yaw,
                pitch: s.pitch,
                wide: s.wide,
                air,
                sky: s.sky.as_ref().and_then(|x| x.1.clone()),
                far: far * TILE,
                size: [r.width(), r.height()].map(|v| ((v * px) as usize).max(1)),
                samples: if fast { 1 } else if best { 8 } else { 4 },
                shadows: look.shadows,
                seconds: (now % 1000.0) as f32,
                keep,
            };
            // Saved as soon as everything is there.
            s.save = keep;
            let (card, c) = (s.card.clone(), ctx.clone());
            let callback = eframe::egui_glow::CallbackFn::new(move |info, painter| {
                let v = info.viewport_in_pixels();
                card.paint(painter.gl(), &frame, [v.left_px, v.from_bottom_px, v.width_px, v.height_px]);
                if card.unfinished() || !card.works() {
                    c.request_repaint();
                }
            });
            paint.add(egui::PaintCallback { rect: r, callback: Arc::new(callback) });
            if let Some(img) = s.card.picture.lock().unwrap_or_else(|e| e.into_inner()).take() {
                if std::mem::take(&mut s.save) {
                    self.save_file(format!("street view {} {}.png", m.mid[0] as u32, m.mid[1] as u32), move |_| img.png());
                }
            }
            if s.save {
                ctx.request_repaint();
            }
        }
        if !still || resp.dragged() {
            s.under = None;
            ctx.request_repaint();
        }

        let label = |at: egui::Pos2, align: Align2, text: String| {
            let g = paint.layout_no_wrap(text, FontId::proportional(13.0), Color32::WHITE);
            let at = align.anchor_size(at, g.size() + vec2(14.0, 8.0));
            paint.rect_filled(at, 4.0, Color32::from_black_alpha(170));
            paint.galley(at.min + vec2(7.0, 4.0), g, Color32::WHITE);
        };
        if let Some(c) = aim {
            cross(&paint, c);
        }
        // What the mouse points at, looked up once it rests.
        let mut hint = None;
        if let Some(p) = aim.or(resp.hover_pos().filter(|_| !on_map)).filter(|_| still && !resp.dragged()) {
            if s.under.as_ref().is_none_or(|u| u.0 != p) && ui.input(|i| i.pointer.time_since_last_movement()) > 0.12 {
                let h = hit(s.list(), eye, ray(p), far * TILE, look.people, false);
                s.under = h.map(|h| (p, h.what));
            } else if s.under.as_ref().is_none_or(|u| u.0 != p) {
                ctx.request_repaint_after(std::time::Duration::from_millis(130));
            }
            let named = |kind: &str, id: u32| cache.name_of(kind, id as i64).filter(|n| !n.is_empty());
            hint = match s.under {
                Some((q, What::Object(id))) if q == p => named("object", id),
                Some((q, What::Person(id))) if q == p => named("npc", id),
                _ => None,
            };
        }
        if let (Some(c), Some(h)) = (aim, &hint) {
            label(c + vec2(0.0, 26.0), Align2::CENTER_TOP, format!("{h}: {} for more", pad.name(Button::South)));
        } else if let Some(h) = hint {
            resp.clone().on_hover_text_at_pointer(format!("{h}\nRight-click for more"));
        }
        let press = aim.filter(|_| pad.hit(Button::South));
        if let Some(p) = press.or(resp.interact_pointer_pos().filter(|_| !on_map)) {
            let clicked = press.is_some() || resp.clicked_by(PointerButton::Primary) || resp.clicked_by(PointerButton::Secondary);
            let found = if clicked { hit(s.list(), eye, ray(p), far * TILE, look.people, false) } else { None };
            if resp.clicked_by(PointerButton::Primary) && !look.fly {
                if let Some(h) = found {
                    // In front of walls and people, not into them.
                    let room = if h.normal[1] > 0.6 { 0.0 } else { TILE * 1.3 };
                    let d = ray(p);
                    let t = (h.far - room / d[0].hypot(d[2]).max(0.2)).max(0.0);
                    s.walk = Some([eye[0] + d[0] * t, eye[2] + d[2] * t]);
                    ctx.request_repaint();
                }
            }
            if press.is_some() || resp.clicked_by(PointerButton::Secondary) {
                if let Some(h) = found {
                    match h.what {
                        What::Person(id) => *open = Some((Page::Data(Kind::Npc), id)),
                        What::Object(id) => *open = Some((Page::Data(Kind::Object), id)),
                        What::Ground => {
                            let d = ray(p);
                            let at = [eye[0] + d[0] * h.far, eye[2] + d[2] * h.far].map(|v| (v / TILE).max(0.0) as u32);
                            if let Some(map) = m.map() {
                                m.picked = Some((at[0], at[1], map.at(at[0], at[1], m.level)));
                            }
                        }
                    }
                    if open.is_some() {
                        // Back leads to this place again.
                        let here = pack(m.mid[0] as u32, m.mid[1] as u32, m.level);
                        self.lists.entry(Page::Map).or_default().selected = Some(here);
                        m.seen(here);
                    }
                }
            }
        }

        // The small map, north above.
        let z = 2.5;
        let clip = paint.with_clip_rect(small);
        clip.rect_filled(small, 0.0, Color32::from_rgb(12, 14, 18));
        if let Some(t) = &mut m.tiles {
            let side = SIDE as f32;
            let half = small.width() / 2.0 / z;
            let range = |v: f32| ((v - half) / side).floor().max(0.0) as u8..=((v + half) / side).floor().clamp(0.0, 254.0) as u8;
            let size = crate::map::SIZES.iter().position(|p| *p as f32 >= side * z * ctx.pixels_per_point() * 0.75).unwrap_or(crate::map::SIZES.len() - 1) as u8;
            for level in if m.level == 0 { vec![0] } else { vec![0, m.level] } {
                for x in range(m.mid[0]) {
                    for y in range(m.mid[1]) {
                        if let Some(Some(t)) = t.get((x, y, level, size)) {
                            let at = |x: f32, y: f32| small.center() + vec2(x - m.mid[0], m.mid[1] - y) * z;
                            let rect = Rect::from_two_pos(at(x as f32 * side, y as f32 * side), at((x as f32 + 1.0) * side, (y as f32 + 1.0) * side));
                            clip.image(t.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), if level == m.level { Color32::WHITE } else { Color32::from_gray(80) });
                        }
                    }
                }
            }
        }
        let c = small.center();
        let way = |a: f32, l: f32| c + vec2((s.yaw + a).sin(), -(s.yaw + a).cos()) * l;
        let open_by = (s.wide * r.width() / r.height()).atan().min(1.3);
        clip.add(egui::Shape::convex_polygon(vec![c, way(-open_by, 46.0), way(0.0, 50.0), way(open_by, 46.0)], accent(ui).gamma_multiply(0.35), egui::Stroke::NONE));
        clip.circle(c, 4.5, accent(ui), egui::Stroke::new(1.5, Color32::BLACK));
        paint.rect_stroke(small, 0.0, egui::Stroke::new(1.0, Color32::from_black_alpha(200)), egui::StrokeKind::Inside);
        if let Some(p) = resp.hover_pos().filter(|_| on_map) {
            resp.clone().on_hover_text_at_pointer("Click to go there");
            if resp.clicked() {
                m.mid = [m.mid[0] + (p.x - c.x) / z, m.mid[1] - (p.y - c.y) / z];
                s.goto = true;
            }
        }

        label(r.left_top() + vec2(10.0, 10.0), Align2::LEFT_TOP, m.name_here());
        if s.missing > 0 {
            label(r.right_top() + vec2(-10.0, 10.0), Align2::RIGHT_TOP, format!("Building the world, {} to go", s.missing));
        }
        let text = if aim.is_some() {
            let b = |b| pad.name(b);
            format!("{} {}, {} faster, {} opens, {} {}, {} map", pad.both(), if look.fly { "down and up" } else { "zoom" }, pad.shoulder(), b(Button::South), b(Button::West), if look.fly { "walk" } else { "fly" }, b(Button::North))
        } else if look.fly {
            "Drag to look, W A S D to fly, E and Q up and down, Shift is faster".into()
        } else {
            "Drag to look, click the ground or use W A S D to walk, Shift is faster".into()
        };
        label(r.right_bottom() - vec2(10.0, 10.0), Align2::RIGHT_BOTTOM, text);
        m.street = Some(s);
    }
}
