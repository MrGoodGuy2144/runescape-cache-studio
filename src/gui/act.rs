//! Street view: a menu with the animations of what one is locked on to, and playing one of them.
use super::pad::Now;
use super::work::{Task, take};
use crate::anim::Animation;
use crate::cache::Cache;
use crate::gpu::street as card;
use crate::world::{Acting, Spot, What, World};
use anyhow::{Result, ensure};
use eframe::egui::{self, Key, RichText, vec2};
use gilrs::Button;
use std::collections::HashSet;
use std::sync::Arc;

type Rows = Vec<(String, u32)>;
pub struct Play {
    /// Who, and the middle of them.
    pub what: What,
    pub at: [f32; 3],
    name: String,
    pub open: bool,
    task: Option<Task<Result<(Arc<Acting>, Rows)>>>,
    acting: Option<Arc<Acting>>,
    /// Its own animations first, then all others made for its skeleton.
    rows: Rows,
    own: usize,
    more: Option<Task<Result<Rows>>>,
    /// What was chosen, until it has been read.
    next: Option<(u32, Task<Result<Animation>>)>,
    /// What is playing, and since when.
    now: Option<(Arc<Animation>, f64)>,
    find: String,
    row: Option<usize>,
    error: Option<String>,
}
impl Play {
    /// Nothing when it cannot move: many things are a part of the ground.
    pub fn new(ctx: &egui::Context, world: &Arc<World>, spot: Option<&Spot>, what: What, at: [f32; 3], name: String) -> Self {
        let task = spot.map(|s| {
            let (w, form, mat, id) = (world.clone(), s.form.clone(), s.mat, s.id);
            Task::new(ctx, move || {
                let a = w.acting(what, id, &form, mat)?;
                let kind = if matches!(what, What::Person(_)) { crate::cache::Kind::Npc } else { crate::cache::Kind::Object };
                let own = w.c.own_animations(kind, id).into_iter().filter(|(_, n)| w.c.animation(*n).is_ok_and(|n| n.fits(&a.model)));
                let own: Rows = own.map(|(n, i)| (format!("{n}  ({i})"), i)).collect();
                Ok((Arc::new(a), own))
            })
        });
        let error = task.is_none().then(|| "This one is a part of the ground and cannot move".to_string());
        Self { what, at, name, open: true, task, acting: None, rows: vec![], own: 0, more: None, next: None, now: None, find: String::new(), row: None, error }
    }
    pub fn update(&mut self, ctx: &egui::Context, c: &Arc<Cache>, now: f64) {
        if let Some(r) = take(&mut self.task) {
            match r {
                Ok((a, own)) => {
                    (self.rows, self.own) = (own, 0);
                    self.own = self.rows.len();
                    self.acting = Some(a);
                    let (c, ids): (_, Vec<u32>) = (c.clone(), self.rows.iter().map(|r| r.1).collect());
                    self.more = (!ids.is_empty()).then(|| Task::new(ctx, move || {
                        let mut known: HashSet<u32> = ids.iter().copied().collect();
                        let bones: std::collections::BTreeSet<u32> = ids.iter().filter_map(|i| Some(c.animation(*i).ok()?.skeleton)).collect();
                        let mut out = vec![];
                        for b in bones {
                            let all = c.animations_with(b)?;
                            out.extend(all.into_iter().filter(|a| known.insert(a.0)).map(|(i, n)| (if n.is_empty() { format!("Animation {i}") } else { format!("{n}  ({i})") }, i)));
                        }
                        // Those with a name are easier to choose from.
                        out.sort_by_key(|r| r.0.starts_with("Animation "));
                        Ok(out)
                    }));
                }
                Err(e) => self.error = Some(format!("It cannot be animated: {e:#}")),
            }
        }
        if let Some(r) = take(&mut self.more) {
            match r {
                Ok(l) => self.rows.extend(l),
                Err(e) => self.error = Some(format!("{e:#}")),
            }
        }
        if let Some(r) = self.next.as_ref().and_then(|n| n.1.poll()) {
            self.next = None;
            let fits = |a: Animation| {
                ensure!(self.acting.as_ref().is_some_and(|s| a.fits(&s.model)) && a.length > 0.0, "this animation is for other bones");
                Ok(a)
            };
            match r.unwrap_or_else(|_| Err(anyhow::anyhow!("it cannot be read"))).and_then(fits) {
                Ok(a) => (self.now, self.error) = (Some((Arc::new(a.looping()), now)), None),
                Err(e) => self.error = Some(format!("{e:#}")),
            }
        }
    }
    fn choose(&mut self, ctx: &egui::Context, c: &Arc<Cache>, id: Option<u32>) {
        self.error = None;
        self.next = id.map(|id| {
            let c = c.clone();
            (id, Task::new(ctx, move || c.animation(id)))
        });
        if id.is_none() {
            self.now = None;
        }
    }
    /// As it is at this time, instead of the one that always stands there.
    pub fn actor(&self, now: f64) -> Option<card::Actor> {
        let ((a, since), s) = (self.now.as_ref()?, self.acting.as_ref()?);
        let (form, bones) = s.figure.pose(a, (now - since).max(0.0) as f32);
        Some(card::Actor { form: form.clone(), mat: s.mat, bones: bones.map(Arc::new), light: None })
    }
    #[cfg(test)]
    pub fn state(&self) -> (usize, usize, Option<u32>, bool) {
        (self.own, self.rows.len(), self.now.as_ref().map(|n| n.0.id), self.task.is_some() || self.more.is_some() || self.next.is_some())
    }

    /// The menu, in the corner so that what plays stays in sight. `by` is the button that opens it.
    pub fn ui(&mut self, ctx: &egui::Context, c: &Arc<Cache>, r: egui::Rect, pad: &Now, by: &str) {
        let find = self.find.trim().to_lowercase();
        // The first row ends it.
        let rows: Vec<(usize, &(String, u32))> = self.rows.iter().enumerate().filter(|(_, r)| find.is_empty() || r.0.to_lowercase().contains(&find)).collect();
        let total = rows.len() + 1;
        let step = [(Button::DPadUp, -1), (Button::DPadDown, 1), (Button::LeftTrigger, -10), (Button::RightTrigger, 10)].iter().filter(|b| pad.hit(b.0)).map(|b| b.1).sum::<isize>();
        if step != 0 {
            self.row = Some(self.row.map_or(0, |a| a.saturating_add_signed(step)));
        }
        self.row = self.row.map(|a| a.min(total - 1));
        let on = self.next.as_ref().map(|n| n.0).or(self.now.as_ref().map(|n| n.0.id));
        let mut pick = self.row.filter(|_| pad.hit(Button::South));
        let mut close = pad.hit(Button::East);
        let mut words = self.find.clone();
        let high = (r.height() - 190.0).clamp(80.0, 300.0);
        egui::Area::new(egui::Id::unique("street animations")).order(egui::Order::Foreground).fixed_pos(r.right_top() + vec2(-290.0, 44.0)).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(264.0);
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(&self.name).strong()).truncate());
                    if self.task.is_some() || self.more.is_some() || self.next.is_some() {
                        ui.spinner();
                    }
                });
                ui.add(egui::TextEdit::singleline(&mut words).hint_text("Search its animations").desired_width(f32::INFINITY));
                let mut area = egui::ScrollArea::vertical().max_height(high).auto_shrink([false, true]);
                if let Some(a) = self.row.filter(|_| step != 0) {
                    area = area.vertical_scroll_offset((a as f32 * 22.0 - high / 2.0).max(0.0));
                }
                ui.spacing_mut().item_spacing.y = 0.0;
                area.show_rows(ui, 22.0, total, |ui, range| {
                    for i in range {
                        let (text, id) = match i.checked_sub(1).map(|i| rows[i]) {
                            None => (RichText::new("As usual"), None),
                            // The others were not made for it.
                            Some((n, r)) => (if n < self.own { RichText::new(&r.0).strong() } else { RichText::new(&r.0) }, Some(r.1)),
                        };
                        let b = egui::Button::selectable(id == on, (text, egui::Atom::grow())).truncate().min_size(vec2(ui.available_width(), 22.0));
                        let b = ui.add(b);
                        if self.row == Some(i) {
                            ui.painter().rect_stroke(b.rect, 3.0, egui::Stroke::new(1.5, super::accent(ui)), egui::StrokeKind::Inside);
                        }
                        if b.clicked() {
                            pick = Some(i);
                        }
                        if let Some(id) = id {
                            b.on_hover_ui(|ui| _ = ui.label(c.internal("animation", id).filter(|n| !n.is_empty()).map_or(format!("Animation {id}"), |n| format!("{n}  ({id})"))));
                        }
                    }
                });
                ui.add_space(4.0);
                if let Some(e) = &self.error {
                    ui.label(RichText::new(e).color(ui.visuals().warn_fg_color));
                } else if self.rows.is_empty() && self.acting.is_some() {
                    ui.label(RichText::new("It has no animations").weak());
                }
                let keys = if pad.name(Button::South).is_empty() || by.len() < 2 { format!("{by} or Esc closes this") } else { format!("Directional buttons choose, {} plays, {} closes", pad.name(Button::South), pad.name(Button::East)) };
                ui.label(RichText::new(keys).weak().small());
            });
        });
        let pick = pick.map(|i| i.checked_sub(1).and_then(|i| rows.get(i)).map(|r| r.1.1));
        if words != self.find {
            (self.find, self.row) = (words, None);
        }
        close |= ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        if let Some(id) = pick {
            self.choose(ctx, c, id);
        }
        self.open = !close;
    }
}
