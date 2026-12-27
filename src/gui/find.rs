//! One search over all lists.
use super::pages::{label_of, title};
use super::work::Task;
use super::{App, Page};
use crate::cache::{Cache, Kind};
use crate::search::{self, Inside, Query};
use anyhow::Result;
use eframe::egui::{self, RichText};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Lists loaded at the same time.
const AT_ONCE: usize = 2;
/// Results kept for each list.
const MOST: usize = 60;
/// The same with the newest first, where there is no best one to look for.
const MOST_NEW: usize = 600;
/// Looking inside waits until the typing has stopped for this many seconds.
const PAUSE: f64 = 0.4;

type Found = Vec<(Kind, Result<(Vec<Inside>, usize)>)>;

#[derive(Default)]
pub struct Search {
    pub find: String,
    /// Also look at the text of properties.
    pub inside: bool,
    /// The newest things first, also without a text.
    pub newest: bool,
    /// Text, order and number of loaded lists the results were made for.
    applied: Option<(String, bool, usize)>,
    /// List, positions of the best rows, rank of the first, number of all.
    pub hits: Vec<(Page, Vec<u32>, u8, usize)>,
    deep: Option<Deep>,
    /// How often more was asked for in a section.
    more: HashMap<(Page, bool), usize>,
}
struct Deep {
    text: String,
    newest: bool,
    since: f64,
    stop: Arc<AtomicBool>,
    task: Option<Task<Found>>,
    found: Option<Found>,
}
impl Drop for Deep {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}
impl Search {
    pub fn busy(&self) -> bool {
        self.deep.as_ref().is_some_and(|d| d.found.is_none())
    }
    /// Forget results, for another cache.
    pub fn reset(&mut self) {
        self.applied = None;
        self.hits.clear();
        self.deep = None;
    }
    #[cfg(test)]
    pub fn inside_count(&self) -> usize {
        self.deep.iter().flat_map(|d| &d.found).flatten().map(|(_, r)| r.as_ref().map_or(0, |r| r.1)).sum()
    }

    fn look_inside(&mut self, ctx: &egui::Context, cache: &Arc<Cache>) {
        let text = Query::new(&self.find).text;
        if !self.inside || text.chars().count() < 3 {
            self.deep = None;
            return;
        }
        let now = ctx.input(|i| i.time);
        if self.deep.as_ref().is_none_or(|d| d.text != text || d.newest != self.newest) {
            self.deep = Some(Deep { text, newest: self.newest, since: now, stop: Default::default(), task: None, found: None });
        }
        let d = self.deep.as_mut().unwrap();
        if let Some(r) = d.task.as_ref().and_then(Task::poll) {
            d.found = Some(r.unwrap_or_default());
            d.task = None;
        }
        if d.found.is_none() && d.task.is_none() {
            let wait = PAUSE - (now - d.since);
            if wait > 0.0 {
                return ctx.request_repaint_after_secs(wait as f32);
            }
            let (c, q, newest, stop) = (cache.clone(), Query::new(&d.text), d.newest, d.stop.clone());
            d.task = Some(Task::new(ctx, move || {
                let one = |k| (k, search::inside(&c, k, &q, newest, MOST, &stop));
                Kind::ALL.into_iter().take_while(|_| !stop.load(Relaxed)).map(one).collect()
            }));
        }
    }
}

impl App {
    pub(super) fn search_page(&mut self, ui: &mut egui::Ui, cache: Arc<Cache>) {
        let ctx = ui.ctx().clone();
        // Lists stay in memory once loaded, like when their own page was opened.
        let mut free = AT_ONCE.saturating_sub(self.lists.values().filter(|l| l.task.is_some()).count());
        let mut loaded = 0;
        for p in Page::lists() {
            if self.lists.get(&p).is_some_and(|l| l.rows.is_some()) {
                loaded += 1;
            } else if free > 0 && self.load(p, &cache) {
                free -= 1;
            }
        }
        let count = Page::lists().len();
        let mut enter = false;
        ui.horizontal(|ui| {
            self.header(ui);
            let s = &mut self.search;
            let r = ui.add(egui::TextEdit::singleline(&mut s.find).hint_text("Name or number of anything").desired_width(340.0));
            enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if std::mem::take(&mut self.focus_find) {
                r.request_focus();
            }
            if !s.find.is_empty() && ui.button("✖").on_hover_text("Clear").clicked() {
                s.find.clear();
                r.request_focus();
            }
            let r = ui.add(egui::Button::new("Newest").selected(s.newest)).on_hover_text("Show the newest things of every kind first, with or without a search text.\nMusic, sounds, models, sprites and textures go by the date their file was added or last changed. The game keeps no dates for items, NPCs and other data, so there the highest numbers come first.");
            s.newest ^= r.clicked();
            ui.checkbox(&mut s.inside, "Also look inside").on_hover_text("Also search the text of properties, such as descriptions, options and quest requirements. Takes a few seconds.");
            if loaded < count {
                ui.spinner();
                ui.label(RichText::new(format!("{loaded} of {count} lists loaded")).weak());
            } else if s.busy() {
                ui.spinner();
                ui.label(RichText::new("Looking inside").weak());
            }
        });
        ui.add_space(8.0);
        let q = Query::new(&self.search.find);
        let newest = self.search.newest;
        let want = (q.text.clone(), newest, loaded);
        if self.search.applied.as_ref() != Some(&want) {
            if self.search.applied.as_ref().is_none_or(|a| (&a.0, a.1) != (&want.0, want.1)) {
                self.search.more.clear();
            }
            self.search.hits.clear();
            for p in Page::lists() {
                if let Some(Ok(rows)) = self.lists.get(&p).and_then(|l| l.rows.as_ref()) {
                    let (best, rank, all) = if newest {
                        let (best, all) = q.newest(rows, MOST_NEW);
                        (best, 0, all)
                    } else {
                        q.best(rows, MOST)
                    };
                    if all > 0 {
                        self.search.hits.push((p, best, rank, all));
                    }
                }
            }
            self.search.applied = Some(want);
        }
        self.search.look_inside(&ctx, &cache);
        if q.text.is_empty() && !newest {
            ui.label("Type a name, part of a name or a number to search all game data, music, sound effects, 3D models, sprites, textures and transmogrifications at once.");
            ui.label(RichText::new("Several words can be in any order. Ctrl+Shift+F opens this page from anywhere, Enter opens the best result. \"Newest\" shows what was added last.").weak());
            return;
        }

        // Taken out while drawing, because tiles need the rest of the program.
        let hits = std::mem::take(&mut self.search.hits);
        let deep = self.search.deep.take();
        let (mut open, mut all_of, mut more) = (None, None, None);
        egui::ScrollArea::vertical().id_salt("everything").auto_shrink([false, false]).show(ui, |ui| {
            let cols = ((ui.available_width() + 8.0) / 268.0).floor().max(1.0) as usize;
            for (page, best, _, all) in &hits {
                let Some(Ok(rows)) = self.lists.get(page).and_then(|l| l.rows.as_ref()) else { continue };
                let rows = rows.clone();
                ui.horizontal(|ui| {
                    title(ui, page.title());
                    if q.text.is_empty() {
                        ui.label(RichText::new(format!("newest of {all}")).weak());
                    } else if ui.link(format!("{all} found")).on_hover_text("Open this list with the search").clicked() {
                        all_of = Some(*page);
                    }
                });
                ui.add_space(4.0);
                let n = cols * 2 + MOST.next_multiple_of(cols) * self.search.more.get(&(*page, false)).unwrap_or(&0);
                let show = &best[..n.min(best.len())];
                for line in show.chunks(cols) {
                    ui.horizontal(|ui| {
                        for i in line {
                            let r = &rows[*i as usize];
                            let mut below = r.id.to_string();
                            if let Some(d) = r.date.filter(|_| newest) {
                                below += &format!("  {}", crate::core::day(d));
                            }
                            for t in [&r.note, &r.internal] {
                                if !t.is_empty() && t != r.title() {
                                    below += &format!("  {t}");
                                }
                            }
                            if self.tile(ui, Some(*page), &page.key(), r.id, &label_of(*page, r), &below) {
                                open = Some((*page, r.id));
                            }
                        }
                    });
                }
                if show.len() < best.len() && ui.button("Show more").clicked() {
                    more = Some((*page, false));
                }
                ui.add_space(12.0);
            }
            for (kind, r) in deep.iter().flat_map(|d| &d.found).flatten() {
                let page = Page::Data(*kind);
                let (list, all) = match r {
                    Ok((_, 0)) => continue,
                    Ok(r) => r,
                    Err(e) => {
                        ui.colored_label(ui.visuals().error_fg_color, format!("{}: {e:#}", page.title()));
                        continue;
                    }
                };
                ui.horizontal(|ui| {
                    title(ui, &format!("Inside {}", page.title()));
                    let first = if *all > list.len() { format!(", first {} kept", list.len()) } else { String::new() };
                    ui.label(RichText::new(format!("{all} found{first}")).weak());
                });
                ui.add_space(4.0);
                let n = cols * 2 + MOST * self.search.more.get(&(page, true)).unwrap_or(&0);
                let show = &list[..n.min(list.len())];
                for line in show.chunks(cols) {
                    ui.horizontal(|ui| {
                        for x in line {
                            let name = if x.title.is_empty() { format!("{} {}", page.single(), x.id) } else { x.title.clone() };
                            if self.tile(ui, Some(page), &page.key(), x.id, &name, &x.place) {
                                open = Some((page, x.id));
                            }
                        }
                    });
                }
                if show.len() < list.len() && ui.button("Show more").clicked() {
                    more = Some((page, true));
                }
                ui.add_space(12.0);
            }
            let found = !hits.is_empty() || deep.iter().flat_map(|d| &d.found).flatten().any(|(_, r)| r.as_ref().is_ok_and(|r| r.1 > 0));
            if !found && loaded == count && deep.as_ref().is_none_or(|d| d.found.is_some()) {
                ui.label(if self.search.inside { "Nothing found." } else { "Nothing found by name. \"Also look inside\" searches descriptions and other properties too." });
            }
            for p in Page::lists() {
                if let Some(Err(e)) = self.lists.get(&p).and_then(|l| l.rows.as_ref()) {
                    ui.colored_label(ui.visuals().error_fg_color, format!("{} cannot be searched: {e:#}", p.title()));
                }
            }
        });
        if enter {
            let best = hits.iter().min_by_key(|h| h.2);
            open = best.and_then(|(p, b, ..)| Some((*p, self.lists.get(p)?.rows.as_ref()?.as_ref().ok()?[b[0] as usize].id))).or(open);
        }
        self.search.hits = hits;
        self.search.deep = deep;
        if let Some(m) = more {
            *self.search.more.entry(m).or_default() += 1;
        }
        if let Some((p, id)) = open {
            self.go(p, Some(id));
        } else if let Some(p) = all_of {
            let l = self.lists.entry(p).or_default();
            l.find = self.search.find.trim().into();
            l.picked.clear();
            (l.hide_missing, l.only_favorites, l.selected) = (false, false, None);
            self.go(p, None);
        }
    }
}
