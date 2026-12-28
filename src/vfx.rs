//! The newer kind of particle effects (index 61): layers with curves for size, colour and turning.
//! Worked out from the files: all but a few of the 1,546 effects read to their last byte.
use crate::core::Reader;
use crate::particles::{Dice, Face, Sprite, Vec3};
use anyhow::{Result, bail, ensure};

/// Turns as rows.
type Turn = [Vec3; 3];
pub const STILL: Turn = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
fn turned(m: &Turn, v: Vec3) -> Vec3 {
    m.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
}
fn add(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] + b[i])
}
/// Around z, then x, then y.
fn euler(r: Vec3) -> Turn {
    // Some early effects have whole degrees here.
    let [(sx, cx), (sy, cy), (sz, cz)] = r.map(|a| if a.abs() > 7.0 { a.to_radians() } else { a }.sin_cos());
    [[cy * cz + sy * sx * sz, sy * sx * cz - cy * sz, sy * cx], [cx * sz, cx * cz, -sx], [cy * sx * sz - sy * cz, sy * sz + cy * sx * cz, cy * cx]]
}

/// A curve over the life of a particle: pieces of start, its handle, end, its handle.
#[derive(Debug, Clone)]
struct Curve<const N: usize>(Vec<(f32, [f32; N])>);
impl<const N: usize> Curve<N> {
    fn read(r: &mut Reader) -> Result<Self> {
        let n = r.u8()? as usize;
        ensure!(n == 1 || n > 0 && n % 2 == 0, "a curve with {n} ends");
        let mut v = vec![];
        for _ in 0..if n == 1 { 1 } else { n * 2 } {
            let x = r.f32()?;
            let mut p = [0.0; N];
            for p in &mut p {
                *p = r.f32()?;
            }
            ensure!(x.is_finite() && p.iter().all(|p| p.is_finite()), "a curve without numbers");
            v.push((x, p));
        }
        Ok(Self(v))
    }
    fn at(&self, x: f32) -> [f32; N] {
        let pieces = self.0.as_chunks::<4>().0;
        let Some(p) = pieces.iter().find(|p| x <= p[2].0).or(pieces.last()) else { return self.0[0].1 };
        let t = ((x - p[0].0) / (p[2].0 - p[0].0).max(1e-6)).clamp(0.0, 1.0);
        let s = 1.0 - t;
        std::array::from_fn(|i| p[0].1[i] * s * s * s + 3.0 * p[1].1[i] * s * s * t + 3.0 * p[3].1[i] * s * t * t + p[2].1[i] * t * t * t)
    }
}
/// Two curves; every particle keeps to one place between them.
#[derive(Debug, Clone)]
struct Between<const N: usize>(Curve<N>, Curve<N>);
impl<const N: usize> Between<N> {
    fn read(r: &mut Reader) -> Result<Self> {
        Ok(Self(Curve::read(r)?, Curve::read(r)?))
    }
    fn at(&self, x: f32, k: f32) -> [f32; N] {
        let (a, b) = (self.0.at(x), self.1.at(x));
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k)
    }
}

/// A body in which places, or speeds, are picked by chance.
#[derive(Debug, Clone)]
struct Shape {
    kind: u8,
    /// Only on its surface.
    hull: bool,
    pos: Vec3,
    turn: Turn,
    size: [f32; 3],
}
impl Shape {
    fn read(r: &mut Reader) -> Result<Self> {
        let (kind, hull) = (r.u8()?, r.u8()? == 1);
        let (pos, turn) = (vec3(r)?, euler(vec3(r)?));
        let n = match kind {
            0 => 0,
            1 | 4 | 6 | 7 => 1,
            2 => 2,
            3 | 5 | 8 => 3,
            k => bail!("unknown shape {k}"),
        };
        let mut size = [0.0; 3];
        for s in &mut size[..n] {
            *s = r.f32()?;
        }
        Ok(Self { kind, hull, pos, turn, size })
    }
    fn pick(&self, d: &mut Dice) -> Vec3 {
        let k = [d.next(), d.next(), d.next()];
        let s = self.size;
        let wide = |i: usize| (k[i] - 0.5) * s[i];
        let (a, up) = (k[0] * std::f32::consts::TAU, k[1] * 2.0 - 1.0);
        let round = (1.0 - up * up).sqrt();
        let ball = [a.cos() * round, up, a.sin() * round];
        let deep = if self.hull { 1.0 } else { k[2].cbrt() };
        let p = match self.kind {
            0 => [0.0; 3],
            1 => [wide(0), 0.0, 0.0],
            2 => [wide(0), 0.0, wide(1)],
            3 => std::array::from_fn(wide),
            4 => {
                let r = s[0] * if self.hull { 1.0 } else { k[2].sqrt() };
                [a.cos() * r, 0.0, a.sin() * r]
            }
            5 => std::array::from_fn(|i| ball[i] * s[i] * 0.5 * deep),
            7 => [ball[0] * s[0] * deep, ball[1].abs() * s[0] * deep, ball[2] * s[0] * deep],
            8 => {
                let a = s[1] + (s[2] - s[1]) * k[0];
                [a.cos() * s[0], 0.0, a.sin() * s[0]]
            }
            _ => ball.map(|b| b * s[0] * deep),
        };
        add(self.pos, turned(&self.turn, p))
    }
}
fn vec3(r: &mut Reader) -> Result<Vec3> {
    Ok([r.f32()?, r.f32()?, r.f32()?])
}

#[derive(Debug, Clone)]
struct Layer {
    face: Face,
    glow: bool,
    /// Bends what is behind it; that cannot be shown.
    haze: bool,
    /// Stays with the thing it belongs to instead of being left behind.
    bound: bool,
    material: i32,
    tiles: [u8; 2],
    delay: f32,
    /// Seconds until everything is over.
    whole: f32,
    pos: Vec3,
    turn: Turn,
    place: Shape,
    speed: Shape,
    /// So many in so many seconds.
    count: f32,
    during: f32,
    /// So many on so long a way.
    path: [f32; 2],
    life: [f32; 2],
    pace: [f32; 2],
    start: [f32; 2],
    angle: Option<Between<1>>,
    colour: Option<[(Curve<3>, Curve<1>); 2]>,
    even: bool,
    size: [f32; 4],
    grow: Option<[Between<1>; 2]>,
    /// Up, and away from the middle.
    lift: Option<Between<1>>,
    away: Option<Between<1>>,
    pull: Option<(Vec3, Curve<1>)>,
    /// Pictures per second.
    film: Option<u8>,
}
impl Layer {
    fn read(r: &mut Reader) -> Result<Self> {
        text(r)?;
        r.u8()?;
        let (face, mix, bits) = (r.u8()?, r.u8()?, r.u8()?);
        let material = r.u16()? as i32;
        r.u16()?;
        let tiles = [r.u8()?.max(1), r.u8()?.max(1)];
        r.take(25)?;
        let (delay, whole) = (r.f32()?, r.f32()?);
        let (pos, turn) = (vec3(r)?, euler(vec3(r)?));
        r.take(3)?;
        let (place, speed) = (Shape::read(r)?, Shape::read(r)?);
        let (count, during) = (r.f32()?, r.f32()?);
        let path = [r.f32()?, r.f32()?];
        let (life, pace) = ([r.f32()?, r.f32()?], [r.f32()?, r.f32()?]);
        r.take(4)?;
        let numbers = [delay, whole, count, during, life[0], life[1], pace[0], pace[1]];
        ensure!(numbers.iter().all(|n| n.is_finite() && n.abs() < 1e6), "a layer without sense");
        let mut l = Self {
            face: match face {
                1 => Face::Along([0.0; 3]),
                2 => Face::Flat([[0.0; 3]; 2]),
                _ => Face::Camera,
            },
            glow: mix == 1,
            haze: mix == 2,
            bound: bits & 4 != 0,
            material,
            tiles,
            delay,
            whole,
            pos,
            turn,
            place,
            speed,
            count,
            during,
            path,
            life,
            pace,
            start: [0.0; 2],
            angle: None,
            colour: None,
            even: true,
            size: [0.0; 4],
            grow: None,
            lift: None,
            away: None,
            pull: None,
            film: None,
        };
        loop {
            match r.u8()? {
                0 => break,
                1 => l.colour = Some([(Curve::read(r)?, Curve::read(r)?), (Curve::read(r)?, Curve::read(r)?)]),
                2 => l.lift = Some(Between::read(r)?),
                4 => l.pull = Some((Curve::<3>::read(r)?.0[0].1, Curve::read(r)?)),
                5 => (l.start, l.angle) = ([r.f32()?, r.f32()?], Some(Between::read(r)?)),
                6 => {
                    l.even = r.u8()? == 1;
                    l.size = [r.f32()?, r.f32()?, r.f32()?, r.f32()?];
                    l.grow = Some([Between::read(r)?, Between::read(r)?]);
                }
                // Fine disorder of the way.
                7 => drop(Between::<1>::read(r)?),
                8 => l.film = Some(r.u8()?),
                9 => {
                    r.take(8)?;
                    l.away = Some(Between::read(r)?);
                }
                10 => drop(r.take(3)?),
                14 => drop(r.take(9)?),
                k => bail!("unknown part {k}"),
            }
        }
        Ok(l)
    }

    /// When particles are born, spread evenly so that a round of `round` seconds repeats.
    /// `way` is how far it has come at even steps of the round.
    fn births(&self, round: f32, way: &[f32]) -> Vec<f32> {
        let mut all = self.timed(round);
        let far = way.last().copied().unwrap_or(0.0);
        if self.path[0] > 0.0 && self.path[1] > 0.0 && far > 0.0 {
            let n = (far / self.path[1] * self.path[0]).round().min(5000.0) as usize;
            all.extend((0..n).map(|i| {
                let to = far * (i as f32 + 0.5) / n as f32;
                let b = way.partition_point(|w| *w < to).clamp(1, way.len() - 1);
                let part = (to - way[b - 1]) / (way[b] - way[b - 1]).max(1e-6);
                self.delay + (b as f32 - 1.0 + part) / (way.len() - 1) as f32 * round
            }));
        }
        all
    }
    fn timed(&self, round: f32) -> Vec<f32> {
        if self.count <= 0.0 {
            return vec![];
        }
        // Short outbursts come again when the last one is over, everything else goes on and on.
        let burst = self.during < 0.25;
        let one = if burst { self.whole.max(self.during).max(0.1) } else { self.during };
        let times = (round / one).round().max(1.0);
        if burst {
            let n = self.count.ceil().min(1000.0);
            (0..times as usize).flat_map(|t| (0..n as usize).map(move |i| (t, i))).map(|(t, i)| self.delay + t as f32 * round / times + i as f32 / n * self.during).collect()
        } else {
            let n = (round / one * self.count).round().clamp(1.0, 5000.0);
            (0..n as usize).map(|i| self.delay + i as f32 / n * round).collect()
        }
    }
    fn one(&self, d: &mut Dice, age: f32, born: &Frame, now: &Frame) -> Option<Sprite> {
        let life = d.within(self.life).max(0.02);
        let (place, speed, pace) = (self.place.pick(d), self.speed.pick(d), d.within(self.pace));
        let k: [f32; 8] = std::array::from_fn(|_| d.next());
        if !(0.0..life).contains(&age) {
            return None;
        }
        let f = if self.bound { now } else { born };
        let mut pos = add(self.pos, turned(&self.turn, place));
        let mut way = turned(&self.turn, speed).map(|v| v * pace);
        if !self.bound {
            (pos, way) = (f.place(pos), turned(&f.turn, way));
        }
        let middle = if self.bound { self.pos } else { f.place(self.pos) };
        let aim = self.pull.as_ref().map(|(p, force)| {
            let p = add(self.pos, *p);
            (if self.bound { p } else { f.place(p) }, force)
        });
        // Without any force it goes straight on.
        let free = self.lift.is_none() && self.away.is_none() && aim.is_none();
        let step = if free { age.max(1e-3) } else { (life / 60.0).max(0.02) };
        let mut t = 0.0;
        while t < age {
            let (dt, x) = (step.min(age - t), t / life);
            if let Some(c) = &self.lift {
                way[1] += c.at(x, k[0])[0] * dt;
            }
            let mut toward = |to: Vec3, force: f32| {
                let v: Vec3 = std::array::from_fn(|i| to[i] - pos[i]);
                let l = v.iter().map(|x| x * x).sum::<f32>().sqrt();
                if l > 1.0 {
                    (0..3).for_each(|i| way[i] += v[i] / l * force * dt);
                }
            };
            if let Some(c) = &self.away {
                toward(middle, -c.at(x, k[1])[0]);
            }
            if let Some((p, force)) = &aim {
                toward(*p, force.at(x)[0]);
            }
            (0..3).for_each(|i| pos[i] += way[i] * dt);
            t += step;
        }
        if self.bound {
            (pos, way) = (f.place(pos), turned(&f.turn, way));
        }
        let x = age / life;
        let size: [f32; 2] = std::array::from_fn(|i| {
            let i = if self.even { 0 } else { i };
            let s = self.size[i * 2] + (self.size[i * 2 + 1] - self.size[i * 2]) * k[2 + i];
            s * self.grow.as_ref().map_or(1.0, |g| g[i].at(x, k[4])[0])
        });
        let colour = self.colour.as_ref().map_or([1.0; 4], |[a, b]| {
            // The first changes over its life. From the second every particle takes one colour
            // when it is born, and both are multiplied.
            let (p, q) = (a.0.at(x), b.0.at(k[5]));
            // Light is added up in the game before it is made fit for the screen; without this
            // glows turn pale and white.
            let c = |i: usize| (p[i].max(0.0) * q[i].max(0.0)).min(1.0).powf(if self.glow { 2.2 } else { 1.0 });
            [c(0), c(1), c(2), (a.1.at(x)[0] * b.1.at(k[5])[0]).clamp(0.0, 1.0)]
        });
        let angle = self.start[0] + (self.start[1] - self.start[0]) * k[6] + self.angle.as_ref().map_or(0.0, |a| a.at(x, k[7])[0]);
        let all = self.tiles[0] as usize * self.tiles[1] as usize;
        let tile = self.film.map_or((k[3] * all as f32) as usize, |f| (age * f as f32) as usize) % all;
        let (w, h) = (1.0 / self.tiles[0] as f32, 1.0 / self.tiles[1] as f32);
        let face = match self.face {
            Face::Along(_) => Face::Along(way),
            Face::Flat(_) => Face::Flat([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]].map(|v| turned(&f.turn, turned(&self.turn, v)))),
            Face::Camera => Face::Camera,
        };
        Some(Sprite {
            pos,
            size,
            angle: angle.to_radians(),
            colour,
            material: self.material,
            face,
            glow: self.glow,
            sort: now.pos,
            tile: [(tile % self.tiles[0] as usize) as f32 * w, (tile / self.tiles[0] as usize) as f32 * h, w, h],
        })
    }
}
fn text(r: &mut Reader) -> Result<String> {
    let mut s = String::new();
    loop {
        match r.u8()? {
            0 => return Ok(s),
            c => s.push(c as char),
        }
    }
}

/// Where the thing is that an effect belongs to.
pub struct Frame {
    pub turn: Turn,
    pub pos: Vec3,
}
impl Frame {
    fn place(&self, p: Vec3) -> Vec3 {
        add(self.pos, turned(&self.turn, p))
    }
}

#[derive(Debug, Clone)]
pub struct Effect {
    pub name: String,
    layers: Vec<Layer>,
}
impl Effect {
    pub fn parse(d: &[u8]) -> Result<Self> {
        let mut r = Reader::new(d);
        r.u16()?;
        let name = text(&mut r)?;
        r.u8()?;
        let n = r.u8()?;
        r.u8()?;
        let layers = (0..n).map(|_| Layer::read(&mut r)).collect::<Result<_>>()?;
        Ok(Self { name, layers })
    }
    /// Seconds until what is left behind is gone.
    pub fn lasts(&self) -> f32 {
        self.layers.iter().filter(|l| !l.haze && !l.bound).map(|l| l.life[0].max(l.life[1])).fold(0.0, f32::max)
    }
    pub fn materials(&self) -> impl Iterator<Item = i32> + '_ {
        self.layers.iter().filter(|l| !l.haze).map(|l| l.material)
    }
    /// All particles at a time. `at` tells where the thing is at any time of the round; None
    /// while it cannot be seen.
    /// `speed` is how fast the thing goes over the ground, along x and z.
    pub fn sprites(&self, seed: u64, now: f32, round: f32, at: &dyn Fn(f32) -> Option<Frame>, speed: [f32; 2], most: usize, out: &mut Vec<Sprite>) {
        let Some(here) = at(now) else { return };
        let mut way = vec![0.0];
        if self.layers.iter().any(|l| l.path[0] > 0.0) {
            const STEPS: usize = 48;
            // Not quite to the end, where it may jump back to the start.
            let mut last = at(0.0).map(|f| f.pos);
            for i in 1..=STEPS {
                let next = at(round * i as f32 / STEPS as f32 * 0.98).map(|f| f.pos);
                let step = last.zip(next).map_or(0.0, |(a, b)| {
                    let go = |i: usize, v: f32| b[i] - a[i] + v * round / STEPS as f32;
                    [go(0, speed[0]), go(1, 0.0), go(2, speed[1])].iter().map(|x| x * x).sum::<f32>().sqrt()
                });
                way.push(way[i - 1] + step);
                last = next;
            }
        }
        for (n, l) in self.layers.iter().enumerate().filter(|l| !l.1.haze) {
            let oldest = l.life[0].max(l.life[1]).min(60.0);
            for (i, b) in l.births(round, &way).into_iter().enumerate() {
                // The same one of this round and of those before, as long as it lives.
                let mut age = (now - b).rem_euclid(round);
                while age <= oldest && out.len() < most {
                    if let Some(mut born) = at(now - age) {
                        // It has gone on since then.
                        born.pos[0] -= speed[0] * age;
                        born.pos[2] -= speed[1] * age;
                        let mut d = Dice(seed << 40 | (n as u64) << 32 | i as u64);
                        out.extend(l.one(&mut d, age, &born, &here).filter(|s| s.colour[3] > 0.004 && s.size.iter().all(|s| *s > 0.0)));
                    }
                    age += round;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn curves() {
        let c = Curve(vec![(0.0, [0.0]), (0.333, [20.0]), (1.0, [60.0]), (0.667, [40.0])]);
        assert!([0.0, 0.25, 0.5, 1.0].iter().all(|x| (c.at(*x)[0] - x * 60.0).abs() < 0.1));
        assert_eq!(Curve(vec![(0.0, [3.0])]).at(0.7), [3.0]);
        assert!(Curve::<1>::read(&mut Reader::new(&[3, 0, 0])).is_err());
    }
    #[test]
    fn turns() {
        // The glyphs of Tumeken's Light rise along its blade.
        let v = turned(&euler([0.0, 1.5708, 4.71239]), [0.0, 1.0, 0.0]);
        assert!((v[2] + 1.0).abs() < 0.01, "{v:?}");
        assert_eq!(euler([0.0; 3]), STILL);
    }
    /// Some layers count by the way, not by the time.
    #[test]
    fn along_the_way() {
        let b = |path, way: &[f32]| layer(path).births(2.0, way);
        assert!(b([50.0, 1024.0], &[0.0]).is_empty() && b([0.0, 1024.0], &[0.0, 1024.0]).is_empty());
        let even = b([4.0, 1024.0], &[0.0, 1024.0, 2048.0]);
        assert_eq!(even, [0.125, 0.375, 0.625, 0.875, 1.125, 1.375, 1.625, 1.875]);
        // Nothing while it stands still in the first half.
        assert!(b([4.0, 1024.0], &[0.0, 0.0, 2048.0]).iter().all(|t| (1.0..2.0).contains(t)));
    }
    /// What is left behind goes back with the ground, what is bound stays.
    #[test]
    fn left_behind() {
        for (bound, back) in [(false, 1000.0), (true, 0.0)] {
            let e = Effect { name: String::new(), layers: vec![Layer { bound, ..layer([10.0, 1000.0]) }] };
            let mut all = vec![];
            e.sprites(0, 0.5, 1.0, &|_| Some(Frame { turn: STILL, pos: [0.0, 20.0, 0.0] }), [0.0, -1000.0], 6000, &mut all);
            assert_eq!(all.len(), 10);
            let far = all.iter().map(|s| s.pos[2]).fold(0.0, f32::max);
            assert!(all.iter().all(|s| s.pos[1] == 20.0 && s.pos[2] >= 0.0) && (far - back).abs() < 150.0, "{far}");
        }
    }
    fn layer(path: [f32; 2]) -> Layer {
        let point = Shape { kind: 0, hull: false, pos: [0.0; 3], turn: STILL, size: [0.0; 3] };
        Layer {
            face: Face::Camera, glow: false, haze: false, bound: false, material: 1, tiles: [1, 1], delay: 0.0, whole: 1.0, pos: [0.0; 3], turn: STILL, place: point.clone(), speed: point,
            count: 0.0, during: 1.0, path, life: [1.0; 2], pace: [0.0; 2], start: [0.0; 2], angle: None, colour: None, even: true, size: [10.0; 4], grow: None, lift: None, away: None, pull: None, film: None,
        }
    }
    /// RSCT_CACHE=folder cargo test -- --ignored
    #[test]
    #[ignore]
    fn blue_glow_and_black_smoke() {
        let c = crate::cache::Cache::new(crate::source::open_dir(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").as_ref()).unwrap(), None);
        // Roar of Awakening and Ode to Deceit.
        for id in [312, 310] {
            let e = Effect::parse(&c.entries(crate::core::idx::VFX, id).unwrap()[0].1).unwrap();
            let (mut glow, mut dark, mut n) = ([0.0; 3], 0.0, 0.0);
            for t in 0..40 {
                let mut all = vec![];
                e.sprites(0, t as f32 * 0.1, 4.0, &|_| Some(Frame { turn: STILL, pos: [0.0; 3] }), [0.0; 2], 6000, &mut all);
                for s in all {
                    if s.glow {
                        (0..3).for_each(|i| glow[i] += s.colour[i] * s.colour[3]);
                    } else {
                        (dark, n) = (dark + s.colour[..3].iter().sum::<f32>() / 3.0 * s.colour[3], n + s.colour[3]);
                    }
                }
            }
            assert!(glow[2] > glow[1] && glow[2] > glow[0] * 2.5, "{id}: glow {glow:?}");
            assert!(dark / n < 0.3, "{id}: smoke {}", dark / n);
        }
    }
}
