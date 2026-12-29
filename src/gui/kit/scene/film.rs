//! Saves the scene as a film: each picture of the window makes one picture of the film.
use super::*;
use crate::export::Progress;
use crate::gui::Saving;
use crate::image2d::Img;
use crate::kit::film::{Kind, Writer, ffmpeg};
use crate::kit::marks::{Sign, burn};
use anyhow::{bail, ensure};
use std::sync::OnceLock;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

type Signs = Vec<(Sign, [f32; 2])>;
/// So many finished pictures may wait for the writer.
const WAITING: usize = 2;
const SIZES: [(&str, [u32; 2]); 6] = [("1280 × 720", [1280, 720]), ("1920 × 1080", [1920, 1080]), ("2560 × 1440", [2560, 1440]), ("3840 × 2160 (4K)", [3840, 2160]), ("Square, 1080 × 1080", [1080, 1080]), ("Tall, 1080 × 1920", [1080, 1920])];

/// A film being made. It has its own copy of the scene, so nothing done meanwhile can change it.
pub(super) struct Film {
    pub setup: Arc<Setup>,
    pub how: FilmLook,
    /// What is seen without a camera in the scene.
    pub view: View,
    from: f64,
    count: usize,
    /// The picture that is wanted next.
    next: usize,
    /// Asked of the card, with its signs.
    asked: Option<Signs>,
    /// The light has come this far.
    lit: usize,
    send: Option<Sender<(Img, Signs)>>,
    waiting: Arc<AtomicUsize>,
    over: Arc<AtomicBool>,
    progress: Arc<Progress>,
    /// The time before.
    back: f64,
}
impl Film {
    /// The time that is shown, in ticks.
    pub fn tick(&self) -> f64 {
        moment(self.from, self.next.min(self.count - 1), self.how.fps)
    }
    /// Asks the card for the next picture, if somebody has time to write it.
    pub fn ask(&mut self, signs: Signs) -> bool {
        let go = self.next < self.count && self.waiting.load(Relaxed) < WAITING;
        self.asked = go.then_some(signs);
        go
    }
    /// Seconds of the film since the last picture, for the light.
    pub fn pause(&mut self) -> f32 {
        let n = self.next - self.lit.min(self.next);
        self.lit = self.next;
        n as f32 / self.how.fps as f32
    }
    fn take(&mut self, img: &Img) {
        let Some(signs) = self.asked.take() else { return };
        if [img.w, img.h] != self.how.size.map(|v| v as usize) {
            return;
        }
        if let Some(s) = &self.send {
            self.waiting.fetch_add(1, Relaxed);
            let _ = s.send((img.clone(), signs));
        }
        self.next += 1;
        if self.next == self.count {
            self.send = None;
        }
    }
}
impl Drop for Film {
    fn drop(&mut self) {
        // The writer knows that nothing more comes. All of it may be there already.
        if self.next < self.count {
            self.progress.cancel.store(true, Relaxed);
        }
    }
}
/// The time of a picture in ticks.
fn moment(from: f64, i: usize, fps: u32) -> f64 {
    from + i as f64 / fps.max(1) as f64 / TICK
}
fn pictures(from: f64, to: f64, fps: u32) -> usize {
    (((to - from) * TICK * fps as f64).round() as usize).max(1)
}
/// Puts the signs into the pictures and writes them, until all are there or somebody stops it.
fn write(how: FilmLook, count: usize, file: PathBuf, all: Receiver<(Img, Signs)>, waiting: &AtomicUsize, p: &Progress) -> Result<Option<PathBuf>> {
    let mut w = Writer::begin(how, count, &file)?;
    while p.done.load(Relaxed) < count {
        ensure!(!p.cancel.load(Relaxed), "stopped");
        match all.recv_timeout(Duration::from_millis(50)) {
            Ok((mut img, signs)) => {
                signs.iter().for_each(|(s, at)| burn(&mut img, s, *at));
                w.push(img)?;
                waiting.fetch_sub(1, Relaxed);
                p.done.fetch_add(1, Relaxed);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(_) => bail!("the film was not finished"),
        }
    }
    w.finish()?;
    Ok(Some(file))
}

impl App {
    /// Makes a film with what was chosen, into this file.
    pub(super) fn start_film(&mut self, mut file: PathBuf) {
        let k = &mut self.kit;
        let end = crate::kit::play::length(&k.setup, k.facts());
        let [from, to] = k.scene.form.unwrap_or([0.0, end]);
        let mut how = k.scene.look.film;
        how.fps = how.fps.clamp(1, if how.kind == Kind::Gif { 50 } else { 120 });
        // Films need even numbers.
        how.size = how.size.map(|v| (v & !1).clamp(16, 7680));
        if file.extension().is_none_or(|e| !e.eq_ignore_ascii_case(how.kind.ext())) {
            file.as_mut_os_string().push(format!(".{}", how.kind.ext()));
            if file.exists() {
                // The dialog asked about the name as it was typed.
                k.scene.ask = Some(Next::Replace(true, file));
                return;
            }
        }
        if self.save_task.is_some() {
            return self.say("Something else is still being saved, please wait or stop it", true);
        }
        let count = pictures(from, to, how.fps);
        let progress = Arc::new(Progress::default());
        progress.total.store(count, Relaxed);
        let since = OnceLock::new();
        let _ = since.set(Instant::now());
        let name = file.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        self.saving = Some(Saving { name, progress: progress.clone(), since: Arc::new(since) });
        let (send, all) = channel();
        let (waiting, over) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let (w, o, p) = (waiting.clone(), over.clone(), progress.clone());
        self.save_task = Some(Task::new(&self.ctx, move || {
            let r = write(how, count, file, all, &w, &p);
            o.store(true, Relaxed);
            r
        }));
        let s = &mut k.scene;
        // Not one from before.
        s.land.card.picture.lock().unwrap_or_else(|e| e.into_inner()).take();
        (s.form, s.drag, s.menu, s.snap, s.land.air) = (None, None, None, false, None);
        s.film = Some(Film { setup: Arc::new(k.setup.clone()), how, view: s.view, from, count, next: 0, asked: None, lit: 0, send: Some(send), waiting, over, progress, back: k.time });
        k.playing = false;
    }
    /// Before the program ends: stops a film and waits until its unfinished file is gone.
    pub(in crate::gui) fn film_leave(&mut self) {
        let Some(f) = self.kit.scene.film.take() else { return };
        f.progress.cancel.store(true, Relaxed);
        let (over, since) = (f.over.clone(), Instant::now());
        drop(f);
        while !over.load(Relaxed) && since.elapsed() < Duration::from_secs(6) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    /// Gives a finished picture to the writer, and ends when the film has ended.
    pub(super) fn film_step(&mut self, img: Option<&Img>) {
        let Some(f) = &mut self.kit.scene.film else { return };
        if let Some(i) = img {
            f.take(i);
        }
        if f.over.load(Relaxed) || f.progress.cancel.load(Relaxed) {
            self.end_film(false);
        }
    }
    pub(super) fn end_film(&mut self, stop: bool) {
        let Some(f) = self.kit.scene.film.take() else { return };
        if stop {
            f.progress.cancel.store(true, Relaxed);
        }
        self.kit.time = f.back;
        self.kit.scene.land.air = None;
    }

    pub(super) fn film_window(&mut self, ctx: &egui::Context) {
        let Some(mut range) = self.kit.scene.form else { return };
        let end = crate::kit::play::length(&self.kit.setup, self.kit.facts());
        let limit = match self.kit.scene.limit.load(Relaxed) {
            0 => 16384,
            n => n,
        };
        let busy = self.save_task.is_some();
        let camera = !self.kit.setup.camera.is_empty();
        let l = &mut self.kit.scene.look.film;
        let (mut open, mut go) = (true, false);
        // Looking for it every time would touch the disk.
        let time = ctx.input(|i| i.time);
        let id = egui::Id::unique("ffmpeg is there");
        let there = ctx.data(|d| d.get_temp::<(f64, bool)>(id)).filter(|t| time - t.0 < 5.0).unwrap_or_else(|| {
            let t = (time, ffmpeg().is_some());
            ctx.data_mut(|d| d.insert_temp(id, t));
            t
        }).1;
        if !there && l.kind == Kind::Mp4 {
            l.kind = Kind::Gif;
        }
        egui::Window::new("Save film").open(&mut open).collapsible(false).resizable(false).default_width(330.0).pivot(Align2::CENTER_CENTER).default_pos(ctx.content_rect().center()).show(ctx, |ui| {
            egui::Grid::new("film").num_columns(2).spacing(vec2(12.0, 8.0)).show(ui, |ui| {
                ui.label("Kind");
                ui.horizontal(|ui| {
                    let r = ui.add_enabled(there, egui::Button::selectable(l.kind == Kind::Mp4, "MP4 video"));
                    if r.on_disabled_hover_text("MP4 films need the free program ffmpeg, which was not found. Install it and open this window again.").clicked() {
                        l.kind = Kind::Mp4;
                    }
                    if ui.selectable_label(l.kind == Kind::Gif, "GIF").on_hover_text("Plays everywhere, but is large and has 256 colours. Best for short scenes").clicked() {
                        (l.kind, l.fps) = (Kind::Gif, l.fps.min(50));
                    }
                });
                ui.end_row();
                ui.label("Size");
                ui.vertical(|ui| {
                    let now = SIZES.iter().find(|s| s.1 == l.size).map_or("Own size", |s| s.0);
                    egui::ComboBox::from_id_salt("size").selected_text(now).width(190.0).show_ui(ui, |ui| {
                        for (name, s) in SIZES {
                            if ui.add_enabled(s[0].max(s[1]) <= limit, egui::Button::selectable(l.size == s, name)).on_disabled_hover_text("Too large for this graphics card").clicked() {
                                l.size = s;
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut l.size[0]).range(16..=limit.min(7680)));
                        ui.label("×");
                        ui.add(egui::DragValue::new(&mut l.size[1]).range(16..=limit.min(7680)));
                    });
                });
                ui.end_row();
                ui.label("Pictures each second");
                ui.horizontal(|ui| {
                    for n in [25, 30, 50, 60].iter().filter(|n| l.kind == Kind::Mp4 || **n <= 50) {
                        ui.selectable_value(&mut l.fps, *n, n.to_string());
                    }
                    let most = if l.kind == Kind::Gif { 50 } else { 120 };
                    ui.add(egui::DragValue::new(&mut l.fps).range(1..=most));
                });
                ui.end_row();
                ui.label("Quality");
                ui.horizontal(|ui| {
                    for (n, name) in ["Small file", "Normal", "Best"].iter().enumerate() {
                        ui.selectable_value(&mut l.quality, n as u8, *name);
                    }
                });
                ui.end_row();
                ui.label("Ticks");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut range[0]).speed(0.1).range(0.0..=end.max(1.0)).max_decimals(1));
                    ui.label("to");
                    ui.add(egui::DragValue::new(&mut range[1]).speed(0.1).range(0.0..=1e5).max_decimals(1));
                    if ui.button("All").on_hover_text("From the start to the end of the scene").clicked() {
                        range = [0.0, end];
                    }
                });
                ui.end_row();
            });
            ui.add_space(6.0);
            let n = pictures(range[0], range[1], l.fps);
            let text = if range[1] <= range[0] { "Nothing happens in this time. Add keyframes, or write an end.".into() } else { format!("{n} pictures, {:.1} seconds", (range[1] - range[0]) * TICK) };
            ui.label(RichText::new(text).weak());
            if !camera {
                ui.label(RichText::new("The scene has no camera keyframes: the film shows it from where you look now.").weak());
            }
            ui.add_space(6.0);
            let ready = range[1] > range[0] && !busy;
            go = ui.add_enabled(ready, egui::Button::new(RichText::new("Choose a file and begin").strong()).min_size(vec2(200.0, 30.0))).on_disabled_hover_text(if busy { "Something else is still being saved" } else { "There is nothing to save" }).clicked();
        });
        let kind = l.kind;
        self.kit.scene.form = open.then_some(range);
        if go && self.kit.scene.wanted.is_none() {
            if !self.persist {
                return self.say("Would ask where to save the film", false);
            }
            let name = self.kit.file.as_ref().and_then(|f| Some(f.file_stem()?.to_string_lossy().into_owned())).unwrap_or("scene".into());
            self.kit.scene.wanted = Some((Wanted::Film, dialog(&self.ctx, move || rfd::FileDialog::new().add_filter("Film", &[kind.ext()]).set_file_name(format!("{name}.{}", kind.ext())).save_file())));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn times() {
        // 5 ticks are 3 seconds.
        assert_eq!((pictures(0.0, 5.0, 30), pictures(2.0, 2.0, 30)), (90, 1));
        assert!((moment(1.0, 30, 50) - 2.0).abs() < 1e-12);
    }
    #[test]
    fn stops_without_a_file() {
        let dir = std::env::temp_dir().join(format!("rsct-film-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let how = FilmLook { kind: Kind::Gif, size: [16, 16], fps: 10, quality: 1 };
        let run = |n: usize, stop: bool| {
            let (send, all) = channel();
            (0..n).for_each(|_| drop(send.send((Img::new(16, 16), vec![]))));
            drop(send);
            let p = Progress::default();
            p.cancel.store(stop, Relaxed);
            write(how, 3, dir.join("a.gif"), all, &AtomicUsize::new(n), &p).is_ok()
        };
        assert!(!run(2, false) && !run(3, true));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        assert!(run(3, false) && dir.join("a.gif").is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
