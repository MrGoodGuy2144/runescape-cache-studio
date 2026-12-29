//! The list of actors and folders, and what the chosen actor is like without its keyframes.
use super::Kit;
use super::keys::{self, Finder, Of};
use crate::cache::{Cache, Kind};
use crate::gui::{ACCENT, App, Page, accent};
use crate::kit::{Act, Actor, Folder, Setup, Source, Track};
use eframe::egui::{self, Align2, Color32, FontId, Key, Modifiers, Rect, RichText, Sense, pos2, vec2};
use std::collections::{BTreeSet, HashMap};

/// Height of a line, and how much further in things in a folder begin.
const HIGH: f32 = 24.0;
const STEP: f32 = 14.0;
/// Colours to tell actors apart.
const COLOURS: [[u8; 3]; 8] = [[222, 72, 72], [232, 140, 48], [226, 200, 60], [92, 184, 92], [64, 178, 190], [84, 134, 226], [162, 106, 220], [226, 110, 170]];

#[derive(Default)]
pub struct Objects {
    find: String,
    /// Which search is open.
    open: Option<Slot>,
    pub(super) finder: Finder,
    rename: Option<(u32, String, bool)>,
    /// Clicked last, from where Shift goes on.
    last: Option<u32>,
    /// Where the list was, to know who is meant by keys.
    pub(super) rect: Option<Rect>,
    names: HashMap<(&'static str, u32), String>,
    /// Flies to this one: the picture does it.
    pub(super) visit: Option<u32>,
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Slot {
    Add,
    Source,
    Animation,
}
/// A line of the list.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Line {
    Folder(u32, usize),
    Actor(u32, usize),
}
/// Dragged in the list: a folder, or all that are picked.
#[derive(Clone, Copy)]
struct Load(Option<u32>);
#[derive(Clone, Copy, PartialEq, Debug)]
enum Goal {
    Into(Option<u32>),
    /// Next to an actor, in its folder.
    Beside(u32, bool),
}
/// Something done after the list is drawn.
enum Do {
    All,
    Inside(u32),
    Fold(u32),
    Name(u32, String),
    Hide(Line, bool),
    Colour(Line, Option<[u8; 3]>),
    Duplicate,
    Delete,
    NoFolder(u32),
    /// With all in it.
    Whole(u32),
    Anvil(u32),
    Forge(u32),
}

/// Kind, page and number of a thing of the game, for its name and its small picture.
pub(super) fn page_of(s: &Source) -> Option<(&'static str, Page, u32)> {
    Some(match s {
        Source::Item(i) => ("item", Page::Data(Kind::Item), *i),
        Source::Npc(i) => ("npc", Page::Data(Kind::Npc), *i),
        Source::Object(i) => ("object", Page::Data(Kind::Object), *i),
        Source::Effect(i) => ("effect", Page::Data(Kind::Effect), *i),
        Source::Model(i) => ("model", Page::Models, *i),
        Source::Person(_) | Source::Forged(_) => return None,
    })
}
/// All folders below this one, with itself.
fn below(s: &Setup, id: u32) -> BTreeSet<u32> {
    let mut all = BTreeSet::from([id]);
    while let Some(f) = s.folders.iter().find(|f| !all.contains(&f.id) && f.parent.is_some_and(|p| all.contains(&p))) {
        all.insert(f.id);
    }
    all
}
fn inside(s: &Setup, id: u32) -> Vec<u32> {
    let all = below(s, id);
    s.actors.iter().filter(|a| a.folder.is_some_and(|f| all.contains(&f))).map(|a| a.id).collect()
}
/// The lines from top to bottom: in each folder first the folders, then the actors.
fn lines(s: &Setup, find: &str) -> Vec<Line> {
    let find = find.trim().to_lowercase();
    if !find.is_empty() {
        return s.actors.iter().filter(|a| keys::name(a).to_lowercase().contains(&find)).map(|a| Line::Actor(a.id, 0)).collect();
    }
    fn go(s: &Setup, parent: Option<u32>, deep: usize, out: &mut Vec<Line>) {
        // Not deeper than anybody needs, whatever is in the file.
        for f in s.folders.iter().filter(|f| f.parent == parent && deep < 20) {
            out.push(Line::Folder(f.id, deep));
            if !f.closed {
                go(s, Some(f.id), deep + 1, out);
            }
        }
        out.extend(s.actors.iter().filter(|a| a.folder == parent).map(|a| Line::Actor(a.id, deep)));
    }
    let mut out = vec![];
    go(s, None, 0, &mut out);
    // What is in a folder that is gone.
    let lost = |f: &Option<u32>| f.is_some_and(|f| s.folders.iter().all(|x| x.id != f));
    out.extend(s.folders.iter().filter(|f| lost(&f.parent)).map(|f| Line::Folder(f.id, 0)));
    out.extend(s.actors.iter().filter(|a| lost(&a.folder)).map(|a| Line::Actor(a.id, 0)));
    out
}

impl Kit {
    /// A click on an actor. `add` puts it to the others, or takes it away again.
    pub fn pick(&mut self, id: Option<u32>, add: bool) {
        self.keys.clear();
        if !add {
            self.picked.clear();
        }
        let Some(id) = id else {
            self.main = self.main.filter(|_| add);
            return;
        };
        if add && self.picked.remove(&id) {
            self.main = self.main.filter(|m| *m != id).or(self.picked.last().copied());
        } else {
            self.picked.insert(id);
            self.main = Some(id);
        }
    }
    /// A new actor, which is the chosen one then.
    pub(super) fn add_actor(&mut self, a: Actor) -> u32 {
        self.settle();
        let folder = self.main.and_then(|m| self.setup.actor(m)).and_then(|a| a.folder);
        let id = self.edit("add actor", |s| {
            let id = s.number();
            s.actors.push(Actor { id, folder, ..a });
            id
        });
        self.settle();
        self.pick(Some(id), false);
        id
    }
    pub(super) fn delete_actors(&mut self) {
        let gone = std::mem::take(&mut self.picked);
        self.delete(gone, BTreeSet::new());
    }
    /// A folder with the folders and actors in it.
    fn delete_whole(&mut self, id: u32) {
        self.delete(inside(&self.setup, id).into_iter().collect(), below(&self.setup, id));
    }
    fn delete(&mut self, gone: BTreeSet<u32>, folders: BTreeSet<u32>) {
        self.settle();
        self.edit("delete actors", |s| {
            s.folders.retain(|f| !folders.contains(&f.id));
            s.actors.retain(|a| !gone.contains(&a.id));
            // A camera that followed one of them stays at the angle it had.
            for k in &mut s.camera {
                if let Act::Camera(c) = &mut k.act {
                    c.follow = c.follow.filter(|f| !gone.contains(&f.actor));
                }
            }
        });
        self.settle();
        self.main = None;
    }
    /// Copies of the picked ones, a tile to the east, with all their keyframes.
    pub(super) fn duplicate(&mut self) {
        let (old, main) = (self.picked.clone(), self.main);
        if old.is_empty() {
            return;
        }
        self.settle();
        let new = self.edit("duplicate", |s| {
            let list: Vec<Actor> = s.actors.iter().filter(|a| old.contains(&a.id)).cloned().collect();
            let mut new = vec![];
            for a in list {
                let mut b = a.clone();
                b.id = s.number();
                b.at[0] += 1.0;
                for k in b.tracks.get_mut(&Track::Move).into_iter().flatten() {
                    if let Act::Move(w) = &mut k.act {
                        w.path.iter_mut().for_each(|p| p[0] += 1);
                    }
                }
                new.push((a.id, b.id));
                let at = s.actors.iter().rposition(|x| x.id == a.id).map_or(s.actors.len(), |i| i + 1);
                s.actors.insert(at, b);
            }
            new
        });
        self.settle();
        self.keys.clear();
        self.picked = new.iter().map(|n| n.1).collect();
        self.main = new.iter().find(|n| Some(n.0) == main).or(new.last()).map(|n| n.1);
    }
    fn add_folder(&mut self) -> u32 {
        self.settle();
        let picked = self.picked.clone();
        let id = self.edit("folder", |s| {
            let id = s.number();
            // Beside what goes into it.
            let parent = s.actors.iter().find(|a| picked.contains(&a.id)).and_then(|a| a.folder);
            s.folders.push(Folder { id, name: "Folder".into(), parent, ..Default::default() });
            s.actors.iter_mut().filter(|a| picked.contains(&a.id)).for_each(|a| a.folder = Some(id));
            id
        });
        self.settle();
        id
    }
    /// Without what is in it: that goes one folder up.
    fn delete_folder(&mut self, id: u32) {
        self.settle();
        self.edit("folder", |s| {
            let up = s.folders.iter().find(|f| f.id == id).and_then(|f| f.parent);
            s.folders.retain(|f| f.id != id);
            s.folders.iter_mut().filter(|f| f.parent == Some(id)).for_each(|f| f.parent = up);
            s.actors.iter_mut().filter(|a| a.folder == Some(id)).for_each(|a| a.folder = up);
        });
        self.settle();
    }
    /// Puts the picked actors, or a folder, somewhere else in the list.
    fn arrange(&mut self, folder: Option<u32>, to: Goal) {
        self.settle();
        let picked = self.picked.clone();
        self.edit("arrange", |s| {
            let into = match to {
                Goal::Into(f) => f,
                Goal::Beside(a, _) => s.actor(a).and_then(|a| a.folder),
            };
            if let Some(f) = folder {
                // Not into itself.
                if into.is_none_or(|i| !below(s, f).contains(&i)) && let Some(i) = s.folders.iter().position(|x| x.id == f) {
                    let mut x = s.folders.remove(i);
                    x.parent = into;
                    s.folders.push(x);
                }
                return;
            }
            if matches!(to, Goal::Beside(a, _) if picked.contains(&a)) {
                return;
            }
            let (mut go, mut stay): (Vec<Actor>, Vec<Actor>) = std::mem::take(&mut s.actors).into_iter().partition(|a| picked.contains(&a.id));
            go.iter_mut().for_each(|a| a.folder = into);
            let at = match to {
                Goal::Into(_) => stay.len(),
                Goal::Beside(a, after) => stay.iter().position(|x| x.id == a).map_or(stay.len(), |i| i + after as usize),
            };
            stay.splice(at..at, go);
            s.actors = stay;
        });
        self.settle();
    }
}

/// A line with a name in front of it.
fn line<R>(ui: &mut egui::Ui, name: &str, tip: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let (r, resp) = ui.allocate_exact_size(vec2(62.0, 24.0), Sense::hover());
        ui.painter().text(r.left_center(), Align2::LEFT_CENTER, name, FontId::proportional(13.0), ui.visuals().weak_text_color());
        resp.on_hover_text(tip);
        add(ui)
    }).inner
}
fn short(s: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(s).size(13.0))
}

impl Objects {
    /// What it is called in the game.
    pub(super) fn name(&mut self, c: Option<&Cache>, s: &Setup, source: &Source) -> String {
        if let Some((kind, page, id)) = page_of(source) {
            return self.names.entry((kind, id)).or_insert_with(|| c.and_then(|c| c.name_of(kind, id as i64)).filter(|n| !n.is_empty()).unwrap_or_else(|| page.nameless(id))).clone();
        }
        match source {
            Source::Forged(f) => s.forged(*f).map(|f| f.name.clone()).filter(|n| !n.is_empty()).unwrap_or(format!("Forged model {f}")),
            Source::Person(l) if l.woman => "Dressed woman".into(),
            _ => "Dressed man".into(),
        }
    }
    /// The search next to its button while it is open.
    fn search(&mut self, app: &mut App, button: &egui::Response, slot: Slot, kinds: &[Of]) -> Option<keys::Found> {
        if button.clicked() {
            self.open = if self.open == Some(slot) { None } else { Some(slot) };
            self.finder.focus = self.open.is_some();
            return None;
        }
        if self.open != Some(slot) {
            return None;
        }
        let (mut stay, mut found) = (true, None);
        egui::Popup::from_response(button).align(egui::RectAlign::RIGHT_START).open_bool(&mut stay).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(330.0);
            found = self.finder.ui(ui, app, kinds, 320.0);
        });
        if !stay {
            self.open = None;
        }
        found
    }
}

impl App {
    /// The list with its own panel at the left.
    pub(super) fn objects_panel(&mut self, ui: &mut egui::Ui) {
        let mut o = std::mem::take(&mut self.kit.objects);
        let most = (ui.available_width() - 330.0).clamp(231.0, 460.0);
        let frame = egui::Frame::new().inner_margin(egui::Margin { right: 8, ..Default::default() });
        let r = egui::Panel::left("actors").resizable(true).default_size(268.0).size_range(230.0..=most).frame(frame).show(ui, |ui| {
            if self.kit.main.is_some() {
                let high = ui.available_height();
                let frame = egui::Frame::new().inner_margin(egui::Margin { top: 6, ..Default::default() });
                egui::Panel::bottom("actor").resizable(true).default_size((high * 0.52).min(262.0)).size_range(80.0..=(high - 110.0).max(81.0)).frame(frame).show(ui, |ui| {
                    egui::ScrollArea::vertical().id_salt("actor").auto_shrink([false, false]).show(ui, |ui| self.actor_settings(ui, &mut o));
                });
            }
            egui::CentralPanel::no_frame().show(ui, |ui| self.actor_list(ui, &mut o));
        });
        o.rect = Some(r.response.rect);
        // Something may have been asked for meanwhile.
        o.visit = o.visit.or(self.kit.objects.visit);
        self.kit.objects = o;
    }

    fn actor_list(&mut self, ui: &mut egui::Ui, o: &mut Objects) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            let b = ui.add(egui::Button::selectable(o.open == Some(Slot::Add), RichText::new("+ Add").color(accent(ui)))).on_hover_text("Puts something of the game, a dressed character or a forged model into the scene");
            // Stays open, so that several can be added.
            if let Some(f) = o.search(self, &b, Slot::Add, &Of::SOURCES) && let Some(s) = f.source {
                self.add_to_scene(s, f.name);
            }
            if ui.add(short("Folder")).on_hover_text("A new folder. What is chosen goes into it").clicked() {
                let id = self.kit.add_folder();
                o.rename = Some((id, "Folder".into(), true));
            }
            ui.add(egui::TextEdit::singleline(&mut o.find).hint_text("Find").desired_width(ui.available_width() - 8.0));
        });
        ui.add_space(3.0);
        let list = lines(&self.kit.setup, &o.find);
        let all = ui.available_rect_before_wrap();
        // Also where there is nothing: drops there go to the end, and clicks choose nobody.
        let back = ui.interact(all, ui.scope_id().with("back"), Sense::click());
        let mut goal: Option<(Load, Goal)> = None;
        let mut todo: Vec<Do> = vec![];
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("list").auto_shrink([false, false]).show_rows(ui, HIGH, list.len(), |ui, range| {
            for l in &list[range] {
                self.actor_line(ui, o, *l, &list, &mut goal, &mut todo);
            }
        });
        let weak = ui.visuals().weak_text_color();
        if self.kit.setup.actors.is_empty() && self.kit.setup.folders.is_empty() {
            let text = "Nobody is here yet. Add something, or right-click something in the picture.";
            let g = ui.painter().layout(text.into(), FontId::proportional(13.0), weak, all.width() - 20.0);
            ui.painter().galley(all.left_top() + vec2(8.0, 10.0), g, weak);
        } else if list.is_empty() {
            ui.painter().text(all.left_top() + vec2(8.0, 10.0), Align2::LEFT_TOP, "Nobody has this name", FontId::proportional(13.0), weak);
        }
        if goal.is_none() && let Some(p) = back.dnd_release_payload::<Load>() {
            goal = Some((*p, Goal::Into(None)));
        }
        if back.clicked() {
            self.kit.pick(None, false);
        }
        back.context_menu(|ui| {
            if ui.button("Choose all (Ctrl+A)").clicked() {
                todo.push(Do::All);
            }
        });
        if let Some((l, to)) = goal {
            self.kit.arrange(l.0, to);
        }
        for d in todo {
            self.carry_out(o, d);
        }
    }

    fn actor_line(&mut self, ui: &mut egui::Ui, o: &mut Objects, l: Line, list: &[Line], goal: &mut Option<(Load, Goal)>, todo: &mut Vec<Do>) {
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width() - 8.0, HIGH), Sense::click_and_drag());
        let v = ui.visuals().clone();
        let s = &self.kit.setup;
        let (id, deep, name, colour, hidden, folder, source) = match l {
            Line::Folder(id, d) => {
                let Some(f) = s.folders.iter().find(|f| f.id == id) else { return };
                let all = inside(s, id);
                let hidden = !all.is_empty() && all.iter().all(|a| s.actor(*a).is_some_and(|a| a.hidden));
                (id, d, f.name.clone(), f.colour, hidden, Some((f.closed, all.len())), None)
            }
            Line::Actor(id, d) => {
                let Some(a) = s.actor(id) else { return };
                (id, d, keys::name(a), a.colour, a.hidden, None, Some(a.source.clone()))
            }
        };
        let forged = if let Some(Source::Forged(f)) = &source { Some(*f) } else { None };
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        let on = folder.is_none() && self.kit.picked.contains(&id);
        let paint = ui.painter().clone();
        if on {
            paint.rect_filled(r, 5.0, v.selection.bg_fill);
        } else if resp.hovered() {
            paint.rect_filled(r, 5.0, v.widgets.hovered.weak_bg_fill);
        }
        if self.kit.main == Some(id) && self.kit.picked.len() > 1 {
            paint.rect_filled(Rect::from_min_size(r.min + vec2(0.0, 3.0), vec2(3.0, HIGH - 6.0)), 1.5, accent(ui));
        }
        let ink = if hidden { v.weak_text_color() } else if on { v.selection.stroke.color } else { v.text_color() };
        let mut x = r.left() + 5.0 + deep as f32 * STEP;
        let mut arrow = false;
        if let Some((closed, _)) = folder {
            let a = Rect::from_center_size(pos2(x + 6.0, r.center().y), vec2(16.0, HIGH));
            let c = a.center();
            let p = if closed { [vec2(-2.5, -4.0), vec2(-2.5, 4.0), vec2(3.0, 0.0)] } else { [vec2(-4.0, -2.5), vec2(4.0, -2.5), vec2(0.0, 3.0)] };
            paint.add(egui::Shape::convex_polygon(p.map(|p| c + p).to_vec(), v.weak_text_color(), egui::Stroke::NONE));
            arrow = resp.interact_pointer_pos().is_some_and(|p| a.contains(p));
            x += 16.0;
        } else {
            let c = pos2(x + 9.0, r.center().y);
            if let Some((_, page, n)) = source.as_ref().and_then(page_of) {
                self.thumb(ui, page, n, Rect::from_center_size(c, vec2(20.0, 20.0)));
            } else if forged.is_some() {
                // A box, or a small person.
                paint.rect_stroke(Rect::from_center_size(c, vec2(11.0, 11.0)), 2.0, egui::Stroke::new(1.5, ink), egui::StrokeKind::Middle);
            } else {
                paint.circle_filled(c - vec2(0.0, 5.0), 3.0, ink);
                paint.rect_filled(Rect::from_center_size(c + vec2(0.0, 3.5), vec2(9.0, 9.0)), 3.0, ink);
            }
            x += 24.0;
        }
        if let Some([a, b, c]) = colour {
            paint.circle_filled(pos2(x + 4.0, r.center().y), 4.0, Color32::from_rgb(a, b, c));
            x += 13.0;
        }
        let eye = Rect::from_min_max(pos2(r.right() - 24.0, r.top()), r.max);
        if hidden || resp.hovered() {
            let c = if hidden { v.weak_text_color() } else { ink };
            paint.text(eye.center(), Align2::CENTER_CENTER, "👁", FontId::proportional(13.0), c);
            if hidden {
                paint.line_segment([eye.center() + vec2(-6.0, 6.0), eye.center() + vec2(6.0, -6.0)], egui::Stroke::new(1.5, c));
            }
        }
        let field = Rect::from_min_max(pos2(x, r.top() + 1.0), pos2(eye.left(), r.bottom() - 1.0));
        if let Some((_, text, first)) = o.rename.as_mut().filter(|n| n.0 == id) {
            let e = ui.put(field, egui::TextEdit::singleline(text).margin(egui::Margin::symmetric(4, 2)));
            if std::mem::take(first) {
                e.request_focus();
            } else if e.lost_focus() {
                let keep = !ui.input(|i| i.key_pressed(Key::Escape));
                let text = o.rename.take().map(|n| n.1.trim().to_string()).filter(|t| keep && !t.is_empty());
                if let Some(t) = text {
                    todo.push(Do::Name(id, t));
                }
            }
            return;
        }
        let text = folder.map_or(name.clone(), |f| format!("{name}  ({})", f.1));
        let mut job = egui::text::LayoutJob::simple_singleline(text, FontId::proportional(13.5), ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width((field.width() - 4.0).max(10.0));
        let g = paint.layout_job(job);
        paint.galley(pos2(x + 3.0, r.center().y - g.size().y / 2.0), g, ink);

        // Dragged along with all that are chosen.
        if resp.drag_started() && folder.is_none() && !on {
            self.kit.pick(Some(id), false);
        }
        resp.dnd_set_drag_payload(Load(folder.map(|_| id)));
        let at = ui.input(|i| i.pointer.interact_pos()).map_or(0.5, |p| (p.y - r.top()) / HIGH);
        let to = if folder.is_some() { Goal::Into(Some(id)) } else { Goal::Beside(id, at > 0.5) };
        if resp.dnd_hover_payload::<Load>().is_some() {
            let line = egui::Stroke::new(2.0, accent(ui));
            match to {
                Goal::Into(_) => drop(paint.rect_stroke(r, 5.0, line, egui::StrokeKind::Inside)),
                Goal::Beside(_, after) => drop(paint.hline(r.x_range(), if after { r.bottom() - 1.0 } else { r.top() + 1.0 }, line)),
            }
        }
        if let Some(p) = resp.dnd_release_payload::<Load>() {
            *goal = Some((*p, to));
        }
        if resp.clicked() && resp.interact_pointer_pos().is_some_and(|p| eye.contains(p)) {
            todo.push(Do::Hide(l, !hidden));
        } else if resp.double_clicked() && folder.is_none() {
            o.visit = Some(id);
        } else if resp.clicked() {
            let m = ui.input(|i| i.modifiers);
            match folder {
                Some(_) if arrow => todo.push(Do::Fold(id)),
                Some(_) => todo.push(Do::Inside(id)),
                None if m.shift => {
                    let place = |i: u32| list.iter().position(|l| matches!(l, Line::Actor(a, _) if *a == i));
                    if let Some(b) = place(id) {
                        let a = o.last.and_then(place).unwrap_or(b);
                        self.kit.keys.clear();
                        self.kit.picked.extend(list[a.min(b)..=a.max(b)].iter().filter_map(|l| if let Line::Actor(a, _) = l { Some(*a) } else { None }));
                        self.kit.main = Some(id);
                    }
                }
                None => {
                    self.kit.pick(Some(id), m.command);
                    o.last = Some(id);
                }
            }
        }
        if resp.secondary_clicked() && folder.is_none() && !on {
            self.kit.pick(Some(id), false);
        }
        resp.context_menu(|ui| {
            ui.set_width(200.0);
            if folder.is_none() && ui.button("Fly there").on_hover_text("A double click does the same").clicked() {
                o.visit = Some(id);
            }
            if ui.button(if folder.is_none() { "Rename (F2)" } else { "Rename" }).clicked() {
                o.rename = Some((id, name.clone(), true));
            }
            ui.menu_button("Colour", |ui| {
                ui.horizontal(|ui| {
                    for c in COLOURS {
                        let (r, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
                        ui.painter().rect_filled(r, 4.0, Color32::from_rgb(c[0], c[1], c[2]));
                        if resp.hovered() {
                            ui.painter().rect_stroke(r, 4.0, egui::Stroke::new(2.0, ACCENT), egui::StrokeKind::Outside);
                        }
                        if resp.clicked() {
                            todo.push(Do::Colour(l, Some(c)));
                            ui.close();
                        }
                    }
                });
                if ui.button("No colour").clicked() {
                    todo.push(Do::Colour(l, None));
                }
            });
            if ui.button(if hidden { "Show" } else { "Hide" }).clicked() {
                todo.push(Do::Hide(l, !hidden));
            }
            if folder.is_some() {
                if ui.button("Choose all in it").clicked() {
                    todo.push(Do::Inside(id));
                }
                if ui.button("Move out of its folder").clicked() {
                    *goal = Some((Load(Some(id)), Goal::Into(None)));
                }
                ui.separator();
                if ui.button("Delete the folder").on_hover_text("What is in it stays").clicked() {
                    todo.push(Do::NoFolder(id));
                }
                if ui.button("Delete with all in it").clicked() {
                    todo.push(Do::Whole(id));
                }
            } else {
                if ui.button("Duplicate (Ctrl+D)").clicked() {
                    todo.push(Do::Duplicate);
                }
                if let Some(f) = forged {
                    if ui.button("Change in the model anvil").on_hover_text("Opens this forged model again").clicked() {
                        todo.push(Do::Forge(f));
                    }
                } else if ui.button("Copy to the model anvil").on_hover_text("Its parts, to make something new from them").clicked() {
                    todo.push(Do::Anvil(id));
                }
                if ui.button("Choose all (Ctrl+A)").clicked() {
                    todo.push(Do::All);
                }
                ui.separator();
                if ui.button("Delete (Del)").clicked() {
                    todo.push(Do::Delete);
                }
            }
        });
    }
    fn carry_out(&mut self, o: &mut Objects, d: Do) {
        let k = &mut self.kit;
        // Of a chosen actor all that are chosen.
        let meant = |k: &Kit, l: Line| match l {
            Line::Actor(a, _) if k.picked.contains(&a) => k.picked.iter().copied().collect::<Vec<_>>(),
            Line::Actor(a, _) => vec![a],
            Line::Folder(f, _) => inside(&k.setup, f),
        };
        match d {
            Do::All => {
                k.keys.clear();
                k.picked = k.setup.actors.iter().map(|a| a.id).collect();
                k.main = k.main.or(k.picked.last().copied());
            }
            Do::Inside(f) => {
                k.keys.clear();
                k.picked = inside(&k.setup, f).into_iter().collect();
                k.main = k.picked.first().copied();
            }
            Do::Fold(f) => k.setup.folders.iter_mut().filter(|x| x.id == f).for_each(|x| x.closed ^= true),
            Do::Name(id, n) => {
                k.settle();
                k.edit("rename", |s| {
                    if let Some(f) = s.folders.iter_mut().find(|f| f.id == id) {
                        f.name = n;
                    } else if let Some(a) = s.actor_mut(id) {
                        a.name = n;
                    }
                });
            }
            Do::Hide(l, h) => {
                let who = meant(k, l);
                k.settle();
                k.edit("hide", |s| s.actors.iter_mut().filter(|a| who.contains(&a.id)).for_each(|a| a.hidden = h));
            }
            Do::Colour(l, c) => {
                let who = meant(k, l);
                k.settle();
                k.edit("colour", |s| match l {
                    Line::Folder(f, _) => s.folders.iter_mut().filter(|x| x.id == f).for_each(|x| x.colour = c),
                    Line::Actor(..) => s.actors.iter_mut().filter(|a| who.contains(&a.id)).for_each(|a| a.colour = c),
                });
            }
            Do::Duplicate => k.duplicate(),
            Do::Delete => k.delete_actors(),
            Do::NoFolder(f) => k.delete_folder(f),
            Do::Whole(f) => k.delete_whole(f),
            Do::Anvil(a) => {
                if let Some(s) = k.setup.actor(a).map(|a| a.source.clone()) {
                    self.add_to_anvil(s);
                }
            }
            Do::Forge(f) => {
                if let Some(f) = k.setup.forged(f).cloned() {
                    k.anvil.open(&f);
                    self.go(Page::Anvil, None);
                }
            }
        }
        o.last = o.last.filter(|l| self.kit.setup.actor(*l).is_some());
    }
    /// Keys that are meant for actors, before the timeline takes them. `here` is when the picture
    /// or the list was used last.
    pub(super) fn actor_keys(&mut self, ctx: &egui::Context, here: bool) {
        if !here || ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        let hit = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        if let Some(a) = self.kit.main.and_then(|m| self.kit.setup.actor(m)) {
            if hit(Modifiers::NONE, Key::F2) {
                self.kit.objects.rename = Some((a.id, keys::name(a), true));
            }
            if self.kit.keys.is_empty() && hit(Modifiers::NONE, Key::Delete) {
                self.kit.delete_actors();
            }
        }
        let list = self.kit.objects.rect.zip(ctx.input(|i| i.pointer.hover_pos())).is_some_and(|(r, p)| r.contains(p));
        if list && hit(Modifiers::COMMAND, Key::A) {
            let mut o = std::mem::take(&mut self.kit.objects);
            self.carry_out(&mut o, Do::All);
            self.kit.objects = o;
        }
    }

    fn actor_settings(&mut self, ui: &mut egui::Ui, o: &mut Objects) {
        let Some(old) = self.kit.main.and_then(|m| self.kit.setup.actor(m)).cloned() else { return };
        let mut a = old.clone();
        let cache = self.cache.clone();
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.spacing_mut().interact_size.y = 22.0;
        ui.spacing_mut().button_padding = vec2(7.0, 3.0);
        let wide = |ui: &egui::Ui| ui.available_width() - 8.0;
        line(ui, "Name", "What it is called in the list", |ui| ui.add(egui::TextEdit::singleline(&mut a.name).hint_text(keys::name(&old)).desired_width(wide(ui) - 8.0)));
        let name = o.name(cache.as_deref(), &self.kit.setup, &a.source);
        line(ui, "Looks like", "Which thing of the game it is", |ui| {
            let b = egui::Button::new(RichText::new(&name).size(13.0)).truncate().selected(o.open == Some(Slot::Source));
            let r = ui.add_sized(vec2(wide(ui), 24.0), b).on_hover_text("Click to exchange it. Its keyframes stay");
            if let Some(f) = o.search(self, &r, Slot::Source, &Of::SOURCES) && let Some(s) = f.source {
                // A name somebody gave it stays.
                if a.name == name || a.name.is_empty() {
                    a.name = f.name;
                }
                (a.source, o.open) = (s, None);
            }
        });
        let walks = |least: usize| a.tracks.get(&Track::Move).is_some_and(|k| k.iter().any(|k| matches!(&k.act, Act::Move(w) if w.path.len() >= least)));
        let (goes, looks, turns) = (walks(1), walks(2), a.tracks.contains_key(&Track::Turn));
        line(ui, "Place", "Tiles to the east and north, .5 is the middle of a tile", |ui| {
            ui.add_enabled_ui(!goes, |ui| {
                for (i, sign, most) in [(0, "x ", 8190.0), (1, "y ", 16382.0)] {
                    ui.add(egui::DragValue::new(&mut a.at[i]).speed(0.1).max_decimals(2).prefix(sign).range(1.0..=most));
                }
            }).response.on_disabled_hover_text("Movement keyframes say where it is. Drag it in the picture to move them");
        });
        if !matches!(self.kit.setup.place, crate::kit::Place::Stage(_)) {
            line(ui, "Floor", "0 is the ground", |ui| {
                ui.add_enabled_ui(!goes, |ui| (0..4).for_each(|l| drop(ui.selectable_value(&mut a.level, l, l.to_string()))));
            });
        }
        line(ui, "Faces", "Where it looks", |ui| {
            let why = if turns { "Orientation keyframes say where it looks" } else { "It looks where it goes. An orientation keyframe can change that" };
            ui.add_enabled_ui(!looks && !turns, |ui| keys::angle(ui, &mut a.facing)).response.on_disabled_hover_text(why);
        });
        line(ui, "Size", "1 is the usual size", |ui| {
            ui.add(egui::DragValue::new(&mut a.scale).speed(0.01).range(0.01..=100.0).max_decimals(2).suffix("×"));
            ui.label(RichText::new("Lift").size(13.0).weak());
            let mut up = a.lift / 512.0;
            if ui.add(egui::DragValue::new(&mut up).speed(0.02).max_decimals(3)).on_hover_text("Tiles above the ground").changed() {
                a.lift = up * 512.0;
            }
        });
        let text = a.animation.map_or("By itself".into(), |i| cache.as_ref().and_then(|c| c.internal("animation", i)).map_or(format!("Animation {i}"), |n| crate::cache::nice(&n)));
        line(ui, "Plays", "The animation without any keyframe. By itself it stands as in the game", |ui| {
            let b = egui::Button::new(RichText::new(text).size(13.0)).truncate().selected(o.open == Some(Slot::Animation));
            let r = ui.add_sized(vec2(wide(ui) - if a.animation.is_some() { 34.0 } else { 0.0 }, 24.0), b).on_hover_text("Click to choose an animation");
            if let Some(f) = o.search(self, &r, Slot::Animation, &[Of::Animation]) {
                (a.animation, o.open) = (Some(f.id), None);
            }
            if a.animation.is_some() && ui.add(short("✖")).on_hover_text("By itself again").clicked() {
                a.animation = None;
            }
        });
        let used = |s: &Source| *s == old.source || old.tracks.values().flatten().any(|k| match &k.act {
            Act::Model(m) => m == s,
            Act::Effect(e) => *s == Source::Effect(e.id),
            _ => false,
        });
        for (_, why) in self.kit.scene.problems.iter().filter(|p| used(&p.0)) {
            ui.label(RichText::new(why).size(12.5).color(ui.visuals().warn_fg_color));
        }
        if a != old {
            // Two fields are two steps.
            let what = match () {
                _ if a.name != old.name => "name",
                _ if a.at != old.at => "place",
                _ if a.facing != old.facing => "facing",
                _ if a.scale != old.scale => "size",
                _ if a.lift != old.lift => "lift",
                _ => "actor",
            };
            self.kit.edit(what, |s| s.actor_mut(a.id).into_iter().for_each(|x| *x = a.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::{Follow, Key as Frame, Shot, Walk};

    fn kit(n: u32) -> Kit {
        let mut k = Kit::default();
        for i in 1..=n {
            k.setup.actors.push(Actor { id: i, name: format!("A{i}"), ..Default::default() });
        }
        k.setup.last = n;
        k
    }
    fn order(k: &Kit) -> Vec<u32> {
        k.setup.actors.iter().map(|a| a.id).collect()
    }
    #[test]
    fn folders_and_order() {
        let mut k = kit(4);
        k.picked = [2, 3].into();
        let f = k.add_folder();
        assert_eq!(lines(&k.setup, ""), [Line::Folder(f, 0), Line::Actor(2, 1), Line::Actor(3, 1), Line::Actor(1, 0), Line::Actor(4, 0)]);
        k.picked = [1].into();
        k.arrange(None, Goal::Beside(3, false));
        assert_eq!((order(&k), k.setup.actor(1).unwrap().folder), (vec![2, 1, 3, 4], Some(f)));
        k.picked = [4].into();
        k.arrange(None, Goal::Into(Some(f)));
        assert_eq!(inside(&k.setup, f), [2, 1, 3, 4]);
        // Into its own folder is nowhere.
        k.picked.clear();
        let g = k.add_folder();
        k.arrange(Some(g), Goal::Into(Some(f)));
        k.arrange(Some(f), Goal::Into(Some(g)));
        let up = |k: &Kit, f: u32| k.setup.folders.iter().find(|x| x.id == f).unwrap().parent;
        assert_eq!((up(&k, g), up(&k, f)), (Some(f), None));
        k.delete_folder(f);
        assert!(k.setup.actors.iter().all(|a| a.folder.is_none()) && k.setup.folders[0].parent.is_none());
        assert_eq!(lines(&k.setup, "a2"), [Line::Actor(2, 0)]);
        // One step back for each.
        k.undo();
        assert_eq!(inside(&k.setup, f).len(), 4);
    }
    #[test]
    fn copies_and_deletes() {
        let mut k = kit(3);
        k.setup.put(Some(2), Track::Move, Frame { tick: 0.0, act: Act::Move(Walk { path: vec![[5, 5], [6, 5]], ..Default::default() }) });
        k.setup.put(None, Track::Camera, Frame { tick: 0.0, act: Act::Camera(Shot { follow: Some(Follow { actor: 2, distance: 10.0 }), ..Default::default() }) });
        k.pick(Some(1), false);
        k.pick(Some(2), true);
        k.duplicate();
        assert_eq!((order(&k), k.main), (vec![1, 4, 2, 5, 3], Some(5)));
        assert!(matches!(&k.setup.keys(Some(5), Track::Move)[0].act, Act::Move(w) if w.path == [[6, 5], [7, 5]]));
        k.picked = [2].into();
        k.delete_actors();
        assert!(matches!(&k.setup.camera[0].act, Act::Camera(s) if s.follow.is_none()) && order(&k) == [1, 4, 5, 3]);
        k.undo();
        assert!(matches!(&k.setup.camera[0].act, Act::Camera(s) if s.follow.is_some()) && k.setup.actors.len() == 5);
        k.pick(Some(4), false);
        k.pick(Some(4), true);
        assert!(k.picked.is_empty() && k.main.is_none());
    }
}
