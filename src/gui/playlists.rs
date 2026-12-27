//! Own lists of music.
use super::{App, Page};
use crate::cache::Kind;
use eframe::egui::{self, RichText};
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
pub struct Playlist {
    pub name: String,
    pub tracks: Vec<u32>,
}
/// What the menu of a track can do.
enum Do {
    Add(usize),
    AddNew,
    Remove,
    Move(i32),
}

/// A name no other list has.
fn free_name(all: &[Playlist]) -> String {
    (1..).map(|n| format!("Playlist {n}")).find(|n| all.iter().all(|p| p.name != *n)).unwrap()
}

impl App {
    /// The tracks of the chosen list, in its order.
    pub(super) fn chosen_tracks(&self) -> Option<Vec<u32>> {
        Some(self.settings.playlists.get(self.playlist?)?.tracks.clone())
    }
    /// The line above the music.
    pub(super) fn playlist_bar(&mut self, ui: &mut egui::Ui) {
        self.playlist = self.playlist.filter(|p| *p < self.settings.playlists.len());
        ui.horizontal(|ui| {
            let all = &mut self.settings.playlists;
            let label = |p: &Playlist| format!("{}  ({})", p.name, p.tracks.len());
            let now = match self.playlist {
                Some(p) => RichText::new(label(&all[p])).color(super::accent(ui)).strong(),
                None => RichText::new("All music"),
            };
            egui::ComboBox::from_id_salt("playlist").width(200.0).height(440.0).selected_text(now).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.playlist, None, "All music");
                for (i, p) in all.iter().enumerate() {
                    ui.selectable_value(&mut self.playlist, Some(i), label(p));
                }
            });
            if ui.button("New playlist").clicked() {
                all.push(Playlist { name: free_name(all), tracks: vec![] });
                self.playlist = Some(all.len() - 1);
            }
            let Some(p) = self.playlist else {
                if all.is_empty() {
                    ui.label(RichText::new("Right-click a track to add it to a playlist").weak());
                }
                return;
            };
            ui.add(egui::TextEdit::singleline(&mut all[p].name).desired_width(170.0).hint_text("Name")).on_hover_text("The name of this playlist");
            let tracks = all[p].tracks.clone();
            if ui.add_enabled(!tracks.is_empty(), egui::Button::new("Export these...")).on_hover_text("Opens the export page with exactly these tracks").clicked() {
                self.export.choice = Kind::ALL.len();
                self.export.ids = super::pages::ranges(tracks);
                self.go(Page::Export, None);
            }
            ui.menu_button("Delete", |ui| {
                if ui.button("Delete this playlist").clicked() {
                    self.settings.playlists.remove(p);
                    self.playlist = None;
                    // The numbers of the others have changed.
                    self.now_playlist = None;
                    ui.close();
                }
            });
        });
    }
    /// Part of the right-click menu of a track, and the whole menu of the button above its details.
    pub(super) fn playlist_menu(&mut self, ui: &mut egui::Ui, id: u32) {
        let all = &self.settings.playlists;
        let here = self.playlist.and_then(|p| Some((p, all.get(p)?.tracks.iter().position(|t| *t == id)?)));
        let mut what = None;
        ui.menu_button("Add to playlist", |ui| {
            for (i, p) in all.iter().enumerate() {
                let has = p.tracks.contains(&id);
                if ui.add_enabled(!has, egui::Button::new(&p.name)).on_disabled_hover_text("Already in this playlist").clicked() {
                    what = Some(Do::Add(i));
                }
            }
            if ui.button("New playlist").clicked() {
                what = Some(Do::AddNew);
            }
        });
        if let Some((p, at)) = here {
            if ui.button("Remove from this playlist").clicked() {
                what = Some(Do::Remove);
            }
            if ui.add_enabled(at > 0, egui::Button::new("Move up")).clicked() {
                what = Some(Do::Move(-1));
            }
            if ui.add_enabled(at + 1 < all[p].tracks.len(), egui::Button::new("Move down")).clicked() {
                what = Some(Do::Move(1));
            }
        }
        let Some(what) = what else { return };
        ui.close();
        let all = &mut self.settings.playlists;
        match (what, here) {
            (Do::Add(i), _) => {
                all[i].tracks.push(id);
                let t = format!("Added to {}", all[i].name);
                self.say(t, false);
            }
            (Do::AddNew, _) => {
                let name = free_name(all);
                all.push(Playlist { name: name.clone(), tracks: vec![id] });
                self.say(format!("Added to {name}"), false);
            }
            (Do::Remove, Some((p, at))) => drop(all[p].tracks.remove(at)),
            (Do::Move(by), Some((p, at))) => all[p].tracks.swap(at, (at as i32 + by) as usize),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        let p = |n: &str| Playlist { name: n.into(), tracks: vec![] };
        assert_eq!(free_name(&[]), "Playlist 1");
        assert_eq!(free_name(&[p("Playlist 1"), p("Quiet"), p("Playlist 3")]), "Playlist 2");
    }
}
