//! The world map: moved with the mouse, searched by name, and everything on it can be opened.
use super::pad::Now;
use gilrs::Button;
use super::street::Street;
use super::work::{Loader, Task, take};
use super::{App, Page, accent};
use crate::source::data_dir;
use crate::cache::{Cache, Kind};
use crate::map::{BELOW, Loc, Map, SIDE, SIZES, SURFACE};
use crate::places::Places;
use crate::routes::{self, Route};
use crate::wikimap::{self, WikiMap};
use crate::search::Query;
use anyhow::Result;
use eframe::egui::{self, Align2, Color32, FontId, Rect, RichText, Sense, pos2, vec2};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Square, level and place in the list of sizes.
pub(super) type Key = (u8, u8, u8, u8);
/// Pixels for one tile, when farthest and nearest.
const NEAR: [f32; 2] = [0.3, 48.0];
const WORLD: [f32; 2] = [128.0 * SIDE as f32, 200.0 * SIDE as f32];

/// Something the search can find.
struct Place {
    row: crate::cache::Row,
    what: What,
}
#[derive(Clone)]
enum What {
    /// Goes there, close enough to see about so many tiles.
    At(u32, u32, u8, f32),
    /// A map of its own, by its place in the list.
    Area(usize),
    /// Objects with one name, and how many stand on the map.
    Things(Vec<u32>, usize),
    /// The same for people, monsters and items on the ground.
    Others(Kind, Vec<u32>, usize),
}
/// What to put pins on.
enum Want {
    Objects(Vec<u32>),
    Others(Kind, Vec<u32>),
    /// These places, and the one to look at first.
    Places(Vec<routes::Place>, Option<routes::Place>),
}
struct Loaded {
    map: Arc<Map>,
    places: Vec<Place>,
    /// The same rows once more, as the search wants them.
    rows: Vec<crate::cache::Row>,
    /// Maps of their own that exist, in the order of their names.
    areas: Vec<usize>,
    others: Arc<Places>,
}
/// The map of the wiki, as soon as it is known which one.
struct Wiki {
    map: Arc<WikiMap>,
    tiles: Loader<wikimap::Key>,
    /// Something could not be fetched.
    failed: Arc<AtomicBool>,
}

pub struct MapView {
    loaded: Option<Result<Loaded>>,
    task: Option<Task<Result<Loaded>>>,
    pub(super) tiles: Option<Loader<Key>>,
    wiki: Option<Result<Wiki>>,
    wiki_task: Option<Task<Result<WikiMap>>>,
    /// When an entrance was clicked last.
    went: f64,
    /// How large it was painted last.
    pub size: egui::Vec2,
    /// The tile in the middle, and pixels for each tile.
    pub mid: [f32; 2],
    pub zoom: f32,
    pub level: u8,
    names: bool,
    find: String,
    /// The tile that was clicked and what is there.
    pub picked: Option<(u32, u32, Vec<Loc>)>,
    /// Where the things that were searched for stand.
    pub pins: Vec<(u32, u32, u8)>,
    pin_name: String,
    pin_task: Option<Task<Result<Vec<(u32, u32, u8)>>>>,
    pin: usize,
    /// Things to look for as soon as the map is there.
    next: Option<(String, Want)>,
    /// The place last asked for by a link.
    at: Option<u32>,
    pub menu: Option<Menu>,
    /// Standing in the world instead of looking from above.
    pub street: Option<Street>,
    /// The next click chooses where to stand.
    pub drop: bool,
    /// Was alone on the screen the last time.
    full: bool,
    /// On the way from the map into the world or back.
    pub flight: Option<super::street::Flight>,
    /// Whether there is such a way, or only a jump.
    pub glide: bool,
    /// The world of the last visit, or what is built while a place is chosen, and since when.
    pub rest: Option<(Street, f64)>,
    /// Squares that show the map until their world is there, on the way.
    pub holes: Vec<((u8, u8), f32)>,
}
/// The places an icon leads to, to choose from.
pub struct Menu {
    pos: egui::Pos2,
    /// What the map showed when it was opened.
    view: ([f32; 2], f32, u8),
    pub routes: Vec<Route>,
    find: String,
    /// Marked with a controller.
    pub at: Option<usize>,
}
impl Default for MapView {
    fn default() -> Self {
        Self {
            loaded: None,
            task: None,
            tiles: None,
            wiki: None,
            wiki_task: None,
            went: f64::MIN,
            size: vec2(780.0, 730.0),
            // Lumbridge, where everyone begins.
            mid: [3222.0, 3240.0],
            zoom: 3.0,
            level: 0,
            names: true,
            find: String::new(),
            picked: None,
            pins: vec![],
            pin_name: String::new(),
            pin_task: None,
            pin: 0,
            next: None,
            at: None,
            menu: None,
            street: None,
            drop: false,
            full: false,
            flight: None,
            glide: true,
            rest: None,
            holes: vec![],
        }
    }
}
impl MapView {
    pub fn busy(&self) -> bool {
        self.flight.is_some() || self.street.as_ref().is_some_and(|s| s.busy()) || self.task.is_some() || self.wiki_task.is_some() || self.wiki.as_ref().is_some_and(|w| w.as_ref().is_ok_and(|w| w.tiles.busy())) || self.pin_task.is_some() || self.tiles.as_ref().is_some_and(|t| t.busy())
    }
    pub fn map(&self) -> Option<&Arc<Map>> {
        self.loaded.as_ref()?.as_ref().ok().map(|l| &l.map)
    }
    fn look_at(&mut self, (x, y, level): (u32, u32, u8), zoom: f32) {
        self.street.iter_mut().for_each(|s| s.goto = true);
        self.mid = [x as f32 + 0.5, y as f32 + 0.5];
        self.level = level;
        self.zoom = zoom.clamp(NEAR[0], NEAR[1]);
        self.picked = self.map().map(|m| (x, y, m.at(x, y, level)));
    }
    #[cfg(test)]
    pub(super) fn look_for_test(&mut self, at: (u32, u32, u8)) {
        self.look_at(at, 4.0);
    }
    /// All of a map of its own.
    fn look_at_area(&mut self, i: usize) {
        let Some(a) = self.map().and_then(|m| m.areas.get(i)).cloned() else { return };
        self.street.iter_mut().for_each(|s| s.goto = true);
        let (mid, tiles) = a.view();
        self.zoom = (0.94 * (self.size.x / tiles[0]).min(self.size.y / tiles[1])).clamp(NEAR[0], 16.0);
        (self.mid, self.level, self.picked) = (mid, a.level, None);
    }
    /// The other side of the ground here: caves below, or the surface above.
    pub fn other_side(&self) -> Option<[f32; 2]> {
        let map = self.map()?;
        let below = self.mid[1] >= BELOW as f32;
        let y = if below { self.mid[1] - BELOW as f32 } else { self.mid[1] + BELOW as f32 };
        let ground = if below { y } else { self.mid[1] };
        (SURFACE.contains(&(ground as u32)) && map.squares.contains(&((self.mid[0] / SIDE as f32) as u8, (y / SIDE as f32) as u8))).then_some([self.mid[0], y])
    }
    /// This place was chosen by the program itself, not by a link.
    pub(super) fn seen(&mut self, at: u32) {
        self.at = Some(at);
    }
    /// Name and numbers of the place in the middle.
    pub(super) fn name_here(&self) -> String {
        let (x, y) = (self.mid[0] as u32, self.mid[1] as u32);
        match &self.loaded {
            Some(Ok(l)) => format!("{}   {x}, {y}", l.others.name((x, y, self.level))),
            _ => format!("{x}, {y}"),
        }
    }
    /// The town or dungeon here. Nothing where the map has no name close by.
    pub(super) fn place_here(&self) -> Option<&str> {
        let Some(Ok(l)) = &self.loaded else { return None };
        l.others.entered((self.mid[0] as u32, self.mid[1] as u32, self.level))
    }
    /// Leaves the map and stands on this tile.
    pub fn stand(&mut self, x: u32, y: u32) {
        let to = [x as f32 + 0.5, y as f32 + 0.5];
        self.flight = (self.glide && self.street.is_none()).then(|| super::street::Flight::down(self.mid, to, self.zoom));
        self.mid = to;
        (self.menu, self.picked) = (None, None);
        self.drop = false;
        if self.street.is_none() {
            self.street = Some(self.rest.take().map(|r| r.0.again()).unwrap_or_default());
        }
        self.street.iter_mut().for_each(|s| s.goto = true);
    }
    /// Back from the world to the map.
    pub fn leave(&mut self) {
        match (&mut self.flight, &mut self.street) {
            (Some(f), Some(_)) => f.turn(),
            (None, Some(s)) if self.glide && s.stands() => {
                s.lock = None;
                self.flight = Some(super::street::Flight::up(self.mid));
            }
            _ => {
                self.flight = None;
                self.rest = self.street.take().filter(|s| s.stands()).map(|s| (s, f64::MAX));
            }
        }
    }
    fn nearest(&self) -> Option<usize> {
        let far = |p: &(u32, u32, u8)| ((p.0 as f32 - self.mid[0]).powi(2) + (p.1 as f32 - self.mid[1]).powi(2)) as u64;
        (0..self.pins.len()).min_by_key(|i| far(&self.pins[*i]))
    }
    fn show_pin(&mut self, i: usize) {
        self.pin = i;
        if let Some(p) = self.pins.get(i) {
            self.look_at(*p, self.zoom.max(6.0));
        }
    }
}
/// A place as one number, as the game writes it.
pub fn pack(x: u32, y: u32, level: u8) -> u32 {
    (level as u32) << 28 | x << 14 | y
}
pub fn unpack(at: u32) -> (u32, u32, u8) {
    (at >> 14 & 0x3fff, at & 0x3fff, (at >> 28 & 3) as u8)
}

fn place(name: &str, what: What) -> Place {
    // Numbers are not searched for, they are places.
    Place { row: crate::cache::Row { id: u32::MAX, name: name.into(), find: name.to_lowercase(), ..Default::default() }, what }
}
fn load(c: Arc<Cache>) -> Result<Loaded> {
    let map = Arc::new(Map::new(c.clone())?);
    let mut places: Vec<Place> = vec![];
    let mut add = |name: &str, what: What| places.push(place(name, what));
    let areas: Vec<usize> = (0..map.areas.len()).filter(|i| map.squares.contains(&((map.areas[*i].x / 64) as u8, (map.areas[*i].y / 64) as u8))).collect();
    for i in &areas {
        add(&map.areas[*i].name, What::Area(*i));
    }
    let mut seen = std::collections::HashSet::new();
    for l in &map.labels {
        let s = &map.signs[&l.what];
        if !s.name.is_empty() && seen.insert((&s.name, l.x / 64, l.y / 64)) {
            add(&s.name, What::At(l.x, l.y, l.level, 160.0));
        }
    }
    // Of places with the same name the one on the surface comes first; copies for quests lie elsewhere.
    places.sort_by_key(|p| {
        let (x, y, level) = match p.what {
            What::At(x, y, level, _) => (x, y, level),
            What::Area(i) => (map.areas[i].x, map.areas[i].y, map.areas[i].level),
            What::Things(..) | What::Others(..) => return true,
        };
        !(level == 0 && (1920..4100).contains(&x) && (2500..4160).contains(&y))
    });
    let mut add = |name: &str, what: What| places.push(place(name, what));
    let mut by: BTreeMap<String, (Vec<u32>, usize)> = BTreeMap::new();
    for r in c.list(Kind::Object)?.iter().filter(|r| !r.name.is_empty()) {
        if let Some(n) = map.counts.get(&r.id) {
            let e = by.entry(r.name.clone()).or_default();
            e.0.push(r.id);
            e.1 += *n as usize;
        }
    }
    for (name, (ids, n)) in by {
        add(&name, What::Things(ids, n));
    }
    let others = Arc::new(Places::new(&c)?);
    for kind in [Kind::Npc, Kind::Item] {
        let mut by: BTreeMap<String, (Vec<u32>, usize)> = BTreeMap::new();
        for r in c.list(kind)?.iter().filter(|r| !r.name.is_empty()) {
            let n = others.of(&c, kind, r.id)?.at.len();
            if n > 0 {
                let e = by.entry(r.name.clone()).or_default();
                e.0.push(r.id);
                e.1 += n;
            }
        }
        for (name, (ids, n)) in by {
            add(&name, What::Others(kind, ids, n));
        }
    }
    let rows = places.iter().map(|p| p.row.clone()).collect();
    Ok(Loaded { map, places, rows, areas, others })
}

impl App {
    /// Shows where objects stand.
    #[cfg(test)]
    pub(super) fn find_on_map(&mut self, name: String, ids: Vec<u32>) {
        self.map.next = Some((name, Want::Objects(ids)));
        self.go(Page::Map, None);
    }
    /// Pins on these places, looking at one of them or at the nearest.
    pub(super) fn show_places(&mut self, name: String, all: Vec<routes::Place>, first: Option<routes::Place>) {
        self.map.next = Some((name, Want::Places(all, first)));
        self.go(Page::Map, None);
    }

    pub(super) fn map_page(&mut self, ui: &mut egui::Ui, cache: &Arc<Cache>) {
        let ctx = ui.ctx().clone();
        let mut m = std::mem::take(&mut self.map);
        if m.loaded.is_none() && m.task.is_none() {
            let c = cache.clone();
            m.task = Some(Task::new(&ctx, move || load(c)));
        }
        if let Some(r) = take(&mut m.task) {
            if let Ok(l) = &r {
                let map = l.map.clone();
                m.tiles = Some(Loader::new(&ctx, "map", 4, move |(x, y, level, size): Key| map.draw((x, y), level, SIZES[size as usize]).ok()));
            }
            m.loaded = Some(r);
        }
        if let Some(t) = &mut m.tiles {
            t.update(&ctx);
        }
        if self.settings.wiki_map && m.wiki.is_none() && m.wiki_task.is_none() {
            m.wiki_task = Some(Task::new(&ctx, || WikiMap::new(data_dir().join("wiki map"))));
        }
        if let Some(r) = take(&mut m.wiki_task) {
            m.wiki = Some(r.map(|w| {
                let (map, failed) = (Arc::new(w), Arc::new(AtomicBool::new(false)));
                let (w, f) = (map.clone(), failed.clone());
                let draw = move |k| w.draw(k).map_err(|_| f.store(true, Relaxed)).ok();
                Wiki { map, tiles: Loader::new(&ctx, "wiki map", 4, draw), failed }
            }));
        }
        if let Some(Ok(w)) = &mut m.wiki {
            w.tiles.update(&ctx);
        }
        if let Some(r) = take(&mut m.pin_task) {
            m.pins = r.unwrap_or_default();
            if m.pins.is_empty() {
                self.say(format!("{} does not stand anywhere on the map", m.pin_name), false);
            }
            if let Some(i) = m.nearest() {
                m.show_pin(i);
            }
        }
        if let (Some(map), true) = (m.map().cloned(), m.next.is_some()) {
            let (name, want) = m.next.take().unwrap();
            m.pin_name = name;
            m.pins.clear();
            m.pin_task = None;
            match want {
                Want::Objects(ids) => m.pin_task = Some(Task::new(&ctx, move || Ok(map.places(&ids)))),
                Want::Others(kind, ids) => {
                    let (c, others) = (cache.clone(), m.loaded.as_ref().and_then(|l| l.as_ref().ok()).map(|l| l.others.clone()));
                    m.pin_task = Some(Task::new(&ctx, move || {
                        let w = others.map_or_else(|| Places::new(&c).map(Arc::new), Ok)?;
                        let mut all = vec![];
                        for id in ids {
                            all.extend(w.of(&c, kind, id)?.at);
                        }
                        all.sort();
                        all.dedup();
                        Ok(all)
                    }));
                }
                Want::Places(all, first) => {
                    m.pins = all;
                    let i = first.and_then(|f| m.pins.iter().position(|p| *p == f)).or_else(|| m.nearest());
                    if let Some(i) = i {
                        m.show_pin(i);
                    }
                }
            }
        }
        // A link to a place, also when going back in the history.
        let asked = self.selected();
        if m.at != asked && m.map().is_some() {
            m.at = asked;
            if let Some(at) = asked {
                m.look_at(unpack(at), m.zoom.max(4.0));
            }
        }
        m.glide = self.settings.street.glide;
        self.map_pad(&mut m);
        let mut save = false;
        let full = self.full.is_some();
        if full && !std::mem::replace(&mut m.full, full) {
            m.picked = None;
        }
        m.full = full;
        let mut bar = |ui: &mut egui::Ui| {
            self.header(ui);
            ui.add_space(4.0);
            let on = m.street.is_some();
            let tip = if on { "Back to the map" } else { "Stand anywhere in the world and look around: click this and then a place on the map" };
            if ui.add_enabled(m.map().is_some(), egui::Button::selectable(on || m.drop, "Street view")).on_hover_text(tip).clicked() {
                if on {
                    m.leave();
                } else {
                    m.drop = !m.drop;
                }
            }
            if !on {
                ui.separator();
            }
            for (wiki, name, tip) in [(false, "Game", "Drawn from the game on this computer, in the style of the map in the game"), (true, "Wiki", "The detailed map of the RuneScape Wiki. The parts you look at are downloaded and kept.")] {
                if on {
                    break;
                }
                if ui.selectable_label(self.settings.wiki_map == wiki, name).on_hover_text(tip).clicked() {
                    self.settings.wiki_map = wiki;
                }
            }
            if !on {
                ui.separator();
            }
            let other = m.other_side();
            let below = m.mid[1] >= BELOW as f32;
            let tip = if below { "Back to the surface above this place" } else { "Caves and cellars below this place" };
            let none = if below { "There is no surface right above this place" } else { "Nothing is known right below this place. Some caves are stored elsewhere: see Dungeons" };
            if ui.add_enabled(other.is_some(), egui::Button::selectable(below && other.is_some(), "Below ground")).on_hover_text(tip).on_disabled_hover_text(none).clicked() {
                if let Some(mid) = other {
                    (m.mid, m.level, m.picked) = (mid, 0, None);
                    m.street.iter_mut().for_each(|s| s.goto = true);
                }
            }
            ui.label("Floor");
            for l in 0..4u8 {
                let tip = if l == 0 { "The ground".into() } else { format!("{l} up, with the ground below it") };
                if ui.selectable_label(m.level == l, l.to_string()).on_hover_text(tip).clicked() {
                    m.level = l;
                    m.picked = None;
                    m.street.iter_mut().for_each(|s| s.goto = true);
                }
            }
            if on {
                self.street_options(ui);
                if let (Some(s), Some(c)) = (&mut m.street, &self.cache) {
                    s.sky_menu(ui, c, &mut self.settings.street.sky, &mut self.settings.favorites);
                }
            }
            for (sign, by, tip) in [("−", 0.5, "Farther away"), ("+", 2.0, "Closer")] {
                if on {
                    break;
                }
                if ui.add(egui::Button::new(sign).min_size(vec2(24.0, 0.0))).on_hover_text(format!("{tip} (or turn the mouse wheel)")).clicked() {
                    m.zoom = (m.zoom * by).clamp(NEAR[0], NEAR[1]);
                }
            }
            if ui.button("Dungeons").on_hover_text("A list of all dungeons, caves and other maps of their own").clicked() {
                m.find.clear();
                m.picked = None;
            }
            save = ui.add_enabled(m.map().is_some(), egui::Button::new("Save")).on_hover_text("Saves what you see. The map gets four pixels or more for each tile").clicked();
            self.view_options(ui, (!on).then_some(&mut m.names));
        };
        if !full {
            ui.horizontal_wrapped(|ui| bar(ui));
            ui.add_space(6.0);
        }
        let mut open = None;
        match &m.loaded {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading the map...");
                });
            }
            Some(Err(e)) => drop(ui.colored_label(ui.visuals().error_fg_color, format!("The map cannot be read: {e:#}"))),
            Some(Ok(_)) => {
                // On the whole screen only when a tile was clicked.
                if !full || m.picked.is_some() {
                    let edge = if full { egui::Margin::same(10) } else { egui::Margin { left: 10, ..Default::default() } };
                    egui::Panel::right("map side").exact_size(290.0).resizable(false).frame(egui::Frame::new().inner_margin(edge)).show(ui, |ui| self.map_side(ui, &mut m, cache, &mut open));
                }
                let size = if m.street.is_some() {
                    self.street_view(ui, &mut m, cache, save, &mut open);
                    save = false;
                    m.size
                } else {
                    self.map_view(ui, &mut m, &mut open)
                };
                if save && self.settings.wiki_map && m.wiki.is_none() {
                    self.say("The map of the wiki is still loading", true);
                } else if let (true, Some(map)) = (save, m.map().cloned()) {
                    let half = [size.x / m.zoom / 2.0, size.y / m.zoom / 2.0];
                    let from = [0, 1].map(|i| (m.mid[i] - half[i]).max(0.0) as u32);
                    let tiles = [0, 1].map(|i| (half[i] * 2.0).ceil().max(1.0) as u32);
                    let level = m.level;
                    let wiki = m.wiki.as_ref().and_then(|w| w.as_ref().ok()).filter(|_| self.settings.wiki_map).map(|w| w.map.clone());
                    self.save_file(format!("{} {} {}.png", if wiki.is_some() { "wiki map" } else { "map" }, m.mid[0] as u32, m.mid[1] as u32), move |p| {
                        if let Some(w) = wiki {
                            return w.picture(from, tiles, level, 8, p)?.png();
                        }
                        // Never more than a picture viewer can open.
                        let scale = (8192 / tiles[0].max(tiles[1])).clamp(1, if tiles[0] > 700 { 4 } else { 8 });
                        map.picture(from, tiles, level, scale as usize, p)?.png()
                    });
                }
            }
        }
        self.map = m;
        if let Some((page, id)) = open {
            self.go(page, Some(id));
        }
    }

    /// Buttons of a controller, except the one that chooses.
    fn map_pad(&mut self, m: &mut MapView) {
        let pad = &self.pad.now;
        if pad.pressed.is_empty() || m.map().is_none() || m.menu.is_some() || m.street.as_ref().is_some_and(|s| s.asks()) {
            return;
        }
        let floor = pad.hit(Button::DPadUp) as i32 - pad.hit(Button::DPadDown) as i32;
        let level = (m.level as i32 + floor).clamp(0, 3) as u8;
        if level != m.level {
            (m.level, m.picked) = (level, None);
            m.street.iter_mut().for_each(|s| s.goto = true);
        }
        let n = m.pins.len();
        if n > 1 && (pad.hit(Button::DPadLeft) || pad.hit(Button::DPadRight)) {
            m.show_pin((m.pin + if pad.hit(Button::DPadRight) { 1 } else { n - 1 }) % n);
        }
        if m.street.is_some() {
            if pad.hit(Button::West) {
                self.settings.street.fly ^= true;
            }
            if pad.hit(Button::North) || pad.hit(Button::East) {
                m.leave();
            }
        } else if pad.hit(Button::North) {
            m.stand(m.mid[0] as u32, m.mid[1] as u32);
        } else if pad.hit(Button::West) {
            if let Some(mid) = m.other_side() {
                (m.mid, m.level, m.picked) = (mid, 0, None);
            }
        } else if pad.hit(Button::East) {
            (m.drop, m.picked) = (false, None);
        }
    }

    /// Search, results, and what is on the clicked tile.
    fn map_side(&mut self, ui: &mut egui::Ui, m: &mut MapView, cache: &Arc<Cache>, open: &mut Option<(Page, u32)>) {
        let r = ui.add(egui::TextEdit::singleline(&mut m.find).hint_text("Find a place, object, person or item").desired_width(f32::INFINITY));
        if std::mem::take(&mut self.focus_find) {
            r.request_focus();
        }
        ui.add_space(4.0);
        if !m.pin_name.is_empty() {
            let mut to = None;
            ui.horizontal(|ui| {
                if m.pin_task.is_some() {
                    ui.spinner();
                } else if m.pins.len() > 1 {
                    let n = m.pins.len();
                    if ui.button("⬅").on_hover_text("The one before").clicked() {
                        to = Some((m.pin + n - 1) % n);
                    }
                    if ui.button("➡").on_hover_text("The next one").clicked() {
                        to = Some((m.pin + 1) % n);
                    }
                }
                if ui.button("✖").on_hover_text("Stop showing them").clicked() {
                    m.pin_name.clear();
                    m.pins.clear();
                    m.pin_task = None;
                }
                let text = if m.pins.is_empty() { m.pin_name.clone() } else { format!("{} of {}  {}", m.pin + 1, m.pins.len(), m.pin_name) };
                ui.add(egui::Label::new(RichText::new(text).color(accent(ui))).truncate());
            });
            if let Some(i) = to {
                m.show_pin(i);
            }
            ui.add_space(4.0);
        }
        let Some(Ok(l)) = &m.loaded else { return };
        let mut chosen = None;
        let text = m.find.trim().to_string();
        if !text.is_empty() {
            let (best, _, all) = Query::new(&text).best(&l.rows, 60);
            if let Some((x, y, level)) = numbers(&text) {
                if line(ui, &format!("Go to {x}, {y}"), if level == 0 { "On the ground" } else { "On another floor" }) {
                    chosen = Some((String::new(), What::At(x, y, level, 100.0)));
                }
            } else if all == 0 {
                ui.label(RichText::new("Nothing on the map has this name").weak());
            }
            let height = if m.picked.is_some() { ui.available_height() * 0.5 } else { ui.available_height() };
            egui::ScrollArea::vertical().id_salt("map found").max_height(height).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                for i in best {
                    let p = &l.places[i as usize];
                    let sub = match &p.what {
                        What::Area(i) => at_area(&l.map.areas[*i]),
                        What::At(x, y, ..) => format!("Place at {x}, {y}"),
                        What::Things(_, 1) => "Object, 1 on the map".into(),
                        What::Things(_, n) => format!("Object, {n} on the map"),
                        What::Others(k, _, n) => format!("{}, {n} {} known", Page::Data(*k).single(), if *n == 1 { "place" } else { "places" }),
                    };
                    if line(ui, &p.row.name, &sub) {
                        chosen = Some((p.row.name.clone(), p.what.clone()));
                    }
                }
            });
            ui.separator();
        }
        let mut close = false;
        let mut stand = None;
        if let Some((x, y, here)) = &m.picked {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{x}, {y}")).strong()).on_hover_text("Place on the map: to the east and to the north");
                if ui.small_button("Copy").clicked() {
                    ui.ctx().copy_text(format!("{x}, {y}, {}", m.level));
                }
                if m.street.is_none() && ui.small_button("Stand here").on_hover_text("Street view: look at the world from this place").clicked() {
                    stand = Some((*x, *y));
                }
                close = ui.small_button("✖").on_hover_text("Back to the list of dungeons").clicked();
            });
            if let Some(a) = l.map.area(*x, *y) {
                ui.add(egui::Label::new(RichText::new(&a.name).color(accent(ui))).truncate());
            }
            if here.is_empty() {
                ui.label(RichText::new("Nothing stands on this tile").weak());
            }
            egui::ScrollArea::vertical().id_salt("map here").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let object = Page::Data(Kind::Object);
                for o in here {
                    let name = cache.name_of("object", o.id as i64).filter(|n| !n.is_empty()).unwrap_or_else(|| object.nameless(o.id));
                    let kind = match o.shape {
                        0..=3 | 9 => "Wall",
                        4..=8 => "On a wall",
                        10 | 11 => "Object",
                        22 => "On the ground",
                        _ => "Roof",
                    };
                    if self.tile(ui, Some(object), &object.key(), o.id, &name, &format!("{kind}, {}", o.id)) {
                        *open = Some((object, o.id));
                    }
                }
            });
        } else if text.is_empty() {
            ui.label(RichText::new("Drag the map to move it and turn the mouse wheel to zoom. Click a tile to see what stands there, or the icon of an entrance, a boat, a fairy ring and so on to go where it leads.").weak());
            ui.add_space(6.0);
            ui.label(RichText::new("Street view puts you into the world itself: click it and then a place on the map.").weak());
            ui.add_space(6.0);
            ui.label(RichText::new("People and monsters move around, so they are not drawn. Search for one to see where it can be found; most of those places are from the RuneScape Wiki.").weak());
            ui.add_space(8.0);
            ui.label(RichText::new("Dungeons and other maps").strong());
            ui.spacing_mut().item_spacing.y = 1.0;
            egui::ScrollArea::vertical().id_salt("map areas").auto_shrink([false, false]).show_rows(ui, 38.0, l.areas.len(), |ui, range| {
                for i in range {
                    let a = &l.map.areas[l.areas[i]];
                    if line(ui, &a.name, &at_area(a)) {
                        chosen = Some((String::new(), What::Area(l.areas[i])));
                    }
                }
            });
        }
        if close {
            m.picked = None;
        }
        if let Some((x, y)) = stand {
            m.stand(x, y);
        }
        match chosen {
            Some((_, What::Area(i))) => m.look_at_area(i),
            Some((_, What::At(x, y, level, tiles))) => m.look_at((x, y, level), 900.0 / tiles),
            Some((name, What::Things(ids, _))) => m.next = Some((name, Want::Objects(ids))),
            Some((name, What::Others(k, ids, _))) => m.next = Some((name, Want::Others(k, ids))),
            None => {}
        }
    }

    fn map_view(&mut self, ui: &mut egui::Ui, m: &mut MapView, open: &mut Option<(Page, u32)>) -> egui::Vec2 {
        let (r, resp) = ui.allocate_exact_size(ui.available_size().max(vec2(50.0, 50.0)), Sense::click_and_drag());
        m.size = r.size();
        self.map_paint(ui, r, resp, m, open, None);
        r.size()
    }
    /// With `ghost` only a picture, as strong as that says.
    pub(super) fn map_paint(&mut self, ui: &mut egui::Ui, r: Rect, resp: egui::Response, m: &mut MapView, open: &mut Option<(Page, u32)>, ghost: Option<f32>) {
        let Some(map) = m.map().cloned() else { return };
        let live = ghost.is_none();
        if live && resp.dragged() {
            let d = resp.drag_delta() / m.zoom;
            m.mid = [m.mid[0] - d.x, m.mid[1] + d.y];
        }
        if let Some(p) = resp.hover_pos().filter(|_| live) {
            let (wheel, pinch) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta()));
            let by = (wheel * 0.005).exp() * pinch;
            if by != 1.0 {
                // What is below the mouse stays there.
                let new = (m.zoom * by).clamp(NEAR[0], NEAR[1]);
                let d = (p - r.center()) * (1.0 / m.zoom - 1.0 / new);
                m.mid = [m.mid[0] + d.x, m.mid[1] - d.y];
                m.zoom = new;
            }
        }
        // With a controller the middle is what the mouse is otherwise.
        let pad = self.pad.now.clone();
        let aim = self.pad.on.then(|| r.center());
        let hover = aim.or(resp.hover_pos()).filter(|_| live);
        let press = pad.hit(Button::South) && m.menu.is_none();
        if live && m.menu.is_none() {
            let dt = ui.input(|i| i.stable_dt.min(0.1));
            let zoom = (pad.triggers[1] - pad.triggers[0] + pad.right[1]).clamp(-1.0, 1.0);
            if zoom != 0.0 || pad.left != [0.0; 2] {
                m.zoom = (m.zoom * (zoom * dt * 2.2).exp()).clamp(NEAR[0], NEAR[1]);
                let pace = if pad.fast { 1800.0 } else { 700.0 } * dt / m.zoom;
                (0..2).for_each(|i| m.mid[i] += pad.left[i] * pace);
                ui.ctx().request_repaint();
            }
        }
        m.mid = [0, 1].map(|i| m.mid[i].clamp(0.0, WORLD[i]));
        let (mid, z) = (m.mid, m.zoom);
        let mut paint = ui.painter_at(r);
        paint.set_opacity(ghost.unwrap_or(1.0));
        paint.rect_filled(r, 0.0, Color32::from_rgb(12, 14, 18));
        // Whole pixels, so that no gaps show between the squares.
        let step = 1.0 / ui.ctx().pixels_per_point();
        let snap = |v: f32| if live { (v / step).round() * step } else { v };
        let to = |x: f32, y: f32| pos2(snap(r.center().x + (x - mid[0]) * z), snap(r.center().y - (y - mid[1]) * z));
        let from = |p: egui::Pos2| [(mid[0] + (p.x - r.center().x) / z), (mid[1] - (p.y - r.center().y) / z)];
        let (a, b) = (from(r.left_bottom()), from(r.right_top()));
        let side = SIDE as f32;
        let pixels = side * z / step;
        let size = SIZES.iter().position(|s| *s as f32 >= pixels * 0.75).unwrap_or(SIZES.len() - 1) as u8;
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let wiki = self.settings.wiki_map;
        // Once more where there is no world yet.
        let holes: Vec<(Rect, egui::Painter)> = m.holes.iter().filter(|h| !live && h.1 > 0.0).map(|((x, y), strong)| {
            let (x, y) = (*x as f32 * side, *y as f32 * side);
            let at = Rect::from_two_pos(to(x, y), to(x + side, y + side)).intersect(r);
            let mut p = ui.painter_at(at);
            p.set_opacity(*strong);
            p.rect_filled(at, 0.0, Color32::from_rgb(12, 14, 18));
            (at, p)
        }).collect();
        let put = |id: egui::TextureId, at: Rect, uv: Rect, tint: Color32| {
            paint.image(id, at, uv, tint);
            holes.iter().filter(|h| h.0.intersects(at)).for_each(|h| {
                h.1.image(id, at, uv, tint);
            });
        };
        if let (true, Some(Ok(w))) = (wiki, &mut m.wiki) {
            use wikimap::{Key, ZOOMS, span, zoom_for};
            let zoom = zoom_for(z / step * 0.75);
            let s = span(zoom) as f32;
            let range = |lo: f32, hi: f32, most: f32| (lo / s).floor().max(0.0) as u16..=(hi.min(most - 1.0) / s).floor().max(0.0) as u16;
            for x in range(a[0], b[0], WORLD[0]) {
                for y in range(a[1], b[1], WORLD[1]) {
                    let at = Rect::from_two_pos(to(x as f32 * s, y as f32 * s), to((x as f32 + 1.0) * s, (y as f32 + 1.0) * s));
                    let k = Key { zoom, level: m.level, x, y };
                    if let Some(Some(t)) = w.tiles.get(k) {
                        put(t.id(), at, uv, Color32::WHITE);
                        continue;
                    }
                    // Until it is there, a part of one from farther away does.
                    for z in (ZOOMS[0]..zoom).rev() {
                        let n = 1u16 << (zoom - z);
                        if let Some(Some(t)) = w.tiles.peek(Key { zoom: z, x: x / n, y: y / n, ..k }) {
                            let (u, v, e) = ((x % n) as f32 / n as f32, 1.0 - ((y % n) + 1) as f32 / n as f32, 1.0 / n as f32);
                            put(t.id(), at, Rect::from_min_size(pos2(u, v), vec2(e, e)), Color32::WHITE);
                            break;
                        }
                    }
                }
            }
        }
        if let (false, Some(tiles)) = (wiki, &mut m.tiles) {
            let range = |lo: f32, hi: f32| (lo / side).floor().max(0.0) as u8..=(hi / side).floor().clamp(0.0, 254.0) as u8;
            for level in if m.level == 0 { vec![0] } else { vec![0, m.level] } {
                // The ground is only a hint below other floors.
                let tint = if level == m.level { Color32::WHITE } else { Color32::from_gray(80) };
                for x in range(a[0], b[0]) {
                    for y in range(a[1], b[1]) {
                        if !map.squares.contains(&(x, y)) {
                            continue;
                        }
                        let at = Rect::from_two_pos(to(x as f32 * side, y as f32 * side), to((x as f32 + 1.0) * side, (y as f32 + 1.0) * side));
                        // Until it is ready, one of another size does.
                        let t = tiles.get((x, y, level, size)).unwrap_or_else(|| (0..SIZES.len() as u8).rev().find_map(|s| tiles.peek((x, y, level, s)).flatten()));
                        if let Some(t) = t {
                            put(t.id(), at, uv, tint);
                        }
                    }
                }
            }
        }
        // Before the clicks on the map, as one next to the menu closes it.
        let mut go = None;
        let view = (m.mid, m.zoom, m.level);
        if let Some(mut menu) = m.menu.take().filter(|n| n.view == view) {
            let (to, stay) = choose(ui, &mut menu, &map, &pad);
            go = to;
            m.menu = stay.then_some(menu);
        }
        // The icon of an entrance below the mouse, and where it leads to.
        let (mut ways, mut unknown): (Vec<Route>, _) = (vec![], None);
        if m.names {
            let dark = Color32::from_black_alpha(200);
            let mut taken: Vec<Rect> = vec![];
            // The large names first, small ones where there is room.
            for want in [2u8, 1, 0] {
                for l in map.labels.iter().filter(|l| l.level == m.level) {
                    let s = &map.signs[&l.what];
                    if s.size != want || z < [2.2, 0.9, 0.0][want as usize] || (l.x as f32) < a[0] - 20.0 || l.x as f32 > b[0] + 20.0 || (l.y as f32) < a[1] || l.y as f32 > b[1] {
                        continue;
                    }
                    let at = to(l.x as f32 + 0.5, l.y as f32 + 0.5);
                    if let Some(sprite) = s.sprite {
                        if z >= 2.2 {
                            let i = Rect::from_center_size(at, vec2(22.0, 22.0));
                            if let Some(Some(t)) = self.thumbs.as_mut().and_then(|t| t.get((Page::Sprites, sprite))) {
                                let d = t.resolution_vec2();
                                paint.image(t.id(), Rect::from_center_size(at, d * (22.0 / d.x.max(d.y)).min(1.0)), uv, Color32::WHITE);
                            }
                            taken.push(i);
                            if hover.is_some_and(|p| i.contains(p)) {
                                ways = map.routes(l);
                                unknown = if !ways.is_empty() {
                                    None
                                } else if map.is_way(l) {
                                    Some("An entrance. The files of the game do not say where it leads.")
                                } else if map.is_house(l) {
                                    Some("Leads to the house of a player, which has no place on the map.")
                                } else if map.is_travel(l) {
                                    Some("A way to travel. It is not known where it leads.")
                                } else {
                                    None
                                };
                            }
                        }
                    }
                    if s.name.is_empty() || (s.sprite.is_some() && z < 8.0) {
                        continue;
                    }
                    let font = FontId::proportional([12.0, 14.0, 17.0][want as usize]);
                    let g = paint.layout_no_wrap(s.name.clone(), font, Color32::from_rgb(s.colour[0], s.colour[1], s.colour[2]));
                    let below = if s.sprite.is_some() { 20.0 } else { 0.0 };
                    let at = Rect::from_center_size(at + vec2(0.0, below), g.size());
                    if taken.iter().any(|t| t.intersects(at)) {
                        continue;
                    }
                    taken.push(at);
                    for d in [vec2(1.0, 1.0), vec2(-1.0, 1.0), vec2(1.0, -1.0), vec2(-1.0, -1.0)] {
                        paint.galley_with_override_text_color(at.min + d, g.clone(), dark);
                    }
                    paint.galley(at.min, g, Color32::WHITE);
                }
            }
        }
        for (i, (x, y, level)) in m.pins.iter().enumerate() {
            let at = to(*x as f32 + 0.5, *y as f32 + 0.5);
            if r.contains(at) {
                let c = if *level == m.level { accent(ui) } else { Color32::GRAY };
                paint.circle(at, if i == m.pin { 7.0 } else { 4.0 }, c, egui::Stroke::new(1.5, Color32::BLACK));
            }
        }
        if !live {
            return;
        }
        let tile = |x: u32, y: u32| Rect::from_two_pos(to(x as f32, y as f32), to(x as f32 + 1.0, y as f32 + 1.0));
        if let Some((x, y, _)) = &m.picked {
            paint.rect_stroke(tile(*x, *y).expand(1.0), 0.0, egui::Stroke::new(2.0, accent(ui)), egui::StrokeKind::Outside);
        }
        if wiki {
            let problem = match &m.wiki {
                None => {
                    paint.text(r.center(), Align2::CENTER_CENTER, "Asking the RuneScape Wiki for its map...", FontId::proportional(15.0), Color32::WHITE);
                    false
                }
                Some(Err(_)) => true,
                Some(Ok(w)) => w.failed.load(Relaxed),
            };
            if problem {
                let at = Rect::from_center_size(r.center_top() + vec2(0.0, 26.0), vec2(400.0, 32.0));
                paint.rect_filled(at, 6.0, Color32::from_black_alpha(220));
                paint.text(at.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, "The map of the wiki cannot be reached", FontId::proportional(14.0), Color32::WHITE);
                if ui.put(Rect::from_min_max(pos2(at.right() - 100.0, at.top() + 4.0), at.right_bottom() - vec2(6.0, 4.0)), egui::Button::new("Try again")).clicked() {
                    m.wiki = None;
                }
            }
            let g = paint.layout_no_wrap(wikimap::CREDIT.into(), FontId::proportional(11.0), Color32::from_gray(220));
            let at = Rect::from_min_size(r.right_bottom() - g.size() - vec2(14.0, 10.0), g.size() + vec2(10.0, 6.0));
            let link = ui.interact(at, ui.scope_id().with("map credit"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(wikimap::PAGE);
            paint.rect_filled(at, 4.0, Color32::from_black_alpha(170));
            paint.galley(at.min + vec2(5.0, 3.0), g, Color32::WHITE);
            if link.clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(wikimap::PAGE));
            }
        }
        if m.drop {
            let at = Rect::from_center_size(r.center_top() + vec2(0.0, 26.0), vec2(400.0, 32.0));
            paint.rect_filled(at, 6.0, Color32::from_black_alpha(220));
            paint.text(at.center(), Align2::CENTER_CENTER, "Click the place where you want to stand", FontId::proportional(14.0), Color32::WHITE);
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                m.drop = false;
            }
        }
        let tell = |text: String| {
            if aim.is_some() {
                let g = paint.layout(text, FontId::proportional(13.0), Color32::WHITE, 320.0);
                let at = Align2::CENTER_TOP.anchor_size(r.center() + vec2(0.0, 26.0), g.size() + vec2(14.0, 8.0));
                paint.rect_filled(at, 4.0, Color32::from_black_alpha(220));
                paint.galley(at.min + vec2(7.0, 4.0), g, Color32::WHITE);
            } else {
                resp.clone().on_hover_text_at_pointer(text);
            }
        };
        let look = self.settings.street;
        if let Some(c) = aim.filter(|_| look.hud && look.cross) {
            super::street::cross(&paint, c);
        }
        if aim.is_some() && look.hud {
            let b = |b| pad.name(b);
            let text = format!("Left stick to move, {} to zoom, {} chooses, {} stands here, {} goes below", pad.both(), b(Button::South), b(Button::North), b(Button::West));
            let g = paint.layout_no_wrap(text, FontId::proportional(12.0), Color32::WHITE);
            let at = Align2::CENTER_BOTTOM.anchor_size(r.center_bottom() - vec2(0.0, 32.0), g.size() + vec2(14.0, 8.0));
            paint.rect_filled(at, 4.0, Color32::from_black_alpha(170));
            paint.galley(at.min + vec2(7.0, 4.0), g, Color32::WHITE);
        }
        if let Some(p) = hover.filter(|_| m.drop) {
            let [x, y] = from(p).map(|v| v.max(0.0) as u32);
            resp.clone().on_hover_cursor(egui::CursorIcon::None);
            super::street::figure(&paint, p);
            self.warm(ui, m, [x, y]);
            if resp.clicked() || press {
                m.stand(x, y);
                m.went = ui.input(|i| i.time);
            }
        } else if let Some(p) = hover {
            let [x, y] = from(p).map(|v| v.max(0.0) as u32);
            if z > 5.0 {
                paint.rect_stroke(tile(x, y), 0.0, egui::Stroke::new(1.0, Color32::from_white_alpha(120)), egui::StrokeKind::Inside);
            }
            let name = map.area(x, y).map(|a| format!("{x}, {y}  {}", a.name)).unwrap_or_else(|| format!("{x}, {y}"));
            if look.hud {
                let text = paint.layout_no_wrap(name.clone(), FontId::monospace(12.0), Color32::WHITE);
                let at = Rect::from_min_size(r.left_bottom() + vec2(6.0, -24.0), text.size() + vec2(10.0, 4.0));
                paint.rect_filled(at, 4.0, Color32::from_black_alpha(170));
                paint.text(at.center(), Align2::CENTER_CENTER, name, FontId::monospace(12.0), Color32::WHITE);
            }
            let name = |r: &Route| if r.name.is_empty() { map.area(r.to.0, r.to.1).map_or("this way", |a| a.name.as_str()) } else { r.name };
            let tip = match &ways[..] {
                [] => None,
                [r] if r.kind.is_empty() => Some(format!("Go to {}", name(r))),
                [r] => Some(format!("{}: go to {}", r.kind, name(r))),
                all => {
                    let mut kinds: Vec<&str> = all.iter().map(|r| if r.kind.is_empty() { name(r) } else { r.kind }).collect();
                    kinds.dedup();
                    Some(format!("{}: click to choose from {} places", kinds.join(", "), all.len()))
                }
            };
            if let Some(tip) = tip.filter(|_| m.menu.is_none()) {
                resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
                tell(tip);
            }
            if let Some(why) = unknown {
                tell(why.into());
            }
            let now = ui.input(|i| i.time);
            if !ways.is_empty() && (resp.clicked() || press) && now - m.went >= 0.5 {
                if let [r] = ways[..] {
                    go = Some(r.to);
                } else {
                    m.menu = Some(Menu { pos: p, view: (m.mid, m.zoom, m.level), routes: ways, find: String::new(), at: aim.map(|_| 0) });
                }
            } else if now - m.went < 0.5 {
                // The second click of a double click is not meant for the new place.
            } else if resp.clicked() || resp.double_clicked() || press {
                let here = map.at(x, y, m.level);
                let again = press && m.picked.as_ref().is_some_and(|p| (p.0, p.1) == (x, y));
                if resp.double_clicked() || again {
                    // The first is what stands there, not the wall behind it.
                    *open = here.first().map(|o| (Page::Data(Kind::Object), o.id));
                }
                m.picked = Some((x, y, here));
            }
        }
        if let Some(to) = go {
            // Back leads here again.
            let here = pack(m.mid[0] as u32, m.mid[1] as u32, m.level);
            self.lists.entry(Page::Map).or_default().selected = Some(here);
            m.at = Some(here);
            m.menu = None;
            *open = Some((Page::Map, pack(to.0, to.1, to.2)));
            m.went = ui.input(|i| i.time);
        }
    }
}

/// The menu of a place with several ways. The one that was chosen, and whether it stays open.
fn choose(ui: &egui::Ui, menu: &mut Menu, map: &Map, pad: &Now) -> (Option<routes::Place>, bool) {
    let (mut to, mut stay) = (None, true);
    let id = ui.scope_id().with("map ways");
    let Menu { pos, routes, find, at, .. } = menu;
    let by = [(Button::DPadUp, -1), (Button::DPadDown, 1), (Button::LeftTrigger, -10), (Button::RightTrigger, 10)].iter().filter(|b| pad.hit(b.0)).map(|b| b.1).sum::<isize>();
    if by != 0 {
        *at = Some(at.map_or(0, |a| a.saturating_add_signed(by)));
    }
    egui::Popup::new(id, ui.ctx().clone(), *pos, ui.layer_id()).open_bool(&mut stay).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_width(290.0);
        if routes.len() > 12 {
            let r = ui.add(egui::TextEdit::singleline(find).hint_text("Find a place").desired_width(f32::INFINITY));
            if ui.memory(|m| m.focused().is_none()) {
                r.request_focus();
            }
        }
        let want = find.trim().to_lowercase();
        egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let (mut kind, mut n) = (None, 0);
            for r in routes.iter() {
                let name = if r.name.is_empty() { map.area(r.to.0, r.to.1).map_or("This way", |a| a.name.as_str()) } else { r.name };
                if !want.is_empty() && !name.to_lowercase().contains(&want) {
                    continue;
                }
                if kind != Some(r.kind) {
                    kind = Some(r.kind);
                    if !r.kind.is_empty() {
                        ui.label(RichText::new(r.kind).strong());
                    }
                }
                let b = egui::Button::selectable(*at == Some(n), name).truncate().min_size(vec2(ui.available_width(), 22.0));
                let b = ui.add(b);
                if *at == Some(n) && by != 0 {
                    b.scroll_to_me(None);
                }
                if b.clicked() || *at == Some(n) && pad.hit(Button::South) {
                    to = Some(r.to);
                }
                n += 1;
            }
            // Not past the last one.
            *at = at.map(|a| a.min(n.max(1) - 1));
            if kind.is_none() {
                ui.label(RichText::new("No place with this name").weak());
            }
        });
        ui.label(RichText::new("Made with the RuneScape Wiki. Some need a quest or a skill.").weak().small());
    });
    (to, stay && !pad.hit(Button::East))
}
fn at_area(a: &crate::map::Area) -> String {
    let [w, h] = a.view().1.map(|v| v as u32);
    format!("Map at {}, {}, {w} x {h} tiles", a.x, a.y)
}
/// Typed as 3222, 3240 with the floor behind it if wanted.
fn numbers(s: &str) -> Option<(u32, u32, u8)> {
    let v: Vec<u32> = s.split([',', ' ']).filter(|p| !p.is_empty()).map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let inside = |x: &u32, y: &u32| (*x as f32) < WORLD[0] && (*y as f32) < WORLD[1];
    match v[..] {
        [x, y] if inside(&x, &y) => Some((x, y, 0)),
        [x, y, l @ 0..=3] if inside(&x, &y) => Some((x, y, l as u8)),
        _ => None,
    }
}
/// A result: its name and a smaller line below.
fn line(ui: &mut egui::Ui, name: &str, sub: &str) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
    if ui.is_rect_visible(r) {
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        let v = ui.visuals();
        if resp.hovered() {
            ui.painter().rect_filled(r, 6.0, v.widgets.hovered.weak_bg_fill);
        }
        let p = ui.painter_at(r);
        p.text(r.left_top() + vec2(8.0, 4.0), Align2::LEFT_TOP, name, FontId::proportional(14.0), v.text_color());
        p.text(r.left_bottom() + vec2(8.0, -4.0), Align2::LEFT_BOTTOM, sub, FontId::proportional(11.0), v.weak_text_color());
    }
    resp.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn places() {
        assert_eq!(numbers("3222, 3240"), Some((3222, 3240, 0)));
        assert_eq!(numbers("3222 3240 1"), Some((3222, 3240, 1)));
        assert_eq!((numbers("3222"), numbers("bank 3"), numbers("3222, 3240, 4"), numbers("99999 1"), numbers("")), (None, None, None, None, None));
        assert_eq!(unpack(pack(3222, 3240, 2)), (3222, 3240, 2));
    }
}
