//! Street view: stands in the world of the game, looks around and walks through it.
use super::act::Play;
use super::map::{MapView, pack};
use super::work::{Task, take};
use super::{App, Page, accent};
use crate::backdrop::{Sky, SkyBox, skies};
use crate::cache::{Cache, Kind};
use crate::gpu::street as card;
use crate::map::SIDE;
use crate::world::{Air, Block, Show, Spot, TILE, What, World, hit, horizon};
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
/// The same with real steps, as fast as in the game: one tile each 0.6 seconds, and two when running.
const WALK: [f32; 2] = [TILE / 0.6, TILE * 2.0 / 0.6];
/// Half the height of the picture at distance one: closest, closest while locked on to something, and farthest.
const WIDE: [f32; 3] = [0.08, 0.025, 1.0];
/// What one can step up.
const STEP: f32 = 330.0;
/// Tiles that have to be there before one goes down to the ground.
const AROUND: f32 = 32.0;
/// Tiles one can see, least and most.
const FAR: std::ops::RangeInclusive<u32> = 24..=200;
/// And shadows.
const SHADE: std::ops::RangeInclusive<u32> = 28..=200;

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct StreetLook {
    /// Tiles one can see.
    pub distance: u32,
    pub people: bool,
    pub shadows: bool,
    /// Tiles at which things still have a shadow.
    pub shade: u32,
    /// People and things move.
    pub idle: bool,
    pub fly: bool,
    /// Walk with steps, at the pace of the game.
    pub steps: bool,
    /// Show who and what is only there during quests.
    pub quests: bool,
    /// The mark in the middle for controllers.
    pub cross: bool,
    /// Names, hints and the small map above the picture.
    pub hud: bool,
    /// Fly from the map into the world and back.
    pub glide: bool,
    /// Write the name of a town or dungeon across the picture when it is entered.
    pub towns: bool,
    /// Model number of a sky that is there everywhere.
    pub sky: Option<u32>,
}
impl Default for StreetLook {
    fn default() -> Self {
        Self { distance: 64, people: true, shadows: true, shade: *SHADE.start(), idle: false, fly: false, steps: false, quests: false, cross: true, hud: true, glide: true, towns: true, sky: None }
    }
}

type At = (u8, u8);
/// The number of a sky, or of the model of one that was chosen.
#[derive(Clone, Copy, PartialEq)]
enum Which {
    Own(u32),
    Fixed(u32),
}
/// The way from the map into the world, or back: the map comes closer, becomes the world seen
/// from straight above, and that goes down to the eyes.
pub struct Flight {
    down: bool,
    /// 0 is the map as it was, 1 the change from one to the other, 2 the eyes.
    pub at: f32,
    pace: f32,
    /// The map before: how far its middle was from the place, in points.
    off: [f32; 2],
    /// The place, which may turn out to be a few tiles away from the click.
    aim: [f32; 2],
    begun: f64,
    /// Since when it could go on, and pictures of the world since then.
    waits: Option<f64>,
    drawn: u32,
    /// How far it goes behind the place, chosen so that houses and trees are not in the way.
    swing: Option<f32>,
    /// What is in the way of those looked at so far.
    tried: Vec<(usize, f32)>,
    /// The place itself was there.
    go: bool,
}
/// Eyes on the way.
#[derive(Clone, Copy)]
struct Eyes {
    eye: [f32; 3],
    yaw: f32,
    pitch: f32,
    wide: f32,
    /// From 0 high above to 1 at the end.
    near: f32,
    /// The map above the picture, and its scale there.
    veil: f32,
    zoom: f32,
}
fn smooth(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    v * v * (3.0 - 2.0 * v)
}
impl Flight {
    pub fn down(from: [f32; 2], to: [f32; 2], zoom: f32) -> Self {
        Self { down: true, at: 0.0, pace: 0.0, off: [0, 1].map(|i| (to[i] - from[i]) * zoom), aim: to, begun: f64::MIN, waits: None, drawn: 0, swing: None, tried: vec![], go: false }
    }
    pub fn up(at: [f32; 2]) -> Self {
        Self { down: false, at: 2.0, pace: 0.0, off: [0.0; 2], aim: at, begun: f64::MIN, waits: None, drawn: 0, swing: None, tried: vec![], go: false }
    }
    pub fn turn(&mut self) {
        self.down = !self.down;
    }
    /// Scale of the map where it becomes the world: no more than what is built around the place.
    fn swap(size: egui::Vec2, far: f32, zoom: f32) -> f32 {
        (size.x.max(size.y) / 2.0 / (0.55 * far.min(64.0))).max(zoom)
    }
    /// Middle and scale of the map.
    fn map(&self, zoom: f32, swap: f32) -> ([f32; 2], f32) {
        let p = self.at.clamp(0.0, 1.0);
        let z = zoom.powf(1.0 - p) * swap.powf(p);
        ([0, 1].map(|i| self.aim[i] - self.off[i] * (1.0 - p) / z), z)
    }
    /// The place moves to where the feet are. Whether it is there.
    fn follow(&mut self, feet: [f32; 2], dt: f32) -> bool {
        let far = (feet[0] - self.aim[0]).hypot(feet[1] - self.aim[1]);
        let k = if far < 0.02 { 1.0 } else { 1.0 - (-dt * 9.0).exp() };
        (0..2).for_each(|i| self.aim[i] += (feet[i] - self.aim[i]) * k);
        far < 0.02
    }
    /// Goes on for this long. Whether it has arrived.
    fn step(&mut self, dt: f32, ready: bool, whole: bool, zooms: f32) -> bool {
        let end = match self.down {
            // High above the first part of the world, while the rest of it appears.
            true if (ready || self.at > 1.0) && !whole && self.at <= 1.2 => 1.2,
            true if ready || self.at > 1.0 => 2.0,
            true => 1.0,
            false => 0.0,
        };
        // About as fast on the map as in the world.
        let most = if self.at < 1.0 { (2.2 / zooms.ln().max(self.off[0].hypot(self.off[1]) / 500.0).max(0.1)).clamp(0.9, 4.0) } else { 0.75 };
        let left: f32 = end - self.at;
        let want = (left.abs() * 4.0 + 0.03).min(most) * left.signum();
        self.pace += (want - self.pace) * (1.0 - (-dt * 9.0).exp());
        let next = self.at + self.pace * dt;
        let there = if left >= 0.0 { next >= end } else { next <= end };
        self.at = if there { end } else { next.clamp(0.0, 2.0) };
        if there {
            self.pace = 0.0;
        }
        end != 1.2 && self.at == if self.down { 2.0 } else { 0.0 }
    }
    /// Chooses the way with the least in it, one for each picture as this takes a while.
    fn plan(&mut self, s: &Street, ground: f32, top: f32, height: f32, most: f32) {
        let end = s.eye();
        let blocked = |a: [f32; 3], b: [f32; 3]| {
            let d: [f32; 3] = std::array::from_fn(|i| b[i] - a[i]);
            let l = d.iter().map(|v| v * v).sum::<f32>().sqrt();
            l > 1.0 && l < most && hit(s.list(), a, d.map(|v| v / l), l, Show { people: false, ..s.show }, false).is_some()
        };
        let count = |swing: f32| {
            let way: Vec<[f32; 3]> = (0..=12).map(|i| self.path(s, ground, top, height, 1.4 + i as f32 * 0.05, swing).eye).collect();
            way.windows(2).filter(|w| blocked(w[0], w[1])).count() * 2 + way.iter().filter(|p| blocked(**p, end)).count()
        };
        // The first of equal ones: a wide swing looks best.
        const SWINGS: [f32; 5] = [1.0, 0.6, 0.3, 0.0, -0.3];
        let v = SWINGS[self.tried.len()];
        let n = count(v);
        self.tried.push((n, v));
        if n == 0 || self.tried.len() == SWINGS.len() {
            self.swing = self.tried.iter().min_by_key(|c| c.0).map(|c| c.1);
        }
    }
    fn eyes(&self, s: &Street, ground: f32, top: f32, height: f32) -> Eyes {
        self.path(s, ground, top, height, self.at, self.swing.unwrap_or(1.0))
    }
    /// `ground` is below the feet, `top` the scale of the map where the world begins.
    fn path(&self, s: &Street, ground: f32, top: f32, height: f32, at: f32, swing: f32) -> Eyes {
        const WIDE: f32 = 0.62;
        let q = (at - 1.0).clamp(0.0, 1.0);
        let turn = smooth((q - 0.25) / 0.75);
        let end = s.eye();
        let least = (end[1] - ground).max(200.0);
        let high = height * TILE / (2.0 * WIDE * top);
        let up = high.powf(1.0 - q) * least.powf(q);
        let pi = std::f32::consts::PI;
        let yaw = ((s.yaw + pi).rem_euclid(2.0 * pi) - pi) * turn;
        let pitch = -pi / 2.0 + (s.pitch + pi / 2.0) * turn;
        // Behind the place, so that it stays in sight.
        let over = up - least;
        let back = if pitch < -0.7 { over / (-pitch).tan() } else { over / 0.7f32.tan() } * (1.0 - smooth(q * 4.0 - 3.0)) * swing;
        Eyes {
            eye: [end[0] - yaw.sin() * back, ground + up + (end[1] - ground - least) * q, end[2] - yaw.cos() * back],
            yaw,
            pitch,
            wide: WIDE + (s.wide - WIDE) * turn,
            near: q,
            veil: 1.0 - smooth(q / 0.25),
            zoom: height * TILE / (2.0 * WIDE * up),
        }
    }
}
/// What the eyes stay on.
#[derive(Clone, Debug)]
pub struct Lock {
    pub what: What,
    pub name: String,
    at: [f32; 3],
    radius: f32,
}
#[cfg(test)]
impl Lock {
    pub fn at(&self) -> [f32; 3] {
        self.at
    }
}
/// The name of a place that fades in and out once it is entered.
#[derive(Default)]
struct Title {
    /// Where one is, and since when that has been written.
    name: String,
    begun: f64,
    /// Where one may be now. Only passing by does not count.
    next: String,
    since: f64,
}
/// Seconds until it is there, until it goes, and until it is gone.
const FADE: [f64; 3] = [0.8, 3.4, 5.0];
impl Title {
    fn enter(&mut self, name: &str, now: f64) {
        if self.next != name {
            (self.next, self.since) = (name.into(), now);
        }
        if self.name != self.next && now - self.since > 0.5 {
            (self.name, self.begun) = (self.next.clone(), now);
        }
    }
    /// How much of it is seen.
    fn much(&self, now: f64) -> f32 {
        let t = now - self.begun;
        if self.name.is_empty() || t >= FADE[2] { 0.0 } else { smooth((t / FADE[0]).min((FADE[2] - t) / (FADE[2] - FADE[1])) as f32) }
    }
}
/// The world around a place: what has been read of it, its light and its sky. Street view and the
/// scene maker stand in it.
#[derive(Default)]
pub struct Land {
    pub world: Option<Result<Arc<World>>>,
    world_task: Option<Task<Result<Arc<World>>>>,
    pub blocks: HashMap<At, Option<Arc<Block>>>,
    /// Built, but out of sight: not yet reached, or left behind.
    spare: HashMap<At, Option<Arc<Block>>>,
    /// Those of them for the graphics card, which has less room.
    brink: Vec<At>,
    /// Where the feet were, and the way they go, in tiles per second.
    drift: Option<([f32; 3], f64, [f32; 2])>,
    /// When each of them was ready.
    since: HashMap<At, f64>,
    tasks: Vec<(At, Task<Result<Block>>)>,
    pub missing: usize,
    pub air: Option<Air>,
    /// The sky and its colour above the ground.
    sky: Option<(Which, Option<(Arc<Sky>, [f32; 3])>)>,
    sky_task: Option<(Which, Task<Result<(Arc<Sky>, [f32; 3])>>)>,
    /// Keeps it on the card.
    pub card: Arc<card::Street>,
}
#[derive(Default)]
pub struct Street {
    pub land: Land,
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
    pub wide: f32,
    /// Just arrived: look for room once the place is there.
    fresh: bool,
    save: bool,
    moving: bool,
    /// What the mouse points at.
    under: Option<(egui::Pos2, What)>,
    pub lock: Option<Lock>,
    /// An animation of that one.
    pub play: Option<Play>,
    title: Title,
    /// The skies one can choose from.
    skies: Option<Vec<SkyBox>>,
    skies_task: Option<Task<Result<Vec<SkyBox>>>>,
    find: String,
    /// How wide the view was before that.
    back: Option<f32>,
    show: Show,
    /// Units in a second, with real steps.
    speed: [f32; 2],
    /// Steps since the last left foot, how high they are, and where that has the eyes.
    stride: f32,
    sway: f32,
    bob: [f32; 3],
    /// How much of the HUD has come back after a flight.
    veiled: f32,
}
/// Tiles beyond the last one in sight that are built as well, so that they are there in time.
const AHEAD: f32 = 64.0;
/// And that far they are brought to the graphics card.
const BRINK: f32 = 40.0;
/// The square of the map with this place.
pub fn square(at: [f32; 3]) -> At {
    let n = |v: f32, most: f32| (v / TILE / SIDE as f32).clamp(0.0, most) as u8;
    (n(at[0], 127.0), n(at[2], 255.0))
}
impl Land {
    /// Begins to read what is needed for every place. Whether it began just now.
    pub fn prepare(&mut self, ctx: &egui::Context, cache: &Arc<Cache>, quality: super::detail::Quality) -> bool {
        let new = self.world.is_none() && self.world_task.is_none();
        if new {
            let c = cache.clone();
            let fine = if quality == super::detail::Quality::Best { 512 } else { 256 };
            self.world_task = Some(Task::new(ctx, move || World::new(c, fine).map(Arc::new)));
        }
        if let Some(w) = take(&mut self.world_task) {
            self.world = Some(w);
        }
        new
    }
    /// The world, once it has been read.
    pub fn known(&self) -> Option<&Arc<World>> {
        self.world.as_ref()?.as_ref().ok()
    }
    pub fn busy(&self) -> bool {
        self.world_task.is_some() || self.sky_task.is_some() || self.missing > 0
    }
    pub fn list(&self) -> impl Iterator<Item = &Arc<Block>> {
        self.blocks.values().flatten()
    }
    /// What may be in sight soon.
    pub fn ahead(&self) -> impl Iterator<Item = &Arc<Block>> {
        self.brink.iter().filter_map(|at| self.spare.get(at)?.as_ref())
    }
    pub fn heaven(&self) -> Option<Arc<Sky>> {
        self.sky.as_ref().and_then(|x| Some(x.1.as_ref()?.0.clone()))
    }
    /// Reads what comes into sight and forgets what is far away.
    pub fn load(&mut self, ctx: &egui::Context, world: &Arc<World>, feet: [f32; 3], far: f32, keep: f32) {
        let now = ctx.input(|i| i.time);
        let mut i = 0;
        while i < self.tasks.len() {
            match self.tasks[i].1.poll() {
                None => i += 1,
                Some(r) => {
                    let (at, _) = self.tasks.swap_remove(i);
                    self.since.insert(at, now);
                    self.blocks.insert(at, r.ok().and_then(|r| r.ok()).map(Arc::new));
                }
            }
        }
        let side = SIDE as f32 * TILE;
        // Tiles to the nearest edge of a square.
        let away = |(x, y): At| {
            let d = |v: f32, n: u8| (n as f32 * side - v).max(v - (n as f32 + 1.0) * side).max(0.0);
            d(feet[0], x).hypot(d(feet[2], y)) / TILE
        };
        // Out of sight and back again.
        let (gone, back): (Vec<At>, Vec<At>) = (self.blocks.keys().filter(|at| away(**at) >= keep).copied().collect(), self.spare.keys().filter(|at| away(**at) < far).copied().collect());
        for at in gone {
            self.spare.extend(self.blocks.remove(&at).map(|b| (at, b)));
        }
        for at in back {
            self.blocks.extend(self.spare.remove(&at).map(|b| (at, b)));
        }
        let lost: Vec<At> = self.spare.keys().filter(|at| away(**at) >= keep.max(far + AHEAD) + 16.0).copied().collect();
        if !lost.is_empty() {
            let old: Vec<_> = lost.iter().filter_map(|at| self.spare.remove(at)).collect();
            self.since.retain(|at, _| self.blocks.contains_key(at) || self.spare.contains_key(at));
            let w = world.clone();
            crate::sys::thread::spawn(move || {
                drop(old);
                w.tidy();
            });
        }
        let mut brink: Vec<At> = self.spare.keys().filter(|at| away(**at) < far + BRINK + if self.brink.contains(at) { 8.0 } else { 0.0 }).copied().collect();
        brink.sort();
        self.brink = brink;
        // Which way it goes, for what will be needed next.
        let (was, then, mut way) = self.drift.unwrap_or((feet, now, [0.0; 2]));
        let dt = (now - then) as f32;
        if dt > 0.1 || self.drift.is_none() {
            let v = [0, 2].map(|i| (feet[i] - was[i]) / TILE / dt.max(0.1));
            way = if v[0].hypot(v[1]) > 200.0 { [0.0; 2] } else { [0, 1].map(|i| way[i] * 0.6 + v[i] * 0.4) };
            self.drift = Some((feet, now, way));
        }
        let mid = square(feet);
        let n = ((far + AHEAD) / SIDE as f32).ceil() as i32;
        let mut want: Vec<At> = (-n..=n).flat_map(|i| (-n..=n).map(move |j| (mid.0 as i32 + i, mid.1 as i32 + j))).filter(|(x, y)| (0..128).contains(x) && (0..256).contains(y)).map(|(x, y)| (x as u8, y as u8)).filter(|at| away(*at) < far + AHEAD && !self.blocks.contains_key(at) && !self.spare.contains_key(at)).collect();
        self.missing = want.iter().filter(|at| away(**at) < far).count();
        want.retain(|at| !self.tasks.iter().any(|t| t.0 == *at));
        let soon = |at: At| {
            let d = |v: f32, w: f32, n: u8| n as f32 * side + side / 2.0 - v - w.clamp(-32.0, 32.0) * 2.0 * TILE;
            d(feet[0], way[0], at.0).hypot(d(feet[2], way[1], at.1)) / TILE
        };
        let rank = |at: At| if away(at) < far { away(at) } else { far + 1e4 + soon(at) };
        want.sort_by(|a, b| rank(*a).total_cmp(&rank(*b)));
        // Each of them uses several threads already. The one below the feet has all of them.
        let most = if self.blocks.contains_key(&mid) { 2usize } else { 1 };
        for at in want.into_iter().take(most.saturating_sub(self.tasks.len())) {
            let w = world.clone();
            self.tasks.push((at, Task::new(ctx, move || w.block(at))));
        }
    }
    /// Light and sky of the place, changing slowly from one part of the world to the next.
    pub fn weather(&mut self, ctx: &egui::Context, world: &Arc<World>, feet: [f32; 3], fixed: Option<u32>, dt: f32) -> bool {
        // The sky is known before everything else.
        let Some(want) = self.blocks.get(&square(feet)).and_then(|b| b.as_ref()).map(|b| b.air).or_else(|| world.ground(square(feet)).map(|g| g.air)) else { return false };
        // Far away the fog has the colour of that sky, or there would be an edge.
        let mut want = want;
        if let (Some(f), Some((Which::Fixed(s), Some((_, c))))) = (fixed, &self.sky) {
            if f == *s {
                want.fog = *c;
            }
        }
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
        match fixed.map(Which::Fixed).or(want.sky.map(Which::Own)) {
            Some(id) if self.sky.as_ref().is_none_or(|s| s.0 != id) && self.sky_task.is_none() => {
                let w = world.clone();
                self.sky_task = Some((id, Task::new(ctx, move || {
                    let s = match id {
                        Which::Own(id) => w.sky(id, 512).ok_or_else(|| anyhow::anyhow!("no sky"))?,
                        Which::Fixed(m) => Arc::new(Sky::dome(&w.c, m, 512)?),
                    };
                    let c = horizon(&s);
                    Ok((s, c))
                })));
            }
            None => self.sky = None,
            _ => {}
        }
        changed
    }
}
impl std::ops::Deref for Street {
    type Target = Land;
    fn deref(&self) -> &Land {
        &self.land
    }
}
impl Street {
    fn prepare(&mut self, ctx: &egui::Context, cache: &Arc<Cache>, quality: super::detail::Quality) {
        if self.land.prepare(ctx, cache, quality) {
            (self.wide, self.pitch) = (0.62, -0.04);
        }
    }
    /// The same world for another visit.
    pub fn again(mut self) -> Self {
        (self.wide, self.pitch, self.yaw) = (0.62, -0.04, 0.0);
        (self.walk, self.lock, self.under, self.back) = (None, None, None, None);
        (self.play, self.title) = (None, Title::default());
        self.stop();
        self.feet = [0.0; 3];
        self
    }
    #[cfg(test)]
    pub fn title_for_test(&mut self) {
        self.title = Title::default();
    }
    /// The menu with animations is open and takes the buttons.
    pub fn asks(&self) -> bool {
        self.lock.is_some() && self.play.as_ref().is_some_and(|p| p.open)
    }
    /// Which sky is there: that of the place, or always the same.
    pub(super) fn sky_menu(&mut self, ui: &mut egui::Ui, c: &Arc<Cache>, sky: &mut Option<u32>, fav: &mut super::Favorites) {
        if self.skies.is_none() && self.skies_task.is_none() {
            let c = c.clone();
            self.skies_task = Some(Task::new(ui.ctx(), move || skies(&c)));
        }
        if let Some(l) = take(&mut self.skies_task) {
            self.skies = Some(l.unwrap_or_default());
        }
        let rows: Vec<_> = self.skies.iter().flatten().map(|s| (s.name.as_str(), s.model, None)).collect();
        let title = match sky {
            None => "Sky".into(),
            Some(m) => format!("Sky: {}", rows.iter().find(|r| r.1 == *m).map_or("chosen", |r| r.0)),
        };
        super::stage::menu(ui, &title, sky.is_some(), &mut self.find, &[("As in the game", None)], &rows, "skies of the game", sky, Some, super::stage::SKIES, fav);
    }
    /// There is a world around the feet.
    pub fn stands(&self) -> bool {
        matches!(self.world, Some(Ok(_))) && !self.goto && self.blocks.contains_key(&self.square())
    }
    /// Squares this close that are not there yet, or came just now, and how much that is so.
    fn holes(&self, tiles: f32, now: f64) -> Vec<(At, f32)> {
        let n = |v: f32, d: f32, most: f32| ((v / TILE + d) / SIDE as f32).clamp(0.0, most) as u8;
        let [x, _, z] = self.feet;
        let all = (n(x, -tiles, 127.0)..=n(x, tiles, 127.0)).flat_map(|i| (n(z, -tiles, 255.0)..=n(z, tiles, 255.0)).map(move |j| (i, j)));
        // A little time to bring it to the card, then it appears softly.
        all.map(|at| (at, self.since.get(&at).map_or(1.0, |t| 1.0 - smooth((now - t) as f32 / 0.3 - 0.4)))).filter(|h| h.1 > 0.0).collect()
    }
    pub fn busy(&self) -> bool {
        self.goto || self.fresh || self.land.busy()
    }
    fn square(&self) -> At {
        square(self.feet)
    }
    pub fn eye(&self) -> [f32; 3] {
        [self.feet[0] + self.bob[0], self.high + EYES + self.bob[1], self.feet[2] + self.bob[2]]
    }
    fn stop(&mut self) {
        (self.speed, self.sway, self.bob) = ([0.0; 2], 0.0, [0.0; 3]);
    }
    /// Moves the eyes with each step, after this many tiles in that time.
    fn step(&mut self, tiles: f32, dt: f32) {
        let pace = (tiles / dt.max(0.001)).min(WALK[1] / TILE);
        // Longer steps when running.
        self.stride = (self.stride + tiles / (0.45 + 0.2 * pace)) % 2.0;
        self.sway += (pace * 0.018 * TILE - self.sway) * (1.0 - (-dt * 8.0).exp());
        if pace == 0.0 && self.sway < 0.4 {
            return self.stop();
        }
        let foot = (self.stride * std::f32::consts::PI).sin();
        let [_, right, _] = card::Look::axes(self.yaw, 0.0);
        // Lowest when a foot comes down, and over the foot that stands.
        self.bob = right.map(|r| r * foot * self.sway * 0.5);
        self.bob[1] = self.sway * (foot.abs() * 2.0 - 1.27);
    }
    /// Puts the feet on what is below them.
    fn settle(&mut self, world: &World, level: Option<u8>) {
        let [x, y, z] = self.feet;
        if let Some(l) = level {
            self.feet[1] = world.stand(l, x, z);
            return;
        }
        let from = y + STEP;
        self.feet[1] = match hit(self.list(), [x, from, z], [0.0, -1.0, 0.0], 40.0 * TILE, Show { people: false, ..self.show }, true) {
            Some(h) if h.normal[1] > 0.5 => from - h.far,
            Some(_) => y,
            // Nothing known below: the ground as the files have it.
            None => world.stand(world.floor_of([x, y, z]), x, z),
        };
    }
}

/// Where keys and sticks want to go.
pub struct Steer {
    /// Ahead, to the right and up.
    pub go: [f32; 3],
    pub fast: f32,
    /// Radians to the right.
    pub spin: f32,
    /// Keys that turn are held.
    pub turning: bool,
}
impl Steer {
    pub fn read(ui: &egui::Ui, pad: &super::pad::Now, keys: bool, dt: f32) -> Self {
        let mut s = Self { go: [0.0; 3], fast: 1.0, spin: 0.0, turning: false };
        if keys {
            ui.input(|i| {
                let k = |keys: &[Key]| keys.iter().any(|k| i.key_down(*k)) as u8 as f32;
                if i.modifiers.command || i.modifiers.alt {
                    return;
                }
                s.go[0] = k(&[Key::W, Key::ArrowUp]) - k(&[Key::S, Key::ArrowDown]);
                s.go[1] = k(&[Key::D]) - k(&[Key::A]);
                s.go[2] = k(&[Key::E]) - k(&[Key::Q]);
                s.spin = (k(&[Key::ArrowRight]) - k(&[Key::ArrowLeft])) * dt * 1.6;
                s.turning = k(&[Key::ArrowRight, Key::ArrowLeft]) > 0.0;
                s.fast = if i.modifiers.shift { 3.0 } else { 1.0 };
            });
        }
        s.go[0] += pad.left[1];
        s.go[1] += pad.left[0];
        if pad.fast {
            s.fast = 3.0;
        }
        s
    }
}
/// Freely through the air, ahead and to the right as one looks, and straight up.
pub fn fly(at: &mut [f32; 3], [ahead, right]: [[f32; 3]; 2], go: [f32; 3], by: f32) {
    for i in 0..3 {
        at[i] += (ahead[i] * go[0] + right[i] * go[1] + if i == 1 { go[2] } else { 0.0 }) * by;
    }
}
/// Stays on the map.
pub fn inside(at: &mut [f32; 3]) {
    at[0] = at[0].clamp(TILE, (128 * SIDE - 1) as f32 * TILE);
    at[2] = at[2].clamp(TILE, (256 * SIDE - 1) as f32 * TILE);
}
/// The way from the eyes through this point of a picture in `r`.
pub fn ray(r: Rect, [ahead, right, up]: [[f32; 3]; 3], wide: f32, p: egui::Pos2) -> [f32; 3] {
    let (x, y) = ((p.x - r.center().x) / r.height() * 2.0 * wide, (r.center().y - p.y) / r.height() * 2.0 * wide);
    let d: [f32; 3] = std::array::from_fn(|i| ahead[i] + right[i] * x + up[i] * y);
    let l = d.iter().map(|v| v * v).sum::<f32>().sqrt();
    d.map(|v| v / l)
}
/// White words on a dark ground, above a picture.
pub fn label(paint: &egui::Painter, at: egui::Pos2, align: Align2, text: String) -> Rect {
    let g = paint.layout_no_wrap(text, FontId::proportional(13.0), Color32::WHITE);
    let at = align.anchor_size(at, g.size() + vec2(14.0, 8.0));
    paint.rect_filled(at, 4.0, Color32::from_black_alpha(170));
    paint.galley(at.min + vec2(7.0, 4.0), g, Color32::WHITE);
    at
}

/// A click or a key goes there at once.
fn skipped(ui: &egui::Ui, r: Rect, f: &mut Flight) -> bool {
    let (now, asked) = ui.input(|i| (i.time, i.key_pressed(Key::Escape) || i.key_pressed(Key::Space) || i.pointer.primary_pressed() && i.pointer.interact_pos().is_some_and(|p| r.contains(p))));
    if f.begun == f64::MIN {
        f.begun = now;
    }
    // Not the second half of a double click.
    let skip = asked && now - f.begun > 0.5;
    if skip {
        f.at = if f.down { 2.0 } else { 0.0 };
    }
    skip
}

/// Everything of a square with a number: which, its middle and its size.
fn things(b: &Block, show: Show) -> impl Iterator<Item = (What, [f32; 3], f32)> {
    let what = |s: &Spot| if s.form.mesh.alive { What::Person(s.id) } else { What::Object(s.id) };
    b.spots(show).map(move |s| (what(s), s.centre, s.radius)).chain(b.named(show).map(|n| (What::Object(n.id), n.centre, n.radius)))
}
/// The person or thing meant by pointing there: what is hit, or something with a name close to it.
fn target(c: &Cache, s: &Street, eye: [f32; 3], way: [f32; 3], most: f32) -> Option<Lock> {
    let named = |what: What| match what {
        What::Person(id) => c.name_of("npc", id as i64),
        What::Object(id) => c.name_of("object", id as i64),
        What::Ground => None,
    }.filter(|n| !n.is_empty());
    let straight = hit(s.list(), eye, way, most, s.show, false).filter(|h| h.what != What::Ground).map(|h| Lock { what: h.what, name: named(h.what).unwrap_or_default(), at: h.centre, radius: h.radius });
    if straight.as_ref().is_some_and(|l| !l.name.is_empty()) {
        return straight;
    }
    let mut close: Vec<(f32, Lock)> = vec![];
    for b in s.list() {
        for (what, at, radius) in things(b, s.show) {
            let v: [f32; 3] = std::array::from_fn(|i| at[i] - eye[i]);
            let far = v.iter().map(|v| v * v).sum::<f32>().sqrt().max(1.0);
            let off = ((0..3).map(|i| v[i] * way[i]).sum::<f32>() / far).clamp(-1.0, 1.0).acos();
            // Large things only when their middle is meant.
            if far < most && off < 0.05 + (radius / far * 0.5).min(0.1) {
                close.push((off, Lock { what, name: String::new(), at, radius }));
            }
        }
    }
    close.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, mut l) in close.into_iter().filter_map(|(o, l)| Some((o, Lock { name: named(l.what)?, ..l }))).take(8) {
        let v: [f32; 3] = std::array::from_fn(|i| l.at[i] - eye[i]);
        let far = v.iter().map(|v| v * v).sum::<f32>().sqrt().max(1.0);
        // Not through walls.
        if hit(s.list(), eye, v.map(|v| v / far), far, s.show, false).is_none_or(|h| h.what == l.what || h.far > far - l.radius) {
            l.name.shrink_to_fit();
            return Some(l);
        }
    }
    straight.map(|l| Lock { name: match l.what { What::Person(id) => format!("Person {id}"), What::Object(id) => format!("Object {id}"), What::Ground => String::new() }, ..l })
}

/// The name of a place across the upper part of the picture.
fn headline(p: &egui::Painter, r: Rect, name: &str, much: f32) {
    let mut p = p.clone();
    p.multiply_opacity(much);
    let size = (r.height() * 0.075).clamp(24.0, 64.0);
    let lay = |size: f32| p.layout_no_wrap(name.into(), FontId::proportional(size), Color32::WHITE);
    let mut g = lay(size);
    if g.size().x > r.width() * 0.9 {
        g = lay(size * r.width() * 0.9 / g.size().x);
    }
    let at = Align2::CENTER_CENTER.anchor_size(r.center_top() + vec2(0.0, r.height() * 0.24), g.size());
    // A soft edge, so that it can be read in front of anything.
    for (d, dark) in [(3.0, 40), (1.5, 90)] {
        for (x, y) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0), (0.7, 0.7), (-0.7, 0.7), (0.7, -0.7), (-0.7, -0.7)] {
            p.galley_with_override_text_color(at.min + vec2(x, y) * d, g.clone(), Color32::from_black_alpha(dark));
        }
    }
    p.galley(at.min, g, Color32::WHITE);
    let (c, half) = (at.center_bottom() + vec2(0.0, 6.0), (at.width() * 0.5).max(60.0));
    p.line_segment([c - vec2(half, 0.0), c + vec2(half, 0.0)], egui::Stroke::new(3.0, Color32::from_black_alpha(120)));
    p.line_segment([c - vec2(half, 0.0), c + vec2(half, 0.0)], egui::Stroke::new(1.5, Color32::from_rgb(255, 214, 120)));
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
fn room(b: &Arc<Block>, eye: [f32; 3], yaw: f32, show: Show) -> [f32; 8] {
    std::array::from_fn(|i| {
        let (s, c) = (yaw + i as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
        hit([b].into_iter(), eye, [s, 0.0, c], 20.0 * TILE, Show { people: false, ..show }, false).map_or(20.0, |h| h.far / TILE)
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
        ui.checkbox(&mut s.fly, "Fly").on_hover_text("Move freely, also up and down with E and Q");
        ui.add_enabled(!s.fly, egui::Checkbox::new(&mut s.steps, "Real steps")).on_hover_text("Walk as on foot: the view moves with every step, and you are as fast as in the game. Shift runs");
        ui.checkbox(&mut s.quests, "Quest-only stuff").on_hover_text("Also show people and things that are only there during a quest or an event, or once something has been done. Without it they are left out, as in the normal world");
    }

    /// What is shown, on the map and in street view.
    pub(super) fn view_options(&mut self, ui: &mut egui::Ui, names: Option<&mut bool>) {
        let street = names.is_none();
        let s = &mut self.settings.street;
        ui.menu_button("View", |ui| {
            ui.set_width(230.0);
            if let Some(n) = names {
                ui.checkbox(n, "Names").on_hover_text("Names and icons of places");
                ui.separator();
            }
            if street {
                ui.checkbox(&mut s.people, "People").on_hover_text("People and monsters at their known places, most of them from the RuneScape Wiki. They stay where they are");
                ui.checkbox(&mut s.idle, "Idle animations").on_hover_text("People, monsters and things such as flags and mills move, up to 45 tiles away. The picture is then drawn all the time, which keeps the graphics card busier");
                ui.checkbox(&mut s.shadows, "Shadows");
                ui.add_enabled_ui(s.shadows, |ui| {
                    ui.label("Shadow distance in tiles");
                    ui.spacing_mut().slider_width = 150.0;
                    ui.add(egui::Slider::new(&mut s.shade, SHADE)).on_hover_text("Shadows farther away are less sharp. Never farther than the draw distance");
                });
                ui.separator();
            }
            ui.checkbox(&mut s.hud, "HUD (H)").on_hover_text("Names, hints and the small map. H hides and shows all of it, the crosshair as well");
            ui.add_enabled(s.hud, egui::Checkbox::new(&mut s.cross, "Crosshair")).on_hover_text("The mark in the middle when a controller is used");
            ui.checkbox(&mut s.glide, "Fly in and out").on_hover_text("Fly from the map down into street view and back up. Without it the picture changes at once");
            ui.checkbox(&mut s.towns, "Place names").on_hover_text("Write the name of a town or dungeon across the picture for a moment when you enter it, in street view");
            if street {
                ui.separator();
                ui.label(egui::RichText::new("T locks on to the person or thing you point at. T again lets go. M shows its animations, L3 on a controller.").weak());
            }
        });
        if ui.button("⛶").on_hover_text("Full screen: only the map or the world on the whole screen. F11 does the same, and Esc leaves it").clicked() {
            self.fill_screen(true);
        }
    }

    /// Builds the place where the mouse rests while one is chosen.
    pub(super) fn warm(&mut self, ui: &egui::Ui, m: &mut MapView, at: [u32; 2]) {
        let Some(cache) = &self.cache else { return };
        if self.card.is_none() {
            return;
        }
        let (now, calm) = ui.input(|i| (i.time, i.pointer.time_since_last_movement()));
        let (s, since) = m.rest.get_or_insert_with(Default::default);
        *since = now;
        s.prepare(ui.ctx(), cache, self.settings.quality);
        let Some(world) = s.world.as_ref().and_then(|w| w.as_ref().ok()).cloned() else { return };
        if calm < 0.12 {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(130));
        } else if s.tasks.is_empty() {
            (s.feet[0], s.feet[2]) = ((at[0] as f32 + 0.5) * TILE, (at[1] as f32 + 0.5) * TILE);
        }
        if s.feet != [0.0; 3] {
            // What is seen on the way down.
            s.land.load(ui.ctx(), &world, s.feet, AROUND, 160.0);
        }
    }

    /// The map on the way, above the world.
    fn fly_map(&mut self, ui: &mut egui::Ui, r: Rect, resp: &egui::Response, m: &mut MapView, f: &Flight, (swap, eyes): (f32, Eyes)) {
        let before = (m.mid, m.zoom);
        let (mid, zoom) = f.map(m.zoom, swap);
        (m.mid, m.zoom) = (mid, if f.at > 1.0 { eyes.zoom } else { zoom });
        // Farther down it is not seen, and nothing smaller has to be read for it.
        if f.at < 1.3 || !f.down {
            m.zoom = m.zoom.min(swap * 3.0);
            self.map_paint(ui, r, resp.clone(), m, &mut None, Some(eyes.veil));
        }
        (m.mid, m.zoom) = before;
        let now = ui.input(|i| i.time);
        if f.down && f.at > 0.97 && f.at <= 1.0 && now - f.begun > 1.5 {
            let paint = ui.painter_at(r);
            let g = paint.layout_no_wrap("Building the world...".into(), FontId::proportional(13.0), Color32::WHITE);
            let at = Align2::CENTER_BOTTOM.anchor_size(r.center_bottom() - vec2(0.0, 24.0), g.size() + vec2(14.0, 8.0));
            paint.rect_filled(at, 4.0, Color32::from_black_alpha(190));
            paint.galley(at.min + vec2(7.0, 4.0), g, Color32::WHITE);
        }
    }

    pub(super) fn street_view(&mut self, ui: &mut egui::Ui, m: &mut MapView, cache: &Arc<Cache>, save: bool, open: &mut Option<(Page, u32)>) {
        let mut flight = m.flight.take();
        // On the way nothing is steered.
        let sense = if flight.is_some() { Sense::hover() } else { Sense::click_and_drag() };
        let (r, resp) = ui.allocate_exact_size(ui.available_size().max(vec2(50.0, 50.0)), sense);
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
            message(if crate::sys::WEB { "This browser cannot draw the street view. Its console (F12) says why" } else { "Street view needs a graphics card with OpenGL 3.3" }.into());
            m.street = Some(s);
            return;
        }
        s.prepare(&ctx, cache, self.settings.quality);
        let world = match &s.land.world {
            Some(Ok(w)) => w.clone(),
            Some(Err(e)) => {
                s.goto = false;
                message(format!("The world cannot be read: {e:#}"));
                m.street = Some(s);
                return;
            }
            None => {
                if let Some(mut f) = flight {
                    let swap = Flight::swap(r.size(), self.settings.street.distance as f32, m.zoom);
                    let there = f.step(ui.input(|i| i.stable_dt.min(0.1)), false, true, swap / m.zoom);
                    if !f.down && there {
                        // Turned around before there was anything to see.
                        m.mid = f.map(m.zoom, swap).0;
                        self.map_paint(ui, r, resp, m, open, Some(1.0));
                        return;
                    }
                    if skipped(ui, r, &mut f) {
                        message("Getting ready...".into());
                    } else {
                        self.fly_map(ui, r, &resp, m, &f, (swap, Eyes { eye: [0.0; 3], yaw: 0.0, pitch: 0.0, wide: 1.0, near: 0.0, veil: 1.0, zoom: swap }));
                        m.flight = Some(f);
                    }
                    ctx.request_repaint();
                } else {
                    message("Getting ready...".into());
                }
                m.street = Some(s);
                return;
            }
        };
        let mut look = self.settings.street;
        look.hud &= flight.is_none();
        let show = Show { people: look.people, quest: look.quests };
        if s.show != show {
            s.show = show;
            s.under = None;
            // Nobody looks at someone who is not shown.
            s.lock = s.lock.take().filter(|l| s.list().any(|b| things(b, show).any(|t| t.0 == l.what && t.1 == l.at)));
        }
        let far = look.distance.clamp(*FAR.start(), *FAR.end()) as f32;
        let (dt, now) = ui.input(|i| (i.stable_dt.min(0.1), i.time));
        if std::mem::take(&mut s.goto) {
            // Somewhere else than where it leads to.
            flight = flight.filter(|f| f.down && f.at <= 1.0);
            let want = (m.mid[0].max(0.0) as u32, m.mid[1].max(0.0) as u32, m.level);
            match world.near(want) {
                Some((x, y, l)) => {
                    let old = s.feet;
                    s.feet = [(x as f32 + 0.5) * TILE, 0.0, (y as f32 + 0.5) * TILE];
                    s.settle(&world, Some(l));
                    s.high = s.feet[1];
                    s.walk = None;
                    s.lock = None;
                    s.fresh = true;
                    m.level = l;
                    if (old[0] - s.feet[0]).abs().max((old[2] - s.feet[2]).abs()) > 64.0 * TILE {
                        s.land.air = None;
                    }
                }
                None if s.feet == [0.0; 3] => {
                    self.say("There is nothing to stand on here", true);
                    // The world that was read is still good for another place.
                    m.rest = Some((s, f64::MAX));
                    return;
                }
                None => self.say("There is nothing to stand on there", true),
            }
        }

        // Closer to what the eyes are on, and back to how it was without that.
        if s.lock.is_some() {
            s.back.get_or_insert(s.wide);
        } else if let Some(w) = s.back {
            s.wide += (w - s.wide) * (1.0 - (-dt * 9.0).exp());
            if (s.wide / w - 1.0).abs() < 0.004 {
                (s.wide, s.back) = (w, None);
            }
            s.moving = true;
            ctx.request_repaint();
        }
        let least = WIDE[s.lock.is_some() as usize];
        // The way one looks. Locked on to something it is the way around that.
        let (mut orbit, mut lift) = (0.0f32, 0.0f32);
        if resp.dragged() {
            let k = 2.0 * s.wide / r.height();
            let d = resp.drag_delta() * k;
            if s.lock.is_some() {
                (orbit, lift) = (-d.x * 1.5, d.y * 1.5);
            } else {
                s.yaw = (s.yaw - d.x).rem_euclid(std::f32::consts::TAU);
                s.pitch = (s.pitch + d.y).clamp(-1.5, 1.5);
            }
        }
        if resp.hovered() && flight.is_none() {
            let (wheel, pinch) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta()));
            if wheel != 0.0 || pinch != 1.0 {
                s.wide = (s.wide / ((wheel * 0.003).exp() * pinch)).clamp(least, WIDE[2]);
                s.back = s.back.filter(|_| s.lock.is_some());
            }
        }
        let mut pad = if flight.is_some() { Default::default() } else { self.pad.now.clone() };
        let aim = self.pad.on.then(|| r.center());
        let typing = flight.is_some() || ui.memory(|m| m.focused().is_some());
        let Steer { mut go, fast, mut spin, turning } = Steer::read(ui, &pad, !typing, dt);
        s.moving = turning;
        let pull = pad.triggers[1] - pad.triggers[0];
        if look.fly {
            go[2] += pull;
        } else if pull != 0.0 {
            s.wide = (s.wide * (-pull * dt * 1.6).exp()).clamp(least, WIDE[2]);
            s.back = s.back.filter(|_| s.lock.is_some());
        }
        // Slower when looking at something far away.
        let turn = dt * 2.6 * (s.wide / 0.62).min(1.0);
        if s.lock.is_some() {
            // The right stick only zooms: the left one goes around already.
            orbit -= spin;
            s.wide = (s.wide * (-pad.right[1] * dt * 1.8).exp()).clamp(least, WIDE[2]);
        } else {
            spin += pad.right[0] * turn;
            s.yaw = (s.yaw + spin).rem_euclid(std::f32::consts::TAU);
            s.pitch = (s.pitch + pad.right[1] * turn * 0.7).clamp(-1.5, 1.5);
        }
        s.moving |= pad.right != [0.0; 2] || pad.triggers != [0.0; 2];
        let [ahead, right, _] = card::Look::axes(s.yaw, s.pitch);
        let before = s.feet;
        let steps = look.steps && !look.fly;
        let pace = if steps { WALK[(fast > 1.0) as usize] * dt } else { PACE * dt * fast };
        if go != [0.0; 3] {
            s.walk = None;
        }
        // Nobody walks while the ground is still missing.
        let ready = s.blocks.contains_key(&s.square());
        // Around what the eyes are on, sideways in a circle and ahead not into it.
        let round = s.lock.as_ref().map(|l| {
            let to = [l.at[0] - s.feet[0], l.at[2] - s.feet[2]];
            let far = to[0].hypot(to[1]);
            let pace = pace * if look.fly { 2.0 } else { 1.0 };
            let n = go[0].hypot(go[1]).max(1.0);
            let angle = to[0].atan2(to[1]) - go[1] / n * pace / far.max(TILE) - orbit;
            let least = (TILE * 0.8).min(far);
            let new = (far - go[0] / n * pace * if look.fly { ahead[0].hypot(ahead[2]) } else { 1.0 }).max(least);
            ([to[0] - angle.sin() * new, to[1] - angle.cos() * new], far)
        });
        if let (true, Some((d, far))) = (look.fly, round) {
            if go != [0.0; 3] || orbit != 0.0 || lift != 0.0 {
                s.feet[0] += d[0];
                s.feet[2] += d[1];
                s.feet[1] += (ahead[1] * go[0] + go[2]) * pace * 2.0 + lift * far.max(TILE);
            }
            s.walk = None;
        } else if look.fly {
            fly(&mut s.feet, [ahead, right], go, pace * 2.0);
            s.walk = None;
        } else if ready {
            let (sin, cos) = s.yaw.sin_cos();
            let mut d = [sin * go[0] + cos * go[1], cos * go[0] - sin * go[1]];
            let l = d[0].hypot(d[1]);
            if l > 1.0 {
                d = d.map(|v| v / l);
            }
            let mut d = d.map(|v| v * pace);
            if steps && s.walk.is_none() && round.is_none() {
                // Nobody is at full speed at once, or stands still at once.
                let k = 1.0 - (-dt * 9.0).exp();
                for i in 0..2 {
                    s.speed[i] += (d[i] / dt.max(0.001) - s.speed[i]) * k;
                }
                if d == [0.0; 2] && s.speed[0].hypot(s.speed[1]) < TILE * 0.05 {
                    s.speed = [0.0; 2];
                }
                d = s.speed.map(|v| v * dt);
            } else {
                s.speed = [0.0; 2];
            }
            if let Some((by, _)) = round {
                d = if go != [0.0; 3] || orbit != 0.0 { by } else { [0.0; 2] };
            }
            if let Some(to) = s.walk {
                let left = [to[0] - s.feet[0], to[1] - s.feet[2]];
                let l = left[0].hypot(left[1]);
                // Long ways do not take longer.
                let p = if steps { (l * 1.2).clamp(WALK[(fast > 1.0) as usize], WALK[1]) * dt } else { (pace * 1.6).max(l * dt * 2.5) };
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
        inside(&mut s.feet);
        let gap = s.feet[1] - s.high;
        s.high = if look.fly || gap.abs() < 2.0 { s.feet[1] } else { s.high + gap * (1.0 - (-dt * 11.0).exp()) };
        if steps {
            s.step((s.feet[0] - before[0]).hypot(s.feet[2] - before[2]) / TILE, dt);
            s.moving |= s.sway > 0.0;
        } else {
            s.stop();
        }
        if before != s.feet {
            m.level = world.floor_of(s.feet);
            m.mid = [s.feet[0] / TILE, s.feet[2] / TILE];
        }

        // The eyes follow at once when near, and turn to something new without a jump.
        if let Some(l) = &s.lock {
            let e = s.eye();
            let v: [f32; 3] = std::array::from_fn(|i| l.at[i] - e[i]);
            let flat = v[0].hypot(v[2]);
            let pi = std::f32::consts::PI;
            let dy = if flat > 1.0 { (v[0].atan2(v[2]) - s.yaw + pi).rem_euclid(2.0 * pi) - pi } else { 0.0 };
            let dp = v[1].atan2(flat).clamp(-1.5, 1.5) - s.pitch;
            let k = if dy.abs().max(dp.abs()) < 0.0005 { 1.0 } else { 1.0 - (-dt * 12.0).exp() };
            s.yaw = (s.yaw + dy * k).rem_euclid(2.0 * pi);
            s.pitch += dp * k;
            s.moving |= k < 1.0;
        }
        let axes = card::Look::axes(s.yaw, s.pitch);
        let [ahead, right, up] = axes;

        s.land.load(&ctx, &world, s.feet, far, far + 32.0);
        if s.fresh && s.blocks.contains_key(&s.square()) {
            s.fresh = false;
            if let Some(Some(b)) = s.blocks.get(&s.square()).cloned() {
                let free = |r: &[f32; 8], far: f32, n: usize| r.iter().filter(|d| **d > far).count() >= n;
                let here = s.feet;
                let mut around = room(&b, s.eye(), s.yaw, s.show);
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
                    around = room(&b, s.eye(), s.yaw, s.show);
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
        let changing = s.land.weather(&ctx, &world, s.feet, look.sky, dt);
        let still = before == s.feet && s.high == s.feet[1] && s.walk.is_none() && !s.moving && !changing;
        let eye = s.eye();
        // Through this point of the picture.
        let wide = s.wide;
        let ray = |p: egui::Pos2| ray(r, axes, wide, p);

        // The small map lies above the picture.
        let small = Rect::from_min_size(r.left_bottom() + vec2(10.0, -190.0), vec2(180.0, 180.0));
        let on_map = look.hud && resp.hover_pos().is_some_and(|p| small.contains(p));
        // Animations of what one is locked on to.
        s.play = s.play.take().filter(|p| s.lock.as_ref().is_some_and(|l| l.what == p.what && l.at == p.at));
        if pad.hit(Button::LeftThumb) || !typing && ui.input(|i| i.modifiers.is_none() && i.key_pressed(Key::M)) {
            match (&s.lock, &mut s.play) {
                (None, _) => self.say("Lock on to a person or a thing first, then choose one of its animations", false),
                (_, Some(p)) => p.open ^= true,
                (Some(l), None) => {
                    let spot = s.land.list().flat_map(|b| b.spots(show)).find(|p| p.centre == l.at && matches!(l.what, What::Person(i) | What::Object(i) if i == p.id));
                    s.play = Some(Play::new(&ctx, &world, spot, l.what, l.at, l.name.clone()));
                }
            }
            ctx.request_repaint();
        }
        if let Some(p) = &mut s.play {
            p.update(&ctx, cache, now);
            if p.open {
                p.ui(&ctx, cache, r, &pad, if aim.is_some() { pad.name(Button::LeftThumb) } else { "M" });
                // They do nothing else then.
                let used = [Button::South, Button::East, Button::LeftTrigger, Button::RightTrigger];
                pad.pressed.retain(|b| !used.contains(b));
            }
        }
        let key = !typing && ui.input(|i| i.modifiers.is_none() && i.key_pressed(Key::T));
        if key || pad.hit(Button::RightThumb) || resp.clicked_by(PointerButton::Middle) {
            let p = if key || resp.clicked_by(PointerButton::Middle) { aim.or(resp.hover_pos().filter(|_| !on_map)).unwrap_or(r.center()) } else { r.center() };
            // With the mouse from one to the next. A controller always points at the one it is locked on to.
            let new = if s.lock.is_some() && aim.is_some() { None } else { target(cache, &s, eye, ray(p), far * TILE) };
            let same = |a: &Lock, b: &Lock| a.what == b.what && a.at == b.at;
            if new.is_none() && s.lock.is_none() {
                self.say("There is nothing to lock on to. Point at a person or a thing", false);
            }
            s.lock = new.filter(|n| s.lock.as_ref().is_none_or(|l| !same(l, n)));
            s.under = None;
            ctx.request_repaint();
        }
        if s.lock.is_some() && self.full.is_none() && !typing && ui.input(|i| i.key_pressed(Key::Escape)) {
            s.lock = None;
        }
        // Where the eyes are on the way, and whether the world can be shown yet.
        let mut way = None;
        if let Some(mut f) = flight.take() {
            let swap = Flight::swap(r.size(), far, m.zoom);
            let mut ready = false;
            if !s.fresh && s.air.is_some() && s.blocks.contains_key(&s.square()) {
                let since = *f.waits.get_or_insert(now);
                // The others come while one is flying, and are the map until then.
                f.go |= f.drawn > 3 && !s.card.unfinished() || now - since > 6.0;
                ready = f.go;
            }
            ready &= f.follow([s.feet[0] / TILE, s.feet[2] / TILE], dt);
            let ground = world.stand(m.level, s.feet[0], s.feet[2]);
            if f.swing.is_none() && (ready || !f.down) {
                f.plan(&s, ground, swap, r.height(), far * TILE);
            }
            let whole = s.holes(AROUND.min(far), now).is_empty() || f.waits.is_some_and(|w| now - w > 6.0);
            // It leaves the ground or the map only then.
            let pause = f.swing.is_none() && !f.down && f.at == 2.0;
            ready &= f.swing.is_some();
            if !f.step(if pause { 0.0 } else { dt }, ready, whole, swap / m.zoom) && !skipped(ui, r, &mut f) {
                way = Some((f.eyes(&s, ground, swap, r.height()), f, swap));
            } else if !f.down {
                m.mid = f.map(m.zoom, swap).0;
                self.map_paint(ui, r, resp, m, open, Some(1.0));
                m.rest = s.stands().then_some((s, now));
                return;
            }
            s.veiled = 1.0;
            ctx.request_repaint();
        }
        // On the way back the world is behind the map in the end.
        let seen = way.as_ref().is_none_or(|(_, f, _)| f.down || f.at > 1.0);
        if seen && s.blocks.values().any(|b| b.is_some()) {
            let mut air = s.air.unwrap_or_default();
            let mut sight = far * TILE;
            let eyes = way.as_ref().map(|w| w.0).unwrap_or(Eyes { eye, yaw: s.yaw, pitch: s.pitch, wide: s.wide, near: 1.0, veil: 0.0, zoom: 0.0 });
            // No fog between high above and the ground.
            if eyes.near < 1.0 {
                sight += (eyes.eye[1] - eye[1]).max(0.0) * 4.0;
                air.thick *= smooth(eyes.near * 2.0 - 1.0);
            }
            let (fast, best) = (self.settings.quality == super::detail::Quality::Fast, self.settings.quality == super::detail::Quality::Best);
            let px = ctx.pixels_per_point() * if fast { 0.6 } else { 1.0 };
            let keep = std::mem::take(&mut s.save) | save;
            // Only while the place it stands in is there.
            let actor = s.play.as_ref().filter(|p| s.blocks.get(&square(p.at)).is_some_and(|b| b.is_some())).and_then(|p| Some((p, p.actor(now)?)));
            let without = actor.as_ref().and_then(|(p, _)| match p.what { What::Person(i) | What::Object(i) => Some((i, p.at)), What::Ground => None });
            if without.is_some() {
                ctx.request_repaint();
            }
            let frame = card::Look {
                world: world.clone(),
                without, actors: actor.into_iter().map(|a| a.1).collect(), sprites: vec![], blocks: s.list().cloned().collect(), ahead: s.ahead().cloned().collect(),
                show,
                eye: eyes.eye,
                yaw: eyes.yaw,
                pitch: eyes.pitch,
                wide: eyes.wide,
                air,
                sky: s.heaven(),
                far: sight,
                mid: eye,
                size: crate::gpu::within([r.width(), r.height()].map(|v| ((v * px) as usize).max(1))),
                samples: if fast { 1 } else if best { 8 } else { 4 },
                shadows: look.shadows,
                shade: look.shade.clamp(*SHADE.start(), *SHADE.end()) as f32 * TILE,
                idle: look.idle,
                seconds: (now % 1000.0) as f32,
                keep,
            };
            // Saved as soon as everything is there.
            s.save = keep;
            let (card, c) = (s.card.clone(), ctx.clone());
            let callback = eframe::egui_glow::CallbackFn::new(move |info, painter| {
                let v = info.viewport_in_pixels();
                card.paint(painter.gl(), &frame, [v.left_px, v.from_bottom_px, v.width_px, v.height_px]);
                if card.unfinished() || card.preparing() || !card.works() || frame.idle {
                    c.request_repaint();
                }
            });
            paint.add(egui::PaintCallback { rect: r, callback: Arc::new(callback) });
            let picture = s.card.picture.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(img) = picture {
                if std::mem::take(&mut s.save) {
                    self.save_file(format!("street view {} {}.png", m.mid[0] as u32, m.mid[1] as u32), move |_| img.png());
                }
            }
            if s.save {
                ctx.request_repaint();
            }
        }
        if let Some((eyes, mut f, swap)) = way {
            f.drawn += s.blocks.values().any(|b| b.is_some()) as u32;
            // Also when it cannot be seen any more or yet, so that its parts are read in time.
            m.holes = if f.down && f.at > 1.0 { s.holes(r.width().max(r.height()) / 2.0 / swap, now) } else { vec![] };
            let less = 1.0 - smooth((eyes.near - 0.2) / 0.1);
            m.holes.iter_mut().for_each(|h| h.1 *= less);
            self.fly_map(ui, r, &resp, m, &f, (swap, eyes));
            m.flight = Some(f);
            m.street = Some(s);
            return;
        }
        // The HUD comes back softly.
        let mut paint = paint;
        if s.veiled > 0.0 {
            s.veiled = (s.veiled - dt * 3.0).max(0.0);
            ctx.request_repaint();
        }
        paint.set_opacity(1.0 - s.veiled);
        if !still || resp.dragged() {
            s.under = None;
            ctx.request_repaint();
        }

        let label = |at: egui::Pos2, align: Align2, text: String| _ = label(&paint, at, align, text);
        s.title.enter(m.place_here().unwrap_or(""), now);
        let much = s.title.much(now);
        if s.title.name != s.title.next || much > 0.0 {
            ctx.request_repaint();
        }
        if look.towns && look.hud && much > 0.0 {
            headline(&paint, r, &s.title.name, much);
        }
        if let Some(c) = aim.filter(|_| look.hud && look.cross && s.lock.is_none()) {
            cross(&paint, c);
        }
        if let Some(l) = s.lock.as_ref().filter(|_| look.hud) {
            let v: [f32; 3] = std::array::from_fn(|i| l.at[i] - eye[i]);
            let on = |a: [f32; 3]| (0..3).map(|i| v[i] * a[i]).sum::<f32>();
            let deep = on(ahead);
            if deep > 1.0 {
                let k = r.height() / (2.0 * s.wide * deep);
                let c = r.center() + vec2(on(right), -on(up)) * k;
                let half = (l.radius * k * 0.75).clamp(16.0, r.height() * 0.4);
                for (w, colour) in [(5.0, Color32::from_black_alpha(160)), (2.5, accent(ui))] {
                    for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                        let p = c + vec2(x, y) * half;
                        let arm = (half * 0.4).min(26.0);
                        paint.add(egui::Shape::line(vec![p - vec2(x * arm, 0.0), p, p - vec2(0.0, y * arm)], egui::Stroke::new(w, colour)));
                    }
                }
            }
            let closer = s.back.map(|b| b / s.wide).filter(|z| (z - 1.0).abs() > 0.05).map_or(String::new(), |z| format!(", {z:.1}× zoom"));
            let by = if aim.is_some() { pad.name(Button::RightThumb) } else { "T" };
            let more = if aim.is_some() { pad.name(Button::LeftThumb) } else { "M" };
            label(r.center_top() + vec2(0.0, 10.0), Align2::CENTER_TOP, format!("Locked on to {}, {:.0} tiles away{closer}. {more} for animations, {by} lets go", l.name, (v[0].hypot(v[2]) / TILE)));
        }
        // What the mouse points at, looked up once it rests.
        let mut hint = None;
        if let Some(p) = aim.or(resp.hover_pos().filter(|_| !on_map)).filter(|_| still && look.hud && !resp.dragged()) {
            if s.under.as_ref().is_none_or(|u| u.0 != p) && ui.input(|i| i.pointer.time_since_last_movement()) > 0.12 {
                let h = hit(s.list(), eye, ray(p), far * TILE, show, false);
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
        if s.asks() {
            // The buttons belong to the menu.
        } else if let (Some(c), Some(h)) = (aim, &hint) {
            let lock = if s.lock.is_some() { String::new() } else { format!(", {} locks on", pad.name(Button::RightThumb)) };
            label(c + vec2(0.0, 26.0), Align2::CENTER_TOP, format!("{h}: {} for more{lock}", pad.name(Button::South)));
        } else if let Some(h) = hint {
            resp.clone().on_hover_text_at_pointer(format!("{h}\nRight-click for more, T to lock on"));
        }
        let press = aim.filter(|_| pad.hit(Button::South));
        if let Some(p) = press.or(resp.interact_pointer_pos().filter(|_| !on_map)) {
            let clicked = press.is_some() || resp.clicked_by(PointerButton::Primary) || resp.clicked_by(PointerButton::Secondary);
            let found = if clicked { hit(s.list(), eye, ray(p), far * TILE, show, false) } else { None };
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

        if !look.hud {
            m.street = Some(s);
            return;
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
            let rest = format!("{} full screen, {} hides this, {} map", b(Button::Start), b(Button::Select), b(Button::North));
            if s.lock.is_some() { format!("Left stick around it, right stick zooms, {} opens, {rest}", b(Button::South)) } else { format!("{} {}, {} faster, {} opens, {} {}, {rest}", pad.both(), if look.fly { "down and up" } else { "zoom" }, pad.shoulder(), b(Button::South), b(Button::West), if look.fly { "walk" } else { "fly" }) }
        } else {
            let how = match (s.lock.is_some(), look.fly) {
                (true, true) => "Drag or A and D to go around it, W and S closer and farther, E and Q up and down, wheel zooms",
                (true, false) => "Drag or A and D to go around it, W and S closer and farther, wheel zooms",
                (false, true) => "Drag to look, W A S D to fly, E and Q up and down, Shift is faster, T locks on",
                (false, false) => "Drag to look, click the ground or use W A S D to walk, Shift is faster, T locks on",
            };
            format!("{how}, H hides this{}", if self.full.is_some() { ", Esc leaves full screen" } else { "" })
        };
        label(r.right_bottom() - vec2(10.0, 10.0), Align2::RIGHT_BOTTOM, text);
        m.street = Some(s);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod journey {
    use super::*;
    use crate::sys::Instant;
use std::time::Duration;
    /// Runs through the world at 60 pictures a second and measures every one of them.
    /// RSCT_WAY="x,y;x,y;…" RSCT_PACE=tiles per second RSCT_DIST=tiles
    #[test]
    #[ignore]
    fn long_run() {
        let c = Arc::new(Cache::new(crate::source::open_dir(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").as_ref()).unwrap(), None));
        let size = [1920usize, 1080];
        let Some((gl, _keep)) = crate::gpu::offscreen::context(size.map(|v| v as i32)) else { return println!("no card here, nothing tested") };
        let get = |k: &str, or: f32| std::env::var(k).ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(or);
        let (pace, far) = (get("RSCT_PACE", 20.0), get("RSCT_DIST", 64.0));
        let way: Vec<[f32; 2]> = std::env::var("RSCT_WAY").unwrap_or("3213,3424;2965,3380".into()).split(';').map(|p| { let mut v = p.split(',').map(|v| v.parse().unwrap()); [v.next().unwrap(), v.next().unwrap()] }).collect();
        let ctx = egui::Context::default();
        let mut land = Land::default();
        let start = Instant::now();
        while land.known().is_none() {
            land.prepare(&ctx, &c, super::super::detail::Quality::High);
            std::thread::sleep(Duration::from_millis(2));
        }
        let world = land.known().unwrap().clone();
        println!("tables {:.2} s", start.elapsed().as_secs_f32());
        let mut at = way[0];
        let feet = |a: [f32; 2]| [a[0] * TILE, world.stand(0, a[0] * TILE, a[1] * TILE), a[1] * TILE];
        let t = Instant::now();
        let (mut first, mut yaw) = (0.0, 0.0f32);
        let mut leg = 1;
        let mut all: Vec<(f32, [f32; 7], usize)> = vec![];
        let mut near = vec![];
        let run = Instant::now();
        let mut slot = Instant::now();
        let mut moving = false;
        loop {
            let a = Instant::now();
            let here = feet(at);
            let stand = a.elapsed().as_secs_f32() * 1e3;
            land.load(&ctx, &world, here, far, far + 32.0);
            land.weather(&ctx, &world, here, None, 1.0 / 60.0);
            let load = a.elapsed().as_secs_f32() * 1e3 - stand;
            let eye = [here[0], here[1] + EYES, here[2]];
            let look = card::Look { world: world.clone(), blocks: { land.list().cloned().collect() }, ahead: land.ahead().cloned().collect(), show: Show { people: true, quest: false }, without: None, actors: vec![], sprites: vec![], eye, yaw, pitch: -0.04, wide: 0.62, air: land.air.unwrap_or_default(), sky: land.heaven(), far: far * TILE, size, samples: 4, shadows: true, mid: eye, shade: 28.0 * TILE, idle: false, seconds: 0.0, keep: false };
            let b = Instant::now();
            land.card.paint(&gl, &look, [0, 0, size[0] as i32, size[1] as i32]);
            let paint = b.elapsed().as_secs_f32() * 1e3;
            unsafe { eframe::glow::HasContext::finish(&*gl) };
            let whole = a.elapsed().as_secs_f32() * 1e3;
            if first == 0.0 && land.missing == 0 && !land.card.unfinished() {
                first = t.elapsed().as_secs_f32();
            }
            if !moving {
                if land.missing == 0 && land.tasks.is_empty() && !land.card.unfinished() && !land.card.preparing() {
                    moving = true;
                }
            } else {
                let [x, y, z, _] = land.card.took();
                all.push((whole, [stand, load, x, y, z, paint, whole - load - paint - stand], look.blocks.len()));
                // How far away the nearest hole in the world is.
                let hole = (-2i32..=2).flat_map(|i| (-2i32..=2).map(move |j| (i, j))).filter_map(|(i, j)| {
                    let q = ((at[0] as i32 / 64 + i) as u8, (at[1] as i32 / 64 + j) as u8);
                    let d = |v: f32, n: u8| (n as f32 * 64.0 - v).max(v - (n as f32 + 1.0) * 64.0).max(0.0);
                    (!land.blocks.contains_key(&q)).then(|| d(at[0], q.0).hypot(d(at[1], q.1)))
                }).fold(far, f32::min);
                near.push(hole);
                let to = [way[leg][0] - at[0], way[leg][1] - at[1]];
                let l = to[0].hypot(to[1]);
                yaw = to[0].atan2(to[1]);
                let step = pace / 60.0;
                if l <= step {
                    leg += 1;
                    if leg == way.len() {
                        break;
                    }
                } else {
                    at = [at[0] + to[0] / l * step, at[1] + to[1] / l * step];
                }
            }
            slot += Duration::from_micros(16_667);
            match slot.checked_duration_since(Instant::now()) {
                Some(d) => std::thread::sleep(d),
                None => slot = Instant::now(),
            }
        }
        let used = |f: &str, k: &str| std::fs::read_to_string(f).unwrap_or_default().lines().find(|l| l.starts_with(k)).map(|l| l.to_string()).unwrap_or_default();
        println!("{}; {}; squares {} + {}", used("/proc/self/status", "VmHWM"), used("/proc/self/status", "VmRSS"), land.blocks.len(), land.spare.len());
        let mut sorted: Vec<f32> = all.iter().map(|a| a.0).collect();
        sorted.sort_by(f32::total_cmp);
        let p = |k: f32| sorted[((sorted.len() - 1) as f32 * k) as usize];
        println!("first place whole after {first:.2} s; {} pictures in {:.1} s", all.len(), run.elapsed().as_secs_f32());
        println!("ms: middle {:.1}, 95% {:.1}, 99% {:.1}, slowest {:.1}; over 8.3 ms {}, over 16.7 ms {}, over 33 ms {}", p(0.5), p(0.95), p(0.99), p(1.0), sorted.iter().filter(|v| **v > 8.3).count(), sorted.iter().filter(|v| **v > 16.7).count(), sorted.iter().filter(|v| **v > 33.0).count());
        let holes = near.iter().filter(|n| **n < far - 0.5).count();
        println!("something missing in sight in {:.0}% of the pictures, nearest hole {:.0} tiles away", holes as f32 / near.len() as f32 * 100.0, near.iter().copied().fold(far, f32::min));
        let mut worst: Vec<usize> = (0..all.len()).collect();
        worst.sort_by(|a, b| all[*b].0.total_cmp(&all[*a].0));
        assert!(near.iter().all(|n| *n > 20.0), "the world is not there in time");
        println!("slowest: whole | stand, load, change, bring, shadows, paint, card");
        for i in worst.into_iter().take(12) {
            println!("  #{i} {:.1} | {}", all[i].0, all[i].1.map(|v| format!("{v:.1}")).join(", "));
        }
    }
}
#[cfg(test)]
mod title {
    use super::*;
    #[test]
    fn fades_in_and_out() {
        let mut t = Title::default();
        t.enter("Varrock", 1.0);
        assert_eq!((t.much(1.4), &t.name[..]), (0.0, ""));
        t.enter("Varrock", 2.0);
        assert!(t.much(2.1) < 0.2 && t.much(4.0) == 1.0 && t.much(6.8) < 0.2 && t.much(7.1) == 0.0);
        // Past the edge of another place and back.
        t.enter("Lumbridge", 9.0);
        t.enter("Varrock", 9.2);
        t.enter("Varrock", 10.0);
        assert!(t.name == "Varrock" && t.much(10.1) == 0.0);
        t.enter("Lumbridge", 11.0);
        t.enter("Lumbridge", 12.0);
        assert!(t.name == "Lumbridge" && t.much(13.0) == 1.0);
    }
}
