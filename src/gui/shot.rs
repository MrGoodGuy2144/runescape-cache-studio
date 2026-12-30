//! Draws the window to a picture without a screen, for tests and documentation.
use super::stage::{Around, FloorKind, SkyKind};
use super::{App, Page, Settings};
use crate::image2d::Img;
use anyhow::{Result, anyhow};
use eframe::egui::{self, epaint};
use std::collections::HashMap;
use std::path::PathBuf;
use crate::sys::Instant;
use std::time::Duration;

pub struct Shot {
    pub page: String,
    pub find: String,
    pub size: [u32; 2],
    pub cache: Option<PathBuf>,
    pub light: bool,
    pub large: bool,
    /// Places to click once everything is loaded, as x,y; with the right button after an r.
    pub click: Vec<String>,
    /// Ground material and dome model.
    pub around: [Option<u32>; 2],
    pub grid: bool,
    /// Favorites as kind=number=name.
    pub star: Vec<String>,
}

pub fn shoot(o: &Shot) -> Result<Img> {
    let ctx = egui::Context::default();
    let mut around = Around { grid: o.grid, ..Default::default() };
    if let Some(m) = o.around[0] {
        around.floor = FloorKind::Ground(m);
    }
    if let Some(m) = o.around[1] {
        around.sky = SkyKind::Dome(m);
    }
    let s = Settings { cache: o.cache.clone(), light: o.light, download: false, around, ..Default::default() };
    let mut app = App::new(&ctx, s, false);
    for s in &o.star {
        if let [k, id, name] = s.splitn(3, '=').collect::<Vec<_>>()[..] {
            app.settings.favorites.toggle(k, id.parse()?, name);
        }
    }
    let (page, id) = o.page.split_once('=').map_or((o.page.as_str(), None), |(p, i)| (p, i.parse::<u32>().ok()));
    let page = Page::parse(page).ok_or_else(|| anyhow!("unknown page {page}"))?;
    let mut textures: HashMap<egui::TextureId, Img> = HashMap::new();
    let begin = Instant::now();
    let mut calm = 0;
    let mut moved = false;
    let mut events: std::collections::VecDeque<egui::Event> = o
        .click
        .iter()
        .filter_map(|c| c.split_once(','))
        .flat_map(|(x, y)| {
            let (x, button) = x.strip_prefix('r').map_or((x, egui::PointerButton::Primary), |x| (x, egui::PointerButton::Secondary));
            let pos = egui::pos2(x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0));
            let press = |pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
            [egui::Event::PointerMoved(pos), press(true), press(false)]
        })
        .collect();
    loop {
        let next = if calm > 4 { events.pop_front() } else { None };
        if next.is_some() {
            calm = 0;
        }
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Default::default(), egui::vec2(o.size[0] as f32, o.size[1] as f32))),
            time: Some(begin.elapsed().as_secs_f64()),
            events: next.into_iter().collect(),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| app.frame(ui));
        for (id, deltas) in std::mem::take(&mut out.textures_delta.set) {
            for d in deltas {
                let epaint::ImageData::Color(c) = &d.image;
                // Kept premultiplied, that is what the blending below needs.
                let px: Vec<u8> = c.pixels().iter().flat_map(|p| p.to_array()).collect();
                let part = Img { w: c.resolution()[0], h: c.resolution()[1], px };
                match d.pos {
                    None => drop(textures.insert(id, part)),
                    Some([x, y]) => {
                        let t = textures.get_mut(&id).ok_or_else(|| anyhow!("unknown texture"))?;
                        for r in 0..part.h {
                            let (a, b) = (((y + r) * t.w + x) * 4, r * part.w * 4);
                            t.px[a..a + part.w * 4].copy_from_slice(&part.px[b..b + part.w * 4]);
                        }
                    }
                }
            }
        }
        if app.cache.is_some() && !moved {
            moved = true;
            app.show(page, id);
            app.large = o.large;
            if page == Page::Dress {
                app.dress.next = Some(super::dress::Next::Outfit(o.find.clone()));
            } else if page == Page::Pair {
                // Two things of one kind, as items:4151,995.
                let (k, ids) = o.find.split_once(':').unwrap_or(("items", &o.find));
                for (i, id) in ids.split(',').filter_map(|i| i.parse().ok()).take(2).enumerate() {
                    app.pair.set(i, Page::parse(k).map(|p| (p, id)));
                }
            } else if page == Page::Map && !o.find.is_empty() {
                // Tile, floor and pixels for each tile.
                let v: Vec<f32> = o.find.split(',').filter_map(|v| v.parse().ok()).collect();
                if let [x, y, level, zoom] = v[..] {
                    (app.map.mid, app.map.level, app.map.zoom) = ([x, y], level as u8, zoom);
                }
            } else if page == Page::Search {
                app.search.find = o.find.clone();
                app.search.inside = o.large;
            } else if !o.find.is_empty() {
                // "Group=Category,... text" also sets the filter menus.
                let l = app.lists.entry(page).or_default();
                let (set, text) = o.find.split_once(' ').unwrap_or((&o.find, ""));
                if set.contains('=') {
                    let known = ["Type", "Worn on", "Difficulty", "Action", "Properties", "Category", "Name"];
                    for (g, n) in set.split(',').filter_map(|p| p.split_once('=')) {
                        if let Some(g) = known.iter().find(|k| **k == g) {
                            l.picked.insert(*g, n.replace('+', " "));
                        }
                    }
                    l.find = text.into();
                } else {
                    l.find = o.find.clone();
                }
            }
            continue;
        }
        calm = if app.busy() { 0 } else { calm + 1 };
        if calm > 4 && events.is_empty() {
            return Ok(paint(&ctx.tessellate(out.shapes, out.pixels_per_point), &textures, o.size));
        }
        if begin.elapsed() > Duration::from_secs(90) {
            return Err(anyhow!("still loading after 90 seconds"));
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn paint(list: &[egui::ClippedPrimitive], tex: &HashMap<egui::TextureId, Img>, size: [u32; 2]) -> Img {
    let (w, h) = (size[0] as usize, size[1] as usize);
    let mut out = Img::new(w, h);
    out.px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
    for c in list {
        let epaint::Primitive::Mesh(m) = &c.primitive else { continue };
        let Some(t) = tex.get(&m.texture_id) else { continue };
        let clip = c.clip_rect;
        let (cx0, cy0) = (clip.left().round().max(0.0) as usize, clip.top().round().max(0.0) as usize);
        let (cx1, cy1) = ((clip.right().round().max(0.0) as usize).min(w), (clip.bottom().round().max(0.0) as usize).min(h));
        for tri in m.indices.as_chunks::<3>().0 {
            let [a, b, c] = tri.map(|i| &m.vertices[i as usize]);
            let area = (b.pos.x - a.pos.x) * (c.pos.y - a.pos.y) - (c.pos.x - a.pos.x) * (b.pos.y - a.pos.y);
            if area.abs() < 1e-9 {
                continue;
            }
            let lo = a.pos.min(b.pos).min(c.pos);
            let hi = a.pos.max(b.pos).max(c.pos);
            for y in (lo.y.max(0.0) as usize).max(cy0)..(hi.y.ceil().max(0.0) as usize).min(cy1) {
                for x in (lo.x.max(0.0) as usize).max(cx0)..(hi.x.ceil().max(0.0) as usize).min(cx1) {
                    let p = egui::pos2(x as f32 + 0.5, y as f32 + 0.5);
                    // Edges shared by two triangles must be drawn once: top-left rule.
                    let e = |p1: egui::Pos2, p2: egui::Pos2| {
                        let v = ((p1.x - p.x) * (p2.y - p.y) - (p2.x - p.x) * (p1.y - p.y)) / area;
                        let d = (p2 - p1) * area.signum();
                        (v, v > 0.0 || v == 0.0 && (d.y < 0.0 || d.y == 0.0 && d.x > 0.0))
                    };
                    let ((u, i0), (v, i1), (s, i2)) = (e(b.pos, c.pos), e(c.pos, a.pos), e(a.pos, b.pos));
                    if !(i0 && i1 && i2) {
                        continue;
                    }
                    let uv = (a.uv.to_vec2() * u + b.uv.to_vec2() * v + c.uv.to_vec2() * s) * egui::vec2(t.w as f32, t.h as f32) - egui::vec2(0.5, 0.5);
                    let (fx, fy) = (uv.x - uv.x.floor(), uv.y - uv.y.floor());
                    let at = |dx: f32, dy: f32, k: usize| {
                        let (tx, ty) = ((uv.x.floor() + dx).clamp(0.0, t.w as f32 - 1.0) as usize, (uv.y.floor() + dy).clamp(0.0, t.h as f32 - 1.0) as usize);
                        t.px[(ty * t.w + tx) * 4 + k] as f32
                    };
                    let src: [f32; 4] = std::array::from_fn(|k| {
                        let tc = (at(0.0, 0.0, k) * (1.0 - fx) + at(1.0, 0.0, k) * fx) * (1.0 - fy) + (at(0.0, 1.0, k) * (1.0 - fx) + at(1.0, 1.0, k) * fx) * fy;
                        let col = |q: &epaint::Vertex| q.color.to_array()[k] as f32;
                        tc * (col(a) * u + col(b) * v + col(c) * s) / 255.0
                    });
                    let o = &mut out.px[(y * w + x) * 4..][..4];
                    for k in 0..3 {
                        o[k] = (src[k] + o[k] as f32 * (1.0 - src[3] / 255.0)).clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::Order;
    use super::*;
    use eframe::egui::{Event, Key, Modifiers, PointerButton, pos2, vec2};

    struct Hand {
        ctx: egui::Context,
        app: App,
        begin: Instant,
    }
    impl Hand {
        fn frame(&mut self, events: Vec<Event>) {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Default::default(), vec2(1280.0, 800.0))),
                time: Some(self.begin.elapsed().as_secs_f64()),
                events,
                ..Default::default()
            };
            let app = &mut self.app;
            self.ctx.run_ui(input, |ui| app.frame(ui)).textures_delta.clear();
        }
        fn settle(&mut self) {
            let t = Instant::now();
            let mut calm = 0;
            while calm < 4 {
                self.frame(vec![]);
                calm = if self.app.busy() || self.app.loading.is_some() { 0 } else { calm + 1 };
                assert!(t.elapsed() < Duration::from_secs(40), "page {:?} keeps loading", self.app.page);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        fn click(&mut self, x: f32, y: f32) {
            let button = |pressed| Event::PointerButton { pos: pos2(x, y), button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            self.frame(vec![Event::PointerMoved(pos2(x, y))]);
            self.frame(vec![button(true)]);
            self.frame(vec![button(false)]);
            self.settle();
        }
        // Where a text is painted, and the addresses the program asked to open.
        fn look(&mut self, text: &str, events: Vec<Event>) -> (Vec<egui::Pos2>, Vec<String>) {
            fn find(s: &egui::Shape, text: &str, at: &mut Vec<egui::Pos2>) {
                match s {
                    egui::Shape::Vec(v) => v.iter().for_each(|s| find(s, text, at)),
                    egui::Shape::Text(t) if t.galley.text() == text => at.push(t.visual_bounding_rect().center()),
                    _ => {}
                }
            }
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Default::default(), vec2(1280.0, 800.0))),
                time: Some(self.begin.elapsed().as_secs_f64()),
                events,
                ..Default::default()
            };
            let app = &mut self.app;
            let mut out = self.ctx.run_ui(input, |ui| app.frame(ui));
            out.textures_delta.clear();
            let mut at = vec![];
            out.shapes.iter().for_each(|s| find(&s.shape, text, &mut at));
            let urls = out.platform_output.commands.into_iter().filter_map(|c| match c {
                egui::OutputCommand::OpenUrl(u) => Some(u.url),
                _ => None,
            });
            (at, urls.collect())
        }
        fn press(&mut self, pos: egui::Pos2, button: PointerButton) -> Vec<String> {
            let e = |pressed| Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE };
            let urls = [Event::PointerMoved(pos), e(true), e(false)].into_iter().flat_map(|e| self.look("", vec![e]).1).collect::<Vec<_>>();
            self.settle();
            urls
        }
        /// The only place with this text.
        fn the(&mut self, text: &str) -> egui::Pos2 {
            let at = self.look(text, vec![]).0;
            assert_eq!(at.len(), 1, "{text}");
            at[0]
        }
        fn key(&mut self, key: Key, modifiers: Modifiers) {
            for pressed in [true, false] {
                self.frame(vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }]);
            }
            self.settle();
        }
    }

    /// Particles move on a model that stands still, and can be switched off.
    #[test]
    #[ignore]
    fn particles() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        // A chimney with smoke.
        h.app.go(Page::parse("objects").unwrap(), Some(9683));
        h.settle();
        let cache = h.app.cache.clone().unwrap();
        let picture = |h: &mut Hand, on: bool| {
            h.app.settings.particles = on;
            std::thread::sleep(Duration::from_millis(80));
            h.settle();
            let d = h.app.detail.as_ref().unwrap();
            let (_, make) = d.viewer.save(&cache, d.page, d.id, &d.view, [0; 3], h.app.stage.backdrop.clone(), &h.app.settings, crate::gui::viewer::Save::Picture).unwrap();
            make(&Default::default()).unwrap()
        };
        let (a, b) = (picture(&mut h, true), picture(&mut h, true));
        assert!(a != b, "smoke moves");
        let (c, d) = (picture(&mut h, false), picture(&mut h, false));
        assert!(c == d && c != a, "nothing moves without particles");
        // Drawing happens elsewhere: the window goes on at once, and new pictures keep coming.
        h.app.settings.particles = true;
        h.app.go(Page::Dress, None);
        h.app.dress.next = Some(crate::gui::dress::Next::Outfit("Necromancy".into()));
        h.settle();
        let (begin, mut slow, mut frames, mut keys) = (Instant::now(), Duration::ZERO, 0, std::collections::HashSet::new());
        while begin.elapsed() < Duration::from_secs(2) {
            let t = Instant::now();
            h.frame(vec![]);
            slow = slow.max(t.elapsed());
            frames += 1;
            keys.extend(h.app.dress.view.as_ref().unwrap().moment());
            std::thread::sleep(Duration::from_millis(16).saturating_sub(t.elapsed()));
        }
        // Every quality draws, also while it moves.
        for (q, name, _) in crate::gui::detail::Quality::ALL {
            h.app.settings.quality = q;
            let (begin, was) = (Instant::now(), h.app.dress.view.as_ref().unwrap().moment());
            while h.app.dress.view.as_ref().unwrap().moment() == was {
                h.frame(vec![]);
                assert!(begin.elapsed() < Duration::from_secs(5), "{name} draws nothing");
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        println!("{frames} frames, slowest {slow:?}, {} pictures in 2 seconds", keys.len());
        assert!(keys.len() > 10);
    }
    /// The whole window on a graphics card: as smooth as the screen in the best quality.
    #[test]
    #[ignore]
    #[cfg(target_os = "linux")]
    fn on_the_card() {
        use eframe::{egui_glow, glow::{self, HasContext}};
        let size = [1280u32, 800];
        let (gl, _keep) = crate::gpu::offscreen::context(size.map(|v| v as i32)).expect("a graphics card");
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, quality: crate::gui::detail::Quality::Best, ..Default::default() };
        let mut app = App::new(&ctx, s, false);
        app.card = crate::gpu::Gpu::new(&gl).map(std::sync::Arc::new);
        assert!(app.card.is_some());
        let mut painter = egui_glow::Painter::new(gl.clone(), "", None, false).unwrap();
        let begin = Instant::now();
        let mut frame = |app: &mut App| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Default::default(), vec2(1280.0, 800.0))), time: Some(begin.elapsed().as_secs_f64()), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.frame(ui));
            let shapes = ctx.tessellate(out.shapes, out.pixels_per_point);
            painter.clear(size, [0.0, 0.0, 0.0, 1.0]);
            painter.paint_and_update_textures(size, out.pixels_per_point, &shapes, &mut out.textures_delta);
            unsafe { gl.finish() };
        };
        let settle = |app: &mut App, frame: &mut dyn FnMut(&mut App)| {
            let (t, mut calm) = (Instant::now(), 0);
            while calm < 6 {
                frame(app);
                calm = if app.busy() || app.loading.is_some() { 0 } else { calm + 1 };
                assert!(t.elapsed() < Duration::from_secs(40));
                std::thread::sleep(Duration::from_millis(3));
            }
        };
        settle(&mut app, &mut frame);
        app.go(Page::Dress, None);
        for name in ["Magic: dual wield", "Necromancy"] {
            app.dress.next = Some(crate::gui::dress::Next::Outfit(name.into()));
            settle(&mut app, &mut frame);
            let (t, mut n, mut keys, mut slow) = (Instant::now(), 0, std::collections::HashSet::new(), Duration::ZERO);
            while t.elapsed() < Duration::from_secs(2) {
                let one = Instant::now();
                frame(&mut app);
                slow = slow.max(one.elapsed());
                n += 1;
                keys.extend(app.dress.view.as_ref().unwrap().moment());
                std::thread::sleep(Duration::from_millis(8).saturating_sub(one.elapsed()));
            }
            println!("{name}: {n} frames, {} pictures in 2 seconds, slowest frame {slow:?}", keys.len());
            assert!(app.card.as_ref().unwrap().works());
            assert!(keys.len() > 60);
        }
        // Over the ground at the pace of the feet, and past the camera.
        let shot = |name: &str| {
            let mut shot = Img::new(1280, 800);
            unsafe { gl.read_pixels(0, 0, 1280, 800, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut shot.px))) };
            shot.px = shot.px.chunks_exact(1280 * 4).rev().flatten().copied().collect();
            if let Some(to) = std::env::var_os("RSCT_SHOT") {
                std::fs::write(std::path::Path::new(&to).with_file_name(name), shot.png().unwrap()).unwrap();
            }
        };
        // Lava Trail does not change the way, and stays behind.
        app.dress.next = Some(crate::gui::dress::Next::Item(63447));
        settle(&mut app, &mut frame);
        for (t, to) in [("across", crate::travel::Travel::Across), ("past", crate::travel::Travel::Past)] {
            app.settings.travel = to;
            app.settings.around.grid = true;
            settle(&mut app, &mut frame);
            let mut seen = vec![];
            let begin = Instant::now();
            while begin.elapsed() < Duration::from_secs(3) {
                frame(&mut app);
                let c = app.dress.view.as_ref().unwrap().cam;
                if seen.len() % 40 == 39 && seen.len() < 200 {
                    shot(&format!("{t}-{}.png", seen.len() / 40));
                }
                seen.push((c.ground, c.aim));
                std::thread::sleep(Duration::from_millis(8));
            }
            assert!(seen.windows(2).filter(|w| w[0].0 != w[1].0).count() > seen.len() / 2, "{t} moves");
            assert_eq!(seen.iter().any(|c| c.1 != [0.0; 2]), t == "past");
            println!("{t}: {:?} per second", app.dress.viewer.pace_now());
            let v = app.dress.viewer.pace_now();
            assert!(v[0] == 0.0 && v[1] < -800.0 && app.dress.view.as_ref().unwrap().drift == v, "{v:?}");
        }
        app.settings.travel = Default::default();
        // A file being saved shows how far it is.
        let p = std::sync::Arc::new(crate::export::Progress::default());
        (p.done.store(90, std::sync::atomic::Ordering::Relaxed), p.total.store(216, std::sync::atomic::Ordering::Relaxed));
        let since = std::sync::Arc::new(std::sync::OnceLock::new());
        since.set(Instant::now() - Duration::from_secs(5)).unwrap();
        app.saving = Some(crate::gui::Saving { name: "Necromancy.gif".into(), progress: p, since });
        frame(&mut app);
        frame(&mut app);
        let mut shot = Img::new(1280, 800);
        unsafe { gl.read_pixels(0, 0, 1280, 800, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut shot.px))) };
        let rows: Vec<u8> = shot.px.chunks_exact(1280 * 4).rev().flatten().copied().collect();
        if let Some(to) = std::env::var_os("RSCT_SHOT") {
            std::fs::write(to, Img { px: rows, ..shot }.png().unwrap()).unwrap();
        }
        // Without the card it goes on with the processor.
        app.settings.card = false;
        settle(&mut app, &mut frame);
        assert!(app.dress.view.as_ref().unwrap().moment().is_some());
    }
    /// From the map into the world: walks, looks, and opens what is there.
    #[test]
    #[ignore]
    #[cfg(target_os = "linux")]
    fn street_view() {
        in_street("walk");
    }
    #[test]
    #[ignore]
    #[cfg(target_os = "linux")]
    fn street_locks_and_full_screen() {
        in_street("lock");
    }
    /// From the map into the world and back without a jump.
    #[test]
    #[ignore]
    #[cfg(target_os = "linux")]
    fn street_flight() {
        in_street("fly");
    }
    /// Nothing of the world stays behind once it was left for a while.
    #[test]
    #[ignore]
    #[cfg(target_os = "linux")]
    fn street_leaves_nothing() {
        in_street("often");
    }
    #[cfg(target_os = "linux")]
    fn in_street(what: &str) {
        use eframe::{egui_glow, glow::{self, HasContext}};
        let size = [1280u32, 800];
        let (gl, _keep) = crate::gpu::offscreen::context(size.map(|v| v as i32)).expect("a graphics card");
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let mut app = App::new(&ctx, s, false);
        app.card = crate::gpu::Gpu::new(&gl).map(std::sync::Arc::new);
        let mut painter = egui_glow::Painter::new(gl.clone(), "", None, false).unwrap();
        let begin = Instant::now();
        let mut slow = Duration::ZERO;
        let mut frame = |app: &mut App, events: Vec<Event>| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Default::default(), vec2(1280.0, 800.0))), time: Some(begin.elapsed().as_secs_f64()), events, ..Default::default() };
            let one = Instant::now();
            let mut out = ctx.run_ui(input, |ui| app.frame(ui));
            let shapes = ctx.tessellate(out.shapes, out.pixels_per_point);
            painter.clear(size, [0.0, 0.0, 0.0, 1.0]);
            painter.paint_and_update_textures(size, out.pixels_per_point, &shapes, &mut out.textures_delta);
            unsafe { gl.finish() };
            slow = slow.max(one.elapsed());
        };
        type Frame<'a> = &'a mut dyn FnMut(&mut App, Vec<Event>);
        let settle = |app: &mut App, frame: Frame| {
            let (t, mut calm) = (Instant::now(), 0);
            while calm < 8 {
                frame(app, vec![]);
                let card = app.map.street.as_ref().is_some_and(|s| s.card.unfinished());
                calm = if app.busy() || app.loading.is_some() || card { 0 } else { calm + 1 };
                assert!(t.elapsed() < Duration::from_secs(60));
                std::thread::sleep(Duration::from_millis(4));
            }
        };
        let button = |x: f32, y: f32, button, pressed| Event::PointerButton { pos: pos2(x, y), button, pressed, modifiers: Modifiers::NONE };
        let click = |app: &mut App, frame: Frame, x: f32, y: f32, b| {
            frame(app, vec![Event::PointerMoved(pos2(x, y))]);
            frame(app, vec![button(x, y, b, true)]);
            frame(app, vec![button(x, y, b, false)]);
        };
        let shot = |name: &str| {
            let mut shot = Img::new(1280, 800);
            unsafe { gl.read_pixels(0, 0, 1280, 800, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut shot.px))) };
            shot.px = shot.px.chunks_exact(1280 * 4).rev().flatten().copied().collect();
            if let Some(to) = std::env::var_os("RSCT_SHOT") {
                std::fs::write(std::path::Path::new(&to).with_file_name(name), shot.png().unwrap()).unwrap();
            }
        };
        use crate::gui::pad::Now;
        use gilrs::Button;
        let push = |app: &mut App, frame: Frame, b: Button| {
            app.pad.feed(Now { pressed: vec![b], sony: true, ..Default::default() });
            frame(app, vec![]);
        };
        let hold = |app: &mut App, frame: Frame, now: Now| {
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(1) {
                app.pad.feed(Now { sony: true, ..now.clone() });
                frame(app, vec![]);
                std::thread::sleep(Duration::from_millis(2));
            }
            app.pad.feed(Now { sony: true, ..Default::default() });
            frame(app, vec![]);
        };
        app.go(Page::Map, Some(crate::gui::map::pack(3222, 3218, 0)));
        settle(&mut app, &mut frame);
        if what == "often" {
            app.settings.street.glide = false;
            app.map.glide = false;
            let memory = || std::fs::read_to_string("/proc/self/status").unwrap().lines().find_map(|l| l.strip_prefix("VmRSS:")?.trim().trim_end_matches(" kB").parse::<usize>().ok()).unwrap() / 1024;
            let count = || {
                let name = |n| std::num::NonZeroU32::new(n).unwrap();
                (1..60_000).map(name).fold([0usize; 2], |a, n| unsafe { [a[0] + gl.is_texture(glow::NativeTexture(n)) as usize, a[1] + gl.is_buffer(glow::NativeBuffer(n)) as usize] })
            };
            let mut seen = vec![(count(), memory())];
            for to in [(3213, 3424), (2965, 3380), (3213, 3424), (2965, 3380)] {
                app.map.stand(to.0, to.1);
                settle(&mut app, &mut frame);
                let there = (count(), memory());
                app.map.leave();
                frame(&mut app, vec![]);
                // As if a minute had passed.
                app.map.rest.as_mut().unwrap().1 = -100.0;
                let t = Instant::now();
                while t.elapsed() < Duration::from_secs(3) {
                    frame(&mut app, vec![]);
                    std::thread::sleep(Duration::from_millis(8));
                }
                assert!(app.map.rest.is_none());
                seen.push((count(), memory()));
                println!("textures, buffers and MB: there {there:?}, left {:?}", seen.last().unwrap());
                assert!(there.0[1] > seen[0].0[1] + 500, "nothing was there");
            }
            println!("before {:?}", seen[0]);
            let (first, last) = (&seen[1], &seen[4]);
            assert!((0..2).all(|i| last.0[i] <= first.0[i] + 60 && last.0[i] <= seen[0].0[i] + 200), "things stay on the card");
            assert!(last.1 < first.1 + 150 && last.1 < seen[0].1 + 900, "memory stays taken");
            return;
        }
        if what == "fly" {
            let at = |app: &App| app.map.flight.as_ref().map(|f| f.at);
            // Frames of a flight, and pictures when it passes these places.
            let watch = |app: &mut App, frame: Frame, name: &str, marks: &[f32]| {
                let (t, mut last, mut n, mut i, mut most) = (Instant::now(), at(app).unwrap(), 0, 0, 0.0f32);
                while let Some(now) = at(app) {
                    if marks.get(i).is_some_and(|m| (now - m) * (marks[marks.len() - 1] - marks[0]).signum() >= 0.0) {
                        shot(&format!("{name}-{i}.png"));
                        i += 1;
                    }
                    most = most.max((now - last).abs());
                    (last, n) = (now, n + 1);
                    frame(app, vec![]);
                    std::thread::sleep(Duration::from_millis(3));
                    assert!(t.elapsed() < Duration::from_secs(30), "stuck at {now}");
                }
                println!("{name}: {n} frames in {:?}, longest step {most}, {i} pictures", t.elapsed());
                assert!(i == marks.len() && most < 0.2);
            };
            let down = [0.0, 0.6, 0.99, 1.04, 1.12, 1.18, 1.3, 1.5, 1.7, 1.9];
            let up = [1.9, 1.7, 1.5, 1.3, 1.18, 1.12, 1.04, 0.9, 0.5];
            let zoom = app.map.zoom;
            // Chosen with the mouse, somewhat away from the middle.
            app.map.drop = true;
            click(&mut app, &mut frame, 700.0, 300.0, PointerButton::Primary);
            frame(&mut app, vec![Event::PointerGone]);
            let to = app.map.mid;
            watch(&mut app, &mut frame, "down", &down);
            assert!(app.map.street.is_some() && (app.map.mid[0] - to[0]).hypot(app.map.mid[1] - to[1]) < 9.0);
            shot("down-10.png");
            settle(&mut app, &mut frame);
            shot("down-11.png");
            // Back up while looking somewhere else.
            let s = app.map.street.as_mut().unwrap();
            (s.yaw, s.pitch) = (2.2, -0.1);
            settle(&mut app, &mut frame);
            shot("up-9.png");
            let place = app.map.mid;
            app.map.leave();
            watch(&mut app, &mut frame, "up", &up);
            assert!(app.map.street.is_none() && app.map.zoom == zoom && (app.map.mid[0] - place[0]).hypot(app.map.mid[1] - place[1]) < 0.1, "{place:?} {:?}", app.map.mid);
            settle(&mut app, &mut frame);
            shot("up-10.png");
            // The same place again is still there, another one is built below the resting mouse.
            app.map.stand(to[0] as u32, to[1] as u32);
            assert!(!app.map.street.as_ref().unwrap().blocks.is_empty());
            watch(&mut app, &mut frame, "again", &[0.0, 1.05, 1.12, 1.3]);
            app.map.leave();
            settle(&mut app, &mut frame);
            app.map.look_for_test((2964, 3380, 0));
            app.map.drop = true;
            settle(&mut app, &mut frame);
            frame(&mut app, vec![Event::PointerMoved(pos2(600.0, 400.0))]);
            let t = Instant::now();
            while t.elapsed() < Duration::from_millis(2000) {
                frame(&mut app, vec![]);
                std::thread::sleep(Duration::from_millis(3));
            }
            assert!(!app.map.rest.as_ref().unwrap().0.blocks.is_empty());
            click(&mut app, &mut frame, 600.0, 400.0, PointerButton::Primary);
            watch(&mut app, &mut frame, "warm", &[0.0, 1.02, 1.05, 1.08, 1.12, 1.16, 1.2, 1.3, 1.5, 1.7]);
            settle(&mut app, &mut frame);
            app.map.leave();
            settle(&mut app, &mut frame);
            // Turned around on the way, both ways.
            app.map.stand(3213, 3424);
            while at(&app).unwrap() < 1.4 {
                frame(&mut app, vec![]);
            }
            app.map.leave();
            while at(&app).unwrap() > 1.1 {
                frame(&mut app, vec![]);
            }
            app.map.leave();
            settle(&mut app, &mut frame);
            assert!(app.map.street.is_some());
            // A click skips the rest, also before the world is there.
            app.map.leave();
            let t = Instant::now();
            while t.elapsed() < Duration::from_millis(600) {
                frame(&mut app, vec![]);
            }
            assert!(app.map.flight.is_some());
            click(&mut app, &mut frame, 600.0, 400.0, PointerButton::Primary);
            assert!(app.map.flight.is_none() && app.map.street.is_none());
            // On the whole screen, and below ground.
            app.fill_screen(true);
            app.map.stand(3213, 3424);
            watch(&mut app, &mut frame, "full-down", &[0.0, 1.05, 1.12, 1.3, 1.6]);
            settle(&mut app, &mut frame);
            app.fill_screen(false);
            app.map.leave();
            settle(&mut app, &mut frame);
            app.map.look_for_test((3209, 9620, 0));
            settle(&mut app, &mut frame);
            app.map.stand(3209, 9620);
            watch(&mut app, &mut frame, "cave", &[0.0, 1.05, 1.12, 1.3, 1.6]);
            settle(&mut app, &mut frame);
            shot("cave-5.png");
            app.map.leave();
            settle(&mut app, &mut frame);
            // Without it at once.
            app.settings.street.glide = false;
            frame(&mut app, vec![]);
            app.map.stand(3213, 3424);
            assert!(app.map.flight.is_none());
            settle(&mut app, &mut frame);
            app.map.leave();
            assert!(app.map.street.is_none());
            println!("slowest frame {slow:?}");
            return;
        }
        if what == "lock" {
            app.map.stand(3213, 3424);
            settle(&mut app, &mut frame);
            // Locked on to somebody, with the keyboard and the mouse.
            use crate::world::What;
            let tap = |app: &mut App, frame: Frame, key: Key| {
                for pressed in [true, false] {
                    frame(app, vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE }]);
                }
            };
            let stay = |app: &mut App, frame: Frame, key: Option<Key>| {
                let press = |pressed| key.map(|key| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE }).into_iter().collect::<Vec<_>>();
                frame(app, press(true));
                let t = Instant::now();
                while t.elapsed() < Duration::from_millis(1500) {
                    frame(app, vec![]);
                    std::thread::sleep(Duration::from_millis(2));
                }
                frame(app, press(false));
            };
            app.map.look_for_test((3213, 3424, 0));
            settle(&mut app, &mut frame);
            let c = pos2(570.0, 420.0);
            frame(&mut app, vec![Event::PointerMoved(c)]);
            // Turned until somebody is close to the middle.
            for i in 0..90 {
                let s = app.map.street.as_mut().unwrap();
                (s.yaw, s.pitch) = (i as f32 * 0.07, -0.05);
                tap(&mut app, &mut frame, Key::T);
                let s = app.map.street.as_mut().unwrap();
                if matches!(s.lock, Some(crate::gui::street::Lock { what: What::Person(_), .. })) {
                    break;
                }
                s.lock = None;
            }
            let lock = app.map.street.as_ref().unwrap().lock.clone().expect("somebody to look at");
            assert!(matches!(lock.what, What::Person(_)) && !lock.name.is_empty());
            println!("locked on to {lock:?}");
            // How far the eyes are from looking at it, and how far away it is.
            let off = |app: &App, lock: &crate::gui::street::Lock| {
                let s = app.map.street.as_ref().unwrap();
                let v: [f32; 3] = std::array::from_fn(|i| lock.at()[i] - s.eye()[i]);
                let ahead = crate::gpu::street::Look::axes(s.yaw, s.pitch)[0];
                let l = v.iter().map(|v| v * v).sum::<f32>().sqrt();
                ((0..3).map(|i| v[i] * ahead[i]).sum::<f32>() / l, v[0].hypot(v[2]))
            };
            stay(&mut app, &mut frame, None);
            shot("lock-1.png");
            let (near, far) = off(&app, &lock);
            assert!(near > 0.9999, "{near}");
            // Around it at the same distance, then up to it but not through it.
            let from = app.map.street.as_ref().unwrap().feet;
            stay(&mut app, &mut frame, Some(Key::D));
            let (near, now) = off(&app, &lock);
            let to = app.map.street.as_ref().unwrap().feet;
            assert!((from[0] - to[0]).hypot(from[2] - to[2]) > 500.0 && (now - far).abs() < 40.0 && near > 0.99, "{near} {far} {now}");
            for _ in 0..12 {
                stay(&mut app, &mut frame, Some(Key::W));
                if off(&app, &lock).1 < 520.0 {
                    break;
                }
            }
            stay(&mut app, &mut frame, Some(Key::W));
            let (_, now) = off(&app, &lock);
            assert!(now > 300.0 && now < 520.0, "{now}");
            stay(&mut app, &mut frame, Some(Key::S));
            // Dragging goes around as well.
            let yaw = app.map.street.as_ref().unwrap().yaw;
            frame(&mut app, vec![button(c.x, c.y, PointerButton::Primary, true)]);
            for i in 0..20 {
                frame(&mut app, vec![Event::PointerMoved(pos2(c.x + i as f32 * 10.0, c.y))]);
            }
            frame(&mut app, vec![button(c.x + 190.0, c.y, PointerButton::Primary, false)]);
            stay(&mut app, &mut frame, None);
            assert!(off(&app, &lock).0 > 0.9999 && (app.map.street.as_ref().unwrap().yaw - yaw).abs() > 0.2);
            shot("lock-2.png");
            // The same in the air, then without the HUD on the whole screen.
            app.settings.street.fly = true;
            let up = app.map.street.as_ref().unwrap().feet[1];
            stay(&mut app, &mut frame, Some(Key::E));
            stay(&mut app, &mut frame, None);
            assert!(app.map.street.as_ref().unwrap().feet[1] > up + 1500.0 && off(&app, &lock).0 > 0.9999);
            shot("lock-3.png");
            app.settings.street.fly = false;
            tap(&mut app, &mut frame, Key::F11);
            stay(&mut app, &mut frame, None);
            assert!(app.full.is_some() && app.map.size == vec2(1280.0, 800.0), "{:?}", app.map.size);
            shot("full-1.png");
            tap(&mut app, &mut frame, Key::H);
            assert!(!app.settings.street.hud);
            app.message = None;
            stay(&mut app, &mut frame, None);
            shot("full-2.png");
            tap(&mut app, &mut frame, Key::H);
            // Leaves the full screen first, and then what it is locked on to.
            tap(&mut app, &mut frame, Key::Escape);
            assert!(app.full.is_none() && app.map.street.as_ref().unwrap().lock.is_some());
            frame(&mut app, vec![]);
            assert!(app.map.size.x < 1000.0);
            tap(&mut app, &mut frame, Key::Escape);
            assert!(app.map.street.as_ref().unwrap().lock.is_none());
            // With a controller: on, around, off.
            let s = app.map.street.as_mut().unwrap();
            s.lock = Some(lock.clone());
            hold(&mut app, &mut frame, Now { left: [1.0, 0.0], ..Default::default() });
            assert!(off(&app, &lock).0 > 0.99);
            settle(&mut app, &mut frame);
            shot("lock-pad.png");
            // Its animations: open, down, play, and none of that does what these buttons do elsewhere.
            let state = |app: &App| app.map.street.as_ref().unwrap().play.as_ref().map(|p| p.state());
            push(&mut app, &mut frame, Button::LeftThumb);
            let t = Instant::now();
            while state(&app).is_some_and(|s| s.3) {
                assert!(t.elapsed() < Duration::from_secs(40), "keeps loading");
                frame(&mut app, vec![]);
                std::thread::sleep(Duration::from_millis(5));
            }
            let (own, all, now, _) = state(&app).expect("a menu");
            println!("{own} animations of its own, {all} in all after {:?}", t.elapsed());
            assert!(own > 0 && all > own && now.is_none() && app.map.street.as_ref().unwrap().asks());
            let (level, page) = (app.map.level, app.page);
            for _ in 0..4 {
                push(&mut app, &mut frame, Button::DPadDown);
            }
            push(&mut app, &mut frame, Button::South);
            stay(&mut app, &mut frame, None);
            let playing = state(&app).unwrap().2.expect("it plays");
            shot("act-1.png");
            stay(&mut app, &mut frame, None);
            shot("act-2.png");
            assert!(app.map.level == level && app.page == page && app.map.flight.is_none());
            push(&mut app, &mut frame, Button::RightTrigger);
            push(&mut app, &mut frame, Button::East);
            assert!(!app.map.street.as_ref().unwrap().asks() && app.map.flight.is_none() && state(&app).unwrap().2 == Some(playing));
            stay(&mut app, &mut frame, None);
            shot("act-3.png");
            // As usual again.
            push(&mut app, &mut frame, Button::LeftThumb);
            for _ in 0..4 {
                push(&mut app, &mut frame, Button::LeftTrigger);
            }
            push(&mut app, &mut frame, Button::South);
            assert!(state(&app).unwrap().2.is_none());
            tap(&mut app, &mut frame, Key::Escape);
            assert!(!app.map.street.as_ref().unwrap().asks() && app.map.street.as_ref().unwrap().lock.is_some());
            // The name of the place, and the same sky everywhere.
            let sky = crate::backdrop::skies(app.cache.as_ref().unwrap()).unwrap().into_iter().find(|s| s.name.to_lowercase().contains("night")).expect("a sky at night");
            println!("sky {}", sky.name);
            app.settings.street.sky = Some(sky.model);
            app.map.street.as_mut().unwrap().title_for_test();
            stay(&mut app, &mut frame, None);
            stay(&mut app, &mut frame, None);
            shot("title.png");
            app.settings.street.sky = None;
            settle(&mut app, &mut frame);
            // The right stick comes closer, and letting go brings the view back.
            let wide = |app: &App| app.map.street.as_ref().unwrap().wide;
            let before = wide(&app);
            hold(&mut app, &mut frame, Now { right: [0.0, 1.0], ..Default::default() });
            println!("zoom {before} to {}", wide(&app));
            // Sideways it does nothing.
            let old = app.map.street.as_ref().map(|s| (s.feet, s.yaw, s.wide)).unwrap();
            hold(&mut app, &mut frame, Now { right: [1.0, 0.0], ..Default::default() });
            let new = app.map.street.as_ref().map(|s| (s.feet, s.yaw, s.wide)).unwrap();
            assert!((new.1 - old.1).abs() < 0.001 && new.0 == old.0 && new.2 == old.2, "{old:?} {new:?}");
            assert!(wide(&app) < before * 0.3 && off(&app, &lock).0 > 0.9999);
            settle(&mut app, &mut frame);
            shot("lock-zoom.png");
            hold(&mut app, &mut frame, Now { right: [0.0, -0.5], ..Default::default() });
            assert!(wide(&app) > before * 0.3 && wide(&app) < before * 0.7);
            push(&mut app, &mut frame, Button::RightThumb);
            assert!(app.map.street.as_ref().unwrap().lock.is_none());
            stay(&mut app, &mut frame, None);
            assert_eq!(wide(&app), before);
            push(&mut app, &mut frame, Button::RightThumb);
            assert!(app.map.street.as_ref().unwrap().lock.is_some());
            push(&mut app, &mut frame, Button::Start);
            push(&mut app, &mut frame, Button::Select);
            assert!(app.full.is_some() && !app.settings.street.hud);
            push(&mut app, &mut frame, Button::Select);
            // The map on the whole screen, with what stands on a clicked tile.
            push(&mut app, &mut frame, Button::North);
            settle(&mut app, &mut frame);
            shot("full-map.png");
            assert!(app.map.size == vec2(1280.0, 800.0));
            std::thread::sleep(Duration::from_millis(600));
            push(&mut app, &mut frame, Button::South);
            settle(&mut app, &mut frame);
            assert!(app.map.picked.is_some() && app.map.size.x < 1100.0);
            shot("full-tile.png");
            // Another page brings everything back.
            app.go(Page::Settings, None);
            frame(&mut app, vec![]);
            assert!(app.page != Page::Map && app.full.is_none());
            app.go(Page::Map, None);
            settle(&mut app, &mut frame);
            // The menu with what is shown.
            shot("map-bar.png");
            app.map.stand(3213, 3424);
            settle(&mut app, &mut frame);
            shot("street-bar.png");
            // The second button of the second row.
            click(&mut app, &mut frame, 273.0, 59.0, PointerButton::Primary);
            (0..20).for_each(|_| frame(&mut app, vec![]));
            shot("view-menu.png");
            tap(&mut app, &mut frame, Key::Escape);
            // Nothing moves until it is wanted.
            let seen = || {
                let mut px = vec![0u8; 1280 * 800 * 4];
                unsafe { gl.read_pixels(0, 0, 1280, 800, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px))) };
                px
            };
            let moved = |a: &[u8], b: &[u8]| a.chunks_exact(4).zip(b.chunks_exact(4)).filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 24)).count();
            app.pad.on = false;
            app.settings.street.hud = false;
            // In front of the stalls, as water moves without that.
            app.map.look_for_test((3214, 3434, 0));
            settle(&mut app, &mut frame);
            app.map.street.as_mut().unwrap().yaw = 0.8;
            for idle in [false, true] {
                app.settings.street.idle = idle;
                settle(&mut app, &mut frame);
                app.message = None;
                frame(&mut app, vec![]);
                let first = seen();
                stay(&mut app, &mut frame, None);
                let n = moved(&first, &seen());
                println!("idle {idle}: {n} points changed");
                assert!(if idle { n > 150 } else { n < 20 });
            }
            shot("idle.png");
            // Shadows farther away.
            app.settings.street.idle = false;
            app.settings.street.fly = true;
            let s = app.map.street.as_mut().unwrap();
            s.feet[1] += 7000.0;
            s.pitch = -0.4;
            settle(&mut app, &mut frame);
            let first = seen();
            app.settings.street.shade = 100;
            settle(&mut app, &mut frame);
            let n = moved(&first, &seen());
            println!("shadows: {n} points changed");
            shot("shade.png");
            assert!(n > 500 && app.map.street.as_ref().unwrap().card.works());
            return;
        }
        // The next click on the map is where to stand.
        app.map.drop = true;
        frame(&mut app, vec![Event::PointerMoved(pos2(600.0, 400.0))]);
        frame(&mut app, vec![]);
        shot("street-drop.png");
        click(&mut app, &mut frame, 600.0, 400.0, PointerButton::Primary);
        assert!(app.map.street.is_some() && !app.map.drop);
        let t = Instant::now();
        settle(&mut app, &mut frame);
        println!("the world stands after {:?}", t.elapsed());
        app.map.street.as_mut().unwrap().yaw = 0.0;
        app.map.look_for_test((3213, 3424, 0));
        settle(&mut app, &mut frame);
        shot("street-1.png");
        // The menu for the draw distance.
        click(&mut app, &mut frame, 830.0, 27.0, PointerButton::Primary);
        (0..20).for_each(|_| frame(&mut app, vec![]));
        shot("street-menu.png");
        let before = app.settings.street.distance;
        frame(&mut app, vec![Event::PointerMoved(pos2(850.0, 80.0))]);
        frame(&mut app, vec![button(850.0, 80.0, PointerButton::Primary, true)]);
        for i in 0..10 {
            frame(&mut app, vec![Event::PointerMoved(pos2(850.0 + i as f32 * 3.0, 80.0))]);
            assert_eq!(app.settings.street.distance, before, "nothing is loaded on the way");
        }
        frame(&mut app, vec![button(877.0, 80.0, PointerButton::Primary, false)]);
        frame(&mut app, vec![]);
        let now = app.settings.street.distance;
        assert!(now > before && now < 200, "{before} {now}");
        settle(&mut app, &mut frame);
        shot("street-far.png");
        app.settings.street.distance = before;
        frame(&mut app, vec![Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        settle(&mut app, &mut frame);
        let s = app.map.street.as_ref().unwrap();
        let (from, floor) = (s.feet, s.feet[1]);
        assert_eq!((from[0] / 512.0, from[2] / 512.0), (3213.5, 3424.5));
        // Forward for two seconds.
        let key = |pressed| Event::Key { key: Key::W, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
        frame(&mut app, vec![key(true)]);
        let (t, mut n) = (Instant::now(), 0);
        while t.elapsed() < Duration::from_secs(2) {
            frame(&mut app, vec![]);
            n += 1;
            std::thread::sleep(Duration::from_millis(2));
        }
        frame(&mut app, vec![key(false)]);
        settle(&mut app, &mut frame);
        let s = app.map.street.as_ref().unwrap();
        println!("{n} pictures in 2 seconds, from {from:?} to {:?}", s.feet);
        assert!(s.feet[2] - from[2] > 512.0 * 5.0 && (s.feet[0] - from[0]).abs() < 1.0 && (s.feet[1] - floor).abs() < 1500.0);
        assert!((app.map.mid[1] - s.feet[2] / 512.0).abs() < 0.01);
        assert!(n > 40);
        shot("street-2.png");
        // With real steps: slower, up and down, and calm again afterwards.
        app.settings.street.steps = true;
        let stood = app.map.street.as_ref().unwrap().feet;
        for (shift, tiles) in [(false, 10.0 / 6.0), (true, 20.0 / 6.0)] {
            let from = app.map.street.as_ref().unwrap().feet;
            let modifiers = Modifiers { shift, ..Modifiers::NONE };
            let key = |key, pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
            frame(&mut app, vec![Event::ModifiersChanged(modifiers), key(Key::S, true)]);
            let (t, mut high, mut turns, mut up) = (Instant::now(), vec![], 0, true);
            while t.elapsed() < Duration::from_secs(3) {
                frame(&mut app, vec![]);
                let s = app.map.street.as_ref().unwrap();
                high.push(s.eye()[1] - s.feet[1]);
                if let [.., a, b] = high[..] {
                    turns += (a != b && (b > a) != up) as u32;
                    up = if a == b { up } else { b > a };
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            frame(&mut app, vec![key(Key::S, false), Event::ModifiersChanged(Modifiers::NONE)]);
            let t = Instant::now();
            while t.elapsed() < Duration::from_millis(1200) {
                frame(&mut app, vec![]);
            }
            settle(&mut app, &mut frame);
            let s = app.map.street.as_ref().unwrap();
            let way = (s.feet[2] - from[2]).abs() / 512.0;
            let range = high.iter().fold(f32::MIN, |a, b| a.max(*b)) - high.iter().fold(f32::MAX, |a, b| a.min(*b));
            println!("steps, running {shift}: {way} tiles, eyes move by {range}, {turns} turns");
            assert!((way / tiles / 3.0 - 1.0).abs() < 0.15 && range > 20.0 && turns >= 8);
            assert!((s.eye()[1] - s.feet[1] - 860.0).abs() < 0.01 && s.eye()[0] == s.feet[0]);
        }
        app.settings.street.steps = false;
        app.map.street.as_mut().unwrap().feet = stood;
        settle(&mut app, &mut frame);
        // Turned with the mouse, then a click on the ground.
        frame(&mut app, vec![Event::PointerMoved(pos2(700.0, 300.0)), button(700.0, 300.0, PointerButton::Primary, true)]);
        for i in 0..20 {
            frame(&mut app, vec![Event::PointerMoved(pos2(700.0 - i as f32 * 12.0, 300.0 - i as f32 * 2.0))]);
        }
        frame(&mut app, vec![button(472.0, 262.0, PointerButton::Primary, false)]);
        let s = app.map.street.as_ref().unwrap();
        let (yaw, at) = (s.yaw, s.feet);
        assert!(yaw > 0.2 && yaw < 1.5, "{yaw}");
        click(&mut app, &mut frame, 560.0, 640.0, PointerButton::Primary);
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(2) {
            frame(&mut app, vec![]);
        }
        let s = app.map.street.as_ref().unwrap();
        let d = [s.feet[0] - at[0], s.feet[2] - at[2]];
        assert!(d[0].hypot(d[1]) > 300.0 && (d[0].atan2(d[1]) - yaw).abs() < 0.5, "{d:?} {yaw}");
        settle(&mut app, &mut frame);
        shot("street-3.png");
        // The small map in the corner leads to other places, and saving waits for the picture.
        click(&mut app, &mut frame, 330.0, 640.0, PointerButton::Primary);
        settle(&mut app, &mut frame);
        // Something there opens on its own page, and back leads here again.
        for x in 0..12 {
            click(&mut app, &mut frame, 450.0 + x as f32 * 40.0, 420.0, PointerButton::Secondary);
            if app.page != Page::Map {
                break;
            }
        }
        assert!(matches!(app.page, Page::Data(_)), "{:?}", app.page);
        settle(&mut app, &mut frame);
        let at = app.map.street.as_ref().unwrap().feet;
        frame(&mut app, vec![Event::Key { key: Key::ArrowLeft, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::ALT }]);
        frame(&mut app, vec![Event::Key { key: Key::ArrowLeft, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE }]);
        settle(&mut app, &mut frame);
        assert_eq!(app.page, Page::Map);
        assert_eq!(app.map.street.as_ref().unwrap().feet, at);
        // Below ground there is another sky.
        app.map.look_for_test((3209, 9620, 0));
        settle(&mut app, &mut frame);
        shot("street-4.png");
        let s = app.map.street.as_ref().unwrap();
        assert!(s.blocks.keys().all(|b| b.1 > 140), "{:?}", s.blocks.keys());
        // Inside of a rock: moved to where one can see something.
        app.map.look_for_test((3090, 3560, 0));
        settle(&mut app, &mut frame);
        shot("street-5.png");
        let f = app.map.street.as_ref().unwrap().feet;
        println!("from 3090, 3560 to {}, {}", f[0] / 512.0, f[2] / 512.0);
        assert!((f[0] / 512.0 - 3090.5).abs() <= 6.0 && (f[2] / 512.0 - 3560.5).abs() <= 6.0 && (f[0], f[2]) != (3090.5 * 512.0, 3560.5 * 512.0));
        // All of it once more with a controller, beginning in the world.
        app.map.look_for_test((3213, 3424, 0));
        settle(&mut app, &mut frame);
        app.map.street.as_mut().unwrap().yaw = 0.0;
        let from = app.map.street.as_ref().unwrap().feet;
        hold(&mut app, &mut frame, Now { left: [0.0, 1.0], ..Default::default() });
        let s = app.map.street.as_ref().unwrap();
        let walked = (s.feet[2] - from[2]) / 512.0;
        assert!(walked > 3.5 && walked < 6.5 && (s.feet[0] - from[0]).abs() < 1.0, "{walked}");
        hold(&mut app, &mut frame, Now { right: [0.5, 0.0], ..Default::default() });
        let yaw = app.map.street.as_ref().unwrap().yaw;
        assert!(yaw > 0.7 && yaw < 1.8, "{yaw}");
        settle(&mut app, &mut frame);
        shot("pad-street.png");
        // Flies up and lands again.
        push(&mut app, &mut frame, Button::West);
        let low = app.map.street.as_ref().unwrap().feet[1];
        hold(&mut app, &mut frame, Now { triggers: [0.0, 1.0], ..Default::default() });
        assert!(app.map.street.as_ref().unwrap().feet[1] > low + 1500.0);
        push(&mut app, &mut frame, Button::West);
        assert!(!app.settings.street.fly);
        // To the map, over it, closer, and back into the world.
        push(&mut app, &mut frame, Button::North);
        settle(&mut app, &mut frame);
        assert!(app.map.street.is_none());
        let (mid, zoom) = (app.map.mid, app.map.zoom);
        hold(&mut app, &mut frame, Now { left: [1.0, 0.0], ..Default::default() });
        assert!(app.map.mid[0] > mid[0] + 20.0 && app.map.mid[1] == mid[1]);
        hold(&mut app, &mut frame, Now { triggers: [0.0, 1.0], ..Default::default() });
        assert!(app.map.zoom > zoom * 1.5);
        push(&mut app, &mut frame, Button::DPadUp);
        assert_eq!(app.map.level, 1);
        push(&mut app, &mut frame, Button::DPadDown);
        push(&mut app, &mut frame, Button::DPadDown);
        assert_eq!(app.map.level, 0);
        // An entrance with several ways: the second one of them.
        let ring = { let map = app.map.map().unwrap(); let icon = |l: &&crate::map::Label| l.level == 0 && map.signs[&l.what].sprite.is_some(); map.labels.iter().filter(icon).find(|l| map.routes(l).len() > 12 && map.labels.iter().filter(icon).filter(|o| o.x.abs_diff(l.x) < 8 && o.y.abs_diff(l.y) < 8).count() == 1).map(|l| (l.x, l.y, map.routes(l))).unwrap() };
        app.map.look_for_test((ring.0 as u32, ring.1 as u32, 0));
        settle(&mut app, &mut frame);
        std::thread::sleep(Duration::from_millis(600));
        push(&mut app, &mut frame, Button::South);
        assert!(app.map.menu.is_some());
        frame(&mut app, vec![]);
        push(&mut app, &mut frame, Button::East);
        assert!(app.map.menu.is_none() && app.page == Page::Map);
        push(&mut app, &mut frame, Button::South);
        push(&mut app, &mut frame, Button::RightTrigger);
        push(&mut app, &mut frame, Button::DPadDown);
        assert_eq!(app.map.menu.as_ref().unwrap().at, Some(11));
        (0..20).for_each(|_| frame(&mut app, vec![]));
        shot("pad-menu.png");
        push(&mut app, &mut frame, Button::South);
        assert!(app.map.menu.is_none());
        settle(&mut app, &mut frame);
        let to = ring.2[11].to;
        assert_eq!(app.map.mid, [to.0 as f32 + 0.5, to.1 as f32 + 0.5]);
        // A tile, what stands there, and back.
        app.map.look_for_test((3222, 3218, 0));
        app.map.picked = None;
        settle(&mut app, &mut frame);
        std::thread::sleep(Duration::from_millis(600));
        push(&mut app, &mut frame, Button::South);
        assert!(app.map.picked.is_some());
        shot("pad-map.png");
        push(&mut app, &mut frame, Button::South);
        assert_eq!(app.page, Page::Data(crate::cache::Kind::Object));
        settle(&mut app, &mut frame);
        push(&mut app, &mut frame, Button::East);
        assert_eq!(app.page, Page::Map);
        push(&mut app, &mut frame, Button::North);
        assert!(app.map.street.is_some());
        settle(&mut app, &mut frame);
        println!("slowest frame {slow:?}");
        assert!(app.map.street.as_ref().unwrap().card.works());
    }
    #[test]
    fn saving_can_be_stopped() {
        let ctx = egui::Context::default();
        let app = App::new(&ctx, Settings { download: false, ..Default::default() }, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        let p = std::sync::Arc::new(crate::export::Progress::default());
        p.total.store(10, std::sync::atomic::Ordering::Relaxed);
        let since = std::sync::Arc::new(std::sync::OnceLock::new());
        since.set(Instant::now() - Duration::from_secs(1)).unwrap();
        h.app.saving = Some(crate::gui::Saving { name: "x.gif".into(), progress: p.clone(), since });
        for _ in 0..3 {
            h.frame(vec![]);
        }
        let button = |pressed| Event::PointerButton { pos: pos2(215.0, 779.0), button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        h.frame(vec![Event::PointerMoved(pos2(215.0, 779.0))]);
        h.frame(vec![button(true)]);
        h.frame(vec![button(false)]);
        assert!(p.cancel.load(std::sync::atomic::Ordering::Relaxed));
    }
    /// Walks through all pages of a real cache: RSCT_CACHE=folder cargo test -- --ignored
    #[test]
    #[ignore]
    fn click_through() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        assert!(h.app.cache.is_some());
        // Every entry of the menu can be reached with the mouse.
        let mut seen = std::collections::HashSet::new();
        for y in (75..786).step_by(14) {
            h.click(60.0, y as f32);
            let p = h.app.page;
            if !seen.insert(p) || !p.is_list() {
                continue;
            }
            h.click(250.0, 110.0);
            let first = h.app.selected().unwrap_or_else(|| panic!("nothing selected on {p:?}"));
            h.key(Key::ArrowDown, Modifiers::NONE);
            assert_ne!(h.app.selected(), Some(first), "arrow key on {p:?}");
            assert!(h.app.detail.as_ref().unwrap().data.is_some());
        }
        assert_eq!(seen.len(), 26, "{seen:?}");
        // Search, open a result, follow history back and forward.
        h.app.go(Page::parse("items").unwrap(), None);
        h.settle();
        h.key(Key::F, Modifiers::COMMAND);
        h.frame(vec![Event::Text("abyssal whip".into())]);
        h.settle();
        let l = &h.app.lists[&h.app.page];
        assert!(l.shown.len() > 3 && l.shown.len() < 200, "{} hits", l.shown.len());
        h.click(400.0, 105.0);
        assert_eq!(h.app.selected(), Some(4151));
        h.app.go(Page::Models, Some(5409));
        h.settle();
        h.key(Key::ArrowLeft, Modifiers::ALT);
        assert_eq!((h.app.page, h.app.selected()), (Page::parse("items").unwrap(), Some(4151)));
        h.key(Key::ArrowRight, Modifiers::ALT);
        assert_eq!((h.app.page, h.app.selected()), (Page::Models, Some(5409)));
        // Turning a model and zooming.
        let yaw = h.app.detail.as_ref().unwrap().view.cam.yaw;
        h.frame(vec![Event::PointerMoved(pos2(1000.0, 300.0))]);
        h.frame(vec![Event::PointerButton { pos: pos2(1000.0, 300.0), button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }]);
        h.frame(vec![Event::PointerMoved(pos2(1080.0, 330.0))]);
        h.frame(vec![Event::PointerMoved(pos2(1100.0, 330.0))]);
        h.frame(vec![Event::PointerButton { pos: pos2(1100.0, 330.0), button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }]);
        h.settle();
        assert_ne!(h.app.detail.as_ref().unwrap().view.cam.yaw, yaw);
        // A sound plays (silently), pauses with the space key and can be stopped.
        h.app.go(Page::Sounds, None);
        h.settle();
        h.app.play(Page::Sounds, 108, "test".into());
        h.settle();
        assert!(h.app.now.is_some() && h.app.player.playing());
        h.key(Key::Space, Modifiers::NONE);
        assert!(!h.app.player.playing());
    }

    /// Animations, other looks, the large view, and pasting a search.
    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn transmogs() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        h.app.go(Page::Transmogs, None);
        h.settle();
        let ids: Vec<u32> = match &h.app.lists[&Page::Transmogs].rows {
            Some(Ok(r)) => r.iter().map(|r| r.id).collect(),
            _ => panic!("no list"),
        };
        assert!(ids.len() >= 102, "{}", ids.len());
        for id in ids {
            h.app.go(Page::Transmogs, Some(id));
            h.settle();
            let d = h.app.detail.as_ref().unwrap();
            assert!(matches!(&d.data, Some(Ok(super::super::detail::Data { scene: Some(Ok(_)), .. }))), "{id} shows nothing");
            assert!(d.viewer.act.is_some() && d.viewer.playing, "{id} does not play");
        }
        // Another form and person, and every control below the view.
        let coins = 41906;
        h.app.go(Page::Transmogs, Some(coins));
        h.settle();
        let (ctx, c) = (h.ctx.clone(), h.app.cache.clone().unwrap());
        let old = h.app.detail.as_ref().unwrap().viewer.shown.clone().unwrap();
        h.app.detail.as_mut().unwrap().viewer.act.as_mut().unwrap().load(&ctx, &c, 9, 1);
        h.settle();
        let v = &h.app.detail.as_ref().unwrap().viewer;
        assert!(v.act.as_ref().unwrap().form == 9 && !std::sync::Arc::ptr_eq(&old.scene, &v.shown.as_ref().unwrap().scene));
        let mut forms = std::collections::HashSet::new();
        for (x, y) in (700..1270).step_by(45).flat_map(|x| (330..790).step_by(16).map(move |y| (x, y))) {
            h.click(x as f32, y as f32);
            h.app.save_task = None;
            if h.app.page != Page::Transmogs || h.app.selected() != Some(coins) {
                h.app.go(Page::Transmogs, Some(coins));
                h.settle();
            }
            forms.extend(h.app.detail.as_ref().unwrap().viewer.act.as_ref().map(|a| a.form));
        }
        assert!(forms.len() > 1, "the form buttons do something");
        // What the save menu makes.
        use super::super::viewer::Save;
        let d = h.app.detail.as_ref().unwrap();
        for (what, head) in [(Save::Glb(false), &b"glTF"[..]), (Save::Picture, b"\x89PNG"), (Save::Stl, b""), (Save::Gif, b"GIF89a")] {
            let (_, make) = d.viewer.save(&c, Page::Transmogs, coins, &d.view, [0; 3], h.app.stage.backdrop.clone(), &h.app.settings, what).unwrap();
            let f = make(&Default::default()).unwrap();
            assert!(f.len() > 200 && f.starts_with(head));
        }
    }
    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn floor_and_sky() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        let npcs = Page::parse("npcs").unwrap();
        h.app.go(npcs, Some(2745));
        h.settle();
        let picture = |h: &Hand| {
            use super::super::viewer::Save;
            let d = h.app.detail.as_ref().unwrap();
            let (_, make) = d.viewer.save(h.app.cache.as_ref().unwrap(), npcs, 2745, &d.view, [0; 3], h.app.stage.backdrop.clone(), &h.app.settings, Save::Picture).unwrap();
            let i = image::load_from_memory(&make(&Default::default()).unwrap()).unwrap().to_rgba8();
            (*i.get_pixel(3, 3), *i.get_pixel(800, 1590))
        };
        h.app.detail.as_mut().unwrap().viewer.playing = false;
        assert_eq!((picture(&h).0[3], picture(&h).1[3]), (0, 0), "nothing around it");
        h.app.settings.around = Around { floor: FloorKind::Plain, floor_colour: [200, 10, 10], sky: SkyKind::Plain, sky_colour: [10, 10, 200], grid: false };
        h.settle();
        assert_eq!((picture(&h).0.0, picture(&h).1.0), ([10, 10, 200, 255], [200, 10, 10, 255]));
        // The settings count, also the largest ones.
        use crate::export::{Behind, PictureKind, PictureLook};
        for (kind, head) in [(PictureKind::Png, &b"\x89PNG"[..]), (PictureKind::Webp, b"RIFF"), (PictureKind::Jpg, b"\xff\xd8")] {
            h.app.settings.picture = PictureLook { kind, size: 5000, shape: [16, 9], smooth: 4, behind: Behind::Shown, ..Default::default() };
            let (t, d) = (Instant::now(), h.app.detail.as_ref().unwrap());
            let (ext, make) = d.viewer.save(h.app.cache.as_ref().unwrap(), npcs, 2745, &d.view, [0; 3], h.app.stage.backdrop.clone(), &h.app.settings, super::super::viewer::Save::Picture).unwrap();
            let f = make(&Default::default()).unwrap();
            println!("{ext}: {} KB, {:?}", f.len() / 1000, t.elapsed());
            assert!(ext == kind.ext() && f.starts_with(head));
        }
        h.app.settings.picture = Default::default();
        // The grid goes on top of a floor, and works without one.
        let version = h.app.stage.version;
        h.app.settings.around.grid = true;
        h.settle();
        assert!(h.app.stage.version > version && h.app.stage.backdrop.grid && h.app.stage.backdrop.floor.is_some());
        h.app.settings.around.floor = FloorKind::None;
        h.settle();
        assert!(h.app.stage.backdrop.grid && h.app.stage.backdrop.floor.is_none());
        h.app.settings.around.floor = FloorKind::Ground(11191);
        h.app.settings.around.sky = SkyKind::Dome(99113);
        h.settle();
        let (sky, floor) = picture(&h);
        assert!(sky[3] == 255 && sky[2] > sky[0], "blue sky: {sky:?}");
        assert!(floor[3] == 255 && floor[1] > floor[2], "green grass: {floor:?}");
        // It stays for the next thing, and a missing one only gives a message.
        h.app.go(npcs, Some(1));
        h.settle();
        assert!(!h.app.stage.backdrop.is_empty());
        h.app.settings.around = Around { floor: FloorKind::Ground(999_999), sky: SkyKind::Dome(9_999_999), ..Default::default() };
        h.settle();
        h.app.settings.around = Default::default();
        h.settle();
        assert!(h.app.stage.backdrop.is_empty());
        // Settings written by an older version still load.
        let old: Settings = serde_json::from_str(r#"{"around": {"floor": "Grid"}}"#).unwrap();
        let app = App::new(&h.ctx, Settings { cache: h.app.settings.cache.clone(), ..old }, false);
        assert_eq!((app.settings.around.floor, app.settings.around.grid), (FloorKind::None, true));
        let old: Settings = serde_json::from_str(r#"{"light": true}"#).unwrap();
        assert!(old.light && old.around == Around::default());
    }
    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn dress_up() {
        use super::super::dress::Tab;
        use super::super::viewer::Save;
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        h.app.go(Page::Dress, None);
        h.settle();
        let w = h.app.dress.wardrobe.as_ref().unwrap().as_ref().unwrap().clone();
        for (name, items) in crate::outfit::CLASSIC {
            let p = w.presets.iter().find(|p| p.name == name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(p.items[0].len(), items.len(), "{name}");
        }
        assert!(w.presets.len() > 1000 && crate::outfit::GROUPS.iter().all(|g| w.presets.iter().any(|p| p.group == *g)));
        assert!(w.colours.iter().all(|c| c.len() >= 12) && w.kits.iter().flatten().filter(|k| k.is_empty()).count() == 1, "only women have no beard");
        // The second outfit of the list, then as a woman, then nothing.
        let bare = h.app.dress.viewer.shown.as_ref().unwrap().scene.model.triangles();
        h.click(300.0, 373.0);
        h.settle();
        assert_eq!((h.app.dress.last.as_str(), h.app.settings.look.worn.len()), ("Melee: dual wield", 9));
        assert_ne!(h.app.dress.viewer.shown.as_ref().unwrap().scene.model.triangles(), bare);
        h.click(502.0, 27.0);
        h.settle();
        assert!(h.app.settings.look.woman && h.app.dress.built.as_ref() == Some(&h.app.settings.look));
        // What is seen can be saved, also as a model.
        let cache = h.app.cache.clone().unwrap();
        for what in [Save::Glb(true), Save::Stl, Save::Picture] {
            let d = &h.app.dress;
            let (_, make) = d.viewer.save(&cache, Page::Dress, 0, d.view.as_ref().unwrap(), [0; 3], h.app.stage.backdrop.clone(), &h.app.settings, what).unwrap();
            assert!(make(&Default::default()).unwrap().len() > 10_000);
        }
        // Kept under a name.
        h.click(350.0, 249.0);
        h.frame(vec![Event::Text("My fighter".into())]);
        h.click(551.0, 249.0);
        assert_eq!(h.app.settings.outfits.len(), 1);
        h.click(724.0, 27.0);
        h.settle();
        assert!(h.app.settings.look.worn.is_empty());
        h.click(300.0, 331.0);
        h.settle();
        assert_eq!((h.app.dress.last.as_str(), h.app.settings.look.worn.len()), ("My fighter", 9));
        let text = serde_json::to_string(&h.app.settings).unwrap();
        assert!(serde_json::from_str::<Settings>(&text).unwrap() == h.app.settings);
        // A place opens the pieces for it; right-click takes off.
        h.click(217.0, 78.0);
        assert_eq!((h.app.dress.tab, h.app.dress.slot), (Tab::Pieces, Some(0)));
        h.settle();
        let was = h.app.settings.look.worn[&0];
        h.click(330.0, 300.0);
        h.settle();
        assert_ne!(h.app.settings.look.worn[&0], was);
        // From the page of an item, over what is worn. A two-handed sword takes the shield's place.
        h.app.try_on(11694);
        h.settle();
        let worn = &h.app.settings.look.worn;
        assert!(worn[&3] == 11694 && !worn.contains_key(&5) && worn.len() == 8, "{worn:?}");
        // The body page, clicked all over, and random outfits.
        h.app.dress.tab = Tab::Body;
        for (x, y) in (200..570).step_by(34).flat_map(|x| (205..780).step_by(16).map(move |y| (x, y))) {
            h.click(x as f32, y as f32);
        }
        h.key(Key::Escape, Modifiers::NONE);
        h.settle();
        for _ in 0..12 {
            h.click(598.0, 27.0);
            h.settle();
            assert!(!h.app.settings.look.worn.is_empty() && h.app.dress.built.as_ref() == Some(&h.app.settings.look), "{}", h.app.dress.last);
        }
        // Another cache starts over, with the same clothes.
        let look = h.app.settings.look.clone();
        h.app.open_cache();
        h.settle();
        h.app.go(Page::Dress, None);
        h.settle();
        assert!(h.app.dress.built == Some(look));
    }

    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn search_everything() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        let items = Page::parse("items").unwrap();
        // From another page with the keyboard, typing at once.
        h.app.go(items, Some(1127));
        h.settle();
        h.key(Key::F, Modifiers::COMMAND | Modifiers::SHIFT);
        assert_eq!(h.app.page, Page::Search);
        h.frame(vec![Event::Text("abyssal whip".into())]);
        h.settle();
        assert_eq!(h.app.lists.values().filter(|l| l.rows.is_some()).count(), Page::lists().len(), "all lists are loaded");
        let found = |h: &Hand, p: Page| h.app.search.hits.iter().find(|x| x.0 == p).map_or(0, |x| x.3);
        assert!(found(&h, items) > 3 && found(&h, Page::Models) > 0);
        // Enter opens the best one, Back returns to the results.
        h.key(Key::Enter, Modifiers::NONE);
        h.settle();
        assert_eq!((h.app.page, h.app.selected()), (items, Some(4151)));
        h.key(Key::ArrowLeft, Modifiers::ALT);
        h.settle();
        assert_eq!((h.app.page, h.app.search.find.as_str()), (Page::Search, "abyssal whip"));
        // The first tile, its star, and the link to the whole list.
        h.click(300.0, 110.0);
        assert_eq!((h.app.page, h.app.selected()), (items, Some(4151)));
        h.app.go(Page::Search, None);
        h.settle();
        h.click(434.0, 110.0);
        assert_eq!((h.app.page, h.app.settings.favorites.ids("items")), (Page::Search, vec![4151]));
        for x in (190..330).step_by(10) {
            if h.app.page == Page::Search {
                h.click(x as f32, 66.0);
            }
        }
        h.settle();
        assert_eq!((h.app.page, h.app.lists[&items].find.as_str()), (items, "abyssal whip"));
        assert_eq!(h.app.lists[&items].shown.len(), found(&h, items), "both searches agree");
        // Numbers and media.
        h.app.go(Page::Search, None);
        h.app.search.find = "4151".into();
        h.settle();
        assert!([items, Page::Models, Page::Sprites].iter().all(|p| found(&h, *p) > 0));
        h.app.search.find = "harmony".into();
        h.settle();
        assert!(found(&h, Page::Music) > 0);
        // Text that is only in properties.
        h.app.search.find = "beer (or 2 coins)".into();
        h.settle();
        assert_eq!(h.app.search.inside_count(), 0);
        h.app.search.inside = true;
        h.settle();
        assert!(h.app.search.inside_count() > 0);
        // Nothing is left of an older search, and nothing found is no problem.
        h.app.search.find = "zzzzqqq".into();
        h.settle();
        assert!(h.app.search.hits.is_empty() && h.app.search.inside_count() == 0);
        // Very common letters stay quick.
        h.app.search.inside = false;
        let t = Instant::now();
        h.app.search.find = "a".into();
        h.frame(vec![]);
        println!("everything with an a: {} ms", t.elapsed().as_millis());
        assert!(t.elapsed().as_millis() < 1500);
        // The newest things, with and without a text.
        h.app.search.find.clear();
        h.settle();
        assert!(h.app.search.hits.is_empty());
        for x in (790..870).step_by(10) {
            if !h.app.search.newest {
                h.click(x as f32, 24.0);
            }
        }
        h.settle();
        assert!(h.app.search.newest, "the button can be clicked");
        assert_eq!(h.app.search.hits.len(), Page::lists().len());
        for text in ["", "dragon"] {
            h.app.search.find = text.into();
            h.settle();
            for (p, best, _, all) in &h.app.search.hits {
                let rows = h.app.lists[p].rows.as_ref().unwrap().as_ref().unwrap();
                let v: Vec<_> = best.iter().map(|i| &rows[*i as usize]).collect();
                assert!(v.len() == 600.min(*all) && v.is_sorted_by_key(|r| std::cmp::Reverse((r.date.map(|d| d / 86400), r.id))) && v.iter().all(|r| r.find.contains(text)), "{p:?}");
                let dated = matches!(p, Page::Music | Page::Sounds | Page::Models | Page::Sprites | Page::Textures);
                assert_eq!(v[0].date.is_some(), dated, "{p:?}");
                if text.is_empty() {
                    let last = rows.iter().filter(|r| !r.name.is_empty() || !r.internal.is_empty()).map(|r| (r.date.map(|d| d / 86400), r.id)).max();
                    assert!(last.is_none_or(|l| l == (v[0].date.map(|d| d / 86400), v[0].id)), "{p:?}");
                }
            }
        }
        h.key(Key::F, Modifiers::COMMAND | Modifiers::SHIFT);
        h.settle();
        h.key(Key::Enter, Modifiers::NONE);
        h.settle();
        assert_eq!(h.app.page, items, "Enter opens the first one");
        h.app.go(Page::Search, None);
        h.app.search.newest = false;
        h.app.search.find = "a".into();
        // Another cache starts over.
        h.app.open_cache();
        assert!(h.app.search.hits.is_empty());
        h.settle();
        assert!(found(&h, items) > 1000);
    }

    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn whats_new() {
        let ctx = egui::Context::default();
        let dir: std::path::PathBuf = std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into();
        let root = std::env::temp_dir().join(format!("rsct-news-{}", crate::sys::pid()));
        crate::history::remember(&crate::history::tests::Older(crate::source::open_dir(&dir).unwrap()), &root).unwrap();
        let s = Settings { cache: Some(dir), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        assert!(h.app.before.is_none(), "tests leave the real snapshots alone");
        let c = h.app.cache.clone().unwrap();
        h.app.remember(&c, root.clone());
        h.settle();
        assert!(h.app.before.is_some(), "{:?}", h.app.message);
        h.app.newer = Some("9.9.9".into());
        h.settle();
        // The button on the first card below the note about the new version.
        for y in (90..190).step_by(8) {
            if h.app.page == Page::Home {
                h.click(250.0, y as f32);
            }
        }
        h.settle();
        assert_eq!(h.app.page, Page::Compare);
        let n = h.app.report.as_ref().unwrap().as_ref().unwrap().diffs.len();
        assert!(n > 2);
        // The first one opens.
        h.app.report_kind = Some(Page::Sprites);
        h.settle();
        for y in (190..300).step_by(10) {
            if h.app.page == Page::Compare {
                h.click(600.0, y as f32);
            }
        }
        h.settle();
        assert_eq!((h.app.page, h.app.selected()), (Page::Sprites, Some(37695)));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn used_by() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        // The model of the abyssal whip leads back to it.
        h.app.go(Page::Models, Some(5412));
        h.settle();
        for y in (380..620).step_by(6) {
            for x in [930.0, 960.0, 1000.0] {
                if !h.app.users.open && h.app.page == Page::Models {
                    h.click(x, y as f32);
                }
            }
        }
        h.settle();
        assert!(h.app.users.open, "the button can be clicked");
        let items = Page::parse("items").unwrap();
        for y in (460..700).step_by(8) {
            if h.app.page == Page::Models {
                h.click(1000.0, y as f32);
            }
        }
        h.settle();
        assert_eq!(h.app.page, items);
        // Every kind of page can show it, also when nothing uses the thing.
        for (p, id) in [(items, 995), (Page::Sprites, 0), (Page::Sounds, 7186), (Page::Music, 86460), (Page::Textures, 46197), (Page::parse("enums").unwrap(), 1345), (Page::parse("params").unwrap(), 2821)] {
            h.app.go(p, Some(id));
            h.settle();
            assert_eq!((h.app.page, h.app.selected()), (p, Some(id)));
        }
    }

    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn playlists() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        h.app.go(Page::Music, None);
        h.settle();
        let shown = |h: &Hand| {
            let l = &h.app.lists[&Page::Music];
            let rows = l.rows.as_ref().unwrap().as_ref().unwrap();
            l.shown.iter().map(|i| rows[*i as usize].id).collect::<Vec<_>>()
        };
        let all = shown(&h);
        // The button for a new one is next to the menu.
        for x in (400..560).step_by(10) {
            for y in [58.0, 90.0] {
                if h.app.settings.playlists.is_empty() {
                    h.click(x as f32, y);
                }
            }
        }
        assert_eq!((h.app.settings.playlists.len(), h.app.playlist), (1, Some(0)));
        h.settle();
        assert!(shown(&h).is_empty());
        // Its order is kept, and playing goes on in it although the page shows something else.
        let tracks = vec![all[9], all[2], all[5]];
        h.app.settings.playlists[0].tracks = tracks.clone();
        h.settle();
        assert_eq!(shown(&h), tracks);
        h.app.playlist = None;
        h.app.now_playlist = Some(0);
        h.settle();
        assert_eq!(shown(&h), all);
        h.app.now = Some((Page::Music, tracks[1], String::new()));
        for want in [tracks[2], tracks[0], tracks[1]] {
            h.app.skip(1);
            assert_eq!(h.app.now.as_ref().unwrap().1, want);
        }
        // The right mouse button on a track.
        h.press(egui::pos2(300.0, 200.0), PointerButton::Secondary);
        h.settle();
        // Kept in the settings file.
        let text = serde_json::to_string(&h.app.settings).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&text).unwrap().playlists, h.app.settings.playlists);
        // Opening a track that is not in the chosen list shows all music again.
        h.app.playlist = Some(0);
        h.settle();
        h.app.go(Page::Music, Some(all[20]));
        h.settle();
        assert_eq!((h.app.playlist, shown(&h)), (None, all));
    }

    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn side_by_side() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        let items = Page::parse("items").unwrap();
        h.app.go(items, Some(4151));
        h.settle();
        // The button above the details; it stands in the line below the number.
        for x in (1015..1070).step_by(12) {
            if h.app.page == items {
                h.click(x as f32, 161.0);
            }
        }
        h.settle();
        assert_eq!((h.app.page, h.app.pair.what), (Page::Pair, [Some((items, 4151)), None]));
        h.app.go(items, Some(1127));
        h.settle();
        h.app.compare_with(items, 1127);
        h.settle();
        assert_eq!(h.app.pair.what, [Some((items, 4151)), Some((items, 1127))]);
        // Both can be seen, and turning one turns the other.
        let yaw = |h: &Hand| [0, 1].map(|i| h.app.pair.details[i].as_ref().unwrap().view.cam.yaw);
        assert!(h.app.pair.details.iter().flatten().all(|d| d.viewer.shown.is_some()));
        let was = yaw(&h);
        h.frame(vec![Event::PointerMoved(pos2(400.0, 230.0))]);
        h.frame(vec![Event::PointerButton { pos: pos2(400.0, 230.0), button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }]);
        h.frame(vec![Event::PointerMoved(pos2(460.0, 230.0))]);
        h.frame(vec![Event::PointerMoved(pos2(480.0, 230.0))]);
        h.frame(vec![Event::PointerButton { pos: pos2(480.0, 230.0), button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }]);
        h.settle();
        let now = yaw(&h);
        assert!((now[0] - was[0]).abs() > 0.1 && ((now[1] - was[1]) - (now[0] - was[0])).abs() < 1e-3, "{was:?} {now:?}");
        // Things without a model, and of two kinds.
        for (p, a, b) in [("quests", 531, 533), ("sprites", 0, 1), ("models", 5409, 5412), ("enums", 1345, 1351)] {
            let p = Page::parse(p).unwrap();
            h.app.pair.set(0, Some((p, a)));
            h.app.pair.set(1, Some((p, b)));
            h.settle();
        }
    }

    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn world_map() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        h.app.go(Page::Map, None);
        h.settle();
        assert!(h.app.map.map().is_some());
        // Dragging moves it, the wheel zooms to where the mouse is.
        let mid = h.app.map.mid;
        h.frame(vec![Event::PointerMoved(pos2(500.0, 400.0))]);
        h.frame(vec![Event::PointerButton { pos: pos2(500.0, 400.0), button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }]);
        h.frame(vec![Event::PointerMoved(pos2(560.0, 400.0))]);
        h.frame(vec![Event::PointerMoved(pos2(590.0, 430.0))]);
        h.frame(vec![Event::PointerButton { pos: pos2(590.0, 430.0), button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }]);
        h.settle();
        let now = h.app.map.mid;
        assert!((mid[0] - now[0] - 30.0).abs() < 1.0 && (now[1] - mid[1] - 10.0).abs() < 1.0, "{mid:?} {now:?}");
        assert!(h.app.map.picked.is_none(), "dragging is not clicking");
        // Every object of a kind, one after the other, and what stands there.
        let objects = Page::parse("objects").unwrap();
        h.app.find_on_map("Bank booth".into(), vec![782]);
        h.settle();
        assert!(h.app.map.pins.len() > 10);
        let (x, y, here) = h.app.map.picked.clone().unwrap();
        assert!(here.iter().any(|l| l.id == 782));
        // The arrows next to them.
        let first = (x, y);
        h.click(1032.0, 98.0);
        h.settle();
        let (x, y, here) = h.app.map.picked.clone().unwrap();
        assert!((x, y) != first && here.iter().any(|l| l.id == 782), "{x} {y} {first:?}");
        // A double click opens what stands there, and Back returns.
        std::thread::sleep(Duration::from_millis(350)); // else it is the third click
        for pressed in [true, false, true, false] {
            let pos = pos2(584.0, 419.0);
            h.frame(vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
        }
        h.settle();
        assert_eq!((h.app.page, h.app.selected()), (objects, Some(782)));
        h.key(Key::ArrowLeft, Modifiers::ALT);
        assert_eq!(h.app.page, Page::Map);
        // The search, and places as numbers.
        for (text, x, y) in [("3222, 3240", 3222, 3240), ("varrock", 3212, 3428)] {
            h.app.focus_find = true;
            h.settle();
            h.key(Key::A, Modifiers::COMMAND);
            h.frame(vec![Event::Text(text.into())]);
            h.settle();
            h.click(1100.0, 142.0);
            h.settle();
            let m = h.app.map.mid;
            assert!((m[0] - x as f32).abs() < 200.0 && (m[1] - y as f32).abs() < 200.0, "{text}: {m:?}");
        }
        // Down to the caves and up again.
        let taverley = [2912.5, 3420.5];
        (h.app.map.mid, h.app.map.level) = (taverley, 0);
        for north in [6400.0, 0.0] {
            let at = h.the("Below ground");
            h.press(at, PointerButton::Primary);
            assert_eq!(h.app.map.mid, [taverley[0], taverley[1] + north]);
        }
        // Through the entrance in the swamp, where its icon is, and back with the arrow.
        (h.app.map.mid, h.app.map.zoom) = ([3170.5, 3170.5], 8.0);
        h.settle();
        std::thread::sleep(Duration::from_millis(350));
        let middle = pos2(192.0 + h.app.map.size.x / 2.0, 52.0 + h.app.map.size.y / 2.0);
        let icon = middle + vec2(-6.0 * 8.0, 3.0 * 8.0);
        h.press(icon, PointerButton::Primary);
        assert_eq!(h.app.map.mid, [3170.5, 9572.5]);
        // Going there twice works too.
        h.app.step(true, 1);
        h.settle();
        assert_eq!(h.app.map.mid, [3170.5, 3170.5]);
        std::thread::sleep(Duration::from_millis(600));
        h.press(icon, PointerButton::Primary);
        assert_eq!(h.app.map.mid, [3170.5, 9572.5]);
        // The boat of Entrana leads to one place, a lodestone to many: those are in a menu.
        let icon = |h: &mut Hand, x: f32, y: f32| {
            (h.app.map.mid, h.app.map.zoom, h.app.map.level) = ([x + 0.5, y + 0.5], 8.0, 0);
            h.settle();
            std::thread::sleep(Duration::from_millis(600));
            h.press(middle, PointerButton::Primary);
        };
        icon(&mut h, 2834.0, 3334.0);
        assert_eq!(h.app.map.mid, [3048.5, 3234.5]);
        icon(&mut h, 3233.0, 3222.0);
        assert_eq!(h.app.map.mid, [3233.5, 3222.5], "nothing chosen yet");
        assert!(h.app.map.menu.as_ref().is_some_and(|m| m.routes.len() > 20 && m.routes.iter().all(|r| r.name != "Lumbridge")));
        h.frame(vec![Event::Text("yan".into())]);
        h.settle();
        let at = h.the("Yanille");
        h.press(at, PointerButton::Primary);
        assert!(h.app.map.menu.is_none() && h.app.map.mid == [2528.5, 3094.5]);
        h.app.step(true, 1);
        h.settle();
        assert_eq!(h.app.map.mid, [3233.5, 3222.5]);
        // A click next to the menu, or moving the map, closes it.
        std::thread::sleep(Duration::from_millis(600));
        h.press(middle, PointerButton::Primary);
        assert!(h.app.map.menu.is_some());
        h.press(middle - vec2(150.0, 150.0), PointerButton::Primary);
        assert!(h.app.map.menu.is_none() && h.app.map.mid == [3233.5, 3222.5]);
        std::thread::sleep(Duration::from_millis(600));
        h.press(middle, PointerButton::Primary);
        assert!(h.app.map.menu.is_some());
        h.app.map.zoom = 6.0;
        h.settle();
        assert!(h.app.map.menu.is_none());
        h.app.map.mid = [3222.5, 1.0];
        assert!(h.app.map.other_side().is_none());
        // The list of dungeons, and all of one in the window.
        let at = h.the("Dungeons");
        h.press(at, PointerButton::Primary);
        let at = h.the("Ancient cavern");
        h.press(at, PointerButton::Primary);
        let m = &h.app.map;
        assert!((m.mid[0] - 1619.0).abs() < 100.0 && (m.mid[1] - 5309.0).abs() < 100.0 && m.zoom > 3.0, "{:?} {}", m.mid, m.zoom);
        let map = m.map().unwrap();
        assert_eq!(map.area(2912, 9824).unwrap().name, "Taverley Dungeon");
        assert!(map.areas.iter().all(|a| !a.parts.is_empty()));
        // People can be searched for on the map.
        h.app.focus_find = true;
        h.settle();
        h.key(Key::A, Modifiers::COMMAND);
        h.frame(vec![Event::Text("abyssal demon".into())]);
        h.settle();
        let at = h.look("Abyssal demon", vec![]).0[0];
        h.press(at, PointerButton::Primary);
        assert!(h.app.map.pins.len() > 20, "{}", h.app.map.pins.len());
        // The places of one thing, each a link.
        let mut seen = vec![];
        for (page, id) in [("npcs", 496), ("quests", 51), ("items", 556), ("objects", 782)] {
            h.app.go(Page::parse(page).unwrap(), Some(id));
            h.settle();
            if !h.app.spots.open {
                let at = h.look("On the map 5", vec![]).0;
                assert_eq!(at.len(), 1, "the number is known without opening it");
                h.press(at[0], PointerButton::Primary);
            }
            let l = h.app.spots.of(h.app.page, id).unwrap();
            let (first, n) = (l.rows[0].clone(), l.rows.len());
            assert!(n >= 1);
            let at = h.look(&first.1, vec![]).0[0];
            h.press(at, PointerButton::Primary);
            let m = &h.app.map;
            assert_eq!((h.app.page, m.mid, m.level, m.pins.len()), (Page::Map, [first.0.0 as f32 + 0.5, first.0.1 as f32 + 0.5], first.0.2, n), "{page}");
            h.key(Key::ArrowLeft, Modifiers::ALT);
            assert_eq!(h.app.selected(), Some(id));
            seen.push(first.1);
        }
        assert_eq!(seen[..2], ["Al Kharid", "Varrock"]);
        // Other pages have no such list, and show their properties.
        h.app.go(Page::parse("enums").unwrap(), Some(1));
        h.settle();
        assert!(h.look("On the map", vec![]).0.is_empty());
        // Links to a place, all floors and all distances.
        h.app.go(Page::Map, Some(crate::gui::map::pack(3200, 3200, 1)));
        h.settle();
        assert_eq!((h.app.map.mid, h.app.map.level), ([3200.5, 3200.5], 1));
        for (level, zoom) in [(0, 0.3), (1, 1.0), (2, 8.0), (3, 48.0)] {
            (h.app.map.level, h.app.map.zoom) = (level, zoom);
            h.settle();
        }
    }

    /// The map of the wiki instead of ours, from all distances.
    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE, and asks the RuneScape Wiki"]
    fn wiki_map() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        h.app.go(Page::Map, None);
        h.settle();
        assert!(h.look(crate::wikimap::CREDIT, vec![]).0.is_empty());
        let at = h.look("Wiki", vec![]).0[0];
        h.press(at, PointerButton::Primary);
        assert!(h.app.settings.wiki_map);
        let at = h.the(crate::wikimap::CREDIT);
        assert_eq!(h.press(at, PointerButton::Primary), [crate::wikimap::PAGE]);
        for (level, zoom) in [(0, 0.3), (0, 1.0), (1, 4.0), (0, 48.0)] {
            (h.app.map.level, h.app.map.zoom) = (level, zoom);
            h.settle();
            assert!(h.look("The map of the wiki cannot be reached", vec![]).0.is_empty());
        }
        let at = h.the("Game");
        h.press(at, PointerButton::Primary);
        assert!(!h.app.settings.wiki_map && h.look(crate::wikimap::CREDIT, vec![]).0.is_empty());
    }

    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn interfaces() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        // Found by a text somewhere in it.
        h.app.go(Page::Interfaces, None);
        h.settle();
        h.app.lists.get_mut(&Page::Interfaces).unwrap().find = "mystery cracker".into();
        h.settle();
        let l = &h.app.lists[&Page::Interfaces];
        let Some(Ok(rows)) = &l.rows else { panic!("no list") };
        assert!(l.shown.iter().any(|i| rows[*i as usize].id == 329));
        h.app.go(Page::Interfaces, Some(329));
        h.settle();
        let part = |h: &Hand| h.app.detail.as_ref().unwrap().part;
        assert_eq!(part(&h), None);
        // Clicking the picture picks a part, again what is behind it.
        h.click(1010.0, 250.0);
        let first = part(&h).expect("a part");
        h.click(1010.0, 250.0);
        assert_ne!(part(&h), Some(first));
        let all = h.the("Show all parts");
        h.press(all, PointerButton::Primary);
        assert_eq!(part(&h), None);
        // Others, some with hidden parts, some that fill the window.
        for id in [14, 21, 762, 1253, 1477, 744] {
            h.app.go(Page::Interfaces, Some(id));
            h.settle();
            let d = h.app.detail.as_mut().unwrap();
            let n = match &d.data { Some(Ok(d)) => d.parts.len(), _ => panic!("{id}") };
            d.frame = n - 1;
            h.click(1010.0, 250.0);
        }
    }

    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn all_animations() {
        use super::super::viewer::Save;
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        let npcs = Page::parse("npcs").unwrap();
        for id in [2745, 1] {
            h.app.go(npcs, Some(id));
            h.settle();
            let c = h.app.cache.clone().unwrap();
            let own = c.own_animations(crate::cache::Kind::Npc, id);
            assert!(own.len() > 1, "{own:?}");
            let make = |what| {
                let d = h.app.detail.as_ref().unwrap();
                let (_, make) = d.viewer.save(&c, npcs, id, &d.view, [0; 3], h.app.stage.backdrop.clone(), &h.app.settings, what).unwrap();
                let f = make(&Default::default()).unwrap();
                let n = u32::from_le_bytes(f[12..16].try_into().unwrap()) as usize;
                if let Some(dir) = std::env::var_os("RSCT_KEEP") {
                    std::fs::write(std::path::Path::new(&dir).join(format!("{id}-{}.glb", what == Save::GlbAll)), &f).unwrap();
                }
                serde_json::from_slice::<serde_json::Value>(&f[20..20 + n]).unwrap()
            };
            let (one, all) = (make(Save::Glb(true)), make(Save::GlbAll));
            assert_eq!(one["animations"].as_array().unwrap().len(), 1);
            let list = all["animations"].as_array().unwrap();
            println!("{id}: {:?}", list.iter().map(|a| a["name"].as_str().unwrap()).collect::<Vec<_>>());
            assert_eq!(list.len(), own.len());
            // Each moves the same bones, so that none is left as another one put it.
            let n = list[0]["channels"].as_array().unwrap().len();
            assert!(n >= one["animations"][0]["channels"].as_array().unwrap().len() && list.iter().all(|a| a["channels"].as_array().unwrap().len() == n));
            assert_eq!(one["nodes"].as_array().unwrap().len(), all["nodes"].as_array().unwrap().len());
        }
    }

    /// Slow movements on a quick screen go on from their end to their start without a stop.
    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn slow_loops() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        h.app.go(Page::parse("npcs").unwrap(), Some(1));
        h.settle();
        // The slider begins under the time. Using it stops the movement, and it keeps the keyboard.
        let time = |h: &Hand| { let v = &h.app.detail.as_ref().unwrap().viewer; (v.time, v.playing) };
        let long = h.app.detail.as_ref().unwrap().viewer.motion().unwrap().length();
        let play = h.the("1 x");
        let mut seen = vec![];
        for x in [330.0, 260.0] {
            let from = pos2(play.x - x, play.y);
            let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            h.frame(vec![Event::PointerMoved(from)]);
            h.frame(vec![button(from, true)]);
            h.frame(vec![Event::PointerMoved(from + vec2(20.0, 0.0))]);
            h.frame(vec![button(from + vec2(20.0, 0.0), false)]);
            seen.push(time(&h));
        }
        assert!(!seen[0].1 && !seen[1].1 && seen[0].0 + 0.05 < seen[1].0 && seen[1].0 < long, "{seen:?} at {play:?}");
        let mut now = h.begin.elapsed().as_secs_f64() + 1.0;
        for rate in [60.0, 144.0, 240.0, 500.0] {
            for speed in [0.1, 0.25, 1.0] {
                let v = &mut h.app.detail.as_mut().unwrap().viewer;
                let long = v.motion().unwrap().length();
                (v.speed, v.playing, v.time) = (speed, true, long - 0.01);
                let step = speed / rate as f32;
                let mut was = long - 0.01;
                for i in 0..(0.02 / step) as usize + 3 {
                    now += 1.0 / rate;
                    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Default::default(), vec2(1280.0, 800.0))), time: Some(now), ..Default::default() };
                    let app = &mut h.app;
                    h.ctx.run_ui(input, |ui| app.frame(ui)).textures_delta.clear();
                    let time = h.app.detail.as_ref().unwrap().viewer.time;
                    let gone = (time - was).rem_euclid(long);
                    // The first frame comes after a pause.
                    assert!(i == 0 || (gone - step).abs() < step * 0.1 + 1e-5, "{rate} frames, {speed} x: from {was} to {time} of {long}");
                    was = time;
                }
                assert!(was < 0.1, "{rate} frames, {speed} x: still at {was}");
            }
        }
    }

    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn favorites_and_export() {
        let ctx = egui::Context::default();
        let out = std::env::temp_dir().join(format!("rsct-test-{}", crate::sys::pid()));
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, out: out.clone(), ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        let items = Page::parse("items").unwrap();
        // Stars at the right end of rows and tiles.
        for (page, x, y) in [(items, 1250.0, 105.0), (Page::Sprites, 0.0, 0.0)] {
            h.app.go(page, None);
            h.settle();
            if page == items {
                h.click(x, y);
            } else {
                // Tiles are 118 wide; look for the star of the first.
                for x in (270..320).step_by(4) {
                    for y in (85..130).step_by(4) {
                        if h.app.settings.favorites.ids("sprites").is_empty() {
                            h.click(x as f32, y as f32);
                        }
                    }
                }
            }
            h.settle();
            assert_eq!(h.app.settings.favorites.ids(&page.key()).len(), 1, "{page:?}");
        }
        // Every kind of page can be found again by its name.
        for p in [Page::Favorites, items, Page::Transmogs, Page::Models, Page::Music, Page::Files(8), Page::Textures, Page::Sounds] {
            assert_eq!(Page::parse(&p.key()), Some(p));
        }
        for (k, id, n) in [("items", 4151, "Abyssal whip"), ("transmogs", 6583, "Ring of stone"), ("sprites", 5, "x"), ("sky", 99113, "Sky"), ("ground", 11191, "Grass"), ("files:8", 3, "3"), ("something new", 1, "?")] {
            h.app.settings.favorites.toggle(k, id, n);
        }
        // Only favorites in a list, following every change at once.
        h.app.go(items, None);
        h.settle();
        h.app.lists.get_mut(&items).unwrap().only_favorites = true;
        h.settle();
        assert_eq!(h.app.lists[&items].shown.len(), 2);
        h.app.settings.favorites.toggle("items", 4151, "");
        h.settle();
        assert_eq!(h.app.lists[&items].shown.len(), 1);
        h.app.settings.favorites.toggle("items", 4151, "Abyssal whip");
        // A link to something else shows the whole list again.
        h.app.go(items, Some(1127));
        h.settle();
        assert!(!h.app.lists[&items].only_favorites);
        // The page itself, clicked all over.
        let old = h.app.settings.favorites.clone();
        for (x, y) in (200..1270).step_by(67).flat_map(|x| (60..790).step_by(24).map(move |y| (x, y))) {
            h.app.go(Page::Favorites, None);
            h.click(x as f32, y as f32);
        }
        h.app.go(Page::Favorites, None);
        h.click(434.0, 106.0);
        assert_ne!(h.app.settings.favorites, old, "stars can be taken away");
        assert!(h.app.settings.around != Around::default(), "a sky or floor can be chosen here");
        h.app.settings.favorites = old.clone();
        // Kept in the settings file.
        let text = serde_json::to_string(&h.app.settings).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&text).unwrap().favorites, old);

        // Export of favorites and of everything, here with a few numbers of each.
        let c = h.app.cache.clone().unwrap();
        let steps = h.app.favorite_steps();
        assert!(steps.iter().filter(|s| matches!(s.1, crate::export::What::Json(_))).count() == 1, "items and transmogs share a file");
        let p = crate::export::Progress::default();
        let few: Vec<_> = crate::export::everything(false, crate::export::Sound::Ogg, [true; 7]).into_iter().map(|(n, w, _)| {
            let textures = c.table(crate::core::idx::TEXTURES_DDS).unwrap().files.keys().copied().take(20).collect();
            (n, w, Some(if w == crate::export::What::Textures { textures } else { (0..40).collect() }))
        }).collect();
        assert_eq!(few.len(), crate::cache::Kind::ALL.len() + 6);
        crate::export::run_all(&c, steps, &out.join("Favorites"), &p).unwrap();
        crate::export::run_all(&c, few, &out, &p).unwrap();
        let read = |f: &str| std::fs::read_to_string(out.join(f)).unwrap();
        assert!(read("Favorites/items.json").contains("Abyssal whip") && read("Favorites/items.json").contains("Ring of stone"));
        let before = read("npcs.json");
        for d in ["models", "sprites", "textures", "interfaces"] {
            assert!(out.join(d).read_dir().unwrap().count() > 5, "{d}");
        }
        // A disk that is nearly full: it stops and leaves finished files alone.
        p.reserve.store(u64::MAX, std::sync::atomic::Ordering::Relaxed);
        let e = crate::export::run_all(&c, crate::export::everything(false, crate::export::Sound::Ogg, [true; 7]), &out, &p).unwrap_err();
        assert!(e.to_string().contains("free on this disk"), "{e:#}");
        assert_eq!(read("npcs.json"), before);
        // The export page in both new forms.
        for choice in [7, 8] {
            h.app.go(Page::Export, None);
            h.app.export.choice = crate::cache::Kind::ALL.len() + choice;
            h.settle();
        }
        std::fs::remove_dir_all(&out).unwrap();
    }
    #[test]
    #[ignore]
    fn viewer() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        let npcs = Page::parse("npcs").unwrap();
        h.app.go(npcs, Some(2745));
        h.settle();
        let v = |h: &Hand| {
            let v = &h.app.detail.as_ref().unwrap().viewer;
            (v.anim.as_ref().map(|a| a.id), v.time, v.playing)
        };
        let (a, t, on) = v(&h);
        assert!(a == Some(16190) && on, "stands by itself: {a:?} {on}");
        std::thread::sleep(Duration::from_millis(60));
        h.settle();
        assert_ne!(v(&h).1, t, "time moves on");
        // Every control below the view can be clicked, in both sizes, without trouble.
        for large in [false, true] {
            for (x, y) in (700..1270).step_by(45).flat_map(|x| (330..790).step_by(16).map(move |y| (x, y))) {
                h.app.large = large;
                h.click(x as f32, y as f32);
                h.app.save_task = None;
                if h.app.page != npcs || h.app.selected() != Some(2745) {
                    h.app.go(npcs, Some(2745));
                    h.settle();
                }
            }
        }
        h.app.large = false;
        h.key(Key::Escape, Modifiers::NONE);
        // Looks and animations of different kinds of things.
        for (p, id) in [("npcs", 1), ("npcs", 28625), ("items", 1127), ("objects", 1), ("effects", 100), ("models", 5409)] {
            let p = Page::parse(p).unwrap();
            h.app.go(p, Some(id));
            h.settle();
            let (ctx, c) = (h.ctx.clone(), h.app.cache.clone().unwrap());
            let looks = match p { Page::Data(k) => c.looks(k, id).len(), _ => 0 };
            for l in 0..=looks {
                h.app.detail.as_mut().unwrap().viewer.set_look(&ctx, &c, p, id, l);
                h.settle();
                let head = matches!(p, Page::Data(k) if l > 0 && c.looks(k, id)[l - 1].0.starts_with("Chat head"));
                assert!(!head || v(&h).0.is_none(), "a head must not keep the movement of the body");
                h.app.detail.as_mut().unwrap().viewer.load(&ctx, &c, 819);
                h.settle();
                assert_eq!(v(&h).0, Some(819));
                assert_eq!(h.app.detail.as_ref().unwrap().viewer.look, l);
            }
            h.app.detail.as_mut().unwrap().viewer.load(&ctx, &c, 9_999_999);
            h.settle();
            assert_eq!(v(&h).0, None);
        }
        // Ctrl+V arrives as this event once the clipboard is built in.
        h.app.go(Page::parse("items").unwrap(), None);
        h.settle();
        h.key(Key::F, Modifiers::COMMAND);
        h.frame(vec![Event::Paste("abyssal whip".into())]);
        h.settle();
        assert_eq!(h.app.lists[&h.app.page].find, "abyssal whip");
    }

    /// Opens the filter menus with the mouse, combines them and hands the result to Export.
    #[test]
    #[ignore]
    fn categories() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        for p in ["items", "npcs", "objects", "quests", "achievements", "enums", "structs", "params", "models", "sprites", "sounds"] {
            let p = Page::parse(p).unwrap();
            h.app.go(p, None);
            h.settle();
            let all = h.app.lists[&p].shown.len();
            h.click(240.0, 65.0); // first menu
            h.click(300.0, 160.0); // one of its first categories
            let l = &h.app.lists[&p];
            assert_eq!(l.picked.len(), 1, "{p:?}");
            let (g, n) = l.picked.iter().next().unwrap();
            let count = l.groups.iter().find(|x| x.0 == *g).unwrap().1.iter().find(|x| x.0 == *n).unwrap().1;
            println!("{p:?}: {g} = {n}: {count} of {all}");
            assert!(l.shown.len() == count && count > 0 && count < all, "{p:?} shows {} instead of {count}", l.shown.len());
        }
        let items = Page::parse("items").unwrap();
        h.app.go(items, None);
        let l = h.app.lists.get_mut(&items).unwrap();
        l.picked = [("Type", "Potions".to_string()), ("Properties", "Tradeable".to_string())].into();
        h.settle();
        let l = &h.app.lists[&items];
        let Some(Ok(rows)) = &l.rows else { panic!() };
        assert!(l.shown.len() > 300 && l.shown.iter().all(|i| ["Potions", "Tradeable"].iter().all(|n| rows[*i as usize].tags.iter().any(|t| t.name == *n))));
        // Cabin Fever is there twice: 0 is the old version, 296 the current one.
        let quests = Page::parse("quests").unwrap();
        for (status, here, not) in [("Enabled", 296, 0), ("Disabled", 0, 296)] {
            h.app.go(quests, None);
            h.app.lists.get_mut(&quests).unwrap().picked = [("Status", status.to_string())].into();
            h.settle();
            let l = &h.app.lists[&quests];
            let Some(Ok(rows)) = &l.rows else { panic!() };
            let ids: Vec<u32> = l.shown.iter().map(|i| rows[*i as usize].id).collect();
            println!("{status}: {} of {}", ids.len(), rows.len());
            assert!(ids.contains(&here) && !ids.contains(&not));
        }
        // Effects are called after their model, with the animation below it.
        let effects = Page::parse("effects").unwrap();
        let c = h.app.cache.clone().unwrap();
        assert_eq!(c.name_of("effect", 6).as_deref(), Some("Ft3 fairy enchant impact"));
        h.app.go(effects, None);
        h.settle();
        let Some(Ok(rows)) = &h.app.lists[&effects].rows else { panic!() };
        assert!(rows.len() > 9000 && rows.iter().all(|r| !r.name.is_empty()));
        assert_eq!((rows[7].name.as_str(), rows[7].internal.as_str()), ("Ft3 fairy enchant", "FT3_FAIRY_ENCHANT_SPOTANIM"));
        assert!(rows.iter().all(|r| c.name_of("effect", r.id as i64).as_deref() == Some(&r.name)));
        // A piece of a loading screen, and the whole of it.
        let piece = c.names(49).by_name()["bg_loadingscreen_vista_4"];
        h.app.go(Page::Sprites, Some(piece));
        h.settle();
        for (button, whole) in [("Show whole picture", true), ("Show only this piece", false)] {
            let at = h.the(button);
            h.press(at, PointerButton::Primary);
            h.settle();
            let d = h.app.detail.as_ref().unwrap();
            assert_eq!((d.whole, d.whole_texture.as_ref().map(|t| t.resolution())), (whole, Some([1920, 1080])));
        }
        // Achievements by RuneScore, chosen in the menu.
        let page = Page::parse("achievements").unwrap();
        h.app.go(page, None);
        h.app.lists.get_mut(&page).unwrap().picked.clear();
        h.settle();
        let mut all = h.app.lists[&page].shown.clone();
        all.sort_unstable();
        for (menu, name, order) in [("Sort by", "RuneScore, highest first", Order::Highest), ("RuneScore, highest first", "RuneScore, lowest first", Order::Lowest)] {
            let at = h.the(menu);
            h.press(at, PointerButton::Primary);
            let at = h.the(name);
            h.press(at, PointerButton::Primary);
            h.settle();
            let l = &h.app.lists[&page];
            let Some(Ok(rows)) = &l.rows else { panic!() };
            assert_eq!(l.order, order);
            let scores: Vec<Option<u32>> = l.shown.iter().map(|i| rows[*i as usize].score).collect();
            let known: Vec<u32> = scores.iter().flatten().copied().collect();
            println!("{name}: {:?} ... {:?}", known.first(), known.last());
            assert!(scores[..known.len()].iter().all(|s| s.is_some()), "those without a score come last");
            assert!(known.is_sorted_by(|a, b| if order == Order::Highest { a >= b } else { a <= b }));
            assert!(known.iter().max() > known.iter().min());
            let mut same = l.shown.clone();
            same.sort_unstable();
            assert_eq!(same, all);
        }
        // A link to something the filter hides must still show it.
        h.app.go(items, Some(4151));
        h.settle();
        assert!(h.app.lists[&items].picked.is_empty());
    }

    /// Follows links, Back and Forward with real mouse clicks, starting from many kinds of page.
    #[test]
    #[ignore]
    fn click_links() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        let mut followed = std::collections::HashSet::new();
        let mut clicks = 0;
        for start in ["achievements=1", "items=4151", "npcs=2745", "objects=409", "quests=1", "quests=100", "effects=100", "enums=1351", "structs=100", "models=5409", "achievements=400"] {
            let (p, id) = start.split_once('=').unwrap();
            let (p, id) = (Page::parse(p).unwrap(), id.parse().unwrap());
            // Rows are 22 high: this meets them at different heights.
            for y in (120..790).step_by(15) {
                h.app.go(p, Some(id));
                h.settle();
                h.click(1010.0, y as f32);
                let to = h.app.page;
                if to != p {
                    clicks += 1;
                    followed.insert((p, to));
                    h.click(208.0, 27.0);
                    assert_eq!((h.app.page, h.app.selected()), (p, Some(id)), "Back from {to:?}");
                    h.click(250.0, 27.0);
                    assert_eq!(h.app.page, to, "Forward from {p:?}");
                }
            }
        }
        println!("{clicks} links followed: {followed:?}");
        assert!(followed.len() >= 5, "{followed:?}");
    }

    /// The button and the right-click menu give the browser the right address.
    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn wiki_links() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        let at = h.look("GitHub page", vec![]).0;
        assert_eq!(at.len(), 1);
        assert_eq!(h.press(at[0], PointerButton::Primary), [crate::update::HOME]);
        let list = [
            ("items=4151", "Abyssal whip", "type=item&id=4151&name=Abyssal%20whip"),
            ("npcs=2745", "", "type=npc&id=2745&"),
            ("objects=409", "", "type=object&id=409&"),
            ("quests=1", "Tower of Life", "type=quest&id=1&"),
            ("achievements=400", "", "type=achievement&id=400&"),
            ("transmogs=6583", "Ring of stone", "type=item&id=6583&"),
            ("music=3170", "7th Realm", "search=7th%20Realm&"),
            ("models=5409", "", ""),
        ];
        for (start, name, wiki) in list {
            let (p, id) = start.split_once('=').unwrap();
            h.app.go(Page::parse(p).unwrap(), Some(id.parse().unwrap()));
            h.settle();
            let at = h.look("Wiki", vec![]).0;
            assert_eq!(at.len(), !wiki.is_empty() as usize, "{start}");
            let Some(at) = at.first() else { continue };
            let urls = h.press(*at, PointerButton::Primary);
            assert!(urls.len() == 1 && urls[0].contains(wiki), "{start} {urls:?}");
            if name.is_empty() {
                continue;
            }
            // The same from the list on the left.
            let row = h.look(name, vec![]).0.into_iter().min_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
            h.press(row, PointerButton::Secondary);
            let at = h.look("Open wiki page", vec![]).0;
            assert_eq!(at.len(), 1, "{start}");
            assert_eq!(h.press(at[0], PointerButton::Primary), urls, "{start}");
        }
    }

    /// The way from other pages to the Creator's Kit.
    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn kit_from_other_pages() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        let mut parts = 0;
        for start in ["items=4151", "npcs=2745", "objects=409", "models=5409"] {
            let (p, id) = start.split_once('=').unwrap();
            h.app.go(Page::parse(p).unwrap(), Some(id.parse().unwrap()));
            h.settle();
            let at = h.the("Add to anvil");
            h.press(at, PointerButton::Primary);
            assert!(h.app.page == Page::Anvil && h.app.kit.anvil.parts.len() > parts, "{start}");
            parts = h.app.kit.anvil.parts.len();
        }
        h.app.go(Page::Dress, None);
        h.settle();
        let at = h.the("Add to anvil");
        h.press(at, PointerButton::Primary);
        assert!(h.app.page == Page::Anvil && h.app.kit.anvil.parts.len() > parts);
        parts = h.app.kit.anvil.parts.len();
        // From a list, by right-click.
        h.app.go(Page::parse("items").unwrap(), Some(4151));
        h.settle();
        let row = h.look("Abyssal whip", vec![]).0.into_iter().min_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
        h.press(row, PointerButton::Secondary);
        let at = h.look("Add to anvil", vec![]).0;
        assert_eq!(at.len(), 2);
        let menu = at.into_iter().min_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
        h.press(menu, PointerButton::Primary);
        assert!(h.app.page == Page::Anvil && h.app.kit.anvil.parts.len() > parts);
        // Things without a model have no such buttons.
        h.app.go(Page::parse("quests").unwrap(), Some(1));
        h.settle();
        assert!(h.look("Add to scene", vec![]).0.is_empty());
    }

    /// Closing the window asks about a scene with changes, once, and view options are remembered.
    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn leaving_a_scene() {
        // Closes the window: is it kept open?
        fn close(h: &mut Hand) -> bool {
            let mut input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Default::default(), vec2(1280.0, 800.0))), time: Some(h.begin.elapsed().as_secs_f64()), ..Default::default() };
            input.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
            let app = &mut h.app;
            let mut out = h.ctx.run_ui(input, |ui| app.frame(ui));
            out.textures_delta.clear();
            sent(&out, &egui::ViewportCommand::CancelClose)
        }
        fn sent(out: &egui::FullOutput, what: &egui::ViewportCommand) -> bool {
            out.viewport_output.values().any(|v| v.commands.contains(what))
        }
        // Without a card the picture of a scene is never ready, so there is no waiting for it.
        fn tap(h: &mut Hand, text: &str) {
            let pos = h.the(text);
            let e = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            [Event::PointerMoved(pos), e(true), e(false)].into_iter().for_each(|e| h.frame(vec![e]));
        }
        let ctx = egui::Context::default();
        let mut s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        s.scene.distance = 100;
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        assert_eq!(h.app.kit.scene.look.distance, 100);
        h.app.kit.scene.look.names = false;
        h.frame(vec![]);
        assert!(!h.app.settings.scene.names);
        assert!(!close(&mut h), "nothing to lose");
        h.app.kit.edit("add", |s| {
            s.place = crate::kit::Place::Stage(Default::default());
            s.actors.push(crate::kit::Actor { id: 1, source: crate::kit::Source::Item(4151), ..Default::default() });
        });
        h.app.go(Page::Home, None);
        // It is asked on every page.
        assert!(close(&mut h));
        h.frame(vec![]);
        // Not closing after all, and then without saving.
        tap(&mut h, "Cancel");
        assert!(h.look("Do not save", vec![]).0.is_empty() && close(&mut h));
        h.frame(vec![]);
        tap(&mut h, "Do not save");
        assert!(!close(&mut h));
        // Parts on the anvil are asked about as well.
        h.app.kit.to_anvil(vec![Default::default()]);
        assert!(close(&mut h));
        h.frame(vec![]);
        tap(&mut h, "Close anyway");
        assert!(!close(&mut h));
    }

    /// The history of the arrows at the top, and the window of the gear.
    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn history_and_gear() {
        let ctx = egui::Context::default();
        let s = Settings { cache: Some(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").into()), download: false, volume: 0.0, ..Default::default() };
        let app = App::new(&ctx, s, false);
        let mut h = Hand { ctx, app, begin: Instant::now() };
        h.settle();
        let (items, quests) = (Page::parse("items").unwrap(), Page::parse("quests").unwrap());
        h.app.go(items, Some(4151));
        h.settle();
        // A click in the list counts, the arrow keys do not.
        let row = h.look("Granite maul", vec![]).0[0];
        h.press(row, PointerButton::Primary);
        assert_eq!(h.app.selected(), Some(4153));
        h.key(Key::ArrowDown, Modifiers::NONE);
        h.app.go(quests, Some(1));
        h.settle();
        h.app.go(Page::Settings, None);
        h.settle();
        let all = [(Page::Home, None), (items, Some(4151)), (items, Some(4154)), (quests, Some(1))];
        assert_eq!(h.app.back, all);
        let arrow = h.the("⬅");
        h.press(arrow, PointerButton::Secondary);
        for t in ["Tower of Life", "Granite maul (noted)"] {
            h.the(t);
        }
        // Pages are only on the left, not in the history.
        assert_eq!(h.look("Overview", vec![]).0.len(), 1);
        let whip = h.the("Abyssal whip");
        h.press(whip, PointerButton::Primary);
        assert_eq!((h.app.page, h.app.selected()), (items, Some(4151)));
        assert_eq!((&h.app.back[..], &h.app.forward[..]), (&all[..1], &[(Page::Settings, None), all[3], all[2]][..]));
        // And forward again; the arrow itself also goes to pages.
        let arrow = h.the("➡");
        h.press(arrow, PointerButton::Secondary);
        assert_eq!(h.look("Settings", vec![]).0.len(), 1);
        let quest = h.the("Tower of Life");
        h.press(quest, PointerButton::Primary);
        assert_eq!((h.app.page, &h.app.back[..], h.app.forward.len()), (quests, &all[..3], 1));
        let arrow = h.the("➡");
        h.press(arrow, PointerButton::Primary);
        assert_eq!((h.app.page, &h.app.back[..], h.app.forward.len()), (Page::Settings, &all[..], 0));

        for page in [Page::Dress, items] {
            h.app.go(page, (page == items).then_some(4151));
            h.settle();
            h.app.settings.picture = Default::default();
            h.app.settings.gif = Default::default();
            assert!(h.look("Export settings", vec![]).0.is_empty());
            let gear = h.the("⚙");
            h.press(gear, PointerButton::Primary);
            h.the("Export settings");
            // The first time it opens on pictures; after that where it was.
            for (tab, choice) in [("Pictures", "WebP"), ("Moving pictures (GIF)", "The model")] {
                let at = h.the(tab);
                h.press(at, PointerButton::Primary);
                let at = h.the(choice);
                h.press(at, PointerButton::Primary);
            }
            assert!(h.app.settings.picture.kind == crate::export::PictureKind::Webp && h.app.settings.gif.turn && h.app.settings.gif.spin);
            // Stays open for the next thing, and the gear closes it.
            if page == items {
                h.app.go(items, Some(1205));
                h.settle();
                h.the("Export settings");
            }
            let gear = h.the("⚙");
            h.press(gear, PointerButton::Primary);
            std::thread::sleep(Duration::from_millis(400)); // it fades out
            h.settle();
            assert!(h.look("Export settings", vec![]).0.is_empty());
        }
    }
}
