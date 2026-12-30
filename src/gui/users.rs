//! The list under a selected thing with everything that uses it.
use super::pages::label_of;
use super::work::{Task, take};
use super::{App, Page, bar};
use crate::cache::{Cache, Kind};
use crate::export::Progress;
use crate::used::{self, Used};
use anyhow::Result;
use eframe::egui::{self, RichText, Sense, vec2};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use crate::sys::Instant;

#[derive(Default)]
pub struct Users {
    /// Shown in place of the properties.
    pub open: bool,
    task: Option<Task<Result<Used>>>,
    pub all: Option<Result<Used>>,
    /// Models by texture need much longer, so only when asked for.
    models: Option<Result<HashMap<u32, Vec<u32>>>>,
    models_task: Option<(Task<Result<HashMap<u32, Vec<u32>>>>, Arc<Progress>, Instant)>,
}
impl Drop for Users {
    fn drop(&mut self) {
        if let Some((_, p, _)) = &self.models_task {
            p.cancel.store(true, Relaxed);
        }
    }
}
impl Users {
    pub fn busy(&self) -> bool {
        self.task.is_some() || self.models_task.is_some()
    }
    /// Forgets the results, for another cache.
    pub fn reset(&mut self) {
        let open = self.open;
        *self = Self::default();
        self.open = open;
    }
    pub fn has(page: Page) -> bool {
        matches!(page, Page::Data(_) | Page::Models | Page::Sprites | Page::Sounds | Page::Music | Page::Textures)
    }
    fn update(&mut self, ctx: &egui::Context, cache: &Arc<Cache>) {
        if let Some(r) = take(&mut self.task) {
            self.all = Some(r);
        }
        if let Some(r) = self.models_task.as_ref().and_then(|t| t.0.poll()) {
            let stopped = self.models_task.take().is_some_and(|t| t.1.cancel.load(Relaxed));
            self.models = Some(r.unwrap_or_else(|_| Err(anyhow::anyhow!("an internal error stopped this")))).filter(|_| !stopped);
        }
        if self.open && self.all.is_none() && self.task.is_none() {
            let c = cache.clone();
            self.task = Some(Task::new(ctx, move || {
                // The names are needed right after this.
                Kind::ALL.into_iter().try_for_each(|k| c.list(k).map(drop))?;
                Used::new(&c)
            }));
        }
    }
}

impl App {
    /// Properties or users. The number is known once all links were read.
    pub(super) fn users_tabs(&mut self, ui: &mut egui::Ui, page: Page, id: u32, cache: &Arc<Cache>) {
        if !Users::has(page) {
            return;
        }
        self.users.update(ui.ctx(), cache);
        ui.horizontal_wrapped(|ui| {
            let n = match (&self.users.all, &self.users.models) {
                (_, m) if page == Page::Textures => m.as_ref().and_then(|m| m.as_ref().ok()).map(|m| m.get(&id).map_or(0, Vec::len)),
                (Some(Ok(u)), _) => Some(u.of(page, id).len()),
                _ => None,
            };
            let mine = self.spots.open && super::spots::Spots::has(page);
            if ui.selectable_label(!self.users.open && !mine, "Properties").clicked() {
                (self.users.open, self.spots.open) = (false, false);
            }
            if ui.selectable_label(self.users.open && !mine, n.map_or("Used by".into(), |n| format!("Used by {n}"))).on_hover_text("Everything in the game data that points at this").clicked() {
                (self.users.open, self.spots.open) = (true, false);
            }
            self.spots_tab(ui, page, id, cache);
        });
    }

    pub(super) fn users_list(&mut self, ui: &mut egui::Ui, page: Page, id: u32, cache: &Arc<Cache>, find: &mut String) -> Option<(Page, u32)> {
        // Page, number, name and the property that points here.
        let mut rows: Vec<(Page, u32, String, String)> = vec![];
        if page == Page::Textures {
            if let Some((_, p, since)) = &self.users.models_task {
                bar(ui, p.done.load(Relaxed), p.total.load(Relaxed), " models", *since);
                if ui.button("Stop").clicked() {
                    p.cancel.store(true, Relaxed);
                }
                ui.ctx().request_repaint_after_secs(0.2);
                return None;
            }
            match &self.users.models {
                Some(Ok(m)) => {
                    for m in m.get(&id).into_iter().flatten() {
                        rows.push((Page::Models, *m, cache.internal("model", *m).unwrap_or_else(|| Page::Models.nameless(*m)), String::new()));
                    }
                }
                Some(Err(e)) => {
                    ui.colored_label(ui.visuals().error_fg_color, format!("{e:#}"));
                    return None;
                }
                None => {
                    ui.label("To find the models with this texture, every model has to be read once. That can take a minute; after that it is quick for all textures.");
                    if ui.button("Find the models").clicked() {
                        let (c, p) = (cache.clone(), Arc::new(Progress::default()));
                        let q = p.clone();
                        self.users.models_task = Some((Task::new(ui.ctx(), move || used::textures(&c, &q)), p, Instant::now()));
                    }
                    return None;
                }
            }
        } else {
            match &self.users.all {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Reading all links");
                    });
                    return None;
                }
                Some(Err(e)) => {
                    ui.colored_label(ui.visuals().error_fg_color, format!("{e:#}"));
                    return None;
                }
                Some(Ok(u)) => {
                    let mut names: HashMap<Page, Arc<Vec<crate::cache::Row>>> = HashMap::new();
                    let list = u.of(page, id);
                    let words = find.to_lowercase();
                    for x in list {
                        // Very common parameters have more than anyone looks through.
                        if rows.len() >= 5000 {
                            break;
                        }
                        let l = names.entry(x.page).or_insert_with(|| x.page.rows(cache).unwrap_or_default());
                        let r = l.binary_search_by_key(&x.id, |r| r.id).ok().map(|i| &l[i]);
                        if words.is_empty() || r.is_some_and(|r| r.find.contains(&words)) || u.field(x).contains(&words) || x.page.title().to_lowercase().contains(&words) {
                            rows.push((x.page, x.id, r.map_or_else(|| x.page.nameless(x.id), |r| label_of(x.page, r)), u.field(x).to_string()));
                        }
                    }
                    if list.len() > 12 {
                        ui.add(egui::TextEdit::singleline(find).hint_text("Search in these").desired_width(f32::INFINITY));
                    }
                    if rows.len() < list.len() {
                        ui.label(RichText::new(format!("{} of {}", rows.len(), list.len())).weak());
                    }
                }
            }
        }
        if rows.is_empty() {
            let text = if find.is_empty() { "Nothing in the game data points at this. It can still be used by scripts, windows or maps, which are not searched." } else { "Nothing matches this search" };
            ui.label(RichText::new(text).weak());
            return None;
        }
        let mut go = None;
        egui::ScrollArea::vertical().id_salt(("users", page, id)).auto_shrink([false, false]).show_rows(ui, 34.0, rows.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (p, id, name, field) in &rows[range] {
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
                let v = ui.visuals().clone();
                if resp.hovered() {
                    ui.painter().rect_filled(r, 4.0, v.faint_bg_color);
                }
                if p.has_thumbs() {
                    self.thumb(ui, *p, *id, egui::Rect::from_center_size(egui::pos2(r.left() + 20.0, r.center().y), vec2(30.0, 30.0)));
                }
                let text = |x: f32, right: f32, s: &str, size: f32, c| {
                    let mut job = egui::text::LayoutJob::simple_singleline(s.into(), egui::FontId::proportional(size), c);
                    job.wrap = egui::text::TextWrapping::truncate_at_width((right - x).max(1.0));
                    let g = ui.painter().layout_job(job);
                    ui.painter().galley(egui::pos2(x, r.center().y - g.size().y / 2.0), g, c);
                };
                let mid = r.left() + r.width() * 0.55;
                text(r.left() + 42.0, mid - 8.0, name, 13.5, v.text_color());
                text(mid, r.right() - 6.0, &format!("{} {id}{}{field}", p.single(), if field.is_empty() { "" } else { "  " }), 12.0, v.weak_text_color());
                if resp.on_hover_text(name).clicked() {
                    go = Some((*p, *id));
                }
            }
        });
        go
    }
}
