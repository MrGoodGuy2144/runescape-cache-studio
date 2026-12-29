//! Animations. The game has two systems: classic ones move groups of vertices with a list of
//! steps per frame, newer ones have a real skeleton with curves. Both end up here as one matrix
//! per bone, which is all that drawing and exporting need.
use crate::core::Reader;
use crate::model::Model;
use anyhow::{Result, anyhow, bail, ensure};
use std::collections::HashMap;

/// Three rows of four: rotation and scale on the left, translation on the right.
pub type Mat = [[f32; 4]; 3];
pub const IDENTITY: Mat = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
type Vec3 = [f32; 3];
type Quat = [f32; 4];

pub fn mul(a: &Mat, b: &Mat) -> Mat {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum::<f32>() + if c == 3 { a[r][3] } else { 0.0 }))
}
pub fn shift(v: Vec3) -> Mat {
    let mut m = IDENTITY;
    (0..3).for_each(|i| m[i][3] = v[i]);
    m
}
fn scaling(v: Vec3) -> Mat {
    let mut m = IDENTITY;
    (0..3).for_each(|i| m[i][i] = v[i]);
    m
}
pub fn point(m: &Mat, p: Vec3) -> Vec3 {
    std::array::from_fn(|r| m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2] + m[r][3])
}
fn direction(m: &Mat, p: Vec3) -> Vec3 {
    std::array::from_fn(|r| m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2])
}
fn inverse(m: &Mat) -> Option<Mat> {
    let c = |r: usize, k: usize| {
        let (a, b, d, e) = ((r + 1) % 3, (r + 2) % 3, (k + 1) % 3, (k + 2) % 3);
        m[a][d] * m[b][e] - m[a][e] * m[b][d]
    };
    let det = (0..3).map(|k| m[0][k] * c(0, k)).sum::<f32>();
    if det.abs() < 1e-12 {
        return None;
    }
    let mut o: Mat = std::array::from_fn(|r| std::array::from_fn(|k| if k < 3 { c(k, r) / det } else { 0.0 }));
    let t = direction(&o, [m[0][3], m[1][3], m[2][3]]);
    (0..3).for_each(|i| o[i][3] = -t[i]);
    Some(o)
}
/// Turns around y, then x, then z, as the game does.
fn euler(x: f32, y: f32, z: f32) -> Quat {
    let ((sx, cx), (sy, cy), (sz, cz)) = ((x / 2.0).sin_cos(), (y / 2.0).sin_cos(), (z / 2.0).sin_cos());
    [sx * cy * cz + cx * sy * sz, cx * sy * cz - sx * cy * sz, cx * cy * sz - sx * sy * cz, cx * cy * cz + sx * sy * sz]
}
fn turn(q: Quat) -> Mat {
    let [x, y, z, w] = q;
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w), 0.0],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w), 0.0],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y), 0.0],
    ]
}
fn blend(a: Quat, b: Quat, k: f32) -> Quat {
    let sign = if (0..4).map(|i| a[i] * b[i]).sum::<f32>() < 0.0 { -1.0 } else { 1.0 };
    let q: Quat = std::array::from_fn(|i| a[i] * (1.0 - k) + b[i] * sign * k);
    let l = q.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-9);
    q.map(|v| v / l)
}
/// Splits into translation, rotation and scale. Skew, which some classic animations have, is lost.
pub fn split(m: &Mat) -> (Vec3, Quat, Vec3) {
    let len = |k: usize| (0..3).map(|r| m[r][k] * m[r][k]).sum::<f32>().sqrt();
    let mut s = [len(0), len(1), len(2)];
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if det < 0.0 {
        s[0] = -s[0];
    }
    let e = |r: usize, k: usize| if s[k].abs() < 1e-9 { (r == k) as u8 as f32 } else { m[r][k] / s[k] };
    let trace = e(0, 0) + e(1, 1) + e(2, 2);
    let q = if trace > 0.0 {
        let t = (trace + 1.0).sqrt() * 2.0;
        [(e(2, 1) - e(1, 2)) / t, (e(0, 2) - e(2, 0)) / t, (e(1, 0) - e(0, 1)) / t, t / 4.0]
    } else {
        let i = if e(0, 0) > e(1, 1) && e(0, 0) > e(2, 2) { 0 } else if e(1, 1) > e(2, 2) { 1 } else { 2 };
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        let t = (1.0 + e(i, i) - e(j, j) - e(k, k)).max(1e-9).sqrt() * 2.0;
        let mut q = [0.0; 4];
        q[i] = t / 4.0;
        q[j] = (e(j, i) + e(i, j)) / t;
        q[k] = (e(k, i) + e(i, k)) / t;
        q[3] = (e(k, j) - e(j, k)) / t;
        q
    };
    let l = q.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-9);
    ([m[0][3], m[1][3], m[2][3]], q.map(|v| v / l), s)
}

/// The description of an animation: which frames or which skeletal file, and how long.
#[derive(Debug, Default, Clone)]
pub struct Sequence {
    /// Length in steps of 20 ms, frame number and frame file.
    pub frames: Vec<(u16, u16, u16)>,
    pub skeletal: Option<u32>,
    pub range: Option<(u16, u16)>,
}
impl Sequence {
    pub fn parse(d: &[u8]) -> Result<Self> {
        let mut r = Reader::new(d);
        let mut s = Self::default();
        while r.remaining() > 0 {
            let op = r.u8()?;
            match op {
                0 => break,
                1 => {
                    let n = r.u16()? as usize;
                    let mut col = || (0..n).map(|_| r.u16()).collect::<Result<Vec<u16>>>();
                    let (length, index, file) = (col()?, col()?, col()?);
                    s.frames = length.into_iter().zip(index).zip(file).map(|((l, i), f)| (l, i, f)).collect();
                }
                2 | 6 | 7 | 19 | 24 => { r.u16()?; },
                3 => {
                    let n = r.u8()? as usize;
                    r.take(n)?;
                }
                4 | 14..=16 | 18 => {}
                5 | 8..=11 | 17 | 22 | 27 => { r.u8()?; },
                12 => {
                    let n = r.u8()? as usize;
                    r.take(n * 4)?;
                }
                13 => {
                    for _ in 0..r.u16()? {
                        let n = r.u8()? as usize;
                        if n > 0 {
                            r.take(3 + (n - 1) * 2)?;
                        }
                    }
                }
                20 => drop(r.take(5)?),
                25 => s.skeletal = Some(r.u16()? as u32),
                26 => s.range = Some((r.u16()?, r.u16()?)),
                112 => {
                    let n = r.u16()? as usize;
                    r.take(n * 4)?;
                }
                119 => drop(r.take(3)?),
                120 => drop(r.take(6)?),
                249 => {
                    for _ in 0..r.u8()? {
                        let text = r.u8()? == 1;
                        r.u24()?;
                        if text { drop(r.string()?) } else { let _ = r.i32()?; }
                    }
                }
                o => bail!("unknown animation field {o}"),
            }
        }
        ensure!(r.remaining() == 0, "{} bytes left over", r.remaining());
        Ok(s)
    }
}

/// What the numbers in frames stand for, and the bones of skeletal animations.
#[derive(Debug, Default)]
pub struct Skeleton {
    /// Kind of movement and the bone groups it applies to.
    steps: Vec<(u8, Vec<u16>)>,
    bones: Vec<(Option<usize>, Mat)>,
}
impl Skeleton {
    pub fn parse(d: &[u8]) -> Result<Self> {
        let mut r = Reader::new(d);
        let mut n = r.u16()? as usize;
        if n == 0xffff {
            r.u8()?;
            n = r.u16()? as usize;
        }
        let kinds = r.take(n)?;
        r.take(n * 3)?;
        let lengths = (0..n).map(|_| r.var16()).collect::<Result<Vec<_>>>()?;
        let mut steps = Vec::with_capacity(n);
        for (k, l) in kinds.iter().zip(lengths) {
            steps.push((*k, (0..l).map(|_| r.var16()).collect::<Result<_>>()?));
        }
        let count = r.u16()?;
        let more = r.u8()? == 2;
        let mut bones = Vec::with_capacity(count as usize);
        for i in 0..count as usize {
            let parent = r.u16()? as usize;
            ensure!(parent == 0xffff || parent < i, "bone {i} comes before its parent");
            let mut m = IDENTITY;
            for c in 0..4 {
                for row in 0..4 {
                    let v = r.f32()?;
                    if row < 3 {
                        m[row][c] = v;
                    }
                }
            }
            r.take(if more { 12 + 64 + 12 } else { 12 })?;
            bones.push(((parent != 0xffff).then_some(parent), m));
        }
        Ok(Self { steps, bones })
    }
}

/// Number of the skeleton that a frame belongs to.
pub fn frame_skeleton(d: &[u8]) -> Result<u32> {
    let mut r = Reader::new(d);
    r.u8()?;
    Ok(r.u16()? as u32)
}

/// One value for each step: a translation, rotation or scale.
fn read_frame(d: &[u8], sk: &Skeleton) -> Result<Vec<[f32; 4]>> {
    let mut r = Reader::new(d);
    r.take(3)?;
    let n = r.u16()? as usize;
    let flags = r.take(n)?;
    let mut out = Vec::with_capacity(sk.steps.len());
    for (i, (kind, _)) in sk.steps.iter().enumerate() {
        let f = flags.get(i).copied().unwrap_or(0);
        let on = |b: usize| f >> b & 1 != 0;
        let mut v = [0.0f32; 4];
        match kind {
            0 | 1 | 3 => {
                for (b, x) in v.iter_mut().take(3).enumerate() {
                    let none = if *kind == 3 { 128 } else { 0 };
                    *x = if on(b) { r.vari16()? } else { none } as f32;
                }
                // Heights are stored downwards.
                if *kind == 3 { v = v.map(|x| x / 128.0) } else { v[1] = -v[1] }
            }
            2 => {
                let mut a = [0.0f32; 3];
                for (b, x) in a.iter_mut().enumerate() {
                    if on(b) {
                        let (s, c) = (r.vari16()?, r.vari16()?);
                        *x = (s as f32).atan2(c as f32);
                    }
                }
                v = euler(a[0], a[1], a[2]);
            }
            // Transparency, colours and attached particles; not shown here. Kind 7 stores pairs.
            _ => {
                for _ in (0..3).filter(|b| on(*b)) {
                    r.var16()?;
                    if *kind == 7 {
                        r.var16()?;
                    }
                }
            }
        }
        out.push(v);
    }
    ensure!(r.remaining() == 0, "{} bytes left over in a frame", r.remaining());
    Ok(out)
}

/// Time, value, and the handles after and before the point.
type Key = [f32; 6];
#[derive(Debug)]
struct Track {
    bone: usize,
    kind: usize,
    keys: Vec<Key>,
}
impl Track {
    fn at(&self, t: f32) -> f32 {
        let k = &self.keys;
        let i = k.partition_point(|k| k[0] <= t);
        if i == 0 || i == k.len() {
            return k[i.max(1) - 1][1];
        }
        let (a, b) = (&k[i - 1], &k[i]);
        let curve = |p: [f32; 4], x: f32| {
            let y = 1.0 - x;
            y * y * y * p[0] + 3.0 * y * y * x * p[1] + 3.0 * y * x * x * p[2] + x * x * x * p[3]
        };
        let time = [a[0], a[0] + a[2], b[0] - b[4], b[0]];
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..18 {
            let mid = (lo + hi) / 2.0;
            if curve(time, mid) < t { lo = mid } else { hi = mid }
        }
        curve([a[1], a[1] + a[3], b[1] - b[5], b[1]], (lo + hi) / 2.0)
    }
}

enum Moves {
    /// Start time and the values of each frame.
    Frames(Vec<(f32, Vec<[f32; 4]>)>),
    Curves { tracks: Vec<Track>, start: f32 },
}
/// Anything that moves the corners of a model over time.
pub trait Motion: Send + Sync {
    /// Different for everything that looks different.
    fn key(&self) -> u32;
    /// Seconds.
    fn length(&self) -> f32;
    /// Positions and normals at a time in seconds.
    fn pose(&self, m: &Model, rest: &Rest, t: f32) -> Vec<(Vec3, Vec3)>;
}
impl Motion for Animation {
    fn key(&self) -> u32 {
        self.id
    }
    fn length(&self) -> f32 {
        self.length
    }
    fn pose(&self, m: &Model, rest: &Rest, t: f32) -> Vec<(Vec3, Vec3)> {
        Animation::pose(self, m, rest, t)
    }
}

pub struct Animation {
    pub id: u32,
    /// Seconds.
    pub length: f32,
    pub skeleton: u32,
    /// Stops at its last frame instead of blending into the first.
    pub once: bool,
    sk: std::sync::Arc<Skeleton>,
    motion: Moves,
}

/// Header of a skeletal animation: its skeleton.
pub fn curves_skeleton(d: &[u8]) -> Result<u32> {
    frame_skeleton(d)
}

impl Animation {
    /// `file` gives frame files by number, with their entries.
    pub fn from_frames(id: u32, s: &Sequence, skeleton: u32, sk: std::sync::Arc<Skeleton>, file: &HashMap<(u16, u16), Vec<u8>>) -> Result<Self> {
        let mut frames = vec![];
        let mut t = 0.0;
        for (length, index, archive) in &s.frames {
            if let Some(d) = file.get(&(*archive, *index)) {
                ensure!(frame_skeleton(d)? == skeleton, "frames of different skeletons");
                frames.push((t, read_frame(d, &sk)?));
                t += *length as f32 * 0.02;
            }
        }
        ensure!(!frames.is_empty(), "this animation has no frames");
        Ok(Self { id, length: t.max(0.02), skeleton, once: false, sk, motion: Moves::Frames(frames) })
    }
    pub fn from_curves(id: u32, s: &Sequence, d: &[u8], sk: std::sync::Arc<Skeleton>) -> Result<Self> {
        let mut r = Reader::new(d);
        r.u8()?;
        let skeleton = r.u16()? as u32;
        let end = r.u32()? as f32;
        r.u8()?;
        let mut tracks = vec![];
        for _ in 0..r.u16()? {
            r.u8()?;
            let bone = r.vari16()?;
            let kind = r.u8()? as usize;
            let n = r.u16()?;
            r.take(4)?;
            let mut keys = Vec::with_capacity(n as usize);
            for _ in 0..n {
                let t = r.u16()? as f32;
                let v = [r.f32()?, r.f32()?, r.f32()?, r.f32()?, r.f32()?];
                keys.push([t, v[0], v[1], v[2], v[3], v[4]]);
            }
            if (1..=9).contains(&kind) && bone >= 0 && !keys.is_empty() {
                tracks.push(Track { bone: bone as usize, kind: kind - 1, keys });
            }
        }
        ensure!(r.remaining() == 0, "{} bytes left over in a skeletal animation", r.remaining());
        ensure!(!sk.bones.is_empty(), "this skeleton has no bones");
        let (from, to) = s.range.map_or((0.0, end), |(a, b)| (a as f32, b as f32));
        let to = if to > from { to } else { end };
        Ok(Self { id, length: ((to - from) * 0.02).max(0.02), skeleton, once: false, sk, motion: Moves::Curves { tracks, start: from } })
    }

    /// For showing it again and again. Many end with the picture they begin with: seen twice in a
    /// row, everything would stand still for a moment.
    pub fn looping(mut self) -> Self {
        if let Moves::Frames(f) = &mut self.motion {
            let same = |a: &[[f32; 4]], b: &[[f32; 4]]| a.iter().flatten().zip(b.iter().flatten()).all(|(x, y)| (x - y).abs() < 1e-4);
            while f.len() > 2 && same(&f[0].1, &f[f.len() - 1].1) {
                self.length = f[f.len() - 1].0;
                f.pop();
            }
        }
        self
    }
    pub fn is_skeletal(&self) -> bool {
        matches!(self.motion, Moves::Curves { .. })
    }
    /// True when the model has the bones this animation moves.
    pub fn fits(&self, m: &Model) -> bool {
        if self.is_skeletal() {
            return m.verts.iter().any(|v| v.skin[0].1 > 0);
        }
        let used: std::collections::HashSet<u16> = self.sk.steps.iter().filter(|s| (1..=3).contains(&s.0)).flat_map(|s| s.1.iter().map(|b| b + 1)).collect();
        m.verts.iter().any(|v| v.bone > 0 && used.contains(&v.bone))
    }

    /// The movement of every bone at a time in seconds. Repeats after the end.
    pub fn bones(&self, rest: &Rest, t: f32) -> Vec<Mat> {
        let t = t.rem_euclid(self.length);
        match &self.motion {
            Moves::Frames(f) => {
                let i = f.partition_point(|f| f.0 <= t).max(1) - 1;
                let next = (i + 1) % f.len();
                let end = if next > i { f[next].0 } else { self.length };
                let k = if self.once && next <= i { 0.0 } else if end > f[i].0 { ((t - f[i].0) / (end - f[i].0)).clamp(0.0, 1.0) } else { 0.0 };
                self.classic(rest, &f[i].1, &f[next].1, k)
            }
            Moves::Curves { tracks, start } => self.skeletal(tracks, start + t * 50.0),
        }
    }

    fn classic(&self, rest: &Rest, a: &[[f32; 4]], b: &[[f32; 4]], k: f32) -> Vec<Mat> {
        let mut bones: Vec<Mat> = rest.centres.iter().map(|c| shift(c.0)).collect();
        let mut pivot = [0.0; 3];
        let count = bones.len();
        for (i, (kind, on)) in self.sk.steps.iter().enumerate() {
            let on = on.iter().map(|b| *b as usize + 1).filter(|b| *b < count);
            let v: Vec3 = std::array::from_fn(|c| a[i][c] * (1.0 - k) + b[i][c] * k);
            let around = |m: Mat, p: Vec3| mul(&mul(&shift(p), &m), &shift(p.map(|x| -x)));
            let change = match kind {
                0 => {
                    let (mut sum, mut weight) = ([0.0; 3], 0.0);
                    for b in on {
                        let w = rest.centres[b].1;
                        (0..3).for_each(|c| sum[c] += bones[b][c][3] * w);
                        weight += w;
                    }
                    pivot = std::array::from_fn(|c| v[c] + if weight > 0.0 { sum[c] / weight } else { 0.0 });
                    continue;
                }
                1 => shift(v),
                2 => around(turn(blend(a[i], b[i], k)), pivot),
                3 => around(scaling(v), pivot),
                _ => continue,
            };
            on.for_each(|b| bones[b] = mul(&change, &bones[b]));
        }
        bones.iter().zip(&rest.centres).enumerate().map(|(i, (b, c))| if i == 0 { IDENTITY } else { mul(b, &shift(c.0.map(|x| -x))) }).collect()
    }

    fn skeletal(&self, tracks: &[Track], t: f32) -> Vec<Mat> {
        // Rotation is kept as angles only where a curve gives them.
        let mut values: HashMap<usize, [Option<f32>; 9]> = HashMap::new();
        for k in tracks {
            values.entry(k.bone).or_default()[k.kind] = Some(k.at(t));
        }
        let mirror = scaling([1.0, 1.0, -1.0]);
        let place = |list: &mut Vec<Mat>, parent: Option<usize>, local: &Mat| {
            let m = parent.map_or_else(|| mul(local, &mirror), |p| mul(&list[p], local));
            list.push(m);
        };
        let (mut still, mut moved) = (vec![], vec![]);
        for (i, (parent, rest)) in self.sk.bones.iter().enumerate() {
            place(&mut still, *parent, rest);
            let local = match values.get(&i) {
                None => *rest,
                Some(v) => {
                    let (p, q, s) = split(rest);
                    let any = |k: usize| v[k..k + 3].iter().any(Option::is_some);
                    let get = |k: usize, none: f32| std::array::from_fn::<f32, 3, _>(|c| v[k + c].unwrap_or(none));
                    let q = if any(0) { let a = get(0, 0.0); euler(a[0], a[1], a[2]) } else { q };
                    let p = if any(3) { get(3, 0.0) } else { p };
                    let s = if any(6) { get(6, 1.0) } else { s };
                    mul(&mul(&shift(p), &turn(q)), &scaling(s))
                }
            };
            place(&mut moved, *parent, &local);
        }
        still.iter().zip(&moved).map(|(s, m)| inverse(s).map_or(IDENTITY, |s| mul(m, &s))).collect()
    }

    /// Positions and normals of all vertices at a time in seconds.
    pub fn pose(&self, m: &Model, rest: &Rest, t: f32) -> Vec<(Vec3, Vec3)> {
        use rayon::prelude::*;
        let bones = self.bones(rest, t);
        let skeletal = self.is_skeletal();
        m.verts
            .par_iter()
            .map(|v| {
                let mat = if skeletal {
                    let mut sum = [[0.0f32; 4]; 3];
                    for (b, w) in v.skin.iter().filter(|s| s.1 > 0) {
                        let b = bones.get(*b as usize).unwrap_or(&IDENTITY);
                        (0..3).for_each(|r| (0..4).for_each(|c| sum[r][c] += b[r][c] * *w as f32 / 255.0));
                    }
                    if v.skin[0].1 == 0 { IDENTITY } else { sum }
                } else {
                    *bones.get(v.bone as usize).unwrap_or(&IDENTITY)
                };
                (point(&mat, v.pos), direction(&mat, v.normal))
            })
            .collect()
    }
}

/// Middle and weight of each bone group of a model at rest.
pub struct Rest {
    pub centres: Vec<(Vec3, f32)>,
}
impl Rest {
    pub fn new(m: &Model) -> Self {
        let n = m.verts.iter().map(|v| v.bone as usize + 1).max().unwrap_or(1);
        let mut c = vec![([0.0f64; 3], 0.0f64); n];
        for v in m.parts.iter().flat_map(|p| &p.index).map(|i| &m.verts[*i as usize]) {
            let c = &mut c[v.bone as usize];
            (0..3).for_each(|i| c.0[i] += v.pos[i] as f64);
            c.1 += 1.0;
        }
        Self { centres: c.into_iter().map(|(s, w)| (s.map(|x| if w > 0.0 { (x / w) as f32 } else { 0.0 }), w as f32)).collect() }
    }
}

pub fn need<T>(v: Option<T>, what: &str) -> Result<T> {
    v.ok_or_else(|| anyhow!("{what} is missing"))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn close(a: &Mat, b: &Mat) -> bool {
        a.iter().flatten().zip(b.iter().flatten()).all(|(x, y)| (x - y).abs() < 1e-3)
    }
    #[test]
    fn matrices() {
        let m = mul(&mul(&shift([3.0, -2.0, 5.0]), &turn(euler(0.4, -2.0, 1.1))), &scaling([2.0, 0.5, 1.5]));
        assert!(close(&mul(&m, &inverse(&m).unwrap()), &IDENTITY));
        let (p, q, s) = split(&m);
        assert!(close(&m, &mul(&mul(&shift(p), &turn(q)), &scaling(s))));
        // y after x after z
        let e = mul(&mul(&turn(euler(0.0, 0.7, 0.0)), &turn(euler(0.3, 0.0, 0.0))), &turn(euler(0.0, 0.0, -0.9)));
        assert!(close(&e, &turn(euler(0.3, 0.7, -0.9))));
    }
    #[test]
    fn curve_hits_its_keys() {
        let t = Track { bone: 0, kind: 0, keys: vec![[0.0, 1.0, 2.0, 0.0, 2.0, 0.0], [10.0, 5.0, 2.0, 0.0, 2.0, 0.0]] };
        assert!((t.at(0.0) - 1.0).abs() < 1e-3 && (t.at(10.0) - 5.0).abs() < 1e-3 && (t.at(5.0) - 3.0).abs() < 1e-2 && t.at(99.0) == 5.0);
    }
    #[test]
    fn loops_do_not_stand_still() {
        let sk = std::sync::Arc::new(Skeleton { steps: vec![(1, vec![0])], bones: vec![] });
        let film = |x: &[f32]| Animation { id: 1, length: x.len() as f32 * 0.1, skeleton: 0, once: false, sk: sk.clone(), motion: Moves::Frames(x.iter().enumerate().map(|(i, x)| (i as f32 * 0.1, vec![[*x, 0.0, 0.0, 0.0]])).collect()) };
        let rest = Rest { centres: vec![([0.0; 3], 1.0); 2] };
        let a = film(&[0.0, 4.0, 8.0, 0.0, 0.0]).looping();
        assert!((a.length - 0.3).abs() < 1e-6);
        assert!((a.bones(&rest, 0.25)[1][0][3] - 4.0).abs() < 1e-3, "on its way back to the start");
        // Others stay as they are, also those that never move.
        assert_eq!(film(&[0.0, 4.0, 8.0]).looping().length, film(&[0.0, 4.0, 8.0]).length);
        assert!(film(&[1.0; 5]).looping().length > 0.1);
    }
    #[test]
    fn forgotten_corners_move_along() {
        let v = |x: f32, bone, skin| crate::model::Vertex { pos: [x, 0.0, 0.0], bone, skin: [(skin, 255), (0, 0), (0, 0), (0, 0)], ..Default::default() };
        let part = |index| crate::model::Part { material: -1, index };
        // The third corner hangs on the second, the next on the third; the last triangle on nothing.
        let mut m = Model { verts: vec![v(0.0, 4, 1), v(5.0, 6, 1), v(6.0, 0, 1), v(9.0, 0, 1), v(50.0, 0, 2), v(51.0, 0, 2), v(52.0, 0, 9)], parts: vec![part(vec![0, 1, 2, 2, 3, 2]), part(vec![4, 5, 6])], ..Default::default() };
        m.join_loose();
        assert_eq!(m.verts.iter().map(|v| v.bone).collect::<Vec<_>>(), [4, 6, 6, 6, 0, 0, 0]);
        m.join_body(&Model { verts: vec![v(50.0, 7, 1), v(80.0, 8, 2)], ..Default::default() });
        assert_eq!(m.verts.iter().map(|v| v.bone).collect::<Vec<_>>(), [4, 6, 6, 6, 8, 8, 0]);
    }
    #[test]
    fn touching_parts_share_bones() {
        let v = |x: f32, bone| crate::model::Vertex { pos: [x, 0.0, 0.0], normal: [0.0; 3], uv: [0.0; 2], hsl: 0, alpha: 255, bone, skin: [(0, 0); 4] };
        let part = |verts| Model { verts, ..Default::default() };
        let mut m = part(vec![v(1.0, 7), v(2.0, 0)]);
        m.merge(part(vec![v(1.0, 0), v(2.0, 5), v(3.0, 6)]));
        assert_eq!(m.verts.iter().map(|v| v.bone).collect::<Vec<_>>(), [7, 0, 7, 5, 6]);
    }
    #[test]
    fn touching_parts_share_light() {
        let v = |x: f32, normal| crate::model::Vertex { pos: [x, 0.0, 0.0], normal, ..Default::default() };
        let part = |verts, index| Model { verts, parts: vec![crate::model::Part { material: -1, index }], ..Default::default() };
        let (up, ahead) = ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
        // Two triangles above and one below meet at 1; the edge at 2 is hard, 3 is touched by nothing.
        let mut m = part(vec![v(1.0, up), v(2.0, up), v(2.0, ahead), v(3.0, up), v(5.0, up)], vec![0, 1, 3, 0, 2, 4]);
        m.join(part(vec![v(1.0, ahead), v(2.0, ahead), v(4.0, ahead), v(5.0, [0.0, -1.0, 0.0])], vec![0, 1, 2, 3, 1, 2]));
        let mixed = [0.0, 2.0 / 3.0, 1.0 / 3.0];
        for i in [0, 5] {
            assert!(m.verts[i].normal.iter().zip(mixed).all(|(a, b)| (a - b).abs() < 1e-5), "{:?}", m.verts[i]);
        }
        assert_eq!([1, 2, 3, 4, 6, 7, 8].map(|i| m.verts[i].normal), [up, ahead, up, up, ahead, ahead, [0.0, -1.0, 0.0]]);
        // A plain merge leaves everything as it is.
        let mut m = part(vec![v(1.0, up)], vec![0, 0, 0]);
        m.merge(part(vec![v(1.0, ahead)], vec![0, 0, 0]));
        assert_eq!([m.verts[0].normal, m.verts[1].normal], [up, ahead]);
    }
}
