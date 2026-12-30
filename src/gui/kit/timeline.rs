//! The timeline below the picture, with the settings of the chosen keyframe (`keys`) beside it.
use super::keys::{self, Keys};
use super::{KeyAt, Kit};
use crate::gui::{ACCENT, App};
use crate::kit::play::{Facts, Play, Shown, lasts, length};
use crate::kit::{Act, Actor, Hit, Key, Moves, Place, Setup, Shot, TICK, Track, Turn, View, Walk};
use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, PointerButton, Pos2, Rect, Response, RichText, Sense, Stroke, StrokeKind, pos2, vec2};
use std::collections::{BTreeMap, BTreeSet};

/// A line of the sheet: whose (nothing is the camera), and which track.
pub type Row = (Option<u32>, Track);

const CAMERA: Row = (None, Track::Camera);
/// Heights in pixels.
const ROW: f32 = 21.0;
const RULER: f32 = 22.0;
/// Room before tick 0, so that a key there can be seen whole.
const EDGE: f32 = 12.0;
/// How far from a key a click still counts.
const NEAR: f32 = 7.0;
/// A dragged key sticks to the playhead within this many pixels.
const STICK: f32 = 5.0;
/// Pixels of a tick.
const ZOOM: std::ops::RangeInclusive<f32> = 0.02..=400.0;

// ------------------------------------------------------------------ logic

/// To whole ticks or tenths.
pub fn snap(tick: f64, tenths: bool) -> f64 {
    if tenths { clean((tick * 10.0).round() / 10.0) } else { clean(tick.round()) }
}
/// Without the dust that sums leave behind, and never before the start.
pub fn clean(tick: f64) -> f64 {
    let t = (tick * 1000.0).round() / 1000.0;
    if t > 0.0 { t } else { 0.0 }
}
fn key_at((actor, track): Row, tick: f64) -> KeyAt {
    (actor, track, tick.to_bits())
}
fn tick_of(k: &KeyAt) -> f64 {
    f64::from_bits(k.2)
}
/// The key itself.
pub(super) fn find<'a>(s: &'a Setup, k: &KeyAt) -> Option<&'a Key> {
    let list = s.keys(k.0, k.1);
    list.binary_search_by(|x| x.tick.total_cmp(&tick_of(k))).ok().map(|i| &list[i])
}
pub(super) fn find_mut<'a>(s: &'a mut Setup, k: &KeyAt) -> Option<&'a mut Key> {
    let list = match k.0 {
        None => &mut s.camera,
        Some(a) => s.actor_mut(a)?.tracks.get_mut(&k.1)?,
    };
    list.binary_search_by(|x| x.tick.total_cmp(&tick_of(k))).ok().map(|i| &mut list[i])
}
fn set_row(s: &mut Setup, (actor, track): Row, mut list: Vec<Key>) {
    list.sort_by(|a, b| a.tick.total_cmp(&b.tick));
    match actor {
        None => s.camera = list,
        Some(a) => {
            let Some(a) = s.actor_mut(a) else { return };
            if list.is_empty() { a.tracks.remove(&track) } else { a.tracks.insert(track, list) };
        }
    }
}

/// Rows as they were before keys on them are moved: what a key passes on its way stays.
pub(super) struct Base {
    rows: Vec<(Row, Vec<Key>)>,
    keys: BTreeSet<KeyAt>,
}
impl Base {
    /// Of the chosen keys.
    pub fn new(kit: &Kit) -> Self {
        let rows: BTreeSet<Row> = kit.keys.iter().map(|k| (k.0, k.1)).collect();
        Self { rows: rows.into_iter().map(|r| (r, kit.setup.keys(r.0, r.1).to_vec())).collect(), keys: kit.keys.clone() }
    }
    /// Puts the keys so many ticks later than they were. All keep their distances, also when the
    /// first one gets to the start. Returns how far they went.
    pub fn shift(&self, kit: &mut Kit, by: f64) -> f64 {
        let by = by.max(-self.keys.iter().map(tick_of).fold(f64::INFINITY, f64::min));
        let to = |t: f64| if by == 0.0 { t } else { clean(t + by) };
        kit.edit("move keys", |s| {
            for (row, old) in &self.rows {
                let mut new: BTreeMap<u64, Key> = BTreeMap::new();
                // Times are never negative, so their bits are in the same order.
                let (go, stay): (Vec<&Key>, Vec<&Key>) = old.iter().partition(|k| self.keys.contains(&key_at(*row, k.tick)));
                new.extend(stay.into_iter().map(|k| (k.tick.to_bits(), k.clone())));
                new.extend(go.into_iter().map(|k| (to(k.tick).to_bits(), Key { tick: to(k.tick), act: k.act.clone() })));
                set_row(s, *row, new.into_values().collect());
            }
        });
        kit.keys = self.keys.iter().map(|k| (k.0, k.1, to(tick_of(k)).to_bits())).collect();
        by
    }
}

/// Deletes the chosen keys.
pub fn delete(kit: &mut Kit) {
    let base = Base::new(kit);
    kit.settle();
    kit.edit("delete keys", |s| {
        for (row, old) in base.rows {
            set_row(s, row, old.into_iter().filter(|k| !base.keys.contains(&key_at(row, k.tick))).collect());
        }
    });
    kit.settle();
}
/// Remembers the chosen keys for `paste`. Returns how many.
pub fn copy(kit: &mut Kit) -> usize {
    let list: Vec<_> = kit.keys.iter().filter_map(|k| Some((k.0, k.1, find(&kit.setup, k)?.clone()))).collect();
    if !list.is_empty() {
        kit.copied = list;
        return kit.copied.len();
    }
    0
}
/// Who gets copied keys. Those of the camera always go back to the camera.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Paste {
    /// All of them to every picked actor.
    Each,
    /// Each to the actor it came from.
    Origin,
    Only(u32),
}
/// Puts copied keys at the playhead, with the distances they had. They are chosen afterwards.
pub fn paste(kit: &mut Kit, how: Paste) -> usize {
    let first = kit.copied.iter().map(|k| k.2.tick).fold(f64::INFINITY, f64::min);
    let to: Vec<u32> = match how {
        Paste::Each => kit.picked.iter().copied().collect(),
        Paste::Only(a) => vec![a],
        Paste::Origin => vec![],
    };
    let mut new: BTreeMap<KeyAt, Key> = BTreeMap::new();
    let mut put = |actor: Option<u32>, track: Track, k: &Key| {
        let tick = clean(k.tick - first + kit.time);
        new.entry(key_at((actor, track), tick)).or_insert(Key { tick, act: k.act.clone() });
    };
    for (from, track, k) in &kit.copied {
        if from.is_none() || how == Paste::Origin && from.is_some_and(|a| kit.setup.actor(a).is_some()) {
            put(*from, *track, k);
        }
    }
    for a in to.into_iter().filter(|a| kit.setup.actor(*a).is_some()) {
        // Its own ones count more than those of others at the same time.
        let (own, others): (Vec<_>, Vec<_>) = kit.copied.iter().filter(|k| k.0.is_some()).partition(|k| k.0 == Some(a));
        own.into_iter().chain(others).for_each(|(_, track, k)| put(Some(a), *track, k));
    }
    let n = new.len();
    if n > 0 {
        let keys = new.keys().copied().collect();
        kit.settle();
        kit.edit("paste keys", |s| new.into_iter().for_each(|(at, k)| drop(s.put(at.0, at.1, k))));
        kit.settle();
        kit.keys = keys;
    }
    n
}
/// To the next or previous key of the camera and the picked actors, or of all when none is picked.
pub fn jump(kit: &mut Kit, forward: bool) {
    let s = &kit.setup;
    let actors = s.actors.iter().filter(|a| kit.picked.is_empty() || kit.picked.contains(&a.id));
    let ticks = actors.flat_map(|a| a.tracks.values()).chain([&s.camera]).flatten().map(|k| k.tick);
    let far = 1e-6;
    let to = if forward { ticks.filter(|t| *t > kit.time + far).min_by(f64::total_cmp) } else { ticks.filter(|t| *t < kit.time - far).max_by(f64::total_cmp) };
    if let Some(t) = to {
        (kit.time, kit.playing) = (t, false);
    }
}

fn shown(a: Actor, tick: f64, f: &dyn Facts) -> Option<Shown> {
    let s = Setup { actors: vec![a], ..Default::default() };
    Play::default().at(&s, tick, f).actors.pop()
}
/// An actor as it is at some time, also if it is not visible then.
pub fn now(kit: &Kit, actor: u32, tick: f64) -> Option<Shown> {
    without(kit, &(Some(actor), Track::Show, u64::MAX), tick)
}
/// The same as if this key were not there.
pub(super) fn without(kit: &Kit, k: &KeyAt, tick: f64) -> Option<Shown> {
    let mut a = kit.setup.actor(k.0?)?.clone();
    a.hidden = false;
    a.tracks.remove(&Track::Show);
    if let Some(l) = a.tracks.get_mut(&k.1) {
        l.retain(|x| x.tick.to_bits() != k.2);
    }
    shown(a, tick, kit.facts())
}
fn tile_of(s: &Shown) -> [i32; 2] {
    [s.pos[0], s.pos[2]].map(|v| (v / 512.0).floor() as i32)
}
/// Where the eyes are now.
pub(super) fn eyes(kit: &Kit) -> View {
    let v = kit.scene.view;
    if v.wide > 0.0 {
        return v;
    }
    match kit.setup.place {
        Place::World(v) if v.wide > 0.0 => v,
        _ => View { wide: 0.62, ..v },
    }
}
/// What a new key does: what is so at that time, with the settings of the key before.
fn fresh(kit: &Kit, row: Row, tick: f64) -> Option<Act> {
    let (actor, track) = row;
    let list = kit.setup.keys(actor, track);
    let last = list[..list.partition_point(|k| k.tick <= tick)].last().map(|k| k.act.clone());
    let Some(a) = actor else {
        let ease = if let Some(Act::Camera(s)) = last { s.ease } else { Default::default() };
        return (track == Track::Camera).then(|| Act::Camera(Shot { ease, view: eyes(kit), follow: None }));
    };
    let s = now(kit, a, tick)?;
    let marks = kit.scene.marks.as_deref();
    Some(match track {
        Track::Camera => return None,
        Track::Move => {
            let w = if let Some(Act::Move(w)) = last { w } else { Walk::default() };
            Act::Move(Walk { level: s.level, path: vec![tile_of(&s)], looping: false, ..w })
        }
        Track::Animate => {
            let poses = if let Some(Act::Animate(m)) = last { m.poses } else { Default::default() };
            Act::Animate(Moves { poses, ..Default::default() })
        }
        Track::Turn => {
            let t = if let Some(Act::Turn(t)) = last { t } else { Turn::default() };
            Act::Turn(Turn { from: s.facing, to: s.facing, ..t })
        }
        // Somebody is there until a key says otherwise.
        Track::Show => Act::Show(matches!(last, Some(Act::Show(false)))),
        Track::Model => Act::Model(s.source),
        Track::Effect1 | Track::Effect2 => last.unwrap_or(Act::Effect(Default::default())),
        Track::Text => last.unwrap_or(Act::Text(Default::default())),
        Track::Overhead => last.unwrap_or(Act::Overhead(Default::default())),
        Track::Health => last.unwrap_or_else(|| {
            let mut h = crate::kit::Health::default();
            keys::known(&mut h.bar, marks.map(|m| &m.bars));
            Act::Health(h)
        }),
        Track::Hit1 | Track::Hit2 | Track::Hit3 | Track::Hit4 => last.unwrap_or_else(|| {
            let mut h = Hit::default();
            keys::known(&mut h.kind, marks.map(|m| &m.hits));
            Act::Hit(h)
        }),
    })
}
/// Adds a key at the playhead with values from now, and chooses it. One that is there already is
/// only chosen. The camera has no actor.
pub fn add_key(kit: &mut Kit, actor: Option<u32>, track: Track) -> Option<KeyAt> {
    add_key_at(kit, (actor, track), clean(kit.time))
}
fn add_key_at(kit: &mut Kit, row: Row, tick: f64) -> Option<KeyAt> {
    let at = key_at(row, tick);
    if find(&kit.setup, &at).is_none() {
        let act = fresh(kit, row, tick)?;
        kit.settle();
        kit.edit("add key", |s| s.put(row.0, row.1, Key { tick, act }));
        kit.settle();
    }
    kit.keys = [at].into();
    Some(at)
}

/// The movement key that steps are for: the only chosen one of this actor, or the last one that
/// has begun.
pub fn movement(kit: &Kit, actor: u32) -> Option<KeyAt> {
    let mut chosen = kit.keys.iter().filter(|k| (k.0, k.1) == (Some(actor), Track::Move));
    if let (Some(k), None) = (chosen.next(), chosen.next()) {
        return Some(*k);
    }
    let list = kit.setup.keys(Some(actor), Track::Move);
    list[..list.partition_point(|k| k.tick <= kit.time)].last().map(|k| key_at((Some(actor), Track::Move), k.tick))
}
fn walk<'a>(s: &'a Setup, k: &KeyAt) -> Option<&'a Walk> {
    if let Act::Move(w) = &find(s, k)?.act { Some(w) } else { None }
}
/// Level and tile from which the next step goes: the end of the path, or where the actor stands.
pub fn path_end(kit: &Kit, actor: u32) -> Option<(u8, [i32; 2])> {
    let w = movement(kit, actor).and_then(|k| walk(&kit.setup, &k)).and_then(|w| Some((w.level, *w.path.last()?)));
    w.or_else(|| now(kit, actor, kit.time).map(|s| (s.level, tile_of(&s))))
}
/// Makes the path of the current movement key longer, or starts a movement at the playhead.
pub fn add_steps(kit: &mut Kit, actor: u32, level: u8, tiles: Vec<[i32; 2]>) {
    let Some((_, from)) = path_end(kit, actor) else { return };
    if tiles.is_empty() {
        return;
    }
    let at = movement(kit, actor);
    let tick = at.map_or(clean(kit.time), |k| tick_of(&k));
    let mut w = at.and_then(|k| walk(&kit.setup, &k)).cloned().unwrap_or_default();
    if w.path.is_empty() {
        w.path.push(from);
    }
    // The way may begin with the tile it starts from.
    let skip = (w.path.last() == tiles.first()) as usize;
    w.path.extend(&tiles[skip..]);
    w.level = level;
    kit.edit("path", |s| s.put(Some(actor), Track::Move, Key { tick, act: Act::Move(w) }));
}
fn cut(kit: &mut Kit, actor: u32, all: bool) {
    let Some(k) = movement(kit, actor) else { return };
    if walk(&kit.setup, &k).is_none_or(|w| w.path.is_empty()) {
        return;
    }
    kit.edit("path", |s| {
        if let Some(Key { act: Act::Move(w), .. }) = find_mut(s, &k) {
            w.path.truncate(if all { 0 } else { w.path.len() - 1 });
        }
    });
}
/// Takes the last step off the path of the current movement key.
pub fn remove_step(kit: &mut Kit, actor: u32) {
    cut(kit, actor, false);
}
/// Leaves the current movement key without a path.
pub fn clear_steps(kit: &mut Kit, actor: u32) {
    cut(kit, actor, true);
}

/// Adds a hitsplat and a health key at the same time with the damage taken off.
pub fn quick_hit(kit: &mut Kit, actor: u32, track: Track, tick: f64, hit: Hit) {
    if kit.setup.actor(actor).is_none() || !Track::HITS.contains(&track) {
        return;
    }
    let health = kit.setup.keys(Some(actor), Track::Health);
    let mut h = match health[..health.partition_point(|k| k.tick <= tick)].last() {
        Some(Key { act: Act::Health(h), .. }) => h.clone(),
        _ => match fresh(kit, (Some(actor), Track::Health), tick) {
            Some(Act::Health(h)) => h,
            _ => return,
        },
    };
    h.now = h.now.saturating_sub(hit.damage.unwrap_or(0));
    kit.edit("quick hit", |s| {
        s.put(Some(actor), track, Key { tick, act: Act::Hit(hit) });
        s.put(Some(actor), Track::Health, Key { tick, act: Act::Health(h) });
    });
}
/// The first place where no hitsplat is seen at this time.
pub(super) fn free_hit(kit: &Kit, actor: u32, tick: f64) -> Track {
    let used = |t: &Track| kit.setup.keys(Some(actor), *t).iter().any(|k| k.tick <= tick && tick < k.tick + lasts(&k.act, kit.facts()));
    Track::HITS.into_iter().find(|t| !used(t)).unwrap_or(Track::Hit1)
}

// ------------------------------------------------------------------ state

enum Drag {
    /// Nothing happens until the mouse has moved; without that it is a click.
    Keys { from: f64, grabbed: KeyAt, base: Base, by: f64, moved: bool, was: bool },
    /// From a tick and a height in the sheet. Nothing as height is the row of the camera.
    Box { from: (f64, f32), keep: BTreeSet<KeyAt>, moved: bool },
}
pub struct Timeline {
    /// Times are shown in seconds instead of ticks.
    pub seconds: bool,
    /// Keys and the playhead go to tenths of a tick instead of whole ticks.
    pub tenths: bool,
    /// Every actor with its three summary tracks, instead of everything of one.
    pub all: bool,
    pub looping: bool,
    /// The row clicked last.
    pub row: Option<Row>,
    /// The key clicked last; its values are shown when several are chosen.
    pub(super) last: Option<KeyAt>,
    /// Pixels of a tick; 0 makes everything fit.
    zoom: f32,
    /// Tick at the left edge.
    scroll: f64,
    /// Pixels the rows are scrolled down.
    down: f32,
    drag: Option<Drag>,
    /// Where the right button was clicked.
    menu: Option<(Row, f64)>,
    /// Asks who gets the copied keys.
    ask: Option<Pos2>,
    space: bool,
    focus: Option<egui::Id>,
    /// Rows from before the time of a key was changed by its field.
    pub(super) moving: Option<(Base, f64)>,
    pub(super) keys: Keys,
    /// Where the times are, without the ruler.
    sheet: Rect,
    /// The time when it was drawn last, and the row that was brought into sight.
    shown_time: f64,
    shown_row: Option<Row>,
}
impl Default for Timeline {
    fn default() -> Self {
        Self { seconds: false, tenths: false, all: false, looping: false, row: None, last: None, zoom: 0.0, scroll: 0.0, down: 0.0, drag: None, menu: None, ask: None, space: false, focus: None, moving: None, keys: Keys::default(), sheet: Rect::ZERO, shown_time: 0.0, shown_row: None }
    }
}
impl Timeline {
    /// Goes on playing. Call this once for each picture, with the seconds since the last one.
    pub fn advance(kit: &mut Kit, dt: f64) {
        if !kit.playing {
            return;
        }
        let end = length(&kit.setup, kit.facts());
        let t = kit.time + dt.max(0.0) / TICK;
        if t < end {
            kit.time = t;
        } else if kit.timeline.looping && end > 0.0 {
            kit.time = t % end;
        } else {
            (kit.time, kit.playing) = (end, false);
        }
    }
    /// Plays or stops. At the end it begins again.
    pub fn toggle(kit: &mut Kit) {
        let end = length(&kit.setup, kit.facts());
        kit.playing = !kit.playing && end > 0.0;
        if kit.playing && kit.time >= end - 1e-9 {
            kit.time = 0.0;
        }
    }
    /// Shows all of the scene, for example after opening one.
    pub fn fit(&mut self) {
        self.zoom = 0.0;
    }
    /// Actors with rows.
    fn actors<'a>(&self, kit: &'a Kit) -> Vec<&'a Actor> {
        let s = &kit.setup;
        if self.all { s.actors.iter().filter(|a| kit.picked.is_empty() || kit.picked.contains(&a.id)).collect() } else { kit.main.and_then(|m| s.actor(m)).into_iter().collect() }
    }
    /// All rows below that of the camera.
    fn rows(&self, kit: &Kit) -> Vec<Row> {
        self.actors(kit).into_iter().flat_map(|a| if self.all { &a.summary[..] } else { &Track::ALL[..] }.iter().map(|t| (Some(a.id), *t))).collect()
    }
    /// A time as it is shown.
    pub(super) fn text(&self, tick: f64) -> String {
        let v = if self.seconds { tick * TICK } else { tick };
        let t = format!("{v:.2}");
        let t = t.trim_end_matches('0').trim_end_matches('.');
        if self.seconds { format!("{t} s") } else { t.into() }
    }
    /// A field for a time, with its unit.
    pub(super) fn time_field<'a>(&self, tick: &'a mut f64) -> egui::DragValue<'a> {
        self.bare_field(tick).suffix(if self.seconds { " s" } else { " ticks" })
    }
    fn bare_field<'a>(&self, tick: &'a mut f64) -> egui::DragValue<'a> {
        let k = if self.seconds { TICK } else { 1.0 };
        let get = move |v: Option<f64>| {
            if let Some(v) = v {
                *tick = clean(v / k);
            }
            *tick * k
        };
        egui::DragValue::from_get_set(get).speed(if self.seconds { 0.05 } else { 0.1 }).range(0.0..=1e6).max_decimals(2)
    }
    /// The next change is a step of its own.
    fn settle(&mut self, kit: &mut Kit) {
        kit.settle();
        self.moving = None;
    }
    fn x(&self, tick: f64) -> f32 {
        self.sheet.left() + EDGE + ((tick - self.scroll) * self.zoom as f64) as f32
    }
    fn tick(&self, x: f32) -> f64 {
        self.scroll + ((x - self.sheet.left() - EDGE) / self.zoom.max(1e-6)) as f64
    }
    fn choose(&mut self, kit: &mut Kit, k: KeyAt, m: egui::Modifiers) {
        if m.command {
            if !kit.keys.remove(&k) {
                kit.keys.insert(k);
            }
        } else if m.shift {
            // Everything between the last one and this if they are on the same row.
            let from = self.last.filter(|l| (l.0, l.1) == (k.0, k.1)).unwrap_or(k);
            let (a, b) = (from.2.min(k.2), from.2.max(k.2));
            let row = kit.setup.keys(k.0, k.1).iter().map(|x| x.tick.to_bits()).filter(|t| (a..=b).contains(t));
            kit.keys.extend(row.map(|t| (k.0, k.1, t)));
        } else if !kit.keys.contains(&k) {
            kit.keys = [k].into();
        }
        self.last = Some(k);
    }
    /// All keys of these rows.
    fn choose_rows(&mut self, kit: &mut Kit, rows: &[Row]) {
        kit.keys = rows.iter().flat_map(|r| kit.setup.keys(r.0, r.1).iter().map(|k| key_at(*r, k.tick))).collect();
    }
    fn copy(&mut self, ctx: &egui::Context, kit: &mut Kit) {
        let n = copy(kit);
        if n > 0 {
            // The system only says that something is to be pasted if there is a text.
            ctx.copy_text(format!("{n} keyframe{}", if n == 1 { "" } else { "s" }));
        }
    }
    /// Pastes, or asks for whom.
    fn paste(&mut self, kit: &mut Kit, at: Pos2) {
        if kit.picked.len() > 1 && kit.copied.iter().any(|k| k.0.is_some()) {
            self.ask = Some(at);
        } else {
            paste(kit, kit.picked.first().map_or(Paste::Origin, |a| Paste::Only(*a)));
        }
    }
    fn hotkeys(&mut self, ctx: &egui::Context, kit: &mut Kit) {
        use egui::{Event, Key, Modifiers as M};
        let typing = ctx.memory(|m| m.focused().is_some());
        // The window takes the space bar away for its music, but it still says that it is held.
        let (hit, held, bare) = ctx.input(|i| (i.key_pressed(Key::Space), i.key_down(Key::Space), i.modifiers.is_none()));
        let space = hit || held && !self.space;
        self.space = held;
        if typing {
            return;
        }
        if space && bare {
            Self::toggle(kit);
        }
        let hit = |m, k| ctx.input_mut(|i| i.consume_key(m, k));
        // The longer ones first, because the shorter ones also fit with Shift.
        let redo = hit(M::COMMAND | M::SHIFT, Key::Z) | hit(M::COMMAND, Key::Y);
        let undo = hit(M::COMMAND, Key::Z);
        let (all, gone) = (hit(M::COMMAND, Key::A), hit(M::NONE, Key::Delete));
        let (back, on) = (hit(M::COMMAND, Key::ArrowLeft), hit(M::COMMAND, Key::ArrowRight));
        let inch = hit(M::SHIFT, Key::ArrowRight) as i32 - hit(M::SHIFT, Key::ArrowLeft) as i32;
        if undo || redo {
            self.settle(kit);
            self.drag = None;
            if undo { kit.undo() } else { kit.redo() }
        }
        if all {
            let rows: Vec<Row> = [CAMERA].into_iter().chain(self.rows(kit)).collect();
            self.choose_rows(kit, &rows);
        }
        if gone && !kit.keys.is_empty() {
            self.drag = None;
            delete(kit);
        }
        if back || on {
            jump(kit, on);
        }
        if inch != 0 {
            (kit.time, kit.playing) = (clean(kit.time + inch as f64 / 10.0), false);
        }
        let (mut copied, mut cut, mut pasted) = (false, false, false);
        ctx.input(|i| {
            for e in &i.events {
                match e {
                    Event::Copy => copied = true,
                    Event::Cut => cut = true,
                    Event::Paste(_) | Event::PasteImage(_) => pasted = true,
                    _ => {}
                }
            }
        });
        if copied || cut {
            self.copy(ctx, kit);
        }
        if cut && !kit.keys.is_empty() {
            delete(kit);
        }
        if pasted {
            let at = ctx.input(|i| i.pointer.hover_pos()).filter(|p| self.sheet.contains(*p)).unwrap_or(self.sheet.center());
            self.paste(kit, at);
        }
    }
}

// ------------------------------------------------------------------ window

impl App {
    /// Call this once for each frame, before what takes the rest of the room.
    pub(super) fn timeline_panel(&mut self, ui: &mut egui::Ui) {
        let mut t = std::mem::take(&mut self.kit.timeline);
        let ctx = ui.ctx().clone();
        t.hotkeys(&ctx, &mut self.kit);
        // Something else to write into is another step.
        let focus = ctx.memory(|m| m.focused());
        if focus != t.focus {
            t.focus = focus;
            t.settle(&mut self.kit);
        }
        t.keep(&mut self.kit);
        let fill = ui.visuals().panel_fill;
        let most = (ui.available_height() - 120.0).max(161.0);
        let frame = egui::Frame::new().fill(fill).inner_margin(egui::Margin { top: 8, ..Default::default() });
        egui::Panel::bottom("timeline").resizable(true).default_size(260.0).size_range(160.0..=most).frame(frame).show(ui, |ui| {
            toolbar(ui, &mut self.kit, &mut t);
            ui.add_space(4.0);
            let wide = ui.available_width();
            let side = egui::Frame::new().inner_margin(egui::Margin { left: 10, ..Default::default() });
            let range = 240.0..=(wide - 230.0).max(241.0);
            egui::Panel::right("key settings").resizable(true).default_size((wide * 0.36).clamp(300.0, 350.0)).size_range(range).frame(side).show(ui, |ui| keys::settings(ui, self, &mut t));
            egui::CentralPanel::no_frame().show(ui, |ui| sheet(ui, &mut self.kit, &mut t, self.cache.as_deref()));
        });
        if let Some(at) = t.ask {
            t.ask = ask(ui, &mut self.kit, at).then_some(at);
        }
        if ctx.input(|i| i.pointer.any_released()) {
            t.settle(&mut self.kit);
        }
        if self.kit.playing {
            ctx.request_repaint();
        }
        self.kit.timeline = t;
    }
}
impl Timeline {
    /// Lets go of what is not on the sheet, so that nothing unseen is deleted.
    fn keep(&mut self, kit: &mut Kit) {
        let actors: BTreeSet<u32> = self.actors(kit).iter().map(|a| a.id).collect();
        kit.keys.retain(|k| k.0.is_none_or(|a| actors.contains(&a)));
        if !self.all && let Some((Some(_), t)) = self.row {
            self.row = kit.main.map(|m| (Some(m), t));
        }
        self.row = self.row.filter(|r| r.0.is_none_or(|a| actors.contains(&a)));
    }
}

/// A button with a drawn sign: a key and an arrow.
fn key_button(ui: &mut egui::Ui, forward: bool) -> Response {
    let r = ui.add_sized(vec2(30.0, 26.0), egui::Button::new(""));
    let c = ui.style().interact(&r).text_color();
    let (m, s) = (r.rect.center(), if forward { 1.0 } else { -1.0 });
    let d = m + vec2(4.0 * s, 0.0);
    ui.painter().add(diamond(d, 5.0, c, Stroke::NONE));
    let p = m - vec2(3.0 * s, 0.0);
    ui.painter().add(egui::Shape::convex_polygon(vec![p, p - vec2(5.0 * s, 4.0), p - vec2(5.0 * s, -4.0)], c, Stroke::NONE));
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, if forward { "Next keyframe" } else { "Previous keyframe" }));
    r
}
fn diamond(m: Pos2, r: f32, fill: Color32, line: impl Into<Stroke>) -> egui::Shape {
    egui::Shape::convex_polygon(vec![m - vec2(0.0, r), m + vec2(r, 0.0), m + vec2(0.0, r), m - vec2(r, 0.0)], fill, line.into())
}

fn toolbar(ui: &mut egui::Ui, kit: &mut Kit, t: &mut Timeline) {
    let end = length(&kit.setup, kit.facts());
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.spacing_mut().button_padding.x = 7.0;
        let small = |s: &str| egui::Button::new(s).min_size(vec2(28.0, 26.0));
        if ui.add(small("⏮")).on_hover_text("To the start").clicked() {
            (kit.time, kit.playing) = (0.0, false);
        }
        if key_button(ui, false).on_hover_text("Previous keyframe of the camera and the chosen actors (Ctrl+Left)").clicked() {
            jump(kit, false);
        }
        let (sign, tip) = if kit.playing { ("⏸", "Pause (space)") } else { ("▶", "Play (space)") };
        if ui.add_enabled(end > 0.0, small(sign).min_size(vec2(36.0, 26.0))).on_hover_text(tip).on_disabled_hover_text("Add a keyframe first, there is nothing to play yet").clicked() {
            Timeline::toggle(kit);
        }
        if key_button(ui, true).on_hover_text("Next keyframe of the camera and the chosen actors (Ctrl+Right)").clicked() {
            jump(kit, true);
        }
        ui.toggle_value(&mut t.looping, "🔁").on_hover_text("Start again at the end");
        ui.add_space(3.0);
        let mut time = kit.time;
        if ui.add(t.bare_field(&mut time).suffix(if t.seconds { " s" } else { "" })).on_hover_text("The time shown. Drag it, or click it to write a number.\nShift+Left and Shift+Right go by a tenth of a tick.").changed() {
            (kit.time, kit.playing) = (time, false);
        }
        ui.label(RichText::new("of").weak());
        let mut whole = kit.setup.length;
        let auto = whole <= 0.0;
        let (k, unit) = if t.seconds { (TICK, " s") } else { (1.0, "") };
        let field = egui::DragValue::from_get_set(|v| {
            if let Some(v) = v {
                whole = clean(v / k);
            }
            // Dragging goes on from what is shown.
            if whole > 0.0 { whole * k } else { end * k }
        });
        let field = field.speed(0.1).range(0.0..=1e6).custom_formatter(move |v, _| {
            let v = format!("{v:.1}");
            format!("{}{unit}{}", v.trim_end_matches(".0"), if auto { " (auto)" } else { "" })
        });
        let tip = "How long the scene is, for playing and saving.\nWith 0 it ends with the last keyframe.";
        if ui.add(field.custom_parser(|s| s.trim().trim_end_matches(['s', ' ']).parse().ok())).on_hover_text(tip).changed() {
            kit.edit("length", |s| s.length = whole);
        }
        ui.add_space(3.0);
        if ui.button(if t.seconds { "Seconds" } else { "Ticks" }).on_hover_text("Show times in ticks or in seconds.\nA tick of the game takes 0.6 seconds.").clicked() {
            t.seconds ^= true;
        }
        if ui.button(if t.tenths { "Snap 0.1" } else { "Snap 1" }).on_hover_text("Keyframes and the playhead go to whole ticks, or to tenths of a tick.\nHold Shift while dragging to be free of this.").clicked() {
            t.tenths ^= true;
        }
        ui.add_space(3.0);
        for (all, name, tip) in [(false, "This actor", "All tracks of the chosen actor"), (true, "Everything", "Three tracks of each chosen actor, or of all when none is chosen.\nClick the name of a track to show another one there.")] {
            if ui.selectable_label(t.all == all, name).on_hover_text(tip).clicked() {
                (t.all, t.down) = (all, 0.0);
            }
        }
        ui.add_space(3.0);
        for (sign, by, tip) in [("−", 1.0 / 1.5, "Show more time"), ("+", 1.5, "Show less time. The mouse wheel does this too")] {
            if ui.add(small(sign)).on_hover_text(tip).clicked() {
                let mid = if (t.sheet.left()..=t.sheet.right()).contains(&t.x(kit.time)) { t.x(kit.time) } else { t.sheet.center().x };
                t.zoom_at(mid, by);
            }
        }
        if ui.button("Fit").on_hover_text("Show all of the scene").clicked() {
            t.fit();
        }
        ui.add_space(3.0);
        if ui.add_enabled(kit.can_undo(), small("⟲")).on_hover_text("Undo (Ctrl+Z)").clicked() {
            t.settle(kit);
            kit.undo();
        }
        if ui.add_enabled(kit.can_redo(), small("⟳")).on_hover_text("Redo (Ctrl+Y)").clicked() {
            t.settle(kit);
            kit.redo();
        }
        if ui.add_enabled(!kit.keys.is_empty(), small("🗑")).on_hover_text("Delete the chosen keyframes (Delete)").clicked() {
            delete(kit);
        }
    });
}
impl Timeline {
    /// Zooms so that the time at this place stays there.
    fn zoom_at(&mut self, x: f32, by: f32) {
        let tick = self.tick(x);
        self.zoom = (self.zoom * by).clamp(*ZOOM.start(), *ZOOM.end());
        self.scroll = (tick - ((x - self.sheet.left() - EDGE) / self.zoom) as f64).max(0.0);
    }
}

/// Asks who gets copied keys. False when that is done.
fn ask(ui: &egui::Ui, kit: &mut Kit, at: Pos2) -> bool {
    let (mut open, mut how) = (true, None);
    let id = egui::Id::unique("paste to whom");
    egui::Popup::new(id, ui.ctx().clone(), at, ui.layer_id()).open_bool(&mut open).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_width(230.0);
        ui.label(RichText::new("Paste for whom?").strong());
        how = paste_menu(ui, kit);
    });
    if let Some(h) = how {
        paste(kit, h);
    }
    open && how.is_none()
}
fn paste_menu(ui: &mut egui::Ui, kit: &Kit) -> Option<Paste> {
    let mut how = None;
    let mut line = |ui: &mut egui::Ui, name: String, tip: &str, p| {
        if ui.add(egui::Button::new(name).truncate()).on_hover_text(tip).clicked() {
            how = Some(p);
        }
    };
    line(ui, format!("Each of the {} chosen actors", kit.picked.len()), "Everybody gets all of the copied keyframes", Paste::Each);
    line(ui, "The actors they came from".into(), "Each keyframe goes back to its own actor", Paste::Origin);
    ui.separator();
    ui.label(RichText::new("Only").weak());
    egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
        for a in kit.setup.actors.iter().filter(|a| kit.picked.contains(&a.id)) {
            line(ui, keys::name(a), "All of the copied keyframes go to this one", Paste::Only(a.id));
        }
    });
    how
}

/// Distance of the lines of the ruler, in the unit shown, and into how many parts each is cut.
fn ruler_step(pixels: f64, seconds: bool) -> (f64, u32) {
    let nice: &[(f64, u32)] = if seconds { &[(0.1, 5), (0.2, 4), (0.5, 5), (1.0, 5), (2.0, 4), (5.0, 5), (10.0, 5), (15.0, 3), (30.0, 6), (60.0, 6), (120.0, 4), (300.0, 5), (600.0, 5)] } else { &[(0.1, 5), (0.2, 4), (0.5, 5), (1.0, 10), (2.0, 4), (5.0, 5), (10.0, 10), (20.0, 4), (50.0, 5), (100.0, 10), (200.0, 4), (500.0, 5)] };
    if let Some(s) = nice.iter().find(|s| s.0 * pixels >= 58.0) {
        return *s;
    }
    (nice[nice.len() - 1].0 * 2f64.powf((58.0 / pixels / nice[nice.len() - 1].0).log2().ceil().max(0.0)), 4)
}
/// A thin bar to scroll with. Returns the new place.
fn scroll_bar(ui: &egui::Ui, id: &str, r: Rect, down: bool, at: f64, view: f64, all: f64) -> Option<f64> {
    if all <= view * 1.0001 {
        return None;
    }
    let resp = ui.interact(r, ui.scope_id().with(id), Sense::click_and_drag());
    let long = if down { r.height() } else { r.width() } as f64;
    let size = (view / all * long).max(24.0).min(long);
    let from = at / (all - view) * (long - size);
    let place = |a: f64, b: f64| if down { Rect::from_min_max(pos2(r.left(), r.top() + a as f32), pos2(r.right(), r.top() + b as f32)) } else { Rect::from_min_max(pos2(r.left() + a as f32, r.top()), pos2(r.left() + b as f32, r.bottom())) };
    let v = ui.visuals();
    let c = if resp.hovered() || resp.dragged() { v.weak_text_color() } else { v.weak_text_color().gamma_multiply(0.45) };
    let thumb = place(from, from + size);
    ui.painter().rect_filled(thumb.shrink(1.0), 4.0, c);
    let p = resp.interact_pointer_pos()?;
    let d = if down { resp.drag_delta().y } else { resp.drag_delta().x } as f64;
    let before = if down { p.y < thumb.top() } else { p.x < thumb.left() };
    let to = match resp.clicked() && !thumb.contains(p) {
        true if before => at - view,
        true => at + view,
        false => at + d * (all - view) / (long - size).max(1.0),
    };
    Some(to.clamp(0.0, all - view))
}

fn sheet(ui: &mut egui::Ui, kit: &mut Kit, t: &mut Timeline, cache: Option<&crate::cache::Cache>) {
    let full = ui.available_rect_before_wrap();
    ui.allocate_rect(full, Sense::hover());
    let v = ui.visuals().clone();
    let weak = v.weak_text_color();
    let line = v.widgets.noninteractive.bg_stroke;
    let label = (full.width() * if t.all { 0.34 } else { 0.24 }).clamp(76.0, if t.all { 200.0 } else { 104.0 });
    let rows = t.rows(kit);
    // Ruler, camera, the other rows, and the bars to scroll.
    let left = full.left() + label;
    let ruler = Rect::from_min_max(pos2(left, full.top()), pos2(full.right() - 10.0, full.top() + RULER));
    let cam = Rect::from_min_size(ruler.left_bottom(), vec2(ruler.width(), ROW));
    let body = Rect::from_min_max(cam.left_bottom(), pos2(cam.right(), (full.bottom() - 10.0).max(cam.bottom() + 1.0)));
    t.sheet = cam.union(body);
    let end = length(&kit.setup, kit.facts());
    if t.zoom <= 0.0 {
        t.scroll = 0.0;
        t.zoom = ((ruler.width() - EDGE * 2.0) / (end.max(10.0) * 1.04) as f32).clamp(*ZOOM.start(), 80.0);
    }
    let view = ((ruler.width() - EDGE) / t.zoom) as f64;
    let high = rows.len() as f32 * ROW;
    let id = ui.scope_id().with("sheet");

    // Zoom and scroll.
    let grid = ruler.union(t.sheet);
    let resp = ui.interact(t.sheet, id, Sense::click_and_drag());
    let over = ui.interact(ruler, id.with("ruler"), Sense::click_and_drag());
    if let Some(p) = ui.input(|i| i.pointer.hover_pos()).filter(|p| full.contains(*p) && ui.ctx().layer_id_at(*p) == Some(ui.layer_id())) {
        let (d, pinch) = ui.input_mut(|i| (std::mem::take(&mut i.smooth_scroll_delta), i.zoom_delta()));
        if p.x < left || p.x > ruler.right() {
            t.down -= d.y;
        } else {
            let by = (d.y * 0.005).exp() * pinch;
            if by != 1.0 {
                t.zoom_at(p.x, by);
            }
            t.scroll -= (d.x / t.zoom) as f64;
        }
    }
    for r in [&resp, &over] {
        if r.dragged_by(PointerButton::Middle) {
            t.scroll -= (r.drag_delta().x / t.zoom) as f64;
            t.down -= r.drag_delta().y;
        }
    }
    // The playhead: along the ruler, and never out of sight while it moves by itself.
    let free = ui.input(|i| i.modifiers.shift);
    if let Some(p) = over.interact_pointer_pos().filter(|_| over.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down())) {
        let to = t.tick(p.x);
        (kit.time, kit.playing) = (if free { clean(to) } else { snap(to, t.tenths) }, false);
        t.scroll += t.edge(p.x, ui);
    } else if t.shown_time != kit.time {
        let x = t.x(kit.time);
        if x < grid.left() || x > grid.right() {
            t.scroll = kit.time - view * if kit.playing { 0.05 } else { 0.5 };
        }
    }
    t.shown_time = kit.time;
    hand(ui, kit, t, &resp, &rows, cam, body);
    // A key may also be chosen from elsewhere, on a row that is out of sight.
    let want = kit.keys.first().map(|k| t.last.filter(|l| kit.keys.contains(l)).unwrap_or(*k)).map(|k| (k.0, k.1));
    if t.drag.is_none() && want != t.shown_row {
        t.shown_row = want;
        if let Some(i) = rows.iter().position(|r| Some(*r) == want) {
            let y = i as f32 * ROW;
            t.down = t.down.clamp((y + ROW - body.height()).max(0.0), y.max(0.0));
        }
    }
    let last = kit.setup.camera.last().into_iter().chain(rows.iter().filter_map(|r| kit.setup.keys(r.0, r.1).last())).map(|k| k.tick).fold(end.max(kit.time), f64::max);
    let all = (last + view * 0.25).max(t.scroll + view);
    if let Some(to) = scroll_bar(ui, "along", Rect::from_min_max(pos2(left, full.bottom() - 9.0), pos2(ruler.right(), full.bottom())), false, t.scroll, view, all) {
        t.scroll = to;
    }
    if let Some(to) = scroll_bar(ui, "down", Rect::from_min_max(pos2(full.right() - 9.0, body.top()), pos2(full.right(), body.bottom())), true, t.down as f64, body.height() as f64, high as f64) {
        t.down = to as f32;
    }
    t.scroll = t.scroll.clamp(0.0, last.max(0.0));
    t.down = t.down.clamp(0.0, (high - body.height()).max(0.0));

    // Background, lines and numbers.
    let paint = ui.painter_at(full);
    paint.rect_filled(grid, 4.0, v.extreme_bg_color);
    let unit = if t.seconds { TICK } else { 1.0 };
    let (step, parts) = ruler_step(t.zoom as f64 / unit, t.seconds);
    let times = paint.with_clip_rect(grid);
    let small = step / parts as f64;
    let fine = small / unit * t.zoom as f64 >= 5.0;
    let mut n = (t.scroll * unit / small).floor() as i64;
    while t.x(n as f64 * small / unit) <= grid.right() {
        let (x, big) = (t.x(n as f64 * small / unit), n % parts as i64 == 0);
        if big && n >= 0 {
            times.vline(x, ruler.bottom()..=body.bottom(), Stroke::new(1.0, line.color.gamma_multiply(0.8)));
            let s = n as f64 / parts as f64 * step;
            let s = if t.seconds && step >= 1.0 && s >= 60.0 { format!("{}:{:02}", s as u64 / 60, s as u64 % 60) } else { format!("{}", (s * 100.0).round() / 100.0) };
            times.text(pos2(x, ruler.top() + 2.0), Align2::CENTER_TOP, s, FontId::proportional(10.5), weak);
        }
        if n >= 0 && (big || fine) {
            times.vline(x, ruler.bottom() - if big { 6.0 } else { 3.0 }..=ruler.bottom(), Stroke::new(1.0, weak.gamma_multiply(0.7)));
        }
        n += 1;
    }
    let names = paint.with_clip_rect(Rect::from_min_max(full.min, pos2(left, body.bottom())));
    paint.hline(full.left()..=ruler.right(), ruler.bottom(), line);

    // Rows; only those that can be seen.
    label_row(ui, kit, t, &names, Rect::from_min_max(pos2(full.left(), cam.top()), cam.left_bottom()), CAMERA, false);
    row(kit, t, &times.with_clip_rect(cam), cam, CAMERA, &v, cache);
    let rows_paint = paint.with_clip_rect(Rect::from_min_max(pos2(full.left(), body.top()), body.max));
    let from = (t.down / ROW) as usize;
    let to = (((t.down + body.height()) / ROW).ceil() as usize).min(rows.len());
    for (i, r) in rows.iter().enumerate().take(to).skip(from) {
        let y = body.top() + i as f32 * ROW - t.down;
        let area = Rect::from_min_max(pos2(left, y), pos2(body.right(), y + ROW));
        // Stripes help to follow a row; actors are parted by lines.
        let group = if t.all { i / 3 } else { i };
        if group % 2 == 1 {
            rows_paint.rect_filled(area, 0.0, v.faint_bg_color.gamma_multiply(0.7));
        }
        if t.all && i % 3 == 0 {
            rows_paint.hline(full.left()..=body.right(), y, Stroke::new(1.0, line.color));
        }
        let label = Rect::from_min_max(pos2(full.left(), y), area.left_bottom());
        label_row(ui, kit, t, &rows_paint, label, *r, i % 3 == 0);
        row(kit, t, &rows_paint.with_clip_rect(body), area, *r, &v, cache);
    }
    paint.hline(full.left()..=ruler.right(), cam.bottom(), line);
    if rows.is_empty() {
        let s = if kit.setup.actors.is_empty() { "Add an actor to the scene to give it keyframes" } else { "Choose an actor to see its tracks" };
        paint.with_clip_rect(body).text(body.center(), Align2::CENTER_CENTER, s, FontId::proportional(13.0), weak);
    }

    // What comes after the end, the box, and the playhead.
    let x = t.x(end).max(grid.left());
    if end > 0.0 && x < grid.right() {
        times.rect_filled(Rect::from_min_max(pos2(x, ruler.top()), grid.max), 0.0, v.panel_fill.gamma_multiply(0.45));
        times.vline(x, ruler.bottom()..=body.bottom(), Stroke::new(1.0, weak.gamma_multiply(0.6)));
    }
    if let (Some(Drag::Box { from, moved: true, .. }), Some(p)) = (&t.drag, ui.input(|i| i.pointer.latest_pos())) {
        let r = Rect::from_two_pos(pos2(t.x(from.0), t.place(from.1, cam, body)), t.sheet.clamp(p));
        times.rect(r, 2.0, ACCENT.gamma_multiply(0.12), Stroke::new(1.0, ACCENT.gamma_multiply(0.8)), StrokeKind::Inside);
    }
    let x = t.x(kit.time);
    if (grid.left() - 6.0..=grid.right()).contains(&x) {
        let c = v.strong_text_color();
        paint.vline(x, ruler.bottom() - 6.0..=body.bottom(), Stroke::new(1.5, c));
        let y = ruler.bottom();
        paint.add(egui::Shape::convex_polygon(vec![pos2(x - 5.5, y - 12.0), pos2(x + 5.5, y - 12.0), pos2(x + 5.5, y - 6.0), pos2(x, y), pos2(x - 5.5, y - 6.0)], c, Stroke::NONE));
    }
    over.on_hover_cursor(CursorIcon::ResizeHorizontal);
}
impl Timeline {
    /// Ticks to scroll while something is dragged past the side.
    fn edge(&self, x: f32, ui: &egui::Ui) -> f64 {
        let past = (x - self.sheet.right()).max(0.0) - (self.sheet.left() - x).max(0.0);
        if past == 0.0 {
            return 0.0;
        }
        ui.ctx().request_repaint();
        (past.clamp(-60.0, 60.0) * 8.0 * ui.input(|i| i.stable_dt.min(0.1)) / self.zoom) as f64
    }
    /// Height on the screen of a height in the sheet, where the camera is above 0.
    fn place(&self, h: f32, cam: Rect, body: Rect) -> f32 {
        if h < 0.0 { cam.bottom() + h } else { body.top() + h - self.down }
    }
    fn height(&self, y: f32, cam: Rect, body: Rect) -> f32 {
        if y < cam.bottom() { y - cam.bottom() } else { y - body.top() + self.down }
    }
    fn row_at(&self, y: f32, rows: &[Row], cam: Rect, body: Rect) -> Option<Row> {
        let h = self.height(y, cam, body);
        if h < 0.0 { Some(CAMERA) } else { rows.get((h / ROW) as usize).copied() }
    }
    /// The nearest key of a row at this place.
    fn key_near(&self, kit: &Kit, row: Row, x: f32) -> Option<KeyAt> {
        let list = kit.setup.keys(row.0, row.1);
        let (a, b) = (self.tick(x - NEAR), self.tick(x + NEAR));
        let near = &list[list.partition_point(|k| k.tick < a)..list.partition_point(|k| k.tick <= b)];
        near.iter().min_by(|p, q| (self.x(p.tick) - x).abs().total_cmp(&(self.x(q.tick) - x).abs())).map(|k| key_at(row, k.tick))
    }
}

/// What the mouse does with the keys.
fn hand(ui: &mut egui::Ui, kit: &mut Kit, t: &mut Timeline, resp: &Response, rows: &[Row], cam: Rect, body: Rect) {
    let (m, down, pressed) = ui.input(|i| (i.modifiers, i.pointer.primary_down(), i.pointer.primary_pressed()));
    let at = ui.input(|i| i.pointer.latest_pos());
    if let Some(p) = at.filter(|_| pressed && resp.is_pointer_button_down_on()) {
        let row = t.row_at(p.y, rows, cam, body);
        t.row = row.or(t.row);
        let tick = t.tick(p.x);
        t.drag = Some(match row.and_then(|r| t.key_near(kit, r, p.x)) {
            Some(k) => {
                let was = kit.keys.contains(&k);
                t.choose(kit, k, m);
                Drag::Keys { from: tick, grabbed: k, base: Base::new(kit), by: 0.0, moved: false, was }
            }
            None => Drag::Box { from: (tick, t.height(p.y, cam, body)), keep: if m.command || m.shift { kit.keys.clone() } else { BTreeSet::new() }, moved: false },
        });
    }
    let far = ui.input(|i| i.pointer.is_decidedly_dragging());
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        match t.drag.take() {
            Some(Drag::Keys { base, moved: true, .. }) => drop(base.shift(kit, 0.0)),
            Some(Drag::Box { keep, .. }) => kit.keys = keep,
            _ => {}
        }
    }
    if let (Some(p), Some(mut d)) = (at, t.drag.take()) {
        t.scroll = (t.scroll + if far && down { t.edge(p.x, ui) } else { 0.0 }).max(0.0);
        match &mut d {
            Drag::Keys { from, grabbed, base, by, moved, was } => {
                // Ctrl may have let go of it.
                *moved |= far && kit.keys.contains(grabbed);
                if *moved {
                    let start = tick_of(grabbed);
                    let to = start + t.tick(p.x) - *from;
                    let to = if m.shift { clean(to) } else if (t.x(to) - t.x(kit.time)).abs() < STICK { kit.time } else { snap(to, t.tenths) };
                    // Back where it was, also between two ticks.
                    let to = if (t.x(to) - t.x(start)).abs() < 1.0 { start } else { to };
                    if to - start != *by {
                        *by = to - start;
                        let by = base.shift(kit, *by);
                        t.last = Some(key_at((grabbed.0, grabbed.1), if by == 0.0 { start } else { clean(start + by) }));
                    }
                    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                } else if !down && *was && !m.command && !m.shift {
                    kit.keys = [*grabbed].into();
                }
            }
            Drag::Box { from, keep, moved } => {
                *moved |= far;
                if *moved {
                    let (a, b) = (from.0.min(t.tick(p.x)), from.0.max(t.tick(p.x)));
                    let h = t.height(p.y.clamp(cam.top() + 1.0, body.bottom()), cam, body);
                    let (top, bottom) = (from.1.min(h), from.1.max(h));
                    let inside = |i: usize| (i as f32 + 1.0) * ROW > top && (i as f32) * ROW < bottom;
                    let hit = rows.iter().enumerate().filter(|(i, _)| bottom >= 0.0 && inside(*i)).map(|x| *x.1).chain((top < 0.0).then_some(CAMERA));
                    let mut keys = keep.clone();
                    for r in hit {
                        let l = kit.setup.keys(r.0, r.1);
                        keys.extend(l[l.partition_point(|k| k.tick < a)..l.partition_point(|k| k.tick <= b)].iter().map(|k| key_at(r, k.tick)));
                    }
                    kit.keys = keys;
                } else if !down {
                    kit.keys = keep.clone();
                }
            }
        }
        t.drag = down.then_some(d);
    }
    if let Some(p) = resp.interact_pointer_pos().or(resp.hover_pos()) {
        let (row, tick) = (t.row_at(p.y, rows, cam, body), if m.shift { clean(t.tick(p.x)) } else { snap(t.tick(p.x), t.tenths) });
        let key = row.and_then(|r| t.key_near(kit, r, p.x));
        if resp.double_clicked_by(PointerButton::Primary) {
            match (key, row) {
                (Some(k), _) => (kit.time, kit.playing) = (tick_of(&k), false),
                (None, Some(r)) => t.last = add_key_at(kit, r, tick),
                _ => {}
            }
        }
        if resp.secondary_clicked() {
            t.menu = row.map(|r| (r, tick));
            t.row = row.or(t.row);
            if let Some(k) = key.filter(|k| !kit.keys.contains(k)) {
                (kit.keys, t.last) = ([k].into(), Some(k));
            }
        }
        if t.drag.is_none()
            && !resp.context_menu_opened()
            && let Some((k, x)) = key.and_then(|k| Some((k, find(&kit.setup, &k)?)))
        {
            let s = format!("{} at {}\n{}", k.1.title(), t.text(x.tick), keys::brief(kit, &mut t.keys, None, &x.act));
            resp.clone().on_hover_cursor(CursorIcon::Grab).on_hover_text_at_pointer(s.trim_end());
        }
    }
    // Also while the mouse is on the menu itself.
    if let Some((row, tick)) = t.menu {
        resp.context_menu(|ui| menu(ui, kit, t, row, tick));
    }
}
fn menu(ui: &mut egui::Ui, kit: &mut Kit, t: &mut Timeline, row: Row, tick: f64) {
    ui.set_min_width(210.0);
    let n = kit.keys.len();
    let what = if n == 1 { "keyframe".to_string() } else { format!("{n} keyframes") };
    if ui.button(format!("Add a keyframe at {}", t.text(tick))).clicked() {
        t.last = add_key_at(kit, row, tick);
    }
    if ui.button(format!("Add a keyframe at the playhead, {}", t.text(kit.time))).clicked() {
        t.last = add_key(kit, row.0, row.1);
    }
    ui.separator();
    if ui.add_enabled(n > 0, egui::Button::new(format!("Copy {what}"))).clicked() {
        t.copy(ui.ctx(), kit);
    }
    let full = !kit.copied.is_empty();
    let tip = "They go to the playhead and keep their distances";
    match row.0.and_then(|a| kit.setup.actor(a)).map(|a| (a.id, keys::name(a))) {
        Some((id, name)) if ui.add_enabled(full, egui::Button::new(format!("Paste to {name}")).truncate()).on_hover_text(tip).clicked() => drop(paste(kit, Paste::Only(id))),
        None if ui.add_enabled(full, egui::Button::new("Paste")).on_hover_text(tip).clicked() => t.paste(kit, ui.min_rect().min),
        _ => {}
    }
    if full && (kit.picked.len() > 1 || t.all) {
        if kit.picked.len() > 1 && ui.button(format!("Paste to each of the {} chosen", kit.picked.len())).on_hover_text(tip).clicked() {
            paste(kit, Paste::Each);
        }
        if ui.button("Paste to the actors they came from").on_hover_text(tip).clicked() {
            paste(kit, Paste::Origin);
        }
    }
    if ui.add_enabled(n > 0, egui::Button::new(format!("Delete {what}"))).clicked() {
        delete(kit);
    }
    ui.separator();
    if ui.button("Choose all of this row").clicked() {
        t.choose_rows(kit, &[row]);
    }
}

/// Name of a row. In the overview the track can be exchanged for another one.
fn label_row(ui: &mut egui::Ui, kit: &mut Kit, t: &mut Timeline, paint: &egui::Painter, r: Rect, row: Row, first: bool) {
    let seen = r.intersect(paint.clip_rect());
    if !seen.is_positive() {
        return;
    }
    let v = ui.visuals().clone();
    let resp = ui.interact(seen, ui.scope_id().with(("label", row)), Sense::click());
    let inner = r.shrink2(vec2(1.0, 1.0));
    if t.row == Some(row) {
        paint.rect_filled(inner, 4.0, v.selection.bg_fill);
    } else if resp.hovered() {
        paint.rect_filled(inner, 4.0, v.widgets.hovered.weak_bg_fill);
    }
    let c = if t.row == Some(row) { v.selection.stroke.color } else { v.text_color() };
    let write = |s: String, x: f32, wide: f32, size: f32, c: Color32| {
        let mut job = egui::text::LayoutJob::simple_singleline(s, FontId::proportional(size), c);
        job.wrap = egui::text::TextWrapping::truncate_at_width(wide);
        let g = paint.layout_job(job);
        paint.galley(pos2(x, r.center().y - g.size().y / 2.0), g, c);
    };
    let title = row.1.title();
    let actor = row.0.and_then(|a| kit.setup.actor(a)).filter(|_| t.all);
    let Some((id, name, colour, dim)) = actor.map(|a| (a.id, keys::name(a), a.colour, a.hidden)) else {
        // Rows with something on them stand out.
        let empty = kit.setup.keys(row.0, row.1).is_empty() && t.row != Some(row);
        write(title.into(), r.left() + 7.0, r.width() - 9.0, 12.5, if empty { v.weak_text_color() } else { c });
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, t.row == Some(row), title));
        if resp.clicked() {
            t.row = Some(row);
        }
        return;
    };
    let half = r.width() * 0.53;
    if first {
        let mut x = r.left() + 7.0;
        if let Some([a, b, c]) = colour {
            paint.circle_filled(pos2(x + 3.0, r.center().y), 3.5, Color32::from_rgb(a, b, c));
            x += 11.0;
        }
        write(name.clone(), x, r.left() + half - x - 4.0, 12.5, if dim { v.weak_text_color() } else { c });
    }
    write(title.into(), r.left() + half, r.width() - half - 4.0, 12.0, if t.row == Some(row) { c } else { v.weak_text_color() });
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, t.row == Some(row), format!("{name}, {title}")));
    if resp.double_clicked() {
        (kit.picked, kit.main) = ([id].into(), Some(id));
        (t.all, t.down) = (false, 0.0);
    }
    let on_track = resp.interact_pointer_pos().is_some_and(|p| p.x > r.left() + half);
    let set = if resp.clicked() && on_track && t.row == Some(row) { Some(egui::SetOpenCommand::Toggle) } else { resp.secondary_clicked().then_some(egui::SetOpenCommand::Bool(true)) };
    if resp.clicked() {
        t.row = Some(row);
    }
    let resp = resp.on_hover_text(format!("{name}: {title}\nDouble-click shows all tracks of this actor.\nRight-click shows another track here."));
    egui::Popup::menu(&resp).open_memory(set).show(|ui| {
        ui.set_min_width(130.0);
        ui.label(RichText::new("Show here").weak());
        for x in Track::ALL {
            if ui.selectable_label(x == row.1, x.title()).clicked() && x != row.1 {
                kit.edit("summary", |s| {
                    let Some(a) = s.actor_mut(id) else { return };
                    // One that is shown already changes places.
                    let of = |a: &Actor, t| a.summary.iter().position(|s| *s == t);
                    if let Some(i) = of(a, x) {
                        a.summary[i] = Track::Camera;
                    }
                    let Some(i) = of(a, row.1) else { return };
                    a.summary[i] = x;
                    if let Some(i) = of(a, Track::Camera) {
                        a.summary[i] = row.1;
                    }
                });
                t.row = Some((Some(id), x));
            }
        }
    });
}

/// The keys of a row, with bars for how long they last.
fn row(kit: &Kit, t: &mut Timeline, paint: &egui::Painter, r: Rect, at: Row, v: &egui::Visuals, cache: Option<&crate::cache::Cache>) {
    let list = kit.setup.keys(at.0, at.1);
    // One before the left side may still last.
    let from = list.partition_point(|k| k.tick < t.tick(r.left() - 8.0)).saturating_sub(1);
    let to = list.partition_point(|k| k.tick <= t.tick(r.right() + 8.0));
    if from >= to {
        return;
    }
    let y = r.center().y;
    let mut seen = f32::NEG_INFINITY;
    for (i, k) in list[..to].iter().enumerate().skip(from) {
        let x = t.x(k.tick);
        let chosen = kit.keys.contains(&key_at(at, k.tick));
        // Of many keys at one place only some can be told apart.
        if x - seen < 1.0 && !chosen {
            continue;
        }
        seen = x;
        let next = list.get(i + 1).map_or(f32::INFINITY, |n| t.x(n.tick)).min(r.right() + 20.0);
        let over = t.x(k.tick + lasts(&k.act, kit.facts())).min(next);
        let bar = |a: f32, b: f32, h: f32, c: f32| {
            if b - a > 1.0 {
                paint.rect_filled(Rect::from_min_max(pos2(a.max(r.left() - 9.0), y - h), pos2(b, y + h)), 3.0, ACCENT.gamma_multiply(c));
            }
        };
        if stays(&k.act) {
            bar(x, next, 5.0, if chosen { 0.28 } else { 0.15 });
        }
        bar(x, over, 7.0, if chosen { 0.5 } else { 0.32 });
        if next - x > 30.0 {
            let s = keys::brief(kit, &mut t.keys, cache, &k.act);
            if !s.is_empty() {
                let clip = Rect::from_min_max(pos2(x, r.top()), pos2(next - 8.0, r.bottom())).intersect(paint.clip_rect());
                paint.with_clip_rect(clip).text(pos2(x.max(r.left() - 4.0) + 9.0, y), Align2::LEFT_CENTER, s, FontId::proportional(11.0), v.text_color().gamma_multiply(0.85));
            }
        }
    }
    let mut seen = f32::NEG_INFINITY;
    for k in &list[from..to] {
        let (x, chosen) = (t.x(k.tick), kit.keys.contains(&key_at(at, k.tick)));
        if x - seen < 1.0 && !chosen {
            continue;
        }
        seen = x;
        let c = if chosen { ACCENT } else if v.dark_mode { Color32::from_gray(190) } else { Color32::from_gray(100) };
        // Hollow where somebody goes away.
        let hollow = matches!(k.act, Act::Show(false));
        let edge = if hollow { Stroke::new(1.5, c) } else if chosen { Stroke::new(1.5, v.strong_text_color()) } else { Stroke::new(1.0, v.extreme_bg_color) };
        paint.add(diamond(pos2(x, y), if chosen { 6.5 } else { 5.5 }, if hollow { v.extreme_bg_color } else { c }, edge));
    }
}
/// Whether it goes on until the next key.
fn stays(a: &Act) -> bool {
    match a {
        Act::Move(w) => w.looping && w.path.len() > 1,
        Act::Animate(m) => m.active.is_none() || m.looping || m.freeze,
        Act::Effect(e) => e.looping,
        Act::Show(on) => *on,
        Act::Camera(_) | Act::Model(_) => true,
        Act::Overhead(o) => o.skull.is_some() || o.prayer.is_some(),
        Act::Turn(_) | Act::Text(_) | Act::Health(_) | Act::Hit(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::{Page, Settings};
    use crate::image2d::Img;
    use crate::kit::{Health, Overhead, Source, Text};
    use eframe::egui::{Event, Modifiers, epaint};
    use crate::sys::Instant;
use std::time::Duration;

    fn kit(keys: &[(u32, Track, f64)]) -> Kit {
        let mut k = Kit::default();
        for id in 1..=3 {
            k.setup.actors.push(Actor { id, name: format!("Actor {id}"), at: [id as f32 * 2.0 + 0.5, 4.5], ..Default::default() });
        }
        for (a, t, tick) in keys {
            // The damage tells them apart.
            let act = if Track::HITS.contains(t) { Act::Hit(Hit { damage: Some(*tick as u32), ..Default::default() }) } else { fresh(&k, (Some(*a), *t), *tick).unwrap() };
            k.setup.put(Some(*a), *t, Key { tick: *tick, act });
        }
        (k.picked, k.main) = ([1].into(), Some(1));
        k
    }
    fn at(a: u32, t: Track, tick: f64) -> KeyAt {
        (Some(a), t, tick.to_bits())
    }
    fn ticks(k: &Kit, a: u32, t: Track) -> Vec<f64> {
        k.setup.keys(Some(a), t).iter().map(|k| k.tick).collect()
    }
    fn damage(k: &Kit, a: u32, t: Track) -> Vec<u32> {
        k.setup.keys(Some(a), t).iter().map(|k| if let Act::Hit(h) = &k.act { h.damage.unwrap() } else { panic!() }).collect()
    }
    const H: Track = Track::Hit1;

    #[test]
    fn whole_ticks_and_tenths() {
        assert_eq!([snap(3.449, false), snap(3.5, false), snap(3.449, true), snap(-2.0, true)], [3.0, 4.0, 3.4, 0.0]);
        assert_eq!(snap(-0.2, false).to_bits(), 0);
        assert_eq!(clean(2.3 + 1.1).to_bits(), 3.4f64.to_bits());
    }
    #[test]
    fn moved_keys_replace_others() {
        let mut k = kit(&[(1, H, 1.0), (1, H, 2.5), (1, H, 4.0), (1, H, 5.5), (2, H, 1.0)]);
        let before = k.setup.clone();
        k.keys = [at(1, H, 1.0), at(1, H, 2.5)].into();
        let b = Base::new(&k);
        // Past the key at 4, which stays, and onto it and the one at 5.5.
        b.shift(&mut k, 6.0);
        assert_eq!((ticks(&k, 1, H), k.keys.len()), (vec![4.0, 5.5, 7.0, 8.5], 2));
        b.shift(&mut k, 3.0);
        assert_eq!((ticks(&k, 1, H), damage(&k, 1, H)), (vec![4.0, 5.5], vec![1, 2]));
        assert_eq!(k.keys, [at(1, H, 4.0), at(1, H, 5.5)].into());
        assert_eq!(ticks(&k, 2, H), [1.0]);
        // All of it is one step.
        k.undo();
        assert!(k.setup == before && !k.can_undo());
    }
    #[test]
    fn distances_stay_at_the_start() {
        let mut k = kit(&[(1, H, 2.0), (1, H, 3.3), (2, Track::Text, 5.0)]);
        k.keys = [at(1, H, 2.0), at(1, H, 3.3), at(2, Track::Text, 5.0)].into();
        assert_eq!(Base::new(&k).shift(&mut k, -9.0), -2.0);
        assert_eq!((ticks(&k, 1, H), ticks(&k, 2, Track::Text)), (vec![0.0, 1.3], vec![3.0]));
        assert!(k.keys.iter().all(|x| find(&k.setup, x).is_some()));
        delete(&mut k);
        assert!(k.setup.actors.iter().all(|a| a.tracks.is_empty()) && k.keys.is_empty());
    }
    #[test]
    fn pasted() {
        let mut k = kit(&[(1, H, 1.0), (1, H, 3.0), (2, H, 3.0), (2, H, 4.0), (3, Track::Text, 9.0)]);
        k.setup.put(None, Track::Camera, Key { tick: 2.0, act: Act::Camera(Shot::default()) });
        let start = k.setup.clone();
        let again = |k: &mut Kit| {
            k.setup = start.clone();
            k.time = 10.0;
        };
        k.keys = [at(1, H, 1.0), at(1, H, 3.0), at(2, H, 3.0), at(2, H, 4.0), (None, Track::Camera, 2f64.to_bits())].into();
        if let Some(Key { act: Act::Hit(h), .. }) = find_mut(&mut k.setup, &at(2, H, 3.0)) {
            h.damage = Some(33);
        }
        let start = k.setup.clone();
        assert_eq!(copy(&mut k), 5);
        k.time = 10.0;
        k.picked = [2, 3].into();
        // Two for the camera and actor 1 are not doubled: times 10, 12 and 13, and the camera.
        assert_eq!(paste(&mut k, Paste::Each), 7);
        assert_eq!(ticks(&k, 3, H), [10.0, 12.0, 13.0]);
        assert_eq!(damage(&k, 2, H), [33, 4, 1, 33, 4], "its own ones come first");
        assert_eq!((ticks(&k, 1, H).len(), k.setup.camera.len(), k.setup.camera[1].tick), (2, 2, 11.0));
        assert_eq!(k.keys.len(), 7);
        k.undo();
        assert!(k.setup == start);
        assert_eq!(paste(&mut k, Paste::Origin), 5);
        assert_eq!((ticks(&k, 1, H), ticks(&k, 2, H), ticks(&k, 3, H)), (vec![1.0, 3.0, 10.0, 12.0], vec![3.0, 4.0, 12.0, 13.0], vec![]));
        again(&mut k);
        assert_eq!(paste(&mut k, Paste::Only(3)), 4);
        assert_eq!((ticks(&k, 3, H), ticks(&k, 1, H).len()), (vec![10.0, 12.0, 13.0], 2));
        assert_eq!(paste(&mut k, Paste::Only(77)), 1, "only the camera is left");
    }
    #[test]
    fn playing() {
        let mut k = kit(&[(1, Track::Text, 5.0)]);
        // The words last 5 ticks.
        Timeline::advance(&mut k, 1.0);
        assert_eq!(k.time, 0.0, "it does not play");
        Timeline::toggle(&mut k);
        Timeline::advance(&mut k, 3.0);
        assert!((k.time - 5.0).abs() < 1e-9 && k.playing);
        Timeline::advance(&mut k, 60.0);
        assert!(k.time == 10.0 && !k.playing);
        Timeline::toggle(&mut k);
        assert!(k.time == 0.0 && k.playing);
        k.timeline.looping = true;
        Timeline::advance(&mut k, 7.2);
        assert!((k.time - 2.0).abs() < 1e-9 && k.playing);
        k.setup = Setup::default();
        Timeline::advance(&mut k, 0.1);
        Timeline::toggle(&mut k);
        assert!(!k.playing, "nothing to play");
    }
    #[test]
    fn hits_take_health_off() {
        let mut k = kit(&[]);
        let now = |k: &Kit| k.setup.keys(Some(1), Track::Health).iter().map(|k| if let Act::Health(h) = &k.act { (h.now, h.most) } else { panic!() }).collect::<Vec<_>>();
        let hit = |d| Hit { damage: Some(d), ..Default::default() };
        quick_hit(&mut k, 1, Track::Hit1, 2.0, hit(900));
        assert_eq!(free_hit(&k, 1, 2.0), Track::Hit2);
        quick_hit(&mut k, 1, Track::Hit2, 2.0, hit(1000));
        assert_eq!((now(&k), free_hit(&k, 1, 9.0)), (vec![(8000, 9900)], Track::Hit1));
        k.settle();
        quick_hit(&mut k, 1, Track::Hit1, 4.0, hit(9000));
        assert_eq!((now(&k), ticks(&k, 1, H)), (vec![(8000, 9900), (0, 9900)], vec![2.0, 4.0]));
        k.undo();
        assert_eq!((now(&k).len(), ticks(&k, 1, H).len()), (1, 1), "both in one step");
    }
    #[test]
    fn steps() {
        let mut k = kit(&[]);
        k.time = 3.0;
        assert_eq!(path_end(&k, 1), Some((0, [2, 4])));
        add_steps(&mut k, 1, 0, vec![[2, 5], [2, 6]]);
        k.time = 4.0;
        assert_eq!(path_end(&k, 1), Some((0, [2, 6])));
        add_steps(&mut k, 1, 1, vec![[2, 6], [3, 6]]);
        let path = |k: &Kit| match k.setup.keys(Some(1), Track::Move) {
            [Key { tick: 3.0, act: Act::Move(w) }] => (w.level, w.path.clone()),
            x => panic!("{x:?}"),
        };
        assert_eq!(path(&k), (1, vec![[2, 4], [2, 5], [2, 6], [3, 6]]));
        remove_step(&mut k, 1);
        assert_eq!(path(&k).1.len(), 3);
        clear_steps(&mut k, 1);
        assert!(path(&k).1.is_empty());
        // Before the first key another one begins.
        k.time = 1.0;
        add_steps(&mut k, 1, 0, vec![[2, 5]]);
        assert_eq!(ticks(&k, 1, Track::Move), [1.0, 3.0]);
        k.keys = [at(1, Track::Move, 3.0)].into();
        assert_eq!(movement(&k, 1), Some(at(1, Track::Move, 3.0)), "the chosen one");
    }
    #[test]
    fn new_keys_fit_the_moment() {
        let mut k = kit(&[]);
        let show = |k: &mut Kit, t: f64| {
            k.time = t;
            let at = add_key(k, Some(1), Track::Show).unwrap();
            find(&k.setup, &at).unwrap().act.clone()
        };
        assert_eq!([show(&mut k, 1.0), show(&mut k, 2.0), show(&mut k, 3.0), show(&mut k, 2.0)], [Act::Show(false), Act::Show(true), Act::Show(false), Act::Show(true)]);
        k.setup.actors[0].hidden = true;
        k.setup.actors[0].facing = 1.0;
        let t = add_key(&mut k, Some(1), Track::Turn).unwrap();
        assert!(matches!(find(&k.setup, &t).unwrap().act, Act::Turn(Turn { from: 1.0, to: 1.0, .. })));
        assert!(add_key(&mut k, None, Track::Move).is_none() && add_key(&mut k, Some(1), Track::Camera).is_none() && add_key(&mut k, Some(9), Track::Move).is_none());
        k.time = 0.0;
        jump(&mut k, true);
        assert_eq!(k.time, 1.0);
        jump(&mut k, false);
        assert_eq!(k.time, 1.0, "nothing before it");
    }
    #[test]
    fn ruler() {
        for (px, seconds) in [(0.02, false), (0.3, false), (3.0, true), (12.0, false), (400.0, true)] {
            let (step, parts) = ruler_step(px, seconds);
            assert!(step * px >= 57.9 && step * px < 160.0 || px == 400.0, "{px}: {step}");
            assert!(parts > 1);
        }
    }

    // ------------------------------------------------------ with the mouse

    struct Hand {
        ctx: egui::Context,
        app: App,
        begin: Instant,
        size: egui::Vec2,
        mods: Modifiers,
        /// Seconds the clock of the window is ahead.
        ahead: f64,
        found: Vec<(String, Pos2)>,
    }
    impl Hand {
        /// Only the panel, without a cache.
        fn new(kit: Kit) -> Self {
            let ctx = egui::Context::default();
            // No cache there.
            let s = Settings { cache: Some(std::env::temp_dir()), download: false, ..Default::default() };
            let mut app = App::new(&ctx, s, false);
            app.kit = kit;
            let mut h = Self { ctx, app, begin: Instant::now(), size: vec2(1000.0, 700.0), mods: Modifiers::NONE, ahead: 0.0, found: vec![] };
            (0..3).for_each(|_| h.frame(vec![]));
            h
        }
        fn frame(&mut self, mut events: Vec<Event>) {
            events.insert(0, Event::ModifiersChanged(self.mods));
            self.ahead += 0.02;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Default::default(), self.size)),
                time: Some(self.begin.elapsed().as_secs_f64() + self.ahead),
                events,
                ..Default::default()
            };
            let app = &mut self.app;
            let mut out = self.ctx.run_ui(input, |ui| drop(egui::CentralPanel::default().show(ui, |ui| app.timeline_panel(ui))));
            out.textures_delta.clear();
            self.found.clear();
            fn walk(s: &egui::Shape, out: &mut Vec<(String, Pos2)>) {
                match s {
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                    egui::Shape::Text(t) => out.push((t.galley.text().into(), t.visual_bounding_rect().center())),
                    _ => {}
                }
            }
            out.shapes.iter().for_each(|s| walk(&s.shape, &mut self.found));
        }
        fn the(&self, text: &str) -> Pos2 {
            let l: Vec<_> = self.found.iter().filter(|f| f.0 == text).collect();
            assert_eq!(l.len(), 1, "{text}: {:?}", self.found.iter().map(|f| &f.0).collect::<Vec<_>>());
            l[0].1
        }
        /// Of several with this text the one in the settings.
        fn side(&self, text: &str) -> Pos2 {
            self.found.iter().filter(|f| f.0 == text).map(|f| f.1).max_by(|a, b| a.x.total_cmp(&b.x)).unwrap()
        }
        fn label(&self, text: &str) -> Pos2 {
            self.found.iter().filter(|f| f.0 == text).map(|f| f.1).min_by(|a, b| a.x.total_cmp(&b.x)).unwrap()
        }
        fn has(&self, text: &str) -> bool {
            self.found.iter().any(|f| f.0 == text)
        }
        fn button(&mut self, p: Pos2, button: PointerButton, pressed: bool) {
            let modifiers = self.mods;
            self.frame(vec![Event::PointerButton { pos: p, button, pressed, modifiers }]);
        }
        fn click(&mut self, p: Pos2) {
            // Not a double click with the one before.
            self.ahead += 1.0;
            self.frame(vec![Event::PointerMoved(p)]);
            self.button(p, PointerButton::Primary, true);
            self.button(p, PointerButton::Primary, false);
            self.frame(vec![]);
        }
        fn double(&mut self, p: Pos2) {
            self.click(p);
            self.button(p, PointerButton::Primary, true);
            self.button(p, PointerButton::Primary, false);
            self.frame(vec![]);
        }
        fn drag(&mut self, a: Pos2, b: Pos2) {
            self.ahead += 1.0;
            self.frame(vec![Event::PointerMoved(a)]);
            self.button(a, PointerButton::Primary, true);
            for i in 1..=5 {
                self.frame(vec![Event::PointerMoved(a + (b - a) * i as f32 / 5.0)]);
            }
            self.button(b, PointerButton::Primary, false);
            self.frame(vec![]);
        }
        fn press(&mut self, text: &str) {
            let p = self.the(text);
            self.click(p);
        }
        fn key(&mut self, key: egui::Key, modifiers: Modifiers) {
            self.mods = modifiers;
            for pressed in [true, false] {
                self.frame(vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }]);
            }
            self.mods = Modifiers::NONE;
        }
        /// Where a row (0 is the camera) and a time are.
        fn at(&self, row: usize, tick: f64) -> Pos2 {
            let t = &self.app.kit.timeline;
            pos2(t.x(tick), t.sheet.top() + (row as f32 + 0.5) * ROW - if row > 0 { t.down } else { 0.0 })
        }
    }

    #[test]
    fn by_mouse() {
        let mut h = Hand::new(kit(&[(1, Track::Text, 2.0), (1, Track::Health, 20.0)]));
        h.app.kit.timeline.fit();
        h.frame(vec![]);
        // Words are the 8th track, below the camera. The first rows can be seen without scrolling.
        let p = h.at(2, 5.2);
        h.double(p);
        assert_eq!(ticks(&h.app.kit, 1, Track::Animate), [5.0]);
        assert_eq!(h.app.kit.keys, [at(1, Track::Animate, 5.0)].into());
        let camera = h.at(0, 8.0);
        h.double(camera);
        assert_eq!(h.app.kit.setup.camera.len(), 1);
        h.drag(h.at(2, 5.0), h.at(2, 9.1));
        assert_eq!((ticks(&h.app.kit, 1, Track::Animate), &h.app.kit.keys), (vec![9.0], &[at(1, Track::Animate, 9.0)].into()));
        // One step, although the mouse stopped on the way.
        h.key(egui::Key::Z, Modifiers::COMMAND);
        assert_eq!(ticks(&h.app.kit, 1, Track::Animate), [5.0]);
        h.key(egui::Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
        assert_eq!(ticks(&h.app.kit, 1, Track::Animate), [9.0]);
        h.key(egui::Key::Z, Modifiers::COMMAND);
        // A box around the camera and the animation, then nothing, then both one by one.
        h.drag(h.at(0, 10.0) - vec2(0.0, 5.0), h.at(2, 4.0));
        assert_eq!(h.app.kit.keys.len(), 2);
        h.click(h.at(3, 12.0));
        assert!(h.app.kit.keys.is_empty() && h.app.kit.timeline.row == Some((Some(1), Track::Turn)));
        h.click(h.at(2, 5.0));
        h.mods = Modifiers::COMMAND;
        h.click(h.at(0, 8.0));
        h.mods = Modifiers::NONE;
        assert_eq!(h.app.kit.keys.len(), 2);
        // Both move together, and the grabbed one says where to.
        h.drag(h.at(0, 8.0), h.at(0, 11.0));
        assert_eq!((h.app.kit.setup.camera[0].tick, ticks(&h.app.kit, 1, Track::Animate)), (11.0, vec![8.0]));
        h.click(h.at(0, 11.0));
        assert_eq!(h.app.kit.keys.len(), 1, "a click lets go of the others");
        h.key(egui::Key::Delete, Modifiers::NONE);
        assert!(h.app.kit.setup.camera.is_empty());
        // Along the ruler.
        let y = h.app.kit.timeline.sheet.top() - 10.0;
        h.drag(pos2(h.at(0, 1.0).x, y), pos2(h.at(0, 7.3).x, y));
        assert_eq!(h.app.kit.time, 7.0);
        h.app.kit.timeline.tenths = true;
        h.click(pos2(h.at(0, 7.3).x, y));
        assert!((h.app.kit.time - 7.3).abs() < 0.11);
    }
    #[test]
    fn by_keys() {
        let mut h = Hand::new(kit(&[(1, Track::Text, 2.0), (1, H, 4.0), (2, H, 5.0)]));
        h.key(egui::Key::A, Modifiers::COMMAND);
        assert_eq!(h.app.kit.keys.len(), 2, "not those of others");
        h.frame(vec![Event::Copy]);
        h.key(egui::Key::ArrowRight, Modifiers::COMMAND);
        assert_eq!(h.app.kit.time, 2.0);
        h.key(egui::Key::ArrowRight, Modifiers::SHIFT);
        h.key(egui::Key::ArrowRight, Modifiers::SHIFT);
        h.key(egui::Key::ArrowLeft, Modifiers::SHIFT);
        assert_eq!(h.app.kit.time, 2.1);
        h.frame(vec![Event::Paste("2 keyframes".into())]);
        assert_eq!((ticks(&h.app.kit, 1, Track::Text), ticks(&h.app.kit, 1, H)), (vec![2.0, 2.1], vec![4.0, 4.1]));
        // Several actors: it asks.
        h.app.kit.picked = [1, 3].into();
        h.app.kit.time = 20.0;
        h.frame(vec![Event::Paste("2 keyframes".into())]);
        h.frame(vec![]);
        h.frame(vec![]);
        h.press("Actor 3");
        assert_eq!((ticks(&h.app.kit, 3, H), ticks(&h.app.kit, 1, H).len()), (vec![22.0], 2));
        assert!(h.app.kit.timeline.ask.is_none());
        h.key(egui::Key::Space, Modifiers::NONE);
        assert!(h.app.kit.playing);
        h.key(egui::Key::Space, Modifiers::NONE);
        assert!(!h.app.kit.playing);
        // Also when the window has taken the event away.
        h.ctx.clone().input_mut(|i| i.keys_down.insert(egui::Key::Space));
        h.frame(vec![]);
        assert!(h.app.kit.playing);
        h.frame(vec![]);
        assert!(h.app.kit.playing, "once for each press");
        // Not while something is written.
        h.app.kit.keys = [at(1, H, 4.0)].into();
        h.frame(vec![]);
        h.ctx.memory_mut(|m| m.request_focus(egui::Id::unique("somewhere")));
        h.key(egui::Key::Delete, Modifiers::NONE);
        assert_eq!(ticks(&h.app.kit, 1, H).len(), 2);
    }
    #[test]
    fn wheel_and_menus() {
        let mut h = Hand::new(kit(&[(1, Track::Move, 2.0), (1, Track::Move, 6.0)]));
        let p = h.at(1, 4.0);
        let wheel = |y| Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, y), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Modifiers::NONE };
        h.frame(vec![Event::PointerMoved(p)]);
        let zoom = h.app.kit.timeline.zoom;
        h.frame(vec![wheel(80.0)]);
        (0..20).for_each(|_| h.frame(vec![]));
        assert!(h.app.kit.timeline.zoom > zoom * 1.2);
        assert!((h.app.kit.timeline.tick(p.x) - 4.0).abs() < 0.05, "stays below the mouse");
        let p = h.at(1, 6.0);
        h.button(p, PointerButton::Secondary, true);
        h.button(p, PointerButton::Secondary, false);
        h.frame(vec![]);
        h.frame(vec![]);
        h.press("Choose all of this row");
        assert_eq!(h.app.kit.keys.len(), 2);
        h.frame(vec![]);
        // One speed for both, but each keeps its path.
        let paths: Vec<_> = h.app.kit.setup.keys(Some(1), Track::Move).to_vec();
        if let Some(Key { act: Act::Move(w), .. }) = find_mut(&mut h.app.kit.setup, &at(1, Track::Move, 2.0)) {
            w.path = vec![[9, 9], [9, 10]];
        }
        h.frame(vec![]);
        h.press("Run");
        let now: Vec<_> = h.app.kit.setup.keys(Some(1), Track::Move).iter().map(|k| if let Act::Move(w) = &k.act { (w.speed, w.path.len()) } else { panic!() }).collect();
        assert_eq!((now, paths.len()), (vec![(2.0, 2), (2.0, 1)], 2));
    }
    /// Searching, first for nothing that is there, then a forged model by the Enter key.
    #[test]
    fn found_by_name() {
        let mut k = kit(&[(1, Track::Model, 2.0)]);
        k.setup.forged.push(crate::kit::Forged { id: 9, name: "Golden throne".into(), ..Default::default() });
        k.keys = [at(1, Track::Model, 2.0)].into();
        let mut h = Hand::new(k);
        h.click(h.side("Dressed man"));
        h.frame(vec![]);
        h.press("Forged");
        h.frame(vec![]);
        let field = h.the("Name or number");
        h.click(field);
        h.frame(vec![Event::Text("silver".into())]);
        h.frame(vec![]);
        assert!(h.has("Nothing has this name"));
        h.key(egui::Key::A, Modifiers::COMMAND);
        h.frame(vec![Event::Text("throne".into())]);
        h.key(egui::Key::Enter, Modifiers::NONE);
        assert_eq!(h.app.kit.setup.keys(Some(1), Track::Model)[0].act, Act::Model(Source::Forged(9)));
        h.frame(vec![]);
        assert!(!h.has("Name or number"));
        assert_eq!(h.app.kit.keys.len(), 1, "Ctrl+A was for the text");
    }
    #[test]
    fn overview() {
        let mut h = Hand::new(kit(&[(2, Track::Text, 2.0)]));
        h.press("Everything");
        assert!(h.has("Actor 1") && !h.has("Actor 2"), "only the chosen one");
        h.app.kit.picked.clear();
        h.app.kit.main = None;
        h.frame(vec![]);
        h.frame(vec![]);
        // Another track for the second row of actor 2, which one has already.
        let p = h.label("Actor 2") + vec2(30.0, ROW);
        h.ahead += 1.0;
        h.frame(vec![Event::PointerMoved(p)]);
        h.button(p, PointerButton::Secondary, true);
        h.button(p, PointerButton::Secondary, false);
        h.frame(vec![]);
        h.frame(vec![]);
        h.press("Text");
        assert_eq!(h.app.kit.setup.actors[1].summary, [Track::Move, Track::Text, Track::Turn]);
        h.double(h.label("Actor 2"));
        assert!(h.app.kit.main == Some(2) && !h.app.kit.timeline.all);
    }
    #[test]
    fn quick_hit_button() {
        let mut h = Hand::new(kit(&[]));
        h.app.kit.timeline.row = Some((Some(1), Track::Hit2));
        h.app.kit.time = 3.0;
        h.frame(vec![]);
        h.press("Quick hitsplat and health");
        assert_eq!((ticks(&h.app.kit, 1, Track::Hit2), ticks(&h.app.kit, 1, Track::Health)), (vec![3.0], vec![3.0]));
        // Now its settings are there, and copy it.
        h.click(h.side("4"));
        assert_eq!(ticks(&h.app.kit, 1, Track::Hit4), [3.0]);
        // Three ticks and ten for the health bar.
        let p = h.the("13 (auto)");
        h.drag(p, p + vec2(40.0, 0.0));
        assert!(h.app.kit.setup.length > 13.0 && h.app.kit.setup.length < 20.0, "{}", h.app.kit.setup.length);
        h.key(egui::Key::Z, Modifiers::COMMAND);
        assert_eq!(h.app.kit.setup.length, 0.0);
    }
    /// A hundred actors with all tracks full stay fluid.
    #[test]
    fn many() {
        let mut k = kit(&[]);
        for id in 4..=100 {
            k.setup.actors.push(Actor { id, name: format!("Actor {id}"), ..Default::default() });
        }
        for a in &mut k.setup.actors {
            for t in Track::ALL {
                let act = match t {
                    Track::Move => Act::Move(Walk { path: vec![[1, 1], [1, 2]], ..Default::default() }),
                    Track::Show => Act::Show(true),
                    _ => continue,
                };
                a.tracks.insert(t, (0..500).map(|i| Key { tick: i as f64 * 4.0, act: act.clone() }).collect());
            }
        }
        k.picked.clear();
        let mut h = Hand::new(k);
        h.app.kit.timeline.all = true;
        (0..3).for_each(|_| h.frame(vec![]));
        let t = Instant::now();
        for i in 0..30 {
            h.app.kit.time = i as f64;
            h.frame(vec![]);
        }
        let each = t.elapsed() / 30;
        println!("{each:?} for each picture");
        assert!(each < Duration::from_millis(30), "{each:?}");
    }

    // -------------------------------------------------------- pictures

    /// Somebody who walks, fights and talks, with a camera.
    fn made_up() -> Kit {
        let mut s = Setup::default();
        for (id, name, colour) in [(1, "Captain Dagger", Some([214, 90, 70])), (2, "TzTok-Jad", None), (3, "A bystander with a very long name", Some([80, 150, 220])), (4, "", None)] {
            s.actors.push(Actor { id, name: name.into(), colour, at: [30.5 + id as f32, 32.5], ..Default::default() });
        }
        s.last = 4;
        let mut put = |a: u32, t: Track, tick: f64, act: Act| drop(s.put(Some(a).filter(|_| t != Track::Camera), t, Key { tick, act }));
        let walk = |n: i32, looping| Act::Move(Walk { path: (0..=n).map(|i| [31, 32 + i]).collect(), looping, ..Default::default() });
        put(1, Track::Move, 0.0, walk(6, false));
        put(1, Track::Move, 12.0, walk(3, false));
        put(1, Track::Animate, 0.0, Act::Animate(Moves { poses: crate::kit::Poses { idle: Some(808), walk: Some(819), run: Some(824), ..Default::default() }, ..Default::default() }));
        put(1, Track::Animate, 7.0, Act::Animate(Moves { active: Some(863), looping: true, ..Default::default() }));
        put(1, Track::Turn, 7.0, Act::Turn(Turn { from: 0.0, to: 2.4, lasts: 2.0, ..Default::default() }));
        put(1, Track::Show, 0.0, Act::Show(true));
        put(1, Track::Show, 18.0, Act::Show(false));
        put(1, Track::Text, 1.0, Act::Text(Text { lasts: 5.0, text: "Stand back, this one is mine!".into() }));
        put(1, Track::Overhead, 6.0, Act::Overhead(Overhead { skull: None, prayer: Some("Deflect magic".into()) }));
        put(1, Track::Effect1, 9.0, Act::Effect(crate::kit::Effect { id: 1500, ..Default::default() }));
        put(2, Track::Move, 3.0, walk(4, true));
        put(2, Track::Turn, 5.0, Act::Turn(Turn { from: 1.0, to: 4.0, ..Default::default() }));
        put(2, Track::Animate, 8.0, Act::Animate(Moves::default()));
        put(3, Track::Model, 4.0, Act::Model(Source::Npc(1)));
        for (i, x) in [(0, 9.0), (1, 10.5), (2, 13.0)] {
            put(1, Track::HITS[i], x, Act::Hit(Hit { damage: Some(740 + i as u32 * 51), ..Default::default() }));
            put(1, Track::Health, x, Act::Health(Health { now: 9900 - 1500 * (i as u32 + 1), lasts: 4.0, ..Default::default() }));
        }
        let view = |x: f32, yaw: f32| View { eye: [x * 512.0, 1400.0, 28.0 * 512.0], yaw, pitch: -0.3, wide: 0.62 };
        put(0, Track::Camera, 0.0, Act::Camera(Shot { view: view(32.0, 0.0), ..Default::default() }));
        put(0, Track::Camera, 10.0, Act::Camera(Shot { view: view(36.0, -0.5), follow: Some(crate::kit::Follow { actor: 1, distance: 3000.0 }), ..Default::default() }));
        let mut k = Kit { setup: s, time: 8.4, ..Default::default() };
        (k.picked, k.main) = ([1].into(), Some(1));
        k
    }
    /// Pictures of the page for each kind of key: RSCT_CACHE=folder RSCT_OUT=folder.
    #[test]
    #[ignore]
    fn pictures() {
        let out = std::path::PathBuf::from(std::env::var_os("RSCT_OUT").expect("RSCT_OUT"));
        let row = |t| Some((Some(1), t));
        let list: Vec<(&str, Track, f64, [u32; 2], bool)> = vec![
            ("move", Track::Move, 0.0, [1280, 800], false),
            ("animate-light", Track::Animate, 7.0, [1280, 800], true),
            ("turn", Track::Turn, 7.0, [1000, 700], false),
            ("camera", Track::Camera, 10.0, [1280, 800], false),
            ("camera-place-light", Track::Camera, 0.0, [1000, 700], true),
            ("show", Track::Show, 18.0, [1000, 700], false),
            ("effect", Track::Effect1, 9.0, [1920, 1080], false),
            ("text", Track::Text, 1.0, [1000, 700], true),
            ("overhead", Track::Overhead, 6.0, [1280, 800], false),
            ("health", Track::Health, 9.0, [1280, 800], false),
            ("hit-light", Track::Hit1, 9.0, [1280, 800], true),
            ("model", Track::Model, 4.0, [1280, 800], false),
            ("small", Track::Camera, 0.0, [1000, 560], false),
            ("none", Track::Hit1, 99.0, [1280, 800], false),
            ("all", Track::Move, 0.0, [1280, 800], false),
            ("all-narrow-light", Track::Move, 0.0, [1000, 700], true),
        ];
        let only = std::env::var("RSCT_ONLY").unwrap_or_default();
        for (name, t, tick, size, light) in list.into_iter().filter(|l| l.0.contains(&only)) {
            let ctx = egui::Context::default();
            let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), light, download: false, ..Default::default() };
            let mut app = App::new(&ctx, s, false);
            app.kit = made_up();
            app.page = Page::Scenes;
            if name.starts_with("all") {
                app.kit.timeline.all = true;
                app.kit.picked = Default::default();
                app.kit.main = None;
            } else {
                let a = if t == Track::Model { 3 } else { 1 };
                (app.kit.picked, app.kit.main) = ([a].into(), Some(a));
                app.kit.keys = [(Some(a).filter(|_| t != Track::Camera), t, tick.to_bits())].into();
                app.kit.timeline.row = row(t);
            }
            if name.starts_with("anim") || t == Track::Model {
                app.kit.timeline.keys.search(t);
            }
            let mut events = vec![];
            if name == "small" {
                app.kit.timeline.seconds = true;
                // Makes the panel as low as possible.
                let button = |y, pressed| Event::PointerButton { pos: pos2(600.0, y), button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
                let y = 560.0 - 14.0 - 260.0;
                events = vec![Event::PointerMoved(pos2(600.0, 500.0)), button(500.0, false), Event::PointerMoved(pos2(600.0, 540.0)), button(y, true), Event::PointerMoved(pos2(600.0, y))];
            }
            let img = draw(&ctx, &mut app, size, events);
            img.save(&out.join(format!("{name}.png")));
        }
    }
    trait Save {
        fn save(&self, p: &std::path::Path);
    }
    impl Save for Img {
        fn save(&self, p: &std::path::Path) {
            image::save_buffer(p, &self.px, self.w as u32, self.h as u32, image::ColorType::Rgba8).unwrap();
        }
    }
    /// The window as a picture, once nothing is loading any more and the events are done, last one first. A smaller copy of `shot::paint`.
    fn draw(ctx: &egui::Context, app: &mut App, size: [u32; 2], mut events: Vec<Event>) -> Img {
        let mut tex: std::collections::HashMap<egui::TextureId, Img> = Default::default();
        let begin = Instant::now();
        let mut calm = 0;
        loop {
            let area = Rect::from_min_size(Default::default(), vec2(size[0] as f32, size[1] as f32));
            let input = egui::RawInput { screen_rect: Some(area), time: Some(begin.elapsed().as_secs_f64()), events: if calm > 1 { events.pop().into_iter().collect() } else { vec![] }, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.frame(ui));
            for (id, d) in std::mem::take(&mut out.textures_delta.set).into_iter().flat_map(|(id, l)| l.into_iter().map(move |d| (id, d))) {
                let epaint::ImageData::Color(c) = &d.image;
                let px: Vec<u8> = c.pixels().iter().flat_map(|p| p.to_array()).collect();
                let ([w, h], [x, y]) = (c.resolution(), d.pos.unwrap_or_default());
                if d.pos.is_none() {
                    tex.insert(id, Img { w, h, px });
                } else {
                    let t = tex.get_mut(&id).unwrap();
                    (0..h).for_each(|r| t.px[((y + r) * t.w + x) * 4..][..w * 4].copy_from_slice(&px[r * w * 4..][..w * 4]));
                }
            }
            calm = if app.busy() || begin.elapsed() < Duration::from_millis(1500) { 0 } else { calm + 1 };
            assert!(begin.elapsed() < Duration::from_secs(60), "still loading");
            if calm > 9 {
                return paint(&ctx.tessellate(out.shapes, out.pixels_per_point), &tex, size);
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }
    fn paint(list: &[egui::ClippedPrimitive], tex: &std::collections::HashMap<egui::TextureId, Img>, size: [u32; 2]) -> Img {
        let mut out = Img::new(size[0] as usize, size[1] as usize);
        out.px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
        for c in list {
            let epaint::Primitive::Mesh(m) = &c.primitive else { continue };
            let Some(t) = tex.get(&m.texture_id) else { continue };
            let clip = c.clip_rect.intersect(Rect::from_min_size(Default::default(), vec2(out.w as f32, out.h as f32)));
            for tri in m.indices.as_chunks::<3>().0 {
                let [a, b, c] = tri.map(|i| &m.vertices[i as usize]);
                let area = (b.pos - a.pos).rot90().dot(c.pos - a.pos);
                if area.abs() < 1e-9 {
                    continue;
                }
                let (lo, hi) = (a.pos.min(b.pos).min(c.pos).max(clip.min.round()), a.pos.max(b.pos).max(c.pos).min(clip.max.round()));
                for y in lo.y.max(0.0) as usize..hi.y.max(0.0).ceil() as usize {
                    for x in lo.x.max(0.0) as usize..hi.x.max(0.0).ceil() as usize {
                        let p = pos2(x as f32 + 0.5, y as f32 + 0.5);
                        // Edges of two triangles are drawn once: top-left rule.
                        let e = |p: Pos2, q: Pos2, r: Pos2| {
                            let (v, d) = ((q - p).rot90().dot(r - p) / area, (q - p) * area.signum());
                            (v, v > 0.0 || v == 0.0 && (d.y < 0.0 || d.y == 0.0 && d.x > 0.0))
                        };
                        let ((u, i), (v, j), (w, k)) = (e(b.pos, c.pos, p), e(c.pos, a.pos, p), e(a.pos, b.pos, p));
                        if !(i && j && k) {
                            continue;
                        }
                        let uv = (a.uv.to_vec2() * u + b.uv.to_vec2() * v + c.uv.to_vec2() * w) * vec2(t.w as f32, t.h as f32) - vec2(0.5, 0.5);
                        let f = uv - uv.floor();
                        let at = |dx: f32, dy: f32, n: usize| t.px[((uv.y.floor() + dy).clamp(0.0, t.h as f32 - 1.0) as usize * t.w + (uv.x.floor() + dx).clamp(0.0, t.w as f32 - 1.0) as usize) * 4 + n] as f32;
                        let src: [f32; 4] = std::array::from_fn(|n| {
                            let c4 = |q: &epaint::Vertex| q.color.to_array()[n] as f32;
                            let texel = (at(0.0, 0.0, n) * (1.0 - f.x) + at(1.0, 0.0, n) * f.x) * (1.0 - f.y) + (at(0.0, 1.0, n) * (1.0 - f.x) + at(1.0, 1.0, n) * f.x) * f.y;
                            texel * (c4(a) * u + c4(b) * v + c4(c) * w) / 255.0
                        });
                        let o = &mut out.px[(y * size[0] as usize + x) * 4..][..3];
                        for n in 0..3 {
                            o[n] = (src[n] + o[n] as f32 * (1.0 - src[3] / 255.0)).clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            }
        }
        out
    }
}
