//! The way from one tile to another, as the game goes.
use super::clip::{AIR, Clip, EAST, FULL, NORTH, NORTH_EAST, NORTH_WEST, NOTHING, SOUTH, SOUTH_EAST, SOUTH_WEST, THING, WATER, WEST, at};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Going {
    #[default]
    Normal,
    /// Only over water.
    Water,
    /// Through everything, straight.
    Ghost,
}
/// The farthest one can go at once, in tiles to each side.
pub const FAR: i32 = 256;
/// So many tiles are looked at from the end first: most places without a way in are small.
const NEAR: usize = 3000;

/// A step, the wall in its way on the tile it leaves, and that on the tile it goes to.
type Step = ([i32; 2], u16, u16);
/// Straight ones first, so that ways have as few slanted steps as they can.
const STEPS: [Step; 8] = [
    ([1, 0], EAST, WEST),
    ([-1, 0], WEST, EAST),
    ([0, -1], SOUTH, NORTH),
    ([0, 1], NORTH, SOUTH),
    ([-1, -1], SOUTH_WEST, NORTH_EAST),
    ([1, -1], SOUTH_EAST, NORTH_WEST),
    ([-1, 1], NORTH_WEST, SOUTH_EAST),
    ([1, 1], NORTH_EAST, SOUTH_WEST),
];

/// Every tile after `from` up to `to`; nothing when there is no way.
/// One may start on a blocked tile, but not end there. Closed doors stay closed.
pub fn find(c: &Clip, level: u8, from: [i32; 2], to: [i32; 2], how: Going) -> Option<Vec<[i32; 2]>> {
    if from == to {
        return Some(vec![]);
    }
    let by = [to[0] - from[0], to[1] - from[1]];
    let far = by[0].abs().max(by[1].abs());
    if how == Going::Ghost {
        let part = |d: i32, i: i32| (d as f64 * i as f64 / far as f64).round() as i32;
        return Some((1..=far).map(|i| [from[0] + part(by[0], i), from[1] + part(by[1], i)]).collect());
    }
    if far >= FAR {
        return None;
    }
    let mut s = Search::new(c, level, from, how);
    // Some floors are only models. They are used when there is no way over real ground.
    let air = how == Going::Normal && level > 0;
    let goal = s.index(to);
    (air && s.flags(goal) & AIR == 0).then(|| s.way(to, FULL | AIR)).flatten().or_else(|| s.way(to, FULL))
}

struct Search<'a> {
    c: &'a Clip,
    level: u8,
    how: Going,
    from: [i32; 2],
    /// The south-western corner of what is searched.
    base: [i32; 2],
    /// Everything that is known, in columns from south to north.
    flags: Vec<u16>,
}
/// Tiles along one side of what is searched: whole squares, with at least a tile left on each side.
const SIDE: i32 = FAR * 2 + 64;
/// A square that has not been read yet.
const UNREAD: u16 = u16::MAX;

impl<'a> Search<'a> {
    fn new(c: &'a Clip, level: u8, from: [i32; 2], how: Going) -> Self {
        Self { c, level, how, from, base: from.map(|v| (v - FAR).div_euclid(64) * 64), flags: vec![UNREAD; (SIDE * SIDE) as usize] }
    }
    /// Place of a tile that is not too far away.
    fn index(&self, t: [i32; 2]) -> usize {
        ((t[0] - self.base[0]) * SIDE + t[1] - self.base[1]) as usize
    }
    fn flags(&mut self, i: usize) -> u16 {
        if self.flags[i] == UNREAD {
            self.read(i);
        }
        self.flags[i]
    }
    /// The whole square with this tile.
    fn read(&mut self, i: usize) {
        let k = [i as i32 / SIDE / 64, i as i32 % SIDE / 64];
        let g = self.c.grid([0, 1].map(|n| self.base[n] / 64 + k[n]));
        for x in 0..64 {
            for y in 0..64 {
                let t = [self.base[0] + k[0] * 64 + x, self.base[1] + k[1] * 64 + y];
                let near = (0..2).all(|n| (t[n] - self.from[n]).abs() < FAR);
                let n = self.index(t);
                self.flags[n] = g.as_ref().filter(|_| near).map_or(NOTHING, |g| at(g, self.level, t));
            }
        }
    }
    /// Whether these flags let somebody onto the tile.
    fn open(&self, f: u16, full: u16) -> bool {
        if self.how == Going::Water { f & (WATER | THING) == WATER } else { f & full == 0 }
    }
    /// Whether this step from a tile to another can be made.
    fn step(&mut self, i: usize, to: usize, (d, near, far): Step, full: u16) -> bool {
        let f = self.flags(to);
        if !self.open(f, full) {
            return false;
        }
        let slanted = d[0] != 0 && d[1] != 0;
        // Walls in the water only keep walkers out of it.
        if self.how != Going::Water {
            let (mut leave, mut enter) = (near, far);
            if slanted {
                let (x, y) = (if d[0] > 0 { (EAST, WEST) } else { (WEST, EAST) }, if d[1] > 0 { (NORTH, SOUTH) } else { (SOUTH, NORTH) });
                (leave, enter) = (leave | x.0 | y.0, enter | x.1 | y.1);
            }
            if f & enter != 0 || self.flags(i) & leave != 0 {
                return false;
            }
        }
        // No corners are cut.
        !slanted || [i as i32 + d[0] * SIDE, i as i32 + d[1]].into_iter().all(|i| {
            let f = self.flags(i as usize);
            self.open(f, full)
        })
    }
    fn way(&mut self, to: [i32; 2], full: u16) -> Option<Vec<[i32; 2]>> {
        let (start, end) = (self.index(self.from), self.index(to));
        let goal = self.flags(end);
        if !self.open(goal, full) || self.shut_in(start, end, full) {
            return None;
        }
        // The step that led to each tile, and one more.
        let mut came = vec![0u8; self.flags.len()];
        came[start] = 9;
        let mut next = vec![start];
        let mut n = 0;
        while let Some(i) = next.get(n).copied().filter(|i| *i != end) {
            n += 1;
            for (k, s) in STEPS.into_iter().enumerate() {
                let there = after(i, s.0);
                if came[there] == 0 && self.step(i, there, s, full) {
                    came[there] = k as u8 + 1;
                    next.push(there);
                }
            }
        }
        let (mut out, mut t) = (vec![], to);
        while t != self.from {
            out.push(t);
            let d = STEPS[(came[self.index(t)] as usize).checked_sub(1)?].0;
            t = [t[0] - d[0], t[1] - d[1]];
        }
        out.reverse();
        Some(out)
    }
    /// Whether the place around the end is a small one without a way in from the start.
    fn shut_in(&mut self, start: usize, end: usize, full: u16) -> bool {
        let mut seen = std::collections::HashSet::from([end]);
        let mut next = vec![end];
        let mut n = 0;
        while let Some(i) = next.get(n).copied() {
            if i == start || next.len() > NEAR {
                return false;
            }
            n += 1;
            for s in STEPS {
                let before = after(i, s.0.map(|d| -d));
                if seen.contains(&before) {
                    continue;
                }
                let f = self.flags(before);
                if (before == start || self.open(f, full)) && self.step(before, i, s, full) {
                    seen.insert(before);
                    next.push(before);
                }
            }
        }
        true
    }
}
fn after(i: usize, d: [i32; 2]) -> usize {
    (i as i32 + d[0] * SIDE + d[1]) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::clip::{self, tests::world};

    /// A map of text, north at the top: `#` is blocked, `~` water, `|` a wall to the west and `_` one to the south.
    fn made(rows: &[&str], from: [i32; 2]) -> Clip {
        let mut grids = std::collections::HashMap::new();
        for x in 0..2u8 {
            for y in 0..2u8 {
                grids.insert((x, y), vec![0u16; 4 * 4096]);
            }
        }
        let mut put = |x: i32, y: i32, bits: u16| grids.get_mut(&((x / 64) as u8, (y / 64) as u8)).unwrap()[((x % 64) * 64 + y % 64) as usize] |= bits;
        for (r, row) in rows.iter().enumerate() {
            for (i, ch) in row.chars().enumerate() {
                let (x, y) = (from[0] + i as i32, from[1] + (rows.len() - 1 - r) as i32);
                match ch {
                    '#' => put(x, y, THING),
                    '~' => put(x, y, WATER | clip::CLOSED),
                    '|' => {
                        put(x, y, WEST);
                        put(x - 1, y, EAST);
                    }
                    '_' => {
                        put(x, y, SOUTH);
                        put(x, y - 1, NORTH);
                    }
                    _ => {}
                }
            }
        }
        Clip::of(grids)
    }
    fn walk(c: &Clip, from: [i32; 2], to: [i32; 2]) -> Option<Vec<[i32; 2]>> {
        find(c, 0, from, to, Going::Normal)
    }

    #[test]
    fn straight_and_slanted() {
        let c = Clip::stage();
        assert_eq!(walk(&c, [5, 5], [5, 5]), Some(vec![]));
        assert_eq!(walk(&c, [5, 5], [8, 5]), Some(vec![[6, 5], [7, 5], [8, 5]]));
        assert_eq!(walk(&c, [5, 5], [7, 7]), Some(vec![[6, 6], [7, 7]]));
        // First slanted or first straight, but never longer than needed.
        assert_eq!(walk(&c, [5, 5], [12, 8]).unwrap().len(), 7);
        // Nothing outside.
        assert!(c.free(0, [63, 63]) && !c.free(0, [64, 5]) && !c.free(0, [-1, 5]));
        assert_eq!(walk(&c, [5, 5], [5, 64]), None);
        assert_eq!(walk(&c, [5, 5], [-1, 5]), None);
    }
    #[test]
    fn walls_and_corners() {
        // A wall between two tiles, open to the north.
        let c = made(&["....", "..|.", "..|.", "####"], [10, 9]);
        assert_eq!(walk(&c, [11, 10], [12, 10]), Some(vec![[11, 11], [11, 12], [12, 12], [12, 11], [12, 10]]));
        // Nobody cuts a corner.
        let c = made(&["..", "#."], [10, 10]);
        assert_eq!(walk(&c, [11, 10], [10, 11]), Some(vec![[11, 11], [10, 11]]));
        // The post of a slanted wall only stops slanted steps.
        let mut g = vec![0u16; 4 * 4096];
        g[5 * 64 + 5] = NORTH_EAST;
        g[6 * 64 + 6] = SOUTH_WEST;
        let c = Clip::of([((0, 0), g)]);
        assert_eq!(walk(&c, [5, 5], [6, 6]).unwrap().len(), 2);
        assert_eq!(walk(&c, [6, 6], [5, 5]).unwrap().len(), 2);
        assert_eq!(walk(&c, [6, 5], [5, 6]).unwrap().len(), 1);
    }
    #[test]
    fn through_the_door() {
        let c = made(&["#######", "#.....#", "#.....#", "###.###", "......."], [10, 10]);
        let way = walk(&c, [11, 13], [16, 10]).unwrap();
        assert!(way.contains(&[13, 11]) && way.contains(&[13, 12]) && way.contains(&[13, 10]), "{way:?}");
        let c = made(&["#######", "#.....#", "#######", "......."], [10, 10]);
        assert_eq!(walk(&c, [11, 12], [16, 10]), None);
        assert_eq!(walk(&c, [16, 10], [11, 12]), None);
        // Away from a blocked tile, but not onto one.
        assert!(walk(&c, [10, 11], [11, 10]).is_some());
        assert_eq!(walk(&c, [11, 10], [10, 11]), None);
    }
    #[test]
    fn over_the_border() {
        let c = made(&["......", "...|..", "...|..", "......"], [61, 62]);
        let way = walk(&c, [63, 64], [64, 64]).unwrap();
        assert_eq!(way.len(), 3, "{way:?}");
        assert_eq!(walk(&c, [60, 50], [70, 60]).unwrap().len(), 10);
    }
    #[test]
    fn water_and_ghosts() {
        let c = made(&["..~~~", "~~~#~", "....~"], [10, 10]);
        let swim = |a, b| find(&c, 0, a, b, Going::Water);
        assert_eq!(swim([10, 11], [14, 10]), Some(vec![[11, 11], [12, 11], [12, 12], [13, 12], [14, 12], [14, 11], [14, 10]]));
        assert_eq!(swim([10, 11], [10, 10]), None);
        assert_eq!(walk(&c, [10, 10], [10, 11]), None);
        let way = find(&c, 0, [10, 10], [16, 12], Going::Ghost).unwrap();
        assert_eq!((way.len(), way[5]), (6, [16, 12]));
        assert!(way.iter().any(|t| !c.free(0, *t)));
        assert!(find(&c, 0, [10, 10], [-900, 5000], Going::Ghost).is_some());
    }

    /// Real places. RSCT_CACHE=folder
    #[test]
    #[ignore]
    fn ways_in_the_world() {
        let c = Clip::new(world());
        let go = |level: u8, from: [i32; 2], to: [i32; 2], how: Going| {
            let first = crate::sys::Instant::now();
            find(&c, level, from, to, how);
            let first = first.elapsed();
            let t = crate::sys::Instant::now();
            let way = find(&c, level, from, to, how);
            println!("{from:?} to {to:?} on {level}, {how:?}: {:?} steps, {first:?} first, then {:?}", way.as_ref().map(|w| w.len()), t.elapsed());
            way
        };
        let on = |way: &[[i32; 2]], x: std::ops::RangeInclusive<i32>| way.iter().filter(|t| x.contains(&t[0])).map(|t| t[1]).collect::<Vec<_>>();
        // Out of the castle of Lumbridge: through its door and the gate, not the walls.
        let way = go(0, [3215, 3214], [3236, 3225], Going::Normal).unwrap();
        assert!(on(&way, 3216..=3217).iter().chain(&on(&way, 3226..=3229)).all(|y| (3218..=3219).contains(y)), "{way:?}");
        // The hall is behind a closed door.
        assert_eq!(go(0, [3208, 3222], [3222, 3218], Going::Normal), None);
        // Over the bridge, not the river.
        let way = go(0, [3234, 3230], [3258, 3230], Going::Normal).unwrap();
        assert!(on(&way, 3242..=3250).iter().all(|y| (3225..=3226).contains(y)), "{way:?}");
        // Into the castle of Falador over its bridge.
        let way = go(0, [2965, 3375], [2965, 3340], Going::Normal).unwrap();
        assert!(way.iter().filter(|t| (3355..=3360).contains(&t[1])).all(|t| (2964..=2966).contains(&t[0])), "{way:?}");
        // Along the first floor.
        assert_eq!(go(1, [3207, 3210], [3207, 3228], Going::Normal).unwrap().len(), 18);
        // Floors that are only models.
        assert!(go(1, [2907, 3334], [2909, 3336], Going::Normal).is_some());
        // Water: the river ends at the bridge.
        assert!(go(0, [3246, 3220], [3258, 3210], Going::Water).unwrap().iter().all(|t| c.water(0, *t)));
        assert_eq!(go(0, [3241, 3218], [3238, 3255], Going::Water), None);
        go(0, [3001, 3345], [2952, 3345], Going::Water);
        // Far away, and where nobody can go.
        go(0, [3222, 3218], [3213, 3428], Going::Normal);
        go(0, [3222, 3218], [3103, 3333], Going::Normal);
        go(0, [3015, 3240], [2920, 3170], Going::Normal);
        go(0, [3015, 3240], [2850, 3340], Going::Normal);
    }
}
