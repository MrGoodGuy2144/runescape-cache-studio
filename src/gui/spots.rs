//! The list under a selected thing with every place in the world where it is.
use super::work::Task;
use super::{App, Page};
use crate::cache::{Cache, Kind};
use crate::places::{self, Places};
use crate::routes::Place;
use anyhow::Result;
use eframe::egui::{self, RichText, Sense, vec2};
use std::sync::Arc;

#[derive(Default)]
pub struct Spots {
    /// Shown in place of the properties.
    pub open: bool,
    world: Option<Arc<Places>>,
    task: Option<(Key, Task<Result<(Arc<Places>, List)>>)>,
    pub list: Option<(Key, Result<List>)>,
}
type Key = (Kind, u32);
pub struct List {
    /// Each place with its name, by name.
    pub rows: Vec<(Place, String)>,
    wiki: usize,
}
impl Spots {
    pub fn busy(&self) -> bool {
        self.task.is_some()
    }
    /// Forgets everything, for another cache.
    pub fn reset(&mut self) {
        *self = Self { open: self.open, ..Default::default() };
    }
    pub fn has(page: Page) -> bool {
        matches!(page, Page::Data(k) if places::has(k))
    }
    pub fn of(&self, page: Page, id: u32) -> Option<&List> {
        self.list.as_ref().filter(|l| Page::Data(l.0.0) == page && l.0.1 == id)?.1.as_ref().ok()
    }
    fn update(&mut self, ctx: &egui::Context, cache: &Arc<Cache>, key: Key) {
        if let Some(r) = self.task.as_ref().and_then(|t| t.1.poll()) {
            let done = self.task.take().unwrap().0;
            let r = r.unwrap_or_else(|_| Err(anyhow::anyhow!("an internal error stopped this")));
            self.list = Some((done, r.map(|(w, l)| {
                self.world = Some(w);
                l
            })));
        }
        // For objects the whole world is read, so only when someone wants to see it.
        let wanted = self.open || key.0 != Kind::Object;
        if wanted && self.task.is_none() && self.list.as_ref().is_none_or(|l| l.0 != key) {
            let (c, world) = (cache.clone(), self.world.clone());
            self.task = Some((key, Task::new(ctx, move || {
                let w = world.map_or_else(|| Places::new(&c).map(Arc::new), Ok)?;
                let f = w.of(&c, key.0, key.1)?;
                let mut rows: Vec<_> = f.at.iter().map(|p| (*p, w.name(*p).to_string())).collect();
                rows.sort_by(|a, b| (&a.1, a.0).cmp(&(&b.1, b.0)));
                Ok((w, List { rows, wiki: f.wiki }))
            })));
        }
    }
}

impl App {
    /// The tab with the number of places, once that is known.
    pub(super) fn spots_tab(&mut self, ui: &mut egui::Ui, page: Page, id: u32, cache: &Arc<Cache>) {
        let Page::Data(kind) = page else { return };
        if !Spots::has(page) {
            return;
        }
        self.spots.update(ui.ctx(), cache, (kind, id));
        let text = self.spots.of(page, id).map_or("On the map".into(), |l| format!("On the map {}", l.rows.len()));
        let on = self.spots.open;
        if ui.selectable_label(on, text).on_hover_text("Every known place in the world where it is").clicked() {
            self.spots.open = true;
            self.users.open = false;
        }
    }

    pub(super) fn spots_list(&mut self, ui: &mut egui::Ui, page: Page, id: u32, title: &str, find: &mut String) {
        let key_of = |k: Kind| Page::Data(k) == page;
        let list = match &self.spots.list {
            Some((k, r)) if key_of(k.0) && k.1 == id => r,
            _ => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Looking through the world");
                });
                return;
            }
        };
        let list = match list {
            Ok(l) => l,
            Err(e) => {
                ui.colored_label(ui.visuals().error_fg_color, format!("{e:#}"));
                return;
            }
        };
        if list.rows.is_empty() {
            ui.label(RichText::new(match page {
                Page::Data(Kind::Object) => "It does not stand anywhere on the map. The game can still put it there while it runs.",
                Page::Data(Kind::Quest) => "The game's files do not say where it starts",
                Page::Data(Kind::Item) => "No place is known where it lies on the ground",
                _ => "No place is known. The game's server decides where people and monsters are, and the RuneScape Wiki has not noted this one.",
            }).weak());
            return;
        }
        let from = match (page, list.wiki) {
            (Page::Data(Kind::Quest), _) => "Where it starts, from the game's files",
            (_, 0) => "From the game's files",
            (_, n) if n == list.rows.len() => "From the RuneScape Wiki",
            _ => "From the game's files and the RuneScape Wiki",
        };
        let words = find.trim().to_lowercase();
        let shown: Vec<&(Place, String)> = list.rows.iter().filter(|r| words.is_empty() || r.1.to_lowercase().contains(&words)).collect();
        let mut go = None;
        ui.horizontal(|ui| {
            if ui.add_enabled(!shown.is_empty(), egui::Button::new("Show all on the map")).clicked() {
                go = Some(None);
            }
            ui.add(egui::Label::new(RichText::new(from).weak()).truncate());
        });
        if list.rows.len() > 12 {
            ui.add(egui::TextEdit::singleline(find).hint_text("Search in these places").desired_width(f32::INFINITY));
        }
        if shown.is_empty() {
            ui.label(RichText::new("Nothing matches this search").weak());
        }
        egui::ScrollArea::vertical().id_salt(("places", page, id)).auto_shrink([false, false]).show_rows(ui, 26.0, shown.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for ((x, y, level), name) in &shown[range] {
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
                let v = ui.visuals().clone();
                if resp.hovered() {
                    ui.painter().rect_filled(r, 4.0, v.faint_bg_color);
                }
                let p = ui.painter_at(r);
                let c = if resp.hovered() { v.hyperlink_color } else { v.text_color() };
                p.text(r.left_center() + vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(13.5), c);
                let at = if *level == 0 { format!("{x}, {y}") } else { format!("{x}, {y}, floor {level}") };
                p.text(r.right_center() - vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, at, egui::FontId::proportional(12.0), v.weak_text_color());
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Show it on the map").clicked() {
                    go = Some(Some((*x, *y, *level)));
                }
            }
        });
        if let Some(first) = go {
            let all = shown.iter().map(|r| r.0).collect();
            self.show_places(title.into(), all, first);
        }
    }
}
