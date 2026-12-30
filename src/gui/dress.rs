//! The model viewer: a player character with a wardrobe.
use super::detail::View;
use super::pages::{star, title};
use super::viewer::{Named, Shown, Viewer};
use super::work::{Task, take};
use super::{ACCENT, App, Page, accent};
use crate::cache::{Cache, Kind};
use crate::outfit::{self, COLOURS, GROUPS, Look, NOTHING, PARTS, SLOTS, Shared, Wardrobe};
use anyhow::Result;
use eframe::egui::{self, Color32, RichText, Sense, vec2};
use std::sync::Arc;

const ITEMS: Page = Page::Data(Kind::Item);

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Tab {
    #[default]
    Outfits,
    Pieces,
    Body,
}
struct Built {
    shown: Shown,
    own: Named,
    missing: Vec<String>,
}
#[derive(Default)]
pub struct Dress {
    pub wardrobe: Option<Result<Shared>>,
    task: Option<Task<Result<Shared>>>,
    pub view: Option<View>,
    pub viewer: Viewer,
    build: Option<(Look, Task<Result<Built>>)>,
    pub built: Option<Look>,
    missing: Vec<String>,
    error: Option<String>,
    pub tab: Tab,
    pub slot: Option<u8>,
    pub group: Option<&'static str>,
    pub find: [String; 2],
    only_favorites: bool,
    /// Search the visible pieces were made for.
    applied: Option<(String, Option<u8>, Option<Vec<u32>>)>,
    pieces: Vec<u32>,
    name: String,
    /// Name of the outfit put on last.
    pub last: String,
    /// Something to put on as soon as the wardrobe is there.
    pub next: Option<Next>,
}
pub enum Next {
    Item(u32),
    Outfit(String),
}
impl Dress {
    pub fn busy(&self) -> bool {
        self.task.is_some() || self.build.is_some() || self.viewer.busy() || self.next.is_some() || self.view.as_ref().is_some_and(|v| v.busy())
    }
}

/// One line of the list of outfits.
enum Line<'a> {
    Head(&'a str, usize),
    Own(usize),
    Preset(usize),
}

impl App {
    /// Shows a piece of clothing on the character.
    pub(super) fn try_on(&mut self, item: u32) {
        self.dress.next = Some(Next::Item(item));
        self.go(Page::Dress, None);
    }

    pub(super) fn dress_page(&mut self, ui: &mut egui::Ui, cache: Arc<Cache>) {
        let mut d = std::mem::take(&mut self.dress);
        self.dress_with(ui, &cache, &mut d);
        // A link on this page may have asked for something meanwhile.
        d.next = d.next.take().or(self.dress.next.take());
        self.dress = d;
    }
    fn dress_with(&mut self, ui: &mut egui::Ui, cache: &Arc<Cache>, d: &mut Dress) {
        let ctx = ui.ctx().clone();
        if d.wardrobe.is_none() && d.task.is_none() {
            let c = cache.clone();
            d.task = Some(Task::new(&ctx, move || Wardrobe::load(&c).map(Arc::new)));
        }
        if let Some(r) = take(&mut d.task) {
            d.wardrobe = Some(r);
        }
        let w = match &d.wardrobe {
            Some(Ok(w)) => w.clone(),
            Some(Err(e)) => {
                ui.horizontal(|ui| self.header(ui));
                ui.colored_label(ui.visuals().error_fg_color, format!("The clothes of this cache cannot be read: {e:#}"));
                return;
            }
            None => {
                ui.horizontal(|ui| self.header(ui));
                ui.centered_and_justified(|ui| ui.spinner());
                return;
            }
        };
        match d.next.take() {
            Some(Next::Item(i)) => {
                w.wear(&mut self.settings.look, i);
                d.last.clear();
            }
            Some(Next::Outfit(n)) => {
                if let Some(p) = w.presets.iter().find(|p| p.name.eq_ignore_ascii_case(&n)) {
                    w.put_on(&mut self.settings.look, p);
                    d.last = p.name.clone();
                }
            }
            None => {}
        }

        ui.horizontal(|ui| {
            self.header(ui);
            ui.add_space(8.0);
            let look = &mut self.settings.look;
            for (woman, t) in [(false, "Man"), (true, "Woman")] {
                if ui.selectable_label(look.woman == woman, t).clicked() && look.woman != woman {
                    look.woman = woman;
                    // Some outfits have other pieces for a woman.
                    if let Some(p) = w.presets.iter().find(|p| p.name == d.last && !p.over) {
                        w.put_on(look, p);
                    }
                }
            }
            ui.add_space(8.0);
            if ui.button("Surprise me").on_hover_text("A random outfit, from the chosen kind").clicked() {
                let l: Vec<_> = w.presets.iter().filter(|p| !p.over && d.group.is_none_or(|g| g == p.group)).collect();
                if !l.is_empty() {
                    let s = &mut self.playlist_seed;
                    *s ^= *s << 13;
                    *s ^= *s >> 7;
                    *s ^= *s << 17;
                    let p = l[(*s % l.len() as u64) as usize];
                    w.put_on(look, p);
                    d.last = p.name.clone();
                }
            }
            if ui.add_enabled(!look.worn.is_empty(), egui::Button::new("Take everything off")).clicked() {
                look.worn.clear();
                d.last.clear();
            }
            let n = if d.last.is_empty() { "Character" } else { &d.last };
            let s = crate::kit::Source::Person(Box::new(self.settings.look.clone()));
            self.kit_buttons(ui, &s, n);
            if !d.last.is_empty() {
                ui.label(RichText::new(&d.last).strong());
            }
        });
        ui.add_space(6.0);
        let wide = ui.available_width();
        egui::Panel::left("wardrobe")
            .resizable(true)
            .default_size(400.0)
            .size_range(330.0..=(wide - 420.0).max(331.0))
            .frame(egui::Frame::new().inner_margin(egui::Margin { right: 12, ..Default::default() }))
            .show(ui, |ui| {
                self.slots(ui, &w, d);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    for (t, n) in [(Tab::Outfits, "Outfits"), (Tab::Pieces, "Single pieces"), (Tab::Body, "Body and colours")] {
                        ui.selectable_value(&mut d.tab, t, n);
                    }
                });
                ui.add_space(4.0);
                match d.tab {
                    Tab::Outfits => self.outfits(ui, &w, d),
                    Tab::Pieces => self.pieces(ui, &w, d),
                    Tab::Body => self.body(ui, &w),
                }
            });

        // Built again after every change; the old one stays until the new one is there.
        if let Some(r) = d.build.as_ref().and_then(|b| b.1.poll()) {
            let (look, _) = d.build.take().unwrap();
            d.error = None;
            match r.unwrap_or_else(|_| Err(anyhow::anyhow!("an internal error stopped this"))) {
                Ok(b) => {
                    d.viewer.change(&ctx, cache, b.shown, b.own, self.settings.play);
                    d.missing = b.missing;
                }
                Err(e) => d.error = Some(format!("{e:#}")),
            }
            d.built = Some(look);
        }
        if d.build.is_none() && d.built.as_ref() != Some(&self.settings.look) {
            let (c, w, l) = (cache.clone(), w.clone(), self.settings.look.clone());
            let make = move || {
                let (s, missing) = outfit::scene(&c, &w, &l, 1024)?;
                Ok(Built { shown: Shown::new(Arc::new(s)), own: outfit::movements(&c, &w, &l), missing })
            };
            d.build = Some((self.settings.look.clone(), Task::new(&ctx, make)));
        }
        d.viewer.update();
        self.stage.update(&ctx, cache, &self.settings.around);
        egui::CentralPanel::no_frame().show(ui, |ui| {
            if let Some(e) = &d.error {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            if !d.missing.is_empty() {
                let t = format!("Not on this computer, so not shown: {}", d.missing.join(", "));
                ui.label(RichText::new(t).color(ui.visuals().warn_fg_color)).on_hover_text(format!("The settings can allow downloading missing files from {}.", crate::sys::FROM));
            }
            if d.viewer.shown.is_none() {
                if d.error.is_none() {
                    ui.centered_and_justified(|ui| ui.spinner());
                }
                return;
            }
            let h = d.viewer.room(ui.available_height());
            let view = d.view.get_or_insert_with(View::new);
            if let Some(what) = d.viewer.ui(ui, cache, Page::Dress, 0, view, h, &mut self.stage, &mut self.settings) {
                let c = ui.visuals().extreme_bg_color;
                if let Some((ext, make)) = d.viewer.save(cache, Page::Dress, 0, view, [c.r(), c.g(), c.b()], self.stage.backdrop.clone(), &self.settings, what) {
                    let n = if d.last.is_empty() { "Character".into() } else { crate::export::safe_name(&d.last) };
                    self.save_file(format!("{n}.{ext}"), make);
                }
            }
        });
    }

    /// What is worn, by place.
    fn slots(&mut self, ui: &mut egui::Ui, w: &Shared, d: &mut Dress) {
        let size = ((ui.available_width() - 6.0 * 4.0) / 7.0).floor().min(64.0);
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        for line in SLOTS.chunks(7) {
            ui.horizontal(|ui| {
                for (s, name) in line {
                    let (r, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
                    let v = ui.visuals().clone();
                    let on = d.tab == Tab::Pieces && d.slot == Some(*s);
                    ui.painter().rect_filled(r, 6.0, if on { v.selection.bg_fill } else if resp.hovered() { v.widgets.hovered.weak_bg_fill } else { v.faint_bg_color });
                    let worn = self.settings.look.worn.get(s).copied();
                    match worn {
                        Some(i) => self.thumb(ui, ITEMS, i, r.shrink(4.0)),
                        None => drop(ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, name, egui::FontId::proportional(10.0), v.weak_text_color())),
                    }
                    let worn = worn.and_then(|i| w.pieces.get(&i));
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, *name));
                    if resp.clicked() {
                        (d.tab, d.slot) = (Tab::Pieces, Some(*s));
                    }
                    if resp.secondary_clicked() {
                        self.settings.look.worn.remove(s);
                    }
                    resp.on_hover_text(match worn {
                        Some(p) => format!("{name}: {}\nClick to choose another, right-click to take it off", p.title()),
                        None => format!("{name}\nClick to choose something"),
                    });
                }
            });
        }
        ui.reset_style();
    }

    fn outfits(&mut self, ui: &mut egui::Ui, w: &Shared, d: &mut Dress) {
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("kind").width(150.0).height(460.0).selected_text(d.group.unwrap_or("All kinds")).show_ui(ui, |ui| {
                ui.selectable_value(&mut d.group, None, "All kinds");
                for g in GROUPS {
                    ui.selectable_value(&mut d.group, Some(g), g);
                }
            });
            let r = ui.add(egui::TextEdit::singleline(&mut d.find[0]).hint_text("Search outfits").desired_width(f32::INFINITY));
            if std::mem::take(&mut self.focus_find) {
                r.request_focus();
            }
        });
        ui.horizontal(|ui| {
            let hint = "Name to save what is worn now";
            ui.add(egui::TextEdit::singleline(&mut d.name).hint_text(hint).desired_width(ui.available_width() - 60.0));
            let name = d.name.trim();
            if ui.add_enabled(!name.is_empty() && !self.settings.look.worn.is_empty(), egui::Button::new("Save")).clicked() {
                let items: Vec<u32> = self.settings.look.worn.values().copied().collect();
                match self.settings.outfits.iter_mut().find(|o| o.0 == name) {
                    Some(o) => o.1 = items,
                    None => self.settings.outfits.push((name.into(), items)),
                }
                d.last = name.into();
                d.name.clear();
            }
        });
        let find = d.find[0].trim().to_lowercase();
        let hit = |n: &str| find.is_empty() || { let n = n.to_lowercase(); find.split_whitespace().all(|x| n.contains(x)) };
        let mut lines = vec![];
        let own: Vec<usize> = self.settings.outfits.iter().enumerate().filter(|o| d.group.is_none() && hit(&o.1.0)).map(|o| o.0).collect();
        if !own.is_empty() {
            lines.push(Line::Head("My outfits", own.len()));
            lines.extend(own.into_iter().map(Line::Own));
        }
        for g in GROUPS.into_iter().filter(|g| d.group.is_none_or(|x| x == *g)) {
            // A word of the kind finds all of it: "barrows", "christmas".
            let l: Vec<usize> = w.presets.iter().enumerate().filter(|(_, p)| p.group == g && (hit(&p.name) || hit(g))).map(|x| x.0).collect();
            if !l.is_empty() {
                lines.push(Line::Head(g, l.len()));
                lines.extend(l.into_iter().map(Line::Preset));
            }
        }
        if lines.is_empty() {
            ui.label(RichText::new("No outfit has this name").weak());
        }
        let mut wear = None;
        let mut remove = None;
        let woman = self.settings.look.woman;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("outfits").auto_shrink([false, false]).show_rows(ui, 42.0, lines.len(), |ui, range| {
            for line in &lines[range] {
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width() - 10.0, 42.0), Sense::click());
                let v = ui.visuals().clone();
                let (name, items, over) = match line {
                    Line::Head(t, n) => {
                        ui.painter().text(r.left_bottom() + vec2(4.0, -8.0), egui::Align2::LEFT_BOTTOM, format!("{t}  ({n})"), egui::FontId::proportional(14.5), accent(ui));
                        continue;
                    }
                    Line::Own(i) => (&self.settings.outfits[*i].0, self.settings.outfits[*i].1.clone(), false),
                    Line::Preset(i) => (&w.presets[*i].name, w.presets[*i].items[woman as usize].clone(), w.presets[*i].over),
                };
                let name = name.clone();
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name.as_str()));
                if d.last == name {
                    ui.painter().rect_filled(r, 6.0, v.selection.bg_fill);
                } else if resp.hovered() {
                    ui.painter().rect_filled(r, 6.0, v.widgets.hovered.weak_bg_fill);
                }
                let mut x = r.right() - 20.0;
                if let Line::Own(i) = line {
                    if ui.put(egui::Rect::from_center_size(egui::pos2(x, r.center().y), vec2(24.0, 24.0)), egui::Button::new("✖").frame(false)).on_hover_text("Forget this outfit").clicked() {
                        remove = Some(*i);
                    }
                    x -= 28.0;
                }
                let show = items.len().min(5);
                for (k, i) in items.iter().take(show).enumerate() {
                    let at = egui::pos2(x - 32.0 * (show - 1 - k) as f32, r.center().y);
                    self.thumb(ui, ITEMS, *i, egui::Rect::from_center_size(at, vec2(30.0, 30.0)));
                }
                let end = x - 32.0 * show as f32 + 10.0;
                let mut job = egui::text::LayoutJob::simple_singleline(name.clone(), egui::FontId::proportional(14.0), v.text_color());
                job.wrap = egui::text::TextWrapping::truncate_at_width((end - r.left() - 12.0).max(40.0));
                let g = ui.painter().layout_job(job);
                ui.painter().galley(egui::pos2(r.left() + 10.0, r.center().y - g.size().y / 2.0), g, v.text_color());
                if resp.clicked() {
                    wear = Some((name.clone(), items.clone(), over));
                }
                resp.on_hover_ui(|ui| {
                    ui.label(RichText::new(&name).strong());
                    items.iter().filter_map(|i| w.pieces.get(i)).for_each(|p| drop(ui.label(p.title())));
                    if over {
                        ui.label(RichText::new("Put on over what is worn").weak());
                    }
                });
            }
        });
        if let Some((name, items, over)) = wear {
            if !over {
                self.settings.look.worn.clear();
                d.last = name;
            }
            items.iter().for_each(|i| w.wear(&mut self.settings.look, *i));
        }
        if let Some(i) = remove {
            self.settings.outfits.remove(i);
        }
    }

    fn pieces(&mut self, ui: &mut egui::Ui, w: &Shared, d: &mut Dress) {
        ui.horizontal(|ui| {
            let name = |s: Option<u8>| s.and_then(|s| SLOTS.iter().find(|x| x.0 == s)).map_or("All places", |x| x.1);
            egui::ComboBox::from_id_salt("place").width(110.0).height(460.0).selected_text(name(d.slot)).show_ui(ui, |ui| {
                ui.selectable_value(&mut d.slot, None, "All places");
                for (s, n) in SLOTS {
                    ui.selectable_value(&mut d.slot, Some(s), n);
                }
            });
            ui.toggle_value(&mut d.only_favorites, "★").on_hover_text("Only favorites");
            let r = ui.add(egui::TextEdit::singleline(&mut d.find[1]).hint_text("Search name or number").desired_width(f32::INFINITY));
            if std::mem::take(&mut self.focus_find) {
                r.request_focus();
            }
        });
        let key = ITEMS.key();
        let want = (d.find[1].trim().to_lowercase(), d.slot, d.only_favorites.then(|| self.settings.favorites.ids(&key)));
        if d.applied.as_ref() != Some(&want) {
            let hit = |p: &&outfit::Piece| {
                want.1.is_none_or(|s| s == p.slot) && want.2.as_ref().is_none_or(|f| f.binary_search(&p.id).is_ok()) && want.0.split_whitespace().all(|x| p.find.contains(x))
            };
            d.pieces = w.pieces.values().filter(hit).map(|p| p.id).collect();
            d.applied = Some(want);
        }
        ui.label(RichText::new(format!("{} pieces. Click one to put it on or take it off.", d.pieces.len())).weak());
        let mut change = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt(("pieces", d.slot)).auto_shrink([false, false]).show_rows(ui, 44.0, d.pieces.len(), |ui, range| {
            for id in &d.pieces[range] {
                let p = &w.pieces[id];
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width() - 10.0, 44.0), Sense::click());
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, p.title()));
                let v = ui.visuals().clone();
                let worn = self.settings.look.worn.get(&p.slot) == Some(id);
                if worn {
                    ui.painter().rect_filled(r, 6.0, v.selection.bg_fill);
                } else if resp.hovered() {
                    ui.painter().rect_filled(r, 6.0, v.widgets.hovered.weak_bg_fill);
                }
                self.thumb(ui, ITEMS, *id, egui::Rect::from_center_size(egui::pos2(r.left() + 25.0, r.center().y), vec2(38.0, 38.0)));
                let below = format!("{id}  {}", p.internal);
                for (text, size, y, colour) in [(p.title(), 14.0, -7.0, v.text_color()), (&below, 11.0, 10.0, v.weak_text_color())] {
                    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), egui::FontId::proportional(size), colour);
                    job.wrap = egui::text::TextWrapping::truncate_at_width(r.width() - 86.0);
                    let g = ui.painter().layout_job(job);
                    ui.painter().galley(egui::pos2(r.left() + 52.0, r.center().y + y - g.size().y / 2.0), g, colour);
                }
                self.wiki_menu(&resp, ITEMS, *id, p.title());
                let on = self.settings.favorites.has(&key, *id);
                if star(ui, egui::pos2(r.right() - 16.0, r.center().y), resp.id, on, resp.hovered() || worn) {
                    self.settings.favorites.toggle(&key, *id, p.title());
                } else if resp.clicked() {
                    change = Some((*id, p.slot, worn));
                }
            }
        });
        if let Some((id, slot, worn)) = change {
            d.last.clear();
            if worn {
                self.settings.look.worn.remove(&slot);
            } else {
                w.wear(&mut self.settings.look, id);
            }
        }
    }

    fn body(&mut self, ui: &mut egui::Ui, w: &Shared) {
        let look = &mut self.settings.look;
        let sex = look.woman as usize;
        egui::ScrollArea::vertical().id_salt("body").auto_shrink([false, false]).show(ui, |ui| {
            title(ui, "Body");
            ui.label(RichText::new("Shown where nothing is worn over it.").weak());
            egui::Grid::new("parts").num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
                for (i, (name, _, usual)) in PARTS.iter().enumerate() {
                    let kits = &w.kits[sex][i];
                    if kits.is_empty() {
                        continue;
                    }
                    ui.label(*name);
                    // Only a beard can be left out.
                    let mut all: Vec<u32> = if i == 1 { vec![NOTHING] } else { vec![] };
                    all.extend(kits);
                    let now = look.parts[sex].get(&(i as u8)).copied().or(usual[sex]);
                    let at = all.iter().position(|k| Some(*k) == now).unwrap_or(0);
                    let mut to = at;
                    ui.horizontal(|ui| {
                        if ui.button("⏴").on_hover_text("Previous").clicked() {
                            to = (at + all.len() - 1) % all.len();
                        }
                        let label = if all[at] == NOTHING { "none".to_string() } else { format!("{} of {}", at + 1, all.len()) };
                        ui.add_sized([80.0, 20.0], egui::Label::new(label));
                        if ui.button("⏵").on_hover_text("Next").clicked() {
                            to = (at + 1) % all.len();
                        }
                    });
                    ui.end_row();
                    if to != at {
                        look.parts[sex].insert(i as u8, all[to]);
                    }
                }
            });
            ui.add_space(8.0);
            title(ui, "Colours");
            ui.label(RichText::new("The game's own choices.").weak());
            egui::Grid::new("colours").num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
                for (i, (name, ..)) in COLOURS.iter().enumerate() {
                    let list = &w.colours[i];
                    let at = w.colour(look, i);
                    let Some(now) = list.get(at) else { continue };
                    ui.label(*name);
                    let square = |ui: &mut egui::Ui, c: [u8; 3], on: bool, size: f32| {
                        let (r, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
                        ui.painter().rect_filled(r, 4.0, Color32::from_rgb(c[0], c[1], c[2]));
                        if on || resp.hovered() {
                            ui.painter().rect_stroke(r, 4.0, egui::Stroke::new(2.0, ACCENT), egui::StrokeKind::Outside);
                        }
                        resp
                    };
                    ui.horizontal(|ui| {
                        let r = square(ui, now.rgb, false, 22.0);
                        ui.label(&now.name);
                        egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                            ui.set_width(330.0);
                            egui::ScrollArea::vertical().max_height(330.0).show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
                                    for (k, c) in list.iter().enumerate() {
                                        if square(ui, c.rgb, k == at, 22.0).on_hover_text(&c.name).clicked() {
                                            look.colours.insert(i as u8, k as u16);
                                        }
                                    }
                                });
                            });
                        });
                        r.on_hover_text("Click to choose");
                    });
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
            if ui.button("Usual body and colours").clicked() {
                look.parts[sex].clear();
                look.colours.clear();
            }
        });
    }
}
