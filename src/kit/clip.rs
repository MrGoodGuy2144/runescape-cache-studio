//! Where one can walk.
use crate::cache::{Kind, num};
use crate::core::idx;
use crate::map::{Loc, SIDE, placed};
use crate::world::World;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

/// Walls on the sides of a tile, and on its corners.
pub(crate) const NORTH: u16 = 1;
pub(crate) const EAST: u16 = 2;
pub(crate) const SOUTH: u16 = 4;
pub(crate) const WEST: u16 = 8;
pub(crate) const NORTH_EAST: u16 = 16;
pub(crate) const SOUTH_EAST: u16 = 32;
pub(crate) const SOUTH_WEST: u16 = 64;
pub(crate) const NORTH_WEST: u16 = 128;
/// Something stands there.
pub(crate) const THING: u16 = 256;
/// The ground itself is closed, such as deep water and what lies inside of rocks.
pub(crate) const CLOSED: u16 = 512;
/// An upper floor without ground. The game does not stop anybody there: many floors are only models.
pub(crate) const AIR: u16 = 1024;
pub(crate) const WATER: u16 = 2048;
/// Not on the map.
pub(crate) const NOTHING: u16 = 4096;
/// What nobody can walk on.
pub(crate) const FULL: u16 = THING | CLOSED | NOTHING;

const TILES: usize = SIDE * SIDE;
/// The most squares to remember.
const MOST: usize = 600;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Flags of a square: four levels of 64 columns with 64 tiles from south to north.
pub(crate) type Grid = Vec<u16>;
/// Flags for one tile, counted from the south-western corner of the square; it may lie in one next to it.
type Mark = (usize, [i32; 2], u16);
/// A square without what its neighbours put there, and what it puts into them.
struct Part {
    own: Grid,
    out: Vec<Mark>,
}

/// How much something is in the way.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Firm {
    No,
    /// Also where it lies on the ground.
    Ground,
    /// Only as a wall or an object.
    Yes,
}
#[derive(Clone, Copy, Debug)]
struct Body {
    size: [u8; 2],
    firm: Firm,
}

pub struct Clip {
    /// None for places that are made up, which are all in `grids`.
    world: Option<Arc<World>>,
    grids: Mutex<HashMap<(u8, u8), Option<Arc<Grid>>>>,
    parts: Mutex<HashMap<(u8, u8), Option<Arc<Part>>>>,
    /// None for what is not there.
    bodies: Mutex<HashMap<u32, Option<Body>>>,
    /// Kinds of ground that are water.
    wet: Mutex<HashMap<u16, bool>>,
}
impl Clip {
    /// Reads squares of the map when they are asked for.
    pub fn new(world: Arc<World>) -> Self {
        Self { world: Some(world), ..Self::of([]) }
    }
    /// The empty stage: 64 x 64 tiles without obstacles.
    pub fn stage() -> Self {
        Self::of([((0, 0), vec![0; 4 * TILES])])
    }
    pub(crate) fn of(grids: impl IntoIterator<Item = ((u8, u8), Grid)>) -> Self {
        Self { world: None, grids: Mutex::new(grids.into_iter().map(|(k, g)| (k, Some(Arc::new(g)))).collect()), parts: Default::default(), bodies: Default::default(), wet: Default::default() }
    }
    /// Whether one can stand on a tile. On upper floors also where there is no ground, as in the game:
    /// see `solid`.
    pub fn free(&self, level: u8, tile: [i32; 2]) -> bool {
        self.flags(level, tile) & FULL == 0
    }
    /// Whether the map has ground on this floor. Some floors are only models, and say no.
    pub fn solid(&self, level: u8, tile: [i32; 2]) -> bool {
        self.flags(level, tile) & (AIR | NOTHING) == 0
    }
    /// Whether a tile is water without anything in it.
    pub fn water(&self, level: u8, tile: [i32; 2]) -> bool {
        self.flags(level, tile) & (WATER | THING) == WATER
    }
    pub(crate) fn flags(&self, level: u8, [x, y]: [i32; 2]) -> u16 {
        self.grid([x.div_euclid(64), y.div_euclid(64)]).map_or(NOTHING, |g| at(&g, level, [x, y]))
    }
    /// The flags of a square of the map; nothing where there is none.
    pub(crate) fn grid(&self, [x, y]: [i32; 2]) -> Option<Arc<Grid>> {
        let key = (u8::try_from(x).ok().filter(|x| *x < 128)?, u8::try_from(y).ok()?);
        if let Some(g) = lock(&self.grids).get(&key) {
            return g.clone();
        }
        let w = self.world.as_ref()?;
        // Walls belong to both sides, and large objects reach into the next square.
        let near: Vec<[i32; 2]> = (0..9).map(|i| [i / 3 - 1, i % 3 - 1]).collect();
        let parts: Vec<_> = near.par_iter().map(|d| Some((*d, self.part(w, (u8::try_from(x + d[0]).ok()?, u8::try_from(y + d[1]).ok()?))?))).collect();
        let g = parts[4].as_ref().map(|own| {
            let mut g = own.1.own.clone();
            for ([dx, dy], p) in parts.iter().flatten().filter(|p| p.0 != [0, 0]) {
                for (level, [x, y], bits) in &p.out {
                    mark(&mut g, *level, [x + dx * 64, y + dy * 64], *bits);
                }
            }
            Arc::new(g)
        });
        let mut all = lock(&self.grids);
        if all.len() >= MOST {
            all.clear();
        }
        all.insert(key, g.clone());
        g
    }
    fn part(&self, w: &World, at: (u8, u8)) -> Option<Arc<Part>> {
        if at.0 >= 128 {
            return None;
        }
        if let Some(p) = lock(&self.parts).get(&at) {
            return p.clone();
        }
        let p = self.read(w, at).map(Arc::new);
        let mut all = lock(&self.parts);
        if all.len() >= MOST {
            all.clear();
        }
        all.insert(at, p.clone());
        p
    }
    fn read(&self, w: &World, at: (u8, u8)) -> Option<Part> {
        let ground = w.ground(at)?;
        // Bridges are stored one level higher than one walks there.
        let bridge = |x: usize, y: usize| (ground.flags[TILES + x * SIDE + y] >> 1 & 1) as usize;
        let mut p = Part { own: vec![0; 4 * TILES], out: vec![] };
        for i in 0..4 * TILES {
            let (level, x, y) = (i / TILES, i / SIDE % SIDE, i % SIDE);
            let high = level + bridge(x, y);
            if high > 3 {
                p.own[i] = AIR;
                continue;
            }
            let (some, over, deep) = ground.tile(high, x, y);
            let wet = deep || *lock(&self.wet).entry(over).or_insert_with(|| w.wet(over));
            p.own[i] = if ground.flags[high * TILES + x * SIDE + y] & 1 != 0 { CLOSED } else { 0 } | if wet { WATER } else { 0 } | if some || level == 0 { 0 } else { AIR };
        }
        let all = w.c.entries_once(idx::MAPS, at.0 as u32 | (at.1 as u32) << 7).ok()?;
        for (l, _) in all.iter().find(|e| e.0 == 0).and_then(|e| placed(&e.1).ok()).unwrap_or_default() {
            let Some(level) = (l.level as usize).checked_sub(bridge(l.x as usize, l.y as usize)) else { continue };
            if let Some(b) = self.body(w, l.id) {
                stamp(&l, b, |tile, bits| {
                    if !mark(&mut p.own, level, tile, bits) {
                        p.out.push((level, tile, bits));
                    }
                });
            }
        }
        Some(p)
    }
    fn body(&self, w: &World, id: u32) -> Option<Body> {
        if let Some(b) = lock(&self.bodies).get(&id) {
            return *b;
        }
        let b = w.c.config(Kind::Object, id).ok().and_then(|m| {
            // Things that change are as firm as they say themselves, whatever they look like,
            // but some are not there at all for someone new to the game.
            let changes = ["variants", "variants_2", "variants_old", "variants_2_old"].iter().any(|k| m.contains_key(*k)) && !m.contains_key("models");
            if changes && w.stages.look(Kind::Object, id, &m).is_none_or(|f| f.1) {
                return None;
            }
            let side = |k: &str| num(&m, k).unwrap_or(1).clamp(1, 64) as u8;
            Some(Body { size: [side("width"), side("length")], firm: firm(m.keys().map(|k| k.as_str())) })
        });
        lock(&self.bodies).insert(id, b);
        b
    }
}
/// The fields stand in the order of the file, and the last one counts.
fn firm<'a>(keys: impl Iterator<Item = &'a str>) -> Firm {
    keys.fold(Firm::Yes, |f, k| match k {
        "walkable" => Firm::No,
        "blocks_movement" => Firm::Ground,
        _ => f,
    })
}
pub(crate) fn at(g: &Grid, level: u8, [x, y]: [i32; 2]) -> u16 {
    g[level.min(3) as usize * TILES + ((x & 63) << 6 | y & 63) as usize]
}
/// False when the tile is not in the square.
fn mark(g: &mut Grid, level: usize, [x, y]: [i32; 2], bits: u16) -> bool {
    let inside = (0..64).contains(&x) && (0..64).contains(&y);
    if inside {
        g[level * TILES + (x << 6 | y) as usize] |= bits;
    }
    inside
}
/// The tiles where an object is in the way.
fn stamp(l: &Loc, b: Body, mut put: impl FnMut([i32; 2], u16)) {
    let (x, y, turn) = (l.x as i32, l.y as i32, l.turn as usize & 3);
    let mut wall = |(dx, dy, near, far): (i32, i32, u16, u16)| {
        put([x, y], near);
        put([x + dx, y + dy], far);
    };
    const SIDES: [(i32, i32, u16, u16); 4] = [(-1, 0, WEST, EAST), (0, 1, NORTH, SOUTH), (1, 0, EAST, WEST), (0, -1, SOUTH, NORTH)];
    const CORNERS: [(i32, i32, u16, u16); 4] = [(-1, 1, NORTH_WEST, SOUTH_EAST), (1, 1, NORTH_EAST, SOUTH_WEST), (1, -1, SOUTH_EAST, NORTH_WEST), (-1, -1, SOUTH_WEST, NORTH_EAST)];
    match (l.shape, b.firm) {
        (_, Firm::No) => {}
        (0, _) => wall(SIDES[turn]),
        (1 | 3, _) => wall(CORNERS[turn]),
        (2, _) => {
            wall(SIDES[turn]);
            wall(SIDES[turn + 1 & 3]);
        }
        // Only hangs on a wall.
        (4..=8, _) => {}
        (22, f) => {
            if f == Firm::Ground {
                put([x, y], THING);
            }
        }
        _ => {
            let [w, h] = if turn & 1 != 0 { [b.size[1], b.size[0]] } else { b.size };
            (0..w as i32 * h as i32).for_each(|i| put([x + i / h as i32, y + i % h as i32], THING));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::cache::Cache;
    use crate::image2d::Img;
    use crate::places::Places;

    pub(crate) fn world() -> Arc<World> {
        let c = Cache::new(crate::source::open_dir(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").as_ref()).unwrap(), None);
        Arc::new(World::new(Arc::new(c), 64).unwrap())
    }
    /// The people of the wiki stand where one can stand. RSCT_CACHE=folder
    #[test]
    #[ignore]
    fn people_stand_on_free_tiles() {
        let w = world();
        let c = Clip::new(w.clone());
        let mut count = [[0usize; 8]; 4];
        for (id, (x, y, level)) in Places::new(&w.c).unwrap().people(&w.c) {
            let f = c.flags(level, [x as i32, y as i32]);
            let n = &mut count[level as usize & 3];
            n[0] += 1;
            for (i, b) in [THING, CLOSED, AIR, WATER, NOTHING].into_iter().enumerate() {
                n[i + 1] += (f & b != 0) as usize;
            }
            n[6] += (f & FULL != 0) as usize;
            if std::env::var_os("RSCT_LIST").is_some() && f & FULL != 0 {
                println!("{x},{y},{level}\t{f:#x}\t{id}\t{}", w.c.name_of("npc", id as i64).unwrap_or_default());
            }
        }
        println!("all, thing, closed, air, water, nothing, full: {count:?}");
        // Some fly or swim, and some places are not right to the tile.
        assert!(count[0][0] > 20000 && count[0][1] * 25 < count[0][0] && count[0][6] * 10 < count[0][0]);
    }
    /// Pictures of the flags beside the map. RSCT_CACHE=folder RSCT_OUT=folder RSCT_AT="name,x,y,level;..."
    #[test]
    #[ignore]
    fn clip_pictures() {
        const P: usize = 12;
        let w = world();
        let c = Clip::new(w.clone());
        let m = crate::map::Map::new(w.c.clone()).unwrap();
        for place in std::env::var("RSCT_AT").unwrap_or("lumbridge,3200,3200,0".into()).split(';') {
            let v: Vec<&str> = place.split(',').collect();
            let [x0, y0, level] = [1, 2, 3].map(|i| v[i].parse::<i32>().unwrap());
            let mut out = Img::new(128 * P, 64 * P);
            let map = m.picture([x0 as u32, y0 as u32], [64, 64], level as u8, P / 2, &Default::default()).unwrap();
            for py in 0..64 * P {
                for px in 0..64 * P {
                    let i = (py * out.w + px) * 4;
                    let j = (py / 2 * map.w + px / 2) * 4;
                    out.px[i..i + 4].copy_from_slice(&map.px[j..j + 4]);
                    let (tx, ty) = (x0 + (px / P) as i32, y0 + 63 - (py / P) as i32);
                    let (ix, iy) = (px % P, P - 1 - py % P);
                    let f = c.flags(level as u8, [tx, ty]);
                    let has = |b: u16| f & b != 0;
                    let mut col = if has(NOTHING) { [0, 0, 0] } else if has(AIR) { [40, 40, 60] } else if has(THING) { [200, 120, 60] } else if has(WATER) && has(CLOSED) { [50, 80, 200] } else if has(WATER) { [120, 190, 255] } else if has(CLOSED) { [120, 40, 120] } else { [225, 235, 215] };
                    let (lo, hi) = (2, P - 3);
                    if has(NORTH) && iy > hi || has(SOUTH) && iy < lo || has(EAST) && ix > hi || has(WEST) && ix < lo {
                        col = [230, 0, 0];
                    }
                    if has(NORTH_EAST) && ix > hi && iy > hi || has(NORTH_WEST) && ix < lo && iy > hi || has(SOUTH_EAST) && ix > hi && iy < lo || has(SOUTH_WEST) && ix < lo && iy < lo {
                        col = [0, 150, 0];
                    }
                    if (ix == 0 || iy == 0) && col[0] > 40 && col != [230, 0, 0] && (if ix == 0 { tx } else { ty }) % 8 == 0 {
                        col = col.map(|c| c / 2);
                    }
                    let i = (py * out.w + 64 * P + px) * 4;
                    out.px[i..i + 4].copy_from_slice(&[col[0], col[1], col[2], 255]);
                }
            }
            std::fs::write(std::path::Path::new(&std::env::var("RSCT_OUT").unwrap()).join(format!("{}.png", v[0])), out.png().unwrap()).unwrap();
        }
    }
}
