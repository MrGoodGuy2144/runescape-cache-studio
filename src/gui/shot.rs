//! Draws the window to a picture without a screen, for tests and documentation.
use super::stage::{Around, FloorKind, SkyKind};
use super::{App, Page, Settings};
use crate::image2d::Img;
use anyhow::{Result, anyhow};
use eframe::egui::{self, epaint};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub struct Shot {
    pub page: String,
    pub find: String,
    pub size: [u32; 2],
    pub cache: Option<PathBuf>,
    pub light: bool,
    pub large: bool,
    /// Places to click once everything is loaded.
    pub click: Vec<String>,
    /// Ground material and dome model.
    pub around: [Option<u32>; 2],
    /// Favorites as kind=number=name.
    pub star: Vec<String>,
}

pub fn shoot(o: &Shot) -> Result<Img> {
    let ctx = egui::Context::default();
    let mut around = Around::default();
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
            let pos = egui::pos2(x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0));
            let press = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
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
            if !o.find.is_empty() {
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
        fn key(&mut self, key: Key, modifiers: Modifiers) {
            for pressed in [true, false] {
                self.frame(vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }]);
            }
            self.settle();
        }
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
        for y in (75..730).step_by(14) {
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
        assert_eq!(seen.len(), 21, "{seen:?}");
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
        for (what, head) in [(Save::Glb(false), &b"glTF"[..]), (Save::Png, b"\x89PNG"), (Save::Stl, b""), (Save::Gif, b"GIF89a")] {
            let (_, make) = d.viewer.save(&c, Page::Transmogs, coins, &d.view, [0; 3], h.app.stage.backdrop.clone(), what).unwrap();
            let f = make().unwrap();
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
            let (_, make) = d.viewer.save(h.app.cache.as_ref().unwrap(), npcs, 2745, &d.view, [0; 3], h.app.stage.backdrop.clone(), Save::Png).unwrap();
            let i = image::load_from_memory(&make().unwrap()).unwrap().to_rgba8();
            (*i.get_pixel(3, 3), *i.get_pixel(800, 1590))
        };
        h.app.detail.as_mut().unwrap().viewer.playing = false;
        assert_eq!((picture(&h).0[3], picture(&h).1[3]), (0, 0), "nothing around it");
        h.app.settings.around = Around { floor: FloorKind::Plain, floor_colour: [200, 10, 10], sky: SkyKind::Plain, sky_colour: [10, 10, 200] };
        h.settle();
        assert_eq!((picture(&h).0.0, picture(&h).1.0), ([10, 10, 200, 255], [200, 10, 10, 255]));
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
        let old: Settings = serde_json::from_str(r#"{"light": true}"#).unwrap();
        assert!(old.light && old.around == Around::default());
    }
    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn favorites_and_export() {
        let ctx = egui::Context::default();
        let out = std::env::temp_dir().join(format!("rsct-test-{}", std::process::id()));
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
        let few: Vec<_> = crate::export::everything(false, crate::export::Sound::Ogg, [true; 6]).into_iter().map(|(n, w, _)| {
            let textures = c.table(crate::core::idx::TEXTURES_DDS).unwrap().files.keys().copied().take(20).collect();
            (n, w, Some(if w == crate::export::What::Textures { textures } else { (0..40).collect() }))
        }).collect();
        assert_eq!(few.len(), crate::cache::Kind::ALL.len() + 5);
        crate::export::run_all(&c, steps, &out.join("Favorites"), &p).unwrap();
        crate::export::run_all(&c, few, &out, &p).unwrap();
        let read = |f: &str| std::fs::read_to_string(out.join(f)).unwrap();
        assert!(read("Favorites/items.json").contains("Abyssal whip") && read("Favorites/items.json").contains("Ring of stone"));
        let before = read("npcs.json");
        for d in ["models", "sprites", "textures"] {
            assert!(out.join(d).read_dir().unwrap().count() > 5, "{d}");
        }
        // A disk that is nearly full: it stops and leaves finished files alone.
        p.reserve.store(u64::MAX, std::sync::atomic::Ordering::Relaxed);
        let e = crate::export::run_all(&c, crate::export::everything(false, crate::export::Sound::Ogg, [true; 6]), &out, &p).unwrap_err();
        assert!(e.to_string().contains("free on this disk"), "{e:#}");
        assert_eq!(read("npcs.json"), before);
        // The export page in both new forms.
        for choice in [6, 7] {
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
            for y in (120..790).step_by(22) {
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
}
