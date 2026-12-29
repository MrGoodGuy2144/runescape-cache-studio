//! The pages of the Creator's Kit.
mod anvil;
mod keys;
mod objects;
mod scene;
mod timeline;
pub use scene::SceneLook;

use crate::cache::Kind;
use crate::gui::work::Task;
use crate::gui::{App, Page};
use crate::kit::play::Facts;
use crate::kit::{Key, Part, Poses, Setup, Source, Track};
use eframe::egui;
use std::collections::BTreeSet;
use std::path::PathBuf;

/// A keyframe on the timeline: whose (nothing is the camera), which track, and the bits of its time.
pub type KeyAt = (Option<u32>, Track, u64);

/// What both pages share. Each part of a page has a struct of its own for the rest.
#[derive(Default)]
pub struct Kit {
    pub setup: Setup,
    past: Vec<Setup>,
    future: Vec<Setup>,
    /// What the last step of `past` was for: dragging a value is one step, not a hundred.
    last: Option<&'static str>,
    pub file: Option<PathBuf>,
    /// Goes up with every scene that is opened.
    no: u64,
    /// As it is in the file.
    saved: Setup,
    /// Ticks.
    pub time: f64,
    pub playing: bool,
    /// Chosen actors; the last one clicked is what keys and hotkeys are for.
    pub picked: BTreeSet<u32>,
    pub main: Option<u32>,
    /// Chosen keyframes.
    pub keys: BTreeSet<KeyAt>,
    pub copied: Vec<(Option<u32>, Track, Key)>,
    pub anvil: anvil::Anvil,
    pub scene: scene::Scene,
    pub objects: objects::Objects,
    pub timeline: timeline::Timeline,
    /// Things from other pages, being taken apart for the anvil.
    parts: Option<Task<anyhow::Result<Vec<Part>>>>,
}
struct Nothing;
impl Facts for Nothing {
    fn length(&self, _: u32) -> Option<f32> {
        None
    }
    fn effect_length(&self, _: u32) -> Option<f32> {
        None
    }
    fn poses(&self, _: &Source) -> Poses {
        Poses::default()
    }
    fn height(&self, _: &Source) -> Option<f32> {
        None
    }
    fn ground(&self, _: u8, _: f32, _: f32) -> f32 {
        0.0
    }
}
impl Kit {
    /// Changes the setup so that it can be undone. Changes with the same name that follow each
    /// other are one step until `settle` is called (when the mouse is released, for example).
    pub fn edit<T>(&mut self, name: &'static str, f: impl FnOnce(&mut Setup) -> T) -> T {
        let before = self.setup.clone();
        let out = f(&mut self.setup);
        self.setup.mend();
        if before != self.setup {
            if self.last != Some(name) {
                self.past.push(before);
                if self.past.len() > 200 {
                    self.past.remove(0);
                }
            }
            self.last = Some(name);
            self.future.clear();
            self.check();
        }
        out
    }
    /// The next change is a step of its own.
    pub fn settle(&mut self) {
        self.last = None;
    }
    pub fn undo(&mut self) {
        if let Some(s) = self.past.pop() {
            self.future.push(std::mem::replace(&mut self.setup, s));
            self.settle();
            self.check();
        }
    }
    pub fn redo(&mut self) {
        if let Some(s) = self.future.pop() {
            self.past.push(std::mem::replace(&mut self.setup, s));
            self.settle();
            self.check();
        }
    }
    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }
    /// Another scene, without a way back.
    pub fn open(&mut self, s: Setup, file: Option<PathBuf>) {
        (self.saved, self.setup, self.file) = (s.clone(), s, file);
        (self.past, self.future, self.last) = (vec![], vec![], None);
        (self.time, self.playing) = (0.0, false);
        // Its forged models have numbers of their own.
        self.anvil.other_scene();
        self.no += 1;
        self.check();
    }
    pub fn mark_saved(&mut self, file: PathBuf) {
        (self.saved, self.file) = (self.setup.clone(), Some(file));
    }
    pub fn changed(&self) -> bool {
        self.saved != self.setup
    }
    /// Lets go of what is no longer there.
    fn check(&mut self) {
        let s = &self.setup;
        self.picked.retain(|a| s.actor(*a).is_some());
        self.main = self.main.filter(|a| self.picked.contains(a)).or(self.picked.last().copied());
        self.keys.retain(|(a, t, at)| s.keys(*a, *t).iter().any(|k| k.tick.to_bits() == *at));
    }
    /// Lengths of animations and so on; everything is unknown until the world is there.
    pub fn facts(&self) -> &dyn Facts {
        self.scene.stock.as_deref().map_or(&Nothing, |s| s)
    }
    pub fn busy(&self) -> bool {
        self.anvil.busy() || self.scene.busy() || self.parts.is_some()
    }
    /// Another cache was opened: the work stays, what was read for it goes.
    pub fn other_cache(&mut self) {
        self.scene.reset();
        self.timeline.keys = Default::default();
        self.parts = None;
        self.playing = false;
    }
    /// Puts parts on the palette of the anvil.
    pub fn to_anvil(&mut self, parts: Vec<Part>) {
        self.anvil.add(parts);
    }
}

/// What a page of the program shows, as something for a scene.
pub(super) fn source_of(page: Page, id: u32) -> Option<Source> {
    Some(match page {
        Page::Data(Kind::Item) => Source::Item(id),
        Page::Data(Kind::Npc) => Source::Npc(id),
        Page::Data(Kind::Object) => Source::Object(id),
        Page::Data(Kind::Effect) => Source::Effect(id),
        Page::Models => Source::Model(id),
        _ => return None,
    })
}
impl App {
    /// "Add to scene" and "Add to anvil", as buttons or lines of a menu.
    pub(super) fn kit_buttons(&mut self, ui: &mut egui::Ui, source: &Source, name: &str) {
        if ui.button("Add to scene").on_hover_text("Put it into the scene of the Creator's Kit").clicked() {
            self.add_to_scene(source.clone(), name.into());
        }
        let free = self.kit.parts.is_none();
        if ui.add_enabled(free, egui::Button::new("Add to anvil")).on_hover_text("Take it apart on the model anvil, to change it or put it together with others").clicked() {
            self.add_to_anvil(source.clone());
        }
    }
    /// Reads the parts in the background and goes to the anvil when they are there.
    pub(super) fn add_to_anvil(&mut self, source: Source) {
        let Some(c) = self.cache.clone() else { return };
        self.kit.parts = Some(Task::new(&self.ctx, move || crate::kit::forge::parts_of(&c, &source)));
    }
    pub(super) fn kit_arrivals(&mut self) {
        match crate::gui::work::take(&mut self.kit.parts) {
            Some(Ok(p)) => {
                self.kit.to_anvil(p);
                self.go(Page::Anvil, None);
            }
            Some(Err(e)) => self.say(format!("It cannot be taken apart: {e:#}"), true),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::Actor;
    #[test]
    fn undo_and_redo() {
        let mut k = Kit::default();
        k.edit("add", |s| s.actors.push(Actor { id: 1, ..Default::default() }));
        k.picked.insert(1);
        for i in 0..5 {
            k.edit("turn", |s| s.actors[0].facing = i as f32);
        }
        assert!(k.past.len() == 2 && k.changed());
        k.undo();
        assert_eq!(k.setup.actors[0], Actor { id: 1, ..Default::default() });
        k.undo();
        assert!(!k.changed() && k.picked.is_empty() && !k.can_undo());
        k.redo();
        k.redo();
        assert!(k.setup.actors[0].facing == 4.0 && !k.can_redo());
        k.undo();
        k.edit("turn", |_| ());
        assert!(k.can_redo(), "nothing changed");
    }
}
