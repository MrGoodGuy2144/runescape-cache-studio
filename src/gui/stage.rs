//! What the 3D view shows around a model: choice of floor and sky.
use super::work::{Task, take};
use super::{ACCENT, Favorites, Settings, accent};
use crate::backdrop::{self, Backdrop, Floor, Ground, Sky, SkyBox};
use crate::cache::Cache;
use anyhow::Result;
use eframe::egui::{self, Color32, RichText, vec2};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Names of these lists among the favorites.
pub const GROUNDS: &str = "ground";
pub const SKIES: &str = "sky";
/// Light grass as in the fields of the surface.
const GRASS: u32 = 11191;

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum FloorKind {
    None,
    /// Only in settings of versions before 1.7, see `Around::renew`.
    Grid,
    Plain,
    /// Material number of a ground.
    Ground(u32),
}
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum SkyKind {
    None,
    Plain,
    /// Model number of a dome.
    Dome(u32),
}
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Around {
    pub floor: FloorKind,
    pub floor_colour: [u8; 3],
    pub sky: SkyKind,
    pub sky_colour: [u8; 3],
    /// Lines around the tiles, together with any floor.
    pub grid: bool,
}
impl Around {
    /// The lines used to be a kind of floor.
    pub fn renew(&mut self) {
        if self.floor == FloorKind::Grid {
            (self.floor, self.grid) = (FloorKind::None, true);
        }
    }
}
impl Default for Around {
    fn default() -> Self {
        Self { floor: FloorKind::None, floor_colour: [96, 112, 72], sky: SkyKind::None, sky_colour: [126, 170, 210], grid: false }
    }
}

type Lists = (Vec<Ground>, Vec<SkyBox>);
#[derive(Default)]
pub struct Stage {
    pub backdrop: Arc<Backdrop>,
    /// Changes whenever the backdrop does.
    pub version: u32,
    wanted: Option<Around>,
    floor_task: Option<Task<Result<Floor>>>,
    sky_task: Option<Task<Result<Sky>>>,
    lists: Option<Lists>,
    lists_task: Option<Task<Result<Lists>>>,
    find: String,
    error: Option<String>,
}

impl Stage {
    pub fn busy(&self) -> bool {
        self.floor_task.is_some() || self.sky_task.is_some() || self.lists_task.is_some()
    }
    fn set(&mut self, f: impl FnOnce(&mut Backdrop)) {
        let mut b = (*self.backdrop).clone();
        f(&mut b);
        self.backdrop = Arc::new(b);
        self.version += 1;
    }
    /// Builds what was chosen; the old one stays until the new one is there.
    pub fn update(&mut self, ctx: &egui::Context, c: &Arc<Cache>, want: &Around) {
        if let Some(r) = take(&mut self.floor_task) {
            match r {
                Ok(f) => self.set(|b| b.floor = Some(Arc::new(f))),
                Err(e) => self.error = Some(format!("Floor: {e:#}")),
            }
        }
        if let Some(r) = take(&mut self.sky_task) {
            match r {
                Ok(s) => self.set(|b| b.sky = Some(Arc::new(s))),
                Err(e) => self.error = Some(format!("Sky: {e:#}")),
            }
        }
        if let Some(r) = take(&mut self.lists_task) {
            match r {
                Ok(l) => self.lists = Some(l),
                Err(e) => {
                    self.lists = Some(Default::default());
                    self.error = Some(format!("{e:#}"));
                }
            }
        }
        if self.lists.is_none() && self.lists_task.is_none() {
            let c = c.clone();
            self.lists_task = Some(Task::new(ctx, move || Ok((backdrop::grounds(&c)?, backdrop::skies(&c)?))));
        }
        let old = self.wanted;
        if old == Some(*want) {
            return;
        }
        let Some((grounds, _)) = &self.lists else { return };
        self.error = None;
        if old.is_none_or(|o| (o.floor, o.floor_colour) != (want.floor, want.floor_colour)) {
            self.floor_task = None;
            match want.floor {
                FloorKind::None | FloorKind::Grid => self.set(|b| b.floor = None),
                FloorKind::Plain => self.set(|b| b.floor = Some(Arc::new(Floor::Plain(want.floor_colour)))),
                FloorKind::Ground(m) => match grounds.iter().find(|g| g.material == m).cloned() {
                    Some(g) => {
                        let c = c.clone();
                        self.floor_task = Some(Task::new(ctx, move || Floor::ground(&c, &g)));
                    }
                    None => self.error = Some("This cache does not have the chosen ground".into()),
                },
            }
        }
        if old.is_none_or(|o| (o.sky, o.sky_colour) != (want.sky, want.sky_colour)) {
            self.sky_task = None;
            match want.sky {
                SkyKind::None => self.set(|b| b.sky = None),
                SkyKind::Plain => self.set(|b| b.sky = Some(Arc::new(Sky::Plain(want.sky_colour)))),
                SkyKind::Dome(m) => {
                    let c = c.clone();
                    self.sky_task = Some(Task::new(ctx, move || Sky::dome(&c, m, 1024)));
                }
            }
        }
        if want.grid != self.backdrop.grid {
            self.set(|b| b.grid = want.grid);
        }
        self.wanted = Some(*want);
    }

    /// The two menus.
    pub fn ui(&mut self, ui: &mut egui::Ui, s: &mut Settings) {
        let (a, fav) = (&mut s.around, &mut s.favorites);
        let (grounds, skies) = self.lists.as_ref().map_or((&[][..], &[][..]), |l| (&l.0[..], &l.1[..]));
        let grass = grounds.iter().find(|g| g.material == GRASS).or_else(|| grounds.iter().find(|g| g.name.to_lowercase().contains("grass")));

        ui.checkbox(&mut a.grid, "Grid").on_hover_text("Lines on the floor, one square is one game tile");
        let title = match a.floor {
            FloorKind::None | FloorKind::Grid => "Floor".into(),
            FloorKind::Plain => "Floor: colour".into(),
            FloorKind::Ground(m) => format!("Floor: {}", grounds.iter().find(|g| g.material == m).map_or("ground", |g| &g.name)),
        };
        let mut fixed = vec![("None", FloorKind::None), ("Plain colour", FloorKind::Plain)];
        fixed.extend(grass.map(|g| ("Grass, as in the game", FloorKind::Ground(g.material))));
        let rows: Vec<_> = grounds.iter().map(|g| (g.name.as_str(), g.material, Some(g.colour))).collect();
        menu(ui, &title, a.floor != FloorKind::None, &mut self.find, &fixed, &rows, "grounds of the game", &mut a.floor, FloorKind::Ground, GROUNDS, fav);
        if a.floor == FloorKind::Plain {
            ui.color_edit_button_srgb(&mut a.floor_colour).on_hover_text("Colour of the floor");
        }

        let title = match a.sky {
            SkyKind::None => "Sky".into(),
            SkyKind::Plain => "Sky: colour".into(),
            SkyKind::Dome(m) => format!("Sky: {}", skies.iter().find(|g| g.model == m).map_or("sky", |g| &g.name)),
        };
        let fixed = [("None", SkyKind::None), ("Plain colour", SkyKind::Plain)];
        let rows: Vec<_> = skies.iter().map(|g| (g.name.as_str(), g.model, None)).collect();
        menu(ui, &title, a.sky != SkyKind::None, &mut self.find, &fixed, &rows, "skies of the game", &mut a.sky, SkyKind::Dome, SKIES, fav);
        if a.sky == SkyKind::Plain {
            ui.color_edit_button_srgb(&mut a.sky_colour).on_hover_text("Colour of the background");
        }
        if self.floor_task.is_some() || self.sky_task.is_some() {
            ui.spinner();
        }
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(ui.visuals().warn_fg_color));
        }
    }
}

type Entry<'a> = (&'a str, u32, Option<[u8; 3]>);

#[allow(clippy::too_many_arguments)]
pub(super) fn menu<T: Copy + PartialEq>(ui: &mut egui::Ui, title: &str, on: bool, find: &mut String, fixed: &[(&str, T)], rows: &[Entry], what: &str, value: &mut T, make: fn(u32) -> T, key: &str, fav: &mut Favorites) {
    let mut short: String = title.chars().take(30).collect();
    if short.len() < title.len() {
        short += "...";
    }
    let text = RichText::new(format!("{short}  ⏷"));
    let text = if on { text.color(accent(ui)) } else { text };
    let config = egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let (r, _) = egui::containers::menu::MenuButton::new(text).config(config).ui(ui, |ui| {
        ui.set_width(330.0);
        for (name, v) in fixed {
            if ui.selectable_label(*value == *v, *name).clicked() {
                *value = *v;
                ui.close();
            }
        }
        let mut change = None;
        // Stays open: trying several is the point.
        let mut line = |ui: &mut egui::Ui, (name, id, colour): &Entry, fav: &Favorites| {
            ui.horizontal(|ui| {
                let on = fav.has(key, *id);
                let star = RichText::new(if on { "★" } else { "☆" }).size(15.0).color(if on { ACCENT } else { ui.visuals().weak_text_color() });
                let tip = if on { "Remove from favorites" } else { "Add to favorites" };
                if ui.add(egui::Button::new(star).frame(false)).on_hover_text(tip).clicked() {
                    change = Some((*id, name.to_string()));
                }
                if let Some([r, g, b]) = colour {
                    let (at, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
                    ui.painter().rect_filled(at, 3.0, Color32::from_rgb(*r, *g, *b));
                }
                let b = egui::Button::selectable(*value == make(*id), (*name, egui::Atom::grow())).truncate();
                if ui.add(b.min_size(vec2(ui.available_width(), 20.0))).clicked() {
                    *value = make(*id);
                }
            });
        };
        let starred: Vec<_> = rows.iter().filter(|r| fav.has(key, r.1)).collect();
        if !starred.is_empty() {
            ui.separator();
            ui.label(RichText::new("Favorites").weak());
            egui::ScrollArea::vertical().id_salt("starred").max_height(130.0).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                starred.iter().for_each(|r| line(ui, r, fav));
            });
        }
        ui.separator();
        ui.add(egui::TextEdit::singleline(find).hint_text(format!("Search the {what}")).desired_width(f32::INFINITY));
        let words = find.to_lowercase();
        let hit: Vec<_> = rows.iter().filter(|r| words.split_whitespace().all(|w| r.0.to_lowercase().contains(w))).collect();
        ui.label(RichText::new(format!("{} {what}", hit.len())).weak());
        egui::ScrollArea::vertical().id_salt("all").max_height(260.0).min_scrolled_height(160.0).auto_shrink([false, true]).show_rows(ui, 20.0, hit.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            hit[range].iter().for_each(|r| line(ui, r, fav));
        });
        if let Some((id, name)) = change {
            fav.toggle(key, id, &name);
        }
    });
    if r.clicked() {
        find.clear();
    }
}
