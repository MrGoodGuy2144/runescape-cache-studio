//! What the mouse does in the picture: choosing, moving, turning, and the menu of the right button.
use super::*;
use crate::core::idx;
use crate::gui::kit::keys;
use crate::kit::{Follow, Key as Frame, Walk, path};
use crate::map::placed;
use crate::world::{Mat, What, point, turning};
use std::collections::BTreeSet;

/// An eighth of a full turn.
pub(super) const EIGHTH: f32 = PI / 4.0;

/// What the mouse button does until it is released.
pub(super) enum Drag {
    Look,
    Around,
    /// From this point on the ground, with everything as it was.
    Move { from: [f32; 3], base: Box<Setup> },
    /// From this angle.
    Turn { from: f32, base: Box<Setup> },
}
/// Something of the world.
#[derive(Clone)]
pub(super) struct Thing {
    source: Source,
    name: String,
    /// Nothing for what became a part of the ground.
    mat: Option<Mat>,
    centre: [f32; 3],
}
/// Where the right button was clicked.
#[derive(Clone)]
pub(super) struct Menu {
    at: Option<[f32; 3]>,
    level: u8,
    actor: Option<u32>,
    thing: Option<Thing>,
}

pub(super) fn tile_of(p: [f32; 3]) -> [i32; 2] {
    [p[0], p[2]].map(|v| (v / TILE).floor() as i32)
}
fn walks(a: &mut Actor) -> impl Iterator<Item = &mut Walk> {
    a.tracks.get_mut(&Track::Move).into_iter().flatten().filter_map(|k| if let Act::Move(w) = &mut k.act { Some(w) } else { None })
}
/// The movement keys that belong to one way with the one at this time. None while no path has begun.
fn route(a: &Actor, time: f64) -> std::ops::Range<usize> {
    let keys = a.tracks.get(&Track::Move).map_or(&[][..], |k| k);
    let path = |i: usize| if let Act::Move(w) = &keys[i].act { &w.path[..] } else { &[] };
    let Some(n) = keys.partition_point(|k| k.tick <= time + 1e-6).checked_sub(1).filter(|n| !path(*n).is_empty()) else { return 0..0 };
    let joined = |i: &usize| path(*i).last().is_some_and(|l| path(i + 1).first() == Some(l));
    let first = (0..n).rev().take_while(joined).last().unwrap_or(n);
    let last = (n..keys.len() - 1).take_while(joined).last().map_or(n, |i| i + 1);
    first..last + 1
}
/// Moves actors by so many tiles from where they are in `base`. One on its way takes the whole way along.
pub(super) fn shift(s: &mut Setup, base: &Setup, who: &BTreeSet<u32>, time: f64, by: [f32; 2], free: bool, level: Option<u8>) {
    let whole = by.map(|v| v.round() as i32);
    for old in base.actors.iter().filter(|a| who.contains(&a.id)) {
        let Some(a) = s.actor_mut(old.id) else { continue };
        let way = route(old, time);
        let mut new = old.clone();
        for (_, w) in walks(&mut new).enumerate().filter(|(i, _)| way.contains(i)) {
            w.path.iter_mut().for_each(|p| *p = [p[0] + whole[0], p[1] + whole[1]]);
            w.level = level.unwrap_or(w.level);
        }
        // Where it stands before it goes belongs to its first way.
        if way.is_empty() || way.start == 0 {
            new.at = std::array::from_fn(|i| match (way.is_empty(), free) {
                (false, _) => old.at[i] + whole[i] as f32,
                (_, true) => old.at[i] + by[i],
                _ => (old.at[i] + by[i]).floor() + 0.5,
            });
            new.level = level.unwrap_or(new.level);
        }
        (a.at, a.level, a.tracks) = (new.at, new.level, new.tracks);
    }
}
/// Turns actors from how they stood in `base`: the orientation keyframe of this time if there is one.
/// Says who cannot be turned because it looks where it goes.
pub(super) fn turn(s: &mut Setup, base: &Setup, who: &BTreeSet<u32>, time: f64, to: impl Fn(f32) -> f32) -> Option<u32> {
    let mut goes = None;
    for old in base.actors.iter().filter(|a| who.contains(&a.id)) {
        let Some(a) = s.actor_mut(old.id) else { continue };
        let keys = old.tracks.get(&Track::Turn).map_or(&[][..], |k| k);
        let n = keys.partition_point(|k| k.tick <= time + 1e-6);
        if n > 0 && let Act::Turn(mut t) = keys[n - 1].act {
            // One that only holds a direction still does so.
            let holds = t.from == t.to;
            t.to = to(t.to).rem_euclid(2.0 * PI);
            if holds {
                t.from = t.to;
            }
            if let Some(k) = a.tracks.get_mut(&Track::Turn).and_then(|k| k.get_mut(n - 1)) {
                k.act = Act::Turn(t);
            }
            continue;
        }
        let way = route(old, time);
        if old.tracks.get(&Track::Move).is_some_and(|k| k[way].iter().any(|k| matches!(&k.act, Act::Move(w) if w.path.len() > 1))) {
            goes = Some(old.id);
        } else {
            a.facing = to(old.facing).rem_euclid(2.0 * PI);
        }
    }
    goes
}
/// The tile in the middle of all actors.
pub(super) fn centre(s: &Setup) -> Option<[i32; 2]> {
    let middle = |i: usize| {
        let all = s.actors.iter().map(|a| a.at[i]);
        (all.clone().fold(f32::MAX, f32::min) + all.fold(f32::MIN, f32::max)) / 2.0
    };
    (!s.actors.is_empty()).then(|| [0, 1].map(|i| middle(i).floor() as i32))
}
/// Everything of a scene to another place.
pub(super) fn shift_all(s: &mut Setup, by: [i32; 2], up: f32, level: u8) {
    for a in &mut s.actors {
        a.level = level;
        walks(a).for_each(|w| w.level = level);
        a.at = std::array::from_fn(|i| a.at[i] + by[i] as f32);
        walks(a).for_each(|w| w.path.iter_mut().for_each(|p| *p = [p[0] + by[0], p[1] + by[1]]));
    }
    for k in &mut s.camera {
        if let Act::Camera(c) = &mut k.act {
            let e = c.view.eye;
            c.view.eye = [e[0] + by[0] as f32 * TILE, e[1] + up, e[2] + by[1] as f32 * TILE];
        }
    }
}
/// A thing of the world as an actor, just as it stands there.
fn copy(w: &World, t: &Thing) -> Result<Actor> {
    let c = t.centre;
    let mut a = Actor { name: t.name.clone(), source: t.source.clone(), at: [c[0] / TILE, c[2] / TILE], ..Default::default() };
    let long = |m: &Mat| (0..3).map(|i| m[i][0] * m[i][0]).sum::<f32>().sqrt();
    if let Some(m) = &t.mat {
        let angle = (-m[2][0]).atan2(m[0][0]);
        a.facing = (angle - PI).rem_euclid(2.0 * PI);
        let mut at = [m[0][3], m[1][3], m[2][3]];
        let object = if let Source::Object(id) = t.source { Some(w.object(id)?.1) } else { None };
        if let Some(own) = &object {
            // Its own size and place come on top again.
            a.scale = (long(m) / long(own).max(1e-3)).clamp(0.01, 100.0);
            if (a.scale - 1.0).abs() < 0.01 {
                a.scale = 1.0;
            }
            at = minus(at, point(&turning(angle), [0, 1, 2].map(|i| own[i][3] * a.scale)));
        }
        a.at = [at[0] / TILE, at[2] / TILE];
        a.level = w.floor_of([at[0], at[1] + 100.0, at[2]]);
        let up = at[1] - w.stand(a.level, at[0], at[2]);
        // Slopes are not worth a lift.
        if object.is_some() && up.abs() > 24.0 {
            a.lift = up;
        }
    } else if let Source::Object(id) = t.source {
        // Which of them, and how it is turned, is only in the map itself.
        let at = square(c);
        let all = w.c.entries_once(idx::MAPS, at.0 as u32 | (at.1 as u32) << 7)?;
        let list = all.iter().find(|e| e.0 == 0).map(|e| placed(&e.1)).transpose()?.unwrap_or_default();
        let tile = [c[0] / TILE - at.0 as f32 * 64.0, c[2] / TILE - at.1 as f32 * 64.0];
        let away = |l: &crate::map::Loc| (l.x as f32 + 0.5 - tile[0]).hypot(l.y as f32 + 0.5 - tile[1]);
        if let Some((l, _)) = list.iter().filter(|l| l.0.id == id).min_by(|a, b| away(&a.0).total_cmp(&away(&b.0))) {
            let n = l.turn as f32 * 2.0 + if l.shape == 11 { 1.0 } else { 0.0 };
            a.facing = (n * EIGHTH - PI).rem_euclid(2.0 * PI);
            a.level = l.level;
        }
    }
    Ok(a)
}

impl Scene {
    /// The actor at this point of the picture, unless something of the world is in front of it.
    fn actor_at(&self, l: &Lens, p: Pos2) -> Option<(u32, f32)> {
        let way = l.ray(p);
        let (id, far) = self.stock.as_ref()?.hit(&self.state, l.eye, way)?;
        let wall = if self.on_stage() { None } else { hit(self.land.list(), l.eye, way, far, self.show(), false) };
        wall.is_none_or(|h| h.far > far - 60.0).then_some((id, far))
    }
    fn look_up(&self, l: &Lens, p: Pos2, cache: &Cache) -> Menu {
        let found = self.meets(l.eye, l.ray(p), self.far());
        let mut m = Menu { at: found.map(|f| f.0), level: 0, actor: self.actor_at(l, p).map(|a| a.0), thing: None };
        let Some((at, h)) = found else { return m };
        m.level = self.level(at, h.is_none_or(|h| h.normal[1] > 0.6));
        let Some(h) = h else { return m };
        let (person, source) = match h.what {
            What::Ground => return m,
            What::Person(id) => (true, Source::Npc(id)),
            What::Object(id) => (false, Source::Object(id)),
        };
        let Some((kind, page, id)) = objects::page_of(&source) else { return m };
        let spot = self.land.list().flat_map(|b| if person { &b.people } else { &b.spots }).find(|s| s.id == id && s.centre == h.centre);
        let name = cache.name_of(kind, id as i64).filter(|n| !n.is_empty()).unwrap_or_else(|| page.nameless(id));
        m.thing = Some(Thing { source, name, mat: spot.map(|s| s.mat), centre: h.centre });
        m
    }
}

impl App {
    pub(super) fn turn_picked(&mut self, by: f32) {
        let (who, time, base) = (self.kit.picked.clone(), self.kit.time, self.kit.setup.clone());
        self.kit.settle();
        let goes = self.kit.edit("turn actors", |s| turn(s, &base, &who, time, |a| a + by));
        self.kit.settle();
        self.say_goes(goes);
    }
    fn say_goes(&mut self, who: Option<u32>) {
        if let Some(a) = who.and_then(|w| self.kit.setup.actor(w)) {
            self.say(format!("{} looks where it goes. Add an orientation keyframe to turn it", keys::name(a)), false);
        }
    }
    pub(super) fn walk_to(&mut self, actor: u32, level: u8, to: [i32; 2]) {
        let Some((old, from)) = timeline::path_end(&self.kit, actor) else { return };
        let s = &mut self.kit.scene;
        let Some(clip) = s.clip.clone().filter(|_| s.way_task.is_none()) else { return };
        let how = s.going;
        if old != level && how != Going::Ghost {
            return self.say("Nobody can walk to another floor. Add a movement keyframe there and use \"Put here\"", true);
        }
        s.way_task = Some((actor, level, Task::new(&self.ctx, move || Ok(path::find(&clip, level, from, to, how)))));
    }
    /// All that are chosen, so that the main one is there.
    pub(super) fn put_here(&mut self, level: u8, to: [i32; 2]) {
        let k = &mut self.kit;
        let Some(m) = k.main else { return };
        let Some(now) = k.scene.state.actors.iter().find(|a| a.id == m).map(|a| tile_of(a.pos)).or(k.setup.actor(m).map(|a| a.at.map(|v| v.floor() as i32))) else { return };
        let (who, time, base) = (k.picked.clone(), k.time, k.setup.clone());
        let by = [to[0] - now[0], to[1] - now[1]].map(|v| v as f32);
        k.settle();
        k.edit("put here", |s| shift(s, &base, &who, time, by, false, Some(level)));
        k.settle();
    }
    fn face_here(&mut self, p: [f32; 3]) {
        let k = &mut self.kit;
        let (time, base) = (k.time, k.setup.clone());
        let to: Vec<(u32, f32)> = k.scene.state.actors.iter().filter(|a| k.picked.contains(&a.id)).map(|a| (a.id, (p[0] - a.pos[0]).atan2(p[2] - a.pos[2]))).collect();
        k.settle();
        let goes = k.edit("face here", |s| to.iter().filter_map(|(id, a)| turn(s, &base, &[*id].into(), time, |_| *a)).last());
        k.settle();
        self.say_goes(goes);
    }
    /// A camera keyframe that keeps looking at an actor from where the eyes are now.
    fn follow_with_camera(&mut self, actor: u32) {
        let k = &mut self.kit;
        let Some(m) = k.scene.middle(actor) else { return };
        let v = k.scene.view;
        let [yaw, pitch] = towards(v.eye, m);
        let Some(at) = timeline::add_key(k, None, Track::Camera) else { return };
        k.edit("follow", |s| {
            if let Some(Frame { act: Act::Camera(c), .. }) = timeline::find_mut(s, &at) {
                c.view = View { yaw, pitch, ..v };
                c.follow = Some(Follow { actor, distance: length(minus(m, v.eye)).max(256.0) });
            }
        });
        k.settle();
        self.say("Added a camera keyframe that follows it", false);
    }

    pub(super) fn scene_edit(&mut self, ui: &egui::Ui, resp: &egui::Response, lens: &Lens, cache: &Arc<Cache>) {
        let ctx = ui.ctx();
        self.kit.scene.rect = Some(resp.rect);
        let (m, origin, pos) = ui.input(|i| (i.modifiers, i.pointer.press_origin(), i.pointer.interact_pos()));
        let handle = |k: &Kit, p: Pos2| overlay::handle(k, lens).filter(|h| h.0.distance(p) < 11.0).map(|h| h.1);
        // What the button that was pressed is for.
        if resp.drag_started() {
            let p = origin.unwrap_or(lens.r.center());
            let k = &mut self.kit;
            k.settle();
            let mut d = Drag::Look;
            if resp.drag_started_by(PointerButton::Middle) {
                k.scene.focus = None;
                d = Drag::Around;
            } else if resp.drag_started_by(PointerButton::Primary) {
                if let Some(from) = handle(k, p) {
                    d = Drag::Turn { from, base: Box::new(k.setup.clone()) };
                } else if let Some((id, far)) = k.scene.actor_at(lens, p) {
                    if !k.picked.contains(&id) {
                        k.pick(Some(id), m.command || m.shift);
                    }
                    k.playing = false;
                    // Gripped where the mouse is, not at the feet.
                    let way = lens.ray(p);
                    d = Drag::Move { from: std::array::from_fn(|i| lens.eye[i] + way[i] * far), base: Box::new(k.setup.clone()) };
                }
            }
            k.scene.drag = Some(d);
        }
        if let (Some(p), true) = (pos, resp.dragged()) {
            let k = &mut self.kit;
            let (who, time) = (k.picked.clone(), k.time);
            let mut goes = None;
            let d = k.scene.drag.take();
            match &d {
                Some(Drag::Move { from, base }) => {
                    if let Some(to) = lens.on_floor(p, from[1]) {
                        let by = [(to[0] - from[0]) / TILE, (to[2] - from[2]) / TILE];
                        // Close to the horizon a pixel is many tiles.
                        let k100 = (100.0 / by[0].hypot(by[1]).max(0.001)).min(1.0);
                        k.edit("move actors", |s| shift(s, base, &who, time, by.map(|v| v * k100), m.alt, None));
                    }
                }
                Some(Drag::Turn { from, base }) => {
                    let main = k.main.and_then(|m| k.scene.state.actors.iter().find(|a| a.id == m)).map(|a| a.pos);
                    if let Some(at) = main && let Some(to) = lens.on_floor(p, at[1]) {
                        let mut a = (to[0] - at[0]).atan2(to[2] - at[2]);
                        if !m.alt {
                            a = (a / EIGHTH).round() * EIGHTH;
                        }
                        goes = k.edit("turn actors", |s| turn(s, base, &who, time, |old| old + a - from));
                    }
                }
                _ => {}
            }
            k.scene.drag = d;
            self.say_goes(goes);
        } else if self.kit.scene.drag.take().is_some() {
            self.kit.settle();
        }
        if resp.clicked_by(PointerButton::Primary) && let Some(p) = resp.interact_pointer_pos() {
            let id = self.kit.scene.actor_at(lens, p).map(|a| a.0);
            let add = m.command || m.shift;
            if id.is_some() || !add {
                self.kit.pick(id, add);
            }
        }
        if resp.secondary_clicked() && let Some(p) = resp.interact_pointer_pos() {
            let menu = self.kit.scene.look_up(lens, p, cache);
            if let Some(a) = menu.actor.filter(|a| !self.kit.picked.contains(a)) {
                self.kit.pick(Some(a), false);
            }
            self.kit.scene.menu = Some(menu);
        }
        resp.context_menu(|ui| self.scene_menu(ui));

        // The tile under the mouse, once it rests: looking it up takes a moment in the world.
        let s = &mut self.kit.scene;
        let view = s.eyes();
        let over = resp.hover_pos().filter(|p| lens.r.contains(*p) && !resp.dragged());
        match over {
            Some(p) if s.under.as_ref().is_none_or(|u| (u.0, u.1) != (p, view)) => {
                if s.on_stage() || ui.input(|i| i.pointer.time_since_last_movement()) > 0.04 {
                    s.under = Some((p, view, s.meets(lens.eye, lens.ray(p), s.far()).map(|h| h.0)));
                } else {
                    ctx.request_repaint_after(std::time::Duration::from_millis(45));
                }
            }
            None if !egui::Popup::is_any_open(ctx) => s.under = None,
            _ => {}
        }
        if over.is_some_and(|p| handle(&self.kit, p).is_some()) {
            resp.clone().on_hover_cursor(egui::CursorIcon::Grab).on_hover_text_at_pointer("Drag to turn, with Alt to any angle. R and Shift+R turn too");
        }
    }

    fn scene_menu(&mut self, ui: &mut egui::Ui) {
        let Some(m) = self.kit.scene.menu.clone() else { return };
        ui.set_width(230.0);
        let main = self.kit.main.and_then(|m| self.kit.setup.actor(m)).map(|a| (a.id, keys::name(a)));
        let head = |ui: &mut egui::Ui, s: &str| drop(ui.add(egui::Label::new(RichText::new(s).strong()).truncate()));
        if let Some((id, name)) = main {
            let more = self.kit.picked.len().saturating_sub(1);
            head(ui, &if more > 0 { format!("{name} and {more} more") } else { name });
            if let Some(at) = m.at.filter(|_| m.actor.is_none()) {
                if ui.button("Put here").on_hover_text("On this tile. One that is on its way takes its whole way along, with all movements that are joined to it").clicked() {
                    self.put_here(m.level, tile_of(at));
                }
                if ui.button("Walk here (F)").on_hover_text("Adds steps to the movement of this time, or begins one now").clicked() {
                    self.walk_to(id, m.level, tile_of(at));
                }
                if ui.button("Face here").clicked() {
                    self.face_here(at);
                }
            }
            if timeline::movement(&self.kit, id).is_some() {
                let last = ui.button("Remove the last step (Backspace)").clicked();
                if ui.button("Clear steps").clicked() || last {
                    self.cut_steps(id, !last);
                }
            }
            ui.menu_button("How it goes", |ui| {
                for (g, name, tip) in [(Going::Normal, "On foot", "Around walls and things, as in the game"), (Going::Water, "On water", "Only over water, for boats"), (Going::Ghost, "Through everything", "Straight there")] {
                    if ui.radio(self.kit.scene.going == g, name).on_hover_text(tip).clicked() {
                        self.kit.scene.going = g;
                    }
                }
            });
            if ui.button("Follow with the camera").on_hover_text("Adds a camera keyframe that keeps looking at it").clicked() {
                self.follow_with_camera(id);
            }
            if m.actor.is_some() {
                match self.kit.setup.actor(id).map(|a| a.source.clone()) {
                    Some(Source::Forged(f)) => {
                        if ui.button("Change in the model anvil").clicked() && let Some(f) = self.kit.setup.forged(f).cloned() {
                            self.kit.anvil.open(&f);
                            self.go(Page::Anvil, None);
                        }
                    }
                    Some(s) if ui.button("Copy to the model anvil").clicked() => self.add_to_anvil(s),
                    _ => {}
                }
                if ui.button("Duplicate (Ctrl+D)").clicked() {
                    self.kit.duplicate();
                }
                if ui.button("Delete (Del)").clicked() {
                    self.kit.delete_actors();
                }
            }
            ui.separator();
        }
        if let Some(t) = &m.thing {
            head(ui, &t.name);
            if ui.button("Add to scene").on_hover_text("A copy at the same place").clicked() && let Some(w) = self.kit.scene.land.known().cloned() {
                let t = t.clone();
                self.kit.scene.copy_task = Some(Task::new(ui.ctx(), move || copy(&w, &t)));
            }
            if ui.button("Add to anvil").on_hover_text("Its parts, to make something new from them").clicked() {
                self.add_to_anvil(t.source.clone());
            }
            ui.separator();
        }
        if let Some(at) = m.at && ui.button("Look here").clicked() {
            let s = &mut self.kit.scene;
            [s.view.yaw, s.view.pitch] = towards(s.view.eye, at);
            (s.focus, s.through) = (Some(at), false);
        }
        if ui.button("Add a camera keyframe (Ctrl+Q)").clicked() {
            timeline::add_key(&mut self.kit, None, Track::Camera);
        }
    }
    pub(super) fn cut_steps(&mut self, actor: u32, all: bool) {
        self.kit.settle();
        if all { timeline::clear_steps(&mut self.kit, actor) } else { timeline::remove_step(&mut self.kit, actor) }
        self.kit.settle();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::Turn;

    fn walk(path: &[[i32; 2]]) -> Act {
        Act::Move(Walk { path: path.to_vec(), ..Default::default() })
    }
    fn setup() -> Setup {
        let mut s = Setup { actors: vec![Actor { id: 1, at: [5.5, 5.5], ..Default::default() }, Actor { id: 2, at: [9.2, 9.5], ..Default::default() }], last: 2, ..Default::default() };
        for (tick, w) in [(2.0, walk(&[[5, 5], [6, 5]])), (6.0, walk(&[[6, 5], [7, 5]])), (9.0, walk(&[[20, 20], [21, 20]]))] {
            s.put(Some(1), Track::Move, Frame { tick, act: w });
        }
        s
    }
    fn starts(s: &Setup) -> Vec<[i32; 2]> {
        s.keys(Some(1), Track::Move).iter().map(|k| if let Act::Move(w) = &k.act { w.path[0] } else { [0; 2] }).collect()
    }
    #[test]
    fn a_way_moves_as_a_whole() {
        let (base, both) = (setup(), BTreeSet::from([1, 2]));
        let at = |time, by, free| {
            let mut s = base.clone();
            shift(&mut s, &base, &both, time, by, free, None);
            s
        };
        // Before it goes only where it stands.
        let s = at(0.0, [1.0, 2.0], false);
        assert_eq!((s.actors[0].at, starts(&s), s.actors[1].at), ([6.5, 7.5], starts(&base), [10.5, 11.5]));
        // Joined movements go together, also from the middle, and the start with them.
        for time in [2.0, 7.0] {
            let s = at(time, [1.2, 0.0], true);
            assert_eq!((s.actors[0].at, starts(&s)), ([6.5, 5.5], vec![[6, 5], [7, 5], [20, 20]]));
            assert!((s.actors[1].at[0] - 10.4).abs() < 1e-5);
        }
        let s = at(9.5, [-1.0, 0.0], false);
        assert_eq!((s.actors[0].at, starts(&s)), ([5.5, 5.5], vec![[5, 5], [6, 5], [19, 20]]));
        let mut all = base.clone();
        shift_all(&mut all, [100, 200], 0.0, 0);
        assert_eq!((all.actors[0].at, starts(&all)[2], centre(&all)), ([105.5, 205.5], [120, 220], Some([107, 207])));
    }
    #[test]
    fn turns() {
        let mut base = setup();
        base.put(Some(2), Track::Turn, Frame { tick: 3.0, act: Act::Turn(Turn { from: 1.0, to: 2.0, ..Default::default() }) });
        let mut s = base.clone();
        assert_eq!(turn(&mut s, &base, &[1, 2].into(), 4.0, |a| a + 0.5), Some(1));
        assert!(matches!(&s.keys(Some(2), Track::Turn)[0].act, Act::Turn(t) if t.from == 1.0 && t.to == 2.5));
        assert!(s.actors[0] == base.actors[0] && s.actors[1].facing == base.actors[1].facing);
        assert_eq!(turn(&mut s, &base, &[1, 2].into(), 0.0, |_| 1.0), None);
        assert_eq!([s.actors[0].facing, s.actors[1].facing], [1.0; 2]);
    }
    #[test]
    fn around_a_point() {
        let mut v = View { eye: [0.0, 500.0, -2000.0], yaw: 0.0, pitch: 0.0, wide: 0.6 };
        let to = [0.0, 500.0, 0.0];
        orbit(&mut v, to, [PI / 2.0, 0.0]);
        assert!((v.eye[0] + 2000.0).abs() < 1.0 && v.eye[2].abs() < 1.0, "{v:?}");
        orbit(&mut v, to, [0.3, -0.4]);
        assert!((length(minus(v.eye, to)) - 2000.0).abs() < 1.0);
        let [yaw, pitch] = towards(v.eye, to);
        assert!((yaw - v.yaw).abs() < 1e-3 && (pitch - v.pitch).abs() < 1e-3);
    }
}
