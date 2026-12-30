//! What is drawn above heads: text, icons, bars and hitsplats.
//!
//! Hitsplats are config archive 46 and bars archive 72. Neither has names in the cache, so the ones
//! worth choosing are named here, and the sprites, fonts and places come from the files. Where the
//! parts of a hitsplat go was measured in pictures of the RuneScape Wiki.
use super::play::Shown;
use crate::cache::Cache;
use crate::core::{Reader, cp1252, idx};
use crate::image2d::Img;
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, PoisonError};

const HITMARKS: u32 = 46;
const HEADBARS: u32 = 72;
const SKULLS: u32 = 439;
const PRAYERS: u32 = 440;
/// Bold Noto Sans among the vector fonts. The game has letters of this shape with a black edge
/// (font 83), but only as a small picture that gets blurred in large films.
const BOLD: u32 = 1;

/// The pictures of sprite 439. Empty ones are left out.
const SKULL_NAMES: [&str; 23] = [
    "Skull", "Red skull", "Red skull with coins", "Blue skull with coins", "Green skull with coins", "Silver skull with coins", "Bronze skull with coins",
    "Screaming skull", "1 green bar", "2 green bars", "3 green bars", "4 green bars", "5 green bars", "6 green bars", "Crossed swords", "Shield",
    "Skull and swords", "Armadyl symbol", "Bandos symbol", "Horned head", "Turquoise skull with lightning", "Yellow skull with lightning", "Red skull with lightning",
];
/// The pictures of sprite 440.
const PRAYER_NAMES: [&str; 39] = [
    "Protect from Melee", "Protect from Ranged", "Protect from Magic", "Retribution", "Smite", "Redemption", "Protect from Magic and Ranged", "Protect from Summoning",
    "Protect from Melee and Summoning", "Protect from Ranged and Summoning", "Protect from Magic and Summoning", "Protect from Necromancy",
    "Deflect Melee", "Deflect Magic", "Deflect Ranged", "Deflect Summoning", "Deflect Melee and Summoning", "Deflect Ranged and Summoning", "Deflect Magic and Summoning",
    "Wrath", "Soul Split", "Protect from Necromancy and Summoning", "Protect from Melee and Ranged", "Protect from Melee and Magic", "Protect from Melee, Ranged and Magic",
    "Skull and crossbones", "Bearded face", "Crossed swords", "Skull and swords", "Sun", "Deflect Necromancy", "Deflect Necromancy and Summoning",
    "Green knot", "Green rings", "Purple spark", "Eclipsed Soul", "Sword with lightning", "Bow with lightning", "Hand with lightning",
];
/// Bars and their entries in archive 72.
const BAR_NAMES: [(&str, u32); 22] = [
    ("Health", 0), ("Health, 73 wide", 64), ("Health, 90 wide", 65), ("Health, 120 wide", 66),
    ("Adrenaline", 7), ("Adrenaline above 100%", 12), ("Red adrenaline", 60), ("Red adrenaline above 100%", 61), ("Adrenaline, 120 wide", 68),
    ("Progress", 13), ("Green progress", 52), ("Progress, 120 wide", 70), ("Spirit time", 41),
    ("Red", 9), ("Yellow", 14), ("Cyan", 15), ("Green", 16), ("Purple", 17), ("Blue", 49), ("Orange on blue", 5), ("Blue on red", 2), ("Gold, 120 wide", 58),
];
/// Hitsplats and their entries in archive 46.
const HIT_NAMES: [(&str, u32); 74] = [
    ("Melee", 0), ("Ranged", 1), ("Magic", 2), ("Necromancy", 450), ("Necromancy spirit", 421), ("Damage", 3),
    ("Critical melee", 51), ("Critical ranged", 53), ("Critical magic", 52), ("Critical necromancy", 436), ("Critical necromancy spirit", 438), ("Critical red", 525),
    ("Block", 422), ("Absorbed", 5), ("Dodged", 8), ("Immune", 324), ("Heal", 9), ("Poison", 6), ("Deflect", 4), ("Cannon", 13), ("Blight", 323), ("Split Soul", 249),
    ("Pierced shield", 389), ("Black", 433), ("Fear", 174), ("Executed", 208), ("Instant kill", 54), ("Instant kill, soft", 419), ("Uber heal", 176),
    ("Woodcutting", 182), ("Mining", 183), ("Hunter", 184), ("Fishing", 185), ("Critical swing", 243),
    ("Melee, blue", 201), ("Melee, green", 202), ("Melee, yellow", 203), ("Melee, dark blue", 204), ("Melee, brown", 205), ("Melee, purple", 228),
    ("Ranged, blue", 187), ("Ranged, green", 188), ("Ranged, yellow", 189), ("Ranged, dark blue", 190), ("Ranged, brown", 191), ("Ranged, purple", 214),
    ("Magic, blue", 194), ("Magic, green", 195), ("Magic, yellow", 196), ("Magic, dark blue", 197), ("Magic, brown", 198), ("Magic, purple", 221),
    ("Necromancy, red", 420), ("Necromancy, blue", 440), ("Necromancy, green", 442), ("Necromancy, yellow", 444), ("Necromancy, dark blue", 446), ("Necromancy, brown", 448),
    ("Other player's melee", 14), ("Other player's ranged", 15), ("Other player's magic", 16), ("Other player's damage", 17),
    ("Classic melee", 206), ("Classic ranged", 192), ("Classic magic", 199), ("Classic damage", 230), ("Classic deflect", 231), ("Classic absorbed", 232), ("Classic poison", 362), ("Classic heal", 363), ("Classic cannon", 364),
    ("Classic melee, highest", 371), ("Classic ranged, highest", 372), ("Classic magic, highest", 373),
];
/// How far the hitsplats of an actor are from each other: the first four of the six places in the
/// settings of the game (index 28, file 3).
const PLACES: [f32; 4] = [-20.0, 0.0, 20.0, 40.0];

/// Names to choose from; filled from the sprites of the cache.
pub struct Marks {
    pub skulls: Vec<String>,
    pub prayers: Vec<String>,
    pub bars: Vec<String>,
    pub hits: Vec<String>,
    icons: [HashMap<String, Arc<Img>>; 2],
    bar: HashMap<String, Bar>,
    hit: HashMap<String, Splat>,
    bold: fontdue::Font,
    /// What was drawn before, by what it shows.
    drawn: Mutex<HashMap<What, Made>>,
}
/// Which point of an actor something hangs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hook {
    /// Top of the head.
    Head,
    /// Middle of the body.
    Body,
}
/// A small picture on the screen.
#[derive(Clone)]
pub struct Sign {
    pub img: Arc<Img>,
    /// The same for the same picture.
    pub key: u64,
    pub hook: Hook,
    /// Left upper corner from the hook, in pixels of a picture that is 800 high.
    pub at: [f32; 2],
    pub size: [f32; 2],
    pub alpha: f32,
}
#[derive(Clone, PartialEq, Eq, Hash)]
enum What {
    Text(String),
    Icon(bool, String),
    /// So many pixels of it are full.
    Bar(String, u32),
    Hit(String, Option<u32>),
}
#[derive(Clone)]
struct Made {
    img: Arc<Img>,
    key: u64,
    at: [f32; 2],
    size: [f32; 2],
}

/// An entry of archive 46, without what is not used here.
#[derive(Clone, Debug, Default, PartialEq)]
struct Hitmark {
    font: Option<u32>,
    colour: Option<u32>,
    /// Icon, left end, middle that repeats, right end.
    sprites: [Option<u32>; 4],
    /// Comes from this far to the right, and rises this much.
    from: i16,
    rise: i16,
    text: String,
    /// In hundredths of 2 seconds: when it goes away, and when that begins.
    time: u16,
    fade: u16,
    /// How much lower the text and the background are.
    text_low: i16,
    back: [i16; 2],
}
fn sprite(r: &mut Reader) -> Result<Option<u32>> {
    Ok(Some(r.var32()?).filter(|v| *v != 0x7fff))
}
impl Hitmark {
    fn read(d: &[u8]) -> Result<Self> {
        let mut r = Reader::new(d);
        let mut h = Self { time: 50, fade: 50, ..Default::default() };
        loop {
            match r.u8()? {
                0 => return Ok(h),
                1 => h.font = sprite(&mut r)?,
                2 => h.colour = Some(r.u24()?),
                n @ 3..=6 => h.sprites[[0, 1, 2, 3][n as usize - 3]] = sprite(&mut r)?,
                7 => h.from = r.i16()?,
                8 => {
                    r.u8()?;
                    h.text = r.string()?;
                }
                9 => h.time = r.u16()?,
                10 => h.rise = r.i16()?,
                // Fades from the beginning.
                11 => h.fade = 0,
                12 => _ = r.u8()?,
                13 => h.text_low = r.i16()?,
                14 => h.fade = r.u16()?,
                16 => h.back = [r.i16()?, r.i16()?],
                // The number is multiplied and divided by these; here it is shown as it was chosen.
                19 | 20 => _ = r.u16()?,
                // Others that take its place, as the player has set it.
                n @ (21 | 22) => {
                    r.take(if n == 21 { 5 } else { 7 })?;
                    let n = r.u8()? as usize + 1;
                    r.take(n * 2)?;
                }
                n => bail!("unknown field {n}"),
            }
        }
    }
}
/// The full and the empty bar of an entry of archive 72. There are two more pairs that are used
/// for others, such as the members of a group.
fn headbar(d: &[u8]) -> Result<[Option<u32>; 2]> {
    let mut r = Reader::new(d);
    let mut s = [None; 2];
    loop {
        match r.u8()? {
            0 => return Ok(s),
            2 | 3 => _ = r.u8()?,
            4 | 16 => {}
            5 | 11 => _ = r.u16()?,
            n @ (7 | 8) => s[n as usize - 7] = sprite(&mut r)?,
            9 | 10 | 12..=15 => _ = sprite(&mut r)?,
            n => bail!("unknown field {n}"),
        }
    }
}

struct Bar {
    full: Img,
    empty: Img,
}
struct Splat {
    how: Hitmark,
    sprites: [Option<Arc<Img>>; 4],
    font: Option<Arc<Letters>>,
}
/// One of the fonts that are a picture with all letters.
struct Letters {
    /// The picture and how far below the top of the line it is.
    glyphs: HashMap<char, (Img, i32)>,
    wide: HashMap<char, f32>,
    /// From the top of the line to where the game puts it.
    top: i32,
    /// Has no dark edge of its own.
    plain: bool,
}
impl Letters {
    fn new(c: &Cache, id: u32) -> Result<Self> {
        let d = c.entry_once(idx::FONTS, id, 0)?;
        let mut r = Reader::new(&d);
        ensure!(r.u16()? >> 8 == 1, "not a font with pictures");
        let sheet = c.sprite(r.u32()?)?.into_iter().next().context("no letters")?;
        let (w, h, top) = (r.take(256)?, r.take(256)?, r.take(256)?);
        r.u32()?;
        let mut column = || -> Result<Vec<usize>> { (0..256).map(|_| Ok(r.u16()? as usize)).collect() };
        let (x, y) = (column()?, column()?);
        let tail = r.take(7)?;
        // The pictures are this many times larger.
        let k = tail[5].max(1) as usize;
        let mut l = Self { glyphs: HashMap::new(), wide: HashMap::new(), top: tail[0] as i32 / k as i32, plain: !sheet.px.as_chunks::<4>().0.iter().any(|p| p[3] > 200 && p[..3].iter().all(|v| *v < 40)) };
        for b in 32..=255u8 {
            let Some(ch) = cp1252(&[b]).chars().next() else { continue };
            let b = b as usize;
            let (w, h) = (w[b] as usize, h[b] as usize);
            l.wide.insert(ch, w as f32 / k as f32);
            if w == 0 || h == 0 || x[b] + w > sheet.w || y[b] + h > sheet.h {
                continue;
            }
            let mut big = Img::new(w.div_ceil(k) * k, h.div_ceil(k) * k);
            for v in 0..h {
                big.px[v * big.w * 4..][..w * 4].copy_from_slice(&sheet.px[((y[b] + v) * sheet.w + x[b]) * 4..][..w * 4]);
            }
            let (w, h) = (big.w / k, big.h / k);
            l.glyphs.insert(ch, (sized(&big, w, h), (top[b] as usize / k) as i32));
        }
        Ok(l)
    }
    fn wide(&self, text: &str) -> i32 {
        text.chars().map(|c| self.wide.get(&c).copied().unwrap_or(0.0)).sum::<f32>().round() as i32
    }
}

/// Another size: smooth, and without losing points when it is much smaller.
fn sized(i: &Img, w: usize, h: usize) -> Img {
    if (i.w, i.h) == (w, h) {
        return i.clone();
    }
    let mut o = Img::new(w, h);
    for (n, p) in o.px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        *p = straight(area(i, [n % w, n / w], [w as f32, h as f32]));
    }
    o
}
/// What is seen of a picture through one point of its copy that has this size. Colours are
/// multiplied by their alpha, from 0 to 1.
fn area(i: &Img, at: [usize; 2], size: [f32; 2]) -> [f32; 4] {
    let (kx, ky) = (i.w as f32 / size[0], i.h as f32 / size[1]);
    let (nx, ny) = (kx.ceil().clamp(1.0, 64.0) as usize, ky.ceil().clamp(1.0, 64.0) as usize);
    let mut sum = [0.0f32; 4];
    for (sx, sy) in (0..nx * ny).map(|n| (n % nx, n / nx)) {
        let u = (at[0] as f32 + (sx as f32 + 0.5) / nx as f32) * kx - 0.5;
        let v = (at[1] as f32 + (sy as f32 + 0.5) / ny as f32) * ky - 0.5;
        let (x, y) = (u.floor(), v.floor());
        let (fx, fy) = (u - x, v - y);
        for (dx, dy, k) in [(0, 0, (1.0 - fx) * (1.0 - fy)), (1, 0, fx * (1.0 - fy)), (0, 1, (1.0 - fx) * fy), (1, 1, fx * fy)] {
            // The edge goes on outside.
            let (x, y) = ((x as i64 + dx).clamp(0, i.w as i64 - 1) as usize, (y as i64 + dy).clamp(0, i.h as i64 - 1) as usize);
            let p = &i.px[(y * i.w + x) * 4..][..4];
            let a = p[3] as f32 / 255.0 * k;
            (0..3).for_each(|c| sum[c] += p[c] as f32 / 255.0 * a);
            sum[3] += a;
        }
    }
    sum.map(|v| v / (nx * ny) as f32)
}
fn straight(c: [f32; 4]) -> [u8; 4] {
    if c[3] <= 0.0 {
        return [0; 4];
    }
    let b = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    [b(c[0] / c[3]), b(c[1] / c[3]), b(c[2] / c[3]), b(c[3])]
}
/// Puts a colour, multiplied by its alpha, on a point.
fn over(p: &mut [u8], c: [f32; 4]) {
    if c[3] <= 0.0 {
        return;
    }
    let under = p[3] as f32 / 255.0 * (1.0 - c[3]);
    let all: [f32; 4] = std::array::from_fn(|i| if i < 3 { c[i] + p[i] as f32 / 255.0 * under } else { c[3] + under });
    p.copy_from_slice(&straight(all));
}

/// Pictures on top of each other, wherever they are.
#[derive(Default)]
struct Pile(Vec<(Img, [i32; 2])>);
impl Pile {
    fn add(&mut self, i: &Img, at: [i32; 2]) {
        self.0.push((i.clone(), at));
    }
    /// The text in the middle of this place. Letters are white unless the font has its colours.
    fn text(&mut self, l: &Letters, text: &str, colour: u32, middle: i32, top: i32) {
        let shadow = if l.plain { &[(1, true), (0, false)][..] } else { &[(0, false)] };
        for (off, dark) in shadow {
            let mut x = (middle - l.wide(text) / 2) as f32;
            for ch in text.chars() {
                if let Some((g, low)) = l.glyphs.get(&ch) {
                    let mut g = g.clone();
                    let ink = if *dark { 0 } else { colour };
                    g.px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| (0..3).for_each(|c| p[c] = (p[c] as u32 * (ink >> (16 - 8 * c) & 255) / 255) as u8));
                    self.0.push((g, [x.round() as i32 + off, top + low + off]));
                }
                x += l.wide.get(&ch).copied().unwrap_or(0.0);
            }
        }
    }
    /// All of it as one picture, and where its corner is.
    fn flat(&self) -> Option<(Img, [i32; 2])> {
        let ends = |f: &dyn Fn(&(Img, [i32; 2])) -> i32| self.0.iter().map(f).collect::<Vec<_>>();
        let (left, top) = (*ends(&|p| p.1[0]).iter().min()?, *ends(&|p| p.1[1]).iter().min()?);
        let (right, end) = (*ends(&|p| p.1[0] + p.0.w as i32).iter().max()?, *ends(&|p| p.1[1] + p.0.h as i32).iter().max()?);
        let mut o = Img::new((right - left) as usize, (end - top) as usize);
        for (i, at) in &self.0 {
            for (n, p) in i.px.as_chunks::<4>().0.iter().enumerate() {
                let (x, y) = ((at[0] - left) as usize + n % i.w, (at[1] - top) as usize + n / i.w);
                let a = p[3] as f32 / 255.0;
                over(&mut o.px[(y * o.w + x) * 4..][..4], [p[0] as f32 / 255.0 * a, p[1] as f32 / 255.0 * a, p[2] as f32 / 255.0 * a, a]);
            }
        }
        Some((o, [left, top]))
    }
}
impl Splat {
    /// The picture, and where its corner is from the middle of the upper edge.
    fn draw(&self, damage: Option<u32>) -> Option<(Img, [i32; 2])> {
        let mut p = Pile::default();
        let text = match damage {
            Some(d) => self.how.text.replace("%1", &d.to_string()),
            None if self.how.text.contains("%1") => String::new(),
            None => self.how.text.clone(),
        };
        let [icon, left, tile, right] = &self.sprites;
        let mut x = 0;
        if let Some(i) = icon {
            p.add(i, [0, 0]);
            x = i.w as i32 + 2;
        }
        let [dx, dy] = self.how.back.map(|v| v as i32);
        if let Some(l) = left {
            p.add(l, [x + dx, dy]);
            x += l.w as i32;
        }
        let mut wide = self.font.as_ref().map_or(0, |f| f.wide(&text));
        let words = wide;
        if let Some(t) = tile {
            let n = wide / t.w as i32 + 1;
            (0..n).for_each(|i| p.add(t, [x + dx + i * t.w as i32, dy]));
            wide = n * t.w as i32;
        }
        let middle = x + (wide - words) / 2 + words / 2;
        x += wide;
        if let Some(r) = right {
            p.add(r, [x + dx, dy]);
            x += r.w as i32;
        }
        if let Some(f) = &self.font {
            p.text(f, &text, self.how.colour.unwrap_or(0xff_ffff), middle, 15 - f.top + self.how.text_low as i32);
        }
        let (i, at) = p.flat()?;
        Some((i, [at[0] - x / 2, at[1]]))
    }
}

/// So much larger than on the screen of the game, for films with more points.
const FINE: usize = 4;
/// Size of the letters and the height of a line.
const LETTERS: f32 = 13.0;
const LINE: usize = 18;
/// Longer lines are broken.
const WIDEST: f32 = 480.0;
/// Yellow letters with a black edge.
fn speech(f: &fontdue::Font, text: &str) -> Option<Img> {
    // One more than the letter itself, for the edge.
    let wide = |c: char| f.metrics(c, LETTERS).advance_width.round() + 1.0;
    let mut lines = vec![String::new()];
    let mut at = 0.0;
    for (n, line) in text.lines().enumerate() {
        if n > 0 {
            lines.push(String::new());
            at = 0.0;
        }
        for word in line.split_inclusive(' ') {
            let w: f32 = word.trim_end().chars().map(wide).sum();
            if at > 0.0 && at + w > WIDEST {
                lines.push(String::new());
                at = 0.0;
            }
            for c in word.chars() {
                // Words without an end.
                if at > WIDEST {
                    lines.push(String::new());
                    at = 0.0;
                }
                at += wide(c);
                lines.last_mut()?.push(c);
            }
        }
    }
    lines.truncate(20);
    let long = |l: &str| l.trim().chars().map(wide).sum::<f32>();
    let all = lines.iter().map(|l| long(l)).fold(0.0, f32::max);
    if all <= 0.0 {
        return None;
    }
    let (w, h) = ((all as usize + 4) * FINE, (lines.len() * LINE + 2) * FINE);
    let mut ink = vec![0u8; w * h];
    for (n, l) in lines.iter().enumerate() {
        let mut x = (all + 4.0 - long(l)) / 2.0;
        for c in l.trim().chars() {
            let (g, px) = f.rasterize(c, LETTERS * FINE as f32);
            let left = (x * FINE as f32) as i32 + g.xmin + FINE as i32 / 2;
            let top = ((n * LINE + 14) * FINE) as i32 - g.height as i32 - g.ymin;
            for (i, a) in px.iter().enumerate() {
                let (x, y) = (left + (i % g.width) as i32, top + (i / g.width) as i32);
                if (0..w as i32).contains(&x) && (0..h as i32).contains(&y) {
                    let p = &mut ink[y as usize * w + x as usize];
                    *p = (*p).max(*a);
                }
            }
            x += wide(c);
        }
    }
    let r = FINE as i32;
    let near: Vec<(i32, i32)> = (-r..=r).flat_map(|y| (-r..=r).map(move |x| (x, y))).filter(|(x, y)| x * x + y * y <= r * r + 1).collect();
    let mut o = Img::new(w, h);
    for (y, x) in (0..h as i32).flat_map(|y| (0..w as i32).map(move |x| (y, x))) {
        let edge = near.iter().map(|(dx, dy)| (x + dx, y + dy)).filter(|(x, y)| (0..w as i32).contains(x) && (0..h as i32).contains(y)).map(|(x, y)| ink[y as usize * w + x as usize]).max().unwrap_or(0);
        if edge > 0 {
            let a = ink[y as usize * w + x as usize];
            o.px[(y as usize * w + x as usize) * 4..][..4].copy_from_slice(&[a, a, 0, edge]);
        }
    }
    Some(o)
}

impl Marks {
    pub fn load(c: &Cache) -> Result<Self> {
        let mut sprites: HashMap<u32, Option<Arc<Img>>> = HashMap::new();
        let mut one = |id: Option<u32>| -> Option<Arc<Img>> {
            let id = id?;
            sprites.entry(id).or_insert_with(|| c.sprite(id).ok()?.into_iter().next().filter(|i| i.w > 0 && i.h > 0).map(Arc::new)).clone()
        };
        let icons = |id: u32, names: &[&str], other: &str| -> (Vec<String>, HashMap<String, Arc<Img>>) {
            let all = c.sprite(id).unwrap_or_default().into_iter().enumerate().filter(|(_, i)| i.px.as_chunks::<4>().0.iter().any(|p| p[3] > 0));
            // New ones have no name yet.
            let all: Vec<_> = all.map(|(n, i)| (names.get(n).map_or_else(|| format!("{other} {n}"), |n| n.to_string()), Arc::new(i))).collect();
            (all.iter().map(|a| a.0.clone()).collect(), all.into_iter().collect())
        };
        let (skulls, skull) = icons(SKULLS, &SKULL_NAMES, "Skull");
        let (prayers, prayer) = icons(PRAYERS, &PRAYER_NAMES, "Prayer");
        let find = |list: &[(u32, Vec<u8>)], id: u32| list.iter().find(|e| e.0 == id).map(|e| e.1.clone());
        let list = c.entries_once(idx::CONFIG, HEADBARS)?;
        let (mut bars, mut bar) = (vec![], HashMap::new());
        for (name, id) in BAR_NAMES {
            let Some([full, empty]) = find(&list, id).and_then(|d| headbar(&d).ok()) else { continue };
            if let (Some(full), Some(empty)) = (one(full), one(empty)) {
                bars.push(name.to_string());
                bar.insert(name.to_string(), Bar { full: (*full).clone(), empty: (*empty).clone() });
            }
        }
        let list = c.entries_once(idx::CONFIG, HITMARKS)?;
        let mut fonts: HashMap<u32, Option<Arc<Letters>>> = HashMap::new();
        let (mut hits, mut hit) = (vec![], HashMap::new());
        for (name, id) in HIT_NAMES {
            let Some(how) = find(&list, id).and_then(|d| Hitmark::read(&d).ok()) else { continue };
            let sprites = how.sprites.map(&mut one);
            let font = how.font.and_then(|f| fonts.entry(f).or_insert_with(|| Letters::new(c, f).ok().map(Arc::new)).clone());
            if sprites.iter().any(|s| s.is_some()) || font.is_some() {
                hits.push(name.to_string());
                hit.insert(name.to_string(), Splat { how, sprites, font });
            }
        }
        let bold = fontdue::Font::from_bytes(c.entry_once(idx::VECTOR_FONTS, BOLD, 0)?, fontdue::FontSettings::default()).map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(Self { skulls, prayers, bars, hits, icons: [skull, prayer], bar, hit, bold, drawn: Mutex::default() })
    }
    /// The picture of something, drawn only once.
    fn made(&self, w: What) -> Option<Made> {
        let known = |m: &Mutex<HashMap<What, Made>>| m.lock().unwrap_or_else(PoisonError::into_inner).get(&w).cloned();
        if let Some(m) = known(&self.drawn) {
            return Some(m);
        }
        // Hung up at the middle of the lower edge, but hitsplats at the upper one.
        let low = |img: Arc<Img>, k: f32| {
            let size = [img.w as f32 / k, img.h as f32 / k];
            (img, [-size[0] / 2.0, -size[1]], size)
        };
        let (img, at, size) = match &w {
            What::Text(t) => low(Arc::new(speech(&self.bold, t)?), FINE as f32),
            What::Icon(prayer, n) => low(self.icons[*prayer as usize].get(n)?.clone(), 1.0),
            What::Bar(n, full) => {
                let b = self.bar.get(n)?;
                let mut i = b.empty.clone();
                for (n, p) in b.full.px.as_chunks::<4>().0.iter().enumerate() {
                    let (x, y) = (n % b.full.w, n / b.full.w);
                    if x < *full as usize && x < i.w && y < i.h {
                        let (o, a) = ((y * i.w + x) * 4, p[3] as f32 / 255.0);
                        over(&mut i.px[o..o + 4], [p[0] as f32 / 255.0 * a, p[1] as f32 / 255.0 * a, p[2] as f32 / 255.0 * a, a]);
                    }
                }
                low(Arc::new(i), 1.0)
            }
            What::Hit(n, d) => {
                let (i, at) = self.hit.get(n)?.draw(*d)?;
                let size = [i.w as f32, i.h as f32];
                (Arc::new(i), at.map(|v| v as f32), size)
            }
        };
        let mut h = DefaultHasher::new();
        w.hash(&mut h);
        let m = Made { img, key: h.finish(), at, size };
        let mut all = self.drawn.lock().unwrap_or_else(PoisonError::into_inner);
        if all.len() > 300 {
            all.clear();
        }
        all.insert(w, m.clone());
        Some(m)
    }
    /// Everything of an actor, from back to front.
    pub fn signs(&self, s: &Shown) -> Vec<Sign> {
        let mut out = vec![];
        let sign = |m: Made, hook, x: f32, y: f32, alpha| Sign { at: [m.at[0] + x, m.at[1] + y], img: m.img, key: m.key, hook, size: m.size, alpha };
        // From the head upwards: text, bar, skull, prayer.
        let text = s.text.as_ref().filter(|t| !t.trim().is_empty()).map(|t| What::Text(t.clone()));
        let bar = s.health.as_ref().and_then(|h| {
            let w = self.bar.get(&h.bar)?.full.w as f64;
            let part = if h.most > 0 { (h.now as f64 / h.most as f64).min(1.0) } else { 0.0 };
            // Something is left as long as it lives.
            Some(What::Bar(h.bar.clone(), ((part * w) as u32).max((h.now > 0 && h.most > 0) as u32)))
        });
        let skull = s.overhead.skull.clone().map(|n| What::Icon(false, n));
        let prayer = s.overhead.prayer.clone().map(|n| What::Icon(true, n));
        let mut y = -2.0;
        for w in [text, bar, skull, prayer].into_iter().flatten() {
            if let Some(m) = self.made(w) {
                let high = m.size[1];
                out.push(sign(m, Hook::Head, 0.0, y, 1.0));
                y -= high + 2.0;
            }
        }
        for (place, hit, over) in &s.hits {
            let (Some(h), Some(m)) = (self.hit.get(&hit.kind), self.made(What::Hit(hit.kind.clone(), hit.damage))) else { continue };
            let k = if over.is_finite() { over.clamp(0.0, 1.0) } else { 0.0 };
            let (x, y, alpha) = h.how.at(k);
            // As far above the middle of the body as the older clients have it.
            out.push(sign(m, Hook::Body, x, y - 12.0 + PLACES[*place as usize % 4], alpha));
        }
        out
    }
}
impl Hitmark {
    /// How far it has moved and how much is seen of it, after this part of its time.
    fn at(&self, k: f32) -> (f32, f32, f32) {
        let begin = self.fade as f32 / self.time.max(1) as f32;
        let alpha = if k <= begin { 1.0 } else { (1.0 - k) / (1.0 - begin).max(1e-3) };
        (self.from as f32 * (1.0 - k), -self.rise as f32 * k, alpha.clamp(0.0, 1.0))
    }
}
/// Draws a sign into a picture, with its hook at this pixel.
pub fn burn(img: &mut Img, s: &Sign, hook: [f32; 2]) {
    let k = img.h as f32 / 800.0;
    let size = s.size.map(|v| v * k);
    // On whole points, or small letters get blurred.
    let from = [0, 1].map(|i| (hook[i] + s.at[i] * k).round());
    if !from.iter().chain(&size).all(|v| v.is_finite() && v.abs() < 1e6) || size[0] < 0.5 || size[1] < 0.5 || s.alpha.is_nan() || s.alpha <= 0.0 || s.img.w == 0 || s.img.h == 0 {
        return;
    }
    let size = size.map(|v| v.round().max(1.0));
    let (w, h) = (img.w as i64, img.h as i64);
    let [x0, y0] = from.map(|v| v as i64);
    let [x1, y1] = [x0 + size[0] as i64, y0 + size[1] as i64];
    for y in y0.max(0)..y1.min(h) {
        for x in x0.max(0)..x1.min(w) {
            let c = area(&s.img, [(x - x0) as usize, (y - y0) as usize], size).map(|v| v * s.alpha.min(1.0));
            let o = ((y * w + x) * 4) as usize;
            over(&mut img.px[o..o + 4], c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Health, Hit, Overhead};
    use super::*;

    fn plain(w: usize, h: usize, c: [u8; 4]) -> Img {
        Img { w, h, px: c.repeat(w * h) }
    }
    #[test]
    fn reads_the_files() {
        // "Melee" as it is in the cache.
        let d = [3, 0x5b, 0x40, 8, 0, 0x25, 0x31, 0, 0x0a, 0, 0x0a, 1, 0, 0x2b, 4, 0x5b, 0x4c, 6, 0x5b, 0x4e, 5, 0x5b, 0x4d, 0x10, 0, 0, 0, 3, 0x0e, 0, 0x28, 9, 0, 0x32, 0];
        let h = Hitmark::read(&d).unwrap();
        assert_eq!(h, Hitmark { font: Some(43), sprites: [Some(23360), Some(23372), Some(23373), Some(23374)], rise: 10, text: "%1".into(), time: 50, fade: 40, back: [0, 3], ..Default::default() });
        for n in 0..d.len() {
            assert!(Hitmark::read(&d[..n]).is_err());
        }
        let d = [2, 250, 3, 250, 5, 1, 44, 7, 0x80, 0, 0x8f, 0x63, 8, 0x80, 0, 0x8f, 0x62, 9, 0x51, 4, 11, 1, 34, 0];
        assert_eq!(headbar(&d).unwrap(), [Some(36707), Some(36706)]);
        // One that only points at others.
        assert!(Hitmark::read(&[21, 0, 0x6a, 0x20, 0xff, 0xff, 1, 0, 0x5b, 0, 0x4c, 0]).is_ok());
    }
    #[test]
    fn hitsplats_move_and_fade() {
        let h = Hitmark { from: 40, rise: 10, time: 50, fade: 40, ..Default::default() };
        assert_eq!(h.at(0.0), (40.0, 0.0, 1.0));
        assert_eq!(h.at(0.8), (40.0 * (1.0 - 0.8), -8.0, 1.0));
        assert!((h.at(0.9).2 - 0.5).abs() < 1e-3 && h.at(1.0) == (0.0, -10.0, 0.0));
    }
    #[test]
    fn burning() {
        let mut i = plain(200, 1600, [100, 100, 100, 255]);
        let red = |alpha| Sign { img: Arc::new(plain(10, 10, [255, 0, 0, 255])), key: 0, hook: Hook::Head, at: [-5.0, -10.0], size: [10.0; 2], alpha };
        burn(&mut i, &red(0.5), [100.0, 100.0]);
        let at = |i: &Img, x: usize, y: usize| <[u8; 4]>::try_from(&i.px[(y * i.w + x) * 4..][..4]).unwrap();
        // Twice as large, because the picture is 1600 high.
        assert_eq!((at(&i, 90, 80), at(&i, 109, 99)), ([178, 50, 50, 255], [178, 50, 50, 255]));
        assert_eq!((at(&i, 89, 80), at(&i, 110, 99), at(&i, 100, 100)), ([100, 100, 100, 255], [100, 100, 100, 255], [100, 100, 100, 255]));
        // Beside the picture, or nowhere.
        for hook in [[-3.0, 5.0], [199.0, 1599.0], [-1e9, 0.0], [f32::NAN, 3.0], [f32::INFINITY, 3.0]] {
            burn(&mut i, &red(1.0), hook);
        }
        // As it is when nothing has to change.
        let mut o = plain(30, 800, [0; 4]);
        let mut img = Img::new(7, 5);
        img.px.iter_mut().enumerate().for_each(|(n, v)| *v = if n % 4 == 3 { 255 } else { (n * 7) as u8 });
        burn(&mut o, &Sign { img: Arc::new(img.clone()), size: [7.0, 5.0], at: [0.0; 2], ..red(1.0) }, [3.0, 4.0]);
        assert!((0..5).all(|y| (0..7).all(|x| at(&o, x + 3, y + 4) == at(&img, x, y))));
    }

    fn cache() -> Cache {
        let dir = std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE");
        Cache::new(crate::source::open_dir(std::path::Path::new(&dir)).unwrap(), None)
    }
    /// Everything there is, with names. RSCT_OUT is the folder for the picture, RSCT_HIGH its scale.
    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn sheet_of_marks() {
        let c = cache();
        let t = crate::sys::Instant::now();
        let m = Marks::load(&c).unwrap();
        println!("{} skulls, {} prayers, {} bars, {} hitsplats in {} ms", m.skulls.len(), m.prayers.len(), m.bars.len(), m.hits.len(), t.elapsed().as_millis());
        assert_eq!((m.skulls.len(), m.prayers.len(), m.bars.len(), m.hits.len()), (SKULL_NAMES.len(), PRAYER_NAMES.len(), BAR_NAMES.len(), HIT_NAMES.len()));
        assert!(m.bars.contains(&Health::default().bar) && m.hits.contains(&Hit::default().kind));
        for l in [&m.skulls, &m.prayers, &m.bars, &m.hits] {
            assert_eq!(l.iter().collect::<std::collections::HashSet<_>>().len(), l.len(), "a name is used twice");
        }
        // Names nobody knows, and numbers that make no sense.
        let odd = Shown { overhead: Overhead { skull: Some("?".into()), prayer: Some("".into()) }, health: Some(Health { bar: "?".into(), ..Default::default() }), hits: vec![(9, Hit { kind: "?".into(), ..Default::default() }, 2.0)], text: Some(" ".into()), ..Default::default() };
        assert!(m.signs(&odd).is_empty());
        let odd = Shown { health: Some(Health { most: 0, ..Default::default() }), hits: vec![(200, Hit { damage: Some(u32::MAX), ..Default::default() }, f32::NAN)], text: Some("Ω 漢字 \n\n x".into()), ..Default::default() };
        assert_eq!(m.signs(&odd).len(), 3);

        let mut all: Vec<(String, Shown)> = vec![];
        let some = |t: &str| Shown { text: Some(t.into()), ..Default::default() };
        all.push(("text".into(), some("Hello, Gielinor! gjpq 123")));
        for n in &m.skulls {
            all.push((n.clone(), Shown { overhead: Overhead { skull: Some(n.clone()), prayer: None }, ..Default::default() }));
        }
        for n in &m.prayers {
            all.push((n.clone(), Shown { overhead: Overhead { skull: None, prayer: Some(n.clone()) }, ..Default::default() }));
        }
        for n in &m.bars {
            all.push((n.clone(), Shown { health: Some(Health { bar: n.clone(), most: 100, now: 65, ..Default::default() }), ..Default::default() }));
        }
        for n in &m.hits {
            all.push((n.clone(), Shown { hits: vec![(1, Hit { kind: n.clone(), damage: Some(1646), lasts: None }, 1.0 - 1e-6)], ..Default::default() }));
        }
        all.push(("no number".into(), Shown { hits: vec![(1, Hit { damage: None, ..Default::default() }, 0.0)], ..Default::default() }));
        all.push(("together".into(), Shown {
            text: Some("Hello".into()),
            overhead: Overhead { skull: Some("Skull".into()), prayer: Some("Soul Split".into()) },
            health: Some(Health { most: 100, now: 30, ..Default::default() }),
            hits: ["Melee", "Magic", "Heal", "Poison"].iter().enumerate().map(|(i, k)| (i as u8, Hit { kind: k.to_string(), damage: Some(123 * (i as u32 + 1)), lasts: None }, 0.3)).collect(),
            ..Default::default()
        }));
        let scale: f32 = std::env::var("RSCT_HIGH").ok().and_then(|s| s.parse().ok()).unwrap_or(1.0);
        // Cells of a picture that is 800 high, one under the other.
        let (cell, across) = ([200.0, 100.0], 8);
        let rows = all.len().div_ceil(across);
        let mut out = plain((cell[0] * across as f32 * scale) as usize, (cell[1] * rows as f32 * scale) as usize, [128, 128, 128, 255]);
        for (n, (name, s)) in all.iter().enumerate() {
            let last = name == "together";
            let mut tile = plain((cell[0] * scale) as usize, (800.0 * scale) as usize, [128, 128, 128, 255]);
            let name = Shown { text: Some(name.clone()), ..Default::default() };
            for mut l in m.signs(&name) {
                (l.at, l.size) = (l.at.map(|v| v * 0.8), l.size.map(|v| v * 0.8));
                burn(&mut tile, &l, [100.0 * scale, 98.0 * scale]);
            }
            for mut l in m.signs(s) {
                l.alpha = if last { l.alpha } else { 1.0 };
                let hook = match l.hook {
                    _ if last => [100.0, if l.hook == Hook::Head { 300.0 } else { 370.0 }],
                    Hook::Head => [100.0, 60.0],
                    Hook::Body => [100.0, 40.0],
                };
                burn(&mut tile, &l, hook.map(|v| v * scale));
            }
            let (ox, oy) = ((cell[0] * scale) as usize * (n % across), (cell[1] * scale) as usize * (n / across));
            for y in 0..(cell[1] * scale) as usize {
                out.px[((y + oy) * out.w + ox) * 4..][..tile.w * 4].copy_from_slice(&tile.px[y * tile.w * 4..][..tile.w * 4]);
            }
            if last {
                if let Some(d) = std::env::var_os("RSCT_OUT") {
                    std::fs::write(std::path::Path::new(&d).join("together.png"), tile.png().unwrap()).unwrap();
                }
            }
        }
        if let Some(d) = std::env::var_os("RSCT_OUT") {
            std::fs::write(std::path::Path::new(&d).join("marks.png"), out.png().unwrap()).unwrap();
        }
        // The same picture is not drawn again.
        let (a, b) = (m.signs(&all[0].1), m.signs(&all[0].1));
        assert!(Arc::ptr_eq(&a[0].img, &b[0].img) && a[0].key == b[0].key && a[0].key != m.signs(&all[1].1)[0].key);
    }
}
