//! The right-hand side: everything about the selected thing.
use super::work::{Task, camera_for, take, to_texture};
use super::Page;
use crate::cache::{Cache, Kind, var_type};
use crate::core::{guess_ext, idx};
use crate::image2d::Img;
use crate::model::hsl_to_rgb;
use crate::raster::{Camera, Scene};
use crate::schema::Ty;
use anyhow::Result;
use eframe::egui::{self, Color32, RichText, Sense, vec2};
use serde_json::Value;
use std::sync::Arc;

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
    pub images: Vec<Img>,
    pub files: Vec<(u32, Vec<u8>)>,
}
pub struct Detail {
    pub page: Page,
    pub id: u32,
    task: Option<Task<Result<Data>>>,
    pub data: Option<Result<Data>>,
    pub view: View,
    pub textures: Vec<egui::TextureHandle>,
    pub frame: usize,
    pub entry: usize,
    pub find: String,
}

/// A 3D view that can be turned with the mouse.
pub struct View {
    pub cam: Camera,
    start: Camera,
    shown: Option<(Camera, [usize; 2], usize, egui::TextureHandle)>,
    pub spin: bool,
}

const MAX_LINES: usize = 4000;

pub fn page_of(target: &str) -> Option<Page> {
    Some(match target {
        "model" => Page::Models,
        "sprite" => Page::Sprites,
        "sound" => Page::Sounds,
        "music" => Page::Music,
        t => Page::Data(Kind::from_target(t)?),
    })
}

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
                        l.link = page_of(t).map(|p| (p, n as u32));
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
        camera: camera_for(c, page, id),
        images: vec![],
        files: vec![],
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
            d.json = serde_json::to_string_pretty(&nice)?;
            match kind {
                Kind::Item | Kind::Npc | Kind::Object | Kind::Effect => {
                    d.scene = Some(c.config_model(kind, id).map(|m| Arc::new(c.scene(m, 512))));
                }
                Kind::Quest | Kind::Achievement => {
                    if let Some(s) = raw.get("sprite").and_then(|v| v.as_u64()) {
                        d.images = c.sprite(s as u32).unwrap_or_default();
                    }
                }
                _ => {}
            }
        }
        Page::Models => {
            d.internal = c.internal("model", id).unwrap_or_default();
            let m = c.model(id)?;
            info(&mut d, "triangles", m.triangles().to_string());
            info(&mut d, "corner points", m.verts.len().to_string());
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
            d.scene = Some(Ok(Arc::new(c.scene(m, 512))));
        }
        Page::Sprites => {
            d.internal = c.internal("sprite", id).unwrap_or_default();
            d.images = c.sprite(id)?;
            let n = d.images.len().to_string();
            info(&mut d, "pictures", n);
            if let Some(i) = d.images.first() {
                let s = format!("{} x {} pixels", i.w, i.h);
                info(&mut d, "size", s);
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
    pub fn new(ctx: &egui::Context, cache: Arc<Cache>, page: Page, id: u32) -> Self {
        let task = Task::new(ctx, move || load(&cache, page, id));
        Self {
            page,
            id,
            task: Some(task),
            data: None,
            view: View { cam: Camera::default(), start: Camera::default(), shown: None, spin: false },
            textures: vec![],
            frame: 0,
            entry: 0,
            find: String::new(),
        }
    }
    pub fn busy(&self) -> bool {
        self.task.is_some()
    }
    pub fn update(&mut self, ctx: &egui::Context) {
        if let Some(r) = take(&mut self.task) {
            if let Ok(d) = &r {
                self.view.cam = d.camera;
                self.view.start = d.camera;
                self.textures = d.images.iter().take(512).map(|i| to_texture(ctx, "sprite", i)).collect();
            }
            self.data = Some(r);
        }
    }
}

impl View {
    pub fn ui(&mut self, ui: &mut egui::Ui, scene: &Scene, height: f32) {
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
            self.cam = Camera { textures: self.cam.textures, wire: self.cam.wire, ..self.start };
        }
        if self.spin {
            self.cam.yaw = (self.cam.yaw + ui.input(|i| i.stable_dt.min(0.1)) * 0.7) % std::f32::consts::TAU;
            moving = true;
            ui.ctx().request_repaint();
        }
        let px = [(size.x * ppp) as usize, (size.y * ppp) as usize].map(|v| v.clamp(1, 2400));
        let aa = if moving { 1 } else { 2 };
        let same = self.shown.as_ref().is_some_and(|s| s.0 == self.cam && s.1 == px && s.2 >= aa);
        if !same {
            let img = scene.render(px[0], px[1], &self.cam, aa);
            let c = egui::ColorImage::from_rgba_unmultiplied([img.w, img.h], &img.px);
            match &mut self.shown {
                Some(s) => {
                    s.3.set(c, egui::TextureOptions::LINEAR);
                    (s.0, s.1, s.2) = (self.cam, px, aa);
                }
                None => self.shown = Some((self.cam, px, aa, ui.ctx().load_texture("view", c, egui::TextureOptions::LINEAR))),
            }
            if aa == 1 {
                ui.ctx().request_repaint(); // draw it smooth once the movement stops
            }
        }
        ui.painter().rect_filled(rect, 8.0, ui.visuals().extreme_bg_color);
        if let Some(s) = &self.shown {
            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            ui.painter().image(s.3.id(), rect, uv, Color32::WHITE);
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
