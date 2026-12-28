//! Particles: sparks, smoke and glows that the game lets loose from places on a model.
//! Everything follows from the time alone, so any moment can be drawn and films loop.
use crate::anim::{Motion, Rest};
use crate::cache::Cache;
use crate::core::Reader;
use crate::model::Model;
use crate::raster::Scene;
use anyhow::{Result, anyhow, bail, ensure};

pub type Vec3 = [f32; 3];
type Turn = [Vec3; 3];
/// The game moves particles fifty times a second.
const TICKS: f32 = 50.0;
/// Seconds after which the particles of a model without movement repeat.
pub const LOOP: f32 = 4.0;
/// Enough for the busiest effects, and a limit for damaged files.
const MOST: usize = 6000;

/// A place on a model where particles come from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Emitter {
    pub kind: u32,
    /// Corners of a triangle among the vertices of the model. No part draws them, but they move
    /// with its bones like all others.
    pub at: [u32; 3],
}

/// How the particles of one kind look and move.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spark {
    /// Direction in radians: around, and height with a quarter turn for straight up. Without
    /// any it is the way the emitter looks.
    around: [f32; 2],
    height: [f32; 2],
    /// Model units per tick.
    speed: [f32; 2],
    end_speed: Option<f32>,
    size: [f32; 2],
    end_size: Option<f32>,
    /// Ticks.
    life: [f32; 2],
    /// New ones per tick.
    rate: [f32; 2],
    /// Red, green, blue and how solid.
    colour: [[f32; 4]; 2],
    end_colour: Option<[f32; 4]>,
    /// Part of its life after which speed, size, colour and solidity have reached their end.
    by: [f32; 4],
    angle: [f32; 2],
    turn: [f32; 2],
    effectors: Vec<u32>,
    /// What wind and gravity add to the direction each tick.
    push: Vec3,
    pub material: Option<u32>,
}
/// One particle at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sprite {
    pub pos: Vec3,
    pub size: [f32; 2],
    pub angle: f32,
    pub colour: [f32; 4],
    pub material: i32,
    pub face: Face,
    /// Adds its light instead of covering what is behind.
    pub glow: bool,
    /// Where it counts as being when particles cover each other: the layers of a newer effect
    /// lie on top of each other in their own order.
    pub sort: Vec3,
    /// Its part of the texture: left, top, width and height.
    pub tile: [f32; 4],
}
/// Which way a particle looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Face {
    Camera,
    /// To the camera, but stretched along its way.
    Along(Vec3),
    /// Fixed, with these directions for right and up.
    Flat([Vec3; 2]),
}
/// What an emitter lets loose: the game has two systems.
pub enum Source {
    Old(Spark),
    New(crate::vfx::Effect),
}
impl Source {
    pub fn load(c: &Cache, kind: u32) -> Result<Self> {
        if kind & 0x8000 == 0 {
            return Ok(Self::Old(Spark::load(c, kind)?));
        }
        let e = c.entries(crate::core::idx::VFX, kind & 0x7fff)?;
        Ok(Self::New(crate::vfx::Effect::parse(&e.first().ok_or_else(|| anyhow!("empty effect"))?.1)?))
    }
    /// Seconds until what is left behind is gone.
    pub fn lasts(&self) -> f32 {
        match self {
            Self::Old(s) => s.life[0].max(s.life[1]) / TICKS,
            Self::New(e) => e.lasts(),
        }
    }
    pub fn materials(&self) -> Vec<i32> {
        match self {
            Self::Old(s) => s.material.map(|m| m as i32).into_iter().collect(),
            Self::New(e) => e.materials().collect(),
        }
    }
}

fn argb(c: u32) -> [f32; 4] {
    [16, 8, 0, 24].map(|s| (c >> s & 255) as f32 / 255.0)
}
impl Spark {
    pub fn parse(d: &[u8]) -> Result<Self> {
        let mut r = Reader::new(d);
        let mut s = Self { by: [1.0; 4], ..Default::default() };
        let angle = |v: u16| v as f32 / 2048.0 * std::f32::consts::TAU;
        let small = |v: u16| v as i16 as f32 / 2048.0 * std::f32::consts::TAU;
        let speed = |v: u32| v as i32 as f32 / (1 << 18) as f32;
        let size = |v: u16| v as f32 * 4.0;
        let part = |v: u8| (v as f32 / 100.0).max(0.001);
        loop {
            match r.u8()? {
                0 => break,
                1 => (s.around, s.height) = ([angle(r.u16()?), angle(r.u16()?)], [angle(r.u16()?), angle(r.u16()?)]),
                3 => s.speed = [speed(r.u32()?), speed(r.u32()?)],
                5 => s.size = [size(r.u16()?); 2],
                6 => s.colour = [argb(r.u32()?), argb(r.u32()?)],
                7 => s.life = [r.u16()? as f32, r.u16()? as f32],
                8 => s.rate = [r.u16()? as f32 / 64.0, r.u16()? as f32 / 64.0],
                9 | 10 | 25 => {
                    for _ in 0..r.u8()? {
                        s.effectors.push(r.u16()? as u32);
                    }
                }
                15 => s.material = Some(r.u16()? as u32),
                18 => s.end_colour = Some(argb(r.u32()?)),
                20 => s.by[2] = part(r.u8()?),
                21 => s.by[3] = part(r.u8()?),
                22 => s.end_speed = Some(speed(r.u32()?)),
                23 => s.by[0] = part(r.u8()?),
                27 => s.end_size = Some(size(r.u16()?)),
                28 => s.by[1] = part(r.u8()?),
                29 => {
                    s.turn = if r.u8()? == 0 { [small(r.u16()?); 2] } else { [small(r.u16()?), small(r.u16()?)] };
                }
                31 => s.size = [size(r.u16()?), size(r.u16()?)],
                35 => {
                    if r.u8()? == 0 {
                        s.angle = [small(r.u16()?); 2];
                    } else {
                        s.angle = [small(r.u16()?), small(r.u16()?)];
                        r.u8()?;
                    }
                }
                // Levels of detail and other limits.
                2 | 12 | 13 | 19 => drop(r.u8()?),
                4 | 14 | 17 => drop(r.u16()?),
                16 => drop(r.take(6)?),
                24 | 26 | 30 | 32 | 33 | 34 | 36 => {}
                op => bail!("unknown particle property {op}"),
            }
        }
        ensure!(r.remaining() == 0, "particle settings are too long");
        Ok(s)
    }
    pub fn load(c: &Cache, id: u32) -> Result<Self> {
        let find = |archive: u32, id: u32| {
            let all = c.entries(crate::core::idx::PARTICLES, archive)?;
            let i = all.binary_search_by_key(&id, |x| x.0).map_err(|_| anyhow!("particle setting {archive}/{id} does not exist"))?;
            anyhow::Ok(all[i].1.clone())
        };
        let mut s = Self::parse(&find(0, id)?)?;
        for e in &s.effectors {
            if let Some(p) = find(1, *e).and_then(|d| effector(&d))? {
                (0..3).for_each(|i| s.push[i] += p[i]);
            }
        }
        Ok(s)
    }
    fn born(&self, dice: &mut Dice, corners: &[Vec3; 3], age: f32) -> Option<Sprite> {
        let life = dice.within(self.life).max(1.0);
        // Always the same number of throws, whatever happens to it.
        let (mut p, mut q) = (dice.next(), dice.next());
        let (around, height, speed) = (dice.within(self.around), dice.within(self.height), dice.within(self.speed));
        let (size, shade) = (dice.within(self.size), dice.next());
        let (angle, turn) = (dice.within(self.angle), dice.within(self.turn));
        if !(0.0..life).contains(&age) {
            return None;
        }
        if p + q > 1.0 {
            (p, q) = (1.0 - p, 1.0 - q);
        }
        let [a, b, c] = corners;
        let (u, v): (Vec3, Vec3) = (std::array::from_fn(|i| b[i] - a[i]), std::array::from_fn(|i| c[i] - a[i]));
        let up = unit(cross(u, v))?;
        let free = self.around == [0.0; 2] && self.height == [0.0; 2];
        let mut dir = if free { up } else { [around.sin() * height.cos(), height.sin(), around.cos() * height.cos()] };
        let mut pos: Vec3 = std::array::from_fn(|i| a[i] + u[i] * p + v[i] * q);
        let done = age / life;
        let mix = |from: f32, to: Option<f32>, by: f32, done: f32| to.map_or(from, |to| from + (to - from) * (done / by).min(1.0));
        let mut t = 0.0;
        while t < age {
            let step = (age - t).min(1.0);
            let v = mix(speed, self.end_speed, self.by[0], t / life) * step;
            (0..3).for_each(|i| {
                dir[i] += self.push[i] * step;
                pos[i] += dir[i] * v;
            });
            t += 1.0;
        }
        let colour = std::array::from_fn(|i| {
            let from = self.colour[0][i] + (self.colour[1][i] - self.colour[0][i]) * shade;
            mix(from, self.end_colour.map(|c| c[i]), self.by[if i == 3 { 3 } else { 2 }], done)
        });
        let size = [mix(size, self.end_size, self.by[1], done); 2];
        Some(Sprite { pos, size, angle: angle + turn * age, colour, material: self.material.map_or(-1, |m| m as i32), face: Face::Camera, glow: false, sort: pos, tile: [0.0, 0.0, 1.0, 1.0] })
    }
}
/// The steady push of a wind or gravity. Those with a reach need a place and are left out.
fn effector(d: &[u8]) -> Result<Option<Vec3>> {
    let mut r = Reader::new(d);
    let (mut push, mut near) = ([0.0; 3], false);
    loop {
        match r.u8()? {
            0 => break,
            1 => drop(r.u16()?),
            2 | 6 => drop(r.u8()?),
            3 => push = [r.u32()?, r.u32()?, r.u32()?].map(|v| v as i32 as f32 / 32767.0),
            4 => {
                near = r.u8()? > 0;
                r.u32()?;
            }
            8..=10 => {}
            op => bail!("unknown effector property {op}"),
        }
    }
    // Down is positive in the game.
    Ok((!near).then_some([push[0], -push[1], push[2]]))
}

/// Right, up and back as columns, from the triangle of an emitter.
fn axes(c: &[Vec3; 3]) -> Option<Turn> {
    let to = |i: usize, j: usize| -> Vec3 { std::array::from_fn(|x| c[j][x] - c[i][x]) };
    let x = unit(to(1, 2))?;
    let y = unit(cross(to(0, 1), to(0, 2)))?;
    let z = cross(x, y);
    Some(std::array::from_fn(|i| [x[i], y[i], z[i]]))
}
/// How an effect sits on the triangle of its emitter: before anything moves it is only tilted
/// so that its up is where the triangle looks, whichever corner comes first.
fn seat(c: &[Vec3; 3]) -> Turn {
    let Some(own) = axes(c) else { return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] };
    let [a, b, d] = own.map(|r| r[1]);
    let tilted = if b < -0.9999 {
        [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]]
    } else {
        let k = 1.0 / (1.0 + b);
        [[1.0 - a * a * k, a, -a * d * k], [-a, b, -d], [-a * d * k, d, 1.0 - d * d * k]]
    };
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|n| own[n][i] * tilted[n][j]).sum()))
}
/// Place and direction of an emitter between two steps.
fn frame(path: &[[Vec3; 3]], seat: &Turn, step: f32) -> Option<crate::vfx::Frame> {
    let (a, b, k) = (step as usize % path.len(), (step as usize + 1) % path.len(), step.fract());
    // From the last step to the first it may jump.
    let k = if b < a { 0.0 } else { k };
    let c: [Vec3; 3] = std::array::from_fn(|i| std::array::from_fn(|j| path[a][i][j] * (1.0 - k) + path[b][i][j] * k));
    let own = axes(&c)?;
    let pos = std::array::from_fn(|i| (c[0][i] + c[1][i] + c[2][i]) / 3.0);
    Some(crate::vfx::Frame { turn: std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|n| own[i][n] * seat[n][j]).sum())), pos })
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn unit(a: Vec3) -> Option<Vec3> {
    let l = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    (l > 1e-6).then(|| a.map(|x| x / l))
}
/// Chance that is the same every time.
pub struct Dice(pub u64);
impl Dice {
    pub fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ self.0 >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ z >> 31) >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn within(&mut self, r: [f32; 2]) -> f32 {
        r[0] + (r[1] - r[0]) * self.next()
    }
}

/// An emitter: its kind, how the effect sits on it and where it is at each step of the round.
struct From {
    kind: std::sync::Arc<Source>,
    seat: Turn,
    path: Vec<[Vec3; 3]>,
}
/// All particles of a model during one round of its movement.
pub struct Cloud {
    from: Vec<From>,
    /// Length of the round in ticks, and ticks per step.
    ticks: usize,
    step: usize,
}
impl Cloud {
    pub fn new(s: &Scene, anim: Option<(&dyn Motion, &Rest)>) -> Self {
        let ticks = ((anim.map_or(LOOP, |a| a.0.length()) * TICKS).round() as usize).max(1);
        let step = ticks.div_ceil(500);
        let on: Vec<(&Emitter, _)> = s.model.emitters.iter().filter_map(|e| Some((e, s.sparks.get(&e.kind)?.clone()))).collect();
        // Only the corners of the emitters have to be moved.
        let few = Model { verts: on.iter().flat_map(|e| e.0.at.map(|i| s.model.verts[i as usize])).collect(), ..Default::default() };
        let mut from: Vec<_> = on.iter().map(|(e, k)| From { kind: k.clone(), seat: seat(&e.at.map(|i| s.model.verts[i as usize].pos)), path: vec![] }).collect();
        if from.is_empty() {
            return Self { from, ticks, step };
        }
        for t in 0..if anim.is_some() { ticks.div_ceil(step) } else { 1 } {
            let pose = anim.map(|(a, r)| a.pose(&few, r, (t * step) as f32 / TICKS));
            for (n, (e, _)) in on.iter().enumerate() {
                from[n].path.push(std::array::from_fn(|k| match &pose {
                    None => few.verts[n * 3 + k].pos,
                    Some(p) if p.len() == few.verts.len() => p[n * 3 + k].0,
                    // Some movements know their own model only.
                    Some(p) => p.get(e.at[k] as usize).map_or([0.0; 3], |p| p.0),
                }));
            }
        }
        Self { from, ticks, step }
    }
    /// The particles at a time in seconds, in any order. Those that are not bound to the model
    /// are left behind when it goes over the ground with this speed.
    pub fn at(&self, seconds: f32, speed: [f32; 2]) -> Vec<Sprite> {
        let now = (seconds * TICKS).rem_euclid(self.ticks as f32);
        let mut out = vec![];
        for (n, From { kind, seat, path }) in self.from.iter().enumerate() {
            let k = match &**kind {
                Source::Old(k) => k,
                Source::New(e) => {
                    let at = |t: f32| frame(path, seat, (t * TICKS).rem_euclid(self.ticks as f32) / self.step as f32);
                    e.sprites(n as u64, now / TICKS, self.ticks as f32 / TICKS, &at, speed, MOST, &mut out);
                    continue;
                }
            };
            let oldest = k.life[0].max(k.life[1]).min(1000.0).ceil() as i64;
            for tick in now as i64 - oldest..=now as i64 {
                let same = tick.rem_euclid(self.ticks as i64) as usize;
                let corners = &path[(same / self.step).min(path.len() - 1)];
                let mut dice = Dice((n as u64) << 32 | same as u64);
                let many = (dice.within(k.rate) + dice.next()) as usize;
                for _ in 0..many.min(MOST) {
                    let age = now - tick as f32 - dice.next();
                    let gone = speed.map(|v| v * age / TICKS);
                    out.extend(k.born(&mut dice, corners, age).filter(|s| s.colour[3] > 0.004 && s.size[0] > 0.0).map(|mut s| {
                        (s.pos[0], s.pos[2]) = (s.pos[0] - gone[0], s.pos[2] - gone[1]);
                        Sprite { sort: s.pos, ..s }
                    }));
                }
                if out.len() > MOST {
                    return out;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Like number 899.
    const LIGHT: &str = "01000007ff024202bf030080000000a000001f000100021b00021c6407001400280800 4000c00a0100060cff0dff0e006410017fff7fff01130114281a15641600500000176406 78ffffff6499ccff124bccffff00";
    fn light() -> Spark {
        let hex: Vec<u8> = LIGHT.bytes().filter(|b| *b != b' ').collect();
        Spark::parse(&hex.chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap()).collect::<Vec<_>>()).unwrap()
    }
    #[test]
    fn settings() {
        let s = light();
        assert_eq!((s.life, s.rate, s.speed), ([20.0, 40.0], [1.0, 3.0], [32.0, 40.0]));
        assert_eq!((s.effectors.as_slice(), s.material, s.by), (&[6][..], None, [1.0, 1.0, 0.4, 1.0]));
        assert!(Spark::parse(&[99, 0]).is_err() && Spark::parse(&[26, 0, 0]).is_err());
    }
    #[test]
    fn repeats_and_ends() {
        let tri = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
        let c = Cloud { from: vec![From { kind: Source::Old(light()).into(), seat: seat(&tri), path: vec![tri] }], ticks: 200, step: 1 };
        let a = c.at(1.0, [0.0; 2]);
        // Two each tick for thirty ticks.
        assert!((30..110).contains(&a.len()), "{}", a.len());
        assert_eq!(a, c.at(1.0 + LOOP, [0.0; 2]));
        assert_ne!(a, c.at(1.02, [0.0; 2]));
        assert!(a.iter().all(|s| s.colour.iter().all(|c| (0.0..=1.0).contains(c)) && s.pos.iter().all(|p| p.abs() < 40.0 * 41.0)));
        // Left behind on the way.
        let b = c.at(1.0, [0.0, -1000.0]);
        assert_eq!(a.len(), b.len());
        assert!(a.iter().zip(&b).all(|(a, b)| a.pos[0] == b.pos[0] && b.pos[2] >= a.pos[2]) && b.iter().any(|s| s.pos[2] > 300.0));
    }
    /// Back stays back, whichever corner comes first, and goes along with the triangle.
    #[test]
    fn effects_sit_straight() {
        let near = |a: &Turn, b: Turn| a.iter().flatten().zip(b.iter().flatten()).all(|(a, b)| (a - b).abs() < 1e-4);
        let still = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        // Snowy Footsteps, Aurora Trail, Bees.
        for c in [[[-40.0, 29.0, -40.0], [0.0, 29.0, 40.0], [40.0, 29.0, -40.0]], [[8.0, 5.0, -5.0], [0.0, 5.0, -18.0], [-8.0, 5.0, -5.0]], [[0.0, 1.0, -2.0], [-1.0, 1.0, 1.0], [1.0, 1.0, 1.0]]] {
            let s = seat(&c);
            assert!(near(&frame(&[c], &s, 0.0).unwrap().turn, still));
            // A quarter turn to the side.
            let side = c.map(|[x, y, z]| [z, y, -x]);
            assert!(near(&frame(&[side], &s, 0.0).unwrap().turn, [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]]));
        }
    }
}
