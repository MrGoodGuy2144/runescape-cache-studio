//! What each page shows.
use super::detail::{self, Data, Detail};
use super::work::{self, Task};
use super::{ACCENT, App, Folder, List, Order, Page, stage};
use crate::cache::{Cache, Kind, Row, groups};
use crate::core::{guess_ext, index_name};
use crate::export::{self, Behind, GifLook, GifQuality, PictureKind, PictureLook, Sound, What};
use crate::history::{self, Change};
use crate::search::Query;
use crate::source::*;
use eframe::egui::{self, Color32, RichText, Sense, vec2};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

pub struct ExportForm {
    pub choice: usize,
    pub parts: [bool; 7],
    csv: bool,
    pub ids: String,
    raw: u8,
    pub download: bool,
    /// Folder, time asked, free bytes.
    free: Option<(PathBuf, f64, Option<u64>)>,
}
impl Default for ExportForm {
    fn default() -> Self {
        Self { choice: 0, parts: [true; 7], csv: false, ids: String::new(), raw: 2, download: false, free: None }
    }
}

fn card<R>(ui: &mut egui::Ui, f: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let fill = ui.visuals().faint_bg_color;
    egui::Frame::new().fill(fill).corner_radius(10).inner_margin(14.0).show(ui, f).inner
}
pub(super) fn title(ui: &mut egui::Ui, t: &str) {
    ui.label(RichText::new(t).size(16.0).strong());
}

pub(super) fn label_of(page: Page, row: &Row) -> String {
    if row.title() == "(no name)" { page.nameless(row.id) } else { row.title().to_string() }
}
/// A star that can be clicked. Empty ones are only shown when asked.
pub(super) fn star(ui: &mut egui::Ui, at: egui::Pos2, id: egui::Id, on: bool, show: bool) -> bool {
    let r = ui.interact(egui::Rect::from_center_size(at, vec2(26.0, 26.0)), id.with("star"), Sense::click());
    if on || show || r.hovered() {
        let c = if on || r.hovered() { ACCENT } else { ui.visuals().weak_text_color() };
        ui.painter().text(at, egui::Align2::CENTER_CENTER, if on { "★" } else { "☆" }, egui::FontId::proportional(17.0), c);
    }
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, "Favorite"));
    r.on_hover_text(if on { "Remove from favorites" } else { "Add to favorites" }).clicked()
}
/// Rough size of a full export in GB, measured on the cache of December 2026.
/// The game itself keeps only the music that was played; with downloads it is all of it.
fn sizes(f: Sound, download: bool) -> [f32; 7] {
    let k = match f {
        Sound::Ogg => 1.0,
        Sound::Flac => 4.5,
        Sound::Wav => 8.5,
    };
    [0.2, if download { 9.0 } else { 0.1 } * k, 0.1 * k, 27.0, 4.3, 3.1, 0.2]
}

/// The picture of an interface; its parts can be clicked.
fn interface_view(ui: &mut egui::Ui, d: &mut Detail) {
    let Some(Ok(data)) = &d.data else { return };
    d.frame = d.frame.min(data.parts.len() - 1);
    let t = &d.textures[d.frame];
    let h = (ui.available_height() * 0.6).max(140.0);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    checker(ui, r);
    let s = t.resolution_vec2();
    let k = ((r.width() - 16.0) / s.x).min((r.height() - 16.0) / s.y).min(2.0);
    let k = if k > 1.0 { k.floor() } else { k };
    let at = egui::Rect::from_center_size(r.center(), s * k);
    let p = ui.painter_at(r);
    p.image(t.id(), at, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
    let now = &data.parts[d.frame];
    let frame = |id: u32, c: Color32| {
        if let Some((_, a)) = now.places.iter().find(|x| x.0 == id) {
            let on = |x: i32, y: i32| at.min + vec2(x as f32, y as f32) * k;
            p.rect_stroke(egui::Rect::from_min_max(on(a[0], a[1]), on(a[2], a[3])), 0.0, egui::Stroke::new(1.5, c), egui::StrokeKind::Outside);
        }
    };
    if let Some(id) = d.part {
        frame(id, ACCENT);
    }
    if let Some(m) = resp.hover_pos() {
        let m = (m - at.min) / k;
        let below = now.at(m.x.floor() as i32, m.y.floor() as i32);
        if let Some(id) = below.first() {
            frame(*id, Color32::from_white_alpha(150));
        }
        if resp.clicked() {
            // Again at the same place: what is behind it.
            d.part = match d.part.and_then(|p| below.iter().position(|b| *b == p)) {
                Some(i) => below.get(i + 1).copied(),
                None => below.first().copied(),
            };
        }
    }
    ui.horizontal_wrapped(|ui| {
        if data.parts.len() > 1 {
            let mut all = d.frame == 1;
            if ui.checkbox(&mut all, "Hidden parts").on_hover_text("Also shows what the game only shows at certain moments").changed() {
                d.frame = all as usize;
            }
        }
        match d.part {
            Some(p) => {
                ui.label(format!("Part {p}"));
                if ui.button("Show all parts").clicked() {
                    d.part = None;
                }
            }
            None => drop(ui.label(RichText::new("Click something in the picture to see what it is").weak())),
        }
    });
}

impl App {
    pub(super) fn content(&mut self, ui: &mut egui::Ui) {
        match self.page {
            Page::Settings => return self.settings_page(ui),
            Page::Home => return self.home(ui),
            Page::Favorites => return self.favorites_page(ui),
            _ => {}
        }
        let Some(cache) = self.cache.clone() else { return self.home(ui) };
        if self.page.desktop_only() {
            ui.horizontal(|ui| self.header(ui));
            ui.add_space(8.0);
            ui.label("This part needs the program on your computer, because it works with folders there.");
            ui.hyperlink_to("Download it from GitHub", crate::update::PAGE);
            return;
        }
        match self.page {
            Page::Compare => self.compare(ui, cache),
            Page::Export => self.export_page(ui, cache),
            Page::Search => self.search_page(ui, cache),
            Page::Dress => self.dress_page(ui, cache),
            Page::Pair => self.pair_page(ui, &cache),
            Page::Map => self.map_page(ui, &cache),
            Page::Scenes => self.scene_page(ui, &cache),
            Page::Anvil => self.anvil_page(ui, &cache),
            _ => self.browse(ui, cache),
        }
    }

    /// The things opened before as a menu, each once and the nearest first; pages without one are
    /// left out. Returns how many steps away the clicked one is.
    fn trail(&mut self, ui: &mut egui::Ui, back: bool) -> usize {
        let mut seen = std::collections::HashSet::from([(self.page, self.selected())]);
        let all = if back { &self.back } else { &self.forward }.iter().rev().enumerate();
        let list: Vec<_> = all.filter_map(|(i, (p, id))| Some((i, *p, (*id)?)).filter(|_| seen.insert((*p, *id)))).take(50).collect();
        let mut steps = 0;
        if list.is_empty() {
            ui.label(RichText::new("Nothing was opened here").weak());
            return 0;
        }
        ui.set_width(330.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().max_height(480.0).show(ui, |ui| {
            for (i, page, id) in list {
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
                if !ui.is_rect_visible(r) {
                    continue;
                }
                let name = self.name_of(page, id);
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
                let v = ui.visuals().clone();
                if resp.hovered() {
                    ui.painter().rect_filled(r, 6.0, v.widgets.hovered.weak_bg_fill);
                }
                if page.has_thumbs() {
                    self.thumb(ui, page, id, egui::Rect::from_center_size(egui::pos2(r.left() + 17.0, r.center().y), vec2(26.0, 26.0)));
                }
                let end = ui.painter().text(egui::pos2(r.right() - 8.0, r.center().y), egui::Align2::RIGHT_CENTER, page.title(), egui::FontId::proportional(11.0), v.weak_text_color()).left() - 8.0;
                let x = r.left() + 36.0;
                let mut job = egui::text::LayoutJob::simple_singleline(name, egui::FontId::proportional(14.0), v.text_color());
                job.wrap = egui::text::TextWrapping::truncate_at_width(end - x);
                let g = ui.painter().layout_job(job);
                ui.painter().galley(egui::pos2(x, r.center().y - g.size().y / 2.0), g, v.text_color());
                if resp.clicked() {
                    steps = i + 1;
                    ui.close();
                }
            }
        });
        steps
    }
    fn name_of(&self, page: Page, id: u32) -> String {
        if page == Page::Map {
            let (x, y, level) = super::map::unpack(id);
            return if level == 0 { format!("{x}, {y}") } else { format!("{x}, {y}, floor {level}") };
        }
        let rows = self.lists.get(&page).and_then(|l| l.rows.as_ref()).and_then(|r| r.as_ref().ok());
        // Most lists are in the order of their numbers.
        let row = rows.and_then(|r| r.binary_search_by_key(&id, |r| r.id).ok().map(|i| &r[i]).or_else(|| r.iter().find(|r| r.id == id)));
        row.map_or_else(|| page.nameless(id), |r| label_of(page, r))
    }

    pub(super) fn header(&mut self, ui: &mut egui::Ui) {
        for (back, sign, tip) in [(true, "⬅", "Back (Alt+Left)"), (false, "➡", "Forward (Alt+Right)")] {
            let any = !if back { &self.back } else { &self.forward }.is_empty();
            let r = ui.add_enabled(any, egui::Button::new(sign)).on_hover_text(format!("{tip}\nRight-click for what was opened"));
            if r.clicked() {
                self.step(back, 1);
            }
            let mut steps = 0;
            r.context_menu(|ui| steps = self.trail(ui, back));
            if steps > 0 {
                self.step(back, steps);
            }
        }
        ui.heading(self.page.title());
    }

    // ----------------------------------------------------------------- lists

    /// Start loading a list; false when that has been done already.
    pub(super) fn load(&mut self, page: Page, cache: &Arc<Cache>) -> bool {
        // The website cannot download what is missing, so nothing else can be played there.
        let whole = !(crate::sys::WEB && matches!(page, Page::Music | Page::Sounds));
        let l = self.lists.entry(page).or_insert_with(|| super::List { hide_missing: !whole, ..Default::default() });
        if l.rows.is_some() || l.task.is_some() {
            return false;
        }
        let cache = cache.clone();
        l.task = Some(Task::new(&self.ctx, move || {
            let rows = page.rows(&cache)?;
            let g = groups(&rows);
            Ok((rows, g))
        }));
        true
    }

    fn browse(&mut self, ui: &mut egui::Ui, cache: Arc<Cache>) {
        let page = self.page;
        let ctx = ui.ctx().clone();
        self.load(page, &cache);
        // The large view hides the list. Things without a 3D model still show it.
        let has_view = |d: &Detail| d.data.as_ref().is_none_or(|x| matches!(x, Ok(Data { scene: Some(Ok(_)), .. })));
        if self.large && self.detail.as_ref().is_some_and(has_view) {
            ui.horizontal(|ui| self.header(ui));
            self.detail_side(ui);
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.large = false;
            }
            return;
        }
        ui.horizontal(|ui| {
            self.header(ui);
            if let Page::Files(i) = page {
                let mut to = i;
                egui::ComboBox::from_id_salt("index").width(230.0).height(500.0).selected_text(format!("{i}  {}", index_name(i))).show_ui(ui, |ui| {
                    if let Some(Ok(info)) = &self.info {
                        for (n, _, _) in info {
                            ui.selectable_value(&mut to, *n, format!("{n}  {}", index_name(*n)));
                        }
                    }
                });
                if to != i {
                    self.go(Page::Files(to), None);
                }
            }
            let l = self.lists.entry(page).or_default();
            let find = egui::TextEdit::singleline(&mut l.find).hint_text("Search name or number (Ctrl+F)").desired_width(280.0);
            let r = ui.add(find);
            if std::mem::take(&mut self.focus_find) {
                r.request_focus();
            }
            if !l.find.is_empty() && ui.button("✖").on_hover_text("Clear").clicked() {
                l.find.clear();
            }
            ui.toggle_value(&mut l.only_favorites, "★").on_hover_text("Only favorites");
            if let Some(Ok(rows)) = &l.rows {
                if rows.iter().any(|r| r.note == "not downloaded") {
                    ui.checkbox(&mut l.hide_missing, "Only what is on this computer");
                }
                ui.label(RichText::new(format!("{} of {}", l.shown.len(), rows.len())).weak());
            }
        });
        self.filters(ui);
        if page == Page::Music {
            self.playlist_bar(ui);
            // The export page was opened.
            if self.page != page {
                return;
            }
        }
        let chosen = if page == Page::Music { self.chosen_tracks() } else { None };
        ui.add_space(6.0);
        let l = self.lists.get_mut(&page).unwrap();
        let rows = match &l.rows {
            None => {
                ui.centered_and_justified(|ui| ui.spinner());
                return;
            }
            Some(Err(e)) => {
                let t = format!("{e:#}");
                ui.colored_label(ui.visuals().error_fg_color, t);
                return;
            }
            Some(Ok(r)) => r.clone(),
        };
        let want = (l.find.trim().to_lowercase(), l.hide_missing, l.picked.clone(), l.only_favorites.then(|| self.settings.favorites.ids(&page.key())), l.order, chosen);
        if l.applied.as_ref() != Some(&want) {
            let q = Query::new(&want.0);
            let number = want.0.parse::<u32>().ok();
            let hit = |r: &Row| {
                (!want.1 || r.note != "not downloaded")
                    && want.3.as_ref().is_none_or(|f| f.binary_search(&r.id).is_ok())
                    && want.5.as_ref().is_none_or(|t| t.contains(&r.id))
                    && want.2.iter().all(|(g, n)| r.tags.iter().any(|t| t.group == *g && t.name == *n))
                    && q.fits(r)
            };
            l.shown = rows.iter().enumerate().filter(|(_, r)| hit(r)).map(|(i, _)| i as u32).collect();
            want.4.sort(&mut l.shown, &rows);
            if let Some(t) = &want.5 {
                l.shown.sort_by_key(|i| t.iter().position(|t| *t == rows[*i as usize].id));
            }
            // An exact number or name comes first.
            let exact = l.shown.iter().position(|i| number == Some(rows[*i as usize].id));
            let exact = exact.or_else(|| l.shown.iter().position(|i| !want.0.is_empty() && rows[*i as usize].name.to_lowercase() == want.0));
            if let Some(e) = exact.filter(|_| want.4 == Order::Number) {
                l.shown[..=e].rotate_right(1);
            }
            l.applied = Some(want);
        }
        // Arrow keys walk through the list.
        if ctx.memory(|m| m.focused().is_none()) && !l.shown.is_empty() {
            let by = ctx.input(|i| i.key_pressed(egui::Key::ArrowDown) as i64 - i.key_pressed(egui::Key::ArrowUp) as i64);
            if by != 0 {
                let at = l.selected.and_then(|id| l.shown.iter().position(|i| rows[*i as usize].id == id));
                let to = at.map_or(0, |a| (a as i64 + by).clamp(0, l.shown.len() as i64 - 1) as usize);
                l.selected = Some(rows[l.shown[to] as usize].id);
                l.jump = true;
            }
        }
        if self.detail.is_some() {
            let w = ui.available_width();
            egui::Panel::right("detail")
                .resizable(true)
                .default_size((w * 0.46).max(380.0))
                .size_range(320.0..=(w - 260.0).max(330.0))
                .frame(egui::Frame::new().inner_margin(egui::Margin { left: 12, ..Default::default() }))
                .show(ui, |ui| self.detail_side(ui));
        }
        // A link, Back or Forward was clicked above: `rows` belongs to the page just left.
        if self.page != page {
            ctx.request_repaint();
            return;
        }
        egui::CentralPanel::no_frame().show(ui, |ui| if page.is_grid() { self.grid(ui, &rows) } else { self.rows(ui, &rows) });
    }

    /// One menu for each group of categories. They can be combined.
    fn filters(&mut self, ui: &mut egui::Ui) {
        let page = self.page;
        let Some(l) = self.lists.get_mut(&page) else { return };
        let List { groups, picked, find_group, applied, shown, rows, order, to_top, .. } = l;
        if groups.is_empty() {
            return;
        }
        let mut export = None;
        ui.horizontal_wrapped(|ui| {
            for (group, names) in groups.iter() {
                let now = picked.get(group).cloned();
                let label = now.as_ref().map_or(RichText::new(*group), |n| RichText::new(n).color(super::accent(ui)).strong());
                let menu = egui::ComboBox::from_id_salt((page, *group))
                    .selected_text(label)
                    .width(if names.len() > 60 { 150.0 } else { 110.0 })
                    .truncate()
                    .height(440.0)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
                let r = menu.show_ui(ui, |ui| {
                    ui.set_min_width(260.0);
                    if names.len() > 25 {
                        ui.add(egui::TextEdit::singleline(find_group).hint_text("Find a category").desired_width(f32::INFINITY));
                    }
                    let f = if names.len() > 25 { find_group.trim().to_lowercase() } else { String::new() };
                    if ui.selectable_label(now.is_none(), "All").clicked() {
                        picked.remove(group);
                        ui.close();
                    }
                    for (n, count) in names.iter().filter(|n| f.is_empty() || n.0.to_lowercase().contains(&f)) {
                        if ui.selectable_label(now.as_ref() == Some(n), format!("{n}  ({count})")).clicked() {
                            picked.insert(*group, n.clone());
                            ui.close();
                        }
                    }
                });
                if r.response.on_hover_text(format!("Filter by {}", group.to_lowercase())).clicked() {
                    find_group.clear();
                }
            }
            if page == Page::Data(Kind::Achievement) {
                let label = match Order::ALL.iter().find(|o| o.0 == *order) {
                    Some((o, name)) if *o != Order::Number => RichText::new(*name).color(super::accent(ui)).strong(),
                    _ => RichText::new("Sort by"),
                };
                let menu = egui::ComboBox::from_id_salt((page, "sort")).selected_text(label).width(110.0);
                let r = menu.show_ui(ui, |ui| {
                    for (o, name) in Order::ALL {
                        *to_top |= ui.selectable_value(order, o, name).changed();
                    }
                });
                r.response.on_hover_text("Order of this list");
            }
            if !picked.is_empty() {
                if ui.button("Clear filters").clicked() {
                    picked.clear();
                }
                if let (Some(Ok(rows)), Some(_)) = (rows.as_ref(), applied.as_ref()) {
                    if !shown.is_empty() && ui.button("Export these...").on_hover_text("Opens the export page with exactly the things listed here").clicked() {
                        export = Some(shown.iter().map(|i| rows[*i as usize].id).collect::<Vec<u32>>());
                    }
                }
            }
        });
        if let Some(ids) = export {
            let k = Kind::ALL.len();
            self.export.choice = match page {
                Page::Data(kind) => Kind::ALL.iter().position(|x| *x == kind).unwrap_or(0),
                Page::Transmogs => Kind::ALL.iter().position(|x| *x == Kind::Item).unwrap_or(0),
                Page::Music => k,
                Page::Sounds => k + 1,
                Page::Models => k + 2,
                Page::Sprites => k + 3,
                Page::Textures => k + 4,
                Page::Interfaces => k + 5,
                _ => return,
            };
            self.export.ids = ranges(ids);
            self.go(Page::Export, None);
        }
    }

    pub(super) fn thumb(&mut self, ui: &egui::Ui, page: Page, id: u32, r: egui::Rect) {
        match self.thumbs.as_mut().and_then(|t| t.get((page, id))) {
            Some(Some(t)) => {
                let s = t.resolution_vec2();
                let k = (r.width() / s.x).min(r.height() / s.y).min(if page == Page::Sprites { 2.0 } else { 9.0 });
                let at = egui::Rect::from_center_size(r.center(), s * k);
                let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                ui.painter().image(t.id(), at, uv, Color32::WHITE);
            }
            Some(None) => {}
            None => {
                ui.painter().circle_filled(r.center(), 2.0, ui.visuals().weak_text_color());
            }
        }
    }

    fn rows(&mut self, ui: &mut egui::Ui, rows: &[Row]) {
        let page = self.page;
        let h = if page.has_thumbs() { 46.0 } else { 38.0 };
        let l = self.lists.get_mut(&page).unwrap();
        let (n, selected) = (l.shown.len(), l.selected);
        if n == 0 {
            ui.centered_and_justified(|ui| ui.label(RichText::new(if l.only_favorites && l.find.is_empty() { "No favorites here yet. Click the star of something to add it." } else if page == Page::Music && self.playlist.is_some() && l.find.is_empty() { "This playlist is empty. Choose All music above, then right-click a track to add it." } else { "Nothing matches this search" }).weak()));
            return;
        }
        let mut area = egui::ScrollArea::vertical().id_salt(page).auto_shrink([false, false]);
        if std::mem::take(&mut l.to_top) {
            area = area.vertical_scroll_offset(0.0);
        }
        if std::mem::take(&mut l.jump) {
            if let Some(p) = selected.and_then(|id| l.shown.iter().position(|i| rows[*i as usize].id == id)) {
                let view = ui.available_height();
                let old = egui::scroll_area::State::load(ui.ctx(), ui.make_persistent_id(page)).map_or(-1e9, |s| s.clamped_offset().y);
                let y = p as f32 * h;
                if y < old || y + h > old + view {
                    area = area.vertical_scroll_offset((y - view * 0.4).max(0.0));
                }
            }
        }
        let playing = self.now.as_ref().filter(|n| n.0 == page).map(|n| n.1);
        let mut play = None;
        let key = page.key();
        ui.spacing_mut().item_spacing.y = 0.0;
        area.show_rows(ui, h, n, |ui, range| {
            for i in range {
                let row = &rows[self.lists[&page].shown[i] as usize];
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListItem, true, selected == Some(row.id), row.title()));
                let v = ui.visuals().clone();
                let box_ = r.shrink2(vec2(0.0, 1.0));
                if selected == Some(row.id) {
                    ui.painter().rect_filled(box_, 6.0, v.selection.bg_fill);
                } else if resp.hovered() {
                    ui.painter().rect_filled(box_, 6.0, v.faint_bg_color);
                }
                let mut x = r.left() + 10.0;
                if page.has_thumbs() {
                    self.thumb(ui, page, row.id, egui::Rect::from_center_size(egui::pos2(r.left() + 25.0, r.center().y), vec2(40.0, 40.0)));
                    x += 44.0;
                }
                if matches!(page, Page::Music | Page::Sounds) {
                    let b = egui::Rect::from_center_size(egui::pos2(r.left() + 20.0, r.center().y), vec2(30.0, 30.0));
                    let br = ui.interact(b, resp.id.with("play"), Sense::click());
                    let c = if playing == Some(row.id) || br.hovered() { ACCENT } else { v.weak_text_color() };
                    ui.painter().text(b.center(), egui::Align2::CENTER_CENTER, if playing == Some(row.id) { "🔊" } else { "▶" }, egui::FontId::proportional(15.0), c);
                    if br.clicked() || resp.double_clicked() {
                        play = Some((row.id, row.title().to_string()));
                    }
                    x += 30.0;
                }
                let right = ui.painter().text(egui::pos2(r.right() - 34.0, r.center().y - 7.0), egui::Align2::RIGHT_CENTER, row.id, egui::FontId::proportional(12.0), v.weak_text_color());
                let note = ui.painter().text(egui::pos2(r.right() - 34.0, r.center().y + 9.0), egui::Align2::RIGHT_CENTER, &row.note, egui::FontId::proportional(11.0), v.weak_text_color());
                let clip = egui::Rect::from_min_max(egui::pos2(x, r.top()), egui::pos2(right.left().min(note.left()) - 8.0, r.bottom()));
                let p = ui.painter_at(clip);
                let sub = !row.internal.is_empty() && !row.name.is_empty();
                let unnamed = row.title() == "(no name)";
                let label = label_of(page, row);
                let col = if unnamed { v.weak_text_color() } else { v.text_color() };
                p.text(egui::pos2(x, r.center().y - if sub { 8.0 } else { 0.0 }), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(14.5), col);
                if sub {
                    p.text(egui::pos2(x, r.center().y + 9.0), egui::Align2::LEFT_CENTER, &row.internal, egui::FontId::proportional(11.0), v.weak_text_color());
                }
                self.wiki_menu(&resp, page, row.id, row.title());
                let on = self.settings.favorites.has(&key, row.id);
                if star(ui, egui::pos2(r.right() - 16.0, r.center().y), resp.id, on, resp.hovered() || selected == Some(row.id)) {
                    self.settings.favorites.toggle(&key, row.id, &label_of(page, row));
                } else if resp.clicked() {
                    self.pick(row.id);
                }
            }
        });
        if let Some((id, t)) = play {
            self.now_playlist = self.playlist.filter(|_| page == Page::Music);
            self.play(page, id, t);
        }
    }

    fn grid(&mut self, ui: &mut egui::Ui, rows: &[Row]) {
        let page = self.page;
        let size = vec2(118.0, 146.0);
        let cols = ((ui.available_width() - 12.0) / size.x).floor().max(1.0) as usize;
        let l = self.lists.get_mut(&page).unwrap();
        let (n, selected) = (l.shown.len(), l.selected);
        if n == 0 {
            ui.centered_and_justified(|ui| ui.label(RichText::new(if l.only_favorites && l.find.is_empty() { "No favorites here yet. Click the star of something to add it." } else { "Nothing matches this search" }).weak()));
            return;
        }
        let mut area = egui::ScrollArea::vertical().id_salt(page).auto_shrink([false, false]);
        if std::mem::take(&mut l.jump) {
            if let Some(p) = selected.and_then(|id| l.shown.iter().position(|i| rows[*i as usize].id == id)) {
                area = area.vertical_scroll_offset(((p / cols) as f32 * size.y - ui.available_height() * 0.3).max(0.0));
            }
        }
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let key = page.key();
        area.show_rows(ui, size.y, n.div_ceil(cols), |ui, range| {
            for line in range {
                ui.horizontal(|ui| {
                    for i in line * cols..((line + 1) * cols).min(n) {
                        let row = &rows[self.lists[&page].shown[i] as usize];
                        let (r, resp) = ui.allocate_exact_size(size, Sense::click());
                        let r = r.shrink(4.0);
                        let v = ui.visuals().clone();
                        let fill = if selected == Some(row.id) {
                            v.selection.bg_fill
                        } else if resp.hovered() {
                            v.widgets.hovered.weak_bg_fill
                        } else {
                            v.faint_bg_color
                        };
                        ui.painter().rect_filled(r, 8.0, fill);
                        let pic = egui::Rect::from_min_size(r.min + vec2(7.0, 6.0), vec2(r.width() - 14.0, 84.0));
                        self.thumb(ui, page, row.id, pic);
                        let p = ui.painter_at(r.shrink2(vec2(6.0, 0.0)));
                        let mid = r.center().x;
                        if row.internal.is_empty() {
                            p.text(egui::pos2(mid, r.bottom() - 16.0), egui::Align2::CENTER_CENTER, row.id, egui::FontId::proportional(13.0), v.text_color());
                        } else {
                            // Up to two lines, broken anywhere, because these names have no spaces.
                            let mut job = egui::text::LayoutJob::simple(row.internal.clone(), egui::FontId::proportional(10.5), v.text_color(), r.width() - 10.0);
                            job.wrap.max_rows = 2;
                            job.wrap.break_anywhere = true;
                            job.halign = egui::Align::Center;
                            let g = p.layout_job(job);
                            p.galley(egui::pos2(mid, r.bottom() - 47.0), g, v.text_color());
                            p.text(egui::pos2(mid, r.bottom() - 11.0), egui::Align2::CENTER_CENTER, row.id, egui::FontId::proportional(11.0), v.weak_text_color());
                        }
                        let on = self.settings.favorites.has(&key, row.id);
                        if star(ui, r.right_top() + vec2(-14.0, 14.0), resp.id, on, resp.hovered() || selected == Some(row.id)) {
                            self.settings.favorites.toggle(&key, row.id, &label_of(page, row));
                        } else if resp.clicked() {
                            self.pick(row.id);
                        }
                        if !row.internal.is_empty() {
                            resp.on_hover_text(&row.internal);
                        }
                    }
                });
            }
        });
    }

    // ---------------------------------------------------------------- detail

    fn detail_side(&mut self, ui: &mut egui::Ui) {
        // Taken out so that buttons can use the rest of the app meanwhile.
        let Some(mut d) = self.detail.take() else { return };
        let go = self.detail_body(ui, &mut d);
        self.detail = Some(d);
        if let Some((p, id)) = go {
            self.go(p, Some(id));
        }
    }

    fn detail_body(&mut self, ui: &mut egui::Ui, d: &mut Detail) -> Option<(Page, u32)> {
        let (page, id) = (d.page, d.id);
        let data = match &d.data {
            None => {
                ui.centered_and_justified(|ui| ui.spinner());
                return None;
            }
            Some(Err(e)) => {
                let t = format!("{e:#}");
                ui.heading(format!("{} {id}", page.single()));
                ui.colored_label(ui.visuals().error_fg_color, t);
                if !self.settings.download && self.cache.as_ref().is_some_and(|c| c.live.is_some()) {
                    ui.label("Downloading missing files is turned off in the settings.");
                }
                return None;
            }
            Some(Ok(x)) => x,
        };
        ui.horizontal(|ui| {
            let key = page.key();
            let on = self.settings.favorites.has(&key, id);
            let t = RichText::new(if on { "★" } else { "☆" }).size(19.0).color(if on { ACCENT } else { ui.visuals().weak_text_color() });
            if ui.add(egui::Button::new(t).frame(false)).on_hover_text(if on { "Remove from favorites" } else { "Add to favorites" }).clicked() {
                self.settings.favorites.toggle(&key, id, &data.title);
            }
            ui.add(egui::Label::new(RichText::new(&data.title).size(20.0).strong()).truncate());
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} {id}", page.single())).weak());
            if !data.internal.is_empty() && data.internal != data.title {
                ui.add(egui::Label::new(RichText::new(&data.internal).weak().size(12.0)).truncate().selectable(true));
            }
        });
        let cache = self.cache.clone()?;
        let name = |ext: &str| export::file_name(id, if data.internal.is_empty() { &data.title } else { &data.internal }, ext);
        ui.horizontal_wrapped(|ui| {
            if matches!(page, Page::Music | Page::Sounds) {
                if ui.button(RichText::new("▶  Play").color(super::accent(ui)).strong()).clicked() {
                    self.now_playlist = None;
                    self.play(page, id, data.title.clone());
                }
                if page == Page::Music {
                    self.playlist_menu(ui, id);
                }
                for f in Sound::ALL {
                    if ui.button(format!("Save {}", f.ext().to_uppercase())).on_hover_text(f.label()).clicked() {
                        let (c, t) = (cache.clone(), data.title.clone());
                        let n = if page == Page::Music { format!("{}.{}", export::safe_name(&data.title), f.ext()) } else { name(f.ext()) };
                        self.save_file(n, move |_| export::sound_file(&c, page.index(), id, &t, f));
                    }
                }
            }
            if let Some(Ok(_)) = &data.scene {
                let t = if self.large { "Smaller view" } else { "Large view" };
                if ui.button(t).on_hover_text("Esc also closes the large view").clicked() {
                    self.large = !self.large;
                }
            }
            if let Some(i) = data.whole.as_ref().filter(|_| d.whole).map(|w| &w.img).or(data.images.get(d.frame)) {
                if ui.button("Save PNG").clicked() {
                    let i = i.clone();
                    let n = if d.whole { name("png").replace(".png", " (whole).png") } else { name("png") };
                    self.save_file(n, move |_| i.png());
                }
            }
            if page == Page::Data(Kind::Item) && data.looks_worn && ui.button("Put on").on_hover_text("Show it on a character in the model viewer").clicked() {
                self.try_on(id);
            }
            if let Some(url) = &data.wiki {
                let r = ui.button("Wiki").on_hover_text(format!("Open its page on the RuneScape Wiki in your browser; right-click to copy the link\n{url}"));
                if r.clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
                self.wiki_menu(&r, page, id, &data.title);
            }
            if super::pair::Pair::has(page) {
                let tip = if matches!(self.pair.what, [Some(_), None]) { "Put it next to the one you chose before" } else { "Put it next to something else" };
                if ui.button("Compare").on_hover_text(tip).clicked() {
                    self.compare_with(page, id);
                }
            }
            if let Some(s) = super::kit::source_of(page, id).filter(|_| matches!(data.scene, Some(Ok(_)))) {
                self.kit_buttons(ui, &s, &data.title);
            }
            if !data.json.is_empty() && ui.button("Copy JSON").clicked() {
                ui.ctx().copy_text(data.json.clone());
                self.say("Copied", false);
            }
            if let Some((n, e)) = data.files.get(d.entry) {
                if ui.button("Save this file").clicked() {
                    let (e, n) = (e.clone(), format!("{}-{id}-{n}.{}", page.index(), guess_ext(e)));
                    self.save_file(n, move |_| Ok(e));
                }
            }
        });
        ui.add_space(4.0);
        match &data.scene {
            Some(Ok(_)) => {
                let h = if self.large { d.viewer.room(ui.available_height()) } else { (ui.available_height() * 0.5).clamp(160.0, 900.0) };
                if let Some(what) = d.viewer.ui(ui, &cache, page, id, &mut d.view, h, &mut self.stage, &mut self.settings) {
                    let c = ui.visuals().extreme_bg_color;
                    if let Some((ext, make)) = d.viewer.save(&cache, page, id, &d.view, [c.r(), c.g(), c.b()], self.stage.backdrop.clone(), &self.settings, what) {
                        self.save_file(name(ext), make);
                    }
                }
                if self.large {
                    return None;
                }
            }
            Some(Err(e)) => {
                ui.label(RichText::new(format!("No 3D view: {e:#}")).weak());
            }
            None => {}
        }
        if !data.parts.is_empty() {
            interface_view(ui, d);
            let data = d.data.as_ref()?.as_ref().ok()?;
            self.users_tabs(ui, page, id, &cache);
            if self.users.open && super::users::Users::has(page) {
                return self.users_list(ui, page, id, &cache, &mut d.find);
            }
            // Only the clicked part, or everything.
            let about = d.part.and_then(|p| data.about.get(&p)).map(|r| &data.lines[r.clone()]);
            if about.is_none() {
                ui.add(egui::TextEdit::singleline(&mut d.find).hint_text("Search in the parts").desired_width(f32::INFINITY));
            }
            return detail::lines(ui, about.unwrap_or(&data.lines), if about.is_some() { "" } else { &d.find });
        }
        if !d.textures.is_empty() {
            d.frame = d.frame.min(d.textures.len() - 1);
            let t = d.whole_texture.as_ref().filter(|_| d.whole).unwrap_or(&d.textures[d.frame]);
            let small = matches!(page, Page::Data(_));
            let h = if small { 90.0 } else { (ui.available_height() * 0.6).max(140.0) };
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
            checker(ui, r);
            let s = t.resolution_vec2();
            let k = ((r.width() - 16.0) / s.x).min((r.height() - 16.0) / s.y).min(4.0);
            let k = if k > 1.0 { k.floor() } else { k };
            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            ui.painter_at(r).image(t.id(), egui::Rect::from_center_size(r.center(), s * k), uv, Color32::WHITE);
            if let Some(w) = &data.whole {
                ui.horizontal_wrapped(|ui| {
                    let t = if d.whole { "Show only this piece" } else { "Show whole picture" };
                    if ui.button(t).on_hover_text("This sprite is a piece of a larger picture. The program puts the pieces together by their names and edges.").clicked() {
                        d.whole = !d.whole;
                        let most = ui.input(|i| i.max_texture_side).min(8192);
                        d.whole_texture.get_or_insert_with(|| work::to_texture(ui.ctx(), "whole", &w.img.clone().shrink_to(most)));
                    }
                    let size = if w.frame { "a frame that can have any size".into() } else { format!("{} x {} pixels", w.img.w, w.img.h) };
                    ui.label(RichText::new(format!("{} pieces, {size}", w.parts.len())).weak());
                });
            }
            if d.textures.len() > 1 {
                ui.horizontal(|ui| {
                    ui.label("Picture");
                    ui.add(egui::Slider::new(&mut d.frame, 0..=d.textures.len() - 1));
                });
            }
        }
        if !data.files.is_empty() {
            d.entry = d.entry.min(data.files.len() - 1);
            detail_table(ui, &data.lines);
            if data.files.len() > 1 {
                let e = &data.files[d.entry];
                egui::ComboBox::from_label("part").width(260.0).height(400.0).selected_text(detail::entry_label(e.0, &e.1)).show_ui(ui, |ui| {
                    for (i, (n, x)) in data.files.iter().enumerate() {
                        ui.selectable_value(&mut d.entry, i, detail::entry_label(*n, x));
                    }
                });
            }
            let mut t = detail::hex(&data.files[d.entry].1);
            egui::ScrollArea::both().id_salt("hex").auto_shrink([false, false]).show(ui, |ui| {
                ui.add(egui::TextEdit::multiline(&mut t.as_str()).code_editor().desired_width(f32::INFINITY));
            });
            t.clear();
            return None;
        }
        self.users_tabs(ui, page, id, &cache);
        if self.spots.open && super::spots::Spots::has(page) {
            let title = data.title.clone();
            self.spots_list(ui, page, id, &title, &mut d.find);
            return None;
        }
        if self.users.open && super::users::Users::has(page) {
            return self.users_list(ui, page, id, &cache, &mut d.find);
        }
        if data.lines.len() > 12 {
            ui.add(egui::TextEdit::singleline(&mut d.find).hint_text("Search in these properties").desired_width(f32::INFINITY));
        }
        detail::lines(ui, &data.lines, &d.find)
    }

    // ----------------------------------------------------------------- home

    fn home(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| self.header(ui));
        ui.add_space(8.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            self.news(ui);
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                title(ui, "Game files");
                if let Some(c) = &self.cache {
                    ui.label(format!("Open: {}", c.src.label()));
                    ui.label(RichText::new("The game's own files are only read, never changed. It can stay open while you use this.").weak());
                } else if let Some(e) = &self.cache_error {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                    ui.label(if crate::sys::WEB { "Choose the folder of the game." } else { "Choose the folder yourself, or read everything live from Jagex." });
                } else {
                    ui.spinner();
                }
                ui.add_space(6.0);
                let mut open = None;
                for f in &self.found {
                    let on = !self.settings.live && self.cache.as_ref().is_some_and(|c| c.src.label() == f.display().to_string());
                    if ui.radio(on, f.display().to_string()).clicked() && !on {
                        open = Some(f.clone());
                    }
                }
                if !crate::sys::WEB && ui.radio(self.settings.live, "Live from Jagex (downloads what you look at)").clicked() && (!self.settings.live || self.cache_error.is_some()) {
                    self.settings.live = true;
                    self.open_cache();
                }
                if let Some(f) = open {
                    self.settings.cache = Some(f);
                    self.settings.live = false;
                    self.open_cache();
                }
                if ui.button("Choose another folder...").clicked() && self.folder_task.is_none() {
                    self.folder_task = Some((Folder::Cache, work::dialog(ui.ctx(), crate::sys::dialog::folder)));
                }
            });
            ui.add_space(10.0);
            match &self.info {
                Some(Ok(info)) => {
                    let info = info.clone();
                    card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        title(ui, "What is inside");
                        ui.label(RichText::new("The game downloads files when it needs them, so some parts are not complete. Click a line to look inside.").weak());
                        ui.add_space(4.0);
                        let cols = (ui.available_width() / 400.0).floor().max(1.0) as usize;
                        let per = info.len().div_ceil(cols);
                        ui.columns(cols, |ui| {
                            for (n, (i, have, all)) in info.iter().enumerate() {
                                let ui = &mut ui[n / per.max(1)];
                                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
                                let v = ui.visuals();
                                if resp.hovered() {
                                    ui.painter().rect_filled(r, 4.0, v.widgets.hovered.weak_bg_fill);
                                }
                                let font = egui::FontId::proportional(13.5);
                                let y = r.center().y;
                                ui.painter().text(egui::pos2(r.left() + 24.0, y), egui::Align2::RIGHT_CENTER, i, font.clone(), v.weak_text_color());
                                ui.painter().text(egui::pos2(r.left() + 34.0, y), egui::Align2::LEFT_CENTER, index_name(*i), font.clone(), v.text_color());
                                let bar = egui::Rect::from_min_size(egui::pos2(r.right() - 150.0, y - 3.0), vec2(60.0, 6.0));
                                ui.painter().rect_filled(bar, 3.0, v.extreme_bg_color);
                                let part = have.unwrap_or(0) as f32 / (*all).max(1) as f32;
                                ui.painter().rect_filled(bar.with_max_x(bar.left() + bar.width() * part), 3.0, ACCENT);
                                ui.painter().text(egui::pos2(r.right() - 6.0, y), egui::Align2::RIGHT_CENTER, all, font, v.weak_text_color());
                                if resp.on_hover_text(have.map_or("counting...".into(), |h| format!("{h} of {all} files are on this computer"))).clicked() {
                                    self.go(Page::Files(*i), None);
                                }
                            }
                        });
                    });
                }
                Some(Err(e)) => {
                    ui.colored_label(ui.visuals().error_fg_color, format!("{e:#}"));
                }
                None if self.cache.is_some() => {
                    ui.spinner();
                }
                None => {}
            }
        });
    }

    /// What happened since the last time: an update of the game, or of this program.
    fn news(&mut self, ui: &mut egui::Ui) {
        if let Some(v) = self.newer.clone() {
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Version {v} of this program is out")).strong());
                    ui.label(RichText::new(format!("you have {}", env!("CARGO_PKG_VERSION"))).weak());
                    ui.hyperlink_to("Download page", crate::update::PAGE);
                    if ui.button("Not now").clicked() {
                        self.newer = None;
                    }
                });
            });
            ui.add_space(10.0);
        }
        if let (Some(p), Some(c)) = (self.before.clone(), self.cache.clone()) {
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                title(ui, "The game was updated");
                let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("Show what's new").strong()).clicked() {
                        self.old = Some(p);
                        self.start_compare(&c);
                        self.go(Page::Compare, None);
                    }
                    ui.label(RichText::new(format!("New, changed and removed since {}", name.split(' ').next().unwrap_or(""))).weak());
                });
            });
            ui.add_space(10.0);
        }
    }

    // -------------------------------------------------------------- compare

    fn start_compare(&mut self, cache: &Arc<Cache>) {
        let (Some(old), new) = (self.old.clone(), cache.clone()) else { return };
        self.report = None;
        self.report_kind = None;
        self.report_task = Some(Task::new(&self.ctx, move || history::compare(&Cache::new(open_dir(&old)?, None), &new)));
    }

    fn compare(&mut self, ui: &mut egui::Ui, cache: Arc<Cache>) {
        ui.horizontal(|ui| self.header(ui));
        ui.add_space(8.0);
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label("New, changed and removed items, NPCs, quests, models, sprites, music and more between two states of the game.");
            ui.label(RichText::new(if self.settings.remember { "The program saves a snapshot by itself after every game update and keeps the last three. Those you save here stay until you delete them." } else { "Save a snapshot now and compare with it after a game update." }).weak());
            ui.horizontal(|ui| {
                if self.snap_task.is_some() {
                    ui.spinner();
                    ui.label("Saving...");
                } else if ui.button("Save a snapshot now").clicked() {
                    let c = cache.clone();
                    self.snap_task = Some(Task::new(ui.ctx(), move || {
                        let dir = data_dir().join("snapshots").join(history::stamp());
                        history::Snapshot::save(&*c.src, &dir, false)?;
                        Ok(dir)
                    }));
                }
                ui.separator();
                ui.label("Compare with");
                let label = |p: &PathBuf| {
                    if history::Snapshot::is_one(p) { format!("Snapshot {}", p.file_name().unwrap_or_default().to_string_lossy()) } else { p.display().to_string() }
                };
                egui::ComboBox::from_id_salt("old").width(300.0).selected_text(self.old.as_ref().map_or("choose...".into(), label)).show_ui(ui, |ui| {
                    for p in self.snaps.iter().chain(&self.found) {
                        ui.selectable_value(&mut self.old, Some(p.clone()), label(p));
                    }
                });
                if ui.button("Folder...").clicked() && self.folder_task.is_none() {
                    self.folder_task = Some((Folder::Old, work::dialog(ui.ctx(), crate::sys::dialog::folder)));
                }
                let ready = self.old.is_some() && self.report_task.is_none();
                if ui.add_enabled(ready, egui::Button::new(RichText::new("Compare").strong())).clicked() {
                    self.start_compare(&cache);
                }
            });
        });
        ui.add_space(8.0);
        if self.report_task.is_some() {
            ui.centered_and_justified(|ui| ui.spinner());
            return;
        }
        let mut go = None;
        // Taken out while drawing, because pictures need the rest of the program.
        let report = self.report.take();
        match &report {
            None => {}
            Some(Err(e)) => {
                ui.colored_label(ui.visuals().error_fg_color, format!("{e:#}"));
            }
            Some(Ok(r)) if r.indexes.is_empty() => {
                ui.label("There are no differences.");
            }
            Some(Ok(r)) => {
                let n = |c: Change| r.diffs.iter().filter(|d| d.change == c).count();
                ui.horizontal(|ui| {
                    ui.label(format!("{} new, {} changed, {} removed", n(Change::Added), n(Change::Changed), n(Change::Removed)));
                    ui.add(egui::TextEdit::singleline(&mut self.report_find).hint_text("Search, for example: items added").desired_width(260.0));
                    let files: Vec<String> = r.indexes.iter().map(|(i, a, c, d)| format!("{}: {a} new, {c} changed, {d} removed", index_name(*i))).collect();
                    ui.label(RichText::new(format!("files in {} indexes differ", files.len())).weak()).on_hover_text(files.join("\n"));
                });
                for x in &r.notes {
                    ui.colored_label(ui.visuals().warn_fg_color, x);
                }
                let mut kinds: Vec<(Page, usize)> = vec![];
                for d in &r.diffs {
                    match kinds.iter_mut().find(|k| k.0 == d.page) {
                        Some(k) => k.1 += 1,
                        None => kinds.push((d.page, 1)),
                    }
                }
                if kinds.len() > 1 {
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut self.report_kind, None, "All");
                        for (p, n) in kinds {
                            ui.selectable_value(&mut self.report_kind, Some(p), format!("{} {n}", p.title()));
                        }
                    });
                }
                let f = self.report_find.to_lowercase();
                let words: Vec<&str> = f.split_whitespace().collect();
                let kind = self.report_kind;
                let hit: Vec<&history::Diff> = r
                    .diffs
                    .iter()
                    .filter(|d| {
                        let t = if words.is_empty() { String::new() } else { format!("{} {:?} {} {} {}", d.page.key(), d.change, d.title, d.fields, d.id).to_lowercase() };
                        kind.is_none_or(|k| k == d.page) && words.iter().all(|w| t.contains(w))
                    })
                    .collect();
                egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 38.0, hit.len(), |ui, range| {
                    for d in &hit[range] {
                        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
                        let v = ui.visuals().clone();
                        if resp.hovered() {
                            ui.painter().rect_filled(rect, 4.0, v.faint_bg_color);
                        }
                        let (word, col) = match d.change {
                            Change::Added => ("new", Color32::from_rgb(90, 180, 100)),
                            Change::Changed => ("changed", ACCENT),
                            Change::Removed => ("removed", Color32::from_rgb(215, 90, 80)),
                        };
                        let f = egui::FontId::proportional(13.5);
                        let at = |x: f32| egui::pos2(rect.left() + x, rect.center().y);
                        // What is gone cannot be drawn.
                        if d.page.has_thumbs() && d.change != Change::Removed {
                            self.thumb(ui, d.page, d.id, egui::Rect::from_center_size(at(258.0), vec2(34.0, 34.0)));
                        }
                        let p = ui.painter_at(rect);
                        p.text(at(8.0), egui::Align2::LEFT_CENTER, word, f.clone(), col);
                        p.text(at(74.0), egui::Align2::LEFT_CENTER, format!("{}  {}", d.page.title(), d.id), f.clone(), v.weak_text_color());
                        let t = p.text(at(284.0), egui::Align2::LEFT_CENTER, &d.title, f.clone(), v.text_color());
                        p.text(egui::pos2(t.right() + 14.0, rect.center().y), egui::Align2::LEFT_CENTER, &d.fields, egui::FontId::proportional(12.0), v.weak_text_color());
                        if resp.clicked() && d.change != Change::Removed {
                            go = Some((d.page, d.id));
                        }
                    }
                });
            }
        }
        self.report = report;
        if let Some((p, id)) = go {
            self.go(p, Some(id));
        }
    }

    // ------------------------------------------------------------- favorites

    /// What the favorites are as exports. Floors and skies have nothing of their own to save.
    pub(super) fn favorite_steps(&self) -> Vec<export::Step> {
        let mut out: Vec<export::Step> = vec![];
        for (kind, m) in &self.settings.favorites.0 {
            let Some(page) = Page::parse(kind) else { continue };
            let what = match page {
                Page::Transmogs | Page::Data(_) => {
                    let k = if let Page::Data(k) = page { k } else { Kind::Item };
                    if self.export.csv { What::Csv(k) } else { What::Json(k) }
                }
                Page::Music => What::Music(self.settings.sound()),
                Page::Sounds => What::Sounds(self.settings.sound()),
                Page::Models => What::Models,
                Page::Sprites => What::Sprites,
                Page::Textures => What::Textures,
                Page::Interfaces => What::Interfaces,
                Page::Files(i) => What::Raw(i),
                _ => continue,
            };
            // Transmogrifications are items too: one file for both.
            match out.iter_mut().find(|s| s.1 == what) {
                Some(s) => {
                    let ids = s.2.get_or_insert_default();
                    ids.extend(m.keys());
                    ids.sort();
                    ids.dedup();
                }
                None => out.push((page.title().into(), what, Some(m.keys().copied().collect()))),
            }
        }
        out
    }

    /// Right-click menu of anything for a scene or that the RuneScape Wiki may have a page about.
    pub(super) fn wiki_menu(&mut self, r: &egui::Response, page: Page, id: u32, name: &str) {
        let source = super::kit::source_of(page, id);
        if !crate::wiki::has(page) && source.is_none() {
            return;
        }
        r.context_menu(|ui| {
            if let Some(s) = &source {
                self.kit_buttons(ui, s, name);
                if !crate::wiki::has(page) {
                    return;
                }
                ui.separator();
            }
            if page == Page::Music {
                self.playlist_menu(ui, id);
                ui.separator();
            }
            let Some(url) = crate::wiki::link(page, id, name) else {
                ui.label(RichText::new("Without a name there is no wiki page").weak());
                return;
            };
            if ui.button("Open wiki page").clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(&url));
            }
            if ui.button("Copy wiki link").clicked() {
                ui.ctx().copy_text(url);
                self.say("Copied", false);
            }
        });
    }

    /// A thing on a page that mixes kinds, with its star. True when it was clicked.
    pub(super) fn tile(&mut self, ui: &mut egui::Ui, page: Option<Page>, kind: &str, id: u32, name: &str, below: &str) -> bool {
        let (r, resp) = ui.allocate_exact_size(vec2(260.0, 48.0), Sense::click());
        if !ui.is_rect_visible(r) {
            return false;
        }
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        let v = ui.visuals().clone();
        ui.painter().rect_filled(r, 8.0, if resp.hovered() { v.widgets.hovered.weak_bg_fill } else { v.faint_bg_color });
        let mut x = r.left() + 12.0;
        if let Some(p) = page.filter(|p| p.has_thumbs()) {
            self.thumb(ui, p, id, egui::Rect::from_center_size(egui::pos2(r.left() + 27.0, r.center().y), vec2(40.0, 40.0)));
            x += 42.0;
        }
        let width = r.right() - 32.0 - x;
        for (text, size, y, colour) in [(name, 14.0, -8.0, v.text_color()), (below, 11.0, 10.0, v.weak_text_color())] {
            let mut job = egui::text::LayoutJob::simple_singleline(text.into(), egui::FontId::proportional(size), colour);
            job.wrap = egui::text::TextWrapping::truncate_at_width(width);
            let g = ui.painter().layout_job(job);
            ui.painter().galley(egui::pos2(x, r.center().y + y - g.size().y / 2.0), g, colour);
        }
        if let Some(p) = page {
            self.wiki_menu(&resp, p, id, name);
        }
        let on = self.settings.favorites.has(kind, id);
        if star(ui, egui::pos2(r.right() - 17.0, r.center().y), resp.id, on, resp.hovered()) {
            self.settings.favorites.toggle(kind, id, name);
            return false;
        }
        let clicked = resp.clicked();
        resp.on_hover_text(format!("{name}\n{below}"));
        clicked
    }

    fn favorites_page(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            self.header(ui);
            if !self.settings.favorites.is_empty() && ui.button("Export these...").clicked() {
                self.export.choice = Kind::ALL.len() + 8;
                self.go(Page::Export, None);
            }
        });
        ui.add_space(8.0);
        let all = self.settings.favorites.clone();
        if all.is_empty() {
            ui.label("Nothing here yet. Click the star next to something in a list, above its details, or in the Floor and Sky menus of the 3D view.");
            return;
        }
        let mut open = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (kind, m) in &all.0 {
                let page = Page::parse(kind);
                let head = match (page, kind.as_str()) {
                    (Some(Page::Files(i)), _) => format!("Files of {}", index_name(i)),
                    (Some(p), _) => p.title().to_string(),
                    (None, stage::GROUNDS) => "Floors".into(),
                    (None, stage::SKIES) => "Skies".into(),
                    _ => continue, // written by a newer version
                };
                title(ui, &format!("{head}  ({})", m.len()));
                ui.add_space(4.0);
                let cols = ((ui.available_width() + 8.0) / 268.0).floor().max(1.0) as usize;
                let list: Vec<_> = m.iter().collect();
                for line in list.chunks(cols) {
                    ui.horizontal(|ui| {
                        for (id, name) in line {
                            if self.tile(ui, page, kind, **id, name, &id.to_string()) {
                                open = Some((page, kind.clone(), **id));
                            }
                        }
                    });
                }
                ui.add_space(12.0);
            }
        });
        match open {
            Some((Some(p), _, id)) => self.go(p, Some(id)),
            Some((None, kind, id)) => {
                let a = &mut self.settings.around;
                if kind == stage::SKIES { a.sky = stage::SkyKind::Dome(id) } else { a.floor = stage::FloorKind::Ground(id) }
                self.say("Chosen for the 3D view", false);
            }
            None => {}
        }
    }

    // --------------------------------------------------------------- export

    fn export_page(&mut self, ui: &mut egui::Ui, cache: Arc<Cache>) {
        ui.horizontal(|ui| self.header(ui));
        ui.add_space(8.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let mut names: Vec<String> = Kind::ALL.iter().map(|k| k.plural().to_string()).collect();
            names.extend(["Music", "Sound effects", "3D models", "Sprites", "Textures", "Interfaces", "Raw files", "Everything", "Favorites"].map(String::from));
            let k = Kind::ALL.len();
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                title(ui, "What");
                ui.horizontal_wrapped(|ui| {
                    for i in [k + 7, k + 8] {
                        ui.selectable_value(&mut self.export.choice, i, RichText::new(&names[i]).strong());
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    for (i, n) in names.iter().enumerate().take(k + 7) {
                        ui.selectable_value(&mut self.export.choice, i, n);
                    }
                });
                ui.add_space(6.0);
                let c = self.export.choice;
                title(ui, "How");
                let all = c == k + 7;
                if all {
                    let gb = sizes(self.settings.sound(), self.export.download);
                    for (i, n) in export::PARTS.iter().enumerate() {
                        ui.checkbox(&mut self.export.parts[i], format!("{n}  (about {:.1} GB)", gb[i]));
                    }
                    let sum: f32 = (0..7).filter(|i| self.export.parts[*i]).map(|i| gb[i]).sum();
                    // Asked now and then, not for every picture.
                    let now = ui.input(|i| i.time);
                    if self.export.free.as_ref().is_none_or(|f| f.0 != self.settings.out || now - f.1 > 3.0) {
                        self.export.free = Some((self.settings.out.clone(), now, export::free_space(&self.settings.out)));
                    }
                    if let Some(free) = self.export.free.as_ref().and_then(|f| f.2) {
                        let free = free as f32 / 1e9;
                        let t = format!("About {sum:.0} GB together, {free:.0} GB free on that disk");
                        if sum + 1.5 > free {
                            ui.colored_label(ui.visuals().warn_fg_color, t + ". This may not fit: leave something out or choose another disk. The export stops before the disk is full.");
                        } else {
                            ui.label(t);
                        }
                    }
                    ui.add_space(4.0);
                }
                if c == k + 8 {
                    let n: usize = self.favorite_steps().iter().map(|s| s.2.as_ref().map_or(0, Vec::len)).sum();
                    ui.label(match n {
                        0 => "There is nothing to export among your favorites yet.".to_string(),
                        _ => format!("{n} favorites, into a folder called Favorites. Items, NPCs and the like become data; their 3D models are saved from the viewer."),
                    });
                }
                if c < k || (all && self.export.parts[0]) || c == k + 8 {
                    ui.radio_value(&mut self.export.csv, false, "Data as JSON with everything");
                    ui.radio_value(&mut self.export.csv, true, "Data as CSV table for Excel and other spreadsheets (simple fields only)");
                }
                if c == k || c == k + 1 || (all && (self.export.parts[1] || self.export.parts[2])) || c == k + 8 {
                    ui.add_space(4.0);
                    for f in Sound::ALL {
                        let mut on = self.settings.sound();
                        if ui.radio_value(&mut on, f, f.label()).clicked() {
                            self.settings.sound = f.ext().into();
                        }
                    }
                }
                if c == k + 2 {
                    ui.label("GLB files with textures, for Blender and other 3D programs");
                }
                if (k + 3..=k + 5).contains(&c) {
                    ui.label("PNG files with transparency");
                }
                if c == k + 6 {
                    ui.label("Unpacked files exactly as the game stores them");
                    egui::ComboBox::from_id_salt("raw").width(240.0).height(500.0).selected_text(format!("{}  {}", self.export.raw, index_name(self.export.raw))).show_ui(ui, |ui| {
                        if let Some(Ok(info)) = &self.info {
                            for (n, _, _) in info {
                                ui.selectable_value(&mut self.export.raw, *n, format!("{n}  {}", index_name(*n)));
                            }
                        }
                    });
                }
                ui.add_space(6.0);
                if c < k + 7 {
                    title(ui, "Which");
                    ui.horizontal(|ui| {
                        ui.label("Numbers");
                        ui.add(egui::TextEdit::singleline(&mut self.export.ids).hint_text("all, or for example 1-50, 99").desired_width(260.0));
                    });
                }
                if cache.live.is_some() {
                    ui.checkbox(&mut self.export.download, "Also download from Jagex what is not on this computer (can be several gigabytes)");
                }
                ui.add_space(6.0);
                title(ui, "Where");
                ui.horizontal(|ui| {
                    ui.label(self.settings.out.display().to_string());
                    if ui.button("Change...").clicked() && self.folder_task.is_none() {
                        self.folder_task = Some((Folder::Export, work::dialog(ui.ctx(), crate::sys::dialog::folder)));
                    }
                });
            });
            ui.add_space(10.0);
            let running = self.job.as_ref().is_some_and(|j| !j.progress.finished.load(Relaxed));
            if ui.add_enabled_ui(!running, |ui| ui.add_sized(vec2(150.0, 34.0), egui::Button::new(RichText::new("Start export").strong().size(15.0)))).inner.clicked() {
                let c = self.export.choice;
                let out = self.settings.out.clone();
                if c == k + 7 || c == k + 8 {
                    let steps = if c == k + 7 { export::everything(self.export.csv, self.settings.sound(), self.export.parts) } else { self.favorite_steps() };
                    if steps.is_empty() {
                        return self.say("There is nothing chosen to export", true);
                    }
                    let dir = if c == k + 7 { out } else { out.join("Favorites") };
                    return self.start_job(names[c].clone(), steps, dir);
                }
                let what = match c {
                    c if c < k && self.export.csv => What::Csv(Kind::ALL[c]),
                    c if c < k => What::Json(Kind::ALL[c]),
                    c if c == k => What::Music(self.settings.sound()),
                    c if c == k + 1 => What::Sounds(self.settings.sound()),
                    c if c == k + 2 => What::Models,
                    c if c == k + 3 => What::Sprites,
                    c if c == k + 4 => What::Textures,
                    c if c == k + 5 => What::Interfaces,
                    _ => What::Raw(self.export.raw),
                };
                let ids = self.export.ids.trim();
                if ids.is_empty() {
                    self.start_job(names[c].clone(), vec![(names[c].clone(), what, None)], out);
                } else {
                    match crate::cli::parse_ids(ids) {
                        Ok(i) => self.start_job(names[c].clone(), vec![(names[c].clone(), what, Some(i))], out),
                        Err(_) => self.say("Numbers must look like 1-50, 99", true),
                    }
                }
            }
        });
    }

    // ------------------------------------------------------------- settings

    fn settings_page(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| self.header(ui));
        ui.add_space(8.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| self.all_settings(ui));
    }
    fn all_settings(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            title(ui, "Look");
            let mut light = self.settings.light;
            ui.horizontal(|ui| {
                ui.radio_value(&mut light, false, "Dark");
                ui.radio_value(&mut light, true, "Light");
            });
            if light != self.settings.light {
                self.settings.light = light;
                super::style(ui.ctx(), light);
            }
            ui.horizontal(|ui| {
                ui.label("Size");
                for z in [0.8, 0.9, 1.0, 1.15, 1.3, 1.5, 1.75, 2.0] {
                    ui.selectable_value(&mut self.settings.zoom, z, format!("{:.0} %", z * 100.0));
                }
            });
        });
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            title(ui, "3D view");
            ui.checkbox(&mut self.settings.play, "Play animations as soon as something is shown");
            let works = self.card.as_ref().is_some_and(|c| c.works());
            ui.add_enabled(works, egui::Checkbox::new(&mut self.settings.card, "Draw with the graphics card: much smoother"))
                .on_hover_text("Turn this off if the 3D view looks wrong. The processor then draws the same pictures, only slower.")
                .on_disabled_hover_text("The graphics card of this computer or its driver cannot do this, so the processor draws the 3D view.");
        });
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            title(ui, "Pictures");
            picture_options(ui, &mut self.settings.picture);
        });
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            title(ui, "Moving pictures (GIF)");
            gif_options(ui, &mut self.settings.gif);
        });
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            title(ui, "Downloads and snapshots");
            if ui.checkbox(&mut self.settings.download, format!("Download files from {} when you open something the game has not downloaded yet", crate::sys::FROM)).changed() {
                if let Some(c) = &self.cache {
                    c.download.store(self.settings.download, Relaxed);
                }
            }
            ui.label(RichText::new(if crate::sys::WEB { "Most music needs this. Only files that fit the version of your game are used." } else { "Most music needs this. Downloads go to this program's own folder, never into the game's." }).weak());
            ui.checkbox(&mut self.settings.remember, "Save a snapshot after every game update, to show what is new").on_hover_text("About 30 MB each. The last three are kept.");
            if ui.button("Open that folder").clicked() {
                let _ = std::fs::create_dir_all(data_dir());
                work::open_folder(&data_dir());
            }
        });
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            title(ui, "About");
            ui.label(format!("RuneScape Cache Studio {}", env!("CARGO_PKG_VERSION")));
            ui.checkbox(&mut self.settings.look_for_new, "Tell me when there is a new version").on_hover_text("Asks GitHub for the newest version number when the program starts. Nothing about you or your game is sent.");
            ui.label("Successor to Viller's RuneScape Cache Tools. File layouts were checked against the work of the rsmv project.");
            ui.label(RichText::new("Not made or supported by Jagex. The game's content belongs to Jagex Ltd.").weak());
        });
    }
}

/// How pictures are saved: in the settings and next to the 3D view.
pub(super) fn picture_options(ui: &mut egui::Ui, p: &mut PictureLook) {
    egui::Grid::new("picture").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
        ui.label("File type");
        ui.horizontal(|ui| PictureKind::ALL.into_iter().for_each(|(k, name, tip)| drop(ui.selectable_value(&mut p.kind, k, name).on_hover_text(tip))));
        ui.end_row();
        if p.kind == PictureKind::Jpg {
            ui.label("JPG quality");
            ui.horizontal(|ui| PictureLook::QUALITIES.into_iter().for_each(|(q, name)| drop(ui.selectable_value(&mut p.quality, q, name))));
            ui.end_row();
        }
        ui.label("Shape");
        ui.horizontal(|ui| PictureLook::SHAPES.into_iter().for_each(|(s, name)| drop(ui.selectable_value(&mut p.shape, s, name))));
        ui.end_row();
        ui.label("Longer side");
        ui.horizontal(|ui| {
            PictureLook::SIZES.into_iter().for_each(|s| drop(ui.selectable_value(&mut p.size, s, s.to_string())));
            let [w, h] = p.sides();
            ui.label(RichText::new(format!("{w} x {h}")).weak());
        });
        ui.end_row();
        ui.label("Edges");
        ui.horizontal(|ui| PictureLook::SMOOTH.into_iter().for_each(|(s, name, tip)| drop(ui.selectable_value(&mut p.smooth, s, name).on_hover_text(tip))));
        ui.end_row();
        ui.label("Background");
        ui.horizontal(|ui| {
            Behind::ALL.into_iter().for_each(|(b, name, tip)| drop(ui.selectable_value(&mut p.behind, b, name).on_hover_text(tip)));
            if p.behind == Behind::Colour {
                ui.color_edit_button_srgb(&mut p.colour);
            }
        });
        ui.end_row();
        ui.label("Empty space");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut p.cut, false, "Keep");
            ui.selectable_value(&mut p.cut, true, "Cut off").on_hover_text("The picture ends just around the model, so it is smaller than the size above. A sky fills everything, so then nothing is cut off.");
        });
        ui.end_row();
    });
    if p.kind == PictureKind::Jpg && matches!(p.behind, Behind::Around | Behind::Nothing) {
        ui.label(RichText::new("A JPG cannot be transparent: it gets the plain background of the 3D view instead.").weak());
    }
    ui.label(RichText::new("Used by Save > Picture below the 3D view.").weak());
    if ui.add_enabled(*p != PictureLook::default(), egui::Button::new("Back to the usual")).clicked() {
        *p = PictureLook::default();
    }
}
/// The same for moving pictures.
pub(super) fn gif_options(ui: &mut egui::Ui, g: &mut GifLook) {
    egui::Grid::new("gif").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
        ui.label("Frames per second");
        ui.horizontal(|ui| GifLook::FPS.into_iter().for_each(|f| drop(ui.selectable_value(&mut g.fps, f, f.to_string()))));
        ui.end_row();
        ui.label("Width and height");
        ui.horizontal(|ui| GifLook::SIZES.into_iter().for_each(|s| drop(ui.selectable_value(&mut g.size, s, s.to_string()))));
        ui.end_row();
        ui.label("Quality");
        ui.horizontal(|ui| GifQuality::ALL.into_iter().for_each(|(q, name, tip)| drop(ui.selectable_value(&mut g.quality, q, name).on_hover_text(tip))));
        ui.end_row();
        ui.label("Background");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut g.transparent, false, "As shown").on_hover_text("With the floor and sky of the 3D view, or its plain background");
            ui.selectable_value(&mut g.transparent, true, "Transparent").on_hover_text("Only the model and its animation. Smoke and glows become a pattern of dots, because a GIF has nothing in between.");
        });
        ui.end_row();
        ui.label("Animation speed");
        ui.horizontal(|ui| GifLook::SPEEDS.into_iter().for_each(|s| drop(ui.selectable_value(&mut g.speed, s, format!("{s} x")))))
            .response
            .on_hover_text("Slower ones last longer and need more pictures. The speed chosen below the 3D view does not count here.");
        ui.end_row();
        ui.label("Turning");
        ui.horizontal(|ui| {
            let now = (g.turn, g.turn && g.spin);
            for (to, name, tip) in [
                ((false, false), "Nothing turns", "One round of the animation. For things without one the camera always turns."),
                ((true, false), "The camera", "Goes round the model once, a full circle of 360 degrees, while the animation plays. Floor and sky go round with it."),
                ((true, true), "The model", "Turns round once on its place, a full circle of 360 degrees, while the animation plays. Floor and sky stand still; without them it looks the same as when the camera turns."),
            ] {
                if ui.selectable_label(now == to, name).on_hover_text(tip).clicked() {
                    (g.turn, g.spin) = to;
                }
            }
        });
        ui.end_row();
        ui.label("Time for a turn");
        ui.horizontal(|ui| GifLook::TURNS.into_iter().for_each(|t| drop(ui.selectable_value(&mut g.turn_seconds, t, format!("{t} s")))))
            .response
            .on_hover_text("About: the animation always plays to its end, as often as fits best.");
        ui.end_row();
        ui.label("At the end");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut g.repeat, true, "Start again");
            ui.selectable_value(&mut g.repeat, false, "Stop");
        });
        ui.end_row();
    });
    ui.label(RichText::new("Used by Save > Moving picture below the 3D view. More frames, a bigger picture and better quality make bigger files. Some programs cannot show big ones with 50 frames per second smoothly.").weak());
    if ui.add_enabled(*g != GifLook::default(), egui::Button::new("Back to the usual")).clicked() {
        *g = GifLook::default();
    }
}

fn detail_table(ui: &mut egui::Ui, l: &[detail::Line]) {
    ui.horizontal_wrapped(|ui| {
        for l in l {
            ui.label(RichText::new(&l.key).weak());
            ui.label(&l.value);
            ui.add_space(8.0);
        }
    });
}

/// Numbers as text for the export page: 1-3, 7
pub(super) fn ranges(mut ids: Vec<u32>) -> String {
    ids.sort_unstable();
    ids.dedup();
    let parts = ids.chunk_by(|a, b| a + 1 == *b).map(|c| if c.len() == 1 { c[0].to_string() } else { format!("{}-{}", c[0], c[c.len() - 1]) });
    parts.collect::<Vec<_>>().join(", ")
}

/// Checkerboard, so that transparent parts are visible.
pub(super) fn checker(ui: &egui::Ui, r: egui::Rect) {
    let v = ui.visuals();
    let p = ui.painter_at(r);
    p.rect_filled(r, 6.0, v.extreme_bg_color);
    let s = 12.0;
    for y in 0..(r.height() / s) as usize + 1 {
        for x in (y % 2..(r.width() / s) as usize + 1).step_by(2) {
            let at = r.min + vec2(x as f32 * s, y as f32 * s);
            p.rect_filled(egui::Rect::from_min_size(at, vec2(s, s)), 0.0, v.faint_bg_color);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn ranges_can_be_read_back() {
        let t = super::ranges(vec![9, 1, 3, 2, 2]);
        assert_eq!(t, "1-3, 9");
        assert_eq!(crate::cli::parse_ids(&t).unwrap(), [1, 2, 3, 9]);
    }
}
