//! The world map: moved with the mouse, searched by name, and everything on it can be opened.
use super::work::{Loader, Task, take};
use super::{App, Page, accent};
use crate::cache::{Cache, Kind};
use crate::map::{Loc, Map, SIDE, SIZES};
use crate::search::Query;
use anyhow::Result;
use eframe::egui::{self, Align2, Color32, FontId, Rect, RichText, Sense, pos2, vec2};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Square, level and place in the list of sizes.
type Key = (u8, u8, u8, u8);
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
    /// Objects with one name, and how many stand on the map.
    Things(Vec<u32>, usize),
}
struct Loaded {
    map: Arc<Map>,
    places: Vec<Place>,
    /// The same rows once more, as the search wants them.
    rows: Vec<crate::cache::Row>,
}

pub struct MapView {
    loaded: Option<Result<Loaded>>,
    task: Option<Task<Result<Loaded>>>,
    tiles: Option<Loader<Key>>,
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
    next: Option<(String, Vec<u32>)>,
    /// The place last asked for by a link.
    at: Option<u32>,
}
impl Default for MapView {
    fn default() -> Self {
        Self {
            loaded: None,
            task: None,
            tiles: None,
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
        }
    }
}
impl MapView {
    pub fn busy(&self) -> bool {
        self.task.is_some() || self.pin_task.is_some() || self.tiles.as_ref().is_some_and(|t| t.busy())
    }
    pub fn map(&self) -> Option<&Arc<Map>> {
        self.loaded.as_ref()?.as_ref().ok().map(|l| &l.map)
    }
    fn look_at(&mut self, (x, y, level): (u32, u32, u8), zoom: f32) {
        self.mid = [x as f32 + 0.5, y as f32 + 0.5];
        self.level = level;
        self.zoom = zoom.clamp(NEAR[0], NEAR[1]);
        self.picked = self.map().map(|m| (x, y, m.at(x, y, level)));
    }
    fn show_pin(&mut self, i: usize) {
        self.pin = i;
        if let Some(p) = self.pins.get(i) {
            self.look_at(*p, self.zoom.max(6.0));
        }
    }
}
/// A place as one number, as the game writes it.
#[cfg(test)]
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
    for a in &map.areas {
        add(&a.name, What::At(a.x, a.y, a.level, 300.0));
    }
    let mut seen = std::collections::HashSet::new();
    for l in &map.labels {
        let s = &map.signs[&l.what];
        if !s.name.is_empty() && seen.insert((&s.name, l.x / 64, l.y / 64)) {
            add(&s.name, What::At(l.x, l.y, l.level, 160.0));
        }
    }
    // Of places with the same name the one on the surface comes first; copies for quests lie elsewhere.
    places.sort_by_key(|p| !matches!(p.what, What::At(x, y, 0, _) if (1920..4100).contains(&x) && (2500..4160).contains(&y)));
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
    let rows = places.iter().map(|p| p.row.clone()).collect();
    Ok(Loaded { map, places, rows })
}

impl App {
    /// Shows where objects stand.
    pub(super) fn find_on_map(&mut self, name: String, ids: Vec<u32>) {
        self.map.next = Some((name, ids));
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
        if let Some(r) = take(&mut m.pin_task) {
            m.pins = r.unwrap_or_default();
            if m.pins.is_empty() {
                self.say(format!("{} does not stand anywhere on the map", m.pin_name), false);
            }
            // The nearest one first.
            let near = |p: &(u32, u32, u8)| ((p.0 as f32 - m.mid[0]).powi(2) + (p.1 as f32 - m.mid[1]).powi(2)) as u64;
            if let Some(i) = (0..m.pins.len()).min_by_key(|i| near(&m.pins[*i])) {
                m.show_pin(i);
            }
        }
        if let (Some(map), true) = (m.map().cloned(), m.next.is_some()) {
            let (name, ids) = m.next.take().unwrap();
            m.pin_name = name;
            m.pins.clear();
            m.pin_task = Some(Task::new(&ctx, move || Ok(map.places(&ids))));
        }
        // A link to a place, also when going back in the history.
        let asked = self.selected();
        if m.at != asked && m.map().is_some() {
            m.at = asked;
            if let Some(at) = asked {
                m.look_at(unpack(at), m.zoom.max(4.0));
            }
        }
        let mut save = false;
        ui.horizontal(|ui| {
            self.header(ui);
            ui.add_space(8.0);
            ui.label("Floor");
            for l in 0..4u8 {
                let tip = if l == 0 { "The ground".into() } else { format!("{l} up, with the ground below it") };
                if ui.selectable_label(m.level == l, l.to_string()).on_hover_text(tip).clicked() {
                    m.level = l;
                    m.picked = None;
                }
            }
            ui.add_space(8.0);
            for (sign, by, tip) in [("−", 0.5, "Farther away"), ("+", 2.0, "Closer")] {
                if ui.add(egui::Button::new(sign).min_size(vec2(24.0, 0.0))).on_hover_text(format!("{tip} (or turn the mouse wheel)")).clicked() {
                    m.zoom = (m.zoom * by).clamp(NEAR[0], NEAR[1]);
                }
            }
            ui.checkbox(&mut m.names, "Names and icons");
            save = ui.add_enabled(m.map().is_some(), egui::Button::new("Save picture")).on_hover_text("Saves the part of the map you see, with four pixels or more for each tile").clicked();
        });
        ui.add_space(6.0);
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
                egui::Panel::right("map side").exact_size(290.0).resizable(false).frame(egui::Frame::new().inner_margin(egui::Margin { left: 10, ..Default::default() })).show(ui, |ui| self.map_side(ui, &mut m, cache, &mut open));
                let size = self.map_view(ui, &mut m, &mut open);
                if let (true, Some(map)) = (save, m.map().cloned()) {
                    let half = [size.x / m.zoom / 2.0, size.y / m.zoom / 2.0];
                    let from = [0, 1].map(|i| (m.mid[i] - half[i]).max(0.0) as u32);
                    let tiles = [0, 1].map(|i| (half[i] * 2.0).ceil().max(1.0) as u32);
                    let level = m.level;
                    self.save_file(format!("map {} {}.png", m.mid[0] as u32, m.mid[1] as u32), move |p| {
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

    /// Search, results, and what is on the clicked tile.
    fn map_side(&mut self, ui: &mut egui::Ui, m: &mut MapView, cache: &Arc<Cache>, open: &mut Option<(Page, u32)>) {
        let r = ui.add(egui::TextEdit::singleline(&mut m.find).hint_text("Find a place or an object").desired_width(f32::INFINITY));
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
                        What::At(x, y, ..) => format!("Place at {x}, {y}"),
                        What::Things(_, 1) => "Object, 1 on the map".into(),
                        What::Things(_, n) => format!("Object, {n} on the map"),
                    };
                    if line(ui, &p.row.name, &sub) {
                        chosen = Some((p.row.name.clone(), p.what.clone()));
                    }
                }
            });
            ui.separator();
        }
        if let Some((x, y, here)) = &m.picked {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{x}, {y}")).strong()).on_hover_text("Place on the map: to the east and to the north");
                if ui.small_button("Copy").clicked() {
                    ui.ctx().copy_text(format!("{x}, {y}, {}", m.level));
                }
            });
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
            ui.label(RichText::new("Drag the map to move it and turn the mouse wheel to zoom. Click a tile to see what stands there.").weak());
            ui.add_space(6.0);
            ui.label(RichText::new("People and monsters are not on it: the game's server decides where they are.").weak());
        }
        match chosen {
            Some((_, What::At(x, y, level, tiles))) => m.look_at((x, y, level), 900.0 / tiles),
            Some((name, What::Things(ids, _))) => m.next = Some((name, ids)),
            None => {}
        }
    }

    fn map_view(&mut self, ui: &mut egui::Ui, m: &mut MapView, open: &mut Option<(Page, u32)>) -> egui::Vec2 {
        let (r, resp) = ui.allocate_exact_size(ui.available_size().max(vec2(50.0, 50.0)), Sense::click_and_drag());
        let Some(map) = m.map().cloned() else { return r.size() };
        if resp.dragged() {
            let d = resp.drag_delta() / m.zoom;
            m.mid = [m.mid[0] - d.x, m.mid[1] + d.y];
        }
        if let Some(p) = resp.hover_pos() {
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
        m.mid = [0, 1].map(|i| m.mid[i].clamp(0.0, WORLD[i]));
        let (mid, z) = (m.mid, m.zoom);
        let paint = ui.painter_at(r);
        paint.rect_filled(r, 0.0, Color32::from_rgb(12, 14, 18));
        // Whole pixels, so that no gaps show between the squares.
        let step = 1.0 / ui.ctx().pixels_per_point();
        let snap = |v: f32| (v / step).round() * step;
        let to = |x: f32, y: f32| pos2(snap(r.center().x + (x - mid[0]) * z), snap(r.center().y - (y - mid[1]) * z));
        let from = |p: egui::Pos2| [(mid[0] + (p.x - r.center().x) / z), (mid[1] - (p.y - r.center().y) / z)];
        let (a, b) = (from(r.left_bottom()), from(r.right_top()));
        let side = SIDE as f32;
        let pixels = side * z / step;
        let size = SIZES.iter().position(|s| *s as f32 >= pixels * 0.75).unwrap_or(SIZES.len() - 1) as u8;
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        if let Some(tiles) = &mut m.tiles {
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
                            paint.image(t.id(), at, uv, tint);
                        }
                    }
                }
            }
        }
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
                            let i = Rect::from_center_size(at, vec2(18.0, 18.0));
                            if let Some(Some(t)) = self.thumbs.as_mut().and_then(|t| t.get((Page::Sprites, sprite))) {
                                let d = t.resolution_vec2();
                                paint.image(t.id(), Rect::from_center_size(at, d * (18.0 / d.x.max(d.y)).min(1.0)), uv, Color32::WHITE);
                            }
                            taken.push(i);
                        }
                    }
                    if s.name.is_empty() || (s.sprite.is_some() && z < 8.0) {
                        continue;
                    }
                    let font = FontId::proportional([12.0, 14.0, 17.0][want as usize]);
                    let g = paint.layout_no_wrap(s.name.clone(), font, Color32::from_rgb(s.colour[0], s.colour[1], s.colour[2]));
                    let below = if s.sprite.is_some() { 18.0 } else { 0.0 };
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
        let tile = |x: u32, y: u32| Rect::from_two_pos(to(x as f32, y as f32), to(x as f32 + 1.0, y as f32 + 1.0));
        if let Some((x, y, _)) = &m.picked {
            paint.rect_stroke(tile(*x, *y).expand(1.0), 0.0, egui::Stroke::new(2.0, accent(ui)), egui::StrokeKind::Outside);
        }
        if let Some(p) = resp.hover_pos() {
            let [x, y] = from(p).map(|v| v.max(0.0) as u32);
            if z > 5.0 {
                paint.rect_stroke(tile(x, y), 0.0, egui::Stroke::new(1.0, Color32::from_white_alpha(120)), egui::StrokeKind::Inside);
            }
            let text = paint.layout_no_wrap(format!("{x}, {y}"), FontId::monospace(12.0), Color32::WHITE);
            let at = Rect::from_min_size(r.left_bottom() + vec2(6.0, -24.0), text.size() + vec2(10.0, 4.0));
            paint.rect_filled(at, 4.0, Color32::from_black_alpha(170));
            paint.text(at.center(), Align2::CENTER_CENTER, format!("{x}, {y}"), FontId::monospace(12.0), Color32::WHITE);
            if resp.clicked() || resp.double_clicked() {
                let here = map.at(x, y, m.level);
                if resp.double_clicked() {
                    // The first is what stands there, not the wall behind it.
                    *open = here.first().map(|o| (Page::Data(Kind::Object), o.id));
                }
                m.picked = Some((x, y, here));
            }
        }
        r.size()
    }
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
