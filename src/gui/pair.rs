//! Two things next to each other, with what differs between them.
use super::detail::{Data, Detail, Line};
use super::pages::{checker, label_of};
use super::{App, Page};
use crate::cache::Cache;
use crate::search::Query;
use eframe::egui::{self, Color32, RichText, Sense, vec2};
use std::collections::HashMap;
use std::sync::Arc;

type Cell = (String, Option<(Page, u32)>, Option<Color32>);
/// One property of both.
#[derive(Debug, PartialEq)]
struct Both {
    depth: usize,
    key: String,
    cells: [Option<Cell>; 2],
}
impl Both {
    fn same(&self) -> bool {
        self.cells[0] == self.cells[1]
    }
}

pub struct Pair {
    pub what: [Option<(Page, u32)>; 2],
    pub details: [Option<Detail>; 2],
    /// The kind of thing that is picked from.
    page: Page,
    find: [String; 2],
    /// Turning one turns the other.
    together: bool,
    /// Hides what is the same.
    differ: bool,
    table: Option<Vec<Both>>,
}
impl Default for Pair {
    fn default() -> Self {
        Self { what: [None; 2], details: [None, None], page: Page::Data(crate::cache::Kind::Item), find: Default::default(), together: true, differ: false, table: None }
    }
}
impl Pair {
    pub fn busy(&self) -> bool {
        self.details.iter().flatten().any(|d| d.busy())
    }
    /// What can be compared.
    pub fn has(page: Page) -> bool {
        page.is_list() && !matches!(page, Page::Music | Page::Sounds | Page::Files(_) | Page::Transmogs)
    }
    pub fn set(&mut self, i: usize, to: Option<(Page, u32)>) {
        self.what[i] = to;
        self.details[i] = None;
        self.table = None;
        self.find[i].clear();
        if let Some((p, _)) = to {
            self.page = p;
        }
    }
    fn data(&self, i: usize) -> Option<&Data> {
        self.details[i].as_ref()?.data.as_ref()?.as_ref().ok()
    }
}

/// Puts the same properties of both on one line, in the order of the first.
fn join(a: &[Line], b: &[Line]) -> Vec<Both> {
    // A property is known by its place: the lines above it that it belongs to, and which of several.
    let places = |l: &[Line]| {
        let (mut path, mut seen): (Vec<String>, HashMap<String, usize>) = Default::default();
        let mut out = vec![];
        for x in l {
            path.truncate(x.depth);
            path.push(x.key.clone());
            let p = path.join("\0");
            let n = seen.entry(p.clone()).or_default();
            *n += 1;
            out.push(format!("{p}\0{n}"));
        }
        out
    };
    let (pa, pb) = (places(a), places(b));
    let cell = |l: &Line| Some((l.value.clone(), l.link, l.colour));
    let at: HashMap<&String, usize> = pb.iter().enumerate().map(|(i, p)| (p, i)).collect();
    let in_a: std::collections::HashSet<&String> = pa.iter().collect();
    // What only the second has goes behind the line that is before it there.
    let mut extra: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
    let mut last = None;
    for (i, p) in pb.iter().enumerate() {
        if in_a.contains(p) { last = Some(i) } else { extra.entry(last).or_default().push(i) }
    }
    let mut out: Vec<Both> = vec![];
    let add = |after: Option<usize>, out: &mut Vec<Both>| {
        for i in extra.get(&after).into_iter().flatten() {
            out.push(Both { depth: b[*i].depth, key: b[*i].key.clone(), cells: [None, cell(&b[*i])] });
        }
    };
    add(None, &mut out);
    for (l, p) in a.iter().zip(&pa) {
        let other = at.get(p).copied();
        out.push(Both { depth: l.depth, key: l.key.clone(), cells: [cell(l), other.and_then(|i| cell(&b[i]))] });
        if other.is_some() {
            add(other, &mut out);
        }
    }
    out
}
/// How much more the second is, for plain numbers.
fn more(b: &Both) -> Option<i64> {
    let n = |c: &Option<Cell>| c.as_ref().filter(|c| c.1.is_none() && c.2.is_none()).and_then(|c| c.0.parse::<i64>().ok());
    n(&b.cells[1])?.checked_sub(n(&b.cells[0])?).filter(|d| *d != 0)
}

impl App {
    /// Takes a thing to the page: as the first one, or as the second when one waits there already.
    pub(super) fn compare_with(&mut self, page: Page, id: u32) {
        let p = &mut self.pair;
        match p.what {
            [Some(a), None] if a != (page, id) => p.set(1, Some((page, id))),
            [Some(a), None] if a == (page, id) => {}
            _ => {
                p.set(1, None);
                p.set(0, Some((page, id)));
            }
        }
        self.go(Page::Pair, None);
    }

    pub(super) fn pair_page(&mut self, ui: &mut egui::Ui, cache: &Arc<Cache>) {
        let ctx = ui.ctx().clone();
        let mut p = std::mem::take(&mut self.pair);
        for i in 0..2 {
            if let (Some((page, id)), None) = (p.what[i], &p.details[i]) {
                let mut d = Detail::new(&ctx, cache.clone(), page, id, self.settings.play);
                d.viewer.second = i == 1;
                p.details[i] = Some(d);
            }
            if let Some(d) = &mut p.details[i] {
                d.update(&ctx);
                d.viewer.second = i == 1;
            }
        }
        if p.details.iter().flatten().any(|d| d.viewer.shown.is_some()) {
            self.stage.update(&ctx, cache, &self.settings.around);
        }
        ui.horizontal(|ui| {
            self.header(ui);
            ui.checkbox(&mut p.together, "Turn together").on_hover_text("Turning or zooming one does the same with the other");
            ui.checkbox(&mut p.differ, "Only differences");
            if p.what.iter().any(Option::is_some) && ui.button("Swap").clicked() {
                p.what.swap(0, 1);
                p.details.swap(0, 1);
                p.find.swap(0, 1);
                p.table = None;
            }
        });
        ui.add_space(6.0);
        let before = [0, 1].map(|i| p.details[i].as_ref().map(|d| (d.view.cam, d.view.spin)));
        let mut go = None;
        // Pictures take half of the height, the table the rest.
        let height = (ui.available_height() * 0.36).max(150.0);
        ui.columns(2, |uis| {
            for (i, ui) in uis.iter_mut().enumerate() {
                ui.push_id(("pair", i), |ui| self.pair_side(ui, &mut p, i, height, cache, &mut go));
            }
        });
        if let ([Some(a), Some(b)], true) = (before, p.together) {
            let now = [0, 1].map(|i| p.details[i].as_ref().map(|d| (d.view.cam, d.view.spin)));
            if let [Some(x), Some(y)] = now {
                for (moved, was, to, from) in [(x, a, 1, 0), (y, b, 0, 1)] {
                    let of = |c: &crate::raster::Camera| (c.yaw, c.pitch, c.zoom, c.pan, c.textures, c.wire);
                    if of(&moved.0) == of(&was.0) && moved.1 == was.1 {
                        continue;
                    }
                    // By as much, because things can start from different sides.
                    if let [Some(f), Some(t)] = [from, to].map(|i| p.details[i].as_ref().map(|d| d.view.cam)) {
                        let v = &mut p.details[to].as_mut().unwrap().view;
                        v.cam = crate::raster::Camera { yaw: t.yaw + moved.0.yaw - was.0.yaw, pitch: t.pitch + moved.0.pitch - was.0.pitch, zoom: t.zoom * moved.0.zoom / was.0.zoom, pan: f.pan, textures: f.textures, wire: f.wire, ..t };
                        v.spin = moved.1;
                    }
                    break;
                }
            }
        }
        if p.table.is_none() {
            if let (Some(a), Some(b)) = (p.data(0), p.data(1)) {
                p.table = Some(join(&a.lines, &b.lines));
            }
        }
        ui.add_space(6.0);
        if let Some(t) = &p.table {
            let rows: Vec<&Both> = t.iter().filter(|b| !p.differ || !b.same()).collect();
            let n = t.iter().filter(|b| !b.same()).count();
            ui.label(RichText::new(if n == 0 { "Both have the same properties".into() } else { format!("{n} properties differ") }).weak());
            table(ui, &rows, &mut go);
        } else if p.what.iter().any(Option::is_none) {
            ui.label(RichText::new("Pick two things above. The Compare button next to the details of anything brings it here too.").weak());
        }
        self.pair = p;
        if let Some((page, id)) = go {
            self.go(page, Some(id));
        }
    }

    /// One of the two: how it is chosen, its name and its picture.
    fn pair_side(&mut self, ui: &mut egui::Ui, p: &mut Pair, i: usize, height: f32, cache: &Arc<Cache>, go: &mut Option<(Page, u32)>) {
        let Some((page, id)) = p.what[i] else {
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("kind").width(130.0).height(440.0).selected_text(p.page.title()).show_ui(ui, |ui| {
                    for k in Page::lists().into_iter().filter(|k| Pair::has(*k)) {
                        ui.selectable_value(&mut p.page, k, k.title());
                    }
                });
                ui.add(egui::TextEdit::singleline(&mut p.find[i]).hint_text("Name or number").desired_width(f32::INFINITY));
            });
            self.load(p.page, cache);
            let Some(Ok(rows)) = self.lists.get(&p.page).and_then(|l| l.rows.as_ref()) else {
                ui.spinner();
                return;
            };
            let rows = rows.clone();
            let (best, _, all) = Query::new(&p.find[i]).best(&rows, 30);
            if all == 0 && !p.find[i].trim().is_empty() {
                ui.label(RichText::new("Nothing found").weak());
            }
            let mut pick = None;
            egui::ScrollArea::vertical().max_height(height + 60.0).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                for r in best.iter().map(|b| &rows[*b as usize]) {
                    if self.tile(ui, Some(p.page), &p.page.key(), r.id, &label_of(p.page, r), &r.id.to_string()) {
                        pick = Some(r.id);
                    }
                }
            });
            if let Some(id) = pick {
                p.set(i, Some((p.page, id)));
            }
            return;
        };
        let mut change = false;
        ui.horizontal(|ui| {
            if ui.button("Change").on_hover_text("Pick something else").clicked() {
                change = true;
            }
            let title = p.data(i).map_or(String::new(), |d| d.title.clone());
            let r = ui.add(egui::Label::new(RichText::new(title).size(17.0).strong()).truncate().sense(Sense::click())).on_hover_text("Open it");
            if r.clicked() {
                *go = Some((page, id));
            }
        });
        let d = p.details[i].as_mut().unwrap();
        ui.label(RichText::new(format!("{} {id}", page.single())).weak());
        match &d.data {
            None => drop(ui.spinner()),
            Some(Err(e)) => drop(ui.colored_label(ui.visuals().error_fg_color, format!("{e:#}"))),
            Some(Ok(x)) if matches!(x.scene, Some(Ok(_))) => {
                if let Some(what) = d.viewer.ui(ui, cache, page, id, &mut d.view, height, &mut self.stage, &mut self.settings) {
                    let c = ui.visuals().extreme_bg_color;
                    let name = if x.internal.is_empty() { &x.title } else { &x.internal };
                    if let Some((ext, make)) = d.viewer.save(cache, page, id, &d.view, [c.r(), c.g(), c.b()], self.stage.backdrop.clone(), &self.settings, what) {
                        self.save_file(crate::export::file_name(id, name, ext), make);
                    }
                }
            }
            Some(Ok(_)) => {
                if let Some(t) = d.textures.first() {
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
                    checker(ui, r);
                    let s = t.resolution_vec2();
                    let k = ((r.width() - 16.0) / s.x).min((r.height() - 16.0) / s.y).min(4.0);
                    let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                    ui.painter_at(r).image(t.id(), egui::Rect::from_center_size(r.center(), s * k), uv, Color32::WHITE);
                }
            }
        }
        if change {
            p.set(i, None);
            p.page = page;
        }
    }
}

fn table(ui: &mut egui::Ui, rows: &[&Both], go: &mut Option<(Page, u32)>) {
    let (row, accent) = (22.0, super::accent(ui));
    egui::ScrollArea::vertical().id_salt("pair table").auto_shrink([false, false]).show_rows(ui, row, rows.len(), |ui, range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for i in range {
            let b = rows[i];
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), row), Sense::hover());
            let v = ui.visuals().clone();
            if i % 2 == 0 {
                ui.painter().rect_filled(r, 3.0, v.faint_bg_color);
            }
            let key = (r.width() * 0.28).min(260.0);
            let half = (r.width() - key) / 2.0;
            let cell = |x: f32, w: f32| egui::Rect::from_min_size(egui::pos2(r.left() + x, r.top()), vec2((w - 6.0).max(1.0), row));
            let mut put = |at: egui::Rect, text: RichText, link: Option<(Page, u32)>| {
                let mut u = ui.new_child(egui::UiBuilder::new().max_rect(at).layout(egui::Layout::left_to_right(egui::Align::Center)));
                let l = egui::Label::new(text).truncate();
                match link {
                    Some(to) => {
                        if u.add(l.sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            *go = Some(to);
                        }
                    }
                    None => drop(u.add(l)),
                }
            };
            let indent = 8.0 + b.depth as f32 * 14.0;
            put(cell(indent, key - indent), RichText::new(&b.key).color(v.weak_text_color()), None);
            for (n, c) in b.cells.iter().enumerate() {
                let mut x = key + n as f32 * half;
                let Some((value, link, colour)) = c else {
                    put(cell(x, half), RichText::new("-").color(v.weak_text_color()), None);
                    continue;
                };
                if let Some(c) = colour {
                    put(cell(x, 18.0), RichText::new("■").color(*c), None);
                    x += 20.0;
                }
                let mut t = value.lines().next().unwrap_or("").to_string();
                if let (1, Some(d)) = (n, more(b)) {
                    t += &format!("  ({d:+})");
                }
                let mut t = RichText::new(t);
                if link.is_some() {
                    t = t.color(accent);
                }
                if !b.same() {
                    t = t.strong();
                }
                put(cell(x, half - (x - key - n as f32 * half)), t, *link);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn line(depth: usize, key: &str, value: &str) -> Line {
        Line { depth, key: key.into(), value: value.into(), link: None, colour: None }
    }
    #[test]
    fn side_by_side() {
        let a = [line(0, "name", "Whip"), line(0, "parameters", "2 entries"), line(1, "tier", "70"), line(1, "slot", "3"), line(0, "material", "x"), line(0, "material", "y")];
        let b = [line(0, "examine", "Old"), line(0, "name", "Whip"), line(0, "parameters", "2 entries"), line(1, "tier", "85"), line(1, "style", "melee"), line(0, "tier", "1"), line(0, "material", "x")];
        let t = join(&a, &b);
        let show: Vec<String> = t.iter().map(|b| format!("{}:{}|{}", b.key, b.cells[0].as_ref().map_or("-", |c| &c.0), b.cells[1].as_ref().map_or("-", |c| &c.0))).collect();
        assert_eq!(show, ["examine:-|Old", "name:Whip|Whip", "parameters:2 entries|2 entries", "tier:70|85", "style:-|melee", "tier:-|1", "slot:3|-", "material:x|x", "material:y|-"]);
        assert_eq!((more(&t[3]), more(&t[1]), more(&t[4])), (Some(15), None, None));
    }
}
