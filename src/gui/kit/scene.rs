//! The scene maker: the picture and what is done in it.
mod edit;
mod film;
mod overlay;
#[cfg(all(test, target_os = "linux"))]
mod shots;

use super::timeline::{self, Timeline};
use super::{Kit, objects};
use crate::backdrop::{Ground, Sky, SkyBox, grounds, skies};
use crate::cache::Cache;
use crate::gpu::street as card;
use crate::gui::detail::Quality;
use crate::gui::street::{self, Land, Steer, fly, inside, square};
use crate::gui::work::{Task, dialog, take};
use crate::gui::{ACCENT, App, Page, accent};
use crate::kit::clip::Clip;
use crate::kit::film::FilmLook;
use crate::kit::path::Going;
use crate::kit::play::{Facts, Play, State};
use crate::kit::{Act, Actor, Place, SCENE, Setup, Source, Stage, TICK, Track, View, marks::Marks, stock::Stock};
use crate::source::write_safely;
use crate::world::{Air, Block, Hit, Show, TILE, World, hit, horizon};
use anyhow::{Context, Result};
use eframe::egui::{self, Align2, Color32, FontId, Key, Modifiers, PointerButton, Pos2, Rect, RichText, Sense, vec2};
use eframe::glow::{self, HasContext};
use overlay::Lens;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::f32::consts::PI;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// Tiles one can see on the stage.
const STAGE: f32 = 400.0;
/// Half the height of the picture at distance one: closest, usual and farthest.
const WIDE: [f32; 3] = [0.03, 0.62, 1.6];

/// How somebody likes the scene maker; kept between visits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SceneLook {
    /// Tiles one can see in the world.
    pub distance: u32,
    pub people: bool,
    pub quests: bool,
    /// People and things of the world move.
    pub idle: bool,
    pub shadows: bool,
    /// Tiles at which things still have a shadow.
    pub shade: u32,
    /// All of the marks below at once.
    pub overlays: bool,
    pub names: bool,
    pub rings: bool,
    pub paths: bool,
    pub camera: bool,
    pub tile: bool,
    pub coordinates: bool,
    /// Texts, hitsplats and so on, which are in films as well.
    pub signs: bool,
    /// Tiles in a second, and which of them.
    pub speeds: [f32; 3],
    pub speed: usize,
    /// Degrees in a second.
    pub spin: f32,
    pub film: FilmLook,
    /// The last file, and whether it is opened again.
    pub last: Option<PathBuf>,
    pub reopen: bool,
}
impl Default for SceneLook {
    fn default() -> Self {
        Self { distance: 64, people: true, quests: false, idle: false, shadows: true, shade: 48, overlays: true, names: true, rings: true, paths: true, camera: true, tile: true, coordinates: true, signs: true, speeds: [3.0, 10.0, 40.0], speed: 1, spin: 20.0, film: FilmLook::default(), last: None, reopen: false }
    }
}

/// What waits until unsaved changes are saved or given up.
#[derive(Clone, PartialEq, Debug)]
enum Next {
    New,
    /// This file, or one that is asked for.
    Open(Option<PathBuf>),
    /// One that was read while this one was changed.
    Show(Arc<Setup>, PathBuf),
    /// Closing the program although this would be lost.
    Quit(Lost),
    /// Writing over a file that is there: a film, or the scene.
    Replace(bool, PathBuf),
}
/// What closing the program can end.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Lost {
    Film,
    Scene,
    Anvil,
}
/// Keys for files.
#[derive(Clone, Copy)]
enum Hot {
    Save,
    SaveAs,
    Open,
}
/// What a file is asked for.
enum Wanted {
    Open,
    Save,
    Film,
}
/// The stage as it is wanted, and what it looks like.
type Floor = (Stage, Arc<Block>, Option<Arc<Sky>>);
type Lists = (Vec<Ground>, Vec<SkyBox>);
/// Another place, how far everything goes there in tiles, how far up, and to which floor.
type Moved = (Place, [i32; 2], f32, u8);

#[derive(Default)]
pub struct Scene {
    /// Where the eyes are now. A camera keyframe takes this.
    pub view: View,
    /// Models and what is known about them, once the world is there.
    pub stock: Option<Arc<Stock>>,
    pub marks: Option<Arc<Marks>>,
    /// The scene at the time shown.
    pub state: State,
    pub look: SceneLook,
    pub(super) problems: Vec<(Source, String)>,
    cache: Option<Arc<Cache>>,
    land: Land,
    stage: Option<Floor>,
    stage_task: Option<Task<Result<Floor>>>,
    marks_task: Option<Task<Result<Marks>>>,
    /// They cannot be read: not tried again and again.
    unmarked: bool,
    lists: Option<Result<Lists>>,
    lists_task: Option<Task<Result<Lists>>>,
    find: String,
    clip: Option<Arc<Clip>>,
    going: Going,
    /// Whether the view is that of the stage, and the last views of the world and of the stage.
    staged: Option<bool>,
    views: [Option<View>; 2],
    move_task: Option<Task<Result<Moved>>>,
    /// Flies to a place on the ground.
    fly_task: Option<Task<Result<[f32; 3]>>>,
    goto: [f32; 2],

    play: Play,
    seen: Setup,
    time: f64,
    /// Has to be worked out again.
    stale: bool,
    /// No card draws it, so nothing is on its way.
    blind: bool,
    actors: Vec<card::Actor>,
    sprites: Vec<crate::particles::Sprite>,
    /// Something was read.
    woke: Arc<AtomicBool>,
    /// Squares whose ground is known, so that nobody waits for it.
    known: HashSet<(u8, u8)>,
    ground_task: Option<Task<Result<Vec<(u8, u8)>>>>,
    /// Where the camera goes.
    course: Vec<[f32; 3]>,

    /// The picture as a film has it.
    through: bool,
    /// Goes round by itself: to the right and up.
    spin: [i8; 2],
    /// What the eyes go around.
    focus: Option<[f32; 3]>,
    drag: Option<edit::Drag>,
    menu: Option<edit::Menu>,
    /// Where the picture is, and whether it or the list was used last, not the timeline.
    rect: Option<Rect>,
    here: bool,
    /// What is under the mouse, for this place and view.
    under: Option<(Pos2, View, Option<[f32; 3]>)>,
    way_task: Option<(u32, u8, Task<Result<Option<Vec<[i32; 2]>>>>)>,
    copy_task: Option<Task<Result<Actor>>>,

    wanted: Option<(Wanted, Task<Option<PathBuf>>)>,
    open_task: Option<Task<Result<(Setup, PathBuf)>>>,
    write_task: Option<Task<(u64, Result<(Setup, PathBuf)>)>>,
    ask: Option<Next>,
    /// What may be lost by closing the program.
    given: Vec<Lost>,
    /// The scene as it was when somebody gave it up for another file.
    dropped: Option<Setup>,
    /// Another save of the scene with this number, when the one going on is done.
    later: Option<(u64, PathBuf)>,
    /// Frames until something is done about the scene's file: a text field takes its text first.
    soon: Option<(u8, Hot)>,
    after: Option<Next>,
    begun: bool,

    film: Option<film::Film>,
    /// The window for a film: from and to.
    form: Option<[f64; 2]>,
    snap: bool,
    /// The largest picture the card can make; 0 is not known yet.
    limit: Arc<AtomicU32>,
    pictures: HashMap<u64, (egui::TextureHandle, f64)>,
}

/// The usual place in front of the middle of the stage.
fn front() -> View {
    View { eye: [32.5 * TILE, 1250.0, 26.5 * TILE], yaw: 0.0, pitch: -0.255, wide: WIDE[1] }
}
fn length(v: [f32; 3]) -> f32 {
    v.iter().map(|v| v * v).sum::<f32>().sqrt()
}
fn minus(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}
/// Goes around a point and keeps it at the same place of the picture.
fn orbit(v: &mut View, around: [f32; 3], by: [f32; 2]) {
    let d = minus(v.eye, around);
    let on = card::Look::axes(v.yaw, v.pitch).map(|a| (0..3).map(|i| a[i] * d[i]).sum::<f32>());
    v.yaw = (v.yaw + by[0]).rem_euclid(2.0 * PI);
    v.pitch = (v.pitch + by[1]).clamp(-1.5, 1.5);
    let axes = card::Look::axes(v.yaw, v.pitch);
    v.eye = std::array::from_fn(|i| around[i] + (0..3).map(|k| axes[k][i] * on[k]).sum::<f32>());
}
/// The angles to look from here to there.
fn towards(from: [f32; 3], to: [f32; 3]) -> [f32; 2] {
    let d = minus(to, from);
    [d[0].atan2(d[2]).rem_euclid(2.0 * PI), d[1].atan2(d[0].hypot(d[2])).clamp(-1.5, 1.5)]
}
/// The largest part of a place with the shape of a film.
fn letterbox(r: Rect, size: [u32; 2]) -> Rect {
    let shape = size[0].max(1) as f32 / size[1].max(1) as f32;
    let s = if r.width() / r.height() > shape { vec2(r.height() * shape, r.height()) } else { vec2(r.width(), r.width() / shape) };
    Rect::from_center_size(r.center(), s)
}
fn small(s: &str) -> egui::Button<'_> {
    egui::Button::new(s).min_size(vec2(28.0, 26.0))
}
/// A menu that stays open while its switches are used.
fn menu(ui: &mut egui::Ui, name: &str, tip: &str, add: impl FnOnce(&mut egui::Ui)) {
    use egui::containers::menu::{MenuButton, MenuConfig};
    let stay = MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    MenuButton::from_button(small(name)).config(stay).ui(ui, add).0.on_hover_text(tip);
}

impl Scene {
    pub fn busy(&self) -> bool {
        let tasks = self.stage_task.is_some() || self.marks_task.is_some() || self.lists_task.is_some() || self.move_task.is_some() || self.fly_task.is_some() || self.ground_task.is_some() || self.way_task.is_some() || self.copy_task.is_some() || self.open_task.is_some() || self.write_task.is_some();
        // Squares of the map wait while nobody looks at them.
        let land = self.land.busy() && !(self.on_stage() && self.land.known().is_some());
        tasks || self.film.is_some() || !self.blind && (land || self.stock.as_ref().is_some_and(|s| self.stale || s.busy()))
    }
    pub fn filming(&self) -> bool {
        self.film.is_some()
    }
    /// For another cache: everything that was read of the old one goes, and a film stops.
    pub fn reset(&mut self) {
        let mut old = std::mem::take(self);
        if let Some(s) = old.staged {
            old.views[s as usize] = Some(old.view);
        }
        *self = Self { look: old.look, views: old.views, begun: old.begun, ask: old.ask, after: old.after, wanted: old.wanted, open_task: old.open_task, write_task: old.write_task, given: old.given, dropped: old.dropped, later: old.later, soon: old.soon, ..Default::default() };
    }
    fn on_stage(&self) -> bool {
        self.staged != Some(false)
    }
    fn show(&self) -> Show {
        Show { people: self.look.people, quest: self.look.quests }
    }
    /// How many tiles one can see.
    fn far(&self) -> f32 {
        if self.on_stage() { STAGE } else { self.look.distance.clamp(24, 200) as f32 }
    }
    /// From where the picture is seen: the camera of the scene or the free view.
    fn eyes(&self) -> View {
        let free = self.film.as_ref().map_or(self.view, |f| f.view);
        self.state.camera.filter(|_| self.film.is_some() || self.through).unwrap_or(free)
    }
    /// What a line meets, not farther away than so many tiles.
    fn meets(&self, eye: [f32; 3], way: [f32; 3], most: f32) -> Option<([f32; 3], Option<Hit>)> {
        let at = |t: f32| std::array::from_fn(|i| eye[i] + way[i] * t);
        if self.on_stage() {
            let t = -eye[1] / way[1];
            return (t > 0.0 && t < most * TILE).then(|| (at(t), None));
        }
        let h = hit(self.land.list(), eye, way, most * TILE, self.show(), false)?;
        Some((at(h.far), Some(h)))
    }
    /// The floor of a place somebody clicked.
    fn level(&self, p: [f32; 3], flat: bool) -> u8 {
        let Some(w) = self.land.known().filter(|_| !self.on_stage()) else { return 0 };
        // Also where the floor is only a model.
        (1..4).rev().find(|l| flat && (w.stand(*l, p[0], p[2]) - p[1]).abs() < 150.0).unwrap_or_else(|| w.floor_of(p))
    }
    /// The middle of an actor as it is now.
    fn middle(&self, id: u32) -> Option<[f32; 3]> {
        let a = self.state.actors.iter().find(|a| a.id == id)?;
        let high = self.stock.as_ref().and_then(|s| s.height(&a.source)).unwrap_or(900.0) * a.scale;
        Some([a.pos[0], a.pos[1] + high / 2.0, a.pos[2]])
    }
    /// Goes to where this is in the middle of the picture, so far away.
    fn look_at(&mut self, to: [f32; 3], far: f32) {
        let v = &mut self.view;
        v.pitch = v.pitch.clamp(-0.9, -0.22);
        let ahead = card::Look::axes(v.yaw, v.pitch)[0];
        let new = std::array::from_fn(|i| to[i] - ahead[i] * far);
        if length(minus(new, v.eye)) > 64.0 * TILE {
            self.land.air = None;
        }
        v.eye = new;
        (self.focus, self.through) = (Some(to), false);
    }
    fn fly_to(&mut self, ctx: &egui::Context, tile: [f32; 2], level: u8) {
        if self.on_stage() {
            return self.look_at([tile[0] * TILE, 400.0, tile[1] * TILE], 8.0 * TILE);
        }
        let Some(w) = self.land.known().cloned() else { return };
        self.fly_task = Some(Task::new(ctx, move || {
            let t = tile.map(|v| v.max(0.0) as u32);
            let (x, y, l) = w.near((t[0], t[1], level)).context("There is no ground near this place")?;
            let at = if [x, y] == t { tile } else { [x, y].map(|v| v as f32 + 0.5) }.map(|v| v * TILE);
            Ok([at[0], w.stand(l, at[0], at[1]) + 400.0, at[1]])
        }));
    }
    /// Between the world and the stage: the middle of the scene goes to the middle of the other place.
    fn change_place(&mut self, ctx: &egui::Context, setup: &Setup, stage: bool, map: ([f32; 2], u8)) {
        let Some(w) = self.land.known().cloned().filter(|_| self.move_task.is_none()) else { return };
        let ahead = card::Look::axes(self.view.yaw, self.view.pitch)[0];
        let seen = self.meets(self.view.eye, ahead, 40.0).map_or(self.view.eye, |h| h.0);
        let mid = edit::centre(setup).unwrap_or(edit::tile_of(seen));
        let old = self.views[0];
        self.move_task = Some(Task::new(ctx, move || {
            if stage {
                let at = mid.map(|v| (v as f32 + 0.5) * TILE);
                return Ok((Place::Stage(Stage::default()), mid.map(|v| 32 - v), -w.stand(0, at[0], at[1]), 0));
            }
            // In front of what was seen there last, or the middle of the map.
            let (place, level) = old.map_or(map, |v| ([v.eye[0] / TILE + v.yaw.sin() * 7.0, v.eye[2] / TILE + v.yaw.cos() * 7.0], 0));
            let (x, y, l) = w.near((place[0].max(0.0) as u32, place[1].max(0.0) as u32, level)).context("There is no ground there")?;
            let at = [x, y].map(|v| (v as f32 + 0.5) * TILE);
            let high = w.stand(l, at[0], at[1]);
            let view = old.unwrap_or(View { eye: [at[0], high + 1500.0, at[1] - 7.0 * TILE], yaw: 0.0, pitch: -0.25, wide: WIDE[1] });
            Ok((Place::World(view), [x as i32 - mid[0], y as i32 - mid[1]], high, l))
        }));
    }
    /// What the shadows are drawn around: from high above that is not the eye.
    fn shaded(&self, v: &View) -> [f32; 3] {
        let ahead = card::Look::axes(v.yaw, v.pitch)[0];
        let ground = self.state.actors.first().map_or(v.eye[1] - 900.0, |a| a.pos[1]);
        let t = if ahead[1] < -0.1 { ((ground - v.eye[1]) / ahead[1]).clamp(0.0, 60.0 * TILE) } else { 0.0 };
        std::array::from_fn(|i| v.eye[i] + ahead[i] * t)
    }
    /// Whether the ground below everybody is known. Reads it if not.
    fn grounded(&mut self, ctx: &egui::Context, setup: &Setup) -> bool {
        let Some(world) = self.land.known().cloned() else { return false };
        let mut want: HashSet<(u8, u8)> = HashSet::new();
        let mut add = |x: f32, y: f32| [0.0, 1.0].iter().for_each(|d| _ = want.insert(square([(x + d) * TILE, 0.0, (y + d) * TILE])));
        for a in &setup.actors {
            add(a.at[0], a.at[1]);
            for k in a.tracks.get(&Track::Move).into_iter().flatten() {
                if let Act::Move(w) = &k.act {
                    w.path.iter().for_each(|p| add(p[0] as f32, p[1] as f32));
                }
            }
        }
        want.retain(|w| !self.known.contains(w));
        if want.is_empty() {
            return true;
        }
        if self.ground_task.is_none() {
            self.ground_task = Some(Task::new(ctx, move || Ok(want.into_iter().inspect(|w| drop(world.ground(*w))).collect())));
        }
        false
    }
    /// The scene at this time, if anything is different from the last time.
    fn refresh(&mut self, ctx: &egui::Context, setup: &Setup, tick: f64) {
        // On the stage as well: it may have begun before the change of place.
        if let Some(Ok(l)) = take(&mut self.ground_task) {
            self.known.extend(l);
        }
        let Some(stock) = self.stock.clone() else { return };
        let changed = self.seen != *setup;
        if self.woke.swap(false, Relaxed) || self.stale || changed {
            let (flag, c) = (self.woke.clone(), ctx.clone());
            let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                flag.store(true, Relaxed);
                c.request_repaint();
            });
            stock.want(setup, &wake);
            self.problems = stock.problems();
            if changed {
                self.seen = setup.clone();
            }
            self.stale = true;
        } else if self.time == tick {
            return;
        }
        // As it was, until the ground is there.
        if !stock.stage && !self.grounded(ctx, setup) {
            return;
        }
        if self.stale {
            self.play = Play::default();
            self.course = overlay::course(setup, &*stock);
        }
        self.state = self.play.at(setup, tick, &*stock);
        (self.actors, self.sprites) = stock.show_at(&self.state, (tick * TICK) as f32);
        (self.time, self.stale) = (tick, false);
    }
    fn read(&mut self, ctx: &egui::Context, file: PathBuf) {
        self.open_task = Some(Task::new(ctx, move || {
            let d = std::fs::read(&file).with_context(|| format!("cannot read {}", file.display()))?;
            Ok((Setup::parse(&d)?, file))
        }));
    }
}
impl Kit {
    /// After another scene took the place of the last one.
    fn opened(&mut self) {
        self.timeline.fit();
        self.picked.clear();
        self.main = None;
        let s = &mut self.scene;
        (s.staged, s.views, s.through, s.spin, s.focus) = (None, [None; 2], false, [0; 2], None);
        (s.drag, s.menu, s.form, s.way_task, s.copy_task, s.move_task) = (None, None, None, None, None, None);
        s.stale = true;
    }
}

impl App {
    pub(in crate::gui) fn scene_page(&mut self, ui: &mut egui::Ui, cache: &Arc<Cache>) {
        let ctx = ui.ctx().clone();
        self.scene_begin(&ctx, cache);
        self.scene_arrivals();
        let filming = self.kit.scene.film.is_some();
        if filming {
            // Nothing is changed while it is saved.
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_))));
            ui.disable();
        } else {
            self.scene_keys(&ctx);
            Timeline::advance(&mut self.kit, ctx.input(|i| i.stable_dt.min(0.25)) as f64);
        }
        let frame = egui::Frame::new().inner_margin(egui::Margin { bottom: 6, ..Default::default() });
        egui::Panel::top("scene tools").show_separator_line(false).frame(frame).show(ui, |ui| self.scene_tools(ui, cache));
        self.timeline_panel(ui);
        self.objects_panel(ui);
        egui::CentralPanel::no_frame().show(ui, |ui| self.scene_picture(ui, cache));
        if !filming {
            self.film_window(&ctx);
        }
    }

    /// Reads what is needed for the place of the scene.
    fn scene_begin(&mut self, ctx: &egui::Context, cache: &Arc<Cache>) {
        if self.kit.scene.cache.as_ref().is_none_or(|c| !Arc::ptr_eq(c, cache)) {
            if self.kit.scene.cache.is_some() {
                self.kit.scene.reset();
            }
            self.kit.scene.cache = Some(cache.clone());
        }
        // The world of the map, if somebody was there.
        let near = self.map.street.as_ref().or(self.map.rest.as_ref().map(|r| &r.0)).and_then(|s| s.land.known()).filter(|w| Arc::ptr_eq(&w.c, cache)).cloned();
        let clothes = if let Some(Ok(w)) = &self.dress.wardrobe { Some(w.clone()) } else { None };
        let (persist, quality, map) = (self.persist, self.settings.quality, (self.map.mid, self.map.level));
        let Kit { scene: s, setup, .. } = &mut self.kit;
        if s.land.world.is_none() && let Some(w) = near {
            s.land.world = Some(Ok(w));
        }
        s.land.prepare(ctx, cache, quality);
        if s.marks.is_none() && s.marks_task.is_none() && !s.unmarked {
            let c = cache.clone();
            s.marks_task = Some(Task::new(ctx, move || Marks::load(&c)));
        }
        if !std::mem::replace(&mut s.begun, true) && persist && s.look.reopen && *setup == Setup::default() && let Some(p) = s.look.last.clone().filter(|p| p.is_file()) {
            s.read(ctx, p);
        }
        let Some(world) = s.land.known().cloned() else { return };
        let stage = matches!(setup.place, Place::Stage(_));
        if s.stock.as_ref().is_none_or(|t| t.stage != stage) {
            let t = Stock::new(world.clone(), stage);
            if let Some(c) = clothes {
                t.lend(c);
            }
            s.clip = Some(Arc::new(if stage { Clip::stage() } else { Clip::new(world.clone()) }));
            (s.stock, s.stale) = (Some(Arc::new(t)), true);
            (s.actors, s.sprites) = (vec![], vec![]);
        }
        if s.staged != Some(stage) {
            if let Some(old) = s.staged.replace(stage) {
                s.views[old as usize] = Some(s.view);
            }
            (s.focus, s.under, s.land.air) = (None, None, None);
            let own = if let Place::World(v) = setup.place { Some(v).filter(|v| v.wide > 0.0) } else { Some(front()) };
            match s.views[stage as usize].or(own) {
                Some(v) => s.view = v,
                None => {
                    s.view = View { wide: WIDE[1], pitch: -0.35, ..Default::default() };
                    s.fly_to(ctx, map.0, map.1);
                }
            }
        }
        let Place::Stage(want) = &setup.place else { return };
        if let Some(Ok(f)) = take(&mut s.stage_task) {
            s.stage = Some(f);
        }
        if s.stage.as_ref().is_none_or(|f| f.0 != *want) && s.stage_task.is_none() {
            let (want, c) = (want.clone(), cache.clone());
            s.stage_task = Some(Task::new(ctx, move || {
                let mut b = world.stage(&want);
                let sky = want.sky.and_then(|m| Sky::dome(&c, m, 512).ok()).map(Arc::new);
                if let Some(s) = &sky {
                    b.air.fog = horizon(s);
                }
                Ok((want, Arc::new(b), sky))
            }));
        }
    }
    /// Takes what is ready.
    fn scene_arrivals(&mut self) {
        let mut say: Vec<(String, bool)> = vec![];
        let k = &mut self.kit;
        let s = &mut k.scene;
        match take(&mut s.marks_task) {
            Some(Ok(m)) => s.marks = Some(Arc::new(m)),
            Some(Err(e)) => {
                s.unmarked = true;
                say.push((format!("Hitsplats and signs cannot be read: {e:#}"), true));
            }
            None => {}
        }
        if let Some(l) = take(&mut s.lists_task) {
            s.lists = Some(l);
        }
        match take(&mut s.fly_task) {
            Some(Ok(to)) => s.look_at(to, 8.0 * TILE),
            Some(Err(e)) => say.push((format!("{e:#}"), true)),
            None => {}
        }
        if let Some((actor, level, t)) = &s.way_task && let Some(r) = t.poll() {
            let (actor, level) = (*actor, *level);
            s.way_task = None;
            if let Ok(Ok(Some(way))) = r {
                k.settle();
                timeline::add_steps(k, actor, level, way);
                k.settle();
            } else {
                say.push(("There is no way to walk there. Closed doors stay closed. \"How it goes\" in the right-click menu has a way through everything".into(), true));
            }
        }
        match take(&mut k.scene.move_task) {
            Some(Ok((place, by, up, level))) => {
                k.settle();
                k.edit("place", |s| {
                    edit::shift_all(s, by, up, level);
                    s.place = place;
                });
                k.settle();
            }
            Some(Err(e)) => say.push((format!("{e:#}"), true)),
            None => {}
        }
        match take(&mut k.scene.copy_task) {
            Some(Ok(a)) => drop(k.add_actor(a)),
            Some(Err(e)) => say.push((format!("This cannot be copied: {e:#}"), true)),
            None => {}
        }
        for (t, e) in say {
            self.say(t, e);
        }
    }
    /// Files that were read, written or chosen, whatever page is open.
    pub(in crate::gui) fn scene_files(&mut self, ctx: &egui::Context) {
        let k = &mut self.kit;
        match take(&mut k.scene.open_task) {
            // Changed since the file was asked for.
            Some(Ok((setup, file))) if k.changed() && k.scene.dropped.take().as_ref() != Some(&k.setup) => k.scene.ask = Some(Next::Show(Arc::new(setup), file)),
            Some(Ok((setup, file))) => self.scene_next(Next::Show(Arc::new(setup), file)),
            Some(Err(e)) => self.say(format!("Not opened: {e:#}"), true),
            None => {}
        }
        if let Some(r) = self.kit.scene.write_task.as_ref().and_then(|t| t.poll()) {
            self.scene_written(r);
        }
        if let Some((w, t)) = &self.kit.scene.wanted && let Some(p) = t.poll() {
            let (open, film) = (matches!(w, Wanted::Open), matches!(w, Wanted::Film));
            self.kit.scene.wanted = None;
            match p.ok().flatten() {
                Some(p) if film => self.start_film(p),
                Some(p) if open => self.kit.scene.read(ctx, p),
                Some(p) => self.save_scene(p),
                None => self.kit.scene.after = None,
            }
        }
        if let Some((n, what)) = self.kit.scene.soon {
            self.kit.scene.soon = (n > 0).then(|| (n - 1, what));
            match what {
                _ if n > 0 => ctx.request_repaint(),
                Hot::Open => self.scene_want(Next::Open(None)),
                _ => drop(self.save_or_ask(matches!(what, Hot::SaveAs))),
            }
        }
        // It may have been stopped while another page is open.
        self.film_step(None);
        self.scene_question(ctx);
    }
    fn scene_written(&mut self, r: Result<(u64, Result<(Setup, PathBuf)>), ()>) {
        let k = &mut self.kit;
        k.scene.write_task = None;
        let later = k.scene.later.take().filter(|l| l.0 == k.no);
        let mut after = None;
        match r.unwrap_or_else(|_| (k.no, Err(anyhow::anyhow!("an internal error stopped this")))) {
            (no, Ok((setup, file))) => {
                if no == k.no {
                    // It may have changed while it was written.
                    k.mark_saved(file.clone());
                    k.saved = setup;
                    after = k.scene.after.take_if(|_| later.is_none());
                }
                k.scene.look.last = Some(file.clone());
                self.say(format!("Saved {}", file.display()), false);
            }
            (_, Err(e)) => {
                k.scene.after = k.scene.after.take().filter(|_| later.is_some());
                self.say(format!("Not saved: {e:#}"), true);
            }
        }
        if let Some((_, f)) = later {
            self.save_scene(f);
        }
        if let Some(n) = after {
            self.scene_next(n);
        }
    }

    // -------------------------------------------------------------- files

    fn save_scene(&mut self, mut file: PathBuf) {
        if file.extension().is_none_or(|e| !e.eq_ignore_ascii_case(SCENE)) {
            file.as_mut_os_string().push(format!(".{SCENE}"));
            if file.exists() {
                // The dialog asked about the name as it was typed.
                self.kit.scene.ask = Some(Next::Replace(false, file));
                return;
            }
        }
        let k = &mut self.kit;
        if k.scene.write_task.is_some() {
            k.scene.later = Some((k.no, file));
            return;
        }
        // It begins there when it is opened again.
        if let Place::World(v) = &mut k.setup.place && k.scene.staged == Some(false) {
            *v = k.scene.view;
        }
        let s = k.setup.clone();
        let no = k.no;
        k.scene.write_task = Some(Task::new(&self.ctx, move || {
            (no, s.save().and_then(|d| write_safely(&file, &d)).map(|_| (s, file)))
        }));
    }
    /// Saves into its file, or asks for one. False when that is not possible now.
    fn save_or_ask(&mut self, other: bool) -> bool {
        match self.kit.file.clone().filter(|_| !other) {
            Some(f) => self.save_scene(f),
            None if !self.persist => {
                self.say("Would ask where to save the scene", false);
                return false;
            }
            None if self.kit.scene.wanted.is_some() => {
                self.say("Not saved: another window that asks for a file is still open. Close that one first", true);
                return false;
            }
            None => {
                let name = self.kit.file.as_ref().and_then(|f| Some(f.file_name()?.to_string_lossy().into_owned())).unwrap_or(format!("scene.{SCENE}"));
                self.kit.scene.wanted = Some((Wanted::Save, dialog(&self.ctx, move || crate::sys::dialog::save(&name, Some(("Scene", SCENE))))));
            }
        }
        true
    }
    /// Does it at once, or asks first what to do with unsaved changes.
    fn scene_want(&mut self, n: Next) {
        if self.kit.changed() { self.kit.scene.ask = Some(n) } else { self.scene_next(n) }
    }
    fn scene_next(&mut self, n: Next) {
        if let Next::Open(_) = n {
            self.kit.scene.dropped = Some(self.kit.setup.clone());
        }
        match n {
            Next::New => {
                // In a place of the same kind.
                let place = match &self.kit.setup.place {
                    Place::World(_) => Place::World(self.kit.scene.view),
                    p => p.clone(),
                };
                self.kit.open(Setup { place, ..Default::default() }, None);
                self.kit.opened();
            }
            Next::Quit(l) => {
                self.kit.scene.given.push(l);
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Next::Replace(true, p) => self.start_film(p),
            Next::Replace(false, p) => self.save_scene(p),
            Next::Show(s, file) => {
                self.kit.open(Arc::unwrap_or_clone(s), Some(file.clone()));
                self.kit.opened();
                self.kit.scene.look.last = Some(file);
            }
            Next::Open(Some(p)) => self.kit.scene.read(&self.ctx, p),
            Next::Open(None) if !self.persist => self.say("Would ask which scene to open", false),
            Next::Open(None) if self.kit.scene.wanted.is_some() => {}
            Next::Open(None) => self.kit.scene.wanted = Some((Wanted::Open, dialog(&self.ctx, || crate::sys::dialog::open(Some(("Scene", SCENE)))))),
        }
    }
    /// Closing the window: asks first about what would be lost. Trying it again closes it anyway.
    pub(in crate::gui) fn scene_leave(&mut self) {
        let (k, s) = (&self.kit, &self.kit.setup);
        let scene = k.changed() && (k.file.is_some() || !s.actors.is_empty() || !s.forged.is_empty() || !s.camera.is_empty());
        let all = [(Lost::Film, k.scene.film.is_some()), (Lost::Scene, scene), (Lost::Anvil, k.anvil.unsaved())];
        let Some((l, _)) = all.into_iter().find(|(l, there)| *there && !k.scene.given.contains(l)) else { return };
        if k.scene.ask == Some(Next::Quit(l)) {
            return;
        }
        self.ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        // Not one from an earlier question.
        self.kit.scene.after = None;
        self.kit.scene.ask = Some(Next::Quit(l));
    }
    fn scene_question(&mut self, ctx: &egui::Context) {
        let Some(next) = self.kit.scene.ask.clone() else { return };
        let (title, text, buttons) = match &next {
            Next::Quit(Lost::Film) => ("Stop the film?", "It is still being saved. Closing the program stops it, and nothing of it stays.".into(), &["Stop and close", "Cancel"][..]),
            Next::Quit(Lost::Anvil) => ("Leave the model anvil?", "It has parts that were not forged yet. Closing the program throws them away.".into(), &["Close anyway", "Cancel"][..]),
            Next::Replace(_, f) => ("Replace this file?", format!("{} is there already.", f.display()), &["Replace", "Cancel"][..]),
            _ => ("Save this scene first?", "It has changes that are not saved yet.".into(), &["Save", "Do not save", "Cancel"][..]),
        };
        let mut done = None;
        let m = egui::Modal::new(egui::Id::unique("unsaved scene")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.label(RichText::new(title).strong().size(16.0));
            ui.add_space(4.0);
            ui.label(text);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                for name in buttons {
                    if ui.button(*name).clicked() {
                        done = Some(*name);
                    }
                }
            });
        });
        if m.should_close() {
            done = done.or(Some("Cancel"));
        }
        let Some(done) = done else { return };
        self.kit.scene.ask = None;
        match done {
            "Save" => {
                if self.save_or_ask(false) {
                    self.kit.scene.after = Some(next);
                }
            }
            "Cancel" => {
                self.kit.scene.after = None;
                self.kit.scene.given.clear();
            }
            _ => self.scene_next(next),
        }
    }

    // -------------------------------------------------------------- tools

    fn scene_tools(&mut self, ui: &mut egui::Ui, cache: &Arc<Cache>) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            ui.spacing_mut().button_padding.x = 8.0;
            if ui.add(small("New")).on_hover_text("An empty scene").clicked() {
                self.scene_want(Next::New);
            }
            let last = self.kit.scene.look.last.clone().filter(|l| Some(l) != self.kit.file.as_ref());
            let r = ui.add(small("Open")).on_hover_text("Open a saved scene (Ctrl+O). Right-click for more");
            if r.clicked() {
                self.scene_want(Next::Open(None));
            }
            r.context_menu(|ui| {
                if let Some(l) = last && ui.button(format!("Open {}", l.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()))).clicked() {
                    self.scene_want(Next::Open(Some(l)));
                }
                ui.checkbox(&mut self.kit.scene.look.reopen, "Open the last scene again at the start");
            });
            let file = self.kit.file.as_ref().map_or("It has no file yet".into(), |f| f.display().to_string());
            if ui.add(small(if self.kit.changed() { "Save •" } else { "Save" })).on_hover_text(format!("{file}\nSave with Ctrl+S")).clicked() {
                self.save_or_ask(false);
            }
            if ui.add(small("Save as")).on_hover_text("Into another file (Ctrl+Shift+S)").clicked() {
                self.save_or_ask(true);
            }
            if ui.add_enabled(self.kit.can_undo(), small("⟲")).on_hover_text("Undo (Ctrl+Z)").clicked() {
                self.kit.undo();
            }
            if ui.add_enabled(self.kit.can_redo(), small("⟳")).on_hover_text("Redo (Ctrl+Y)").clicked() {
                self.kit.redo();
            }
            ui.separator();
            let stage = matches!(self.kit.setup.place, Place::Stage(_));
            for (on, name, tip) in [(false, "World", "The scene plays in the world of the game. Everybody goes to the place that was seen there last"), (true, "Empty stage", "The scene plays on an empty floor. Everybody goes to its middle")] {
                if ui.add(egui::Button::selectable(stage == on, name).min_size(vec2(28.0, 26.0))).on_hover_text(tip).clicked() && stage != on {
                    let Kit { scene, setup, .. } = &mut self.kit;
                    scene.change_place(&self.ctx, setup, on, (self.map.mid, self.map.level));
                }
            }
            if stage { self.stage_tools(ui, cache) } else { self.goto_tool(ui) }
            ui.separator();
            self.view_menu(ui);
            self.camera_menu(ui);
            if !self.kit.setup.camera.is_empty() {
                ui.toggle_value(&mut self.kit.scene.through, "Scene camera").on_hover_text("Looks through the camera of the scene, as the film will have it. Flying around turns this off");
            }
            ui.separator();
            if ui.add(small("Picture")).on_hover_text("Save what is seen now as a PNG").clicked() {
                self.kit.scene.snap = true;
            }
            let film = egui::Button::new(RichText::new("Save film").color(accent(ui))).min_size(vec2(28.0, 26.0));
            if ui.add(film).on_hover_text("The scene as MP4 or GIF").clicked() {
                let end = crate::kit::play::length(&self.kit.setup, self.kit.facts());
                self.kit.playing = false;
                let s = &mut self.kit.scene;
                s.form = if s.form.is_some() { None } else { Some([0.0, end]) };
            }
        });
    }
    /// Ground, sky and colour of the stage.
    fn stage_tools(&mut self, ui: &mut egui::Ui, cache: &Arc<Cache>) {
        let Place::Stage(old) = &self.kit.setup.place else { return };
        let mut st = old.clone();
        let s = &mut self.kit.scene;
        let mut want = false;
        menu(ui, "Floor", "The floor of the stage", |ui| {
            if ui.selectable_label(st.bare, "No floor at all").clicked() {
                (st.ground, st.bare) = (None, true);
            }
            if ui.selectable_label(!st.bare && st.ground.is_none(), "Plain, in the colour").clicked() {
                (st.ground, st.bare) = (None, false);
            }
            want = s.lists.is_none();
            let all = s.lists.as_ref().map(|l| l.as_ref().map(|l| l.0.iter().map(|g| (g.material, &g.name[..])).collect()));
            if let Some(g) = choose(ui, &mut s.find, all, st.ground) {
                (st.ground, st.bare) = (Some(g), false);
            }
        });
        menu(ui, "Sky", "What is behind the stage", |ui| {
            if ui.selectable_label(st.sky.is_none(), "None, only the colour").clicked() {
                st.sky = None;
            }
            want = s.lists.is_none();
            let all = s.lists.as_ref().map(|l| l.as_ref().map(|l| l.1.iter().map(|g| (g.model, &g.name[..])).collect()));
            if let Some(g) = choose(ui, &mut s.find, all, st.sky) {
                st.sky = Some(g);
            }
        });
        if want && s.lists_task.is_none() {
            let c = cache.clone();
            s.lists_task = Some(Task::new(ui.ctx(), move || Ok((grounds(&c)?, skies(&c)?))));
        }
        ui.color_edit_button_srgb(&mut st.colour).on_hover_text("Colour of a plain floor, and of what is behind the stage without a sky");
        for (colour, name) in [([0, 177, 64], "Green screen"), ([0, 71, 187], "Blue screen"), ([0, 0, 0], "Black"), ([255, 255, 255], "White")] {
            let (r, resp) = ui.allocate_exact_size(vec2(17.0, 26.0), Sense::click());
            let edge = if resp.hovered() { ACCENT } else { ui.visuals().weak_text_color() };
            ui.painter().rect(Rect::from_center_size(r.center(), vec2(16.0, 16.0)), 3.0, Color32::from_rgb(colour[0], colour[1], colour[2]), egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
            if resp.on_hover_text(format!("{name}: only this colour, without ground and sky")).clicked() {
                st = Stage { colour, ground: None, sky: None, bare: st.bare };
            }
        }
        if matches!(&self.kit.setup.place, Place::Stage(o) if *o != st) {
            self.kit.edit("stage", |s| s.place = Place::Stage(st));
        }
    }
    fn goto_tool(&mut self, ui: &mut egui::Ui) {
        let (mid, level) = (self.map.mid, self.map.level);
        let s = &mut self.kit.scene;
        if !egui::Popup::is_any_open(ui.ctx()) {
            s.goto = [s.view.eye[0], s.view.eye[2]].map(|v| (v / TILE).floor());
        }
        menu(ui, "Go to", "Fly to another place of the world", |ui| {
            ui.set_width(230.0);
            ui.horizontal(|ui| {
                for (i, sign, most) in [(0, "x ", 8190.0), (1, "y ", 16382.0)] {
                    ui.add(egui::DragValue::new(&mut s.goto[i]).prefix(sign).range(1.0..=most).max_decimals(0));
                }
                if ui.button("Go").clicked() {
                    s.fly_to(ui.ctx(), s.goto.map(|v| v + 0.5), 0);
                    ui.close();
                }
            });
            if ui.button("To the middle of the world map").on_hover_text("Where the World map page is now").clicked() {
                s.fly_to(ui.ctx(), mid, level);
                ui.close();
            }
        });
    }
    fn view_menu(&mut self, ui: &mut egui::Ui) {
        let world = !self.kit.scene.on_stage();
        let l = &mut self.kit.scene.look;
        menu(ui, "View", "What is shown in the picture", |ui| {
            ui.set_width(250.0);
            ui.checkbox(&mut l.overlays, "Marks (H)").on_hover_text("None of these are in films");
            ui.add_enabled_ui(l.overlays, |ui| {
                ui.indent("marks", |ui| {
                    ui.checkbox(&mut l.names, "Names");
                    ui.checkbox(&mut l.rings, "Rings around chosen actors");
                    ui.checkbox(&mut l.paths, "Paths and steps");
                    ui.checkbox(&mut l.camera, "Way of the camera");
                    ui.checkbox(&mut l.tile, "Tile under the mouse");
                    ui.checkbox(&mut l.coordinates, "Coordinates");
                });
            });
            ui.checkbox(&mut l.signs, "Texts, hitsplats and signs").on_hover_text("Above the heads. Films always have them");
            ui.separator();
            ui.checkbox(&mut l.shadows, "Shadows");
            ui.add_enabled(l.shadows, egui::Slider::new(&mut l.shade, 28..=200).text("Tiles with shadows"));
            if world {
                ui.add(egui::Slider::new(&mut l.distance, 24..=200).text("Tiles in sight"));
                ui.checkbox(&mut l.people, "People of the world");
                ui.checkbox(&mut l.quests, "What is only there during quests");
                ui.checkbox(&mut l.idle, "The world moves").on_hover_text("Its people and things move. Needs more of the graphics card");
            }
        });
    }
    fn camera_menu(&mut self, ui: &mut egui::Ui) {
        let mut key = false;
        let s = &mut self.kit.scene;
        menu(ui, "Camera", "How one flies through the scene", |ui| {
            ui.set_width(270.0);
            if ui.button("Add a camera keyframe (Ctrl+Q)").on_hover_text("From what is seen now, at the time shown").clicked() {
                key = true;
            }
            ui.separator();
            ui.label(RichText::new("Tiles each second (keys 1, 2 and 3)").weak());
            ui.horizontal(|ui| {
                for i in 0..3 {
                    ui.selectable_value(&mut s.look.speed, i, format!("{}", i + 1));
                    ui.add(egui::DragValue::new(&mut s.look.speeds[i]).range(0.2..=400.0).speed(0.2).max_decimals(1));
                }
            });
            ui.label(RichText::new("Goes around by itself").weak());
            ui.horizontal(|ui| {
                for (n, by, sign, tip) in [(0, -1, "⬅", "To the left"), (0, 1, "➡", "To the right"), (1, 1, "⬆", "Up"), (1, -1, "⬇", "Down")] {
                    if ui.add(egui::Button::selectable(s.spin[n] == by, sign).min_size(vec2(28.0, 26.0))).on_hover_text(format!("{tip}, around the chosen actor or what is in the middle. Click again to stop")).clicked() {
                        s.spin[n] = if s.spin[n] == by { 0 } else { by };
                        s.focus = None;
                    }
                }
                ui.add(egui::DragValue::new(&mut s.look.spin).range(1.0..=360.0).suffix("° each s"));
            });
            ui.separator();
            ui.label(RichText::new("Drag to look, W A S D and Q E to fly, Shift is faster. The wheel goes closer, with Ctrl it zooms. Drag with the middle button to go around.").weak().size(12.5));
        });
        if key {
            timeline::add_key(&mut self.kit, None, Track::Camera);
        }
    }

    // -------------------------------------------------------------- picture

    /// Moves the free view with the mouse, the keyboard and the controller.
    fn scene_fly(&mut self, ui: &egui::Ui, resp: &egui::Response, lens: &Lens, dt: f32) {
        let typing = ui.memory(|m| m.focused().is_some()) || self.kit.scene.ask.is_some();
        let pad = self.pad.now.clone();
        let mut st = Steer::read(ui, &pad, !typing, dt);
        st.go[2] += pad.triggers[1] - pad.triggers[0];
        let main = self.kit.main;
        let s = &mut self.kit.scene;
        // With Shift the arrows belong to the timeline.
        if ui.input(|i| i.modifiers.shift) {
            st.spin = 0.0;
        }
        let mut v = s.eyes();
        let before = v;
        if st.go != [0.0; 3] {
            let [ahead, right, _] = card::Look::axes(v.yaw, v.pitch);
            fly(&mut v.eye, [ahead, right], st.go, s.look.speeds[s.look.speed.min(2)] * TILE * st.fast * dt);
            s.focus = None;
        }
        let turn = dt * 2.6 * (v.wide / WIDE[1]).min(1.0);
        v.yaw += st.spin + pad.right[0] * turn;
        v.pitch += pad.right[1] * turn * 0.7;
        if resp.hovered() {
            let (wheel, zoom) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta()));
            if zoom != 1.0 {
                v.wide = (v.wide / zoom).clamp(WIDE[0], WIDE[2]);
            } else if wheel != 0.0 && let Some(p) = resp.hover_pos() {
                // Towards what is under the mouse, slower when it is near.
                let way = lens.ray(p);
                let far = s.meets(v.eye, way, s.far()).map_or(12.0 * TILE, |h| length(minus(h.0, v.eye)));
                let by = (far * (1.0 - (-wheel * 0.003).exp())).clamp(-40.0 * TILE, 40.0 * TILE);
                v.eye = std::array::from_fn(|i| v.eye[i] + way[i] * by);
            }
        }
        let around = matches!(s.drag, Some(edit::Drag::Around));
        if around || s.spin != [0, 0] {
            if s.focus.is_none() {
                let ahead = card::Look::axes(v.yaw, v.pitch)[0];
                let main = main.and_then(|m| s.middle(m));
                s.focus = main.or_else(|| s.meets(v.eye, ahead, 60.0).map(|h| h.0)).or(Some(std::array::from_fn(|i| v.eye[i] + ahead[i] * 8.0 * TILE)));
            }
            // To go to the right one looks more to the left.
            let mut by = s.spin.map(|n| -n as f32 * s.look.spin.to_radians() * dt);
            if around {
                let d = resp.drag_delta() / resp.rect.height() * 4.0;
                by = [by[0] + d.x, by[1] - d.y];
            }
            if let Some(f) = s.focus {
                orbit(&mut v, f, by);
            }
        }
        if matches!(s.drag, Some(edit::Drag::Look)) {
            let d = resp.drag_delta() * (2.0 * v.wide / lens.r.height());
            (v.yaw, v.pitch) = (v.yaw - d.x, v.pitch + d.y);
        }
        if v == before {
            return;
        }
        (v.yaw, v.pitch) = (v.yaw.rem_euclid(2.0 * PI), v.pitch.clamp(-1.5, 1.5));
        if s.on_stage() {
            let side = |v: f32| v.clamp(-200.0 * TILE, 264.0 * TILE);
            v.eye = [side(v.eye[0]), v.eye[1].clamp(-20.0 * TILE, 200.0 * TILE), side(v.eye[2])];
        } else {
            inside(&mut v.eye);
        }
        (s.view, s.through) = (v, false);
        ui.ctx().request_repaint();
    }

    fn scene_picture(&mut self, ui: &mut egui::Ui, cache: &Arc<Cache>) {
        let ctx = ui.ctx().clone();
        let (all, resp) = ui.allocate_exact_size(ui.available_size().max(vec2(50.0, 50.0)), Sense::click_and_drag());
        // Not grey while everything else is.
        let paint = ctx.layer_painter(ui.layer_id()).with_clip_rect(all);
        paint.rect_filled(all, 0.0, Color32::from_rgb(12, 14, 18));
        let message = |text: &str| {
            let g = paint.layout(text.into(), FontId::proportional(15.0), Color32::WHITE, all.width() - 30.0);
            paint.galley(all.center() - g.size() / 2.0, g, Color32::WHITE);
        };
        self.kit.scene.blind = self.card.is_none() || !self.kit.scene.land.card.works();
        if self.card.is_none() {
            return message(if crate::sys::WEB { "This browser cannot draw the scene maker. Its console (F12) says why" } else { "The scene maker needs a graphics card with OpenGL 3.3" });
        }
        if !self.kit.scene.land.card.works() {
            if self.kit.scene.film.is_some() {
                // Most often there was no room for such a large picture.
                self.end_film(true);
                self.say("The graphics card could not draw this film. Try a smaller size", true);
                self.kit.scene.land.card.again();
            }
            return message("The graphics card cannot draw this scene");
        }
        let world = match &self.kit.scene.land.world {
            Some(Ok(w)) => w.clone(),
            Some(Err(e)) => return message(&format!("The world cannot be read: {e:#}")),
            None => return message("Getting ready..."),
        };
        let (dt, now) = ui.input(|i| (i.stable_dt.min(0.1), i.time));
        let got = self.kit.scene.land.card.picture.lock().unwrap_or_else(|e| e.into_inner()).take();
        self.film_step(got.as_ref());
        let own = self.kit.scene.film.as_ref().map(|f| (f.setup.clone(), f.tick()));
        let film = own.is_some();
        {
            let Kit { scene, setup, time, .. } = &mut self.kit;
            if let Some((_, t)) = &own {
                *time = *t;
            }
            scene.refresh(&ctx, own.as_ref().map_or(&*setup, |o| &o.0), *time);
        }
        if let Some(id) = self.kit.objects.visit.take() && let Some(m) = self.kit.scene.middle(id) {
            self.kit.scene.look_at(m, 7.0 * TILE);
        }
        // With the shape of a film when it is seen as one.
        let shape = self.kit.scene.film.as_ref().map_or(self.kit.scene.look.film.size, |f| f.how.size);
        let place = |s: &Scene| if film || s.through && s.state.camera.is_some() { letterbox(all, shape) } else { all };
        if !film {
            let lens = Lens::new(place(&self.kit.scene), self.kit.scene.eyes());
            self.scene_edit(ui, &resp, &lens, cache);
            self.scene_fly(ui, &resp, &lens, dt);
        }
        let quality = self.settings.quality;
        let s = &mut self.kit.scene;
        let r = place(s);
        let eyes = s.eyes();
        let (stage, far) = (s.on_stage(), s.far());
        let (mut air, mut sky, mut blocks, mut ready) = (Air::default(), None, vec![], false);
        if stage {
            if let Some((_, b, d)) = &s.stage {
                (air, sky, blocks, ready) = (b.air, d.clone(), vec![b.clone()], s.stage_task.is_none());
            }
        } else if s.fly_task.is_none() || !s.land.blocks.is_empty() {
            s.land.load(&ctx, &world, eyes.eye, far, far + 32.0);
            // A film has a time of its own.
            let dt = s.film.as_mut().map_or(dt, |f| f.pause());
            if s.land.weather(&ctx, &world, eyes.eye, None, dt) {
                ctx.request_repaint();
            }
            (air, sky, blocks, ready) = (s.land.air.unwrap_or_default(), s.land.heaven(), s.land.list().cloned().collect(), !s.land.busy());
        }
        if film {
            ctx.request_repaint();
        }
        if blocks.is_empty() {
            return message(if stage || s.land.busy() || s.fly_task.is_some() { "Getting ready..." } else { "There is nothing here" });
        }
        ready &= !s.stale && s.stock.as_ref().is_some_and(|t| !t.busy()) && !s.woke.load(Relaxed);
        let fast = quality == Quality::Fast && !film;
        let k = ctx.pixels_per_point() * if fast { 0.6 } else { 1.0 };
        let size = if film { shape.map(|v| v as usize) } else { crate::gpu::within([r.width(), r.height()].map(|v| ((v * k) as usize).max(1))) };
        let marks = s.marks.clone();
        let keep = if film {
            // The signs of the same moment.
            let whole = Lens::new(Rect::from_min_size(Pos2::ZERO, vec2(size[0] as f32, size[1] as f32)), eyes);
            let signs = overlay::signs(s, marks.as_deref(), &whole);
            ready && s.film.as_mut().is_some_and(|f| f.ask(signs))
        } else {
            ready && s.snap
        };
        let ahead = if stage { vec![] } else { s.land.ahead().cloned().collect() };
        let frame = card::Look {
            ahead,
            world,
            blocks,
            show: s.show(),
            without: None,
            actors: s.actors.clone(),
            sprites: s.sprites.clone(),
            eye: eyes.eye,
            yaw: eyes.yaw,
            pitch: eyes.pitch,
            wide: eyes.wide.max(0.01),
            air,
            sky,
            far: far * TILE,
            size,
            samples: if fast { 1 } else if quality == Quality::Best || film { 8 } else { 4 },
            shadows: s.look.shadows,
            mid: s.shaded(&eyes),
            shade: s.look.shade.clamp(28, 200) as f32 * TILE,
            idle: s.look.idle && !stage,
            seconds: if film { (s.time * TICK) as f32 } else { (now % 1000.0) as f32 },
            keep,
        };
        let (card, c, limit) = (s.land.card.clone(), ctx.clone(), s.limit.clone());
        let callback = eframe::egui_glow::CallbackFn::new(move |info, painter| {
            let gl = painter.gl();
            if limit.load(Relaxed) == 0 {
                let most = unsafe { gl.get_parameter_i32(glow::MAX_RENDERBUFFER_SIZE).min(gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE)) };
                limit.store(most.max(1) as u32, Relaxed);
            }
            let v = info.viewport_in_pixels();
            card.paint(gl, &frame, [v.left_px, v.from_bottom_px, v.width_px, v.height_px]);
            if card.unfinished() || card.preparing() || !card.works() || frame.idle || frame.keep {
                c.request_repaint();
            }
        });
        paint.add(egui::PaintCallback { rect: r, callback: Arc::new(callback) });
        let paint = paint.with_clip_rect(r);
        let lens = Lens::new(r, eyes);
        let signs = overlay::signs(s, marks.as_deref().filter(|_| film || s.look.signs), &lens);
        s.paint_signs(&ctx, &paint, &lens, &signs, now);
        if film {
            return;
        }
        if s.snap {
            ctx.request_repaint();
        }
        if let Some(mut img) = got.filter(|_| s.snap) {
            s.snap = false;
            let k = img.h as f32 / r.height();
            for (sign, at) in &signs {
                crate::kit::marks::burn(&mut img, sign, [(at[0] - r.left()) * k, (at[1] - r.top()) * k]);
            }
            self.save_file("scene.png".into(), move |_| img.png());
        }
        let s = &self.kit.scene;
        if s.look.overlays {
            overlay::paint(&paint, &self.kit, &lens, ACCENT);
            if s.look.coordinates {
                let tile = |p: [f32; 3]| format!("{}, {}", (p[0] / TILE).floor(), (p[2] / TILE).floor());
                let text = match s.under.as_ref().and_then(|u| u.2) {
                    Some(p) => format!("Tile {}", tile(p)),
                    None => format!("Camera at {}", tile(eyes.eye)),
                };
                street::label(&paint, r.left_bottom() + vec2(10.0, -10.0), Align2::LEFT_BOTTOM, text);
            }
        }
        let work = if !stage && s.land.missing > 0 {
            format!("Building the world, {} to go", s.land.missing)
        } else if s.way_task.is_some() {
            "Looking for a way".into()
        } else if s.copy_task.is_some() || s.stock.as_ref().is_some_and(|t| t.busy()) {
            "Reading models".into()
        } else {
            return;
        };
        street::label(&paint, r.right_top() + vec2(-10.0, 10.0), Align2::RIGHT_TOP, work);
    }

    // -------------------------------------------------------------- keys

    fn scene_keys(&mut self, ctx: &egui::Context) {
        if self.kit.scene.ask.is_some() {
            return;
        }
        // Who is meant by Delete: what the mouse was pressed on last.
        if let Some(p) = ctx.input(|i| i.pointer.press_origin().filter(|_| i.pointer.any_pressed())) && !egui::Popup::is_any_open(ctx) {
            self.kit.scene.here = self.kit.scene.rect.is_some_and(|r| r.contains(p)) || self.kit.objects.rect.is_some_and(|r| r.contains(p));
        }
        self.actor_keys(ctx, self.kit.scene.here);
        let hit = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        // The one with Shift first: the other one would take it.
        let all = [(Modifiers::COMMAND | Modifiers::SHIFT, Key::S, Hot::SaveAs), (Modifiers::COMMAND, Key::S, Hot::Save), (Modifiers::COMMAND, Key::O, Hot::Open)];
        let what = all.into_iter().find(|(m, k, _)| hit(*m, *k)).map(|x| x.2);
        let focus = ctx.memory(|m| m.focused());
        if let Some(w) = what {
            self.kit.scene.soon = Some((if focus.is_some() { 2 } else { 0 }, w));
            if let Some(id) = focus {
                ctx.memory_mut(|m| m.surrender_focus(id));
            }
            ctx.request_repaint();
        }
        if focus.is_some() {
            return;
        }
        if hit(Modifiers::COMMAND, Key::D) {
            self.kit.duplicate();
        }
        if hit(Modifiers::COMMAND, Key::Q) {
            timeline::add_key(&mut self.kit, None, Track::Camera);
        }
        for (i, k) in [Key::Num1, Key::Num2, Key::Num3].into_iter().enumerate() {
            if hit(Modifiers::NONE, k) {
                self.kit.scene.look.speed = i;
                self.say(format!("Flies {} tiles each second", self.kit.scene.look.speeds[i]), false);
            }
        }
        if hit(Modifiers::NONE, Key::H) {
            self.kit.scene.look.overlays ^= true;
        }
        if hit(Modifiers::SHIFT, Key::R) {
            self.turn_picked(-edit::EIGHTH);
        } else if hit(Modifiers::NONE, Key::R) {
            self.turn_picked(edit::EIGHTH);
        }
        let Some(main) = self.kit.main else { return };
        if hit(Modifiers::NONE, Key::Backspace) {
            self.cut_steps(main, false);
        }
        if hit(Modifiers::NONE, Key::F) && let Some(p) = self.kit.scene.under.as_ref().and_then(|u| u.2) {
            self.walk_to(main, self.kit.scene.level(p, true), edit::tile_of(p));
        }
    }

    /// Puts something into the scene in front of the eyes, chooses it and goes to the scene maker.
    pub(in crate::gui) fn add_to_scene(&mut self, source: Source, name: String) {
        let s = &self.kit.scene;
        let v = s.eyes();
        let (mut at, mut level, mut facing) = ([32, 32], 0, PI);
        if v.wide > 0.0 {
            let ahead = card::Look::axes(v.yaw, v.pitch)[0];
            let ground = s.meets(v.eye, ahead, 24.0).filter(|h| h.1.is_none_or(|h| h.normal[1] > 0.6));
            // So that the body is in the middle of the picture, not the feet.
            let near = |p: [f32; 3]| {
                let by = (450.0 / (-ahead[1]).max(0.1)).min(length(minus(p, v.eye)) * 0.7);
                [p[0] - ahead[0] * by, p[1], p[2] - ahead[2] * by]
            };
            let p = ground.map_or([v.eye[0] + v.yaw.sin() * 6.0 * TILE, v.eye[1], v.eye[2] + v.yaw.cos() * 6.0 * TILE], |h| near(h.0));
            (at, level) = (edit::tile_of(p), s.level(p, ground.is_some()));
            if s.on_stage() {
                at = at.map(|v| v.clamp(2, 61));
            }
            // Looks at who looks at it.
            facing = (((v.yaw + PI) / edit::EIGHTH).round() * edit::EIGHTH).rem_euclid(2.0 * PI);
        } else if let Place::World(_) = self.kit.setup.place {
            at = self.map.mid.map(|v| v as i32);
        }
        let used: HashSet<[i32; 2]> = self.kit.setup.actors.iter().map(|a| a.at.map(|v| v.floor() as i32)).collect();
        // The nearest free tile, first those beside it.
        let mut near: Vec<[i32; 2]> = (-9i32..=9).flat_map(|i| (-9i32..=9).map(move |j| [i, j])).collect();
        near.sort_by_key(|[i, j]| (i * i + j * j, j.abs(), -i));
        let free = near.into_iter().map(|d| [at[0] + d[0], at[1] + d[1]]).find(|t| !used.contains(t)).unwrap_or(at);
        self.kit.add_actor(Actor { name, source, at: free.map(|v| v as f32 + 0.5), level, facing, ..Default::default() });
        self.kit.scene.here = true;
        if self.page != Page::Scenes {
            self.go(Page::Scenes, None);
        }
    }
}
/// A list to choose from, with a search. Nothing is there yet while it is read.
fn choose(ui: &mut egui::Ui, find: &mut String, all: Option<Result<Vec<(u32, &str)>, &anyhow::Error>>, now: Option<u32>) -> Option<u32> {
    ui.set_width(250.0);
    ui.add(egui::TextEdit::singleline(find).hint_text("Find").desired_width(ui.available_width() - 8.0));
    let mut all = match all {
        None => {
            ui.spinner();
            return None;
        }
        Some(Err(e)) => {
            ui.label(format!("{e:#}"));
            return None;
        }
        Some(Ok(l)) => l,
    };
    let of = find.trim().to_lowercase();
    all.retain(|a| of.is_empty() || a.1.to_lowercase().contains(&of) || a.0.to_string() == of);
    let mut to = None;
    egui::ScrollArea::vertical().max_height(300.0).auto_shrink([false, true]).show_rows(ui, 22.0, all.len(), |ui, range| {
        for (id, name) in &all[range] {
            if ui.add_sized(vec2(ui.available_width() - 10.0, 22.0), egui::Button::selectable(now == Some(*id), *name).truncate()).clicked() {
                to = Some(*id);
            }
        }
    });
    to
}
