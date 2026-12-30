//! Settings of the chosen keyframe, and a search for things by name that others can use as well.
use super::timeline::{self, Base, Row, Timeline, find, find_mut};
use super::{KeyAt, Kit};
use crate::cache::{Cache, Kind, Row as Line, nice, num};
use crate::core::idx;
use crate::gui::pages::label_of;
use crate::gui::work::{Task, take};
use crate::gui::{ACCENT, App, Page, accent};
use crate::kit::ease::Ease;
use crate::kit::play::lasts;
use crate::kit::{Act, Actor, Effect, Follow, Health, Hit, Moves, Overhead, Poses, Setup, Shot, Source, TICK, TURN, Text, Track, Turn, Walk};
use crate::outfit::{Look, Shared, Wardrobe};
use crate::search::Query;
use anyhow::Result;
use eframe::egui::{self, Color32, FontId, Response, RichText, Sense, Stroke, pos2, vec2};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

// ------------------------------------------------------- find a thing by name

/// Kinds of things that can be found.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Of {
    Item,
    Npc,
    Object,
    Effect,
    Model,
    /// The character of the model viewer, saved outfits and known ones.
    Outfit,
    Forged,
    Animation,
}
impl Of {
    /// What an actor can look like.
    pub const SOURCES: [Of; 7] = [Of::Npc, Of::Item, Of::Object, Of::Outfit, Of::Effect, Of::Model, Of::Forged];
    pub fn title(self) -> &'static str {
        match self {
            Of::Item => "Items",
            Of::Npc => "NPCs",
            Of::Object => "Objects",
            Of::Effect => "Effects",
            Of::Model => "Models",
            Of::Outfit => "Outfits",
            Of::Forged => "Forged",
            Of::Animation => "Animations",
        }
    }
    fn page(self) -> Option<Page> {
        Some(match self {
            Of::Item => Page::Data(Kind::Item),
            Of::Npc => Page::Data(Kind::Npc),
            Of::Object => Page::Data(Kind::Object),
            Of::Effect => Page::Data(Kind::Effect),
            Of::Model => Page::Models,
            Of::Outfit | Of::Forged | Of::Animation => return None,
        })
    }
}
/// Something that was clicked in a `Finder`.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub of: Of,
    /// Its number in the game. Of an outfit only its place in the list.
    pub id: u32,
    pub name: String,
    /// Nothing for an animation.
    pub source: Option<Source>,
}
/// A search box with the best results below it. Keep one for each place it is shown at. Lists are
/// read in the background when they are needed for the first time.
#[derive(Default)]
pub struct Finder {
    pub text: String,
    pub of: Option<Of>,
    /// Writing goes into it at once.
    pub focus: bool,
    /// What the results were made for: text, kind and the list.
    applied: Option<(String, Of, usize, usize)>,
    hits: Vec<u32>,
    wardrobe: Option<Task<Result<Shared>>>,
}
impl Finder {
    /// `high` is the height of the list. Take the finder out of the app while it is shown.
    pub fn ui(&mut self, ui: &mut egui::Ui, app: &mut App, kinds: &[Of], high: f32) -> Option<Found> {
        let mut of = self.of.filter(|o| kinds.contains(o)).or(kinds.first().copied())?;
        if kinds.len() > 1 {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
                ui.spacing_mut().button_padding = vec2(7.0, 2.0);
                kinds.iter().for_each(|k| drop(ui.selectable_value(&mut of, *k, k.title())));
            });
        }
        self.of = Some(of);
        let edit = ui.add(egui::TextEdit::singleline(&mut self.text).hint_text("Name or number").desired_width(ui.available_width() - 8.0));
        if std::mem::take(&mut self.focus) {
            edit.request_focus();
        }
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let rows = match self.rows(ui, app, of) {
            Ok(Some(r)) => r,
            Ok(None) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Reading names").weak());
                });
                return None;
            }
            Err(e) => {
                ui.label(RichText::new(e).color(ui.visuals().error_fg_color));
                return None;
            }
        };
        let q = Query::new(&self.text);
        // Short lists are made again each time, so their address says nothing.
        let place = if of.page().is_some() || of == Of::Animation { Arc::as_ptr(&rows) as usize } else { 0 };
        let want = (q.text.clone(), of, place, rows.len());
        let new = self.applied.as_ref() != Some(&want);
        if new {
            self.hits = if q.text.is_empty() { (0..rows.len() as u32).collect() } else { q.best(&rows, 300).0 };
            self.applied = Some(want);
        }
        if self.hits.is_empty() {
            let s = match of {
                Of::Forged if q.text.is_empty() => "Nothing was forged in this scene yet. The model anvil makes such models.",
                _ => "Nothing has this name",
            };
            ui.label(RichText::new(s).weak());
            return None;
        }
        let mut pick = enter.then(|| self.hits[0]);
        const HIGH: f32 = 26.0;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut area = egui::ScrollArea::vertical().id_salt(("found", of)).max_height(high).min_scrolled_height(high).auto_shrink([false, true]);
            if new {
                area = area.vertical_scroll_offset(0.0);
            }
            area.show_rows(ui, HIGH, self.hits.len(), |ui, range| {
                for i in &self.hits[range] {
                    let row = &rows[*i as usize];
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width() - 8.0, HIGH), Sense::click());
                    let name = of.page().map_or_else(|| row.title().to_string(), |p| label_of(p, row));
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
                    let v = ui.visuals().clone();
                    if resp.hovered() {
                        ui.painter().rect_filled(r, 5.0, v.widgets.hovered.weak_bg_fill);
                    }
                    let mut x = r.left() + 6.0;
                    if let Some(p) = of.page() {
                        app.thumb(ui, p, row.id, egui::Rect::from_center_size(pos2(r.left() + 15.0, r.center().y), vec2(22.0, 22.0)));
                        x += 26.0;
                    }
                    let mut end = r.right() - 6.0;
                    let note = if of == Of::Outfit { row.note.clone() } else { row.id.to_string() };
                    end = ui.painter().text(pos2(end, r.center().y), egui::Align2::RIGHT_CENTER, note, FontId::proportional(10.5), v.weak_text_color()).left() - 6.0;
                    let mut job = egui::text::LayoutJob::simple_singleline(name.clone(), FontId::proportional(13.0), v.text_color());
                    job.wrap = egui::text::TextWrapping::truncate_at_width(end - x);
                    let g = ui.painter().layout_job(job);
                    ui.painter().galley(pos2(x, r.center().y - g.size().y / 2.0), g, v.text_color());
                    if resp.clicked() {
                        pick = Some(*i);
                    }
                    if !row.internal.is_empty() && row.internal != name {
                        resp.on_hover_text(format!("{name}\n{}", row.internal));
                    }
                }
            });
        });
        let row = &rows[pick? as usize];
        let id = row.id;
        let source = match of {
            Of::Item => Source::Item(id),
            Of::Npc => Source::Npc(id),
            Of::Object => Source::Object(id),
            Of::Effect => Source::Effect(id),
            Of::Model => Source::Model(id),
            Of::Forged => Source::Forged(id),
            Of::Outfit => Source::Person(Box::new(dressed(app, id)?)),
            Of::Animation => return Some(Found { of, id, name: row.title().into(), source: None }),
        };
        let name = of.page().map_or_else(|| row.title().to_string(), |p| label_of(p, row));
        Some(Found { of, id, name, source: Some(source) })
    }
    /// Nothing while it is being read.
    fn rows(&mut self, ui: &egui::Ui, app: &mut App, of: Of) -> Result<Option<Arc<Vec<Line>>>, String> {
        if of == Of::Forged {
            let l = app.kit.setup.forged.iter().map(|f| Line::new(f.id, if f.name.is_empty() { format!("Forged model {}", f.id) } else { f.name.clone() }, String::new(), String::new()));
            return Ok(Some(Arc::new(l.collect())));
        }
        let Some(cache) = app.cache.clone() else { return Err("There is no game cache to look through".into()) };
        if let Some(p) = of.page() {
            app.load(p, &cache);
            return match app.lists.get(&p).and_then(|l| l.rows.as_ref()) {
                Some(Ok(r)) => Ok(Some(r.clone())),
                Some(Err(e)) => Err(format!("{e:#}")),
                None => Ok(None),
            };
        }
        if of == Of::Animation {
            return Ok(animations(ui.ctx(), &cache));
        }
        if let Some(r) = take(&mut self.wardrobe) {
            app.dress.wardrobe = Some(r);
        }
        match &app.dress.wardrobe {
            Some(Ok(w)) => {
                let own = app.settings.outfits.iter().map(|o| (o.0.as_str(), "yours"));
                let list = [("Character of the model viewer", "yours")].into_iter().chain(own).chain(w.presets.iter().filter(|p| !p.over).map(|p| (p.name.as_str(), p.group)));
                Ok(Some(Arc::new(list.enumerate().map(|(i, (n, g))| Line { note: g.into(), ..Line::new(i as u32, n.into(), g.into(), String::new()) }).collect())))
            }
            Some(Err(e)) => Err(format!("{e:#}")),
            None => {
                self.wardrobe.get_or_insert_with(|| Task::new(ui.ctx(), move || Wardrobe::load(&cache).map(Arc::new)));
                Ok(None)
            }
        }
    }
}
/// The outfit at this place of the list, on the character of the model viewer.
fn dressed(app: &App, i: u32) -> Option<Look> {
    let Some(Ok(w)) = &app.dress.wardrobe else { return None };
    let mut l = app.settings.look.clone();
    let i = i as usize;
    let own = app.settings.outfits.len();
    if i > own {
        w.put_on(&mut l, w.presets.iter().filter(|p| !p.over).nth(i - own - 1)?);
    } else if i > 0 {
        l.worn.clear();
        app.settings.outfits[i - 1].1.iter().for_each(|x| w.wear(&mut l, *x));
    }
    Some(l)
}
/// All animations with their names, read once for each cache.
pub fn animations(ctx: &egui::Context, cache: &Arc<Cache>) -> Option<Arc<Vec<Line>>> {
    #[derive(Clone, Default)]
    struct Kept(Arc<Mutex<Option<(std::sync::Weak<Cache>, Option<Task<Vec<Line>>>, Arc<Vec<Line>>)>>>);
    let kept: Kept = ctx.data_mut(|d| d.get_temp_mut_or_default::<Kept>(egui::Id::unique("names of animations")).clone());
    let mut k = kept.0.lock().unwrap_or_else(|e| e.into_inner());
    if k.as_ref().is_none_or(|k| k.0.as_ptr() != Arc::as_ptr(cache)) {
        let c = cache.clone();
        let read = move || {
            let ids = c.animation_ids().unwrap_or_default();
            ids.into_iter().map(|i| c.internal("animation", i).map_or_else(|| Line::new(i, format!("Animation {i}"), String::new(), String::new()), |n| Line::new(i, String::new(), n, String::new()))).collect()
        };
        *k = Some((Arc::downgrade(cache), Some(Task::new(ctx, read)), Default::default()));
    }
    let (_, task, rows) = k.as_mut()?;
    if let Some(r) = task.as_ref().and_then(Task::poll) {
        (*task, *rows) = (None, Arc::new(r.unwrap_or_default()));
    }
    task.is_none().then(|| rows.clone())
}

/// The movements an NPC or a held item brings along.
pub fn poses_of(c: &Cache, of: Of, id: u32) -> Option<Poses> {
    let set = match of {
        Of::Npc => num(&c.config(Kind::Npc, id).ok()?, "animation_set")?,
        Of::Item => {
            let param = c.names(Kind::Param.names()).by_name().get("baseanimset").copied()?;
            c.config(Kind::Item, id).ok()?.get("params")?.get(param.to_string())?.as_u64()? as u32
        }
        _ => return None,
    };
    let list = c.entries(idx::CONFIG, 32).ok()?;
    poses_from(&crate::schema::animset().decode(&list.iter().find(|e| e.0 == set)?.1).ok()?)
}
/// `Cache::set_animations` names each animation once, but here every place counts.
fn poses_from(m: &serde_json::Map<String, Value>) -> Option<Poses> {
    let get = |k: &str| {
        let v = m.get(k).or_else(|| m.get("stand_walk")?.get(k))?.as_u64()?;
        (v != 0xffff && v < 0x7fff_ffff).then_some(v as u32)
    };
    let p = Poses { idle: get("stand"), walk: get("walk"), run: get("run"), back: get("walk_back"), right: get("walk_right"), left: get("walk_left"), idle_right: get("turn_other_way"), idle_left: get("turn") };
    (p != Poses::default()).then_some(p)
}

// ------------------------------------------------------------------- names

/// Name of an actor, also when it has none.
pub fn name(a: &Actor) -> String {
    if a.name.is_empty() { format!("Actor {}", a.id) } else { a.name.clone() }
}
/// Replaces a name that is not on the list by the first one that is.
pub(super) fn known(name: &mut String, list: Option<&Vec<String>>) {
    if let Some(first) = list.filter(|l| !l.contains(name)).and_then(|l| l.first()) {
        *name = first.clone();
    }
}
/// Points of the compass for an angle.
pub fn compass(angle: f32) -> &'static str {
    POINTS[((angle.to_degrees().rem_euclid(360.0) + 22.5) / 45.0) as usize % 8].0
}
const POINTS: [(&str, &str); 8] = [("N", "North"), ("NE", "North-east"), ("E", "East"), ("SE", "South-east"), ("S", "South"), ("SW", "South-west"), ("W", "West"), ("NW", "North-west")];

impl Keys {
    /// Name of a thing of the game. A few are read at once, the rest a moment later.
    fn name_of(&mut self, c: Option<&Cache>, of: Of, id: u32) -> String {
        if let Some(n) = self.names.get(&(of, id)) {
            return n.clone();
        }
        let (target, plain) = match of {
            Of::Item => ("item", "Item"),
            Of::Npc => ("npc", "NPC"),
            Of::Object => ("object", "Object"),
            Of::Effect => ("effect", "Effect"),
            Of::Model => ("model", "Model"),
            Of::Animation => ("animation", "Animation"),
            Of::Outfit | Of::Forged => ("", "Model"),
        };
        let plain = format!("{plain} {id}");
        let Some(c) = c.filter(|_| self.reads < 4) else { return plain };
        self.reads += 1;
        let n = if of == Of::Animation { c.internal(target, id).map(|n| nice(&n)) } else { c.name_of(target, id as i64) };
        let n = n.filter(|n| !n.is_empty() && n != "(no name)").unwrap_or(plain);
        self.names.insert((of, id), n.clone());
        n
    }
    fn source(&mut self, s: &Setup, c: Option<&Cache>, source: &Source) -> String {
        match source {
            Source::Item(i) => self.name_of(c, Of::Item, *i),
            Source::Npc(i) => self.name_of(c, Of::Npc, *i),
            Source::Object(i) => self.name_of(c, Of::Object, *i),
            Source::Effect(i) => self.name_of(c, Of::Effect, *i),
            Source::Model(i) => self.name_of(c, Of::Model, *i),
            Source::Person(l) => if l.woman { "Dressed woman" } else { "Dressed man" }.into(),
            Source::Forged(i) => s.forged(*i).map(|f| f.name.clone()).filter(|n| !n.is_empty()).unwrap_or(format!("Forged model {i}")),
        }
    }
}
/// What a key does, in a few words.
pub(super) fn brief(kit: &Kit, k: &mut Keys, c: Option<&Cache>, a: &Act) -> String {
    let s = &kit.setup;
    match a {
        Act::Camera(Shot { follow: Some(f), .. }) => s.actor(f.actor).map_or(String::new(), |a| format!("Follows {}", name(a))),
        Act::Camera(_) => String::new(),
        Act::Move(w) if w.path.is_empty() => "No path yet".into(),
        Act::Move(w) if w.path.len() == 1 => "Stands".into(),
        Act::Move(w) => format!("{} step{}{}", w.path.len() - 1, if w.path.len() == 2 { "" } else { "s" }, if w.looping { ", again and again" } else { "" }),
        Act::Animate(m) => m.active.map_or("Poses".into(), |i| k.name_of(c, Of::Animation, i)),
        Act::Turn(t) => format!("{} to {}", compass(t.from), compass(t.to)),
        Act::Show(on) => if *on { "Visible" } else { "Hidden" }.into(),
        Act::Model(m) => k.source(s, c, m),
        Act::Effect(e) => k.name_of(c, Of::Effect, e.id),
        Act::Text(t) => t.text.clone(),
        Act::Overhead(o) => match [&o.skull, &o.prayer].into_iter().flatten().cloned().collect::<Vec<_>>() {
            l if l.is_empty() => "Nothing".into(),
            l => l.join(", "),
        },
        Act::Health(h) => format!("{} of {}", h.now, h.most),
        Act::Hit(h) => h.damage.map_or(h.kind.clone(), |d| format!("{} {d}", h.kind)),
    }
}
/// What a track is for.
fn about(t: Track) -> &'static str {
    match t {
        Track::Camera => "Where the scene is seen from. Between two keyframes the camera glides from one view to the next.",
        Track::Move => "Walks along a path, tile by tile.",
        Track::Animate => "Plays an animation such as an attack or an emote, and says how somebody stands and walks.",
        Track::Turn => "Turns to a direction. By itself somebody looks where they go.",
        Track::Show => "Makes the actor appear or go away. It is visible until its first keyframe.",
        Track::Model => "Looks like something else from here on.",
        Track::Effect1 | Track::Effect2 => "Plays an effect on the actor, such as a spell. Two can be seen at the same time.",
        Track::Text => "Words above the head.",
        Track::Overhead => "Skull and prayer above the head, until the next keyframe.",
        Track::Health => "A health bar above the head.",
        _ => "A hitsplat with the damage. Four can be seen at the same time.",
    }
}

// ----------------------------------------------------------------- changes

/// Tracks that hold the same kind of keys.
fn alike(a: Track, b: Track) -> bool {
    a == b || [&Track::HITS[..], &Track::EFFECTS[..]].iter().any(|l| l.contains(&a) && l.contains(&b))
}
/// Without its number.
fn kind_name(t: Track) -> &'static str {
    match t {
        t if Track::HITS.contains(&t) => "Hitsplat",
        t if Track::EFFECTS.contains(&t) => "Effect",
        t => t.title(),
    }
}
/// Changes the same values in another key that were changed in this one, and leaves the others.
fn patch(to: &mut Value, old: &Value, new: &Value) {
    match (&mut *to, old, new) {
        (Value::Object(t), Value::Object(o), Value::Object(n)) if o.len() == n.len() && n.keys().all(|k| o.contains_key(k) && t.contains_key(k)) => {
            t.iter_mut().filter(|x| n.contains_key(x.0)).for_each(|(k, v)| patch(v, &o[k], &n[k]));
        }
        _ if old != new => *to = new.clone(),
        _ => {}
    }
}
fn change(kit: &mut Kit, keys: &[KeyAt], old: &Act, new: &Act) {
    // A model is one thing, half of one makes no sense.
    let values = if matches!(new, Act::Model(_)) || keys.len() < 2 { None } else { serde_json::to_value(old).ok().zip(serde_json::to_value(new).ok()) };
    each(kit, keys, |_, a| match &values {
        Some((old, new)) => {
            if let Ok(mut v) = serde_json::to_value(&*a) {
                patch(&mut v, old, new);
                if let Ok(v) = serde_json::from_value(v) {
                    *a = v;
                }
            }
        }
        None => *a = new.clone(),
    });
}
fn each(kit: &mut Kit, keys: &[KeyAt], mut f: impl FnMut(&KeyAt, &mut Act)) {
    kit.edit("change key", |s| {
        for k in keys {
            if let Some(x) = find_mut(s, k) {
                f(k, &mut x.act);
            }
        }
    });
}
/// Ticks for a turn at this many degrees per second, up to a whole tenth.
fn turn_time(from: f32, to: f32, rate: f32) -> Option<f64> {
    let d = (to - from).to_degrees().rem_euclid(360.0);
    let d = d.min(360.0 - d) as f64;
    (rate > 0.0).then(|| ((d / rate as f64 / TICK * 10.0 - 1e-3).ceil() / 10.0).max(0.0))
}
/// The usual values. What is hard to make again stays.
fn usual(a: &Act, own: Option<&Source>) -> Act {
    match a {
        Act::Camera(s) => Act::Camera(Shot { view: s.view, ..Default::default() }),
        Act::Move(w) => Act::Move(Walk { level: w.level, path: w.path.clone(), ..Default::default() }),
        Act::Animate(_) => Act::Animate(Moves::default()),
        Act::Turn(_) => Act::Turn(Turn::default()),
        Act::Show(_) => Act::Show(true),
        Act::Model(s) => Act::Model(own.unwrap_or(s).clone()),
        Act::Effect(e) => Act::Effect(Effect { id: e.id, ..Default::default() }),
        Act::Text(t) => Act::Text(Text { text: t.text.clone(), ..Default::default() }),
        Act::Overhead(_) => Act::Overhead(Overhead::default()),
        Act::Health(_) => Act::Health(Health::default()),
        Act::Hit(_) => Act::Hit(Hit::default()),
    }
}
/// Angles and distance to look at the middle of an actor from here.
fn towards(eye: [f32; 3], to: [f32; 3]) -> (f32, f32, f32) {
    let d: [f32; 3] = std::array::from_fn(|i| to[i] - eye[i]);
    let flat = d[0].hypot(d[2]);
    (d[0].atan2(d[2]), d[1].atan2(flat), flat.hypot(d[1]))
}
fn middle(kit: &Kit, actor: u32, tick: f64) -> Option<[f32; 3]> {
    let s = timeline::now(kit, actor, tick)?;
    // About a person as long as the model is not known.
    let high = kit.facts().height(&s.source).unwrap_or(900.0) * s.scale;
    Some([s.pos[0], s.pos[1] + high / 2.0, s.pos[2]])
}

// ------------------------------------------------------------------ window

#[derive(Default)]
pub(super) struct Keys {
    finder: Finder,
    /// The value the search is open for.
    open: Option<Slot>,
    names: HashMap<(Of, u32), String>,
    /// Names read in this frame.
    reads: usize,
    /// Text to find an actor.
    who: String,
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Slot {
    Active,
    Pose(usize),
    /// All poses of an NPC or item.
    Poses,
    Effect,
    Model,
}
/// What a button asks for that is different for each chosen key.
enum Do {
    Usual,
    /// Looks at the end (or the start) as it does at the playhead.
    Facing(bool),
    Calculate,
    View,
    Shorter,
    NoPath,
    Backwards,
    HideBefore,
    Copy(Track),
    Quick,
}

/// A line with a name at the left and what belongs to it.
fn line<R>(ui: &mut egui::Ui, name: &str, tip: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        let (r, resp) = ui.allocate_exact_size(vec2(82.0, 24.0), Sense::hover());
        ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, name, FontId::proportional(13.0), ui.visuals().weak_text_color());
        if !tip.is_empty() {
            resp.on_hover_text(tip);
        }
        ui.spacing_mut().item_spacing.x = 5.0;
        add(ui)
    })
    .inner
}
fn small(s: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(s).size(12.5))
}
/// Direction as a small compass to turn, degrees, and the points of the compass as a menu.
pub fn angle(ui: &mut egui::Ui, a: &mut f32) -> bool {
    let before = *a;
    let (r, resp) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click_and_drag());
    if let Some(p) = resp.interact_pointer_pos().filter(|p| p.distance(r.center()) > 2.0) {
        let d = p - r.center();
        *a = ((d.x.atan2(-d.y).to_degrees() / 5.0).round() * 5.0).rem_euclid(360.0).to_radians();
    }
    let v = ui.visuals();
    let c = r.center();
    ui.painter().circle(c, 12.0, v.extreme_bg_color, Stroke::new(1.0, if resp.hovered() { v.text_color() } else { v.weak_text_color() }));
    let way = vec2(a.sin(), -a.cos());
    ui.painter().line_segment([c, c + way * 9.5], Stroke::new(2.0, ACCENT));
    ui.painter().circle_filled(c + way * 9.0, 2.5, ACCENT);
    resp.on_hover_text("Drag to turn. North is up.");
    let mut d = (a.to_degrees().rem_euclid(360.0) as f64 * 10.0).round() / 10.0;
    if ui.add(egui::DragValue::new(&mut d).speed(1.0).max_decimals(1).suffix("°")).on_hover_text("Degrees from north to east").changed() {
        *a = d.rem_euclid(360.0).to_radians() as f32;
    }
    egui::ComboBox::from_id_salt("points").width(46.0).height(300.0).selected_text(compass(*a)).show_ui(ui, |ui| {
        for (i, (_, long)) in POINTS.iter().enumerate() {
            let to = (i as f32 * 45.0).to_radians();
            if ui.selectable_label((*a - to).abs() < 1e-3, *long).clicked() {
                *a = to;
            }
        }
    });
    *a != before
}
/// A small picture of how a camera speeds up and slows down.
fn curve(ui: &egui::Ui, r: egui::Rect, e: Ease, c: Color32) {
    let r = r.shrink(3.0);
    let at = |i: i32| pos2(r.left() + r.width() * i as f32 / 24.0, r.bottom() - r.height() * e.at(i as f64 / 24.0) as f32);
    ui.painter().add(egui::Shape::line((0..=24).map(at).collect(), Stroke::new(1.5, c)));
}
/// Names to choose from, or a field to write one while there is no list.
fn choice(ui: &mut egui::Ui, id: &str, value: &mut String, list: Option<&Vec<String>>, wide: f32) {
    match list {
        Some(l) => {
            egui::ComboBox::from_id_salt(id).width(wide).height(360.0).truncate().selected_text(value.as_str()).show_ui(ui, |ui| {
                for n in l {
                    ui.selectable_value(value, n.clone(), n);
                }
            });
        }
        None => drop(ui.add(egui::TextEdit::singleline(value).desired_width(wide))),
    }
}
fn choice_or_none(ui: &mut egui::Ui, id: &str, value: &mut Option<String>, list: Option<&Vec<String>>, wide: f32) {
    match list {
        Some(l) => {
            egui::ComboBox::from_id_salt(id).width(wide).height(360.0).truncate().selected_text(value.as_deref().unwrap_or("None")).show_ui(ui, |ui| {
                ui.selectable_value(value, None, "None");
                for n in l {
                    ui.selectable_value(value, Some(n.clone()), n);
                }
            });
        }
        None => {
            let mut s = value.clone().unwrap_or_default();
            if ui.add(egui::TextEdit::singleline(&mut s).hint_text("None").desired_width(wide)).changed() {
                *value = Some(s).filter(|s| !s.is_empty());
            }
        }
    }
}
/// A button with the name of what is chosen that opens the search.
fn searched(ui: &mut egui::Ui, keys: &mut Keys, slot: Slot, text: &str, tip: &str, room: f32) -> Response {
    let size = vec2(ui.available_width() - room, 24.0);
    let b = egui::Button::new(RichText::new(text).size(12.5)).truncate().selected(keys.open == Some(slot));
    let r = ui.add_sized(size, b).on_hover_text(format!("{tip}\nClick to search."));
    if r.clicked() {
        keys.toggle(slot);
    }
    r
}
impl Keys {
    fn toggle(&mut self, slot: Slot) {
        self.open = if self.open == Some(slot) { None } else { Some(slot) };
        self.finder.focus = self.open.is_some();
    }
    /// The search next to its button while it is open.
    fn search_at(&mut self, button: &Response, app: &mut App, slot: Slot, kinds: &[Of]) -> Option<Found> {
        // The click that opens it is not one outside of it.
        if self.open != Some(slot) || button.clicked() {
            return None;
        }
        let (mut stay, mut found) = (true, None);
        egui::Popup::from_response(button).align(egui::RectAlign::TOP_END).open_bool(&mut stay).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(310.0);
            found = self.finder.ui(ui, app, kinds, 290.0);
        });
        if !stay || found.is_some() {
            self.open = None;
        }
        found
    }
}
fn seconds(ticks: f64) -> String {
    let t = |v: f64| format!("{v:.2}").trim_end_matches('0').trim_end_matches('.').to_string();
    format!("{} ticks, {} s", t(ticks), t(ticks * TICK))
}

/// The settings beside the sheet.
pub(super) fn settings(ui: &mut egui::Ui, app: &mut App, t: &mut Timeline) {
    let mut keys = std::mem::take(&mut t.keys);
    if keys.reads >= 4 {
        ui.ctx().request_repaint();
    }
    keys.reads = 0;
    egui::ScrollArea::vertical().id_salt("key settings").auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.spacing_mut().interact_size.y = 24.0;
        ui.spacing_mut().button_padding = vec2(7.0, 3.0);
        // Not under the bar at the right.
        ui.set_max_width(ui.available_width() - 6.0);
        let first = t.last.filter(|k| app.kit.keys.contains(k)).or(app.kit.keys.first().copied());
        match first.and_then(|k| Some((k, find(&app.kit.setup, &k)?.clone()))) {
            Some((at, k)) => chosen(ui, app, t, &mut keys, at, k.act),
            None => offer(ui, app, t),
        }
    });
    t.keys = keys;
}

/// Without a chosen key: what can be added.
fn offer(ui: &mut egui::Ui, app: &mut App, t: &mut Timeline) {
    let kit = &mut app.kit;
    let main = kit.main.or(kit.setup.actors.first().map(|a| a.id).filter(|_| t.all));
    let (actor, track): Row = t.row.unwrap_or(main.map_or((None, Track::Camera), |m| (Some(m), Track::Move)));
    ui.label(RichText::new(track.title()).size(15.0).strong());
    if let Some(a) = actor.and_then(|a| kit.setup.actor(a)) {
        ui.label(RichText::new(name(a)).color(accent(ui)));
    }
    ui.label(RichText::new(about(track)).weak());
    ui.add_space(4.0);
    if ui.button(format!("Add a keyframe at {}", t.text(kit.time))).on_hover_text("It starts with what is so at the playhead").clicked() {
        t.last = timeline::add_key(kit, actor, track);
    }
    let Some(actor) = actor else { return tips(ui) };
    if kit.picked.len() > 1 && kit.picked.contains(&actor) && ui.button(format!("Add one to each of the {} chosen", kit.picked.len())).clicked() {
        let mut all = std::collections::BTreeSet::new();
        for a in kit.picked.clone() {
            all.extend(timeline::add_key(kit, Some(a), track));
        }
        kit.keys = all;
    }
    if track == Track::Health || Track::HITS.contains(&track) {
        let r = ui.button("Quick hitsplat and health").on_hover_text("Adds a hitsplat and a health bar with the damage taken off, both at the playhead");
        if r.clicked() {
            let tick = timeline::clean(kit.time);
            let to = if Track::HITS.contains(&track) { track } else { timeline::free_hit(kit, actor, tick) };
            let mut hit = Hit::default();
            known(&mut hit.kind, kit.scene.marks.as_deref().map(|m| &m.hits));
            kit.settle();
            timeline::quick_hit(kit, actor, to, tick, hit);
            kit.settle();
            let k = (Some(actor), to, tick.to_bits());
            (kit.keys, t.last) = ([k].into(), Some(k));
        }
    }
    tips(ui);
}
fn tips(ui: &mut egui::Ui) {
    ui.add_space(6.0);
    egui::CollapsingHeader::new(RichText::new("Mouse and keys").weak()).show(ui, |ui| {
        let list = [
            ("Double click", "adds a keyframe"),
            ("Drag", "moves keyframes, or chooses with a box"),
            ("Ctrl, Shift", "choose more"),
            ("Wheel", "zooms"),
            ("Shift+wheel, middle button", "scroll"),
            ("Space", "plays and stops"),
            ("Ctrl+Left, Right", "previous and next keyframe"),
            ("Shift+Left, Right", "a tenth of a tick"),
            ("Ctrl+A, C, X, V", "choose all, copy, cut, paste"),
            ("Ctrl+Z, Y", "undo, redo"),
            ("Delete", "deletes the chosen keyframes"),
        ];
        for (k, what) in list {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(RichText::new(k).size(12.0));
                ui.label(RichText::new(what).size(12.0).weak());
            });
        }
    });
}

fn chosen(ui: &mut egui::Ui, app: &mut App, t: &mut Timeline, keys: &mut Keys, at: KeyAt, old: Act) {
    let track = at.1;
    let all: Vec<KeyAt> = app.kit.keys.iter().filter(|k| alike(k.1, track)).copied().collect();
    let mut act = old.clone();
    let mut todo = None;
    // Name, time, and what is done with the whole key.
    ui.horizontal(|ui| {
        ui.label(RichText::new(if all.len() > 1 { kind_name(track) } else { track.title() }).size(15.0).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(small("Default")).on_hover_text("Back to the usual values").clicked() {
                todo = Some(Do::Usual);
            }
            let who = if all.len() > 1 { format!("{} keyframes", all.len()) } else { at.0.and_then(|a| app.kit.setup.actor(a)).map(name).unwrap_or_default() };
            let l = ui.add(egui::Label::new(RichText::new(who).color(accent(ui))).truncate());
            if all.len() > 1 {
                l.on_hover_text("A change goes to all of them, the rest of their values stays");
            }
        });
    });
    if all.len() < app.kit.keys.len() {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Several kinds are chosen, keep only").weak());
            let mut kinds: Vec<(&str, Track, usize)> = vec![];
            for k in &app.kit.keys {
                match kinds.iter_mut().find(|x| alike(x.1, k.1)) {
                    Some(x) => x.2 += 1,
                    None => kinds.push((kind_name(k.1), k.1, 1)),
                }
            }
            for (n, k, count) in kinds {
                if ui.add(small(format!("{n} {count}"))).clicked() {
                    app.kit.keys.retain(|x| alike(x.1, k));
                }
            }
        });
    }
    let tick = f64::from_bits(at.2);
    line(ui, "Time", "When it begins. Dragging the keyframe on the sheet does the same.", |ui| {
        let mut to = tick;
        let mut moved = ui.add(t.time_field(&mut to)).changed();
        if ui.add_enabled((app.kit.time - tick).abs() > 1e-6, small("To playhead")).on_hover_text("Move it to the time shown").clicked() {
            (to, moved) = (timeline::clean(app.kit.time), true);
        }
        if ui.add_enabled((app.kit.time - tick).abs() > 1e-6, small("Show")).on_hover_text("Go to its time").clicked() {
            (app.kit.time, app.kit.playing) = (tick, false);
        }
        if moved && to != tick {
            let (base, from) = t.moving.get_or_insert_with(|| (Base::new(&app.kit), tick));
            let by = base.shift(&mut app.kit, to - *from);
            t.last = Some((at.0, at.1, if by == 0.0 { *from } else { timeline::clean(*from + by) }.to_bits()));
        }
    });
    ui.separator();
    ui.push_id(kind_name(track), |ui| match &mut act {
        Act::Camera(s) => camera(ui, app, keys, tick, s, &mut todo),
        Act::Move(w) => path(ui, app, w, &mut todo),
        Act::Animate(m) => animation(ui, app, keys, m),
        Act::Turn(x) => turning(ui, t, x, &mut todo),
        Act::Show(on) => visible(ui, app, at, on, &mut todo),
        Act::Model(s) => model(ui, app, keys, at, s),
        Act::Effect(e) => effect(ui, app, keys, track, e, &mut todo),
        Act::Text(x) => {
            line(ui, "Lasts", "How long the words can be seen", |ui| ui.add(t.time_field(&mut x.lasts)));
            ui.add(egui::TextEdit::multiline(&mut x.text).hint_text("What it says").desired_rows(2).desired_width(f32::INFINITY));
        }
        Act::Overhead(o) => {
            let marks = app.kit.scene.marks.as_deref();
            let wide = (ui.available_width() - 100.0).clamp(80.0, 200.0);
            line(ui, "Skull", "The sign of somebody who attacked others", |ui| choice_or_none(ui, "skull", &mut o.skull, marks.map(|m| &m.skulls), wide));
            line(ui, "Prayer", "The sign of a prayer or curse", |ui| choice_or_none(ui, "prayer", &mut o.prayer, marks.map(|m| &m.prayers), wide));
        }
        Act::Health(h) => health(ui, app, t, h),
        Act::Hit(h) => hitsplat(ui, app, t, track, h, &mut todo),
    });
    // The keys may have moved above, then this waits for the next frame.
    if act != old && find(&app.kit.setup, &at).is_some() {
        change(&mut app.kit, &all, &old, &act);
    }
    if let Some(d) = todo {
        app.kit.settle();
        carry_out(&mut app.kit, &all, d);
        app.kit.settle();
    }
}

fn carry_out(kit: &mut Kit, all: &[KeyAt], what: Do) {
    match what {
        Do::Usual => {
            let own: HashMap<u32, Source> = kit.setup.actors.iter().map(|a| (a.id, a.source.clone())).collect();
            each(kit, all, |k, a| *a = usual(a, k.0.and_then(|x| own.get(&x))));
        }
        Do::Facing(end) => {
            let now: HashMap<KeyAt, f32> = all.iter().filter_map(|k| Some((*k, timeline::without(kit, k, kit.time)?.facing))).collect();
            each(kit, all, |k, a| {
                if let (Act::Turn(t), Some(f)) = (a, now.get(k)) {
                    *if end { &mut t.to } else { &mut t.from } = *f;
                }
            });
        }
        Do::Calculate => each(kit, all, |_, a| {
            if let Act::Turn(t) = a {
                t.lasts = turn_time(t.from, t.to, t.rate).unwrap_or(t.lasts);
            }
        }),
        Do::View => {
            let (v, time) = (timeline::eyes(kit), kit.time);
            let far: HashMap<KeyAt, f32> = all
                .iter()
                .filter_map(|k| {
                    let Act::Camera(Shot { follow: Some(f), .. }) = &find(&kit.setup, k)?.act else { return None };
                    Some((*k, towards(v.eye, middle(kit, f.actor, time)?).2))
                })
                .collect();
            each(kit, all, |k, a| {
                if let Act::Camera(s) = a {
                    s.view = v;
                    if let (Some(f), Some(d)) = (&mut s.follow, far.get(k)) {
                        f.distance = *d;
                    }
                }
            });
        }
        Do::Shorter | Do::NoPath | Do::Backwards => each(kit, all, |_, a| {
            if let Act::Move(w) = a {
                match what {
                    Do::Shorter => drop(w.path.pop()),
                    Do::NoPath => w.path.clear(),
                    _ => w.path.reverse(),
                }
            }
        }),
        Do::HideBefore => kit.edit("hide before", |s| {
            for k in all.iter().filter(|k| k.1 == Track::Show) {
                if s.keys(k.0, k.1).first().is_some_and(|x| x.tick > 0.0) {
                    s.put(k.0, k.1, crate::kit::Key { tick: 0.0, act: Act::Show(false) });
                }
            }
        }),
        Do::Copy(to) => {
            let list: Vec<_> = all.iter().filter_map(|k| Some((k.0, find(&kit.setup, k)?.clone()))).collect();
            kit.edit("copy key", |s| list.into_iter().for_each(|(a, k)| drop(s.put(a, to, k))));
        }
        Do::Quick => {
            let mut list: Vec<_> = all.iter().filter_map(|k| Some((k.0?, k.1, find(&kit.setup, k)?.clone()))).collect();
            // Later ones go on with what the earlier ones left.
            list.sort_by(|a, b| a.2.tick.total_cmp(&b.2.tick));
            for (actor, track, k) in list {
                if let Act::Hit(h) = k.act {
                    timeline::quick_hit(kit, actor, track, k.tick, h);
                }
            }
        }
    }
}

fn camera(ui: &mut egui::Ui, app: &mut App, keys: &mut Keys, tick: f64, s: &mut Shot, todo: &mut Option<Do>) {
    if ui.button("Take the view from now").on_hover_text("This keyframe gets the place and direction from which the scene is seen now").clicked() {
        *todo = Some(Do::View);
    }
    let title = |e| Ease::ALL.iter().find(|x| x.0 == e).map_or("", |x| x.1);
    line(ui, "To the next", "How the camera gets from this keyframe to the next one: evenly, or slower at the beginning or end", |ui| {
        let (r, _) = ui.allocate_exact_size(vec2(34.0, 24.0), Sense::hover());
        ui.painter().rect_filled(r, 4.0, ui.visuals().extreme_bg_color);
        curve(ui, r, s.ease, ACCENT);
        let wide = (ui.available_width() - 4.0).clamp(90.0, 170.0);
        egui::ComboBox::from_id_salt("ease").width(wide).height(420.0).truncate().selected_text(title(s.ease)).show_ui(ui, |ui| {
            for (e, name) in Ease::ALL {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(30.0, 22.0), Sense::hover());
                    curve(ui, r, e, ui.visuals().text_color());
                    ui.selectable_value(&mut s.ease, e, name);
                });
            }
        });
    });
    line(ui, "Follows", "The camera can keep looking at an actor while it moves", |ui| {
        let now = s.follow.map(|f| f.actor);
        let text = now.map_or("Nobody".into(), |a| app.kit.setup.actor(a).map_or("Somebody who is gone".into(), name));
        let mut to = now;
        egui::ComboBox::from_id_salt("follow").width((ui.available_width() - 4.0).clamp(90.0, 200.0)).height(320.0).truncate().selected_text(text).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
            let actors = &app.kit.setup.actors;
            if actors.len() > 10 {
                ui.add(egui::TextEdit::singleline(&mut keys.who).hint_text("Find an actor"));
            }
            let find = if actors.len() > 10 { keys.who.trim().to_lowercase() } else { String::new() };
            let mut done = ui.selectable_value(&mut to, None, "Nobody").clicked();
            for a in actors.iter().filter(|a| find.is_empty() || name(a).to_lowercase().contains(&find)) {
                done |= ui.selectable_value(&mut to, Some(a.id), name(a)).clicked();
            }
            if done {
                ui.close();
            }
        });
        if to != now {
            // From where the eye is now, turned to the actor.
            let look = to.and_then(|a| Some((a, towards(s.view.eye, middle(&app.kit, a, tick)?))));
            s.follow = look.map(|(actor, (yaw, pitch, distance))| {
                (s.view.yaw, s.view.pitch) = (yaw, pitch);
                Follow { actor, distance: distance.max(256.0) }
            });
        }
    });
    let far = |ui: &mut egui::Ui, v: &mut f32, sign: &'static str, tip: &str| {
        let mut x = *v as f64 / 512.0;
        if ui.add(egui::DragValue::new(&mut x).speed(0.05).max_decimals(2).prefix(sign)).on_hover_text(tip).changed() {
            *v = (x * 512.0) as f32;
        }
    };
    match &mut s.follow {
        Some(f) => line(ui, "Distance", "Tiles from the middle of the actor", |ui| {
            far(ui, &mut f.distance, "", "Tiles");
            f.distance = f.distance.max(16.0);
        }),
        None => line(ui, "Place", "Where the camera is, in tiles", |ui| {
            for (i, sign, tip) in [(0, "x ", "Tiles to the east"), (2, "y ", "Tiles to the north"), (1, "h ", "Tiles up")] {
                far(ui, &mut s.view.eye[i], sign, tip);
            }
        }),
    }
    line(ui, "Looks to", "Direction the camera looks in", |ui| angle(ui, &mut s.view.yaw));
    line(ui, "Up or down", "Degrees above the horizon; less than nothing looks down", |ui| {
        let mut d = (s.view.pitch.to_degrees() as f64 * 10.0).round() / 10.0;
        if ui.add(egui::DragValue::new(&mut d).speed(0.5).range(-89.0..=89.0).max_decimals(1).suffix("°")).changed() {
            s.view.pitch = d.to_radians() as f32;
        }
    });
    line(ui, "Zoom", "How much can be seen from the bottom to the top of the picture. Less is closer.", |ui| {
        let mut d = (s.view.wide.atan().to_degrees() as f64 * 20.0).round() / 10.0;
        if ui.add(egui::DragValue::new(&mut d).speed(0.5).range(2.0..=140.0).max_decimals(1).suffix("°")).changed() {
            s.view.wide = (d / 2.0).to_radians().tan() as f32;
        }
    });
}

/// Degrees for each second while turning.
fn rate(ui: &mut egui::Ui, v: &mut f32) {
    line(ui, "Turns", "How fast it turns, in degrees each second. In the game it is 281.", |ui| {
        ui.add(egui::DragValue::new(v).speed(5.0).range(0.0..=10000.0).max_decimals(1).suffix("° each s"));
        if ui.add_enabled(*v != TURN, small("Usual")).clicked() {
            *v = TURN;
        }
    });
}

fn path(ui: &mut egui::Ui, app: &mut App, w: &mut Walk, todo: &mut Option<Do>) {
    let act = Act::Move(w.clone());
    let time = lasts(&act, app.kit.facts());
    let s = match w.path.len() {
        0 => "It has no path yet, so it does nothing.".into(),
        1 => "It stands on the tile where the path starts.".into(),
        n => format!("{} step{}, takes {}", n - 1, if n == 2 { "" } else { "s" }, seconds(time)),
    };
    ui.label(s);
    ui.label(RichText::new("Steps are added in the picture of the scene.").size(12.0).weak());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        for (name, tip, d) in [("Last step off", "Takes away the end of the path", Do::Shorter), ("Clear", "Takes away the whole path", Do::NoPath), ("Backwards", "Goes the same way from the end to the start", Do::Backwards)] {
            if ui.add_enabled(!w.path.is_empty(), small(name)).on_hover_text(tip).clicked() {
                *todo = Some(d);
            }
        }
    });
    line(ui, "Speed", "Tiles for each tick. People walk 1 and run 2.", |ui| {
        ui.add(egui::DragValue::new(&mut w.speed).speed(0.05).range(0.0..=50.0).max_decimals(2));
        for (n, v) in [("Walk", 1.0), ("Run", 2.0)] {
            if ui.selectable_label(w.speed == v, RichText::new(n).size(12.5)).clicked() {
                w.speed = v;
            }
        }
    });
    rate(ui, &mut w.turn);
    line(ui, "Floor", "0 is the ground, 1 the floor above it", |ui| ui.add(egui::DragValue::new(&mut w.level).speed(0.05).range(0..=3)));
    ui.checkbox(&mut w.looping, "Again and again").on_hover_text("Goes back to the start and around once more, until the next movement");
}

const POSES: [(&str, &str); 8] = [
    ("Stands", "While standing"),
    ("Walks", "While walking"),
    ("Runs", "While going faster than one tile each tick"),
    ("Goes back", "While going to where the back is, until it has turned around"),
    ("To the right", "While walking to its right side"),
    ("To the left", "While walking to its left side"),
    ("Turns right", "While standing and turning to the right"),
    ("Turns left", "While standing and turning to the left"),
];
fn pose(p: &mut Poses, i: usize) -> &mut Option<u32> {
    match i {
        0 => &mut p.idle,
        1 => &mut p.walk,
        2 => &mut p.run,
        3 => &mut p.back,
        4 => &mut p.right,
        5 => &mut p.left,
        6 => &mut p.idle_right,
        _ => &mut p.idle_left,
    }
}
fn animation(ui: &mut egui::Ui, app: &mut App, keys: &mut Keys, m: &mut Moves) {
    let c = app.cache.clone();
    let mut one = |ui: &mut egui::Ui, app: &mut App, slot, name: &str, tip: &str, empty: &str, v: &mut Option<u32>| {
        let button = line(ui, name, tip, |ui| {
            let text = v.map_or(empty.to_string(), |i| match keys.name_of(c.as_deref(), Of::Animation, i) {
                n if n.ends_with(&format!(" {i}")) => n,
                n => format!("{n}  ({i})"),
            });
            let button = searched(ui, keys, slot, &text, tip, if v.is_some() { 32.0 } else { 0.0 });
            if v.is_some() && ui.add(small("✖")).on_hover_text("Take it away").clicked() {
                *v = None;
            }
            button
        });
        if let Some(f) = keys.search_at(&button, app, slot, &[Of::Animation]) {
            *v = Some(f.id);
        }
    };
    one(ui, app, Slot::Active, "Animation", "Plays instead of the poses below, such as an attack or an emote. It ends by itself unless it is repeated.", "None, only poses", &mut m.active);
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(m.active.is_some(), |ui| {
            ui.checkbox(&mut m.looping, "Repeat").on_hover_text("Starts again when it is over, until the next animation keyframe");
            ui.checkbox(&mut m.freeze, "Freeze").on_hover_text("Does not move, but stays as it is at the start below");
        });
    });
    line(ui, "Starts at", "Seconds into the animation at which it begins", |ui| {
        let most = m.active.and_then(|a| app.kit.facts().length(a));
        ui.add(egui::DragValue::new(&mut m.start).speed(0.02).range(0.0..=most.unwrap_or(600.0)).max_decimals(2).suffix(" s"));
        if let Some(l) = most {
            ui.label(RichText::new(format!("of {l:.2} s")).weak());
        }
    });
    ui.add_space(4.0);
    ui.label(RichText::new("Poses").strong()).on_hover_text("These play by themselves while the actor stands, walks or turns.\nEmpty ones are those of the model.");
    for (i, (name, tip)) in POSES.iter().enumerate() {
        one(ui, app, Slot::Pose(i), name, tip, "Its own", pose(&mut m.poses, i));
    }
    let button = ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let button = ui.add(small("Take all from...").selected(keys.open == Some(Slot::Poses))).on_hover_text("Search an NPC or a weapon to stand and walk like it");
        if button.clicked() {
            keys.toggle(Slot::Poses);
        }
        if ui.add(small("Unarmed")).on_hover_text("As people without a weapon").clicked() {
            m.poses = Poses { idle: Some(808), walk: Some(819), run: Some(824), ..Default::default() };
        }
        if ui.add_enabled(m.poses != Poses::default(), small("Its own")).on_hover_text("Clear all poses").clicked() {
            m.poses = Poses::default();
        }
        button
    });
    if let Some(f) = keys.search_at(&button.inner, app, Slot::Poses, &[Of::Npc, Of::Item]) {
        match c.as_deref().and_then(|c| poses_of(c, f.of, f.id)) {
            Some(p) => m.poses = p,
            None => app.say(format!("{} has no movements of its own", f.name), true),
        }
    }
}

fn turning(ui: &mut egui::Ui, t: &Timeline, x: &mut Turn, todo: &mut Option<Do>) {
    for (name, tip, end) in [("From", "Where it looks at the beginning", false), ("To", "Where it looks at the end", true)] {
        ui.push_id(name, |ui| {
            line(ui, name, tip, |ui| {
                angle(ui, if end { &mut x.to } else { &mut x.from });
                if ui.add(small("Now")).on_hover_text("Take the way it looks at the playhead, as if this keyframe were not there").clicked() {
                    *todo = Some(Do::Facing(end));
                }
            })
        });
    }
    line(ui, "Lasts", "It turns for this long and then looks along its path again.\nIf this is too short, it does not get to the end.", |ui| {
        ui.add(t.time_field(&mut x.lasts));
        if ui.add_enabled(x.rate > 0.0, small("Calculate")).on_hover_text("The time it needs to get to the end this fast").clicked() {
            *todo = Some(Do::Calculate);
        }
    });
    rate(ui, &mut x.rate);
    if let Some(need) = turn_time(x.from, x.to, x.rate).filter(|n| *n > x.lasts + 0.05 && x.lasts > 0.0) {
        ui.label(RichText::new(format!("Too short to get there, it needs {}.", t.text(need))).size(12.0).color(ui.visuals().warn_fg_color));
    }
}

fn visible(ui: &mut egui::Ui, app: &App, at: KeyAt, on: &mut bool, todo: &mut Option<Do>) {
    line(ui, "From here on", "", |ui| {
        ui.selectable_value(on, true, "Visible");
        ui.selectable_value(on, false, "Hidden");
    });
    ui.label(RichText::new("An actor is visible before its first keyframe.").size(12.0).weak());
    let first = app.kit.setup.keys(at.0, at.1).first().is_some_and(|k| k.tick.to_bits() == at.2 && k.tick > 0.0);
    if first && *on && ui.button("Hide it before this").on_hover_text("Adds a keyframe at the start, so that it appears here").clicked() {
        *todo = Some(Do::HideBefore);
    }
}

fn model(ui: &mut egui::Ui, app: &mut App, keys: &mut Keys, at: KeyAt, s: &mut Source) {
    let c = app.cache.clone();
    let now = keys.source(&app.kit.setup, c.as_deref(), s);
    let button = line(ui, "Looks like", "From here on, until the next model keyframe", |ui| searched(ui, keys, Slot::Model, &now, "Anything of the game, your outfits and forged models", 0.0));
    let own = at.0.and_then(|a| app.kit.setup.actor(a)).map(|a| a.source.clone());
    if let Some(own) = own {
        if ui.add_enabled(own != *s, small("Its own model")).on_hover_text("As the actor was made").clicked() {
            *s = own;
        }
    }
    if let Some(x) = keys.search_at(&button, app, Slot::Model, &Of::SOURCES).and_then(|f| f.source) {
        *s = x;
    }
}

fn effect(ui: &mut egui::Ui, app: &mut App, keys: &mut Keys, track: Track, e: &mut Effect, todo: &mut Option<Do>) {
    let c = app.cache.clone();
    let now = match keys.name_of(c.as_deref(), Of::Effect, e.id) {
        n if n.ends_with(&format!(" {}", e.id)) => n,
        n => format!("{n}  ({})", e.id),
    };
    let button = line(ui, "Effect", "What is seen on the actor", |ui| searched(ui, keys, Slot::Effect, &now, "Spells, special attacks and so on", 0.0));
    if let Some(f) = keys.search_at(&button, app, Slot::Effect, &[Of::Effect]) {
        e.id = f.id;
    }
    line(ui, "Height", "How far above the feet, in tiles", |ui| {
        let mut h = e.height as f64 / 512.0;
        if ui.add(egui::DragValue::new(&mut h).speed(0.02).max_decimals(2).suffix(" tiles")).changed() {
            e.height = (h * 512.0) as f32;
        }
    });
    ui.checkbox(&mut e.looping, "Again and again").on_hover_text("Starts again when it is over, until the next keyframe on this track");
    copies(ui, &Track::EFFECTS, track, todo);
}
/// Buttons to put the same key on the other tracks of its kind.
fn copies(ui: &mut egui::Ui, list: &[Track], track: Track, todo: &mut Option<Do>) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.label(RichText::new("Copy to").size(13.0).weak());
        for to in list.iter().filter(|t| **t != track) {
            if ui.add(small(to.title().rsplit(' ').next().unwrap_or(""))).on_hover_text(format!("The same on {} at the same time", to.title())).clicked() {
                *todo = Some(Do::Copy(*to));
            }
        }
    });
}

fn health(ui: &mut egui::Ui, app: &App, t: &Timeline, h: &mut Health) {
    line(ui, "Lasts", "How long the bar can be seen", |ui| ui.add(t.time_field(&mut h.lasts)));
    let wide = (ui.available_width() - 100.0).clamp(80.0, 200.0);
    line(ui, "Bar", "What the bar looks like", |ui| choice(ui, "bar", &mut h.bar, app.kit.scene.marks.as_deref().map(|m| &m.bars), wide));
    line(ui, "Most", "Life points when nothing is missing", |ui| ui.add(egui::DragValue::new(&mut h.most).speed(20.0).range(1..=100_000_000)));
    line(ui, "Now", "Life points that are left", |ui| {
        ui.add(egui::DragValue::new(&mut h.now).speed(20.0).range(0..=h.most));
        if ui.add_enabled(h.now < h.most, small("Full")).clicked() {
            h.now = h.most;
        }
        ui.label(RichText::new(format!("{:.0} %", h.now as f32 / h.most.max(1) as f32 * 100.0)).weak());
    });
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().min(290.0), 7.0), Sense::hover());
    let mut left = r;
    left.set_width(r.width() * (h.now as f32 / h.most.max(1) as f32).min(1.0));
    ui.painter().rect_filled(r, 3.0, Color32::from_rgb(130, 40, 36));
    ui.painter().rect_filled(left, 3.0, Color32::from_rgb(84, 160, 70));
}

fn hitsplat(ui: &mut egui::Ui, app: &App, t: &Timeline, track: Track, h: &mut Hit, todo: &mut Option<Do>) {
    let wide = (ui.available_width() - 100.0).clamp(80.0, 200.0);
    line(ui, "Kind", "What the hitsplat looks like", |ui| choice(ui, "kind", &mut h.kind, app.kit.scene.marks.as_deref().map(|m| &m.hits), wide));
    line(ui, "Damage", "The number on it. Without one only the sign is seen.", |ui| {
        let mut on = h.damage.is_some();
        if ui.checkbox(&mut on, "").changed() {
            h.damage = on.then_some(100);
        }
        if let Some(d) = &mut h.damage {
            ui.add(egui::DragValue::new(d).speed(5.0).range(0..=10_000_000));
        }
    });
    line(ui, "Lasts", "How long it can be seen. The usual time is a second.", |ui| {
        let mut own = h.lasts.is_some();
        if ui.checkbox(&mut own, "").on_hover_text("Another time than usual").changed() {
            h.lasts = own.then_some(2.0);
        }
        match &mut h.lasts {
            Some(l) => drop(ui.add(t.time_field(l))),
            None => drop(ui.label(RichText::new("Usual time").weak())),
        }
    });
    copies(ui, &Track::HITS, track, todo);
    if ui.add_enabled(h.damage.is_some(), egui::Button::new("Quick hitsplat and health")).on_hover_text("Adds a health bar at the same time with this damage taken off what was left").clicked() {
        *todo = Some(Do::Quick);
    }
}

#[cfg(test)]
impl Keys {
    /// Opens the search of an editor, for pictures.
    pub fn search(&mut self, t: Track) {
        self.open = Some(if t == Track::Model { Slot::Model } else { Slot::Active });
        self.finder.text = if t == Track::Model { "jad" } else { "whip" }.into();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::{Key, View};
    use std::f32::consts::{FRAC_PI_2, PI};

    #[test]
    fn only_what_changed() {
        let mut k = Kit::default();
        k.setup.actors.push(Actor { id: 1, ..Default::default() });
        let texts = [("a", 2.0), ("b", 3.0)].map(|(t, lasts)| Act::Text(Text { lasts, text: t.into() }));
        for (i, a) in texts.iter().enumerate() {
            k.setup.put(Some(1), Track::Text, Key { tick: i as f64, act: a.clone() });
        }
        let at = [0.0f64, 1.0].map(|t| (Some(1), Track::Text, t.to_bits()));
        change(&mut k, &at, &texts[0], &Act::Text(Text { lasts: 7.5, text: "a".into() }));
        assert_eq!(k.setup.keys(Some(1), Track::Text).iter().map(|k| k.act.clone()).collect::<Vec<_>>(), [("a", 7.5), ("b", 7.5)].map(|(t, lasts)| Act::Text(Text { lasts, text: t.into() })));
        // Something that was not there before, and something else instead.
        let shot = |f| serde_json::to_value(Act::Camera(Shot { follow: f, view: View { yaw: 0.1, ..Default::default() }, ..Default::default() })).unwrap();
        let follow = Some(Follow { actor: 4, distance: 0.3 });
        let mut to = serde_json::to_value(Act::Camera(Shot { ease: Ease::OutQuint, ..Default::default() })).unwrap();
        patch(&mut to, &shot(None), &shot(follow));
        assert_eq!(serde_json::from_value::<Act>(to).unwrap(), Act::Camera(Shot { ease: Ease::OutQuint, follow, ..Default::default() }));
    }
    #[test]
    fn time_of_a_turn() {
        // Half a turn at the usual speed is 0.64 s, a bit more than one tick.
        assert_eq!(turn_time(0.0, PI, TURN), Some(1.1));
        assert_eq!(turn_time(0.1, 2.0 * PI - 0.1, 0.0), None);
        assert_eq!(turn_time(PI / 4.0, -PI / 4.0, 150.0), Some(1.0));
        assert_eq!(turn_time(1.0, 1.0, TURN), Some(0.0));
        assert_eq!([0.0, 0.8, FRAC_PI_2, -FRAC_PI_2, 6.2].map(compass), ["N", "NE", "E", "W", "N"]);
    }
    #[test]
    fn looking_at_somebody() {
        let (yaw, pitch, far) = towards([0.0, 100.0, 0.0], [300.0, 100.0, 0.0]);
        assert!((yaw - FRAC_PI_2).abs() < 1e-6 && pitch.abs() < 1e-6 && (far - 300.0).abs() < 1e-3);
        assert!(towards([0.0, 100.0, 0.0], [0.0, 0.0, 100.0]).1 < -0.7, "down");
    }
    #[test]
    fn names_of_poses() {
        let m = serde_json::json!({"stand_walk": {"stand": 1, "walk": 1}, "walk_back": 3, "turn": 4, "run": 65535, "run_left": 9});
        assert_eq!(poses_from(m.as_object().unwrap()), Some(Poses { idle: Some(1), walk: Some(1), back: Some(3), idle_left: Some(4), ..Default::default() }));
        assert_eq!(poses_from(&Default::default()), None);
    }
    /// RSCT_CACHE=folder cargo test -- --ignored
    #[test]
    #[ignore]
    fn from_the_cache() {
        let c = Arc::new(Cache::new(crate::source::open_dir(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").as_ref()).unwrap(), None));
        // A man, and an abyssal whip.
        for (of, id) in [(Of::Npc, 1), (Of::Item, 4151)] {
            let p = poses_of(&c, of, id).unwrap_or_else(|| panic!("{of:?}"));
            println!("{of:?} {p:?} {:?}", p.idle.and_then(|i| c.internal("animation", i)));
            assert!(p.idle.is_some() && p.walk.is_some());
        }
        let ctx = egui::Context::default();
        let t = crate::sys::Instant::now();
        let rows = loop {
            if let Some(r) = animations(&ctx, &c) {
                break r;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        let hit = Query::new("whip").best(&rows, 5).0;
        println!("{} animations in {:?}: {:?}", rows.len(), t.elapsed(), hit.iter().map(|i| rows[*i as usize].title()).collect::<Vec<_>>());
        assert!(rows.len() > 10_000 && !hit.is_empty() && Arc::ptr_eq(&rows, &animations(&ctx, &c).unwrap()));
    }
}
