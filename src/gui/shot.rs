//! Draws the window to a picture without a screen, for tests and documentation.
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
}

pub fn shoot(o: &Shot) -> Result<Img> {
    let ctx = egui::Context::default();
    let s = Settings { cache: o.cache.clone(), light: o.light, download: false, ..Default::default() };
    let mut app = App::new(&ctx, s, false);
    let (page, id) = o.page.split_once('=').map_or((o.page.as_str(), None), |(p, i)| (p, i.parse::<u32>().ok()));
    let page = Page::parse(page).ok_or_else(|| anyhow!("unknown page {page}"))?;
    let mut textures: HashMap<egui::TextureId, Img> = HashMap::new();
    let begin = Instant::now();
    let mut calm = 0;
    let mut moved = false;
    loop {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Default::default(), egui::vec2(o.size[0] as f32, o.size[1] as f32))),
            time: Some(begin.elapsed().as_secs_f64()),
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
        if calm > 4 {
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
        for y in (75..690).step_by(14) {
            h.click(60.0, y as f32);
            let p = h.app.page;
            if !seen.insert(p) || !p.is_list() {
                continue;
            }
            h.click(300.0, 110.0);
            let first = h.app.selected().unwrap_or_else(|| panic!("nothing selected on {p:?}"));
            h.key(Key::ArrowDown, Modifiers::NONE);
            assert_ne!(h.app.selected(), Some(first), "arrow key on {p:?}");
            assert!(h.app.detail.as_ref().unwrap().data.is_some());
        }
        assert_eq!(seen.len(), 19, "{seen:?}");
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
