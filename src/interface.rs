//! The windows, menus and bars of the game, put together from their parts as the game does.
use crate::cache::{Cache, Row, plain};
use crate::core::{Reader, cp1252, idx};
use crate::image2d::Img;
use crate::raster::Camera;
use anyhow::{Context, Result, anyhow, bail, ensure};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Picture {
    pub sprite: Option<u32>,
    /// 65536 is once round.
    pub angle: u16,
    pub tiled: bool,
    /// 0 is solid, 255 cannot be seen.
    pub clear: u8,
    pub flip: [bool; 2],
    pub colour: u32,
}
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Text {
    pub font: Option<u32>,
    pub text: String,
    pub line: u8,
    /// 0 at the start, 1 in the middle, 2 at the end.
    pub align: [u8; 2],
    pub shadow: bool,
    pub colour: u32,
    pub clear: u8,
}
#[derive(Clone, Debug, PartialEq)]
pub enum What {
    /// Holds other parts, and can be larger inside.
    Layer([u16; 2]),
    Box { colour: u32, filled: bool, clear: u8 },
    Text(Text),
    Picture(Picture),
    Model { id: Option<u32>, turn: [u16; 3], animation: Option<u32> },
    Line { width: u8, colour: u32, rising: bool },
    Button(Picture, Text),
    Check(Picture, Text),
    Other(u8),
}
impl What {
    pub fn name(&self) -> &'static str {
        match self {
            What::Layer(_) => "group",
            What::Box { .. } => "box",
            What::Text(_) => "text",
            What::Picture(_) => "picture",
            What::Model { .. } => "3D model",
            What::Line { .. } => "line",
            What::Button(..) => "button",
            What::Check(..) => "check box",
            What::Other(11) => "panel",
            What::Other(15) => "grid",
            What::Other(16) => "choice list",
            What::Other(_) => "control",
        }
    }
    pub fn sprite(&self) -> Option<u32> {
        match self {
            What::Picture(p) | What::Button(p, _) | What::Check(p, _) => p.sprite,
            _ => None,
        }
    }
    pub fn text(&self) -> Option<&Text> {
        match self {
            What::Text(t) | What::Button(_, t) | What::Check(_, t) => Some(t),
            _ => None,
        }
    }
    pub fn model(&self) -> Option<u32> {
        if let What::Model { id, .. } = self { *id } else { None }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub id: u32,
    pub parent: Option<u32>,
    pub hidden: bool,
    at: [i16; 2],
    size: [u16; 2],
    size_modes: [u8; 2],
    at_modes: [u8; 2],
    aspect: [u16; 2],
    pub what: What,
}

fn id(v: i32) -> Option<u32> {
    u32::try_from(v).ok()
}
fn var(r: &mut Reader) -> Result<Option<u32>> {
    Ok(Some(r.var32()?).filter(|v| *v != 0x7fff))
}
fn picture(r: &mut Reader, version: i32) -> Result<Picture> {
    let sprite = id(r.u32()? as i32);
    let (angle, flags, clear) = (r.u16()?, r.u8()?, r.u8()?);
    r.take(5)?; // border and shadow
    let flip = [r.u8()? != 0, r.u8()? != 0];
    let p = Picture { sprite, angle, tiled: flags & 1 != 0, clear, flip: [flip[1], flip[0]], colour: r.u32()? & 0xff_ffff };
    if version >= 3 {
        r.u8()?;
    }
    Ok(p)
}
fn text(r: &mut Reader, version: i32) -> Result<Text> {
    let font = var(r)?;
    if version >= 2 {
        r.u8()?;
    }
    let text = r.string()?;
    let t = Text { font, text, line: r.u8()?, align: [r.u8()?, r.u8()?], shadow: r.u8()? != 0, colour: r.u32()? & 0xff_ffff, clear: r.u8()? };
    if version >= 0 {
        r.u8()?;
    }
    Ok(t)
}
fn part(number: u32, d: &[u8]) -> Result<Part> {
    let mut r = Reader::new(d);
    let version = match r.u8()? {
        255 => -1,
        v => v as i32,
    };
    ensure!(version <= 11, "unknown version {version}");
    let mut kind = r.u8()?;
    if kind & 0x80 != 0 {
        kind &= 0x7f;
        r.string()?;
    }
    r.u16()?;
    let at = [r.u16()? as i16, r.u16()? as i16];
    let size = [r.u16()?, r.u16()?];
    let size_modes = [r.u8()?, r.u8()?];
    let at_modes = [r.u8()?, r.u8()?];
    let parent = Some(r.u16()?).filter(|p| *p != 0xffff).map(u32::from);
    let hidden = r.u8()? & 1 != 0;
    let mut aspect = [0; 2];
    let what = match kind {
        0 => What::Layer([r.u16()?, r.u16()?]),
        3 => What::Box { colour: r.u32()? & 0xff_ffff, filled: r.u8()? != 0, clear: r.u8()? },
        4 => What::Text(text(&mut r, version)?),
        5 => What::Picture(picture(&mut r, version)?),
        6 => {
            let id = var(&mut r)?;
            let f = r.u8()?;
            let mut turn = [0; 3];
            if f & 3 != 0 {
                r.take(if f & 1 != 0 { 4 } else { 6 })?;
                turn = [r.u16()?, r.u16()?, r.u16()?];
                r.u16()?;
            }
            let animation = var(&mut r)?;
            for i in 0..2 {
                if size_modes[i] != 0 {
                    aspect[i] = r.u16()?;
                }
            }
            What::Model { id, turn, animation }
        }
        9 => What::Line { width: r.u8()?, colour: r.u32()? & 0xff_ffff, rising: r.u8()? != 0 },
        // The newer controls; what they do is of no use for a picture.
        10 | 12 => {
            r.take(if kind == 10 { 10 } else { 5 })?;
            r.u32()?;
            let p = picture(&mut r, version)?;
            r.take(4)?;
            let t = text(&mut r, version)?;
            if kind == 10 { What::Button(p, t) } else { What::Check(p, t) }
        }
        k => What::Other(k),
    };
    Ok(Part { id: number, parent, hidden, at, size, size_modes, at_modes, aspect, what })
}

pub struct Interface {
    pub id: u32,
    pub parts: Vec<Part>,
    /// Parts that could not be read.
    pub bad: usize,
}
/// Left, top, right and bottom.
pub type Area = [i32; 4];

fn cut(a: Area, b: Area) -> Area {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}

impl Interface {
    pub fn new(c: &Cache, id: u32) -> Result<Self> {
        Self::read(id, &c.entries(idx::INTERFACES, id)?)
    }
    /// Without keeping its file for later.
    pub fn once(c: &Cache, id: u32) -> Result<Self> {
        Self::read(id, &c.entries_once(idx::INTERFACES, id)?)
    }
    fn read(id: u32, list: &[(u32, Vec<u8>)]) -> Result<Self> {
        let all: Vec<_> = list.iter().map(|(n, d)| part(*n, d)).collect();
        let bad = all.iter().filter(|p| p.is_err()).count();
        if bad == all.len() {
            bail!("this interface cannot be read: {:#}", all.into_iter().find_map(|p| p.err()).unwrap_or_else(|| anyhow!("it is empty")));
        }
        Ok(Self { id, parts: all.into_iter().flatten().collect(), bad })
    }
    /// The texts in it, without colour codes.
    pub fn texts(&self) -> impl Iterator<Item = String> {
        self.parts.iter().filter_map(|p| p.what.text()).map(|t| plain(&t.text.replace("<br>", " ")).trim().to_string()).filter(|t| t.chars().filter(|c| c.is_alphabetic()).count() > 2)
    }
    /// The first heading in it, or else the first text.
    pub fn name(&self, titles: &BTreeMap<u32, bool>) -> String {
        let clean = |t: &Text| plain(&t.text.replace("<br>", " ")).trim().to_string();
        let texts: Vec<String> = self.texts().collect();
        let title = self.parts.iter().filter_map(|p| p.what.text()).filter(|t| t.font.is_some_and(|f| titles.get(&f) == Some(&true))).map(clean).find(|t| texts.contains(t));
        title.or(texts.first().cloned()).unwrap_or_default().chars().take(60).collect()
    }
    /// How large it is by itself. Some fill the window of the game, whatever its size.
    fn size(&self) -> [i32; 2] {
        let mut s = [0; 2];
        for p in self.parts.iter().filter(|p| p.parent.is_none()) {
            for i in 0..2 {
                let want = match (p.size_modes[i], p.at_modes[i]) {
                    (0, 0) => p.at[i].max(0) as i32 + p.size[i] as i32,
                    (0, 1) => p.size[i] as i32 + 2 * (p.at[i] as i32).abs(),
                    (0, 2) => p.size[i] as i32 + (p.at[i] as i32).max(0),
                    (0, _) => p.size[i] as i32,
                    _ => [800, 600][i],
                };
                s[i] = s[i].max(want);
            }
        }
        [0, 1].map(|i| if s[i] < 8 { [800, 600][i] } else { s[i].min(2048) })
    }
    /// Where each part is and what can be seen of it, in the order they are drawn.
    fn layout(&self, size: [i32; 2], hidden: bool) -> Vec<(usize, Area, Area)> {
        let mut of: HashMap<Option<u32>, Vec<usize>> = HashMap::new();
        for (i, p) in self.parts.iter().enumerate() {
            of.entry(p.parent).or_default().push(i);
        }
        let mut out = vec![];
        self.place(&of, None, [0, 0, size[0], size[1]], size, [0, 0, size[0], size[1]], hidden, 0, &mut out);
        out
    }
    #[allow(clippy::too_many_arguments)]
    fn place(&self, of: &HashMap<Option<u32>, Vec<usize>>, parent: Option<u32>, room: Area, inside: [i32; 2], seen: Area, hidden: bool, depth: usize, out: &mut Vec<(usize, Area, Area)>) {
        // Damaged files could hold a part in itself.
        if depth > 40 {
            return;
        }
        for i in of.get(&parent).into_iter().flatten() {
            let p = &self.parts[*i];
            if p.hidden && !hidden {
                continue;
            }
            let share = |v: i32, k: usize| ((inside[k] as i64 * v as i64) >> 14) as i32;
            let mut s = [0, 1].map(|k| {
                let v = p.size[k] as i32;
                match p.size_modes[k] {
                    1 => inside[k] - v,
                    2 => share(v, k),
                    _ => v,
                }
            });
            // As wide or high as the other side asks for.
            for k in 0..2 {
                if p.size_modes[k] == 4 && p.aspect[1 - k] > 0 {
                    s[k] = s[1 - k] * p.aspect[k] as i32 / p.aspect[1 - k] as i32;
                }
            }
            let at = [0, 1].map(|k| {
                let v = p.at[k] as i32;
                let free = inside[k] - s[k];
                room[k] + match p.at_modes[k] {
                    0 => v,
                    1 => free / 2 + v,
                    2 => free - v,
                    3 => share(v, k),
                    4 => free / 2 + share(v, k),
                    _ => free - share(v, k),
                }
            });
            let area = [at[0], at[1], at[0] + s[0].max(0), at[1] + s[1].max(0)];
            let see = cut(area, seen);
            out.push((*i, area, see));
            let inner = match p.what {
                What::Layer(more) => [0, 1].map(|k| if more[k] > 0 { more[k] as i32 } else { s[k] }),
                _ => s,
            };
            self.place(of, Some(p.id), area, inner, see, hidden, depth + 1, out);
        }
    }

    pub fn draw(&self, c: &Cache, hidden: bool) -> Drawn {
        let [w, h] = self.size();
        let list = self.layout([w, h], hidden);
        let mut on = Canvas { img: Img::new(w as usize, h as usize) };
        // Models take the most time, so they are drawn at the same time and put in their place later.
        let models: HashMap<usize, Img> = list
            .par_iter()
            .filter_map(|(i, a, see)| {
                let What::Model { id: Some(m), turn, .. } = self.parts[*i].what else { return None };
                let (w, h) = ((a[2] - a[0]) as usize, (a[3] - a[1]) as usize);
                if see[2] <= see[0] || see[3] <= see[1] || w < 2 || h < 2 || w > 2048 || h > 2048 {
                    return None;
                }
                let [pitch, yaw, roll] = turn.map(|t| t as f32 * std::f32::consts::TAU / 2048.0);
                let pitch = if pitch > std::f32::consts::PI { pitch - std::f32::consts::TAU } else { pitch };
                Some((*i, c.scene(c.model(m).ok()?, 128).render(w, h, &Camera { pitch, yaw, roll, ..Default::default() }, 2)))
            })
            .collect();
        let mut sprites: HashMap<u32, Option<Img>> = HashMap::new();
        for (i, area, see) in &list {
            if see[2] <= see[0] || see[3] <= see[1] {
                // Lines and pictures without a size of their own still have none.
                continue;
            }
            match &self.parts[*i].what {
                What::Box { colour, filled, clear } => on.rect(*area, *see, *colour, *filled, *clear),
                What::Line { width, colour, rising } => on.line(*area, *see, *width, *colour, *rising),
                What::Text(t) => on.text(c, *area, *see, t),
                What::Picture(p) => on.picture(c, &mut sprites, *area, *see, p),
                What::Model { .. } => {
                    if let Some(m) = models.get(i) {
                        on.copy(m, [area[0], area[1]], *see);
                    }
                }
                What::Button(p, t) | What::Check(p, t) => {
                    let check = matches!(self.parts[*i].what, What::Check(..));
                    let mut area = *area;
                    if p.sprite.is_some() {
                        on.picture(c, &mut sprites, area, *see, p);
                    } else {
                        // The game takes the look from its settings; this is a plain one.
                        let b = if check { [area[0], area[1], (area[0] + area[3] - area[1]).min(area[2]), area[3]] } else { area };
                        on.rect(b, *see, 0x1c_2a33, true, 20);
                        on.rect(b, *see, 0x8a_7a4c, false, 0);
                    }
                    if check {
                        area[0] += area[3] - area[1] + 4;
                    }
                    on.text(c, area, *see, t);
                }
                What::Other(16) => on.rect(*area, *see, 0x8a_7a4c, false, 0),
                What::Layer(_) | What::Other(_) => {}
            }
        }
        Drawn { img: on.img, places: list.into_iter().map(|(i, _, see)| (self.parts[i].id, see)).filter(|(_, s)| s[2] > s[0] && s[3] > s[1]).collect() }
    }
}
/// A finished picture, and where the parts are on it.
pub struct Drawn {
    pub img: Img,
    pub places: Vec<(u32, Area)>,
}
impl Drawn {
    /// The parts below a point, the one on top first.
    pub fn at(&self, x: i32, y: i32) -> Vec<u32> {
        let mut v: Vec<_> = self.places.iter().enumerate().filter(|(_, (_, a))| x >= a[0] && y >= a[1] && x < a[2] && y < a[3]).collect();
        // Large invisible groups lie on top of many others: small things are meant.
        v.sort_by_key(|(i, (_, a))| ((a[2] - a[0]) as i64 * (a[3] - a[1]) as i64, std::cmp::Reverse(*i)));
        v.into_iter().map(|x| x.1.0).collect()
    }
}

struct Canvas {
    img: Img,
}
impl Canvas {
    fn dot(&mut self, x: i32, y: i32, rgb: [u8; 3], a: u32) {
        let i = (y as usize * self.img.w + x as usize) * 4;
        let p = &mut self.img.px[i..i + 4];
        if a == 0 {
            return;
        }
        // What is drawn on can be see-through itself.
        let under = p[3] as u32 * (255 - a) / 255;
        let all = a + under;
        (0..3).for_each(|k| p[k] = ((rgb[k] as u32 * a + p[k] as u32 * under) / all) as u8);
        p[3] = all.min(255) as u8;
    }
    fn rect(&mut self, a: Area, see: Area, colour: u32, filled: bool, clear: u8) {
        let s = cut(a, see);
        for y in s[1]..s[3] {
            for x in s[0]..s[2] {
                if filled || x == a[0] || y == a[1] || x == a[2] - 1 || y == a[3] - 1 {
                    self.dot(x, y, rgb(colour), 255 - clear as u32);
                }
            }
        }
    }
    fn line(&mut self, a: Area, see: Area, width: u8, colour: u32, rising: bool) {
        let (w, h) = (a[2] - a[0], a[3] - a[1]);
        let (y0, y1) = if rising { (h - 1, 0) } else { (0, h - 1) };
        let n = w.max(h).max(1);
        let wide = width.max(1) as i32;
        for i in 0..n {
            let (x, y) = (a[0] + (w - 1) * i / n.max(2).saturating_sub(1), a[1] + y0 + (y1 - y0) * i / n.max(2).saturating_sub(1));
            for k in 0..wide {
                let (x, y) = if w >= h { (x, y + k - wide / 2) } else { (x + k - wide / 2, y) };
                // Straight lines are only one pixel high as parts.
                if x >= see[0] && x < see[2].max(see[0] + 1) && y >= see[1] - wide / 2 && y < see[3] + wide / 2 && x >= 0 && y >= 0 && (x as usize) < self.img.w && (y as usize) < self.img.h {
                    self.dot(x, y, rgb(colour), 255);
                }
            }
        }
    }
    fn copy(&mut self, i: &Img, at: [i32; 2], see: Area) {
        let s = cut([at[0], at[1], at[0] + i.w as i32, at[1] + i.h as i32], see);
        for y in s[1]..s[3] {
            for x in s[0]..s[2] {
                let p = &i.px[((y - at[1]) as usize * i.w + (x - at[0]) as usize) * 4..][..4];
                self.dot(x, y, [p[0], p[1], p[2]], p[3] as u32);
            }
        }
    }
    fn picture(&mut self, c: &Cache, known: &mut HashMap<u32, Option<Img>>, a: Area, see: Area, p: &Picture) {
        let Some(id) = p.sprite else { return };
        let i = known.entry(id).or_insert_with(|| c.sprite(id).ok()?.into_iter().next().filter(|i| i.w > 0 && i.h > 0));
        let Some(i) = i else { return };
        let (w, h) = ((a[2] - a[0]) as f32, (a[3] - a[1]) as f32);
        let tint = rgb(if p.colour == 0 { 0xff_ffff } else { p.colour });
        let (sin, cos) = (p.angle as f32 / 65536.0 * std::f32::consts::TAU).sin_cos();
        // Smaller than half of it would lose lines.
        let small = !p.tiled && (i.w as f32 > w * 2.0 || i.h as f32 > h * 2.0);
        let less;
        let i = if small {
            let mut s = i.half();
            while s.w as f32 > w * 2.0 && s.h as f32 > h * 2.0 && s.w > 2 && s.h > 2 {
                s = s.half();
            }
            less = s;
            &less
        } else {
            &*i
        };
        for y in see[1]..see[3] {
            for x in see[0]..see[2] {
                let (mut u, mut v) = ((x - a[0]) as f32 + 0.5, (y - a[1]) as f32 + 0.5);
                if p.angle != 0 {
                    let (dx, dy) = (u - w / 2.0, v - h / 2.0);
                    (u, v) = (dx * cos - dy * sin + w / 2.0, dx * sin + dy * cos + h / 2.0);
                    if u < 0.0 || v < 0.0 || u >= w || v >= h {
                        continue;
                    }
                }
                let (mut sx, mut sy) = if p.tiled { (u as usize % i.w, v as usize % i.h) } else { ((u / w * i.w as f32) as usize, (v / h * i.h as f32) as usize) };
                (sx, sy) = (sx.min(i.w - 1), sy.min(i.h - 1));
                if p.flip[0] {
                    sx = i.w - 1 - sx;
                }
                if p.flip[1] {
                    sy = i.h - 1 - sy;
                }
                let s = &i.px[(sy * i.w + sx) * 4..][..4];
                let col = [0, 1, 2].map(|k| (s[k] as u32 * tint[k] as u32 / 255) as u8);
                self.dot(x, y, col, s[3] as u32 * (255 - p.clear as u32) / 255);
            }
        }
    }
    fn text(&mut self, c: &Cache, a: Area, see: Area, t: &Text) {
        let Some(font) = t.font.and_then(|f| c.font(f)) else { return };
        if t.text.is_empty() || t.clear == 255 {
            return;
        }
        let step = if t.line > 0 { t.line as i32 } else { font.line };
        // Only parts with room for a second line have one.
        let wide = if a[3] - a[1] >= step * 2 { a[2] - a[0] } else { i32::MAX };
        let lines = wrap(&font, &t.text, t.colour, wide);
        let high = step * (lines.len() as i32 - 1) + font.line;
        let mut y = match t.align[1] {
            0 => a[1],
            1 => a[1] + (a[3] - a[1] - high) / 2,
            _ => a[3] - high,
        };
        for l in &lines {
            let w: f32 = l.iter().map(|g| font.wide(g.0)).sum();
            let room = (a[2] - a[0]) as f32 - w;
            let mut x = a[0] as f32
                + match t.align[0] {
                    1 => room / 2.0,
                    2 => room,
                    _ => 0.0,
                };
            for (ch, colour) in l {
                if let Some(g) = font.glyphs.get(ch) {
                    let at = [x.round() as i32 + g.at[0], y + g.at[1]];
                    for pass in if t.shadow && !font.shaded { 0..2 } else { 1..2 } {
                        let off = 1 - pass;
                        let s = cut([at[0] + off, at[1] + off, at[0] + off + g.img.w as i32, at[1] + off + g.img.h as i32], see);
                        for py in s[1]..s[3] {
                            for px in s[0]..s[2] {
                                let p = &g.img.px[((py - at[1] - off) as usize * g.img.w + (px - at[0] - off) as usize) * 4..][..4];
                                let ink = rgb(*colour);
                                let col = if pass == 0 { [0; 3] } else { [0, 1, 2].map(|k| (ink[k] as u32 * p[k] as u32 / 255) as u8) };
                                self.dot(px, py, col, p[3] as u32 * (255 - t.clear as u32) / 255);
                            }
                        }
                    }
                }
                x += font.wide(*ch);
            }
            y += step;
        }
    }
}
fn rgb(c: u32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// Letters with their colours, in lines that are not wider than asked.
fn wrap(font: &Font, text: &str, colour: u32, wide: i32) -> Vec<Vec<(char, u32)>> {
    let mut lines = vec![vec![]];
    let mut now = colour;
    let mut rest = text;
    while let Some(ch) = rest.chars().next() {
        if ch == '<' {
            if let Some((tag, after)) = rest[1..].split_once('>') {
                let known = match tag {
                    "br" => {
                        lines.push(vec![]);
                        true
                    }
                    "/col" => {
                        now = colour;
                        true
                    }
                    t if t.starts_with("col=") => {
                        now = u32::from_str_radix(&t[4..], 16).unwrap_or(colour) & 0xff_ffff;
                        true
                    }
                    t => ["img=", "sprite=", "shad", "/shad", "u", "/u", "str", "/str", "nbsp"].iter().any(|k| t.starts_with(k)),
                };
                if known {
                    rest = after;
                    continue;
                }
            }
        }
        rest = &rest[ch.len_utf8()..];
        lines.last_mut().unwrap().push((ch, now));
    }
    if wide == i32::MAX {
        return lines;
    }
    let mut out = vec![];
    for l in lines {
        let mut from = 0;
        let (mut x, mut space) = (0.0, None);
        for i in 0..l.len() {
            if l[i].0 == ' ' {
                space = Some(i);
            }
            x += font.wide(l[i].0);
            if x > wide as f32 {
                if let Some(s) = space.filter(|s| *s > from) {
                    out.push(l[from..s].to_vec());
                    from = s + 1;
                    space = None;
                    x = l[from.min(i + 1)..=i].iter().map(|g| font.wide(g.0)).sum();
                }
            }
        }
        out.push(l[from..].to_vec());
    }
    out
}

struct Glyph {
    img: Img,
    at: [i32; 2],
}
/// One of the game's fonts at its size.
pub struct Font {
    glyphs: HashMap<char, Glyph>,
    width: HashMap<char, f32>,
    /// Height of a line.
    line: i32,
    /// Has its shadow in the pictures of the letters.
    shaded: bool,
    /// For headings.
    pub title: bool,
}
impl Font {
    fn wide(&self, c: char) -> f32 {
        self.width.get(&c).copied().unwrap_or(0.0)
    }
    pub fn new(c: &Cache, id: u32) -> Result<Self> {
        let d = c.entry_once(idx::FONTS, id, 0)?;
        let mut r = Reader::new(&d);
        let letters = || (32..=255u8).map(|b| (b, cp1252(&[b]).chars().next().unwrap_or(' ')));
        match r.u8()? {
            // A vector font and its size.
            2 => {
                let (file, size) = (r.u32()?, r.u8()? as f32);
                let f = fontdue::Font::from_bytes(c.entry_once(idx::VECTOR_FONTS, file, 0)?, fontdue::FontSettings::default()).map_err(|e| anyhow!("{e}"))?;
                let m = f.horizontal_line_metrics(size).context("no line height")?;
                let (mut glyphs, mut width) = (HashMap::new(), HashMap::new());
                for (_, ch) in letters() {
                    let (g, px) = f.rasterize(ch, size);
                    let mut img = Img::new(g.width, g.height);
                    img.px.as_chunks_mut::<4>().0.iter_mut().zip(&px).for_each(|(p, a)| *p = [255, 255, 255, *a]);
                    glyphs.insert(ch, Glyph { img, at: [g.xmin, m.ascent.round() as i32 - g.height as i32 - g.ymin] });
                    width.insert(ch, g.advance_width.round());
                }
                Ok(Self { glyphs, width, line: (m.ascent - m.descent).round() as i32, shaded: false, title: matches!(file, 3 | 4) })
            }
            // One picture with all letters, up to three times as large as they are shown.
            1 => {
                r.u8()?;
                let sprite = r.u32()?;
                let mut col = || -> Result<Vec<usize>> { Ok(r.take(256)?.iter().map(|b| *b as usize).collect()) };
                let (w, h, top) = (col()?, col()?, col()?);
                r.u32()?; // size of the picture
                let mut col = || -> Result<Vec<usize>> { (0..256).map(|_| Ok(r.u16()? as usize)).collect() };
                let (x, y) = (col()?, col()?);
                let k = r.take(7)?[5].max(1) as usize;
                let sheet = c.sprite(sprite)?.into_iter().next().context("no letters")?;
                // The space above all letters says nothing here.
                let used = || (b'!'..=b'z').map(|b| b as usize).filter(|b| w[*b] > 0 && h[*b] > 0);
                let (lo, hi) = (used().map(|b| top[b]).min().unwrap_or(0), used().map(|b| top[b] + h[b]).max().unwrap_or(1));
                let (mut glyphs, mut width) = (HashMap::new(), HashMap::new());
                for (b, ch) in letters() {
                    let b = b as usize;
                    width.insert(ch, w[b] as f32 / k as f32);
                    if w[b] == 0 || h[b] == 0 || x[b] + w[b] > sheet.w || y[b] + h[b] > sheet.h {
                        continue;
                    }
                    // Smaller by the average of each block of pixels.
                    let mut img = Img::new(w[b].div_ceil(k), h[b].div_ceil(k));
                    for (i, p) in img.px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        let (ox, oy) = (i % w[b].div_ceil(k) * k, i / w[b].div_ceil(k) * k);
                        let mut s = [0u32; 4];
                        for (dx, dy) in (0..k * k).map(|n| (ox + n % k, oy + n / k)).filter(|(a, z)| *a < w[b] && *z < h[b]) {
                            let q = &sheet.px[((y[b] + dy) * sheet.w + x[b] + dx) * 4..][..4];
                            (0..3).for_each(|c| s[c] += q[c] as u32 * q[3] as u32);
                            s[3] += q[3] as u32;
                        }
                        if s[3] > 0 {
                            *p = [(s[0] / s[3]) as u8, (s[1] / s[3]) as u8, (s[2] / s[3]) as u8, (s[3] / (k * k) as u32) as u8];
                        }
                    }
                    glyphs.insert(ch, Glyph { img, at: [0, (top[b].saturating_sub(lo) / k) as i32] });
                }
                let name = c.internal("sprite", sprite).unwrap_or_default();
                // Dark pixels are a shadow or an outline that is part of the letters.
                let shaded = sheet.px.as_chunks::<4>().0.iter().any(|p| p[3] > 200 && p[0] < 40 && p[1] < 40 && p[2] < 40);
                Ok(Self { glyphs, width, line: (hi - lo).div_ceil(k) as i32, shaded, title: name.contains("CINZEL") })
            }
            k => bail!("unknown kind of font {k}"),
        }
    }
}

/// Which fonts are for headings. Making them all would take long, their first bytes say it.
pub fn titles(c: &Cache) -> Result<BTreeMap<u32, bool>> {
    Ok(c
            .table(idx::FONTS)?
            .files
            .keys()
            .filter_map(|id| {
                let d = c.entry_once(idx::FONTS, *id, 0).ok()?;
                let n = |i: usize| Some(u32::from_be_bytes(d.get(i..i + 4)?.try_into().ok()?));
                Some((*id, if d[0] == 2 { matches!(n(1)?, 3 | 4) } else { c.internal("sprite", n(2)?).is_some_and(|n| n.contains("CINZEL")) }))
            })
            .collect())
}
/// All interfaces with a name taken from what is written in them.
pub fn rows(c: &Cache) -> Result<Vec<Row>> {
    let all: Vec<u32> = c.table(idx::INTERFACES)?.files.keys().copied().collect();
    let titles = titles(c)?;
    let near = c.at_hand(idx::INTERFACES)?;
    Ok(all
        .into_par_iter()
        .map(|id| {
            let one = near.as_ref().is_none_or(|n| n.contains(&id)).then(|| Interface::once(c, id));
            let Some(Ok(i)) = one else {
                return Row::new(id, String::new(), String::new(), "not downloaded".into());
            };
            let texts: Vec<String> = i.texts().collect();
            let name = i.name(&titles);
            // Everything written in it can be searched for.
            let mut r = Row::new(id, name, String::new(), format!("{} parts", i.parts.len()));
            r.find += &format!(" {}", texts.join(" ").to_lowercase());
            r
        })
        .collect())
}
/// The arcs that a cache keeps of its fonts.
pub type Fonts = HashMap<u32, Option<Arc<Font>>>;

#[cfg(test)]
mod tests {
    use super::*;

    fn plain_part(id: u32, parent: Option<u32>, at: [i16; 2], size: [u16; 2], modes: [u8; 4], what: What) -> Part {
        Part { id, parent, hidden: false, at, size, size_modes: [modes[0], modes[1]], at_modes: [modes[2], modes[3]], aspect: [0; 2], what }
    }

    #[test]
    fn places() {
        let fill = What::Box { colour: 0xff0000, filled: true, clear: 0 };
        let mut i = Interface {
            id: 1,
            bad: 0,
            parts: vec![
                plain_part(0, None, [0, 0], [200, 100], [0; 4], What::Layer([0, 0])),
                // In the middle, at the far end, and half as wide as what holds it.
                plain_part(1, Some(0), [0, 5], [20, 10], [0, 0, 1, 2], fill.clone()),
                plain_part(2, Some(0), [10, 0], [8192, 30], [2, 1, 2, 0], fill.clone()),
                // Reaches out of the group.
                plain_part(3, Some(0), [190, 90], [50, 50], [0; 4], fill),
            ],
        };
        assert_eq!(i.size(), [200, 100]);
        let l = i.layout([200, 100], false);
        assert_eq!(l.iter().map(|x| x.1).collect::<Vec<_>>(), [[0, 0, 200, 100], [90, 85, 110, 95], [90, 0, 190, 70], [190, 90, 240, 140]]);
        assert_eq!(l[3].2, [190, 90, 200, 100]);
        // Hidden with everything inside.
        i.parts[0].hidden = true;
        assert_eq!((i.layout([200, 100], false).len(), i.layout([200, 100], true).len()), (0, 4));
        // A part that holds itself must not hang the program.
        i.parts[1].parent = Some(1);
        assert_eq!(i.layout([200, 100], true).len(), 3);
    }

    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn all_interfaces() {
        let dir = std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE");
        let c = Cache::new(crate::source::open_dir(std::path::Path::new(&dir)).unwrap(), None);
        let t = crate::sys::Instant::now();
        let r = rows(&c).unwrap();
        let named = r.iter().filter(|r| !r.name.is_empty()).count();
        println!("{} interfaces, {named} with a name, {} ms", r.len(), t.elapsed().as_millis());
        assert!(r.len() > 1800 && named > 1000);
        let fonts = c.table(idx::FONTS).unwrap();
        let bad: Vec<_> = fonts.files.keys().filter(|f| c.font(**f).is_none()).collect();
        assert!(bad.is_empty(), "fonts that cannot be read: {bad:?}");
        // An M is wider than a dot and has more ink, unless the letters were mixed up. Some
        // fonts have only digits or signs.
        let ink = |f: &Font, ch: char| f.glyphs.get(&ch).map_or(0, |g| g.img.px.as_chunks::<4>().0.iter().filter(|p| p[3] > 100).count());
        let all: Vec<_> = fonts.files.keys().filter_map(|id| Some((*id, c.font(*id)?))).filter(|(_, f)| ink(f, 'M') > 0 && ink(f, '.') > 0).collect();
        let odd: Vec<_> = all.iter().filter(|(_, f)| ink(f, 'M') <= 2 * ink(f, '.') || f.wide('M') <= f.wide('.')).map(|(id, f)| (*id, ink(f, 'M'), ink(f, '.'), f.wide('M'), f.wide('.'))).collect();
        println!("{} fonts, odd ones: {odd:?}", all.len());
        assert!(odd.len() < 4, "letters are mixed up");
        // Every one can be read and laid out, and a part of them drawn.
        let t = crate::sys::Instant::now();
        let ids: Vec<u32> = r.iter().filter(|r| r.note != "not downloaded").map(|r| r.id).collect();
        let bad: usize = ids.par_iter().map(|id| Interface::once(&c, *id).map_or(1, |i| i.bad)).sum();
        assert_eq!(bad, 0);
        let times: Vec<(u128, u32)> = ids.iter().step_by(16).map(|id| {
            let t = crate::sys::Instant::now();
            let d = Interface::once(&c, *id).unwrap().draw(&c, true);
            assert!(d.places.iter().all(|(_, a)| a[0] >= 0 && a[1] >= 0 && a[2] <= d.img.w as i32 && a[3] <= d.img.h as i32));
            (t.elapsed().as_millis(), *id)
        }).collect();
        println!("{} drawn in {} ms, the slowest {:?}", times.len(), t.elapsed().as_millis(), times.iter().max());
    }
}
