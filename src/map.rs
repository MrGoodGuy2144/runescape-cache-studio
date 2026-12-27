//! The world map, drawn from the game's own map squares: ground, slopes, walls, objects and names.
use crate::cache::{Cache, Kind, num, plain};
use crate::core::{Reader, idx};
use crate::export::Progress;
use crate::image2d::Img;
use anyhow::{Context, Result, anyhow, ensure};
use rayon::prelude::*;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, atomic::Ordering::Relaxed};

/// Tiles along one side of a map square.
pub const SIDE: usize = 64;
const ALL: usize = SIDE * SIDE;

/// Pixels along one side of the picture of a square, from far to near.
pub const SIZES: [usize; 4] = [16, 64, 256, 512];

#[derive(Clone, Copy, Default, Debug)]
struct Tile {
    /// One more than the number, 0 for none.
    under: u16,
    over: u16,
    shape: u8,
    flags: u8,
    height: Option<u16>,
}
/// Something standing on the map.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Loc {
    pub id: u32,
    pub level: u8,
    pub x: u8,
    pub y: u8,
    /// 0 to 3 walls, 4 to 8 on walls, 9 diagonal wall, 10 and 11 objects, up to 21 roofs, 22 on the ground.
    pub shape: u8,
    pub turn: u8,
}
pub struct Square {
    /// Four levels of 64 columns with 64 tiles from south to north.
    tiles: Vec<Tile>,
    pub locs: Vec<Loc>,
}

/// 1 byte below 128, else 2.
fn small(r: &mut Reader) -> Result<u32> {
    let a = r.u8()? as u32;
    Ok(if a & 0x80 != 0 { (a & 0x7f) << 8 | r.u8()? as u32 } else { a })
}
fn tiles(d: &[u8]) -> Result<Vec<Tile>> {
    ensure!(d.starts_with(b"jagx\x01"), "unknown map format");
    let mut r = Reader::new(&d[5..]);
    let mut out = Vec::with_capacity(4 * ALL);
    for _ in 0..4 * ALL {
        let f = r.u8()?;
        ensure!(f < 16, "unknown tile field {f}");
        let mut t = Tile::default();
        if f & 1 != 0 {
            t.shape = r.u8()?;
            t.over = small(&mut r)? as u16;
        }
        if f & 2 != 0 {
            t.flags = r.u8()?;
        }
        if f & 4 != 0 {
            t.under = small(&mut r)? as u16;
        }
        if f & 8 != 0 {
            t.height = Some(r.u16()?);
        }
        out.push(t);
    }
    Ok(out)
}
fn locs(d: &[u8]) -> Result<Vec<Loc>> {
    let mut r = Reader::new(d);
    let mut out = vec![];
    let mut id = u32::MAX;
    loop {
        let mut step = 0;
        loop {
            let s = small(&mut r)?;
            step += s;
            if s != 0x7fff {
                break;
            }
        }
        if step == 0 {
            return Ok(out);
        }
        id = id.wrapping_add(step);
        let mut at = 0;
        loop {
            let s = small(&mut r)?;
            if s == 0 {
                break;
            }
            at += s - 1;
            let a = r.u8()?;
            if a & 0x80 != 0 {
                // Turned, moved or stretched a little; that cannot be seen from above.
                let f = r.u8()?;
                r.take(if f & 1 != 0 { 8 } else { 0 } + 2 * (f >> 1).count_ones() as usize)?;
            }
            out.push(Loc { id, level: (at >> 12 & 3) as u8, x: (at >> 6 & 63) as u8, y: (at & 63) as u8, shape: a >> 2 & 31, turn: a & 3 });
        }
    }
}

/// A name or an icon at a place.
#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    pub x: u32,
    pub y: u32,
    pub level: u8,
    /// Number of its description.
    pub what: u32,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sign {
    pub name: String,
    pub sprite: Option<u32>,
    pub colour: [u8; 3],
    /// 0 small, 1 middle, 2 large.
    pub size: u8,
}
/// A map of its own in the game, such as a dungeon.
#[derive(Clone, Debug, PartialEq)]
pub struct Area {
    pub name: String,
    pub x: u32,
    pub y: u32,
    pub level: u8,
}

/// What an object looks like from above.
#[derive(Clone, Copy, Default)]
struct Shape {
    size: [u8; 2],
    scene: Option<u16>,
    icon: Option<u16>,
    /// Has something to click, like doors.
    active: bool,
    solid: bool,
    /// Does not exist or has no model.
    empty: bool,
}

pub struct Map {
    c: Arc<Cache>,
    pub squares: BTreeSet<(u8, u8)>,
    under: HashMap<u32, [f32; 3]>,
    over: HashMap<u32, Option<[f32; 3]>>,
    scenes: HashMap<u32, Img>,
    shapes: Vec<Shape>,
    pub signs: HashMap<u32, Sign>,
    pub labels: Vec<Label>,
    pub areas: Vec<Area>,
    /// How often each object stands on the map.
    pub counts: HashMap<u32, u32>,
    known: Mutex<Known>,
}
/// Squares read lately, the oldest are forgotten.
#[derive(Default)]
struct Known {
    clock: u64,
    squares: HashMap<(u8, u8), (u64, Option<Arc<Square>>)>,
}

fn colour(r: &mut Reader) -> Result<[f32; 3]> {
    Ok([r.u8()? as f32, r.u8()? as f32, r.u8()? as f32])
}
/// Average colour of a texture, as light as it looks on the ground.
fn average(i: &Img) -> [f32; 3] {
    let mut s = [0.0f64; 3];
    let n = (i.px.len() / 4).max(1) as f64;
    for p in i.px.as_chunks::<4>().0 {
        (0..3).for_each(|k| s[k] += (p[k] as f64).powi(2));
    }
    s.map(|x| (x / n).sqrt() as f32)
}
/// Which sixteenths of a tile an overlay covers, from the north-west to the south-east.
const COVER: [u16; 13] = [
    0b0000_0000_0000_0000,
    0b1111_1111_1111_1111,
    0b1000_1100_1110_1111,
    0b1100_1100_1000_1000,
    0b0011_0011_0001_0001,
    0b0111_0111_1111_1111,
    0b1110_1110_1111_1111,
    0b1100_1100_1100_1100,
    0b0000_0000_1000_1100,
    0b1111_1111_0111_0011,
    0b1111_1100_1000_1000,
    0b0000_0011_0111_0111,
    0b0000_0000_0110_1111,
];
fn covered(shape: u8, x: usize, y: usize) -> bool {
    let (cover, turn) = (COVER[((shape >> 2) as usize + 1).min(12)], shape & 3);
    let (x, y) = match turn {
        0 => (x, y),
        1 => (y, 3 - x),
        2 => (3 - x, 3 - y),
        _ => (3 - y, x),
    };
    cover >> (15 - (y * 4 + x)) & 1 != 0
}

impl Map {
    /// Everything but the squares themselves. Takes a second or two.
    pub fn new(c: Arc<Cache>) -> Result<Self> {
        let squares: BTreeSet<(u8, u8)> = c.table(idx::MAPS)?.files.iter().filter(|f| f.1.entries.contains(&3)).map(|(k, _)| ((k & 127) as u8, (k >> 7) as u8)).collect();
        let floor = |archive: u32, over: bool| -> Result<HashMap<u32, Option<[f32; 3]>>> {
            let list = c.entries(idx::CONFIG, archive)?;
            Ok(list.par_iter().map(|(id, d)| (*id, floor_colour(&c, d, over).unwrap_or(None))).collect())
        };
        let under = floor(1, false)?.into_iter().map(|(k, v)| (k, v.unwrap_or([0.0; 3]))).collect();
        let over = floor(4, true)?;
        let scenes = c.entries(idx::CONFIG, 34)?.iter().filter_map(|(id, d)| Some((*id, scene(&c, d)?))).collect();
        let mut shapes = vec![];
        for (id, d) in c.all_raw(Kind::Object)? {
            let Ok(m) = Kind::Object.schema().decode(&d) else { continue };
            let get = |k: &str| num(&m, k);
            shapes.resize(shapes.len().max(id as usize + 1), Shape { empty: true, ..Default::default() });
            shapes[id as usize] = Shape {
                size: [get("width").unwrap_or(1).clamp(1, 32) as u8, get("length").unwrap_or(1).clamp(1, 32) as u8],
                scene: get("map_scene").or(get("map_scene_old")).filter(|s| *s != 0xffff).map(|s| s as u16),
                icon: get("map_icon").or(get("map_icon_old")).filter(|s| *s != 0xffff).map(|s| s as u16),
                active: get("interactive") == Some(1) || (1..=5).any(|i| m.contains_key(&format!("option_{i}"))),
                solid: !m.contains_key("walkable"),
                empty: !m.contains_key("models") && !m.contains_key("models_low"),
            };
        }
        let signs: HashMap<u32, Sign> = c.entries(idx::CONFIG, 36)?.iter().filter_map(|(id, d)| Some((*id, sign(d).ok()?))).collect();
        let mut labels = vec![];
        for id in c.table(idx::MAP_LABELS)?.files.keys() {
            let Ok(list) = c.entries(idx::MAP_LABELS, *id) else { continue };
            for d in list.iter().filter(|e| e.0 == 1).map(|e| &e.1) {
                let mut r = Reader::new(d);
                for _ in 0..r.u16()? {
                    let (at, what, _) = (r.u32()?, r.u16()? as u32, r.u8()?);
                    if signs.get(&what).is_some_and(|s| !s.name.is_empty() || s.sprite.is_some()) {
                        labels.push(Label { x: at >> 14 & 0x3fff, y: at & 0x3fff, level: (at >> 28 & 3) as u8, what });
                    }
                }
            }
        }
        // Icons of objects, such as altars, and how many there are of each.
        let read: Vec<_> = squares.iter().copied().collect::<Vec<_>>().into_par_iter().map(|at| (at, once(&c, at))).collect();
        let mut counts: HashMap<u32, u32> = HashMap::new();
        for ((x, y), list) in read {
            for l in list {
                *counts.entry(l.id).or_default() += 1;
                let icon = shapes.get(l.id as usize).and_then(|s: &Shape| s.icon).map(u32::from);
                if let Some(what) = icon.filter(|i| signs.get(i).is_some_and(|s| s.sprite.is_some())) {
                    labels.push(Label { x: x as u32 * 64 + l.x as u32, y: y as u32 * 64 + l.y as u32, level: l.level, what });
                }
            }
        }
        // Many maps show parts of others.
        labels.sort_by_key(|l| (l.what, l.level, l.x, l.y));
        labels.dedup();
        let areas = areas(&c.entries(idx::WORLD_MAP, 0)?);
        Ok(Self { c, squares, under, over, scenes, shapes, signs, labels, areas, counts, known: Default::default() })
    }

    pub fn square(&self, at: (u8, u8)) -> Option<Arc<Square>> {
        if !self.squares.contains(&at) {
            return None;
        }
        let lock = || self.known.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut k = lock();
            k.clock += 1;
            let now = k.clock;
            if let Some(s) = k.squares.get_mut(&at) {
                s.0 = now;
                return s.1.clone();
            }
        }
        let s = self.read(at).ok().map(Arc::new);
        let mut k = lock();
        if k.squares.len() >= 160 {
            if let Some(old) = k.squares.iter().min_by_key(|x| x.1.0).map(|x| *x.0) {
                k.squares.remove(&old);
            }
        }
        let now = k.clock;
        k.squares.insert(at, (now, s.clone()));
        s
    }
    fn read(&self, (x, y): (u8, u8)) -> Result<Square> {
        let all = self.c.entries(idx::MAPS, x as u32 | (y as u32) << 7)?;
        let part = |n: u32| all.iter().find(|e| e.0 == n).map(|e| &e.1);
        Ok(Square { tiles: tiles(part(3).context("no ground")?)?, locs: part(0).map(|d| locs(d)).transpose()?.unwrap_or_default() })
    }

    /// The objects on one tile, large ones also when they only reach there.
    pub fn at(&self, x: u32, y: u32, level: u8) -> Vec<Loc> {
        let mut out = vec![];
        // The largest are 32 tiles wide, so neighbours to the south-west matter.
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let (Some(sx), Some(sy)) = ((x / 64).checked_sub(dx), (y / 64).checked_sub(dy)) else { continue };
            let Some(s) = self.square((sx as u8, sy as u8)) else { continue };
            for l in s.locs.iter().filter(|l| l.level == level) {
                let [w, h] = self.size(l);
                let (lx, ly) = (sx * 64 + l.x as u32, sy * 64 + l.y as u32);
                if (lx..lx + w as u32).contains(&x) && (ly..ly + h as u32).contains(&y) {
                    out.push(*l);
                }
            }
        }
        out.sort_by_key(|l| (match l.shape { 10 | 11 => 0, 0..=9 => 1, 22 => 2, _ => 3 }, l.id));
        out
    }
    /// Tiles along x and y as it stands there.
    fn size(&self, l: &Loc) -> [u8; 2] {
        let [w, h] = self.shapes.get(l.id as usize).map_or([1, 1], |s| s.size);
        if !matches!(l.shape, 9..=11 | 22) { [1, 1] } else if l.turn & 1 != 0 { [h, w] } else { [w, h] }
    }
    /// Every place some objects stand, as x, y and level.
    pub fn places(&self, ids: &[u32]) -> Vec<(u32, u32, u8)> {
        let list: Vec<_> = self.squares.iter().copied().collect();
        let mut out: Vec<_> = list
            .into_par_iter()
            .flat_map_iter(|(x, y)| once(&self.c, (x, y)).into_iter().filter(|l| ids.contains(&l.id)).map(move |l| (x as u32 * 64 + l.x as u32, y as u32 * 64 + l.y as u32, l.level)))
            .collect();
        // Row by row, so that the next one is mostly near.
        out.sort_by_key(|p| (p.2, p.1 / 256, p.0, p.1));
        out.dedup();
        out
    }
    /// A part of the map, `scale` pixels for each tile.
    pub fn picture(&self, from: [u32; 2], tiles: [u32; 2], level: u8, scale: usize, p: &Progress) -> Result<Img> {
        ensure!((1..=8).contains(&scale) && tiles.iter().all(|t| (1..=8192 / scale as u32).contains(t)), "the picture would be too large");
        let side = SIDE as u32;
        let (w, h) = (tiles[0] as usize * scale, tiles[1] as usize * scale);
        let mut out = Img::new(w, h);
        out.px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| *p = [12, 14, 18, 255]);
        let span = |i: usize| from[i] / side..=(from[i] + tiles[i] - 1) / side;
        let mut all: Vec<(u8, u8)> = span(0).flat_map(|x| span(1).map(move |y| (x, y))).filter_map(|(x, y)| Some((u8::try_from(x).ok()?, u8::try_from(y).ok()?))).filter(|s| self.squares.contains(s)).collect();
        all.sort_by_key(|s| (s.1, s.0));
        p.total.store(all.len(), Relaxed);
        // Some at a time: together they can need more memory than the picture.
        for part in all.chunks(64) {
            ensure!(!p.cancel.load(Relaxed), "stopped");
            let done: Vec<_> = part
                .par_iter()
                .map(|s| {
                    // Upper floors stand on a darker ground.
                    let mut i = self.draw(*s, 0, SIDE * scale)?;
                    if level > 0 {
                        i.px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| (0..3).for_each(|k| p[k] = (p[k] as u32 * 80 / 255) as u8));
                        for (a, b) in i.px.as_chunks_mut::<4>().0.iter_mut().zip(self.draw(*s, level, SIDE * scale)?.px.as_chunks::<4>().0) {
                            let k = b[3] as u32;
                            (0..3).for_each(|c| a[c] = ((a[c] as u32 * (255 - k) + b[c] as u32 * k) / 255) as u8);
                            a[3] = a[3].max(b[3]);
                        }
                    }
                    Ok((*s, i))
                })
                .collect::<Result<_>>()?;
            for ((sx, sy), i) in done {
                let left = (sx as i64 * SIDE as i64 - from[0] as i64) * scale as i64;
                let top = ((from[1] + tiles[1]) as i64 - (sy as i64 + 1) * SIDE as i64) * scale as i64;
                for y in 0..i.h as i64 {
                    for x in 0..i.w as i64 {
                        let (a, b) = (left + x, top + y);
                        let s = &i.px[(y as usize * i.w + x as usize) * 4..][..4];
                        if s[3] > 0 && (0..w as i64).contains(&a) && (0..h as i64).contains(&b) {
                            out.px[(b as usize * w + a as usize) * 4..][..3].copy_from_slice(&s[..3]);
                        }
                    }
                }
                p.done.fetch_add(1, Relaxed);
            }
        }
        Ok(out)
    }

    /// One square from above, north at the top.
    pub fn draw(&self, at: (u8, u8), level: u8, size: usize) -> Result<Img> {
        let mid = self.square(at).ok_or_else(|| anyhow!("this part of the map cannot be read"))?;
        // Colours flow into each other, also across squares.
        const EDGE: usize = 4;
        const WIDE: usize = SIDE + 2 * EDGE;
        let near: Vec<Option<Arc<Square>>> = (0..9).map(|i| if i == 4 { Some(mid.clone()) } else { self.square((at.0.checked_add_signed(i % 3 - 1)?, at.1.checked_add_signed(i / 3 - 1)?)) }).collect();
        let place = |x: usize, y: usize| -> Option<(&Square, usize)> {
            let (sx, sy) = ((x + SIDE - EDGE) / SIDE, (y + SIDE - EDGE) / SIDE);
            Some((near[sy * 3 + sx].as_deref()?, ((x + SIDE - EDGE) % SIDE) * SIDE + (y + SIDE - EDGE) % SIDE))
        };
        // Bridges are stored one level higher than they are seen.
        let shown = |s: &Square, i: usize| -> usize {
            let bridge = s.tiles[ALL + i].flags & 2 != 0;
            (level as usize + bridge as usize).min(3)
        };
        let mut base = vec![None; WIDE * WIDE];
        let mut high = vec![0.0f32; WIDE * WIDE];
        for x in 0..WIDE {
            for y in 0..WIDE {
                let Some((s, i)) = place(x, y) else { continue };
                let t = &s.tiles[shown(s, i) * ALL + i];
                if t.under > 0 {
                    base[x * WIDE + y] = self.under.get(&(t.under as u32 - 1)).copied();
                }
                high[x * WIDE + y] = t.height.unwrap_or(0) as f32;
            }
        }
        let soft = blur(&base, WIDE);
        // Drawn with four pixels for each tile at least, then made smaller.
        let k = (size / SIDE).max(4);
        let mut img = Img::new(SIDE * k, SIDE * k);
        for x in 0..SIDE {
            for y in 0..SIDE {
                let (i, e) = (x * SIDE + y, (x + EDGE) * WIDE + y + EDGE);
                let l = shown(&mid, i);
                let t = &mid.tiles[l * ALL + i];
                let below = base[e].is_some().then(|| soft[e]);
                let over = if t.over > 0 { self.over.get(&(t.over as u32 - 1)).copied().flatten() } else { None };
                if below.is_none() && over.is_none() {
                    continue;
                }
                // Light from the north-west.
                let slope = (high[e + WIDE] - high[e - WIDE]) - (high[e + 1] - high[e - 1]);
                let light = (1.0 + slope * 0.012).clamp(0.72, 1.28);
                for py in 0..k {
                    for px in 0..k {
                        let c = match (over, below) {
                            (Some(o), Some(b)) => if covered(t.shape, px * 4 / k, py * 4 / k) { o } else { b },
                            (Some(o), None) if covered(t.shape, px * 4 / k, py * 4 / k) => o,
                            (None, Some(b)) => b,
                            _ => continue,
                        };
                        let at = ((SIDE - 1 - y) * k + py) * img.w + x * k + px;
                        let c = c.map(|v| (v * light).min(255.0) as u8);
                        img.px[at * 4..at * 4 + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
                    }
                }
            }
        }
        self.objects(&mut img, &mid, level, k);
        while img.w > size {
            img = img.half();
        }
        Ok(img)
    }
    fn objects(&self, img: &mut Img, s: &Square, level: u8, k: usize) {
        let mut dot = |x: i32, y: i32, c: [u8; 3], a: f32| {
            if x >= 0 && y >= 0 && (x as usize) < img.w && (y as usize) < img.h {
                let p = &mut img.px[(y as usize * img.w + x as usize) * 4..][..4];
                (0..3).for_each(|i| p[i] = (p[i] as f32 * (1.0 - a) + c[i] as f32 * a) as u8);
                p[3] = p[3].max((a * 255.0) as u8);
            }
        };
        let k = k as i32;
        let thick = (k / 6).max(1);
        // First what stands on the ground, then walls, then the drawn symbols.
        for pass in 0..3 {
            for l in &s.locs {
                let i = l.x as usize * SIDE + l.y as usize;
                let bridge = s.tiles[ALL + i].flags & 2 != 0;
                if l.level as i32 - bridge as i32 != level as i32 {
                    continue;
                }
                let Some(o) = self.shapes.get(l.id as usize) else { continue };
                let [w, h] = self.size(l).map(i32::from);
                let (left, top) = (l.x as i32 * k, (SIDE as i32 - l.y as i32 - h) * k);
                let scene = o.scene.and_then(|s| self.scenes.get(&(s as u32)));
                match (pass, l.shape) {
                    (0, 10 | 11) if scene.is_none() && o.solid && !o.empty => {
                        for y in 1..h * k {
                            for x in 1..w * k {
                                dot(left + x - (k == 4) as i32, top + y - (k == 4) as i32, [40, 34, 28], 0.28);
                            }
                        }
                    }
                    // Barriers nobody sees have a symbol without a picture.
                    (1, 0..=3 | 9) if !o.empty && o.scene.is_none() => {
                        let c = if o.active { [215, 60, 45] } else { [236, 232, 222] };
                        let mut line = |side: u8| {
                            for a in 0..k {
                                for b in 0..thick {
                                    let (x, y) = match side & 3 {
                                        0 => (b, a),
                                        1 => (a, b),
                                        2 => (k - 1 - b, a),
                                        _ => (a, k - 1 - b),
                                    };
                                    dot(left + x, top + y, c, 0.9);
                                }
                            }
                        };
                        match l.shape {
                            0 => line(l.turn),
                            2 => {
                                line(l.turn);
                                line(l.turn + 1);
                            }
                            9 => {
                                let top = (SIDE as i32 - 1 - l.y as i32) * k;
                                for a in 0..k {
                                    for b in 0..thick {
                                        dot(left + (a + b).min(k - 1), top + if l.turn & 1 == 0 { k - 1 - a } else { a }, c, 0.9);
                                    }
                                }
                            }
                            // Only the post in a corner.
                            _ => {
                                let (x, y) = [(0, 0), (k - thick, 0), (k - thick, k - thick), (0, k - thick)][l.turn as usize];
                                for a in 0..thick {
                                    for b in 0..thick {
                                        dot(left + x + a, top + y + b, c, 0.9);
                                    }
                                }
                            }
                        }
                    }
                    (2, 9..=11 | 22) => {
                        let Some(i) = scene else { continue };
                        // Made for four pixels a tile.
                        let zoom = (k / 4).max(1);
                        let (iw, ih) = (i.w as i32 * zoom, i.h as i32 * zoom);
                        let (x0, y0) = (left + (w * k - iw) / 2, top + (h * k - ih) / 2);
                        for y in 0..ih {
                            for x in 0..iw {
                                let p = &i.px[((y / zoom) as usize * i.w + (x / zoom) as usize) * 4..][..4];
                                if p[3] > 0 {
                                    dot(x0 + x, y0 + y, [p[0], p[1], p[2]], p[3] as f32 / 255.0);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

/// The objects of a square, without keeping it.
fn once(c: &Cache, (x, y): (u8, u8)) -> Vec<Loc> {
    c.entry_once(idx::MAPS, x as u32 | (y as u32) << 7, 0).ok().and_then(|d| locs(&d).ok()).unwrap_or_default()
}
/// Average over seven by seven tiles, of those that have a colour.
fn blur(base: &[Option<[f32; 3]>], n: usize) -> Vec<[f32; 3]> {
    const R: usize = 3;
    // First along one side, then along the other.
    let mut along = vec![[0.0f32; 4]; n * n];
    for a in 0..n {
        for b in 0..n {
            for j in b.saturating_sub(R)..(b + R + 1).min(n) {
                if let Some(c) = base[a * n + j] {
                    let s = &mut along[a * n + b];
                    (0..3).for_each(|i| s[i] += c[i]);
                    s[3] += 1.0;
                }
            }
        }
    }
    let mut out = vec![[0.0f32; 3]; n * n];
    for a in 0..n {
        for b in 0..n {
            let mut s = [0.0f32; 4];
            for j in a.saturating_sub(R)..(a + R + 1).min(n) {
                (0..4).for_each(|i| s[i] += along[j * n + b][i]);
            }
            out[a * n + b] = [0, 1, 2].map(|i| s[i] / s[3].max(1.0));
        }
    }
    out
}
/// How a kind of ground looks from far away. None when it is not drawn at all.
fn floor_colour(c: &Cache, d: &[u8], over: bool) -> Result<Option<[f32; 3]>> {
    let mut r = Reader::new(d);
    let (mut own, mut material, mut map) = (None, None, None);
    loop {
        match (r.u8()?, over) {
            (0, _) => break,
            (1, _) => own = Some(colour(&mut r)?),
            (2, false) | (3, true) => material = Some(r.u16()? as u32).filter(|m| *m != 0xffff),
            (3, false) | (9 | 20 | 22, true) => drop(r.u16()?),
            (7, true) => map = Some(colour(&mut r)?),
            (13, true) => drop(r.take(3)?),
            (2 | 11 | 14 | 16 | 21, true) => drop(r.u8()?),
            (4 | 5, false) | (5 | 8 | 10 | 12, true) => {}
            (o, _) => return Err(anyhow!("unknown field {o}")),
        }
    }
    const NONE: [f32; 3] = [255.0, 0.0, 255.0];
    if let Some(m) = map.filter(|m| *m != NONE) {
        return Ok(Some(m));
    }
    if let Some((m, t)) = material.and_then(|m| c.material(m).ok()).and_then(|m| Some((m.tinted, m.texture?))) {
        if let Ok(i) = c.texture(t, 64) {
            let a = average(&i);
            return Ok(Some(match own.filter(|o| m && *o != NONE) {
                // The game lights the ground, and multiplied colours alone would be nearly black.
                Some(o) => [0, 1, 2].map(|i| (a[i] / 255.0 * o[i] / 255.0 * 1.1).min(1.0).powf(0.62) * 255.0),
                None => a.map(|v| (v / 255.0).powf(0.8) * 255.0),
            }));
        }
    }
    Ok(own.filter(|o| *o != NONE))
}
fn scene(c: &Cache, d: &[u8]) -> Option<Img> {
    let mut r = Reader::new(d);
    if r.u8().ok()? != 1 {
        return None;
    }
    let id = r.var32().ok()?;
    c.sprite(id).ok()?.into_iter().find(|i| i.w > 0 && i.h > 0)
}
fn sign(d: &[u8]) -> Result<Sign> {
    let mut r = Reader::new(d);
    let mut s = Sign { colour: [255; 3], ..Default::default() };
    loop {
        match r.u8()? {
            0 => break,
            1 => s.sprite = Some(r.var32()?),
            2 | 25 => drop(r.var32()?),
            3 => s.name = plain(&r.string()?.replace("<br>", " ")),
            4 => s.colour = colour(&mut r)?.map(|c| c as u8),
            5 | 23 => drop(r.take(3)?),
            6 => s.size = r.u8()?,
            7 | 8 | 28 | 29 | 30 => drop(r.u8()?),
            9 | 250 | 251 => drop(r.take(13)?),
            10..=14 | 17 => drop(r.string()?),
            15 => {
                let n = r.u8()? as usize;
                r.take(n * 4 + 4)?;
                let k = r.u8()? as usize;
                r.take(k * 4 + n)?;
            }
            16 => {}
            18 | 19 | 27 => drop(r.u16()?),
            20 | 26 => drop(r.take(9)?),
            21 | 22 | 24 => drop(r.u32()?),
            // Looks different after a quest; the first look is the usual one.
            252 => {
                r.take(6)?;
                s.sprite = Some(r.u16()? as u32);
                r.u16()?;
            }
            249 => {
                for _ in 0..r.u8()? {
                    let is_text = r.u8()? != 0;
                    r.take(3)?;
                    if is_text { drop(r.string()?) } else { r.take(4)?; }
                }
            }
            o => return Err(anyhow!("unknown field {o}")),
        }
    }
    s.sprite = s.sprite.filter(|s| *s != 0xffff);
    Ok(s)
}
fn areas(list: &[(u32, Vec<u8>)]) -> Vec<Area> {
    let one = |d: &[u8]| -> Result<Area> {
        let mut r = Reader::new(d);
        r.string()?;
        let name = r.string()?;
        let at = r.u32()?;
        Ok(Area { name: plain(&name), x: at >> 14 & 0x3fff, y: at & 0x3fff, level: (at >> 28 & 3) as u8 })
    };
    let mut out: Vec<Area> = list.iter().filter_map(|(_, d)| one(d).ok()).filter(|a| !a.name.is_empty() && a.x > 0).collect();
    out.sort_by(|a, b| (&a.name, a.x, a.y).cmp(&(&b.name, b.x, b.y)));
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers() {
        // Half a tile, turned round.
        let show = |s: u8| (0..4).map(|y| (0..4).map(|x| if covered(s, x, y) { '#' } else { '.' }).collect::<String>()).collect::<Vec<_>>();
        assert_eq!(show(0), ["####"; 4]);
        assert_eq!(show(6 << 2), ["##.."; 4]);
        assert_eq!(show(6 << 2 | 1), ["####", "####", "....", "...."]);
        assert_eq!(show(6 << 2 | 2), ["..##"; 4]);
        assert_eq!(show(6 << 2 | 3), ["....", "....", "####", "####"]);
    }

    #[test]
    fn reads_objects() {
        // Two of number 83, the second one moved a little, and one of number 84.
        let d = [84, 0x8e, 0x89, 0x27, 2, 0x80 | 0x28, 2, 0, 5, 0, 1, 1, 0x58, 0, 0];
        let l = locs(&d).unwrap();
        let at = |i: usize| (l[i].id, l[i].level, l[i].x, l[i].y, l[i].shape, l[i].turn);
        assert_eq!(l.len(), 3);
        assert_eq!((at(0), at(1), at(2)), ((83, 0, 58, 8, 9, 3), (83, 0, 58, 9, 10, 0), (84, 0, 0, 0, 22, 0)));
    }

    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn whole_world() {
        let dir = std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE");
        let c = Arc::new(Cache::new(crate::source::open_dir(std::path::Path::new(&dir)).unwrap(), None));
        let t = std::time::Instant::now();
        let m = Map::new(c.clone()).unwrap();
        println!("{} squares, {} names and icons, {} areas, {} ms", m.squares.len(), m.labels.len(), m.areas.len(), t.elapsed().as_millis());
        assert!(m.squares.len() > 5000 && m.labels.len() > 1000 && m.areas.len() > 400);
        assert_eq!(m.signs.len(), c.entries(idx::CONFIG, 36).unwrap().len(), "every sign can be read");
        // Every square can be read, and drawing one is quick.
        let t = std::time::Instant::now();
        let all: Vec<_> = m.squares.iter().copied().collect();
        let bad: Vec<_> = all.par_iter().filter(|s| m.read(**s).is_err()).collect();
        println!("read in {} ms", t.elapsed().as_millis());
        assert!(bad.is_empty(), "{} cannot be read: {:?}", bad.len(), &bad[..bad.len().min(5)]);
        for size in SIZES {
            m.draw((50, 50), 0, size).unwrap();
            let t = std::time::Instant::now();
            let i = m.draw((50, 50), 0, size).unwrap();
            println!("{size} pixels: {:.1} ms", t.elapsed().as_secs_f32() * 1000.0);
            assert_eq!((i.w, i.h), (size, size));
            assert!(i.px.as_chunks::<4>().0.iter().filter(|p| p[3] == 255).count() > size * size * 9 / 10);
        }
        // The bank of Varrock is open to see, and so is where bank booths stand.
        assert!(m.labels.iter().any(|l| m.signs[&l.what].name == "Varrock" && (3150..3270).contains(&l.x) && (3370..3500).contains(&l.y)));
        let booth = c.list(Kind::Object).unwrap().iter().filter(|r| r.name == "Bank booth").map(|r| r.id).find(|id| m.places(&[*id]).len() > 3).expect("a bank booth");
        let t = std::time::Instant::now();
        let p = m.places(&[booth]);
        println!("{} bank booths {booth} in {} ms", p.len(), t.elapsed().as_millis());
        assert!(p.len() as u32 <= m.counts[&booth]);
        // A picture across several squares is the same as its parts.
        let i = m.picture([3230, 3230], [100, 80], 0, 4, &Progress::default()).unwrap();
        let part = m.picture([3260, 3250], [10, 10], 0, 4, &Progress::default()).unwrap();
        assert_eq!((i.w, i.h, part.w), (400, 320, 40));
        let row = |i: &Img, x: usize, y: usize| i.px[(y * i.w + x) * 4..][..160].to_vec();
        assert!((0..40).all(|y| row(&i, 120, 200 + y) == row(&part, 0, y)));
        assert!(p.iter().all(|(x, y, l)| m.at(*x, *y, *l).iter().any(|o| o.id == booth)));
    }
}
