//! The model anvil: parts, colours and light of a forged model.
use crate::cache::{Cache, Kind};
use crate::gui::detail::View;
use crate::gui::pages::{label_of, title};
use crate::gui::viewer::{Named, Save, Shown, Viewer};
use crate::gui::work::{Task, dialog, take};
use crate::gui::{App, Page, accent};
use crate::kit::forge::{self, LIGHTS, PLAIN, pack, unpack};
use crate::kit::{Forged, PARTS, Part, Shape, Source, import};
use crate::model::hsl_to_rgb;
use crate::outfit;
use crate::raster::Scene;
use crate::search::Query;
use anyhow::{Context, Result};
use eframe::egui::{self, Align2, Color32, DragValue, FontId, Key, Modifiers, RichText, Sense, Stroke, StrokeKind, vec2};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Weak};

type Swaps = Vec<(u16, u16)>;
const AXES: [&str; 3] = ["East", "Up", "North"];
/// Where parts come from, with the numbers of the search menu.
const FROM: [(Page, &str); 5] = [(Page::Data(Kind::Npc), "NPC"), (Page::Data(Kind::Item), "Item"), (Page::Data(Kind::Object), "Object"), (Page::Data(Kind::Effect), "Effect"), (Page::Models, "Model")];

#[derive(Clone, Copy, PartialEq, Default)]
enum Tab {
    #[default]
    Part,
    Colours,
    Materials,
    Group,
    Whole,
}
/// How items are added.
#[derive(Clone, Copy, PartialEq, Default)]
enum Worn {
    #[default]
    No,
    Man,
    Woman,
}
/// What undo goes back to. `no` tells apart what was begun as something new.
#[derive(Clone)]
struct State {
    no: u32,
    model: Forged,
}
/// What is known about the model of a part.
struct Facts {
    model: Arc<crate::model::Model>,
    colours: Vec<(u16, usize)>,
    materials: Vec<(u16, usize)>,
}
type Known = Vec<(Shape, Result<Arc<Facts>, String>)>;
struct Built {
    /// The camera was not told where to look.
    free: bool,
    shown: Option<Shown>,
    known: Known,
    bad: Vec<(usize, String)>,
    own: Named,
}
enum Loaded {
    Open(Forged),
    Add(Vec<Part>),
}
#[derive(Clone)]
enum Hit {
    Thing(Page, u32, String),
    Look(Box<outfit::Look>, String),
}

pub struct Anvil {
    pub parts: Vec<Part>,
    /// Everything but the parts.
    work: Forged,
    no: u32,
    /// As it was forged or opened last.
    kept: Option<Forged>,
    /// Which forged model of the scene each of them became.
    ids: HashMap<u32, u32>,
    past: Vec<State>,
    future: Vec<State>,
    /// A click on Undo (true) or Redo, done before the next frame looks for changes.
    step_to: Option<bool>,
    /// One pull at a value, or typing into one field, is one step.
    held: Option<Option<egui::Id>>,
    chosen: Option<usize>,
    tab: Tab,
    // adding
    find: String,
    from: Option<Page>,
    people: bool,
    whole: bool,
    worn: Worn,
    /// What the results are for: text, choices and number of loaded lists.
    applied: Option<(String, Option<Page>, bool, usize)>,
    hits: Vec<Hit>,
    clothes: Option<Result<outfit::Shared>>,
    clothes_task: Option<Task<Result<outfit::Shared>>>,
    adding: Option<Task<Result<(Vec<Part>, Named)>>>,
    file: Option<Task<Result<Option<Loaded>>>>,
    // preview
    cache: Weak<Cache>,
    known: Known,
    build: Option<(Forged, Task<Result<Built>>)>,
    built: Option<Forged>,
    bad: Vec<(usize, String)>,
    error: Option<String>,
    /// Middle and size of what the camera looks at. Stays while a part is changed.
    frame: Option<([f32; 3], f32)>,
    view: Option<View>,
    viewer: Viewer,
    /// Movements of the things that were added.
    moves: Named,
    moves_task: Option<Task<Result<Named>>>,
    // tabs
    together: bool,
    group: u32,
    set: bool,
    /// How far the values of a group were pulled so far.
    pulled: [[f32; 3]; 4],
    picker: u16,
    row: Option<u16>,
    shades: bool,
    copied: Option<(Swaps, Swaps)>,
    pictures: HashMap<u16, Option<u32>>,
}
impl Default for Anvil {
    fn default() -> Self {
        Self { parts: vec![], work: Forged::default(), no: 0, kept: None, ids: HashMap::new(), past: vec![], future: vec![], step_to: None, held: None, chosen: None, tab: Tab::Part, find: String::new(), from: None, people: false, whole: false, worn: Worn::No, applied: None, hits: vec![], clothes: None, clothes_task: None, adding: None, file: None, cache: Weak::new(), known: vec![], build: None, built: None, bad: vec![], error: None, frame: None, view: None, viewer: viewer(), moves: vec![], moves_task: None, together: true, group: 1, set: false, pulled: Default::default(), picker: pack(0, 7, 63), row: None, shades: true, copied: None, pictures: HashMap::new() }
    }
}

fn viewer() -> Viewer {
    let mut v = Viewer::default();
    v.speed = 1.0;
    v
}
/// Imported models are shared, so that they need not be compared corner by corner.
fn same(a: &Forged, b: &Forged) -> bool {
    let part = |a: &Part, b: &Part| {
        let shape = match (&a.shape, &b.shape) {
            (Shape::Mesh(x), Shape::Mesh(y)) => Arc::ptr_eq(x, y),
            (x, y) => x == y,
        };
        shape && (a.group, a.hidden, a.invert, a.rides, a.tiles, a.fine, a.scale, a.turn) == (b.group, b.hidden, b.invert, b.rides, b.tiles, b.fine, b.scale, b.turn) && (&a.name, &a.colours, &a.materials) == (&b.name, &b.colours, &b.materials)
    };
    (&a.name, a.light, a.scale, a.priority) == (&b.name, b.light, b.scale, b.priority) && a.parts.len() == b.parts.len() && a.parts.iter().zip(&b.parts).all(|(a, b)| part(a, b))
}
/// The same where it can be seen: names, groups and light do not need another picture.
fn seen(f: &Forged) -> Forged {
    let parts = f.parts.iter().map(|p| Part { name: String::new(), group: 0, ..p.clone() }).collect();
    Forged { id: 0, name: String::new(), light: None, parts, ..*f }
}
/// Changes one swap; the same as before is none.
fn swap(list: &mut Swaps, from: u16, to: u16) {
    list.retain(|x| x.0 != from);
    if from != to {
        list.push((from, to));
    }
}
fn swapped(list: &Swaps, from: u16) -> u16 {
    list.iter().find(|x| x.0 == from).map_or(from, |x| x.1)
}
fn colour(c: u16) -> Color32 {
    let [r, g, b] = hsl_to_rgb(c).map(|x| (x * 255.0).round() as u8);
    Color32::from_rgb(r, g, b)
}
fn facts<'a>(known: &'a Known, s: &Shape) -> Option<&'a Result<Arc<Facts>, String>> {
    let hit = |k: &&(Shape, Result<Arc<Facts>, String>)| match (&k.0, s) {
        (Shape::Mesh(a), Shape::Mesh(b)) => Arc::ptr_eq(a, b),
        (a, b) => a == b,
    };
    known.iter().find(hit).map(|k| &k.1)
}

/// The preview, on another thread. What was read before is used again.
fn build(c: &Cache, f: &Forged, mut known: Known, last: Option<Shown>, frame: Option<([f32; 3], f32)>) -> Built {
    known.retain(|k| k.1.is_ok());
    for p in &f.parts {
        if facts(&known, &p.shape).is_none() {
            let r = forge::shape(c, &p.shape).map_err(|e| format!("{e:#}")).map(|model| {
                let [colours, materials] = forge::colours_of(&model);
                Arc::new(Facts { model: Arc::new(model), colours, materials })
            });
            known.push((p.shape.clone(), r));
        }
    }
    let mut load = |s: &Shape| match facts(&known, s) {
        Some(Ok(k)) => Ok(k.model.clone()),
        Some(Err(e)) => Err(anyhow::anyhow!("{e}")),
        None => Err(anyhow::anyhow!("not read")),
    };
    let (model, _) = forge::build(f, &mut load);
    let bad = f.parts.iter().enumerate().filter_map(|(i, p)| Some((i, facts(&known, &p.shape)?.as_ref().err()?.clone()))).collect();
    let mut own: Named = vec![];
    for p in &f.parts {
        let more = match &p.shape {
            Shape::Thing(Source::Person(l)) => forge::wardrobe(c).map(|w| outfit::movements(c, &w, l)).unwrap_or_default(),
            Shape::Thing(Source::Npc(i)) => c.own_animations(Kind::Npc, *i),
            Shape::Thing(Source::Object(i)) => c.own_animations(Kind::Object, *i),
            Shape::Thing(Source::Effect(i)) => c.own_animations(Kind::Effect, *i),
            _ => vec![],
        };
        join(&mut own, more);
    }
    let shown = (!model.parts.is_empty() || !model.emitters.is_empty()).then(|| {
        // Textures take the longest, so those of the last picture stay.
        let old = last.filter(|l| {
            let old = &l.scene;
            old.model.scenery == model.scenery && model.parts.iter().all(|p| p.material < 0 || old.surfaces.contains_key(&p.material)) && model.emitters.iter().all(|e| old.sparks.contains_key(&e.kind))
        });
        let mut s = match old {
            Some(l) => {
                let s = Scene::new(model, l.scene.surfaces.clone());
                Scene { sparks: l.scene.sparks.clone(), ..s }
            }
            None => c.scene(model, 1024),
        };
        if let Some((centre, radius)) = frame {
            (s.centre, s.radius) = (centre, radius);
        }
        // Where the feet are.
        s.floor = 0.0;
        Shown::new(Arc::new(s))
    });
    Built { free: frame.is_none(), shown, known, bad, own }
}
fn join(to: &mut Named, more: Named) {
    for m in more {
        if !to.iter().any(|x| x.1 == m.1) {
            to.push(m);
        }
    }
}

impl Anvil {
    /// Puts more parts on the anvil, as a group of their own.
    pub fn add(&mut self, mut parts: Vec<Part>) {
        if parts.is_empty() {
            return;
        }
        self.remember();
        if let Some(g) = self.parts.iter().map(|p| p.group).max() {
            let least = parts.iter().map(|p| p.group).min().unwrap_or(0);
            parts.iter_mut().for_each(|p| p.group = (p.group - least).saturating_add(g).saturating_add(1));
        }
        self.chosen = Some(self.parts.len());
        self.group = parts[0].group;
        if self.parts.is_empty() && self.work.name.is_empty() {
            // "Zamorak 1" is a part of Zamorak.
            let n = &parts[0].name;
            self.work.name = if parts.len() > 1 { n.strip_suffix(" 1").unwrap_or(n) } else { n }.into();
        }
        self.parts.extend(parts);
        self.frame = None;
    }
    /// A forged model of the scene to work on, or something new without a number.
    pub fn open(&mut self, f: &Forged) {
        self.remember();
        self.no = self.past.iter().chain(&self.future).map(|s| s.no).max().unwrap_or(0).max(self.no) + 1;
        if f.id > 0 {
            self.ids.insert(self.no, f.id);
        }
        self.put(f.clone());
        self.frame = None;
        self.kept = Some(self.now());
    }
    pub fn busy(&self) -> bool {
        self.clothes_task.is_some() || self.adding.is_some() || self.file.is_some() || self.build.is_some() || self.moves_task.is_some() || self.viewer.busy() || self.view.as_ref().is_some_and(|v| v.busy())
    }

    /// As it is now.
    pub fn now(&self) -> Forged {
        let mut f = Forged { id: self.ids.get(&self.no).copied().unwrap_or(0), parts: self.parts.clone(), ..self.work.clone() };
        f.mend();
        f
    }
    /// Another scene was opened: what is here becomes a new model there.
    pub fn other_scene(&mut self) {
        self.ids.clear();
    }
    /// Whether there are parts that are nowhere else.
    pub fn unsaved(&self) -> bool {
        !self.parts.is_empty() && !self.kept.as_ref().is_some_and(|k| same(&self.now(), k))
    }
    fn put(&mut self, f: Forged) {
        self.parts = f.parts.clone();
        self.work = Forged { id: 0, parts: vec![], ..f };
        self.chosen = self.chosen.unwrap_or(0).checked_rem(self.parts.len());
        self.row = None;
    }
    /// A step to go back to.
    fn remember(&mut self) {
        let s = State { no: self.no, model: self.now() };
        self.step(s);
        self.held = None;
    }
    fn step(&mut self, s: State) {
        self.past.push(s);
        if self.past.len() > 200 {
            self.past.remove(0);
        }
        self.future.clear();
    }
    fn undo(&mut self, back: bool) {
        let (from, to) = if back { (&mut self.past, &mut self.future) } else { (&mut self.future, &mut self.past) };
        let Some(s) = from.pop() else { return };
        let now = Forged { id: 0, parts: self.parts.clone(), ..self.work.clone() };
        to.push(State { no: self.no, model: now });
        if s.no != self.no || s.model.parts.len() != self.parts.len() {
            self.frame = None;
        }
        self.no = s.no;
        self.held = None;
        self.put(s.model);
    }
    /// Remembers what a frame has changed, once for each pull at something.
    fn notice(&mut self, ui: &egui::Ui, before: State) {
        let focus = ui.memory(|m| m.focused());
        let down = ui.input(|i| i.pointer.any_down());
        if self.no != before.no || same(&self.now(), &before.model) {
            if !down && focus.is_none() {
                self.held = None;
            }
            return;
        }
        if self.held.is_none_or(|h| h != focus) {
            self.step(before);
        }
        self.held = (down || focus.is_some()).then_some(focus);
    }
    fn count(&self, group: u32) -> usize {
        self.parts.iter().filter(|p| p.group == group).count()
    }
    fn facts(&self, i: usize) -> Option<Arc<Facts>> {
        facts(&self.known, &self.parts.get(i)?.shape)?.as_ref().ok().cloned()
    }
    /// All colours of a part become the one of the picker.
    fn paint(&mut self, i: usize) {
        let Some(f) = self.facts(i) else { return };
        let [h, s, l] = unpack(self.picker);
        for (from, _) in &f.colours {
            let l = if self.shades { unpack(*from)[2] } else { l };
            swap(&mut self.parts[i].colours, *from, pack(h, s, l));
        }
    }
}

/// A row of small squares to choose a value from.
fn strip(ui: &mut egui::Ui, name: &str, value: &mut u16, most: u16, at: impl Fn(u16) -> u16) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let (label, _) = ui.allocate_exact_size(vec2(62.0, 20.0), Sense::hover());
        ui.painter().text(label.left_center(), Align2::LEFT_CENTER, name, FontId::proportional(14.0), ui.visuals().weak_text_color());
        let (r, resp) = ui.allocate_exact_size(vec2((ui.available_width() - 62.0).max(60.0), 20.0), Sense::click_and_drag());
        resp.widget_info(|| egui::WidgetInfo::slider(true, *value as f64, name));
        let n = most as f32 + 1.0;
        if let Some(p) = resp.interact_pointer_pos() {
            let v = ((p.x - r.left()) / r.width() * n).floor().clamp(0.0, most as f32) as u16;
            changed = v != *value;
            *value = v;
        }
        let x = |v: f32| r.left() + r.width() * v / n;
        for v in 0..=most {
            let cell = egui::Rect::from_min_max(egui::pos2(x(v as f32), r.top()), egui::pos2(x(v as f32 + 1.0) + 0.5, r.bottom()));
            ui.painter().rect_filled(cell.intersect(r), 0.0, colour(at(v)));
        }
        let mark = egui::Rect::from_min_max(egui::pos2(x(*value as f32), r.top()), egui::pos2(x(*value as f32 + 1.0), r.bottom())).expand2(vec2(2.0, 2.0));
        ui.painter().rect_stroke(mark, 2.0, Stroke::new(3.0, Color32::BLACK), StrokeKind::Middle);
        ui.painter().rect_stroke(mark, 2.0, Stroke::new(1.5, Color32::WHITE), StrokeKind::Middle);
        changed |= ui.add_sized([54.0, 22.0], DragValue::new(value).range(0..=most).speed(0.2)).changed();
    });
    changed
}
fn square(ui: &mut egui::Ui, c: u16, size: f32) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    ui.painter().rect_filled(r, 4.0, colour(c));
    ui.painter().rect_stroke(r, 4.0, ui.visuals().widgets.noninteractive.bg_stroke, StrokeKind::Inside);
    resp
}
/// A text that ends with dots when there is no room for it.
fn fitting(ui: &egui::Ui, at: egui::Pos2, width: f32, text: &str, size: f32, c: Color32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), FontId::proportional(size), c);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(20.0));
    let g = ui.painter().layout_job(job);
    ui.painter().galley(at - vec2(0.0, g.size().y / 2.0), g, c);
}
fn weak(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).weak());
}
/// Labels of a table with one column for each direction.
fn heads(ui: &mut egui::Ui) {
    ui.label("");
    for a in AXES {
        ui.add_sized([CELL[0], 14.0], egui::Label::new(RichText::new(a).weak()));
    }
    ui.end_row();
}
const CELL: [f32; 2] = [98.0, 24.0];

impl App {
    pub(in crate::gui) fn anvil_page(&mut self, ui: &mut egui::Ui, cache: &Arc<Cache>) {
        let mut a = std::mem::take(&mut self.kit.anvil);
        self.anvil_with(ui, cache, &mut a);
        // Something on this page may have asked for more meanwhile.
        a.add(std::mem::take(&mut self.kit.anvil.parts));
        self.kit.anvil = a;
    }
    fn anvil_with(&mut self, ui: &mut egui::Ui, cache: &Arc<Cache>, a: &mut Anvil) {
        // A search from elsewhere, such as the `shot` command.
        if let Some(l) = self.lists.remove(&Page::Anvil) {
            a.find = l.find;
        }
        let ctx = ui.ctx().clone();
        if !std::ptr::eq(a.cache.as_ptr(), Arc::as_ptr(cache)) {
            // Another game cache: only the work stays.
            (a.known, a.built, a.build, a.frame, a.applied) = (vec![], None, None, None, None);
            (a.clothes, a.clothes_task, a.moves_task, a.adding) = (None, None, None, None);
            (a.moves, a.pictures) = (vec![], HashMap::new());
            a.viewer = viewer();
            a.cache = Arc::downgrade(cache);
        }
        self.anvil_arrivals(a);
        if let Some(back) = a.step_to.take() {
            a.undo(back);
        }
        if ctx.memory(|m| m.focused().is_none()) {
            let (mut back, mut on, mut gone) = (false, false, false);
            ctx.input_mut(|i| {
                on = i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) || i.consume_key(Modifiers::COMMAND, Key::Y);
                back = i.consume_key(Modifiers::COMMAND, Key::Z);
                gone = i.consume_key(Modifiers::NONE, Key::Delete);
            });
            if back || on {
                a.undo(back);
            }
            if let Some(i) = a.chosen.filter(|_| gone) {
                a.remember();
                a.parts.remove(i);
                a.chosen = i.min(a.parts.len().max(1) - 1).checked_rem(a.parts.len());
            }
        }
        // A new press is a new step.
        if ctx.input(|i| i.pointer.any_pressed()) {
            a.held = None;
        }
        let before = State { no: a.no, model: a.now() };

        self.anvil_top(ui, cache, a);
        ui.add_space(6.0);
        let wide = ui.available_width();
        egui::Panel::left("anvil")
            .resizable(true)
            .default_size(410.0)
            .size_range(390.0..=(wide - 420.0).max(391.0))
            .frame(egui::Frame::new().inner_margin(egui::Margin { right: 12, ..Default::default() }))
            .show(ui, |ui| self.anvil_side(ui, cache, a));
        a.chosen = a.chosen.filter(|i| *i < a.parts.len());
        a.notice(ui, before);

        // Built again after every change; the old one stays until the new one is there.
        if let Some(r) = a.build.as_ref().and_then(|b| b.1.poll()) {
            let (what, _) = a.build.take().unwrap();
            a.error = None;
            match r.unwrap_or_else(|_| Err(anyhow::anyhow!("an internal error stopped this"))) {
                Ok(b) => {
                    (a.known, a.bad) = (b.known, b.bad);
                    match b.shown {
                        Some(s) => {
                            a.frame = a.frame.or(b.free.then_some((s.scene.centre, s.scene.radius)));
                            let mut own = b.own;
                            join(&mut own, a.moves.clone());
                            // Movements are only offered: working on something that runs is hard.
                            if a.viewer.shown.is_none() {
                                a.viewer.change(&ctx, cache, s.clone(), vec![], false);
                            }
                            a.viewer.change(&ctx, cache, s, own, false);
                        }
                        None => a.viewer.shown = None,
                    }
                }
                Err(e) => a.error = Some(format!("{e:#}")),
            }
            a.built = Some(what);
        }
        let want = seen(&a.now());
        if a.build.is_none() && (a.frame.is_none() && a.viewer.shown.is_some() || a.built.as_ref().is_none_or(|b| !same(b, &want))) {
            let (c, f, known, last, frame) = (cache.clone(), want.clone(), a.known.iter().filter_map(|(s, k)| Some((s.clone(), Ok(k.as_ref().ok()?.clone())))).collect::<Known>(), a.viewer.shown.clone(), a.frame);
            // Those of parts that are gone are only kept while there are few.
            let known = if known.len() > 300 { known.into_iter().filter(|k| f.parts.iter().any(|p| p.shape == k.0)).collect() } else { known };
            a.build = Some((want, Task::new(&ctx, move || Ok(build(&c, &f, known, last, frame)))));
        }
        a.viewer.update();
        if let Some(v) = &mut a.view {
            v.update(&ctx);
        }
        self.stage.update(&ctx, cache, &self.settings.around);
        egui::CentralPanel::no_frame().show(ui, |ui| self.anvil_view(ui, cache, a));
    }

    /// What was asked for and has come in.
    fn anvil_arrivals(&mut self, a: &mut Anvil) {
        if let Some(r) = take(&mut a.clothes_task) {
            a.clothes = Some(r);
        }
        match take(&mut a.adding) {
            Some(Ok((parts, moves))) => {
                join(&mut a.moves, moves);
                if let Some(p) = parts.first() {
                    let n = parts.len();
                    self.say(if n > 1 { format!("Added {} in {n} parts", p.name.strip_suffix(" 1").unwrap_or(&p.name)) } else { format!("Added {}", p.name) }, false);
                }
                a.add(parts);
            }
            Some(Err(e)) => self.say(format!("Not added: {e:#}"), true),
            None => {}
        }
        match take(&mut a.file) {
            Some(Ok(Some(Loaded::Open(f)))) => a.open(&f),
            Some(Ok(Some(Loaded::Add(p)))) => a.add(p),
            Some(Err(e)) => self.say(format!("Not opened: {e:#}"), true),
            _ => {}
        }
        match take(&mut a.moves_task) {
            Some(Ok(m)) => {
                self.say(if m.is_empty() { "Nothing that moves uses these models".into() } else { format!("{} animations found, choose one below the model", m.len()) }, false);
                join(&mut a.moves, m);
                a.built = None;
            }
            Some(Err(e)) => self.say(format!("{e:#}"), true),
            None => {}
        }
    }

    fn anvil_top(&mut self, ui: &mut egui::Ui, cache: &Arc<Cache>, a: &mut Anvil) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            self.header(ui);
            ui.add_space(8.0);
            ui.add(egui::TextEdit::singleline(&mut a.work.name).hint_text("Name").desired_width(170.0));
            let id = a.ids.get(&a.no).copied().filter(|i| self.kit.setup.forged(*i).is_some());
            let any = a.parts.iter().any(|p| !p.hidden);
            let main = self.kit.main.and_then(|m| self.kit.setup.actor(m)).map(|m| if m.name.is_empty() { "the chosen object".into() } else { m.name.clone() });
            let mut forge = None;
            let tip = if id.is_some() { "Save the changes to this forged model" } else { "Make one model of all parts, to use in the Scene maker" };
            if ui.add_enabled(any, egui::Button::new(RichText::new("Forge").strong())).on_hover_text(tip).on_disabled_hover_text("Add a part first").clicked() {
                forge = Some((false, false));
            }
            let r = ui.add_enabled(any && main.is_some(), egui::Button::new("Forge and set"));
            if r.on_hover_text(format!("The same, and {} gets this model", main.as_deref().unwrap_or(""))).on_disabled_hover_text(if any { "Choose an object in the Scene maker first" } else { "Add a part first" }).clicked() {
                forge = Some((true, false));
            }
            let mut open = None;
            ui.menu_button("Forged models  ⏷", |ui| {
                ui.set_width(280.0);
                if ui.button("Begin something new").clicked() {
                    open = Some(Forged::default());
                    ui.close();
                }
                if ui.add_enabled(any && id.is_some(), egui::Button::new("Forge as another model")).on_hover_text("Leaves the one that was opened as it is").clicked() {
                    forge = Some((false, true));
                    ui.close();
                }
                ui.separator();
                if self.kit.setup.forged.is_empty() {
                    weak(ui, "Nothing was forged in this scene yet");
                }
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    let mut gone = None;
                    for f in &self.kit.setup.forged {
                        ui.horizontal(|ui| {
                            // The other way round, so that the name takes what is left.
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let of = |s: &Source| *s == Source::Forged(f.id);
                                let used = self.kit.setup.actors.iter().any(|x| of(&x.source) || x.tracks.values().flatten().any(|k| matches!(&k.act, crate::kit::Act::Model(s) if of(s))));
                                if ui.add_enabled(!used, egui::Button::new("✖").frame(false)).on_hover_text("Delete this model").on_disabled_hover_text("An object in the scene uses this model").clicked() {
                                    gone = Some(f.id);
                                }
                                let b = egui::Button::selectable(id == Some(f.id), (f.name.as_str(), egui::Atom::grow())).truncate();
                                if ui.add(b.min_size(vec2(ui.available_width(), 24.0))).on_hover_text("Work on this one").clicked() {
                                    open = Some(f.clone());
                                    ui.close();
                                }
                            });
                        });
                    }
                    if let Some(g) = gone {
                        self.kit.settle();
                        self.kit.edit("delete a forged model", |s| s.forged.retain(|f| f.id != g));
                    }
                });
            });
            if let Some(f) = open {
                a.open(&f);
            }
            if let Some((set, new)) = forge {
                self.anvil_forge(a, set, new);
            }
            self.anvil_files(ui, cache, a);
            for (back, sign, tip) in [(true, "Undo", "Ctrl+Z"), (false, "Redo", "Ctrl+Y")] {
                let any = !if back { &a.past } else { &a.future }.is_empty();
                if ui.add_enabled(any, egui::Button::new(sign)).on_hover_text(tip).clicked() {
                    a.step_to = Some(back);
                    ctx.request_repaint();
                }
            }
            if a.adding.is_some() || a.file.is_some() || a.moves_task.is_some() {
                ui.spinner();
                ctx.request_repaint_after_secs(0.1);
            }
        });
    }
    /// Gives the model to the scene.
    fn anvil_forge(&mut self, a: &mut Anvil, set: bool, new: bool) {
        if let Some((i, e)) = a.bad.iter().find(|b| a.parts.get(b.0).is_some_and(|p| !p.hidden)) {
            return self.say(format!("Not forged: part {} cannot be read. {e}", i + 1), true);
        }
        let mut f = a.now();
        let main = self.kit.main;
        if f.name.trim().is_empty() {
            f.name = format!("Forged model {}", self.kit.setup.forged.len() + 1);
            a.work.name = f.name.clone();
        }
        let name = f.name.clone();
        if new {
            a.no = a.past.iter().chain(&a.future).map(|s| s.no).max().unwrap_or(0).max(a.no) + 1;
        }
        self.kit.settle();
        let id = self.kit.edit("forge", |s| {
            f.id = if new || s.forged(f.id).is_none() { s.number() } else { f.id };
            let id = f.id;
            match s.forged.iter_mut().find(|x| x.id == id) {
                Some(x) => *x = f,
                None => s.forged.push(f),
            }
            if let Some(m) = main.filter(|_| set).and_then(|m| s.actor_mut(m)) {
                m.source = Source::Forged(id);
            }
            id
        });
        self.kit.settle();
        a.ids.insert(a.no, id);
        a.kept = Some(a.now());
        self.say(if set { format!("Forged {name} and set it") } else { format!("Forged {name}") }, false);
    }
    /// Lists of parts, and models for and from other programs.
    fn anvil_files(&mut self, ui: &mut egui::Ui, cache: &Arc<Cache>, a: &mut Anvil) {
        let ctx = ui.ctx().clone();
        ui.menu_button("File  ⏷", |ui| {
            ui.set_width(270.0);
            let mut ask = |app: &mut App, what: &str, ext: &'static str, read: fn(&str, &[u8], bool) -> Result<Loaded>, open: bool| {
                if !app.persist {
                    return app.say(format!("Would open {what}"), false); // tests must not open dialogs
                }
                let kind = what.to_string();
                a.file = Some(dialog(&ctx, move || {
                    let Some(files) = crate::sys::dialog::open_many(Some((&kind, ext))) else { return Ok(None) };
                    let mut all = vec![];
                    for p in &files {
                        let name = p.file_stem().unwrap_or_default().to_string_lossy();
                        let d = std::fs::read(p).with_context(|| p.display().to_string())?;
                        match read(&name, &d, open).with_context(|| p.display().to_string())? {
                            Loaded::Open(f) if files.len() == 1 => return Ok(Some(Loaded::Open(f))),
                            Loaded::Open(Forged { parts, .. }) | Loaded::Add(parts) => all.extend(parts),
                        }
                    }
                    Ok(Some(Loaded::Add(all)))
                }));
            };
            let list = |name: &str, d: &[u8], open: bool| {
                let f = forge::read_parts(d)?;
                Ok(if open { Loaded::Open(Forged { name: if f.name.is_empty() { name.into() } else { f.name }, ..f }) } else { Loaded::Add(f.parts) })
            };
            if ui.button("Open a list of parts...").on_hover_text("Instead of the parts that are here now").clicked() {
                ask(self, "a list of parts", PARTS, list, true);
                ui.close();
            }
            if ui.button("Add a list of parts...").clicked() {
                ask(self, "a list of parts", PARTS, list, false);
                ui.close();
            }
            if ui.button("Import from Blender (JSON)...").on_hover_text("Models made with the Blender add-on of the RuneLite plugin Creator's Kit, without their movement").clicked() {
                let mesh = |name: &str, d: &[u8], _: bool| Ok(Loaded::Add(vec![Part { name: name.into(), shape: Shape::Mesh(Arc::new(import::blender(d)?)), ..Default::default() }]));
                ask(self, "a model from Blender", "json", mesh, false);
                ui.close();
            }
            ui.separator();
            let name = if a.work.name.trim().is_empty() { "Model".into() } else { crate::export::safe_name(a.work.name.trim()) };
            if ui.add_enabled(!a.parts.is_empty(), egui::Button::new("Save this list of parts...")).clicked() {
                let f = a.now();
                self.save_file(format!("{name}.{PARTS}"), move |_| forge::save_parts(&f));
                ui.close();
            }
            ui.separator();
            let ready = a.viewer.shown.is_some() && a.build.is_none();
            let mut save = None;
            for (what, text, tip) in [(Some(Save::Glb(false)), "3D model (GLB)", "For Blender and other 3D programs"), (Some(Save::Stl), "3D print (STL)", "The shape as shown now, without colours"), (None, "3D model (OBJ)", "The shape as shown now with its colours at the corners, without textures")] {
                if ui.add_enabled(ready, egui::Button::new(text)).on_hover_text(tip).clicked() {
                    save = Some(what);
                    ui.close();
                }
            }
            match save {
                Some(Some(s)) => self.anvil_save(ui, cache, a, s),
                Some(None) => {
                    if let Some(s) = a.viewer.shown.clone() {
                        let (motion, time) = (a.viewer.motion(), a.viewer.time);
                        self.save_file(format!("{name}.obj"), move |_| import::obj(&s.scene.model, motion.map(|m| m.pose(&s.scene.model, &s.rest, time)).as_deref()));
                    }
                }
                None => {}
            }
        });
    }
    fn anvil_save(&mut self, ui: &egui::Ui, cache: &Arc<Cache>, a: &mut Anvil, what: Save) {
        let c = ui.visuals().extreme_bg_color;
        let Some(view) = &a.view else { return };
        // Like a dressed character it exists only here.
        if let Some((ext, make)) = a.viewer.save(cache, Page::Dress, 0, view, [c.r(), c.g(), c.b()], self.stage.backdrop.clone(), &self.settings, what) {
            let n = if a.work.name.trim().is_empty() { "Model".into() } else { crate::export::safe_name(a.work.name.trim()) };
            self.save_file(format!("{n}.{ext}"), make);
        }
    }

    /// The model as it will be, and its controls.
    fn anvil_view(&mut self, ui: &mut egui::Ui, cache: &Arc<Cache>, a: &mut Anvil) {
        if let Some(e) = &a.error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        if let Some((i, e)) = a.bad.first().filter(|b| b.0 < a.parts.len()) {
            let more = if a.bad.len() > 1 { format!(" and {} more", a.bad.len() - 1) } else { String::new() };
            ui.label(RichText::new(format!("Part {}{more} cannot be read: {e}", i + 1)).color(ui.visuals().warn_fg_color));
        }
        if a.viewer.shown.is_none() {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.4);
                if a.build.is_some() {
                    ui.spinner();
                } else if a.parts.is_empty() {
                    title(ui, "Nothing on the anvil yet");
                    weak(ui, "Search on the left for NPCs, items, objects, effects or models, and click one to add its parts.");
                    weak(ui, "Then move, turn and colour them, and forge one model of them for the Scene maker.");
                } else if a.bad.is_empty() {
                    weak(ui, "All parts are hidden");
                }
            });
            return;
        }
        let h = a.viewer.room(ui.available_height());
        let view = a.view.get_or_insert_with(View::new);
        let top = ui.cursor().left_top();
        let save = a.viewer.ui(ui, cache, Page::Dress, 0, view, h, &mut self.stage, &mut self.settings);
        let r = egui::Rect::from_min_size(top + vec2(8.0, 8.0), vec2(90.0, 26.0));
        if ui.put(r, egui::Button::new("Show all")).on_hover_text("Look at the whole model again. While parts are changed the camera stays where it is.").clicked() {
            (view.cam.pan, view.cam.zoom) = ([0.0; 2], 1.0);
            a.frame = None;
        }
        if let Some(s) = save {
            self.anvil_save(ui, cache, a, s);
        }
    }

    fn anvil_side(&mut self, ui: &mut egui::Ui, cache: &Arc<Cache>, a: &mut Anvil) {
        ui.horizontal(|ui| {
            let now = if a.people { "People" } else { a.from.map_or("Everything", |p| p.title()) };
            egui::ComboBox::from_id_salt("from").width(120.0).height(300.0).selected_text(now).show_ui(ui, |ui| {
                let mut pick = |ui: &mut egui::Ui, from: Option<Page>, people: bool, text: &str| {
                    if ui.selectable_label((a.from, a.people) == (from, people), text).clicked() {
                        (a.from, a.people) = (from, people);
                    }
                };
                pick(ui, None, false, "Everything");
                FROM.iter().for_each(|(p, _)| pick(ui, Some(*p), false, p.title()));
                pick(ui, None, true, "People");
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(!a.find.is_empty() || a.people, egui::Button::new("✖")).on_hover_text("Back to the parts").clicked() {
                    a.find.clear();
                    a.people = false;
                }
                let r = ui.add(egui::TextEdit::singleline(&mut a.find).hint_text(if a.people { "Outfit to add" } else { "Name or number to add" }).desired_width(ui.available_width() - 2.0));
                if std::mem::take(&mut self.focus_find) {
                    r.request_focus();
                }
            });
        });
        if !a.find.trim().is_empty() || a.people {
            return self.anvil_find(ui, cache, a);
        }
        self.anvil_list(ui, a);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (t, n) in [(Tab::Part, "Part"), (Tab::Colours, "Colours"), (Tab::Materials, "Materials"), (Tab::Group, "Group"), (Tab::Whole, "Whole model")] {
                ui.selectable_value(&mut a.tab, t, n);
            }
        });
        ui.add_space(6.0);
        let one = matches!(a.tab, Tab::Part | Tab::Colours | Tab::Materials);
        let Some(i) = a.chosen.filter(|_| one).or((!one).then_some(0)) else {
            return weak(ui, if a.parts.is_empty() { "There are no parts yet." } else { "Click a part in the list." });
        };
        match a.tab {
            Tab::Colours => self.anvil_colours(ui, a, i),
            Tab::Materials => self.anvil_materials(ui, cache, a, i),
            t => drop(egui::ScrollArea::vertical().id_salt("settings").auto_shrink([false, false]).show(ui, |ui| match t {
                Tab::Part => part_tab(ui, a, i),
                Tab::Group => group_tab(ui, a),
                _ => whole_tab(ui, cache, a),
            })),
        }
    }

    /// Everything that can be added, by name.
    fn anvil_find(&mut self, ui: &mut egui::Ui, cache: &Arc<Cache>, a: &mut Anvil) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            if a.people {
                for (woman, t) in [(false, "Man"), (true, "Woman")] {
                    ui.selectable_value(&mut self.settings.look.woman, woman, t);
                }
                weak(ui, "with body and colours of the Model viewer");
                return;
            }
            let r = ui.checkbox(&mut a.whole, "As one part");
            r.on_hover_text("Most things are made of several models. Usually each one becomes a part.");
            if a.from.is_none_or(|p| p == Page::Data(Kind::Item)) {
                ui.add_space(8.0);
                weak(ui, "Items");
                for (w, t) in [(Worn::No, "On the ground"), (Worn::Man, "Man"), (Worn::Woman, "Woman")] {
                    ui.selectable_value(&mut a.worn, w, t).on_hover_text(if w == Worn::No { "The item by itself" } else { "As this person wears it" });
                }
            }
        });
        let mut loaded = 0;
        if a.people {
            if a.clothes.is_none() && a.clothes_task.is_none() {
                let c = cache.clone();
                a.clothes_task = Some(Task::new(&ctx, move || forge::wardrobe(&c)));
            }
            loaded = a.clothes.is_some() as usize;
        } else {
            for (p, _) in FROM.iter().filter(|p| a.from.is_none_or(|f| f == p.0)) {
                self.load(*p, cache);
                loaded += self.lists.get(p).is_some_and(|l| l.rows.is_some()) as usize;
            }
        }
        let want = (a.find.trim().to_lowercase(), a.from, a.people, loaded);
        if a.applied.as_ref() != Some(&want) || a.people {
            a.hits.clear();
            if a.people {
                let fits = |n: &str| { let n = n.to_lowercase(); want.0.split_whitespace().all(|w| n.contains(w)) };
                let look = &self.settings.look;
                if want.0.is_empty() {
                    a.hits.push(Hit::Look(Box::new(look.clone()), "As in the Model viewer".into()));
                }
                if let Some(Ok(w)) = &a.clothes {
                    for (n, items) in self.settings.outfits.iter().filter(|o| fits(&o.0)) {
                        let mut l = look.clone();
                        l.worn.clear();
                        items.iter().for_each(|i| w.wear(&mut l, *i));
                        a.hits.push(Hit::Look(Box::new(l), n.clone()));
                    }
                    for p in w.presets.iter().filter(|p| !p.over && (fits(&p.name) || fits(p.group))) {
                        let mut l = look.clone();
                        w.put_on(&mut l, p);
                        a.hits.push(Hit::Look(Box::new(l), p.name.clone()));
                    }
                }
            } else {
                let q = Query::new(&want.0);
                let mut all = vec![];
                for (n, (p, _)) in FROM.iter().enumerate().filter(|(_, p)| a.from.is_none_or(|f| f == p.0)) {
                    let Some(Ok(rows)) = self.lists.get(p).and_then(|l| l.rows.as_ref()) else { continue };
                    let best = q.best(rows, if a.from.is_some() { 400 } else { 80 }).0;
                    all.extend(best.into_iter().enumerate().map(|(k, i)| {
                        let r = &rows[i as usize];
                        ((q.rank(r), k, n), Hit::Thing(*p, r.id, label_of(*p, r)))
                    }));
                }
                // The best of each kind first, then the next ones.
                all.sort_by_key(|x| x.0);
                a.hits = all.into_iter().map(|x| x.1).collect();
            }
            a.applied = Some(want);
        }
        let enter = ui.input(|i| i.key_pressed(Key::Enter));
        let mut pick = a.hits.first().filter(|_| enter).cloned();
        let waiting = if a.people { a.clothes_task.is_some() } else { FROM.iter().any(|p| self.lists.get(&p.0).is_some_and(|l| l.task.is_some())) };
        ui.horizontal(|ui| {
            weak(ui, if a.hits.is_empty() && !waiting { "Nothing found" } else { "Click something to add it. ✖ goes back to the parts." });
            if waiting {
                ui.spinner();
            }
        });
        if let (true, Some(Err(e))) = (a.people, &a.clothes) {
            ui.colored_label(ui.visuals().error_fg_color, format!("The clothes of this cache cannot be read: {e:#}"));
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("found").auto_shrink([false, false]).show_rows(ui, 44.0, a.hits.len(), |ui, range| {
            for h in &a.hits[range] {
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width() - 10.0, 44.0), Sense::click());
                let v = ui.visuals().clone();
                let (name, below) = match h {
                    Hit::Thing(p, id, n) => (n, format!("{} {id}", FROM.iter().find(|f| f.0 == *p).map_or("", |f| f.1))),
                    Hit::Look(l, n) => (n, match l.worn.len() { 0 => "Without clothes".into(), 1 => "1 piece".into(), k => format!("{k} pieces") }),
                };
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
                if resp.hovered() {
                    ui.painter().rect_filled(r, 6.0, v.widgets.hovered.weak_bg_fill);
                }
                let at = egui::Rect::from_center_size(egui::pos2(r.left() + 25.0, r.center().y), vec2(38.0, 38.0));
                match h {
                    Hit::Thing(p, id, _) => self.thumb(ui, *p, *id, at),
                    Hit::Look(l, _) => {
                        if let Some(i) = [4, 0, 3].iter().find_map(|s| l.worn.get(s)).or(l.worn.values().next()) {
                            self.thumb(ui, Page::Data(Kind::Item), *i, at);
                        }
                    }
                }
                fitting(ui, egui::pos2(r.left() + 52.0, r.center().y - 8.0), r.width() - 60.0, name, 14.0, v.text_color());
                fitting(ui, egui::pos2(r.left() + 52.0, r.center().y + 10.0), r.width() - 60.0, &below, 11.0, v.weak_text_color());
                if resp.clicked() {
                    pick = Some(h.clone());
                }
            }
        });
        ui.reset_style();
        let Some(pick) = pick.filter(|_| a.adding.is_none()) else { return };
        let (c, one, worn) = (cache.clone(), a.whole, a.worn);
        a.adding = Some(Task::new(&ctx, move || {
            let (page, id) = match pick {
                Hit::Look(l, name) => {
                    let p = Part { name, ..forge::whole(&c, &Source::Person(l))? };
                    return Ok((vec![p], vec![]));
                }
                Hit::Thing(p, id, _) => (p, id),
            };
            let source = match page {
                Page::Data(Kind::Npc) => Source::Npc(id),
                Page::Data(Kind::Object) => Source::Object(id),
                Page::Data(Kind::Effect) => Source::Effect(id),
                Page::Models => Source::Model(id),
                _ => Source::Item(id),
            };
            if let (Source::Item(i), true) = (&source, worn != Worn::No) {
                let stand = [("Stand", 808), ("Walk", 819), ("Run", 824)].map(|(n, a)| (n.to_string(), a)).to_vec();
                return Ok((forge::worn_parts(&c, *i, worn == Worn::Woman)?, stand));
            }
            let moves = if let Page::Data(k) = page { c.own_animations(k, id) } else { vec![] };
            Ok((if one { vec![forge::whole(&c, &source)?] } else { forge::parts_of(&c, &source)? }, moves))
        }));
    }

    fn anvil_list(&mut self, ui: &mut egui::Ui, a: &mut Anvil) {
        const ROW: f32 = 40.0;
        let high = (a.parts.len() as f32 * ROW).clamp(ROW * 2.0, (ui.available_height() * 0.36).max(ROW * 3.0));
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical().id_salt("parts").max_height(high).min_scrolled_height(high).auto_shrink([false, false]).show_rows(ui, ROW, a.parts.len(), |ui, range| {
                for i in range {
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width() - 10.0, ROW), Sense::click());
                    let p = &a.parts[i];
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &p.name));
                    let v = ui.visuals().clone();
                    if a.chosen == Some(i) {
                        ui.painter().rect_filled(r, 6.0, v.selection.bg_fill);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(r, 6.0, v.widgets.hovered.weak_bg_fill);
                    }
                    let at = egui::Rect::from_center_size(egui::pos2(r.left() + 23.0, r.center().y), vec2(34.0, 34.0));
                    let from = match &p.shape {
                        Shape::Model(id) | Shape::Thing(Source::Model(id)) => Some((Page::Models, *id)),
                        Shape::Thing(Source::Item(id)) => Some((Page::Data(Kind::Item), *id)),
                        Shape::Thing(Source::Npc(id)) => Some((Page::Data(Kind::Npc), *id)),
                        Shape::Thing(Source::Object(id)) => Some((Page::Data(Kind::Object), *id)),
                        Shape::Thing(Source::Effect(id)) => Some((Page::Data(Kind::Effect), *id)),
                        _ => None,
                    };
                    let what = match (&p.shape, from) {
                        (_, Some((page, id))) => {
                            self.thumb(ui, page, id, at);
                            format!("{} {id}", FROM.iter().find(|f| f.0 == page).map_or("", |f| f.1))
                        }
                        (Shape::Mesh(m), _) => {
                            ui.painter().text(at.center(), Align2::CENTER_CENTER, "3D", FontId::proportional(14.0), v.weak_text_color());
                            format!("Imported, {} triangles", m.faces.len())
                        }
                        _ => {
                            ui.painter().text(at.center(), Align2::CENTER_CENTER, "👤", FontId::proportional(20.0), v.weak_text_color());
                            "Dressed person".into()
                        }
                    };
                    let text = if p.hidden { v.weak_text_color() } else { v.text_color() };
                    let wide = r.width() - 48.0 - 40.0;
                    fitting(ui, egui::pos2(r.left() + 46.0, r.center().y - 7.5), wide, if p.name.is_empty() { &what } else { &p.name }, 14.0, text);
                    fitting(ui, egui::pos2(r.left() + 46.0, r.center().y + 9.5), wide, &format!("{what}, group {}", p.group), 11.0, v.weak_text_color());
                    let eye = egui::Rect::from_center_size(egui::pos2(r.right() - 18.0, r.center().y), vec2(28.0, 28.0));
                    let hidden = p.hidden;
                    let e = ui.interact(eye, resp.id.with("eye"), Sense::click()).on_hover_text(if hidden { "Show this part" } else { "Hide this part. Hidden parts are not forged." });
                    let c = if a.bad.iter().any(|b| b.0 == i) { v.warn_fg_color } else if hidden { v.weak_text_color().gamma_multiply(0.6) } else { text };
                    let mid = eye.center();
                    ui.painter().text(mid, Align2::CENTER_CENTER, "👁", FontId::proportional(16.0), c);
                    if hidden {
                        ui.painter().line_segment([mid + vec2(-8.0, 7.0), mid + vec2(8.0, -7.0)], Stroke::new(1.5, c));
                    }
                    if e.clicked() {
                        a.parts[i].hidden ^= true;
                    } else if resp.clicked() || resp.secondary_clicked() {
                        (a.chosen, a.group, a.row) = (Some(i), a.parts[i].group, None);
                    }
                    if let Some(b) = a.bad.iter().find(|b| b.0 == i) {
                        resp.on_hover_text(&b.1);
                    }
                }
            });
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let (n, at) = (a.parts.len(), a.chosen);
            let on = |ok: bool, t: &str, ui: &mut egui::Ui, tip: &str| ui.add_enabled(ok, egui::Button::new(t)).on_hover_text(tip).clicked();
            if on(at.is_some_and(|i| i > 0), "⬆", ui, "Move up") {
                a.parts.swap(at.unwrap(), at.unwrap() - 1);
                a.chosen = at.map(|i| i - 1);
            }
            if on(at.is_some_and(|i| i + 1 < n), "⬇", ui, "Move down") {
                a.parts.swap(at.unwrap(), at.unwrap() + 1);
                a.chosen = at.map(|i| i + 1);
            }
            if on(at.is_some(), "Duplicate", ui, "The same part once more") {
                let i = at.unwrap();
                a.parts.insert(i + 1, a.parts[i].clone());
                a.chosen = Some(i + 1);
            }
            if on(at.is_some(), "Delete", ui, "Take this part away (Delete)") {
                a.parts.remove(at.unwrap());
                a.chosen = at.map(|i| i.min(n.max(2) - 2)).filter(|_| n > 1);
            }
            if on(n > 0, "Delete all", ui, "Take all parts away") {
                a.parts.clear();
                (a.chosen, a.frame) = (None, None);
            }
            weak(ui, &match n { 1 => "1 part".into(), n => format!("{n} parts") });
        });
    }

    fn anvil_colours(&mut self, ui: &mut egui::Ui, a: &mut Anvil, i: usize) {
        let mut c = unpack(a.picker);
        let mut live = false;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            live |= strip(ui, "Hue", &mut c[0], 63, |h| pack(h, 7, 63));
            let [h, _, l] = c;
            live |= strip(ui, "Strength", &mut c[1], 7, |s| pack(h, s, l.clamp(24, 100)));
            let [h, s, _] = c;
            live |= strip(ui, "Lightness", &mut c[2], 127, |l| pack(h, s, l));
        });
        a.picker = pack(c[0], c[1], c[2]);
        ui.horizontal(|ui| {
            square(ui, a.picker, 26.0);
            live |= ui.add_sized([64.0, 24.0], DragValue::new(&mut a.picker).range(0..=u16::MAX)).on_hover_text("The exact number of this colour in the game").changed();
            if ui.button("Set all").on_hover_text("All colours of this part get this one").clicked() {
                a.paint(i);
            }
            if ui.button("Set everything").on_hover_text("The same for all parts").clicked() {
                (0..a.parts.len()).for_each(|i| a.paint(i));
            }
            ui.checkbox(&mut a.shades, "Keep shades").on_hover_text("Set all and Set everything leave each colour as light or dark as it is");
        });
        if let (Some(from), true) = (a.row, live) {
            swap(&mut a.parts[i].colours, from, a.picker);
        }
        self.anvil_copies(ui, a, i);
        let Some(f) = a.facts(i) else { return weak(ui, "The colours are being read.") };
        let changed = f.colours.iter().filter(|c| swapped(&a.parts[i].colours, c.0) != c.0).count();
        weak(ui, &format!("{} colours, {changed} changed. Click one to work on it above.", f.colours.len()));
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("colours").auto_shrink([false, false]).show_rows(ui, 30.0, f.colours.len(), |ui, range| {
            for (from, n) in &f.colours[range] {
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width() - 10.0, 30.0), Sense::click());
                let v = ui.visuals().clone();
                if a.row == Some(*from) {
                    ui.painter().rect_filled(r, 6.0, v.selection.bg_fill);
                } else if resp.hovered() {
                    ui.painter().rect_filled(r, 6.0, v.widgets.hovered.weak_bg_fill);
                }
                let list = &mut a.parts[i].colours;
                let to = swapped(list, *from);
                let mut line = ui.new_child(egui::UiBuilder::new().id_salt(from).max_rect(r.shrink2(vec2(6.0, 2.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
                let ui = &mut line;
                square(ui, *from, 22.0).on_hover_text(format!("On {n} triangles"));
                ui.add_sized([46.0, 20.0], egui::Label::new(RichText::new(from.to_string()).weak()));
                weak(ui, "➡");
                let pick = square(ui, to, 22.0).clicked() || resp.clicked();
                let mut exact = to;
                if ui.add_sized([60.0, 22.0], DragValue::new(&mut exact).range(0..=u16::MAX)).on_hover_text("The exact number of the new colour").changed() {
                    swap(list, *from, exact);
                }
                if ui.small_button("Set").on_hover_text("Give it the colour above").clicked() {
                    swap(list, *from, a.picker);
                }
                if ui.add_enabled(to != *from, egui::Button::new("Reset").small()).clicked() {
                    swap(list, *from, *from);
                }
                if pick {
                    a.row = (a.row != Some(*from)).then_some(*from);
                    a.picker = to;
                }
            }
        });
        ui.reset_style();
    }
    /// Colours and materials together, for other parts.
    fn anvil_copies(&mut self, ui: &mut egui::Ui, a: &mut Anvil, i: usize) {
        ui.horizontal(|ui| {
            let p = &mut a.parts[i];
            let any = !p.colours.is_empty() || !p.materials.is_empty();
            if ui.add_enabled(any, egui::Button::new("Copy")).on_hover_text("Copy the changed colours and materials of this part").clicked() {
                a.copied = Some((p.colours.clone(), p.materials.clone()));
            }
            if ui.add_enabled(a.copied.is_some(), egui::Button::new("Paste")).on_hover_text("Change the same colours and materials here").clicked() {
                let (c, m) = a.copied.as_ref().unwrap();
                c.iter().for_each(|x| swap(&mut p.colours, x.0, x.1));
                m.iter().for_each(|x| swap(&mut p.materials, x.0, x.1));
            }
            if ui.add_enabled(any, egui::Button::new("Clear")).on_hover_text("This part gets the colours and materials of its model back").clicked() {
                (p.colours, p.materials) = (vec![], vec![]);
            }
            let any = a.parts.iter().any(|p| !p.colours.is_empty() || !p.materials.is_empty());
            if ui.add_enabled(any, egui::Button::new("Clear everything")).on_hover_text("The same for all parts").clicked() {
                a.parts.iter_mut().for_each(|p| (p.colours, p.materials) = (vec![], vec![]));
            }
        });
    }
    fn anvil_materials(&mut self, ui: &mut egui::Ui, cache: &Arc<Cache>, a: &mut Anvil, i: usize) {
        self.anvil_copies(ui, a, i);
        let Some(f) = a.facts(i) else { return weak(ui, "The materials are being read.") };
        weak(ui, "Materials give a surface its texture. All of the game can be used by their number.");
        egui::ScrollArea::vertical().id_salt("materials").auto_shrink([false, false]).show(ui, |ui| {
            for (from, n) in &f.materials {
                let to = swapped(&a.parts[i].materials, *from);
                ui.horizontal(|ui| {
                    let mut show = |app: &mut App, ui: &mut egui::Ui, m: u16| {
                        let (r, resp) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
                        ui.painter().rect_filled(r, 6.0, ui.visuals().faint_bg_color);
                        let texture = *a.pictures.entry(m).or_insert_with(|| cache.material(m as u32).ok().filter(|_| m != PLAIN).and_then(|m| m.texture));
                        match texture {
                            Some(t) => app.thumb(ui, Page::Textures, t, r.shrink(2.0)),
                            None => drop(ui.painter().text(r.center(), Align2::CENTER_CENTER, if m == PLAIN { "none" } else { "?" }, FontId::proportional(11.0), ui.visuals().weak_text_color())),
                        }
                        resp
                    };
                    let name = |m: u16| cache.internal("material", m as u32).filter(|_| m != PLAIN).map_or(String::new(), |n| format!("{n}\n"));
                    show(self, ui, *from).on_hover_text(format!("{}On {n} triangles", name(*from)));
                    ui.add_sized([50.0, 20.0], egui::Label::new(RichText::new(if *from == PLAIN { "Plain".into() } else { from.to_string() }).weak()));
                    weak(ui, "➡");
                    let new = show(self, ui, to);
                    if to != PLAIN {
                        new.on_hover_text(name(to).trim());
                    }
                    let list = &mut a.parts[i].materials;
                    let mut exact = to;
                    let show = |v: f64, _: std::ops::RangeInclusive<usize>| if v == PLAIN as f64 { "none".into() } else { format!("{v:.0}") };
                    if ui.add_sized([64.0, 24.0], DragValue::new(&mut exact).range(0..=PLAIN).speed(0.3).custom_formatter(show)).on_hover_text("Number of the new material").changed() {
                        swap(list, *from, exact);
                    }
                    if ui.add_enabled(to != PLAIN, egui::Button::new("None").small()).on_hover_text("Only the colours, without a texture").clicked() {
                        swap(list, *from, PLAIN);
                    }
                    if ui.add_enabled(to != *from, egui::Button::new("Reset").small()).clicked() {
                        swap(list, *from, *from);
                    }
                });
            }
        });
    }
}

fn part_tab(ui: &mut egui::Ui, a: &mut Anvil, i: usize) {
    let p = &mut a.parts[i];
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut p.name).hint_text("Name of this part").desired_width(ui.available_width() - 150.0));
        weak(ui, "Group");
        if ui.add_sized([52.0, 24.0], DragValue::new(&mut p.group).range(0..=9999).speed(0.1)).changed() {
            a.group = p.group;
        }
    });
    ui.add_space(4.0);
    egui::Grid::new("place").num_columns(4).spacing([8.0, 6.0]).show(ui, |ui| {
        heads(ui);
        ui.label("Tiles");
        for v in &mut p.tiles {
            ui.add_sized(CELL, DragValue::new(v).range(-100..=100).speed(0.05));
        }
        ui.end_row();
        ui.label("Fine").on_hover_text("One is 1/128 of a tile");
        for v in &mut p.fine {
            ui.add_sized(CELL, DragValue::new(v).range(-12800..=12800));
        }
        ui.end_row();
        ui.label("Scale").on_hover_text("128 is the usual size, below nothing it is mirrored");
        let was = p.scale;
        for k in 0..3 {
            let r = ui.add_sized(CELL, DragValue::new(&mut p.scale[k]).range(-4096..=4096));
            if r.changed() && a.together {
                // Each keeps its side of the mirror.
                p.scale = std::array::from_fn(|n| if n == k { p.scale[k] } else if (was[n] < 0) == (was[k] < 0) { p.scale[k] } else { -p.scale[k] });
            }
        }
        ui.end_row();
        ui.label("");
        for k in 0..3 {
            if ui.add_sized(CELL, egui::Button::new("Mirror").selected(p.scale[k] < 0)).clicked() {
                p.scale[k] = -p.scale[k];
            }
        }
        ui.end_row();
        ui.label("Turn");
        for (k, tip) in ["Around the line from west to east: up goes to the north", "Around the upright line: north goes to the east", "Around the line from south to north: up goes to the east"].into_iter().enumerate() {
            if ui.add_sized(CELL, DragValue::new(&mut p.turn[k]).suffix("°").speed(1.0).max_decimals(1)).on_hover_text(tip).changed() {
                p.turn[k] = around(p.turn[k]);
            }
        }
        ui.end_row();
        ui.label("");
        for k in 0..3 {
            quarters(ui, |by| p.turn[k] = around(p.turn[k] + by));
        }
        ui.end_row();
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.checkbox(&mut a.together, "Scale all three together");
        ui.checkbox(&mut p.invert, "Invert faces").on_hover_text("Shows the inside of every face. Mirrored parts do not need this: their faces are turned round by themselves.");
    });
    ui.horizontal(|ui| {
        let mut on = p.rides.is_some();
        let tip = "For a hat on a creature, for example: it moves with the place it touches, not by itself. First put it where it belongs, with nothing playing.";
        if ui.checkbox(&mut on, "Attach to what it touches").on_hover_text(tip).changed() {
            p.rides = on.then_some(0);
        }
        if let Some(n) = p.rides && ui.small_button("Another spot").on_hover_text("If it moves with the wrong thing, such as hair or a cape: takes the next closest").clicked() {
            p.rides = Some((n + 1) % crate::kit::forge::SPOTS);
        }
        if let Some(n) = p.rides.filter(|n| *n > 0) {
            weak(ui, &format!("{}", n + 1));
        }
    });
    ui.add_space(4.0);
    let usual = Part::default();
    let moved = (p.tiles, p.fine, p.scale, p.turn, p.invert) != (usual.tiles, usual.fine, usual.scale, usual.turn, usual.invert);
    if ui.add_enabled(moved, egui::Button::new("Reset place and size")).clicked() {
        (p.tiles, p.fine, p.scale, p.turn, p.invert) = (usual.tiles, usual.fine, usual.scale, usual.turn, usual.invert);
    }
    ui.add_space(4.0);
    weak(ui, "A part is turned first, then scaled, then moved.");
}
/// Degrees between -180 and 180.
fn around(v: f32) -> f32 {
    if v.is_finite() { 180.0 - (180.0 - v).rem_euclid(360.0) } else { 0.0 }
}
fn quarters(ui: &mut egui::Ui, mut turn: impl FnMut(f32)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (t, by) in [("-90", -90.0), ("+90", 90.0)] {
            if ui.add_sized([47.0, 24.0], egui::Button::new(RichText::new(t).size(12.0))).clicked() {
                turn(by);
            }
        }
    });
}

/// Changes a value of all parts of a group: by the same amount, or to the same number.
fn change(parts: &mut [Part], group: u32, what: usize, axis: usize, v: f32, set: bool) {
    let to = |old: i32| if set { v as i32 } else { old.saturating_add(v as i32) };
    for p in parts.iter_mut().filter(|p| p.group == group) {
        match what {
            0 => p.tiles[axis] = to(p.tiles[axis]).clamp(-100, 100),
            1 => p.fine[axis] = to(p.fine[axis]).clamp(-12800, 12800),
            2 => p.scale[axis] = to(p.scale[axis]).clamp(-4096, 4096),
            _ => p.turn[axis] = around(if set { v } else { p.turn[axis] + v }),
        }
    }
}
fn group_tab(ui: &mut egui::Ui, a: &mut Anvil) {
    let groups: BTreeSet<u32> = a.parts.iter().map(|p| p.group).collect();
    let Some(first) = groups.first() else { return weak(ui, "There are no parts yet.") };
    if !groups.contains(&a.group) {
        a.group = *first;
    }
    ui.horizontal(|ui| {
        let label = |g: u32, n: usize| format!("Group {g}  ({n} {})", if n == 1 { "part" } else { "parts" });
        egui::ComboBox::from_id_salt("group").width(160.0).selected_text(label(a.group, a.count(a.group))).show_ui(ui, |ui| {
            for g in &groups {
                let n = a.count(*g);
                ui.selectable_value(&mut a.group, *g, label(*g, n));
            }
        });
        ui.selectable_value(&mut a.set, false, "Add to").on_hover_text("Every part of the group is changed by the same amount");
        ui.selectable_value(&mut a.set, true, "Set").on_hover_text("Every part of the group gets the same value");
    });
    ui.add_space(4.0);
    let g = a.group;
    let now = a.parts.iter().find(|p| p.group == g).cloned().unwrap_or_default();
    egui::Grid::new("group values").num_columns(4).spacing([8.0, 6.0]).show(ui, |ui| {
        heads(ui);
        for (what, name) in ["Tiles", "Fine", "Scale", "Turn"].into_iter().enumerate() {
            ui.label(name);
            for axis in 0..3 {
                let is = [now.tiles[axis] as f32, now.fine[axis] as f32, now.scale[axis] as f32, now.turn[axis]][what];
                let mut v = if a.set { is } else { a.pulled[what][axis] };
                let was = v;
                let mut d = DragValue::new(&mut v).speed(if what == 0 { 0.05 } else { 1.0 }).max_decimals(if what == 3 { 1 } else { 0 });
                if !a.set {
                    d = d.custom_formatter(|v, _| if v > 0.0 { format!("+{v}") } else { v.to_string() });
                }
                let r = ui.add_sized(CELL, if what == 3 { d.suffix("°") } else { d });
                if what < 3 {
                    v = v.round();
                }
                if v != was {
                    change(&mut a.parts, g, what, axis, if a.set { v } else { v - was }, a.set);
                    a.pulled[what][axis] = v;
                }
                // Back to nothing once it is let go.
                if !r.dragged() && !r.has_focus() && !r.changed() {
                    a.pulled[what][axis] = 0.0;
                }
            }
            ui.end_row();
        }
        ui.label("");
        for axis in 0..3 {
            quarters(ui, |by| change(&mut a.parts, g, 3, axis, by, false));
        }
        ui.end_row();
    });
    ui.add_space(6.0);
    let mine = |p: &&mut Part| p.group == g;
    ui.horizontal(|ui| {
        let show = a.parts.iter().any(|p| p.group == g && p.hidden);
        if ui.button(if show { "Show" } else { "Hide" }).clicked() {
            a.parts.iter_mut().filter(mine).for_each(|p| p.hidden = !show);
        }
        if a.set {
            for (on, t) in [(true, "Invert on"), (false, "Invert off")] {
                if ui.button(t).clicked() {
                    a.parts.iter_mut().filter(mine).for_each(|p| p.invert = on);
                }
            }
        } else if ui.button("Invert").on_hover_text("Shows the other side of the faces of each part").clicked() {
            a.parts.iter_mut().filter(mine).for_each(|p| p.invert ^= true);
        }
        if ui.button("Duplicate group").on_hover_text("All its parts once more, as a new group").clicked() {
            let new = groups.last().unwrap_or(&0).saturating_add(1);
            let more: Vec<Part> = a.parts.iter().filter(|p| p.group == g).map(|p| Part { group: new, ..p.clone() }).collect();
            (a.chosen, a.group) = (Some(a.parts.len()), new);
            a.parts.extend(more);
        }
        if ui.button("Delete group").clicked() {
            a.parts.retain(|p| p.group != g);
            a.chosen = None;
        }
    });
    ui.add_space(4.0);
    weak(ui, "Each part is turned and scaled around the middle of the tile, not around the group.");
}

fn whole_tab(ui: &mut egui::Ui, cache: &Arc<Cache>, a: &mut Anvil) {
    let w = &mut a.work;
    ui.horizontal(|ui| {
        ui.label("Scale");
        let mut k = w.scale * 100.0;
        if ui.add_sized(CELL, DragValue::new(&mut k).range(1.0..=2000.0).suffix(" %").max_decimals(1)).changed() {
            w.scale = k / 100.0;
        }
        if ui.add_enabled(w.scale != 1.0, egui::Button::new("Reset")).clicked() {
            w.scale = 1.0;
        }
    });
    ui.checkbox(&mut w.priority, "Later parts above earlier ones").on_hover_text("Lifts each part of the list a little above the ones before it, against flicker where they touch");
    ui.add_space(8.0);
    title(ui, "Light");
    ui.horizontal(|ui| {
        let now = match w.light {
            None => "Of the place",
            Some(l) => LIGHTS.iter().find(|x| x.1 == l).map_or("Own", |x| x.0),
        };
        ui.label("Preset");
        egui::ComboBox::from_id_salt("light").width(140.0).selected_text(now).show_ui(ui, |ui| {
            let tips = ["Bright from all sides", "Objects and items", "People and NPCs", "Effects and spells", "Soft, from everywhere"];
            ui.selectable_value(&mut w.light, None, "Of the place").on_hover_text("Sun and sky of the scene");
            for ((n, l), tip) in LIGHTS.iter().zip(tips) {
                ui.selectable_value(&mut w.light, Some(*l), *n).on_hover_text(tip);
            }
        });
    });
    if let Some(l) = &mut w.light {
        egui::Grid::new("light").num_columns(4).spacing([8.0, 6.0]).show(ui, |ui| {
            ui.label("Strength");
            ui.add_sized(CELL, DragValue::new(&mut l.ambient).range(0.0..=2.0).speed(0.01).max_decimals(2).prefix("Shade ")).on_hover_text("How bright it is where no sun falls. 1 is as usual");
            ui.add_sized(CELL, DragValue::new(&mut l.sun).range(0.0..=2.0).speed(0.01).max_decimals(2).prefix("Sun ")).on_hover_text("1 is as usual");
            ui.end_row();
            heads(ui);
            ui.label("Sun from");
            for v in &mut l.from {
                ui.add_sized(CELL, DragValue::new(v).range(-1000.0..=1000.0).max_decimals(0));
            }
            ui.end_row();
        });
    }
    ui.label(RichText::new("The picture here always has the same light. This one shows in the Scene maker.").color(accent(ui)));
    ui.add_space(8.0);
    title(ui, "Movement");
    weak(ui, "Animations to try are in the menu below the model. Any number can be typed there. They work for one creature: limbs of several with the same bones pull at each other.");
    let models: BTreeSet<u32> = a.parts.iter().filter_map(|p| if let Shape::Model(i) = p.shape { Some(i) } else { None }).take(12).collect();
    let r = ui.add_enabled(!models.is_empty() && a.moves_task.is_none(), egui::Button::new("Find animations for these parts"));
    if r.on_hover_text("Looks for NPCs, objects and effects that use the same models. Takes a few seconds.").clicked() {
        let c = cache.clone();
        a.moves_task = Some(Task::new(ui.ctx(), move || {
            let mut all = vec![];
            for m in models {
                join(&mut all, c.animations_of_model(m)?);
            }
            Ok(all)
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::Settings;
    use crate::kit::{Actor, Raw};
    use eframe::egui::{Event, PointerButton, Pos2, pos2};
    use crate::sys::Instant;
use std::time::Duration;

    fn part(name: &str) -> Part {
        Part { name: name.into(), ..Default::default() }
    }
    #[test]
    fn groups_and_names_of_new_parts() {
        let mut a = Anvil::default();
        a.add(vec![part("Zamorak 1"), part("Zamorak 2")]);
        a.add(vec![]);
        a.add(vec![part("Hat")]);
        a.add(vec![Part { group: 4, ..part("a") }, Part { group: 6, ..part("b") }]);
        assert_eq!(a.parts.iter().map(|p| p.group).collect::<Vec<_>>(), [1, 1, 2, 3, 5]);
        assert_eq!((a.work.name.as_str(), a.chosen, a.past.len()), ("Zamorak", Some(3), 3));
        a.undo(true);
        a.undo(true);
        assert_eq!((a.parts.len(), a.future.len()), (2, 2));
        a.undo(false);
        assert_eq!(a.parts[2].name, "Hat");
        a.undo(true);
        a.undo(true);
        assert!(a.parts.is_empty() && a.chosen.is_none() && a.past.is_empty());
    }
    #[test]
    fn values_of_groups() {
        let mut p = vec![Part { tiles: [1; 3], turn: [0.0, 170.0, 0.0], ..part("") }, Part { tiles: [5; 3], ..part("") }, Part { group: 2, ..part("") }];
        change(&mut p, 1, 0, 1, 2.0, false);
        change(&mut p, 1, 3, 1, 90.0, false);
        assert_eq!((p[0].tiles, p[1].tiles, p[2].tiles), ([1, 3, 1], [5, 7, 5], [0; 3]));
        assert_eq!((p[0].turn[1], p[1].turn[1], p[2].turn[1]), (-100.0, 90.0, 0.0));
        change(&mut p, 1, 2, 0, -64.0, true);
        assert_eq!(p.iter().map(|p| p.scale[0]).collect::<Vec<_>>(), [-64, -64, 128]);
        assert_eq!([180.0, -180.0, 270.0, 540.0, f32::NAN].map(around), [180.0, 180.0, -90.0, 180.0, 0.0]);
    }
    #[test]
    fn swaps() {
        let mut l = vec![(1, 2)];
        swap(&mut l, 1, 3);
        swap(&mut l, 5, 6);
        assert_eq!((swapped(&l, 1), swapped(&l, 5), swapped(&l, 9), l.len()), (3, 6, 9, 2));
        swap(&mut l, 1, 1);
        assert_eq!(l, [(5, 6)]);
    }
    #[test]
    fn what_needs_another_picture() {
        let mesh = |x: f32| Shape::Mesh(Arc::new(Raw { verts: vec![[x; 3]], ..Default::default() }));
        let a = Forged { parts: vec![Part { shape: mesh(1.0), ..part("a") }], ..Default::default() };
        let named = Forged { name: "x".into(), light: Some(LIGHTS[1].1), parts: vec![Part { name: "b".into(), group: 3, ..a.parts[0].clone() }], ..a.clone() };
        assert!(same(&a, &a.clone()) && !same(&a, &named) && same(&seen(&a), &seen(&named)));
        let other = Forged { parts: vec![Part { shape: mesh(2.0), ..part("a") }], ..a.clone() };
        assert!(!same(&seen(&a), &seen(&other)) && !same(&seen(&a), &seen(&Forged { scale: 2.0, ..a.clone() })));
    }

    struct Hand {
        ctx: egui::Context,
        app: App,
        begin: Instant,
    }
    impl Hand {
        /// Draws once, and tells where a text is.
        fn look(&mut self, text: &str, events: Vec<Event>) -> Vec<Pos2> {
            fn find(s: &egui::Shape, clip: egui::Rect, text: &str, at: &mut Vec<Pos2>) {
                match s {
                    egui::Shape::Vec(v) => v.iter().for_each(|s| find(s, clip, text, at)),
                    egui::Shape::Text(t) if t.galley.text() == text => at.extend(Some(t.visual_bounding_rect().center()).filter(|p| clip.contains(*p))),
                    _ => {}
                }
            }
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))), time: Some(self.begin.elapsed().as_secs_f64()), events, ..Default::default() };
            let app = &mut self.app;
            let mut out = self.ctx.run_ui(input, |ui| app.frame(ui));
            out.textures_delta.clear();
            let mut at = vec![];
            out.shapes.iter().for_each(|s| find(&s.shape, s.clip_rect, text, &mut at));
            at
        }
        fn settle(&mut self) {
            let (t, mut calm) = (Instant::now(), 0);
            while calm < 4 {
                self.look("", vec![]);
                calm = if self.app.busy() { 0 } else { calm + 1 };
                assert!(t.elapsed() < Duration::from_secs(60), "keeps loading");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        fn press(&mut self, pos: Pos2) {
            let e = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            [Event::PointerMoved(pos), e(true), e(false)].into_iter().for_each(|e| drop(self.look("", vec![e])));
            self.settle();
        }
        fn drag(&mut self, from: Pos2, by: f32) {
            let e = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            self.look("", vec![Event::PointerMoved(from)]);
            self.look("", vec![e(from, true)]);
            for i in 1..=10 {
                self.look("", vec![Event::PointerMoved(from + vec2(by * i as f32 / 10.0, 0.0))]);
            }
            self.look("", vec![e(from + vec2(by, 0.0), false)]);
            self.settle();
        }
        fn the(&mut self, text: &str) -> Pos2 {
            let at = self.look(text, vec![]);
            assert!(!at.is_empty(), "no \"{text}\" to be seen");
            at[0]
        }
        fn click(&mut self, text: &str) {
            let at = self.the(text);
            self.press(at);
        }
        fn key(&mut self, key: Key, modifiers: Modifiers) {
            for pressed in [true, false] {
                self.look("", vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }]);
            }
            self.settle();
        }
        fn find(&mut self, text: &str) {
            let at = self.the("Name or number to add");
            self.press(at);
            self.look("", vec![Event::Text(text.into())]);
            self.settle();
        }
        fn anvil(&mut self) -> &mut Anvil {
            &mut self.app.kit.anvil
        }
        fn triangles(&mut self) -> usize {
            self.anvil().viewer.shown.as_ref().map_or(0, |s| s.scene.model.triangles())
        }
    }
    /// RSCT_CACHE=folder cargo test --lib -- --ignored anvil::tests::by_hand
    #[test]
    #[ignore]
    fn by_hand() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        h.app.go(Page::Anvil, None);
        h.settle();
        // An NPC in pieces, and a hat worn by a man.
        h.find("hans");
        h.click("Hans");
        let hans = h.anvil().parts.len();
        assert!(hans > 0 && h.anvil().work.name == "Hans");
        h.anvil().find = "blue partyhat".into();
        h.settle();
        let at = h.look("Man", vec![]);
        h.press(at[0]);
        h.click("Blue partyhat");
        h.click("✖");
        assert_eq!((h.anvil().parts.len(), h.anvil().parts[hans].group, h.anvil().past.len()), (hans + 1, 2, 2));
        assert_eq!(h.anvil().chosen, Some(hans));
        let all = h.triangles();
        assert!(all > 100);
        // Pulling at a value is one step, and the camera stays.
        let frame = h.anvil().frame;
        let fine = h.the("Fine");
        let (east, up) = (h.the("East"), h.the("Up"));
        h.drag(pos2(up.x, fine.y), 40.0);
        let moved = h.anvil().parts[hans].fine;
        assert!(moved[1] > 4 && moved[0] == 0, "{moved:?}");
        assert_eq!((h.anvil().past.len(), h.anvil().frame), (3, frame));
        let mirror = h.the("Mirror");
        h.press(pos2(east.x, mirror.y));
        assert_eq!(h.anvil().parts[hans].scale, [-128, 128, 128]);
        h.click("+90");
        assert_eq!((h.anvil().parts[hans].turn, h.anvil().past.len()), ([90.0, 0.0, 0.0], 5));
        // Colours: all blue, then back.
        h.click("Colours");
        h.anvil().picker = pack(43, 7, 60);
        h.click("Set all");
        let blue = h.anvil().parts[hans].colours.clone();
        assert!(!blue.is_empty() && blue.iter().all(|c| c.1 >> 10 == 43));
        assert!(h.anvil().viewer.shown.as_ref().unwrap().scene.model.verts.iter().any(|v| v.hsl == blue[0].1));
        h.click("Copy");
        h.click("Clear");
        assert!(h.anvil().parts[hans].colours.is_empty());
        h.click("Paste");
        assert_eq!(h.anvil().parts[hans].colours.len(), blue.len());
        let steps = h.anvil().past.len();
        assert_eq!(steps, 8);
        // Groups.
        h.click("Group");
        let tiles = h.the("Tiles");
        h.drag(pos2(up.x, tiles.y), 60.0);
        assert!(h.anvil().parts[hans].tiles[1] > 0 && h.anvil().parts[0].tiles == [0; 3]);
        h.click("Hide");
        assert!(h.anvil().parts[hans].hidden && h.triangles() < all);
        h.click("Show");
        assert_eq!(h.triangles(), all);
        // Into the scene, without and with an object that gets it.
        h.click("Forge");
        let f = h.app.kit.setup.forged.clone();
        assert_eq!((f.len(), f[0].name.as_str(), f[0].parts.len()), (1, "Hans", hans + 1));
        h.app.kit.edit("add", |s| s.actors.push(Actor { id: 77, name: "Bob".into(), ..Default::default() }));
        h.app.kit.picked.insert(77);
        h.app.kit.main = Some(77);
        h.key(Key::Z, Modifiers::COMMAND);
        h.key(Key::Z, Modifiers::COMMAND);
        h.key(Key::Z, Modifiers::COMMAND);
        assert_eq!(h.anvil().parts[hans].tiles, [0; 3]);
        h.click("Forge and set");
        let s = &h.app.kit.setup;
        assert_eq!((s.forged.len(), &s.forged[0].parts[hans].tiles, &s.actors[0].source), (1, &[0; 3], &Source::Forged(f[0].id)), "the same model is changed");
        let steps = h.anvil().past.len();
        while h.anvil().past.len() > 1 {
            h.key(Key::Z, Modifiers::COMMAND);
        }
        assert_eq!(h.anvil().parts.len(), hans);
        for _ in 1..steps {
            h.key(Key::Y, Modifiers::COMMAND);
        }
        assert_eq!((h.anvil().parts.len(), h.anvil().parts[hans].colours.len()), (hans + 1, blue.len()));
        // The buttons go the same way, one step for each click, and nothing is added to it.
        let mut was = vec![];
        while !h.anvil().past.is_empty() {
            was.push(h.anvil().now().parts);
            let n = (h.anvil().past.len(), h.anvil().future.len());
            h.click("Undo");
            assert_eq!((h.anvil().past.len() + 1, h.anvil().future.len()), (n.0, n.1 + 1));
        }
        assert!(was.len() > 5);
        while let Some(p) = was.pop() {
            h.click("Redo");
            assert!(h.anvil().now().parts == p);
        }
        // Something new, and the old one again.
        h.click("Forged models  ⏷");
        h.click("Begin something new");
        assert!(h.anvil().parts.is_empty() && h.triangles() == 0);
        h.click("Forged models  ⏷");
        let at = h.the("Hans");
        h.press(at);
        assert_eq!((h.anvil().now().id, h.triangles()), (f[0].id, all));
        // What makes files works, without a dialog here.
        h.click("File  ⏷");
        h.click("3D model (OBJ)");
        assert_eq!(h.app.message.as_ref().unwrap().0, "Would save Hans.obj");
        h.click("File  ⏷");
        h.click("3D model (GLB)");
        assert_eq!(h.app.message.as_ref().unwrap().0, "Would save Hans.glb");
        h.click("File  ⏷");
        h.click("Import from Blender (JSON)...");
        assert!(h.app.message.as_ref().unwrap().0.starts_with("Would open"));
        let c = h.app.cache.clone().unwrap();
        let a = &h.app.kit.anvil;
        let (_, make) = a.viewer.save(&c, Page::Dress, 0, a.view.as_ref().unwrap(), [0; 3], h.app.stage.backdrop.clone(), &h.app.settings, Save::Glb(false)).unwrap();
        assert!(make(&Default::default()).unwrap().starts_with(b"glTF"));
        // A model that is not there spoils nothing, but is not forged.
        let shape = Shape::Model(99_999_999);
        h.anvil().add(vec![Part { shape, ..part("gone") }]);
        h.settle();
        assert_eq!((h.triangles(), h.anvil().bad.len()), (all, 1));
        h.click("Forge");
        assert!(h.app.message.as_ref().unwrap().0.starts_with("Not forged") && h.app.kit.setup.forged[0].parts.len() == hans + 1);
        h.key(Key::Delete, Modifiers::NONE);
        assert_eq!((h.anvil().parts.len(), h.anvil().bad.len()), (hans + 1, 0));
        for t in ["Materials", "Whole model", "Part"] {
            h.click(t);
        }
        // A dressed person is one part.
        h.click("Everything");
        h.click("People");
        let name = h.anvil().clothes.as_ref().unwrap().as_ref().unwrap().presets[0].name.clone();
        h.click(&name);
        assert!(matches!(&h.anvil().parts[hans + 1].shape, Shape::Thing(s) if matches!(s, Source::Person(_))));
        assert!(h.triangles() > all && h.anvil().bad.is_empty());
    }
}
