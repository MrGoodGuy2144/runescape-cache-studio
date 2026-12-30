//! The whole page on a graphics card, used with the mouse and the keyboard. RSCT_CACHE=folder, and
//! RSCT_OUT=folder for pictures. One at a time: each of them opens a world.
use super::*;
use crate::gpu::offscreen;
use crate::gui::Settings;
use crate::image2d::Img;
use crate::kit::film::Kind;
use crate::kit::{Follow, Forged, Key as Frame, Shot, Walk};
use eframe::egui::Event;
use eframe::egui_glow::Painter;
use crate::sys::Instant;
use std::time::Duration;

struct Hand {
    app: App,
    ctx: egui::Context,
    painter: Painter,
    gl: Arc<glow::Context>,
    size: [u32; 2],
    begin: Instant,
    held: Modifiers,
    mouse: Pos2,
    slow: Duration,
    texts: Vec<(String, Pos2)>,
    _keep: Box<dyn std::any::Any>,
}
impl Hand {
    fn new(size: [u32; 2], light: bool) -> Self {
        let (gl, keep) = offscreen::context(size.map(|v| v as i32)).expect("a graphics card");
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, light, ..Default::default() };
        let mut app = App::new(&ctx, s, false);
        app.card = crate::gpu::Gpu::new(&gl).map(Arc::new);
        let painter = Painter::new(gl.clone(), "", None, false).unwrap();
        app.go(Page::Scenes, None);
        let mut h = Self { app, ctx, painter, gl, size, begin: Instant::now(), held: Modifiers::NONE, mouse: Pos2::ZERO, slow: Duration::ZERO, texts: vec![], _keep: Box::new(keep) };
        h.settle();
        h
    }
    fn frame(&mut self, mut events: Vec<Event>) {
        let one = Instant::now();
        events.insert(0, Event::ModifiersChanged(self.held));
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(self.size[0] as f32, self.size[1] as f32))), time: Some(self.begin.elapsed().as_secs_f64()), events, ..Default::default() };
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(input, |ui| app.frame(ui));
        fn texts(s: &egui::Shape, to: &mut Vec<(String, Pos2)>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, to)),
                egui::Shape::Text(t) => to.push((t.galley.text().into(), t.visual_bounding_rect().center())),
                _ => {}
            }
        }
        self.texts.clear();
        out.shapes.iter().for_each(|s| texts(&s.shape, &mut self.texts));
        let shapes = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        self.painter.clear(self.size, [0.0, 0.0, 0.0, 1.0]);
        self.painter.paint_and_update_textures(self.size, out.pixels_per_point, &shapes, &mut out.textures_delta);
        unsafe { self.gl.finish() };
        self.slow = self.slow.max(one.elapsed());
    }
    fn settle(&mut self) {
        let (t, mut calm) = (Instant::now(), 0);
        while calm < 8 {
            self.frame(vec![]);
            let busy = self.app.busy() || self.app.kit.scene.land.card.unfinished() || self.app.kit.scene.snap;
            calm = if busy { 0 } else { calm + 1 };
            if t.elapsed() > Duration::from_secs(60) {
                self.shot("stuck");
                let s = &self.app.kit.scene;
                panic!("keeps loading: scene {} land {} stock {:?} stale {} card {} app {}", s.busy(), s.land.busy(), s.stock.as_ref().map(|s| s.busy()), s.stale, s.land.card.unfinished(), self.app.busy());
            }
            std::thread::sleep(Duration::from_millis(3));
        }
    }
    fn wait(&mut self, seconds: f64) {
        let t = Instant::now();
        while t.elapsed().as_secs_f64() < seconds {
            self.frame(vec![]);
            std::thread::sleep(Duration::from_millis(4));
        }
    }
    fn to(&mut self, p: Pos2) {
        self.mouse = p;
        self.frame(vec![Event::PointerMoved(p)]);
    }
    fn button(&mut self, button: PointerButton, pressed: bool) {
        let e = Event::PointerButton { pos: self.mouse, button, pressed, modifiers: self.held };
        self.frame(vec![e]);
    }
    fn click(&mut self, p: Pos2, b: PointerButton) {
        self.to(p);
        self.button(b, true);
        self.button(b, false);
        self.frame(vec![]);
        // Not the first half of a double click.
        std::thread::sleep(Duration::from_millis(320));
        self.settle();
    }
    fn drag(&mut self, a: Pos2, b: Pos2, button: PointerButton) {
        self.to(a);
        self.button(button, true);
        for i in 1..=8 {
            self.to(a + (b - a) * (i as f32 / 8.0));
        }
        self.button(button, false);
        self.settle();
    }
    /// Clicks on the only place with this text.
    fn press(&mut self, text: &str) {
        self.frame(vec![]);
        let at: Vec<Pos2> = self.texts.iter().filter(|t| t.0 == text).map(|t| t.1).collect();
        assert!(!at.is_empty(), "no {text} in {:?}", self.texts.iter().map(|t| &t.0).collect::<Vec<_>>());
        self.click(at[0], PointerButton::Primary);
    }
    /// Clicks on the one painted last, above everything else.
    fn last(&mut self, text: &str) {
        self.frame(vec![]);
        let at = self.texts.iter().rfind(|t| t.0 == text).unwrap_or_else(|| panic!("no {text}")).1;
        self.click(at, PointerButton::Primary);
    }
    fn key(&mut self, key: Key, held: Modifiers) {
        self.held = held;
        for pressed in [true, false] {
            self.frame(vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: held }]);
        }
        self.held = Modifiers::NONE;
        self.settle();
    }
    fn write(&mut self, text: &str) {
        self.frame(vec![Event::Text(text.into())]);
        self.settle();
    }
    fn shot(&self, name: &str) -> Img {
        let [w, h] = self.size.map(|v| v as usize);
        let mut shot = Img::new(w, h);
        unsafe { self.gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut shot.px))) };
        shot.px = shot.px.chunks_exact(w * 4).rev().flatten().copied().collect();
        if let Some(to) = std::env::var_os("RSCT_OUT") {
            std::fs::write(std::path::Path::new(&to).join(format!("{name}.png")), shot.png().unwrap()).unwrap();
        }
        shot
    }
    fn lens(&self) -> Lens {
        let s = &self.app.kit.scene;
        Lens::new(s.rect.unwrap(), s.eyes())
    }
    /// Where an actor is in the picture.
    fn actor(&self, id: u32) -> Pos2 {
        self.lens().to(self.app.kit.scene.middle(id).unwrap()).unwrap()
    }
    /// Where the middle of a tile is in the picture.
    fn tile(&self, t: [i32; 2], level: u8) -> Pos2 {
        let s = &self.app.kit.scene;
        let [x, z] = t.map(|v| (v as f32 + 0.5) * TILE);
        let y = if s.on_stage() { 0.0 } else { s.land.known().unwrap().stand(level, x, z) };
        self.lens().to([x, y, z]).unwrap()
    }
    fn at(&self, id: u32) -> [f32; 2] {
        self.app.kit.setup.actor(id).unwrap().at
    }
    /// Adds a result of a search.
    fn add(&mut self, kind: &str, find: &str, row: &str) -> u32 {
        self.press("+ Add");
        self.last(kind);
        if self.texts.iter().any(|t| t.0 == "Name or number") { self.last("Name or number") } else { self.last(&self.app.kit.objects.finder.text.clone()) }
        self.key(Key::A, Modifiers::COMMAND);
        self.write(find);
        self.last(row);
        self.key(Key::Escape, Modifiers::NONE);
        self.app.kit.main.unwrap()
    }
}

/// Only what it looks like. RSCT_SIZE=1920x1080, RSCT_LIGHT=1
#[test]
#[ignore]
fn kit_page() {
    let size = std::env::var("RSCT_SIZE").ok().and_then(|s| s.split_once('x').map(|(a, b)| [a.parse().unwrap(), b.parse().unwrap()])).unwrap_or([1280, 800]);
    let light = std::env::var_os("RSCT_LIGHT").is_some();
    let mut h = Hand::new(size, light);
    let name = format!("page-{}{}", size[0], if light { "-light" } else { "" });
    h.shot(&format!("{name}-empty"));
    h.app.add_to_scene(Source::default(), "Adventurer".into());
    h.app.add_to_scene(Source::Npc(0), "Hans".into());
    h.settle();
    h.shot(&name);
}

fn out(name: &str) -> PathBuf {
    std::env::var_os("RSCT_OUT").map_or(std::env::temp_dir(), Into::into).join(name)
}
/// Width, height, pictures and seconds of a film, as ffprobe says.
fn probe(p: &std::path::Path) -> (u32, u32, u32, f64) {
    let o = std::process::Command::new("ffprobe").args(["-v", "error", "-count_frames", "-select_streams", "v", "-show_entries", "stream=width,height,nb_read_frames:format=duration", "-of", "default=nk=1:nw=1"]).arg(p).output().unwrap();
    let t = String::from_utf8_lossy(&o.stdout).into_owned();
    let v: Vec<f64> = t.lines().map(|l| l.parse().unwrap()).collect();
    (v[0] as u32, v[1] as u32, v[2] as u32, v[3])
}
impl Hand {
    fn film(&mut self, name: &str, how: FilmLook, range: [f64; 2]) -> PathBuf {
        let k = &mut self.app.kit.scene;
        (k.look.film, k.form) = (how, Some(range));
        let (file, t) = (out(name), Instant::now());
        let _ = std::fs::remove_file(&file);
        self.app.start_film(file.clone());
        while self.app.kit.scene.film.is_some() || self.app.save_task.is_some() {
            self.frame(vec![]);
            assert!(t.elapsed() < Duration::from_secs(120), "the film never ends");
        }
        println!("{name}: {:?} in {:?}, {:?}", probe(&file), t.elapsed(), self.app.message);
        file
    }
}
/// A scene on the stage from the first click to the film.
#[test]
#[ignore]
fn kit_stage_page() {
    let mut h = Hand::new([1280, 800], false);
    // Nothing is there yet.
    assert!(!h.app.kit.changed() && h.app.kit.setup.actors.is_empty());
    let hans = h.add("NPCs", "Hans", "Hans");
    let fire = h.add("Effects", "10than", "10thanniversary cake green candles lit");
    h.app.add_to_scene(Source::default(), "Adventurer".into());
    h.settle();
    let me = h.app.kit.main.unwrap();
    h.shot("stage-added");
    // Dragged by the body it follows the mouse; other places turn the view.
    let (a, b) = (h.at(me), h.tile([29, 30], 0));
    let grip = h.actor(me);
    let feet = h.tile(a.map(|v| v as i32), 0);
    h.drag(grip, grip + (b - feet), PointerButton::Primary);
    println!("{a:?} -> {:?}", h.at(me));
    assert!(h.at(me) != a && h.at(me).iter().all(|v| v.fract() == 0.5) && h.app.kit.picked == [me].into());
    let yaw = h.app.kit.scene.view.yaw;
    h.drag(egui::pos2(1100.0, 120.0), egui::pos2(1000.0, 140.0), PointerButton::Primary);
    assert!(h.app.kit.scene.view.yaw != yaw && h.app.kit.scene.view.yaw < 1.0);
    h.app.kit.scene.view = front();
    // One step back for the whole drag.
    h.key(Key::Z, Modifiers::COMMAND);
    assert_eq!(h.at(me), a);
    h.key(Key::Y, Modifiers::COMMAND);
    // A path with the right button.
    let to = h.tile([35, 31], 0);
    h.click(to, PointerButton::Secondary);
    h.shot("stage-menu");
    h.press("Walk here (F)");
    let way = |h: &Hand| h.app.kit.setup.keys(Some(me), Track::Move).iter().map(|k| if let Act::Move(w) = &k.act { w.path.clone() } else { vec![] }).collect::<Vec<_>>();
    assert_eq!((way(&h).len(), way(&h)[0].last()), (1, Some(&[35, 31])), "{:?}", way(&h));
    let n = way(&h)[0].len();
    h.to(h.tile([36, 33], 0));
    h.wait(0.2);
    h.key(Key::F, Modifiers::NONE);
    assert_eq!(way(&h)[0].last(), Some(&[36, 33]));
    h.key(Key::Backspace, Modifiers::NONE);
    assert_ne!(way(&h)[0].last(), Some(&[36, 33]));
    assert!(way(&h)[0].len() > n);
    h.shot("stage-path");
    // Turned with the keys, and with the knob.
    h.click(h.actor(hans), PointerButton::Primary);
    assert_eq!(h.app.kit.main, Some(hans));
    let f = h.app.kit.setup.actor(hans).unwrap().facing;
    h.key(Key::R, Modifiers::NONE);
    h.key(Key::R, Modifiers::NONE);
    h.key(Key::R, Modifiers::SHIFT);
    let g = h.app.kit.setup.actor(hans).unwrap().facing;
    assert!((g - f - edit::EIGHTH).abs() < 1e-4, "{f} {g}");
    let (knob, _) = overlay::handle(&h.app.kit, &h.lens()).unwrap();
    let at = h.at(hans);
    let east = h.lens().to([(at[0] + 2.0) * TILE, 0.0, at[1] * TILE]).unwrap();
    h.drag(knob, east, PointerButton::Primary);
    let g = h.app.kit.setup.actor(hans).unwrap().facing;
    assert!((g - PI / 2.0).abs() < 1e-3, "{g}");
    // Signs, a camera, and playing.
    h.app.kit.edit("test", |s| {
        s.put(Some(hans), Track::Text, Frame { tick: 1.0, act: Act::Text(crate::kit::Text { lasts: 4.0, text: "Good day!".into() }) });
        s.put(Some(hans), Track::Health, Frame { tick: 1.0, act: Act::Health(crate::kit::Health { now: 4000, ..Default::default() }) });
        s.put(Some(hans), Track::Hit1, Frame { tick: 2.0, act: Act::Hit(Default::default()) });
    });
    h.app.kit.settle();
    h.key(Key::Q, Modifiers::COMMAND);
    h.app.kit.time = 4.0;
    h.app.kit.scene.view = View { eye: [27.0 * TILE, 1600.0, 28.0 * TILE], yaw: 0.8, pitch: -0.3, wide: 0.62 };
    h.settle();
    h.key(Key::Q, Modifiers::COMMAND);
    assert_eq!(h.app.kit.setup.camera.len(), 2);
    h.app.kit.scene.view = front();
    h.app.kit.time = 2.5;
    h.settle();
    h.shot("stage-signs");
    h.press("Scene camera");
    h.shot("stage-through");
    // Flying leaves the camera of the scene.
    h.drag(egui::pos2(1150.0, 300.0), egui::pos2(1140.0, 300.0), PointerButton::Primary);
    assert!(!h.app.kit.scene.through);
    h.app.kit.time = 0.0;
    h.key(Key::Space, Modifiers::NONE);
    assert!(h.app.kit.playing);
    h.wait(1.0);
    let t = h.app.kit.time;
    assert!((1.3..3.0).contains(&t), "{t}");
    h.key(Key::Space, Modifiers::NONE);
    // Copies, deletes, and all of them.
    let before = h.app.kit.setup.actors.len();
    h.click(h.actor(hans), PointerButton::Primary);
    h.key(Key::D, Modifiers::COMMAND);
    assert_eq!(h.app.kit.setup.actors.len(), before + 1);
    h.key(Key::Delete, Modifiers::NONE);
    assert_eq!(h.app.kit.setup.actors.len(), before);
    assert!(h.app.kit.setup.actor(hans).is_some() && h.app.kit.setup.actor(fire).is_some());
    // With a chosen keyframe Delete is for that.
    h.click(h.actor(hans), PointerButton::Primary);
    h.app.kit.keys = [(Some(hans), Track::Text, 1f64.to_bits())].into();
    h.key(Key::Delete, Modifiers::NONE);
    assert!(h.app.kit.setup.actors.len() == before && h.app.kit.setup.keys(Some(hans), Track::Text).is_empty());
    h.key(Key::Z, Modifiers::COMMAND);
    // Saved and opened.
    let file = out("test.rsscene");
    let _ = std::fs::remove_file(&file);
    h.app.save_scene(file.with_extension(""));
    h.settle();
    assert!(!h.app.kit.changed() && h.app.kit.file == Some(file.clone()));
    let saved = h.app.kit.setup.clone();
    h.app.kit.edit("x", |s| s.actors.clear());
    h.press("New");
    h.shot("stage-question");
    h.press("Do not save");
    assert!(h.app.kit.setup.actors.is_empty() && h.app.kit.file.is_none() && !h.app.kit.changed());
    h.app.scene_next(Next::Open(Some(file)));
    h.settle();
    assert!(h.app.kit.setup == saved && !h.app.kit.changed() && !h.app.kit.can_undo());
    // Films.
    h.press("Save film");
    h.shot("stage-film");
    let mp4 = h.film("stage.mp4", FilmLook { kind: Kind::Mp4, size: [640, 360], fps: 30, quality: 1 }, [0.0, 4.0]);
    assert_eq!(probe(&mp4).0, 640);
    assert_eq!(probe(&mp4).2, 72);
    let gif = h.film("stage.gif", FilmLook { kind: Kind::Gif, size: [320, 240], fps: 20, quality: 1 }, [1.0, 3.0]);
    assert_eq!((probe(&gif).0, probe(&gif).2), (320, 24));
    assert!(h.app.kit.setup == saved && h.app.kit.scene.film.is_none());
    // Stopped halfway there is no file.
    h.app.kit.scene.form = Some([0.0, 4.0]);
    h.app.start_film(out("stopped.mp4"));
    (0..10).for_each(|_| h.frame(vec![]));
    assert!(h.app.kit.scene.film.is_some());
    h.shot("stage-filming");
    h.app.saving.as_ref().unwrap().progress.cancel.store(true, Relaxed);
    h.settle();
    assert!(!out("stopped.mp4").exists() && h.app.kit.scene.film.is_none(), "{:?}", h.app.message);
    // Another cache in the middle of a film.
    h.app.start_film(out("stopped.mp4"));
    (0..5).for_each(|_| h.frame(vec![]));
    h.app.kit.other_cache();
    h.settle();
    assert!(h.app.kit.setup == saved && !out("stopped.mp4").exists() && h.app.kit.scene.state.actors.len() == saved.actors.len());
    h.app.kit.scene.snap = true;
    h.settle();
    println!("{:?}, slowest {:?}", h.app.message, h.slow);
}

/// Which way the feet that stand push in each of the animations for going, seen from the body.
#[test]
#[ignore]
fn kit_sides() {
    let mut h = Hand::new([640, 480], false);
    let c = h.app.cache.clone().unwrap();
    let npc = |name: &str| (0..3000).find(|i| c.name_of("npc", *i).as_deref() == Some(name)).map(|i| Source::Npc(i as u32));
    let mut all = vec![("person".to_string(), Source::default())];
    all.extend(["Man", "Guard", "Goblin", "Cow"].iter().filter_map(|n| Some((n.to_string(), npc(n)?))));
    // Sets that use the steps to a side for turning too: which side is it?
    let mut same = [0; 4];
    for (_, d) in c.entries(2, 32).unwrap().iter() {
        let Ok(m) = crate::schema::animset().decode(d) else { continue };
        let get = |k: &str| m.get(k).and_then(|v| v.as_u64());
        let (Some(l), Some(r), turn, other) = (get("walk_left"), get("walk_right"), get("turn"), get("turn_other_way")) else { continue };
        if l != r {
            for (n, yes) in [turn == Some(l), turn == Some(r), other == Some(l), other == Some(r)].into_iter().enumerate() {
                same[n] += yes as u32;
            }
        }
    }
    println!("turn is the step to the left {} right {}, the other way left {} right {}", same[0], same[1], same[2], same[3]);
    // Creatures with an animation of their own for each side.
    let mut seen = HashSet::new();
    for i in 0..33000 {
        let Some(p) = crate::gui::kit::keys::poses_of(&c, crate::gui::kit::keys::Of::Npc, i) else { continue };
        if let (Some(r), Some(l)) = (p.idle_right, p.idle_left) && r != l && seen.len() < 40 && seen.insert((r, l)) {
            all.push((format!("{i} {}", c.name_of("npc", i as i64).unwrap_or_default()), Source::Npc(i)));
        }
    }
    for (name, source) in all {
        h.app.kit.setup.actors = vec![Actor { id: 1, source: source.clone(), facing: 0.0, ..Default::default() }];
        h.app.kit.setup.last = 1;
        h.settle();
        let p = h.app.kit.facts().poses(&source);
        println!("{name}: {p:?}");
        for (what, id) in [("walk", p.walk), ("back", p.back), ("right", p.right), ("left", p.left), ("turn right", p.idle_right), ("turn left", p.idle_left)] {
            let Some(id) = id else { continue };
            h.app.kit.setup.actors[0].animation = Some(id);
            h.settle();
            let stock = h.app.kit.scene.stock.clone().unwrap();
            let long = stock.length(id).unwrap_or(1.0);
            let n = 60;
            let at = |i: usize| {
                let s = Play::default().at(&h.app.kit.setup, long as f64 * i as f64 / n as f64 / TICK, &*stock);
                let a = stock.show_at(&s, 0.0).0.remove(0);
                let m = &a.form.mesh;
                m.corners.iter().enumerate().map(|(i, c)| {
                    let q = match (&a.bones, m.skin.get(i)) {
                        (Some(b), Some(s)) => {
                            let mut to = [0.0f32; 3];
                            let whole: f32 = s.share.iter().map(|v| *v as f32).sum();
                            for k in 0..4 {
                                let v = crate::world::point(&b[s.bones[k] as usize], s.pos);
                                (0..3).for_each(|j| to[j] += v[j] * s.share[k] as f32 / whole.max(1.0));
                            }
                            to
                        }
                        _ => c.pos,
                    };
                    minus(crate::world::point(&a.mat, q), [32.5 * TILE, 0.0, 32.5 * TILE])
                }).collect::<Vec<_>>()
            };
            let (mut east, mut north, mut clock) = (0.0, 0.0, 0.0);
            for i in 0..n {
                let (a, b) = (at(i), at(i + 1));
                let mut low: Vec<usize> = (0..a.len()).collect();
                low.sort_by(|x, y| (a[*x][1] + b[*x][1]).total_cmp(&(a[*y][1] + b[*y][1])));
                low.truncate(a.len() / 40 + 1);
                let k = low.len() as f32;
                // The turn that fits best, around their own middle.
                let mid = |p: &[[f32; 3]]| [0, 2].map(|j| low.iter().map(|v| p[*v][j]).sum::<f32>() / k);
                let (p, q) = (mid(&a), mid(&b));
                east += q[0] - p[0];
                north += q[1] - p[1];
                let (mut over, mut along) = (0.0, 0.0);
                for v in low {
                    let (x, y, u, w) = (a[v][0] - p[0], a[v][2] - p[1], b[v][0] - q[0], b[v][2] - q[1]);
                    over += u * y - w * x;
                    along += u * x + w * y;
                }
                clock += over.atan2(along.max(1.0));
            }
            println!("  {what:10} {id:6}: feet go {east:7.0} to the right, {north:7.0} ahead, {:6.0} degrees clockwise", clock.to_degrees());
        }
    }
}
/// The same in the world: in front of the castle of Lumbridge.
#[test]
#[ignore]
fn kit_world_page() {
    let mut h = Hand::new([1280, 800], false);
    let k = &mut h.app.kit;
    k.setup.place = Place::World(View { eye: [3239.0 * TILE, 5200.0, 3212.0 * TILE], yaw: 5.4, pitch: -0.42, wide: 0.62 });
    k.opened();
    h.settle();
    h.shot("world-empty");
    h.app.add_to_scene(Source::default(), "Adventurer".into());
    let me = h.app.kit.main.unwrap();
    h.settle();
    println!("{:?} floor {}", h.at(me), h.app.kit.setup.actor(me).unwrap().level);
    // To the outside of the gate, and from there into the court.
    h.app.put_here(0, [3233, 3218]);
    h.settle();
    assert_eq!(h.at(me), [3233.5, 3218.5]);
    let to = h.tile([3231, 3218], 0);
    h.click(to, PointerButton::Secondary);
    h.shot("world-menu");
    h.press("Walk here (F)");
    let way = |h: &Hand| h.app.kit.setup.keys(Some(me), Track::Move).iter().flat_map(|k| if let Act::Move(w) = &k.act { w.path.clone() } else { vec![] }).collect::<Vec<_>>();
    assert_eq!(way(&h).last(), Some(&[3231, 3218]), "{:?}", way(&h));
    h.app.walk_to(me, 0, [3213, 3219]);
    h.settle();
    println!("{:?}", way(&h));
    assert_eq!(way(&h).last(), Some(&[3213, 3219]));
    assert!(way(&h).windows(2).all(|p| (p[0][0] - p[1][0]).abs() <= 1 && (p[0][1] - p[1][1]).abs() <= 1));
    h.app.kit.time = 9.0;
    h.settle();
    h.shot("world-path");
    // Something of the world, copied where it stands.
    let s = &h.app.kit.scene;
    let lens = h.lens();
    let (all, r) = (s.land.list().cloned().collect::<Vec<_>>(), s.rect.unwrap());
    let seen = |people: bool| all.iter().flat_map(|b| if people { &b.people } else { &b.spots }).filter(|p| !p.quest && p.radius < 1500.0).filter_map(|p| Some((p, lens.to(p.centre).filter(|q| r.shrink(60.0).contains(*q))?))).find(|(p, q)| {
        let found = hit(all.iter(), lens.eye, lens.ray(*q), 60.0 * TILE, s.show(), false);
        found.is_some_and(|f| f.centre == p.centre) && s.stock.as_ref().unwrap().hit(&s.state, lens.eye, lens.ray(*q)).is_none()
    }).map(|(p, q)| (p.id, p.mat, q));
    let found = [seen(true), seen(false)];
    for f in found {
        let Some((id, mat, q)) = f else { println!("nobody in sight"); continue };
        let n = h.app.kit.setup.actors.len();
        h.click(q, PointerButton::Secondary);
        h.press("Add to scene");
        assert_eq!(h.app.kit.setup.actors.len(), n + 1);
        h.settle();
        let a = h.app.kit.setup.actors.last().unwrap().clone();
        println!("{} {:?} at {:?} facing {} scale {} lift {}", a.name, a.source, a.at, a.facing, a.scale, a.lift);
        // Its matrix is that of the world.
        let s = &h.app.kit.scene;
        let one = crate::kit::play::State { actors: s.state.actors.iter().filter(|x| x.id == a.id).cloned().collect(), ..Default::default() };
        let now = s.stock.as_ref().unwrap().show(&one).0.remove(0).mat;
        println!("{id}: {mat:?}\n   {now:?}");
        // People have their size in the model.
        for i in 0..3 {
            assert!((mat[i][3] - now[i][3]).abs() < 40.0);
        }
        let angle = |m: &crate::world::Mat| (-m[2][0]).atan2(m[0][0]);
        assert!(((angle(&mat) - angle(&now) + PI).rem_euclid(2.0 * PI) - PI).abs() < 0.01);
    }
    h.shot("world-copies");
    // A camera that follows, and a film of it.
    h.app.kit.pick(Some(me), false);
    let v = h.app.kit.scene.view;
    h.app.kit.edit("test", |s| s.put(None, Track::Camera, Frame { tick: 0.0, act: Act::Camera(Shot { view: v, follow: Some(Follow { actor: me, distance: 9.0 * TILE }), ..Default::default() }) }));
    h.app.kit.settle();
    h.app.kit.time = 14.0;
    h.press("Scene camera");
    h.shot("world-follow");
    let film = h.film("world.mp4", FilmLook { kind: Kind::Mp4, size: [854, 480], fps: 25, quality: 1 }, [4.0, 16.0]);
    assert_eq!(probe(&film).2, 180);
    // To the stage and back.
    let before = h.app.kit.setup.clone();
    h.press("Empty stage");
    h.settle();
    h.shot("world-on-stage");
    assert!(h.app.kit.scene.on_stage() && h.at(me).iter().all(|v| (0.0..64.0).contains(v)), "{:?}", h.at(me));
    h.key(Key::Z, Modifiers::COMMAND);
    h.settle();
    assert!(h.app.kit.setup == before && !h.app.kit.scene.on_stage());
    // Smooth while it plays.
    h.app.kit.time = 0.0;
    h.slow = Duration::ZERO;
    h.app.kit.playing = true;
    let (t, mut n) = (Instant::now(), 0);
    while t.elapsed() < Duration::from_secs(3) {
        h.frame(vec![]);
        n += 1;
    }
    println!("{} pictures a second, slowest {:?}", n / 3, h.slow);
}
/// Fifty actors on the stage.
#[test]
#[ignore]
fn kit_crowd() {
    let mut h = Hand::new([1920, 1080], false);
    let c = h.app.cache.clone().unwrap();
    let folk: Vec<u32> = (1..3000).filter(|i| c.name_of("npc", *i).is_some_and(|n| ["Man", "Woman", "Guard", "Wizard"].contains(&&n[..]))).map(|i| i as u32).take(25).collect();
    h.app.kit.edit("crowd", |s| {
        for i in 0..50u32 {
            let source = if i % 2 == 0 { Source::Npc(folk[i as usize / 2 % folk.len()]) } else { Source::default() };
            let at = [27 + (i % 10) as i32, 31 + (i / 10) as i32 * 2];
            let id = s.number();
            s.actors.push(Actor { id, name: format!("Actor {id}"), source, at: at.map(|v| v as f32 + 0.5), ..Default::default() });
            s.put(Some(id), Track::Move, Frame { tick: 0.0, act: Act::Move(Walk { path: vec![at, [at[0], at[1] + 12]], looping: true, ..Default::default() }) });
        }
        s.length = 100.0;
    });
    h.settle();
    h.shot("crowd");
    println!("{:?}", h.app.kit.scene.problems);
    h.app.kit.playing = true;
    h.slow = Duration::ZERO;
    let (t, mut n) = (Instant::now(), 0);
    while t.elapsed() < Duration::from_secs(4) {
        h.frame(vec![]);
        n += 1;
    }
    println!("{} pictures a second, slowest {:?}", n / 4, h.slow);
    assert!(n > 240);
    h.app.kit.playing = false;
    h.film("crowd.mp4", FilmLook { kind: Kind::Mp4, size: [1920, 1080], fps: 60, quality: 1 }, [0.0, 5.0]);
    // Another page and another cache in the middle of a film.
    let file = out("lost.mp4");
    let _ = std::fs::remove_file(&file);
    h.app.kit.scene.form = Some([0.0, 50.0]);
    h.app.start_film(file.clone());
    (0..40).for_each(|_| h.frame(vec![]));
    h.app.page = Page::Home;
    (0..20).for_each(|_| h.frame(vec![]));
    assert!(h.app.kit.scene.film.is_some());
    h.app.kit.other_cache();
    h.app.page = Page::Scenes;
    h.settle();
    assert!(h.app.kit.scene.film.is_none() && !file.exists() && h.app.kit.setup.actors.len() == 50);
    h.shot("crowd-again");
}

/// Folders, new names and the keys of the list.
#[test]
#[ignore]
fn kit_list() {
    let mut h = Hand::new([1280, 800], false);
    let ids: Vec<u32> = ["One", "Two", "Three"].iter().map(|n| {
        h.app.add_to_scene(Source::default(), n.to_string());
        h.app.kit.main.unwrap()
    }).collect();
    h.app.kit.pick(None, false);
    h.settle();
    h.press("Folder");
    // The button says the same, so the row is the second one.
    h.key(Key::A, Modifiers::COMMAND);
    h.write("Friends");
    h.key(Key::Enter, Modifiers::NONE);
    let s = &h.app.kit.setup;
    assert_eq!(s.folders.iter().map(|f| &f.name[..]).collect::<Vec<_>>(), ["Friends"]);
    let folder = s.folders[0].id;
    // Two of them at once.
    h.press("One");
    let place = |h: &Hand, t: &str| h.texts.iter().find(|x| x.0 == t).unwrap_or_else(|| panic!("no {t} in {:?}", h.texts.iter().map(|t| &t.0).collect::<Vec<_>>())).1;
    h.held = Modifiers::COMMAND;
    let two = place(&h, "Two");
    h.click(two, PointerButton::Primary);
    h.held = Modifiers::NONE;
    assert_eq!(h.app.kit.picked, ids[..2].iter().copied().collect());
    h.drag(two, place(&h, "Friends  (0)"), PointerButton::Primary);
    h.shot("list-folder");
    let inside = |h: &Hand| ids.iter().map(|i| h.app.kit.setup.actor(*i).unwrap().folder == Some(folder)).collect::<Vec<_>>();
    assert_eq!(inside(&h), [true, true, false]);
    // A new name, and none after Escape.
    h.press("Three");
    h.key(Key::F2, Modifiers::NONE);
    h.key(Key::A, Modifiers::COMMAND);
    h.write("Last");
    h.key(Key::Enter, Modifiers::NONE);
    assert_eq!(h.app.kit.setup.actor(ids[2]).unwrap().name, "Last");
    h.key(Key::F2, Modifiers::NONE);
    h.write("No");
    h.key(Key::Escape, Modifiers::NONE);
    assert_eq!(h.app.kit.setup.actor(ids[2]).unwrap().name, "Last");
    // Looks like somebody else, but stays who it is.
    h.press("Dressed man");
    h.last("NPCs");
    if h.texts.iter().any(|t| t.0 == "Name or number") { h.last("Name or number") }
    h.write("Hans");
    h.last("Hans");
    h.key(Key::Escape, Modifiers::NONE);
    let a = h.app.kit.setup.actor(ids[2]).unwrap();
    assert!(matches!(a.source, Source::Npc(_)) && h.app.kit.setup.actors.len() == 3, "{a:?}");
    h.shot("list-exchanged");
    // All, and away with them; the mouse is over the list.
    h.to(place(&h, "Friends  (2)"));
    h.key(Key::A, Modifiers::COMMAND);
    assert_eq!(h.app.kit.picked.len(), 3);
    h.key(Key::Delete, Modifiers::NONE);
    assert!(h.app.kit.setup.actors.is_empty());
    h.key(Key::Z, Modifiers::COMMAND);
    assert_eq!(inside(&h), [true, true, false]);
}

/// Nothing that somebody made is lost between files, dialogs and closing.
#[test]
#[ignore = "needs a game cache: set RSCT_CACHE"]
fn kit_files() {
    let mut h = Hand::new([1280, 800], false);
    let add = |h: &mut Hand, name: &str| {
        let k = &mut h.app.kit;
        k.settle();
        k.edit("add", |s| {
            s.place = Place::Stage(Stage::default());
            let id = s.number();
            s.actors.push(Actor { id, name: name.into(), source: Source::Item(4151), ..Default::default() });
        });
    };
    let dir = out("files");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b) = (dir.join("a.rsscene"), dir.join("b.rsscene"));
    let names = |f: &PathBuf| Setup::parse(&std::fs::read(f).unwrap()).unwrap().actors.into_iter().map(|a| a.name).collect::<Vec<_>>();
    // Saved again while it is still being saved: the last one counts.
    add(&mut h, "one");
    h.app.save_scene(a.clone());
    add(&mut h, "two");
    h.app.save_scene(a.clone());
    h.settle();
    assert_eq!(names(&a), ["one", "two"]);
    assert!(!h.app.kit.changed());
    // Another scene before the save is done: it does not get the file of the old one.
    add(&mut h, "three");
    h.app.save_scene(a.clone());
    h.app.scene_next(Next::New);
    h.settle();
    assert!(h.app.kit.file.is_none() && h.app.kit.setup.actors.is_empty() && names(&a).len() == 3);
    // Changed while a file is being read.
    add(&mut h, "other");
    h.app.save_scene(b.clone());
    h.settle();
    h.app.scene_want(Next::Open(Some(a.clone())));
    add(&mut h, "late");
    h.settle();
    assert_eq!(h.app.kit.setup.actors.len(), 2, "still there");
    h.press("Save");
    assert!(names(&b) == ["other", "late"] && h.app.kit.file == Some(a.clone()) && h.app.kit.setup.actors.len() == 3);
    // Given up on purpose: asked once only.
    add(&mut h, "gone");
    h.app.scene_want(Next::Open(Some(b.clone())));
    h.settle();
    h.press("Do not save");
    assert!(h.app.kit.scene.ask.is_none() && h.app.kit.file == Some(b.clone()));
    // A name without its end, and that file is there already.
    let was = names(&a);
    h.app.save_scene(dir.join("a"));
    h.settle();
    h.press("Cancel");
    assert_eq!(names(&a), was);
    h.app.save_scene(dir.join("a"));
    h.settle();
    h.press("Replace");
    assert_eq!(names(&a), ["other", "late"]);
    // Nothing waits when the scene cannot be saved now. Tests have no dialogs, as when one is open already.
    h.app.scene_next(Next::New);
    add(&mut h, "new");
    h.app.scene_leave();
    h.settle();
    h.last("Save");
    assert!(h.app.kit.scene.ask.is_none() && h.app.kit.scene.after.is_none() && h.app.kit.changed());
    // Another scene has forged models of its own.
    let forged = |id, name: &str| Forged { id, name: name.into(), parts: vec![Default::default()], ..Default::default() };
    h.app.kit.anvil.open(&forged(1, "mine"));
    h.app.kit.open(Setup { forged: vec![forged(1, "theirs")], last: 1, ..Default::default() }, None);
    assert_eq!(h.app.kit.anvil.now().id, 0);
    // From a text field as well, a moment later.
    h.app.kit.open(Setup::default(), Some(b.clone()));
    add(&mut h, "typed");
    let id = egui::Id::unique("a field");
    h.ctx.memory_mut(|m| m.request_focus(id));
    h.key(Key::S, Modifiers::COMMAND);
    assert_eq!(names(&b), ["typed"]);
    // Closing during a film leaves nothing behind.
    h.app.kit.scene.form = Some([0.0, 40.0]);
    h.app.kit.scene.look.film = FilmLook { kind: Kind::Mp4, size: [320, 240], fps: 30, quality: 1 };
    h.app.start_film(dir.join("film.mp4"));
    (0..10).for_each(|_| h.frame(vec![]));
    h.app.scene_leave();
    assert_eq!(h.app.kit.scene.ask, Some(Next::Quit(Lost::Film)));
    h.app.film_leave();
    let mut left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, ["a.rsscene", "b.rsscene"]);
}

/// Undo goes back one step at a time and stays there, whichever way it is asked for.
#[test]
#[ignore = "needs a game cache: set RSCT_CACHE"]
fn kit_undo() {
    let mut h = Hand::new([1280, 800], false);
    let hans = h.add("NPCs", "Hans", "Hans");
    let grip = h.actor(hans);
    h.drag(grip, grip + vec2(90.0, 30.0), PointerButton::Primary);
    h.key(Key::R, Modifiers::NONE);
    h.click(h.tile([35, 31], 0), PointerButton::Secondary);
    h.press("Walk here (F)");
    h.key(Key::Q, Modifiers::COMMAND);
    let steps = h.app.kit.past.len();
    assert!(steps >= 5, "{steps}");
    let mut all = h.app.kit.past.clone();
    all.push(h.app.kit.setup.clone());
    // 0 and 1 are the buttons of the page and of the timeline, 2 is the keyboard.
    for way in 0..3 {
        for (back, sign, key) in [(true, "⟲", Key::Z), (false, "⟳", Key::Y)] {
            for i in 1..=steps {
                match way {
                    2 => h.key(key, Modifiers::COMMAND),
                    w => {
                        h.frame(vec![]);
                        let mut at: Vec<Pos2> = h.texts.iter().filter(|t| t.0 == sign).map(|t| t.1).collect();
                        at.sort_by(|a, b| a.y.total_cmp(&b.y));
                        assert_eq!(at.len(), 2);
                        h.click(at[w], PointerButton::Primary);
                    }
                }
                h.wait(0.1);
                let to = if back { steps - i } else { i };
                assert!(h.app.kit.setup == all[to] && h.app.kit.past.len() == to && h.app.kit.future.len() == steps - to, "way {way} {sign} {i}: {} {}", h.app.kit.past.len(), h.app.kit.future.len());
            }
        }
    }
}
/// The fields of a chosen actor or keyframe never write anything back after an undo.
#[test]
#[ignore = "needs a game cache: set RSCT_CACHE"]
fn kit_undo_fields() {
    let mut h = Hand::new([1280, 1000], false);
    let hans = h.add("NPCs", "Hans", "Hans");
    // Values nobody gets from a field that rounds.
    h.app.kit.edit("odd", |s| {
        let a = s.actor_mut(hans).unwrap();
        (a.at, a.facing, a.scale, a.lift) = ([33.123457, 30.98765], 1.2345678, 1.0123457, 12.3456);
    });
    h.app.kit.settle();
    h.app.kit.time = 1.2345678;
    for (actor, track) in [(None, Track::Camera)].into_iter().chain(Track::ALL.map(|t| (Some(hans), t))) {
        let before = h.app.kit.setup.clone();
        timeline::add_key(&mut h.app.kit, actor, track);
        h.app.kit.settle();
        h.wait(0.1);
        let one = h.app.kit.setup.clone();
        assert!(one != before, "{track:?}");
        let n = h.app.kit.past.len();
        // Another change of the same keyframe, which stays chosen after going back.
        h.app.kit.edit("odd", |s| {
            let list = match actor {
                None => &mut s.camera,
                Some(a) => s.actor_mut(a).unwrap().tracks.get_mut(&track).unwrap(),
            };
            match &mut list[0].act {
                Act::Camera(c) => (c.view.yaw, c.view.wide) = (0.7654321, 0.5432123),
                Act::Turn(t) => (t.from, t.to, t.lasts) = (0.1234567, 2.3456789, 1.23456),
                Act::Show(v) => *v ^= true,
                Act::Effect(e) => e.height = 12.34567,
                Act::Animate(m) => m.start = 0.1234567,
                Act::Move(w) => w.speed = 1.2345678,
                Act::Text(t) => t.lasts = 1.2345678,
                Act::Health(x) => x.lasts = 1.2345678,
                Act::Hit(x) => x.lasts = Some(1.2345678),
                Act::Model(m) => *m = Source::Item(4151),
                Act::Overhead(o) => o.skull = None,
            }
        });
        h.app.kit.settle();
        h.wait(0.1);
        let two = h.app.kit.setup.clone();
        for (key, to) in [(Key::Z, &one), (Key::Z, &before), (Key::Y, &one), (Key::Y, &two)] {
            // Some have nothing to change there.
            if one == two && *to == one && h.app.kit.setup == one {
                continue;
            }
            h.key(key, Modifiers::COMMAND);
            h.wait(0.1);
            assert!(h.app.kit.setup == *to, "{track:?} {key:?}");
        }
        assert_eq!((h.app.kit.past.len(), h.app.kit.future.len()), (n + (one != two) as usize, 0), "{track:?}");
    }
}
