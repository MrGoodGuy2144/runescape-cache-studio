//! The right-hand side: everything about the selected thing.
use super::work::{Task, camera_for, take, to_texture};
use super::Page;
use super::stage::Stage;
use super::viewer::{Act, Named, Shown, Viewer};
use crate::whole::{Pieces, Whole};
use crate::anim::Motion;
use crate::cache::{Cache, Kind, var_type};
use crate::core::{guess_ext, idx};
use crate::gpu::{Frame, Gpu};
use crate::image2d::Img;
use crate::interface::Interface;
use crate::model::hsl_to_rgb;
use crate::particles::Cloud;
use crate::raster::{Camera, Scene};
use crate::schema::Ty;
use crate::transmog;
use crate::used::page_of;
use anyhow::Result;
use eframe::egui::{self, Color32, RichText, Sense, vec2};
use serde_json::Value;
use rayon::prelude::*;
use std::sync::{Arc, Mutex};

pub struct Line {
    pub depth: usize,
    pub key: String,
    pub value: String,
    pub link: Option<(Page, u32)>,
    pub colour: Option<Color32>,
}
pub struct Data {
    pub title: String,
    pub internal: String,
    pub lines: Vec<Line>,
    pub json: String,
    /// Why there is no 3D view, when one could be expected.
    pub scene: Option<Result<Arc<Scene>>>,
    pub camera: Camera,
    looks: Vec<(String, Vec<u32>)>,
    own: Named,
    act: Option<Act>,
    pub images: Vec<Img>,
    /// The picture a sprite is a piece of.
    pub whole: Option<Whole>,
    pub files: Vec<(u32, Vec<u8>)>,
    /// Where the parts of an interface are, without and with the hidden ones, and which lines tell about each.
    pub parts: Vec<crate::interface::Drawn>,
    pub about: std::collections::HashMap<u32, std::ops::Range<usize>>,
    /// Can be put on.
    pub looks_worn: bool,
    pub wiki: Option<String>,
}
pub struct Detail {
    pub page: Page,
    pub id: u32,
    task: Option<Task<Result<Data>>>,
    pub data: Option<Result<Data>>,
    pub view: View,
    pub viewer: Viewer,
    cache: Arc<Cache>,
    play: bool,
    pub textures: Vec<egui::TextureHandle>,
    pub frame: usize,
    /// Shows the whole picture instead of the piece.
    pub whole: bool,
    pub whole_texture: Option<egui::TextureHandle>,
    pub entry: usize,
    pub find: String,
    /// The part of an interface that was clicked.
    pub part: Option<u32>,
}

/// A 3D view that can be turned with the mouse.
pub struct View {
    pub cam: Camera,
    pub start: Camera,
    shown: Option<Drawn>,
    /// Pictures are drawn on another thread, one at a time, so that the window never waits.
    job: Option<Job>,
    pub spin: bool,
    /// How fast particles are left behind.
    pub drift: [f32; 2],
    /// Drawing time of a moving picture of the size below in seconds. Zero until known.
    cost: f32,
    /// Place in `SIZES`.
    size: usize,
    /// Particles of the last model and movement.
    cloud: Arc<Mutex<Option<Known>>>,
    /// The graphics card, when it draws the pictures.
    card: Option<Arc<Gpu>>,
    /// Seconds between two frames of the window while something moves, on average.
    pace: f32,
    /// Place in `SIZES` for the card. Only gets smaller, until there is another model.
    card_size: usize,
}
/// A finished picture, or what the graphics card needs to draw it.
enum Picture {
    Done(egui::ColorImage, f32),
    Card(Arc<Frame>),
}
enum Held {
    Texture(egui::TextureHandle),
    Card(Arc<Frame>),
}
struct Drawn {
    key: Key,
    aa: usize,
    held: Held,
    /// Kept, so that its address in the key belongs to nothing else.
    _scene: Arc<Scene>,
}
struct Job {
    key: Key,
    aa: usize,
    fast: bool,
    /// Place in `SIZES`, when the time it takes tells something about that.
    size: Option<usize>,
    scene: Arc<Scene>,
    task: Task<Result<Picture>>,
}
struct Known {
    scene: Arc<Scene>,
    anim: Option<u32>,
    cloud: Arc<Cloud>,
}
/// How the 3D view is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum Quality {
    Fast,
    #[default]
    Automatic,
    High,
    Best,
}
impl Quality {
    pub const ALL: [(Self, &str, &str); 4] = [
        (Self::Fast, "Fast", "Half the size while moving, for slow computers"),
        (Self::Automatic, "Automatic", "As sharp as possible while it still moves smoothly"),
        (Self::High, "High", "Always full size, even when that moves less smoothly"),
        (Self::Best, "Best", "Always full size with the smoothest edges; needs a graphics card or a fast computer"),
    ];
    /// The same for the graphics card, where smooth edges cost little: samples for each pixel.
    fn plan_card(self, moving: bool, size: f32) -> (f32, usize) {
        match (self, moving) {
            (Self::Fast, true) => (0.5, 1),
            (Self::Fast, false) => (1.0, 1),
            (Self::Automatic, true) => (size, 4),
            (Self::Best, false) => (1.0, 8),
            _ => (1.0, 4),
        }
    }
    /// Part of the full size, and samples per side of a pixel. `size` is what plays smoothly.
    fn plan(self, moving: bool, size: f32) -> (f32, usize) {
        match (self, moving) {
            (Self::Fast, true) => (0.5, 1),
            (Self::Fast, false) => (1.0, 1),
            (Self::Automatic, true) => (size, 1),
            (Self::High, true) => (1.0, 1),
            (Self::Automatic | Self::High, false) | (Self::Best, true) => (1.0, 2),
            (Self::Best, false) => (1.0, 3),
        }
    }
}
/// Parts of the full width and height for moving pictures.
const SIZES: [f32; 5] = [1.0, 0.85, 0.7, 0.6, 0.5];
/// Seconds a moving picture may take: sixty in a second.
const QUICK: f32 = 0.015;
/// The next size: smaller when it takes too long, bigger only when that surely is quick enough.
fn next_size(now: usize, cost: f32) -> usize {
    // Not all of the work depends on the size, so bigger ones take less time than this says.
    let time = |i: usize| cost * (SIZES[i] / SIZES[now]).powi(2);
    let mut i = now;
    while i + 1 < SIZES.len() && time(i) > QUICK {
        i += 1;
    }
    if i == now && i > 0 && time(i - 1) < QUICK * 0.9 {
        i -= 1; // then it is measured again
    }
    i
}
/// For the graphics card, on all cores: big pictures take a while.
fn to_colours(i: &Img) -> egui::ColorImage {
    let px = i.px.par_chunks_exact(4).with_min_len(4096).map(|p| Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3])).collect();
    egui::ColorImage::new([i.w, i.h], px)
}

/// Everything a picture depends on: camera, size, movement, time, particles, model and backdrop.
type Key = (Camera, [usize; 2], Option<u32>, u32, Option<[f32; 2]>, usize, u32);

const MAX_LINES: usize = 4000;

fn one(c: &Cache, depth: usize, key: String, v: &Value, target: &str, out: &mut Vec<Line>) {
    let mut l = Line { depth, key, value: String::new(), link: None, colour: None };
    match v {
        Value::Bool(b) => l.value = if *b { "yes" } else { "no" }.into(),
        Value::String(s) => l.value = s.clone(),
        Value::Number(n) => {
            let n = n.as_i64().unwrap_or(0);
            l.value = n.to_string();
            match target {
                "" => {}
                "boolean" if n == 0 || n == 1 => l.value = if n == 1 { "yes" } else { "no" }.into(),
                "colour" => l.colour = Some(rgb(n as u16)),
                t if n >= 0 => {
                    let name = c.name_of(t, n);
                    let none = matches!(n, 0xffff | 0xff_ffff | 0x7fff_ffff);
                    if let Some(name) = &name {
                        l.value = if matches!(t, "skill" | "position") { name.clone() } else { format!("{name}  ({n})") };
                    } else if none {
                        l.value = "none".into();
                    }
                    if !none {
                        l.link = if t == "position" && n > 0 { Some(Page::Map) } else { page_of(t) }.map(|p| (p, n as u32));
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
    out.push(l);
}
fn rgb(hsl: u16) -> Color32 {
    let c = hsl_to_rgb(hsl).map(|x| (x * 255.0) as u8);
    Color32::from_rgb(c[0], c[1], c[2])
}
fn walk(c: &Cache, depth: usize, key: &str, v: &Value, ty: Option<&Ty>, out: &mut Vec<Line>) {
    if out.len() >= MAX_LINES {
        return;
    }
    let target = ty.and_then(Ty::target).unwrap_or("");
    let nice = key.replace('_', " ");
    match v {
        Value::Array(a) if a.iter().all(|x| !x.is_object() && !x.is_array()) && a.len() == 1 => one(c, depth, nice, &a[0], target, out),
        Value::Array(a) => {
            out.push(Line { depth, key: nice, value: format!("{} entries", a.len()), link: None, colour: None });
            for (i, x) in a.iter().enumerate() {
                walk(c, depth + 1, &(i + 1).to_string(), x, ty, out);
            }
        }
        Value::Object(m) => {
            // from/to pairs and other short records read better on one line each.
            out.push(Line { depth, key: nice, value: String::new(), link: None, colour: None });
            for (k, x) in m {
                walk(c, depth + 1, k, x, ty.and_then(|t| t.sub(k)), out);
            }
        }
        x => one(c, depth, nice, x, target, out),
    }
}

/// What people look for comes first, unexplained fields last.
fn rank(k: &str) -> usize {
    const TOP: [&str; 12] = ["name", "list_name", "description", "examine", "combat_level", "big_value", "value", "members", "tradeable", "stackable", "reward", "runescore"];
    if let Some(i) = TOP.iter().position(|t| *t == k) {
        return i;
    }
    20 + match k {
        k if k.contains("option") => 1,
        "params" => 3,
        k if ["icon_", "stack_", "cursor", "ground_cursor", "recolour", "retexture"].iter().any(|p| k.starts_with(p)) => 4,
        k if k.contains("unknown") => 5,
        _ => 2,
    }
}

fn load(c: &Cache, page: Page, id: u32) -> Result<Data> {
    let mut d = Data {
        title: String::new(),
        internal: String::new(),
        lines: vec![],
        json: String::new(),
        scene: None,
        looks_worn: false,
        wiki: crate::wiki::of(c, page, id),
        camera: camera_for(c, page, id),
        looks: vec![],
        own: vec![],
        act: None,
        images: vec![],
        whole: None,
        files: vec![],
        parts: vec![],
        about: Default::default(),
    };
    let info = |d: &mut Data, k: &str, v: String| d.lines.push(Line { depth: 0, key: k.into(), value: v, link: None, colour: None });
    match page {
        Page::Data(kind) => {
            let raw = c.config(kind, id)?;
            let list = c.list(kind)?;
            if let Ok(i) = list.binary_search_by_key(&id, |r| r.id) {
                d.title = list[i].title().into();
                d.internal = list[i].internal.clone();
            }
            let nice = c.readable(kind, raw.clone());
            let schema = kind.schema();
            let types = |k: &str| raw.get(k).and_then(|v| v.as_u64()).map_or("", |t| var_type(t as u32));
            let mut fields: Vec<_> = raw.iter().collect();
            fields.sort_by_key(|(k, _)| rank(k));
            for (k, v) in fields {
                match (k.as_str(), v) {
                    ("params", Value::Object(p)) => {
                        d.lines.push(Line { depth: 0, key: "parameters".into(), value: format!("{} entries", p.len()), link: None, colour: None });
                        for (n, v) in p {
                            let pid = n.parse().unwrap_or(0);
                            let name = c.internal("param", pid).unwrap_or_else(|| format!("param {n}"));
                            one(c, 1, name.to_lowercase().replace('_', " "), v, c.param_type(pid), &mut d.lines);
                        }
                    }
                    ("text_values" | "number_values" | "text_list" | "number_list", _) => {
                        let list = v.as_array().or_else(|| v["values"].as_array());
                        let (kt, vt) = (types("key_type"), types("value_type"));
                        for e in list.into_iter().flatten().take(MAX_LINES) {
                            let key = e["key"].as_i64().unwrap_or(0);
                            let name = if kt.is_empty() || kt == "number" { None } else { c.name_of(kt, key) };
                            one(c, 1, name.map_or(key.to_string(), |n| format!("{n} ({key})")), &e["value"], vt, &mut d.lines);
                        }
                    }
                    ("key_type" | "value_type", _) => info(&mut d, &k.replace('_', " "), format!("{} ({v})", types(k))),
                    ("has_big_value", _) => {}
                    (_, Value::String(s)) if s.is_empty() => {}
                    ("big_value", _) => info(&mut d, "value", nice.get("value").map(|v| v.to_string()).unwrap_or_default()),
                    ("name_colour", Value::Number(n)) => {
                        let n = n.as_u64().unwrap_or(0) as u32;
                        let col = Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8);
                        d.lines.push(Line { depth: 0, key: "name colour".into(), value: format!("#{:06x}", n & 0xff_ffff), link: None, colour: Some(col) });
                    }
                    _ => walk(c, 0, k, v, schema.field_ty(k), &mut d.lines),
                }
            }
            if kind == Kind::Item && transmog::has(id) {
                d.lines.insert(0, Line { depth: 0, key: "transmogrification".into(), value: "Show what it turns the player into".into(), link: Some((Page::Transmogs, id)), colour: None });
            }
            d.json = serde_json::to_string_pretty(&nice)?;
            match kind {
                Kind::Item | Kind::Npc | Kind::Object | Kind::Effect => {
                    d.scene = Some(c.config_model(kind, id).map(|m| {
                        let mut s = c.scene(m, 1024);
                        // Creatures may float above the ground or reach into it.
                        if kind == Kind::Npc {
                            s.floor = 0.0;
                        }
                        Arc::new(s)
                    }));
                    d.looks = c.looks(kind, id);
                    d.looks_worn = raw.contains_key("equip_slot") && d.looks.iter().any(|l| l.0.starts_with("Worn"));
                    d.own = c.own_animations(kind, id);
                }
                Kind::Quest | Kind::Achievement => {
                    if let Some(s) = raw.get("sprite").and_then(|v| v.as_u64()) {
                        d.images = c.sprite(s as u32).unwrap_or_default();
                    }
                }
                _ => {}
            }
        }
        Page::Transmogs => {
            let t = transmog::all(c)?.into_iter().find(|t| t.item == id).ok_or_else(|| anyhow::anyhow!("item {id} is not a known transmogrification"))?;
            let item = c.config(Kind::Item, id)?;
            let text = |k: &str| item.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
            d.internal = c.internal("item", id).unwrap_or_default();
            d.title = text("name");
            let link = |key: &str, value: String, to| Line { depth: 0, key: key.into(), value, link: Some(to), colour: None };
            d.lines.push(link("item", format!("{}  ({id})", d.title), (Page::Data(Kind::Item), id)));
            for k in ["examine", "description"] {
                if !text(k).is_empty() {
                    info(&mut d, k, text(k));
                }
            }
            info(&mut d, "category", t.list.into());
            for (k, v) in transmog::notes(&t) {
                info(&mut d, k, v.into());
            }
            let names: Vec<String> = t.things.iter().map(|x| transmog::thing_name(c, *x)).collect();
            for (x, n) in t.things.iter().zip(&names) {
                let (kind, i) = x.place();
                d.lines.push(link("turns into", format!("{n}  ({i})"), (kind.map_or(Page::Models, Page::Data), i)));
            }
            for (k, x) in [("change", t.start), ("change back", t.back)] {
                if let Some(x) = x {
                    info(&mut d, &format!("{k}: animation"), format!("{}  ({})", c.internal("animation", x.player).unwrap_or_default(), x.player));
                    if let Some(e) = x.effect_for(0) {
                        d.lines.push(link(&format!("{k}: effect"), format!("{}  ({e})", c.name_of("effect", e as i64).unwrap_or_default()), (Page::Data(Kind::Effect), e)));
                    }
                }
            }
            let person = super::viewer::person();
            d.scene = Some(transmog::show(c, &t, 0, person, 1024).map(|(s, w)| {
                d.act = Some(Act::new(t, names, person, w));
                Arc::new(s)
            }));
        }
        Page::Models => {
            d.internal = c.internal("model", id).unwrap_or_default();
            let m = c.model(id)?;
            info(&mut d, "triangles", m.triangles().to_string());
            info(&mut d, "corner points", (m.verts.len() - m.emitters.len() * 3).to_string());
            if !m.emitters.is_empty() {
                info(&mut d, "particle sources", m.emitters.len().to_string());
            }
            info(&mut d, "parts", m.parts.len().to_string());
            let (lo, hi) = m.bounds();
            let s: Vec<String> = (0..3).map(|i| format!("{:.2}", (hi[i] - lo[i]) / 512.0)).collect();
            info(&mut d, "size in tiles", s.join(" x "));
            for p in &m.parts {
                let tex = if p.material < 0 { None } else { c.material(p.material as u32).ok().and_then(|m| m.texture) };
                let name = c.internal("material", p.material as u32).unwrap_or_default();
                let value = if p.material < 0 { "plain colours".into() } else { format!("{name}  ({})", p.material) };
                d.lines.push(Line { depth: 0, key: "material".into(), value, link: tex.map(|t| (Page::Textures, t)), colour: None });
            }
            d.scene = Some(Ok(Arc::new(c.scene(m, 1024))));
        }
        Page::Sprites => {
            d.internal = c.internal("sprite", id).unwrap_or_default();
            d.images = c.sprite(id)?;
            d.whole = Pieces::new(c).whole(c, id);
            let n = d.images.len().to_string();
            info(&mut d, "pictures", n);
            if let Some(i) = d.images.first() {
                let s = format!("{} x {} pixels", i.w, i.h);
                info(&mut d, "size", s);
            }
        }
        Page::Interfaces => {
            let i = Interface::new(c, id)?;
            d.title = i.name(&crate::interface::titles(c)?);
            let shown = i.draw(c, false);
            info(&mut d, "size", format!("{} x {} pixels", shown.img.w, shown.img.h));
            info(&mut d, "parts", i.parts.len().to_string());
            if i.bad > 0 {
                info(&mut d, "parts that cannot be read", i.bad.to_string());
            }
            let mut all = vec![shown];
            if i.parts.iter().any(|p| p.hidden) {
                all.push(i.draw(c, true));
            }
            let places: std::collections::HashMap<u32, crate::interface::Area> = all.iter().rev().flat_map(|a| a.places.iter().copied()).collect();
            for p in &i.parts {
                let from = d.lines.len();
                let at = places.get(&p.id).map_or("cannot be seen".into(), |a| format!("{} x {} at {}, {}", a[2] - a[0], a[3] - a[1], a[0], a[1]));
                d.lines.push(Line { depth: 0, key: format!("part {}", p.id), value: format!("{}, {at}{}", p.what.name(), if p.hidden { ", hidden" } else { "" }), link: None, colour: None });
                let mut add = |key: &str, value: String, link, colour| d.lines.push(Line { depth: 1, key: key.into(), value, link, colour });
                if let Some(p) = p.parent {
                    add("inside", format!("part {p}"), None, None);
                }
                if let Some(t) = p.what.text().filter(|t| !t.text.is_empty()) {
                    let rgb = |c: u32| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
                    add("text", t.text.clone(), None, None);
                    add("text colour", format!("#{:06x}", t.colour), None, Some(rgb(t.colour)));
                }
                if let Some(s) = p.what.sprite() {
                    add("sprite", c.name_of("sprite", s as i64).filter(|n| !n.is_empty()).map_or(s.to_string(), |n| format!("{n}  ({s})")), Some((Page::Sprites, s)), None);
                }
                if let Some(m) = p.what.model() {
                    add("model", c.name_of("model", m as i64).filter(|n| !n.is_empty()).map_or(m.to_string(), |n| format!("{n}  ({m})")), Some((Page::Models, m)), None);
                }
                d.about.insert(p.id, from..d.lines.len());
            }
            for a in all {
                d.images.push(a.img.clone());
                d.parts.push(a);
            }
        }
        Page::Textures => {
            let i = c.texture(id, 2048)?;
            info(&mut d, "size", format!("{} x {} pixels", i.w, i.h));
            d.images = vec![i];
        }
        Page::Sounds | Page::Music => {
            let index = if page == Page::Music { idx::MUSIC } else { idx::SOUNDS };
            d.internal = c.internal(if page == Page::Music { "music" } else { "sound" }, id).unwrap_or_default();
            if page == Page::Music {
                d.title = c.tracks().ok().and_then(|t| t.into_iter().find(|r| r.id == id)).map(|r| r.name).unwrap_or_default();
            }
            info(&mut d, "file", format!("{index} / {id}"));
            if let Some(f) = c.table(index)?.files.get(&id) {
                info(&mut d, "version", f.version.to_string());
            }
        }
        Page::Files(index) => {
            let t = c.table(index)?;
            if let Some(f) = t.files.get(&id) {
                info(&mut d, "checksum", format!("{:08x}", f.crc));
                info(&mut d, "version", f.version.to_string());
                info(&mut d, "stored size", format!("{} bytes", f.packed));
                info(&mut d, "unpacked size", format!("{} bytes", f.unpacked));
            }
            d.files = c.entries(index, id)?.to_vec();
        }
        _ => {}
    }
    if d.title.is_empty() {
        d.title = if d.internal.is_empty() { format!("{} {id}", page.single()) } else { d.internal.clone() };
    }
    Ok(d)
}

impl Detail {
    pub fn new(ctx: &egui::Context, cache: Arc<Cache>, page: Page, id: u32, play: bool) -> Self {
        let c = cache.clone();
        let task = Task::new(ctx, move || load(&c, page, id));
        Self {
            page,
            id,
            task: Some(task),
            data: None,
            view: View::new(),
            viewer: Viewer::default(),
            cache,
            play,
            textures: vec![],
            frame: 0,
            whole: false,
            whole_texture: None,
            entry: 0,
            find: String::new(),
            part: None,
        }
    }
    pub fn busy(&self) -> bool {
        self.task.is_some() || self.viewer.busy() || self.view.busy()
    }
    pub fn update(&mut self, ctx: &egui::Context) {
        self.viewer.update();
        self.view.update(ctx);
        if let Some(mut r) = take(&mut self.task) {
            if let Ok(d) = &mut r {
                if let Some(Ok(s)) = &d.scene {
                    self.viewer = Viewer::new(ctx, &self.cache, s.clone(), std::mem::take(&mut d.looks), std::mem::take(&mut d.own), self.play);
                    self.viewer.act = d.act.take();
                }
                self.view.cam = d.camera;
                self.view.start = d.camera;
                self.textures = d.images.iter().take(512).map(|i| to_texture(ctx, "sprite", i)).collect();
            }
            self.data = Some(r);
        }
    }
}

/// Tells all 3D views which card to use, if any.
pub fn set_card(ctx: &egui::Context, card: Option<Arc<Gpu>>) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("graphics card"), card));
}
fn card(ctx: &egui::Context) -> Option<Arc<Gpu>> {
    ctx.data(|d| d.get_temp::<Option<Arc<Gpu>>>(egui::Id::unique("graphics card"))).flatten().filter(|c| c.works())
}

impl View {
    pub fn new() -> Self {
        View { cam: Camera::default(), start: Camera::default(), shown: None, job: None, spin: false, drift: [0.0; 2], cost: 0.0, size: 0, cloud: Default::default(), card: None, pace: 0.0, card_size: 0 }
    }
    /// True while a picture is missing. Moving ones are never finished.
    pub fn busy(&self) -> bool {
        self.job.as_ref().is_some_and(|j| !j.fast || self.shown.is_none())
    }
    /// Time of the movement in the picture that is seen now.
    #[cfg(test)]
    pub fn moment(&self) -> Option<u32> {
        self.shown.as_ref().map(|s| s.key.3)
    }
    /// Takes a finished picture. Call once per frame.
    pub fn update(&mut self, ctx: &egui::Context) {
        let Some(r) = self.job.as_ref().and_then(|j| j.task.poll()) else { return };
        let Some(Job { key, aa, size, scene, .. }) = self.job.take() else { return };
        // A model that cannot be drawn leaves an empty place, and is not tried again and again.
        let (c, full) = match r.ok().and_then(|r| r.ok()) {
            Some(Picture::Card(f)) => {
                self.shown = Some(Drawn { key, aa, held: Held::Card(f), _scene: scene });
                return;
            }
            Some(Picture::Done(c, t)) => (c, t),
            None => (egui::ColorImage::filled([1, 1], Color32::TRANSPARENT), 0.0),
        };
        if size == Some(self.size) && full > 0.0 {
            // One slow picture says little: something else may have been busy.
            self.cost = if self.cost == 0.0 { full.min(QUICK) } else { self.cost * 0.8 + full.min(self.cost * 3.0) * 0.2 };
            let to = next_size(self.size, self.cost);
            if to != self.size {
                self.cost *= (SIZES[to] / SIZES[self.size]).powi(2);
                self.size = to;
            }
        }
        match &mut self.shown {
            Some(Drawn { key: k, aa: a, held: Held::Texture(t), _scene: s }) => {
                t.set(c, egui::TextureOptions::LINEAR);
                (*k, *a, *s) = (key, aa, scene);
            }
            _ => self.shown = Some(Drawn { key, aa, held: Held::Texture(ctx.load_texture("view", c, egui::TextureOptions::LINEAR)), _scene: scene }),
        }
    }
    /// `time` belongs to the movement, or without one to the particles.
    #[allow(clippy::too_many_arguments)]
    pub fn ui(&mut self, ui: &mut egui::Ui, s: &Shown, height: f32, anim: Option<Arc<dyn Motion>>, time: f32, particles: bool, playing: bool, quality: Quality, stage: &Stage) {
        let size = vec2(ui.available_width(), height);
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let ppp = ui.pixels_per_point();
        let mut moving = resp.dragged();
        let d = resp.drag_delta();
        if resp.dragged_by(egui::PointerButton::Primary) {
            self.cam.yaw -= d.x * 0.01;
            self.cam.pitch = (self.cam.pitch + d.y * 0.01).clamp(-1.57, 1.57 + std::f32::consts::TAU);
            self.spin = false;
        } else if moving {
            self.cam.pan[0] += d.x / size.x;
            self.cam.pan[1] += d.y / size.y;
        }
        if resp.hovered() {
            let s = ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta)).y;
            if s != 0.0 {
                self.cam.zoom = (self.cam.zoom * (s * 0.004).exp()).clamp(0.2, 12.0);
                moving = true;
            }
        }
        if resp.double_clicked() {
            let Camera { textures, wire, aim, ground, wide, .. } = self.cam;
            self.cam = Camera { textures, wire, aim, ground, wide, ..self.start };
        }
        if self.spin {
            self.cam.yaw = (self.cam.yaw + ui.input(|i| i.stable_dt.min(0.1)) * 0.7) % std::f32::consts::TAU;
            moving = true;
            ui.ctx().request_repaint();
        }
        // A big window on a slow computer: draw smaller while something moves.
        let fast = moving || playing;
        let card = card(ui.ctx());
        if card.is_some() != self.card.is_some() {
            (self.shown, self.job) = (None, None);
        }
        self.card = card;
        if self.shown.as_ref().is_some_and(|d| !Arc::ptr_eq(&d._scene, &s.scene)) {
            (self.pace, self.card_size) = (0.0, 0);
        }
        if self.card.is_some() && playing {
            // Short stops say nothing, being slow all the time does.
            let dt = ui.input(|i| i.unstable_dt).min(0.1);
            self.pace = if self.pace == 0.0 { 0.016 } else { self.pace * 0.96 + dt * 0.04 };
            if self.pace > 0.03 && quality == Quality::Automatic && self.card_size + 1 < SIZES.len() {
                (self.pace, self.card_size) = (0.016, self.card_size + 1);
            }
        }
        // Lines only are drawn by the processor.
        let on_card = self.card.is_some() && !self.cam.wire;
        let (k, aa) = if on_card { quality.plan_card(fast, SIZES[self.card_size]) } else { quality.plan(fast, SIZES[self.size]) };
        let px = [size.x * ppp * k, size.y * ppp * k].map(|v| (v as usize).clamp(1, 2400));
        let when = if anim.is_some() || particles { time.to_bits() } else { 0 };
        let key: Key = (self.cam, px, anim.as_ref().map(|a| a.key()), when, particles.then_some(self.drift), Arc::as_ptr(&s.scene) as usize, stage.version);
        // A fine picture nobody wants any more must not hold up moving ones.
        if fast && self.job.as_ref().is_some_and(|j| !j.fast) {
            self.job = None;
        }
        if self.job.is_none() && !self.shown.as_ref().is_some_and(|s| s.key == key && s.aa >= aa) {
            let drift = self.drift;
            let (s, cam, around, cloud) = (s.clone(), self.cam, stage.backdrop.clone(), self.cloud.clone());
            let scene = s.scene.clone();
            let task = Task::new(ui.ctx(), move || {
                let dots = if particles {
                    let mut known = cloud.lock().unwrap_or_else(|e| e.into_inner());
                    let same = |k: &Known| Arc::ptr_eq(&k.scene, &s.scene) && k.anim == anim.as_ref().map(|a| a.key());
                    if !known.as_ref().is_some_and(same) {
                        let new = Cloud::new(&s.scene, anim.as_deref().map(|a| (a, &*s.rest)));
                        *known = Some(Known { scene: s.scene.clone(), anim: anim.as_ref().map(|a| a.key()), cloud: Arc::new(new) });
                    }
                    let c = known.as_ref().map(|k| k.cloud.clone());
                    drop(known);
                    c.map(|c| c.at(time, drift)).unwrap_or_default()
                } else {
                    vec![]
                };
                let begin = crate::sys::Instant::now();
                let pose = anim.as_ref().map(|a| a.pose(&s.scene.model, &s.rest, time));
                if on_card {
                    return Ok(Picture::Card(Arc::new(Frame::new(s.scene.clone(), crate::gpu::within(px), cam, aa as i32, pose.as_deref(), &dots, around.as_ref().clone()))));
                }
                let mut img = s.scene.render_posed(px[0], px[1], &cam, aa, pose.as_deref(), &dots);
                around.paint_blocks(&mut img, &s.scene, &cam, if fast && quality != Quality::Best { 2 } else { 1 });
                let c = to_colours(&img);
                Ok(Picture::Done(c, begin.elapsed().as_secs_f32()))
            });
            let size = (fast && !on_card && quality == Quality::Automatic).then_some(self.size);
            self.job = Some(Job { key, aa, fast, size, scene, task });
        }
        // The thread asks for the next frame itself when it is done.
        if playing || moving {
            // The card keeps up with the screen, whatever its rate is.
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(if on_card { 0 } else { 16 }));
        }
        ui.painter().rect_filled(rect, 8.0, ui.visuals().extreme_bg_color);
        match (self.shown.as_ref().map(|s| &s.held), &self.card) {
            (Some(Held::Texture(t)), _) => {
                let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                ui.painter().image(t.id(), rect, uv, Color32::WHITE);
            }
            (Some(Held::Card(f)), Some(card)) => {
                let (f, card, ctx) = (f.clone(), card.clone(), ui.ctx().clone());
                let paint = eframe::egui_glow::CallbackFn::new(move |info, painter| {
                    let v = info.viewport_in_pixels();
                    card.paint(painter.gl(), &f, [v.left_px, v.from_bottom_px, v.width_px, v.height_px]);
                    if !card.works() {
                        ctx.request_repaint();
                    }
                });
                ui.painter().add(egui::PaintCallback { rect, callback: Arc::new(paint) });
            }
            _ => {}
        }
        resp.on_hover_text("Drag to turn, right-drag to move, scroll to zoom, double-click to reset");
    }
}

/// The table of properties. Returns a followed link.
pub fn lines(ui: &mut egui::Ui, lines: &[Line], find: &str) -> Option<(Page, u32)> {
    let mut go = None;
    let find = find.to_lowercase();
    let hit: Vec<&Line> = lines.iter().filter(|l| find.is_empty() || l.key.to_lowercase().contains(&find) || l.value.to_lowercase().contains(&find)).collect();
    let row = 22.0;
    egui::ScrollArea::vertical().id_salt("lines").auto_shrink([false, false]).show_rows(ui, row, hit.len(), |ui, range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let key_w = (ui.available_width() * 0.42).min(260.0);
        for i in range {
            let l = hit[i];
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row), Sense::click());
            if i % 2 == 0 {
                ui.painter().rect_filled(r, 3.0, ui.visuals().faint_bg_color);
            }
            let indent = 8.0 + l.depth as f32 * 14.0;
            let cell = |x: f32, w: f32| egui::Rect::from_min_size(egui::pos2(r.left() + x, r.top()), vec2(w.max(1.0), row));
            let weak = ui.visuals().weak_text_color();
            let mut left = ui.new_child(egui::UiBuilder::new().max_rect(cell(indent, key_w - indent - 6.0)).layout(egui::Layout::left_to_right(egui::Align::Center)));
            left.add(egui::Label::new(RichText::new(&l.key).color(weak)).truncate());
            let mut x = key_w;
            if let Some(c) = l.colour {
                ui.painter().rect_filled(egui::Rect::from_center_size(egui::pos2(r.left() + x + 7.0, r.center().y), vec2(14.0, 14.0)), 3.0, c);
                x += 20.0;
            }
            let mut right = ui.new_child(egui::UiBuilder::new().max_rect(cell(x, r.width() - x - 4.0)).layout(egui::Layout::left_to_right(egui::Align::Center)));
            let text = l.value.lines().next().unwrap_or("");
            match l.link {
                Some(to) => {
                    let lab = egui::Label::new(RichText::new(text).color(super::accent(ui))).truncate().sense(Sense::click());
                    if right.add(lab).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        go = Some(to);
                    }
                }
                None => {
                    right.add(egui::Label::new(text).truncate());
                }
            }
            resp.context_menu(|ui| {
                if ui.button("Copy value").clicked() {
                    ui.ctx().copy_text(l.value.clone());
                }
            });
        }
    });
    go
}

pub fn hex(d: &[u8]) -> String {
    let mut s = String::new();
    for (i, c) in d.chunks(16).take(512).enumerate() {
        s += &format!("{:06x}  ", i * 16);
        for k in 0..16 {
            s += &c.get(k).map_or("   ".into(), |b| format!("{b:02x} "));
        }
        s.push(' ');
        s.extend(c.iter().map(|b| if (32..127).contains(b) { *b as char } else { '.' }));
        s.push('\n');
    }
    if d.len() > 8192 {
        s += &format!("... {} more bytes", d.len() - 8192);
    }
    s
}
pub fn entry_label(id: u32, d: &[u8]) -> String {
    format!("{id}  .{}  {} bytes", guess_ext(d), d.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sizes_stay_calm() {
        assert_eq!(next_size(0, 0.01), 0);
        let slow = next_size(0, 0.04);
        assert!(SIZES[slow] * SIZES[slow] * 0.04 <= QUICK);
        // Small changes do not make it jump to and fro.
        let now = 0.04 * SIZES[slow] * SIZES[slow];
        assert_eq!(next_size(slow, now * 0.95), slow);
        assert_eq!(next_size(slow, 0.002), slow - 1);
        assert_eq!(next_size(0, 9.0), SIZES.len() - 1);
    }
    #[test]
    fn better_is_never_coarser() {
        let cost = |q: Quality, moving| {
            let (k, aa) = q.plan(moving, 0.6);
            k * aa as f32
        };
        for moving in [false, true] {
            assert!(Quality::ALL.windows(2).all(|w| cost(w[0].0, moving) <= cost(w[1].0, moving)));
            let card = |q: Quality| {
                let (k, n) = q.plan_card(moving, 0.6);
                k * k * n as f32
            };
            assert!(Quality::ALL.windows(2).all(|w| card(w[0].0) <= card(w[1].0)));
        }
    }
}
