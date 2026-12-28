//! Controls below the 3D view: which model, which animation, and saving them.
use super::Settings;
use super::detail::{Quality, View};
use super::stage::Stage;
use super::work::{Task, take};
use super::Page;
use crate::anim::{Animation, Motion, Rest};
use crate::backdrop::Backdrop;
use crate::cache::{Cache, Kind};
use crate::export::{self, Behind, PictureKind};
use crate::model::Model;
use crate::particles::Cloud;
use crate::raster::{Camera, Scene};
use crate::transmog::{self, Show, Transmog};
use crate::travel::{self, Pace, Path, Travel};
use anyhow::Result;
use eframe::egui::{self, RichText, vec2};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

pub type Named = Vec<(String, u32)>;
type Key = (u32, usize);
/// A model with what is needed to move it.
#[derive(Clone)]
pub struct Shown {
    pub scene: Arc<Scene>,
    pub rest: Arc<Rest>,
}
impl Shown {
    pub fn new(scene: Arc<Scene>) -> Self {
        Self { rest: Arc::new(Rest::new(&scene.model)), scene }
    }
}

/// Who is transformed. Kept while walking through the list.
static PERSON: AtomicUsize = AtomicUsize::new(0);
pub fn person() -> usize {
    PERSON.load(Relaxed)
}
/// A person who turns into something.
pub struct Act {
    what: Arc<Transmog>,
    names: Vec<String>,
    pub form: usize,
    person: usize,
    show: Arc<Show>,
    task: Option<Task<Result<(Shown, Show)>>>,
}
impl Act {
    pub fn new(what: Transmog, names: Vec<String>, person: usize, show: Show) -> Self {
        Self { what: Arc::new(what), names, form: 0, person, show: Arc::new(show), task: None }
    }
    pub fn load(&mut self, ctx: &egui::Context, c: &Arc<Cache>, form: usize, person: usize) {
        (self.form, self.person) = (form, person);
        PERSON.store(person, Relaxed);
        let (c, t) = (c.clone(), self.what.clone());
        self.task = Some(Task::new(ctx, move || transmog::show(&c, &t, form, person, 1024).map(|(s, w)| (Shown::new(Arc::new(s)), w))));
    }
    /// Choice of person and form.
    fn ui(&mut self, ui: &mut egui::Ui, c: &Arc<Cache>) {
        let (mut form, mut person) = (self.form, self.person);
        egui::ComboBox::from_id_salt("person").width(80.0).selected_text(transmog::PEOPLE[person].0).show_ui(ui, |ui| {
            for (i, p) in transmog::PEOPLE.iter().enumerate() {
                ui.selectable_value(&mut person, i, p.0);
            }
        });
        ui.label("turns into");
        let n = self.names.len();
        if n < 2 {
            ui.label(RichText::new(&self.names[form]).strong());
        } else {
            if ui.button("⏴").on_hover_text("Previous form").clicked() {
                form = (form + n - 1) % n;
            }
            // Many forms share a name.
            let label = |i: usize| format!("{}  ({} of {n})", self.names[i], i + 1);
            egui::ComboBox::from_id_salt("form").width(190.0).height(420.0).truncate().selected_text(label(form)).show_ui(ui, |ui| {
                for i in 0..n {
                    ui.selectable_value(&mut form, i, label(i));
                }
            });
            if ui.button("⏵").on_hover_text("Next form").clicked() {
                form = (form + 1) % n;
            }
        }
        if (form, person) != (self.form, self.person) {
            self.load(ui.ctx(), c, form, person);
        }
    }
}

#[derive(Default)]
pub struct Viewer {
    /// Next to another one, which has the button for the settings.
    pub second: bool,
    /// Height the controls took the last time.
    below: f32,
    pub act: Option<Act>,
    pub shown: Option<Shown>,
    base: Option<Shown>,
    /// Other models of the same thing; 0 is the normal one.
    looks: Vec<(String, Vec<u32>)>,
    pub look: usize,
    icon: Camera,
    look_task: Option<Task<Result<Shown>>>,
    own: Named,
    pub anim: Option<Arc<Animation>>,
    anim_name: String,
    anim_task: Option<Task<Result<Animation>>>,
    wanted: Option<u32>,
    /// Animations for the same skeleton, by its number.
    pub fitting: Option<(u32, Vec<(u32, String)>)>,
    fit_task: Option<Task<Result<(u32, Vec<(u32, String)>)>>>,
    /// Offered for chat heads.
    talking: Named,
    users: Option<Named>,
    users_task: Option<Task<Result<Named>>>,
    find: String,
    pub playing: bool,
    pub speed: f32,
    pub time: f32,
    /// Seconds for the particles of things that do not move.
    clock: f32,
    last: f64,
    /// The last choice of how to move.
    travel: Travel,
    /// What the feet do, for an animation and a model.
    feet: Option<(Key, [f32; 2])>,
    feet_task: Option<Task<Result<(Key, [f32; 2])>>>,
    /// How far it went over the ground, and along its way past the camera.
    gone: [f32; 2],
    along: f32,
    /// Seconds the slider was moved.
    pulled: f32,
    error: Option<String>,
}
/// What the save menu asks for.
#[derive(Clone, Copy, PartialEq)]
pub enum Save {
    Glb(bool),
    /// With everything it can do.
    GlbAll,
    Stl,
    Gif,
    Picture,
}

/// The model of a page, in one of its looks.
pub fn model(c: &Cache, page: Page, id: u32, look: Option<&[u32]>) -> Result<Model> {
    match (page, look) {
        (Page::Data(k), Some(l)) => c.look_model(k, id, l),
        (Page::Data(k), None) => c.config_model(k, id),
        _ => c.model(id),
    }
}

/// Makes the contents of a file, and tells how far it is.
pub type Make = Box<dyn FnOnce(&export::Progress) -> Result<Vec<u8>> + Send>;

impl Viewer {
    pub fn new(ctx: &egui::Context, c: &Arc<Cache>, scene: Arc<Scene>, looks: Vec<(String, Vec<u32>)>, own: Named, play: bool) -> Self {
        let s = Shown::new(scene);
        let mut v = Self { shown: Some(s.clone()), base: Some(s), looks, own, playing: play, speed: 1.0, ..Default::default() };
        if let Some(a) = v.own.first().map(|a| a.1) {
            v.load(ctx, c, a);
        }
        v
    }
    /// Another model for the same bones: the movement goes on, or changes with what is held.
    pub fn change(&mut self, ctx: &egui::Context, c: &Arc<Cache>, s: Shown, own: Named, play: bool) {
        let first = self.shown.is_none();
        self.shown = Some(s);
        if self.own != own {
            let was = self.own.iter().find(|x| Some(x.1) == self.wanted).map(|x| x.0.clone());
            self.own = own;
            if first {
                (self.playing, self.speed) = (play, 1.0);
            }
            if first || was.is_some() {
                let to = self.own.iter().find(|x| Some(&x.0) == was.as_ref()).or(self.own.first()).map(|x| x.1);
                if let Some(a) = to.filter(|a| Some(*a) != self.wanted) {
                    self.load(ctx, c, a);
                }
            }
        }
    }
    pub fn busy(&self) -> bool {
        self.feet_task.is_some() || self.look_task.is_some() || self.anim_task.is_some() || self.fit_task.is_some() || self.users_task.is_some() || self.act.as_ref().is_some_and(|a| a.task.is_some())
    }
    /// What moves the model now.
    pub fn motion(&self) -> Option<Arc<dyn Motion>> {
        match &self.act {
            Some(a) => Some(a.show.clone()),
            None => self.anim.clone().map(|a| a as Arc<dyn Motion>),
        }
    }
    pub fn update(&mut self) {
        if let Some(a) = &mut self.act {
            if let Some(r) = take(&mut a.task) {
                self.error = None;
                match r {
                    // The new model belongs to the new movement, so both change at once.
                    Ok((s, w)) => {
                        (self.shown, a.show, self.time) = (Some(s), Arc::new(w), 0.0);
                    }
                    Err(e) => self.error = Some(format!("{e:#}")),
                }
            }
        }
        if let Some(r) = take(&mut self.look_task) {
            match r {
                Ok(s) => self.shown = Some(s),
                Err(e) => {
                    self.error = Some(format!("{e:#}"));
                    self.look = 0;
                    self.shown = self.base.clone();
                }
            }
        }
        if let Some(r) = take(&mut self.anim_task) {
            self.time = 0.0;
            match r {
                Ok(a) => self.anim = Some(Arc::new(a)),
                Err(e) => {
                    self.anim = None;
                    self.error = Some(format!("{e:#}"));
                }
            }
        }
        if let Some(r) = take(&mut self.fit_task) {
            match r {
                Ok(f) => self.fitting = Some(f),
                Err(e) => self.error = Some(format!("{e:#}")),
            }
        }
        if let Some(r) = take(&mut self.users_task) {
            match r {
                Ok(u) => self.users = Some(u),
                Err(e) => self.error = Some(format!("{e:#}")),
            }
        }
    }
    pub fn load(&mut self, ctx: &egui::Context, c: &Arc<Cache>, id: u32) {
        self.error = None;
        self.wanted = Some(id);
        self.anim_name = c.internal("animation", id).unwrap_or_default();
        let c = c.clone();
        self.anim_task = Some(Task::new(ctx, move || c.animation(id).map(|a| a.looping())));
    }
    fn stop(&mut self) {
        (self.anim, self.wanted, self.anim_task, self.error) = (None, None, None, None);
    }
    pub fn set_look(&mut self, ctx: &egui::Context, c: &Arc<Cache>, page: Page, id: u32, look: usize) {
        let was_head = self.is_head();
        self.look = look;
        self.error = None;
        // Heads have bones of their own; the movements of a body would twist them.
        if self.is_head() {
            if !was_head {
                self.stop();
            }
            if self.talking.is_empty() {
                self.talking = c.chat_animations();
            }
        } else if was_head || self.wanted.is_none() {
            self.stop();
            if let Some(a) = self.offered(page).first().map(|a| a.1) {
                self.load(ctx, c, a);
            }
        }
        if look == 0 {
            self.look_task = None;
            self.shown = self.base.clone();
            return;
        }
        let (c2, l) = (c.clone(), self.looks[look - 1].1.clone());
        self.look_task = Some(Task::new(ctx, move || Ok(Shown::new(Arc::new(c2.scene(model(&c2, page, id, Some(&l))?, 1024))))));
    }
    fn is_head(&self) -> bool {
        self.look > 0 && self.looks[self.look - 1].0.starts_with("Chat head")
    }
    /// Models worn by players move with the animations of people.
    fn offered(&self, page: Page) -> Named {
        if self.is_head() {
            return self.talking.clone();
        }
        if page == Page::Data(Kind::Item) && self.look > 0 {
            return vec![("Stand".into(), 808), ("Walk".into(), 819), ("Run".into(), 824)];
        }
        self.own.iter().chain(self.users.iter().flatten()).cloned().collect()
    }

    /// Units per second along x and z in the time of the animation.
    fn speed(&self, pace: Pace) -> [f32; 2] {
        let (None, Some(anim), Some((_, feet))) = (&self.act, &self.anim, self.feet) else { return [0.0; 2] };
        // Where the feet are hard to read, the name helps.
        let name = self.own.iter().find(|x| x.1 == anim.id).map_or("", |x| x.0.as_str());
        let feet = match name {
            // Only what is worn is seen, without any feet.
            "" if self.look > 0 && anim.id == 819 => Pace::Walk.speed([0.0; 2]),
            "" if self.look > 0 && anim.id == 824 => Pace::Run.speed([0.0; 2]),
            n if n.starts_with("Stand") => [0.0; 2],
            "Walk" if feet == [0.0; 2] => Pace::Walk.speed(feet),
            "Run" if feet == [0.0; 2] => Pace::Run.speed(feet),
            _ => feet,
        };
        pace.speed(feet)
    }
    /// The same for what it leaves behind, also while it runs on the spot.
    fn drift(&self, settings: &Settings) -> [f32; 2] {
        self.speed(if self.travel == Travel::Spot { Pace::Feet } else { settings.pace })
    }
    #[cfg(test)]
    pub fn pace_now(&self) -> [f32; 2] {
        self.speed(Pace::Feet)
    }
    /// Lets it go on for some seconds of the animation, and points the camera.
    fn go_on(&mut self, ui: &egui::Ui, c: &Arc<Cache>, page: Page, s: &Shown, view: &mut View, wide: f32, time: f32, stage: &Stage, settings: &Settings) {
        let to = settings.travel;
        if self.travel != to {
            // Standing leads nowhere.
            if self.travel == Travel::Spot && self.act.is_none() {
                let own = self.offered(page);
                let now = own.iter().find(|x| Some(x.1) == self.wanted);
                let run = ["Run", "Walk", "Turn"].iter().find_map(|n| own.iter().find(|x| x.0.starts_with(n)));
                if let (Some(a), true) = (run, now.is_none_or(|n| n.0.starts_with("Stand") || n.0.starts_with("Animation"))) {
                    self.load(ui.ctx(), c, a.1);
                }
            }
            (self.travel, self.gone, self.along) = (to, [0.0; 2], f32::MIN);
        }
        (view.cam.aim, view.cam.ground, view.cam.wide) = ([0.0; 2], [0.0; 2], false);
        let trails = settings.particles && !s.scene.sparks.is_empty();
        if (to == Travel::Spot && !trails) || self.act.is_some() {
            return;
        }
        if let Some(r) = take(&mut self.feet_task) {
            self.feet = r.ok();
        }
        let Some(a) = &self.anim else { return };
        let key = (a.id, Arc::as_ptr(&s.scene) as usize);
        if self.feet_task.is_none() && self.feet.is_none_or(|f| f.0 != key) {
            let (a, s) = (a.clone(), s.clone());
            self.feet_task = Some(Task::new(ui.ctx(), move || Ok((key, travel::feet(&s.scene, &s.rest, &*a)))));
        }
        let v = self.speed(settings.pace);
        if v == [0.0; 2] || to == Travel::Spot {
            return;
        }
        if to == Travel::Across {
            // Kept small: far away places become inexact.
            let unit = stage.backdrop.repeat().unwrap_or(4096.0);
            self.gone = [0, 1].map(|i| (self.gone[i] + v[i] * time).rem_euclid(unit));
            view.cam.ground = self.gone;
        } else {
            let p = Path::new(&s.scene, &view.cam, wide, v).trailing(if trails { v[0].hypot(v[1]) * s.scene.trail() } else { 0.0 });
            self.along += v[0].hypot(v[1]) * time;
            if self.along > p.to {
                self.along = p.from;
            } else if self.along < p.from {
                // Just begun, or pulled back.
                self.along = if self.along < p.from * 4.0 { p.from } else { p.to };
            }
            view.cam = p.camera(&view.cam, self.along);
        }
    }

    /// Height for the view so that everything below it still fits.
    pub fn room(&self, all: f32) -> f32 {
        (all - 10.0 - self.below.max(102.0)).max(160.0)
    }
    /// The view and its controls. Returns what should be saved.
    pub fn ui(&mut self, ui: &mut egui::Ui, c: &Arc<Cache>, page: Page, id: u32, view: &mut View, height: f32, stage: &mut Stage, settings: &mut Settings) -> Option<Save> {
        let s = self.shown.clone()?;
        let now = ui.input(|i| i.time);
        let dt = (now - self.last).clamp(0.0, 0.25) as f32;
        self.last = now;
        let pose = self.motion();
        if let (Some(a), true) = (&pose, self.playing) {
            self.time = (self.time + dt * self.speed) % a.length();
        }
        let step = if self.playing { dt * self.speed } else { 0.0 } + std::mem::take(&mut self.pulled);
        self.go_on(ui, c, page, &s, view, ui.available_width() / height.max(1.0), step, stage, settings);
        let lively = settings.particles && !s.scene.sparks.is_empty();
        view.drift = self.drift(settings);
        if lively && pose.is_none() {
            self.clock = (self.clock + dt) % crate::particles::LOOP;
        }
        let playing = if pose.is_some() { self.playing } else { lively };
        let time = if pose.is_some() { self.time } else { self.clock };
        view.ui(ui, &s, height, pose.clone(), time, lively, playing, settings.quality, stage);
        let mut save = None;
        let top = ui.cursor().top();
        ui.horizontal_wrapped(|ui| {
            if !self.looks.is_empty() {
                let mut to = self.look;
                let label = |i: usize| if i == 0 { "Standard model".to_string() } else { self.looks[i - 1].0.clone() };
                egui::ComboBox::from_id_salt("look").selected_text(label(to)).show_ui(ui, |ui| {
                    for i in 0..=self.looks.len() {
                        ui.selectable_value(&mut to, i, label(i));
                    }
                });
                if to != self.look {
                    // Items start as on their icon, often from above; worn ones are seen from the front.
                    if page == Page::Data(Kind::Item) {
                        if self.look == 0 {
                            self.icon = view.start;
                        }
                        view.start = if to == 0 { self.icon } else { Camera::default() };
                        view.cam = Camera { textures: view.cam.textures, wire: view.cam.wire, ..view.start };
                    }
                    self.set_look(ui.ctx(), c, page, id, to);
                }
            }
            match &mut self.act {
                Some(a) => a.ui(ui, c),
                None => self.menu(ui, c, page, id),
            }
            if pose.is_some() {
                let t = if self.playing { "⏸" } else { "▶" };
                if ui.button(t).on_hover_text("Play or pause the animation").clicked() {
                    self.playing = !self.playing;
                }
            }
            if pose.is_some() && self.act.is_none() {
                self.movement(ui, settings);
            }
            ui.menu_button("Save  ⏷", |ui| {
                let moving = pose.is_some();
                let act = self.act.is_some();
                let mut item = |ui: &mut egui::Ui, on: bool, text: &str, tip: &str, s: Save| {
                    if ui.add_enabled(on, egui::Button::new(text)).on_hover_text(tip).clicked() {
                        save = Some(s);
                    }
                };
                item(ui, true, if act { "3D model of what it turns into (GLB)" } else { "3D model (GLB)" }, "For Blender and other 3D programs", Save::Glb(false));
                item(ui, moving && !act, "3D model with this animation (GLB)", "With bones, for Blender and other 3D programs", Save::Glb(true));
                if !act && self.own.len() > 1 {
                    item(ui, true, &format!("3D model with all {} animations (GLB)", self.own.len()), "Standing, walking and so on in one file, each with its name", Save::GlbAll);
                }
                item(ui, true, "3D print (STL)", if act { "The shape of what it turns into, without colours" } else { "The shape as shown now, without colours" }, Save::Stl);
                let p = settings.picture;
                let ([w, h], cut) = (p.sides(), if p.cut { ", without the empty space around it" } else { "" });
                let behind = match p.behind {
                    Behind::Around if p.kind != PictureKind::Jpg => "transparent without floor and sky",
                    Behind::Around | Behind::Shown => "background as shown",
                    Behind::Nothing if p.kind != PictureKind::Jpg => "transparent background",
                    Behind::Nothing => "plain background",
                    Behind::Colour => "on one colour",
                };
                item(ui, true, &format!("Picture ({})", p.kind.name()), &format!("As it stands now, {w} x {h}, {behind}{cut}. The gear next to this menu changes that."), Save::Picture);
                item(ui, true, if moving { "Moving picture of this animation (GIF)" } else { "Moving picture, turning round (GIF)" }, &format!("{0} x {0}, {1} frames per second, {3} x speed{4}, {2}. The gear next to this menu changes that.", settings.gif.size, settings.gif.fps, if !moving || settings.gif.turn && settings.travel != Travel::Past { if settings.gif.spin { "the model turns round once" } else { "one full turn from where you look now" } } else { "seen from where you look now" }, settings.gif.speed, if settings.gif.transparent { ", transparent background" } else { "" }), Save::Gif);
            });
            // Kept outside of this viewer, because every new thing gets its own.
            let key = egui::Id::unique("export settings");
            let (mut open, mut gif) = ui.data(|d| d.get_temp::<(bool, bool)>(key)).unwrap_or_default();
            if !self.second && ui.button("⚙").on_hover_text("How pictures and GIFs are saved").clicked() {
                open = !open;
            }
            // Beside the model, as far as there is room.
            let mut shown = open && !self.second;
            egui::Window::new("Export settings")
                .id(key)
                .open(&mut shown)
                .collapsible(false)
                .resizable(false)
                .pivot(egui::Align2::RIGHT_BOTTOM)
                .default_pos(egui::pos2(ui.max_rect().left() - 12.0, top - 8.0))
                .show(ui.ctx(), |ui| {
                    ui.set_width(590.0);
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut gif, false, "Pictures");
                        ui.selectable_value(&mut gif, true, "Moving pictures (GIF)");
                    });
                    ui.separator();
                    if gif { super::pages::gif_options(ui, &mut settings.gif) } else { super::pages::picture_options(ui, &mut settings.picture) }
                });
            if !self.second {
                ui.data_mut(|d| d.insert_temp(key, (shown, gif)));
            }
        });
        if let Some(a) = pose {
            ui.horizontal(|ui| {
                ui.spacing_mut().slider_width = (ui.available_width() - 230.0).clamp(80.0, 700.0);
                // The slider keeps its number within its range. That must not touch the time while it
                // plays: slow movements would never get past the last moment.
                let end = a.length() - 0.001;
                let at = self.time.min(end);
                let mut to = at;
                if ui.add(egui::Slider::new(&mut to, 0.0..=end).show_value(false)).dragged() {
                    self.playing = false;
                }
                if to != at {
                    self.pulled += to - self.time;
                    self.time = to;
                }
                ui.label(RichText::new(format!("{:.2} / {:.2} s", self.time, a.length())).monospace().size(12.0));
                egui::ComboBox::from_id_salt("speed").width(60.0).selected_text(format!("{} x", self.speed)).show_ui(ui, |ui| {
                    for s in [0.1, 0.25, 0.5, 1.0, 1.5, 2.0] {
                        ui.selectable_value(&mut self.speed, s, format!("{s} x"));
                    }
                });
            });
            if self.look_task.is_none() && self.act.is_none() && self.anim.as_ref().is_some_and(|a| !a.fits(&s.scene.model)) {
                ui.label(RichText::new("This animation is for other bones and does not move this model.").weak());
            }
        }
        if settings.travel != Travel::Spot && self.act.is_none() && self.anim.is_some() && !self.busy() && self.speed(settings.pace) == [0.0; 2] {
            ui.label(RichText::new("This animation stays in its place. Pick one that walks or runs, or a walking or running pace.").weak());
        }
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(ui.visuals().warn_fg_color));
        }
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut view.cam.textures, "Textures");
            ui.checkbox(&mut view.cam.wire, "Wireframe");
            ui.checkbox(&mut view.spin, "Turn");
            if !s.scene.sparks.is_empty() {
                ui.checkbox(&mut settings.particles, "Particles").on_hover_text("Sparks, smoke and glows that belong to this model");
            }
            let now = Quality::ALL.iter().find(|q| q.0 == settings.quality).map_or("", |q| q.1);
            ui.menu_button(format!("Quality: {now}  ⏷"), |ui| {
                for (q, name, tip) in Quality::ALL {
                    if ui.selectable_label(settings.quality == q, name).on_hover_text(tip).clicked() {
                        settings.quality = q;
                        ui.close();
                    }
                }
            });
            stage.ui(ui, settings);
            ui.add(egui::Label::new(RichText::new(format!("{} triangles", self.act.as_ref().map_or(s.scene.model.triangles(), |a| a.show.triangles(self.time)))).weak()).extend());
        });
        self.below = ui.cursor().top() - top;
        save
    }

    fn movement(&mut self, ui: &mut egui::Ui, settings: &mut Settings) {
        let now = Travel::ALL.iter().find(|t| t.0 == settings.travel).map_or("", |t| t.1);
        let text = RichText::new(format!("{now}  ⏷"));
        let text = if settings.travel == Travel::Spot { text } else { text.color(super::accent(ui)) };
        ui.menu_button(text, |ui| {
            for (t, name, tip) in Travel::ALL {
                if ui.selectable_label(settings.travel == t, name).on_hover_text(tip).clicked() {
                    // Without any ground there would be nothing to see of it.
                    if t != Travel::Spot && settings.travel == Travel::Spot && settings.around.floor == super::stage::FloorKind::None {
                        settings.around.grid = true;
                    }
                    settings.travel = t;
                    ui.close();
                }
            }
            ui.separator();
            for (p, name, tip) in Pace::ALL {
                if ui.add_enabled(settings.travel != Travel::Spot, egui::Button::selectable(settings.pace == p, name)).on_hover_text(tip).clicked() {
                    settings.pace = p;
                    ui.close();
                }
            }
        })
        .response
        .on_hover_text("Where it runs");
    }
    fn menu(&mut self, ui: &mut egui::Ui, c: &Arc<Cache>, page: Page, id: u32) {
        let title = match (self.wanted, self.anim_name.as_str()) {
            (None, _) => "No animation".to_string(),
            (Some(i), "") => format!("Animation {i}"),
            (Some(_), n) => n.chars().take(30).collect(),
        };
        let config = egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        egui::containers::menu::MenuButton::new(format!("{title}  ⏷")).config(config).ui(ui, |ui| {
            ui.set_width(390.0);
            let ctx = ui.ctx().clone();
            let skeleton = self.anim.as_ref().map(|a| a.skeleton);
            if let (Some(k), None) = (skeleton, &self.fit_task) {
                if self.fitting.as_ref().is_none_or(|f| f.0 != k) {
                    let c = c.clone();
                    self.fit_task = Some(Task::new(&ctx, move || Ok((k, c.animations_with(k)?))));
                }
            }
            let mut pick = None;
            let r = ui.add(egui::TextEdit::singleline(&mut self.find).hint_text("Search, or type any animation number").desired_width(f32::INFINITY));
            let find = self.find.trim().to_lowercase();
            if let Ok(n) = find.parse::<u32>() {
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.button(format!("▶  Animation {n}")).clicked() || enter {
                    pick = Some(n);
                }
            }
            let mut rows: Vec<(String, Option<u32>)> = vec![("No animation".into(), None)];
            for (n, a) in self.offered(page) {
                let i = c.internal("animation", a).unwrap_or_default();
                rows.push((if i.is_empty() { format!("{n}  ({a})") } else if i == n { format!("{i}  ({a})") } else { format!("{n}:  {i}  ({a})") }, Some(a)));
            }
            if let Some((_, f)) = self.fitting.as_ref().filter(|f| Some(f.0) == skeleton) {
                let known: std::collections::HashSet<_> = rows.iter().filter_map(|r| r.1).collect();
                rows.extend(f.iter().filter(|x| !known.contains(&x.0)).map(|(a, n)| (if n.is_empty() { a.to_string() } else { format!("{n}  ({a})") }, Some(*a))));
            }
            rows.retain(|r| find.is_empty() || r.0.to_lowercase().contains(&find));
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{} animations {}", rows.iter().filter(|r| r.1.is_some()).count(), if self.is_head() && self.anim.is_none() { "of talking heads" } else { "for this model" })).weak());
                if self.fit_task.is_some() || self.users_task.is_some() {
                    ui.spinner();
                }
            });
            if page == Page::Models && self.users.is_none() && self.users_task.is_none() && ui.button("Find animations of things that use this model").clicked() {
                let c = c.clone();
                self.users_task = Some(Task::new(&ctx, move || c.animations_of_model(id)));
            }
            egui::ScrollArea::vertical().max_height(340.0).min_scrolled_height(200.0).auto_shrink([false, true]).show_rows(ui, 20.0, rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (text, a) in &rows[range] {
                    let b = egui::Button::selectable(*a == self.wanted, (text.as_str(), egui::Atom::grow())).truncate();
                    if ui.add(b.min_size(vec2(ui.available_width(), 20.0))).clicked() {
                        match a {
                            Some(a) => pick = Some(*a),
                            None => self.stop(),
                        }
                    }
                }
            });
            if let Some(a) = pick {
                ui.close(); // the list covers the model
                self.playing = true;
                self.load(&ctx, c, a);
            }
        });
    }

    /// Extension and the work for a save, to be run after a file was chosen.
    pub fn save(&self, c: &Arc<Cache>, page: Page, id: u32, view: &View, back: [u8; 3], around: Arc<Backdrop>, set: &Settings, what: Save) -> Option<(&'static str, Make)> {
        let s = self.shown.clone()?;
        let (anim, time, cam) = (self.motion(), self.time, view.cam);
        let pose = move |s: &Shown| anim.as_ref().map(|a| a.pose(&s.scene.model, &s.rest, time));
        let motion = self.motion();
        let (particles, look) = (set.particles, set.picture);
        let gif = export::GifLook { go: (self.travel, self.drift(set)), ..set.gif };
        let drift = self.drift(set);
        // As they are at this moment.
        let still = self.motion();
        let clock = if still.is_some() { self.time } else { self.clock };
        let anim = self.anim.clone();
        let act = self.act.as_ref().map(|a| (c.clone(), a.what.clone(), a.form));
        Some(match what {
            Save::Glb(_) if act.is_some() => ("glb", Box::new(move |_| act.map(|(c, t, f)| export::glb(&c.scene(transmog::thing_model(&c, &t, f)?, 2048))).unwrap())),
            Save::Stl if act.is_some() => ("stl", Box::new(move |_| act.map(|(c, t, f)| export::stl(&transmog::thing_model(&c, &t, f)?, None)).unwrap())),
            Save::Glb(_) | Save::GlbAll => {
                let (moving, all) = (what != Save::Glb(false), if what == Save::GlbAll { self.own.clone() } else { vec![] });
                let look = (self.look > 0).then(|| self.looks[self.look - 1].1.clone());
                let (c, anim, name) = (c.clone(), anim.filter(|_| moving), self.anim_name.clone());
                // A dressed character exists only here.
                let own = (page == Page::Dress).then(|| s.scene.model.clone());
                ("glb", Box::new(move |p| {
                    let s = c.scene(own.map_or_else(|| model(&c, page, id, look.as_deref()), Ok)?, 2048);
                    if all.is_empty() {
                        return export::glb_moving(&s, &anim.as_deref().map(|a| (a, name.as_str())).into_iter().collect::<Vec<_>>());
                    }
                    p.total.store(all.len(), Relaxed);
                    let mut list = vec![];
                    for (name, a) in &all {
                        anyhow::ensure!(!p.cancel.load(Relaxed), "stopped");
                        // One that is damaged or not here does not spoil the others.
                        if let Ok(a) = c.animation(*a) {
                            list.push((a, name.as_str()));
                        }
                        p.done.fetch_add(1, Relaxed);
                    }
                    export::glb_moving(&s, &list.iter().map(|(a, n)| (a, *n)).collect::<Vec<_>>())
                }))
            }
            Save::Stl => ("stl", Box::new(move |_| export::stl(&s.scene.model, pose(&s).as_deref()))),
            Save::Picture => (
                look.kind.ext(),
                Box::new(move |_| {
                    let dots = if particles { Cloud::new(&s.scene, still.as_deref().map(|a| (a, &*s.rest))).at(clock, drift) } else { vec![] };
                    export::picture(&s.scene, pose(&s).as_deref(), &dots, &cam, look, back, &around)
                }),
            ),
            Save::Gif => ("gif", Box::new(move |p| export::gif(&s.scene, motion.as_deref().map(|a| (a, &*s.rest)), &cam, gif, back, &around, particles, p))),
        })
    }
}
