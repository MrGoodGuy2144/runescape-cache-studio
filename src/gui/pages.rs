//! What each page shows.
use super::detail::{self, Data, Detail};
use super::work::{self, Task};
use super::{ACCENT, App, List, Page};
use crate::cache::{Cache, Kind, Row, groups};
use crate::core::{guess_ext, index_name};
use crate::export::{self, Sound, What};
use crate::history::{self, Change};
use crate::source::*;
use eframe::egui::{self, Color32, RichText, Sense, vec2};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

pub struct ExportForm {
    choice: usize,
    csv: bool,
    ids: String,
    raw: u8,
    pub download: bool,
}
impl Default for ExportForm {
    fn default() -> Self {
        Self { choice: 0, csv: false, ids: String::new(), raw: 2, download: false }
    }
}

fn card<R>(ui: &mut egui::Ui, f: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let fill = ui.visuals().faint_bg_color;
    egui::Frame::new().fill(fill).corner_radius(10).inner_margin(14.0).show(ui, f).inner
}
fn title(ui: &mut egui::Ui, t: &str) {
    ui.label(RichText::new(t).size(16.0).strong());
}

impl App {
    pub(super) fn content(&mut self, ui: &mut egui::Ui) {
        match self.page {
            Page::Settings => return self.settings_page(ui),
            Page::Home => return self.home(ui),
            _ => {}
        }
        let Some(cache) = self.cache.clone() else { return self.home(ui) };
        match self.page {
            Page::Compare => self.compare(ui, cache),
            Page::Export => self.export_page(ui, cache),
            _ => self.browse(ui, cache),
        }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        if ui.add_enabled(!self.back.is_empty(), egui::Button::new("⬅")).on_hover_text("Back (Alt+Left)").clicked() {
            self.step(true);
        }
        if ui.add_enabled(!self.forward.is_empty(), egui::Button::new("➡")).on_hover_text("Forward (Alt+Right)").clicked() {
            self.step(false);
        }
        ui.heading(self.page.title());
    }

    // ----------------------------------------------------------------- lists

    fn browse(&mut self, ui: &mut egui::Ui, cache: Arc<Cache>) {
        let page = self.page;
        let ctx = ui.ctx().clone();
        let l = self.lists.entry(page).or_default();
        if l.rows.is_none() && l.task.is_none() {
            l.task = Some(Task::new(&ctx, move || {
                let rows = match page {
                    Page::Data(k) => cache.list(k)?.to_vec(),
                    Page::Transmogs => crate::transmog::rows(&cache)?,
                    Page::Music => cache.tracks()?,
                    p => cache.index_rows(p.index())?,
                };
                let g = groups(&rows);
                Ok((rows, g))
            }));
        }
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
            if let Some(Ok(rows)) = &l.rows {
                if rows.iter().any(|r| r.note == "not downloaded") {
                    ui.checkbox(&mut l.hide_missing, "Only what is on this computer");
                }
                ui.label(RichText::new(format!("{} of {}", l.shown.len(), rows.len())).weak());
            }
        });
        self.filters(ui);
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
        let want = (l.find.trim().to_lowercase(), l.hide_missing, l.picked.clone());
        if l.applied.as_ref() != Some(&want) {
            let words: Vec<&str> = want.0.split_whitespace().collect();
            let number = want.0.parse::<u32>().ok();
            let hit = |r: &Row| {
                (!want.1 || r.note != "not downloaded")
                    && want.2.iter().all(|(g, n)| r.tags.iter().any(|t| t.group == *g && t.name == *n))
                    && (number == Some(r.id) || words.iter().all(|w| r.find.contains(w)))
            };
            l.shown = rows.iter().enumerate().filter(|(_, r)| hit(r)).map(|(i, _)| i as u32).collect();
            // An exact number or name comes first.
            let exact = l.shown.iter().position(|i| number == Some(rows[*i as usize].id));
            let exact = exact.or_else(|| l.shown.iter().position(|i| !want.0.is_empty() && rows[*i as usize].name.to_lowercase() == want.0));
            if let Some(e) = exact {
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
        let List { groups, picked, find_group, applied, shown, rows, .. } = l;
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
                _ => return,
            };
            self.export.ids = ranges(ids);
            self.go(Page::Export, None);
        }
    }

    fn thumb(&mut self, ui: &egui::Ui, id: u32, r: egui::Rect) {
        let page = self.page;
        match self.thumbs.as_mut().and_then(|t| t.get(page, id)) {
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
            ui.centered_and_justified(|ui| ui.label(RichText::new("Nothing matches this search").weak()));
            return;
        }
        let mut area = egui::ScrollArea::vertical().id_salt(page).auto_shrink([false, false]);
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
                    self.thumb(ui, row.id, egui::Rect::from_center_size(egui::pos2(r.left() + 25.0, r.center().y), vec2(40.0, 40.0)));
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
                let right = ui.painter().text(egui::pos2(r.right() - 10.0, r.center().y - 7.0), egui::Align2::RIGHT_CENTER, row.id, egui::FontId::proportional(12.0), v.weak_text_color());
                let note = ui.painter().text(egui::pos2(r.right() - 10.0, r.center().y + 9.0), egui::Align2::RIGHT_CENTER, &row.note, egui::FontId::proportional(11.0), v.weak_text_color());
                let clip = egui::Rect::from_min_max(egui::pos2(x, r.top()), egui::pos2(right.left().min(note.left()) - 8.0, r.bottom()));
                let p = ui.painter_at(clip);
                let sub = !row.internal.is_empty() && !row.name.is_empty();
                let unnamed = row.title() == "(no name)";
                let label = if unnamed { format!("{} {}", page.single(), row.id) } else { row.title().to_string() };
                let col = if unnamed { v.weak_text_color() } else { v.text_color() };
                p.text(egui::pos2(x, r.center().y - if sub { 8.0 } else { 0.0 }), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(14.5), col);
                if sub {
                    p.text(egui::pos2(x, r.center().y + 9.0), egui::Align2::LEFT_CENTER, &row.internal, egui::FontId::proportional(11.0), v.weak_text_color());
                }
                if resp.clicked() {
                    self.lists.get_mut(&page).unwrap().selected = Some(row.id);
                }
            }
        });
        if let Some((id, t)) = play {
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
            ui.centered_and_justified(|ui| ui.label(RichText::new("Nothing matches this search").weak()));
            return;
        }
        let mut area = egui::ScrollArea::vertical().id_salt(page).auto_shrink([false, false]);
        if std::mem::take(&mut l.jump) {
            if let Some(p) = selected.and_then(|id| l.shown.iter().position(|i| rows[*i as usize].id == id)) {
                area = area.vertical_scroll_offset(((p / cols) as f32 * size.y - ui.available_height() * 0.3).max(0.0));
            }
        }
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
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
                        self.thumb(ui, row.id, pic);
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
                        if resp.clicked() {
                            self.lists.get_mut(&page).unwrap().selected = Some(row.id);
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
        ui.add(egui::Label::new(RichText::new(&data.title).size(20.0).strong()).truncate());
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
                    self.play(page, id, data.title.clone());
                }
                for f in Sound::ALL {
                    if ui.button(format!("Save {}", f.ext().to_uppercase())).on_hover_text(f.label()).clicked() {
                        let (c, t) = (cache.clone(), data.title.clone());
                        let n = if page == Page::Music { format!("{}.{}", export::safe_name(&data.title), f.ext()) } else { name(f.ext()) };
                        self.save_file(n, move || export::sound_file(&c, page.index(), id, &t, f));
                    }
                }
            }
            if let Some(Ok(_)) = &data.scene {
                let t = if self.large { "Smaller view" } else { "Large view" };
                if ui.button(t).on_hover_text("Esc also closes the large view").clicked() {
                    self.large = !self.large;
                }
            }
            if let Some(i) = data.images.get(d.frame) {
                if ui.button("Save PNG").clicked() {
                    let i = i.clone();
                    self.save_file(name("png"), move || i.png());
                }
            }
            if !data.json.is_empty() && ui.button("Copy JSON").clicked() {
                ui.ctx().copy_text(data.json.clone());
                self.say("Copied", false);
            }
            if let Some((n, e)) = data.files.get(d.entry) {
                if ui.button("Save this file").clicked() {
                    let (e, n) = (e.clone(), format!("{}-{id}-{n}.{}", page.index(), guess_ext(e)));
                    self.save_file(n, move || Ok(e));
                }
            }
        });
        ui.add_space(4.0);
        match &data.scene {
            Some(Ok(_)) => {
                let h = if self.large { (ui.available_height() - 112.0).max(160.0) } else { (ui.available_height() * 0.5).clamp(160.0, 900.0) };
                if let Some(what) = d.viewer.ui(ui, &cache, page, id, &mut d.view, h, &mut self.stage, &mut self.settings) {
                    let c = ui.visuals().extreme_bg_color;
                    if let Some((ext, make)) = d.viewer.save(&cache, page, id, &d.view, [c.r(), c.g(), c.b()], self.stage.backdrop.clone(), what) {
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
        if !d.textures.is_empty() {
            d.frame = d.frame.min(d.textures.len() - 1);
            let t = &d.textures[d.frame];
            let small = matches!(page, Page::Data(_));
            let h = if small { 90.0 } else { (ui.available_height() * 0.6).max(140.0) };
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
            checker(ui, r);
            let s = t.resolution_vec2();
            let k = ((r.width() - 16.0) / s.x).min((r.height() - 16.0) / s.y).min(4.0);
            let k = if k > 1.0 { k.floor() } else { k };
            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            ui.painter_at(r).image(t.id(), egui::Rect::from_center_size(r.center(), s * k), uv, Color32::WHITE);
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
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                title(ui, "Game files");
                if let Some(c) = &self.cache {
                    ui.label(format!("Open: {}", c.src.label()));
                    ui.label(RichText::new("The game's own files are only read, never changed. It can stay open while you use this.").weak());
                } else if let Some(e) = &self.cache_error {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                    ui.label("Choose the folder yourself, or read everything live from Jagex.");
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
                if ui.radio(self.settings.live, "Live from Jagex (downloads what you look at)").clicked() && !self.settings.live {
                    self.settings.live = true;
                    self.open_cache();
                }
                if let Some(f) = open {
                    self.settings.cache = Some(f);
                    self.settings.live = false;
                    self.open_cache();
                }
                if ui.button("Choose another folder...").clicked() && self.folder_task.is_none() {
                    self.folder_task = Some((true, work::dialog(ui.ctx(), || rfd::FileDialog::new().pick_folder())));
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

    // -------------------------------------------------------------- compare

    fn compare(&mut self, ui: &mut egui::Ui, cache: Arc<Cache>) {
        ui.horizontal(|ui| self.header(ui));
        ui.add_space(8.0);
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label("Save a snapshot now and compare with it after a game update: new, changed and removed items, NPCs, quests and more.");
            ui.horizontal(|ui| {
                if self.snap_task.is_some() {
                    ui.spinner();
                    ui.label("Saving...");
                } else if ui.button("Save a snapshot now").clicked() {
                    let c = cache.clone();
                    self.snap_task = Some(Task::new(ui.ctx(), move || {
                        let dir = data_dir().join("snapshots").join(stamp());
                        history::Snapshot::save(&*c.src, &dir, &c.src.label())?;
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
                    self.folder_task = Some((false, work::dialog(ui.ctx(), || rfd::FileDialog::new().pick_folder())));
                }
                let ready = self.old.is_some() && self.report_task.is_none();
                if ui.add_enabled(ready, egui::Button::new(RichText::new("Compare").strong())).clicked() {
                    let (old, new) = (self.old.clone().unwrap(), cache.clone());
                    self.report = None;
                    self.report_task = Some(Task::new(ui.ctx(), move || history::compare(&Cache::new(open_dir(&old)?, None), &new)));
                }
            });
        });
        ui.add_space(8.0);
        if self.report_task.is_some() {
            ui.centered_and_justified(|ui| ui.spinner());
            return;
        }
        let mut go = None;
        match &self.report {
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
                let f = self.report_find.to_lowercase();
                let words: Vec<&str> = f.split_whitespace().collect();
                let hit: Vec<_> = r
                    .diffs
                    .iter()
                    .filter(|d| {
                        let t = if words.is_empty() { String::new() } else { format!("{} {:?} {} {} {}", d.kind.key(), d.change, d.title, d.fields, d.id).to_lowercase() };
                        words.iter().all(|w| t.contains(w))
                    })
                    .collect();
                egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 26.0, hit.len(), |ui, range| {
                    for d in &hit[range] {
                        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
                        let v = ui.visuals();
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
                        let p = ui.painter_at(rect);
                        p.text(at(8.0), egui::Align2::LEFT_CENTER, word, f.clone(), col);
                        p.text(at(74.0), egui::Align2::LEFT_CENTER, format!("{}  {}", d.kind.plural(), d.id), f.clone(), v.weak_text_color());
                        let t = p.text(at(230.0), egui::Align2::LEFT_CENTER, &d.title, f.clone(), v.text_color());
                        p.text(egui::pos2(t.right() + 14.0, rect.center().y), egui::Align2::LEFT_CENTER, &d.fields, egui::FontId::proportional(12.0), v.weak_text_color());
                        if resp.clicked() && d.change != Change::Removed {
                            go = Some((Page::Data(d.kind), d.id));
                        }
                    }
                });
            }
        }
        if let Some((p, id)) = go {
            self.go(p, Some(id));
        }
    }

    // --------------------------------------------------------------- export

    fn export_page(&mut self, ui: &mut egui::Ui, cache: Arc<Cache>) {
        ui.horizontal(|ui| self.header(ui));
        ui.add_space(8.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let names: Vec<String> = Kind::ALL
                .iter()
                .map(|k| k.plural().to_string())
                .chain(["Music", "Sound effects", "3D models", "Sprites", "Textures", "Raw files"].map(String::from))
                .collect();
            let k = Kind::ALL.len();
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                title(ui, "What");
                ui.horizontal_wrapped(|ui| {
                    for (i, n) in names.iter().enumerate() {
                        ui.selectable_value(&mut self.export.choice, i, n);
                    }
                });
                ui.add_space(6.0);
                let c = self.export.choice;
                title(ui, "How");
                if c < k {
                    ui.radio_value(&mut self.export.csv, false, "JSON with everything");
                    ui.radio_value(&mut self.export.csv, true, "CSV table for Excel and other spreadsheets (simple fields only)");
                } else if c <= k + 1 {
                    for f in Sound::ALL {
                        let mut on = self.settings.sound();
                        if ui.radio_value(&mut on, f, f.label()).clicked() {
                            self.settings.sound = f.ext().into();
                        }
                    }
                } else if c == k + 2 {
                    ui.label("GLB files with textures, for Blender and other 3D programs");
                } else if c < k + 5 {
                    ui.label("PNG files with transparency");
                } else {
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
                title(ui, "Which");
                ui.horizontal(|ui| {
                    ui.label("Numbers");
                    ui.add(egui::TextEdit::singleline(&mut self.export.ids).hint_text("all, or for example 1-50, 99").desired_width(260.0));
                });
                if cache.live.is_some() {
                    ui.checkbox(&mut self.export.download, "Also download from Jagex what is not on this computer (can be several gigabytes)");
                }
                ui.add_space(6.0);
                title(ui, "Where");
                ui.horizontal(|ui| {
                    ui.label(self.settings.out.display().to_string());
                    if ui.button("Change...").clicked() && self.folder_task.is_none() {
                        self.folder_task = Some((false, work::dialog(ui.ctx(), || rfd::FileDialog::new().pick_folder())));
                    }
                });
            });
            ui.add_space(10.0);
            let running = self.job.as_ref().is_some_and(|j| !j.progress.finished.load(Relaxed));
            if ui.add_enabled_ui(!running, |ui| ui.add_sized(vec2(150.0, 34.0), egui::Button::new(RichText::new("Start export").strong().size(15.0)))).inner.clicked() {
                let c = self.export.choice;
                let what = match c {
                    c if c < k && self.export.csv => What::Csv(Kind::ALL[c]),
                    c if c < k => What::Json(Kind::ALL[c]),
                    c if c == k => What::Music(self.settings.sound()),
                    c if c == k + 1 => What::Sounds(self.settings.sound()),
                    c if c == k + 2 => What::Models,
                    c if c == k + 3 => What::Sprites,
                    c if c == k + 4 => What::Textures,
                    _ => What::Raw(self.export.raw),
                };
                let ids = self.export.ids.trim();
                if ids.is_empty() {
                    self.start_job(names[c].clone(), what, None);
                } else {
                    match crate::cli::parse_ids(ids) {
                        Ok(i) => self.start_job(names[c].clone(), what, Some(i)),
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
        });
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            title(ui, "Missing files");
            if ui.checkbox(&mut self.settings.download, "Download files from Jagex when you open something the game has not downloaded yet").changed() {
                if let Some(c) = &self.cache {
                    c.download.store(self.settings.download, Relaxed);
                }
            }
            ui.label(RichText::new("Most music needs this. Downloads go to this program's own folder, never into the game's.").weak());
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
            ui.label("Successor to Viller's RuneScape Cache Tools. File layouts were checked against the work of the rsmv project.");
            ui.label(RichText::new("Not made or supported by Jagex. The game's content belongs to Jagex Ltd.").weak());
        });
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
fn ranges(mut ids: Vec<u32>) -> String {
    ids.sort_unstable();
    ids.dedup();
    let parts = ids.chunk_by(|a, b| a + 1 == *b).map(|c| if c.len() == 1 { c[0].to_string() } else { format!("{}-{}", c[0], c[c.len() - 1]) });
    parts.collect::<Vec<_>>().join(", ")
}

/// Checkerboard, so that transparent parts are visible.
fn checker(ui: &egui::Ui, r: egui::Rect) {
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

/// Current date and time in UTC for folder names, such as 2026-12-25 14.30.05.
fn stamp() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, s) = ((t / 86400) as i64, t % 86400);
    // Civil date from day count.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{y:04}-{m:02}-{d:02} {:02}.{:02}.{:02}", s / 3600, s / 60 % 60, s % 60)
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
