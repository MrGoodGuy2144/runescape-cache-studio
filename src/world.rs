//! The world as it looks from the ground: squares of the map with their slopes, water, objects,
//! light, fog and sky, ready to be drawn by the graphics card.
use crate::backdrop::{SKIES, Sky, dome_of};
use crate::cache::{Cache, Kind, num};
use crate::core::{Reader, idx};
use crate::map::{Loc, Nudge, SIDE, placed, small, tiles};
use crate::model::Model;
use crate::places::Places;
use crate::raster::{MipMap, Surface};
use crate::routes::Place;
use crate::stages::Stages;
use crate::anim::{Animation, Rest};
use crate::transmog::size_of;
use anyhow::{Context, Result, anyhow, ensure};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

/// Units along one side of a tile.
pub const TILE: f32 = 512.0;
/// Units for one step of the heights in the files.
const STEP: f32 = 32.0;
/// Steps between two floors where the files say nothing.
const STOREY: f32 = 30.0;
/// The ground of a square is stored with one more tile on each side.
const WIDE: usize = SIDE + 2;
/// Tiles along one side of the pieces that are left out together when they are out of sight.
const PIECE: usize = 16;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Cell {
    /// Units above the zero of the map, at the south-western corner.
    pub high: f32,
    /// One more than the number, 0 for none.
    under: u16,
    /// Already blended with its neighbours.
    colour: u16,
    over: u16,
    shape: u8,
    /// How far the ground lies below this height where there is water, which reaches up to it.
    deep: f32,
    water: Option<u16>,
}
/// Light and air of a square.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Air {
    pub sun: [f32; 3],
    /// Light that comes from everywhere.
    pub around: [f32; 3],
    /// The way the light goes.
    pub way: [f32; 3],
    pub fog: [f32; 3],
    /// Grows with the thickness of the fog.
    pub thick: f32,
    /// Number of its sky.
    pub sky: Option<u32>,
}
impl Default for Air {
    fn default() -> Self {
        Self { sun: [1.0; 3], around: [0.06, 0.14, 0.28], way: [-0.4, -0.8, -0.4], fog: [0.54, 0.61, 0.8], thick: 850.0, sky: None }
    }
}
/// The ground of a square.
pub struct Ground {
    floors: [Option<Vec<Cell>>; 4],
    pub(crate) flags: Vec<u8>,
    pub air: Air,
}
impl Ground {
    /// Whether a tile of this square has ground, the kind on top of it, and whether it is under water.
    pub(crate) fn tile(&self, level: usize, x: usize, y: usize) -> (bool, u16, bool) {
        self.floors[level].as_ref().map_or((false, 0, false), |f| {
            let c = &f[(x + 1) * WIDE + y + 1];
            (c.under > 0 || c.over > 0, c.over, c.water.is_some())
        })
    }
}
fn cells(d: &[u8]) -> Result<[Option<Vec<Cell>>; 4]> {
    ensure!(d.starts_with(b"jagx\x01"), "unknown map format");
    let mut r = Reader::new(&d[5..]);
    let mut out = [None, None, None, None];
    while r.remaining() > 0 {
        let level = r.u8()? as usize;
        ensure!(level < 4 && out[level].is_none(), "unknown floor {level}");
        let mut all = Vec::with_capacity(WIDE * WIDE);
        for _ in 0..WIDE * WIDE {
            let f = r.u8()?;
            let mut c = Cell::default();
            let mut high = r.u16()?;
            if f & 1 != 0 {
                let water = f & 16 != 0;
                let deep = high;
                if water {
                    high = r.u16()?;
                }
                c.under = small(&mut r)? as u16;
                if c.under > 0 {
                    c.colour = r.u16()?;
                }
                c.over = small(&mut r)? as u16;
                if water {
                    (c.water, c.deep) = (Some(small(&mut r)? as u16), deep as f32 * STEP);
                }
                if c.over > 0 {
                    c.shape = r.u8()?;
                    if water {
                        small(&mut r)?;
                    }
                }
            }
            // 1 stands for no height at all, and 0 for the usual one.
            c.high = match high { 0 if level > 0 => STOREY, 1 => 0.0, h => h as f32 } * STEP;
            all.push(c);
        }
        out[level] = Some(all);
    }
    // Upper floors count from the one below.
    for l in 1..4 {
        let (low, up) = out.split_at_mut(l);
        if let (Some(low), Some(up)) = (low[l - 1].as_ref(), up[0].as_mut()) {
            for (a, b) in low.iter().zip(up) {
                b.high += a.high;
            }
        }
    }
    Ok(out)
}
/// Three floats a little farther on.
fn around(d: &[u8]) -> [f32; 3] {
    std::array::from_fn(|i| d.get(AROUND + i * 4..).and_then(|d| d.first_chunk::<4>()).map_or(0.1, |b| f32::from_be_bytes(*b)).clamp(0.0, 1.0))
}
const AROUND: usize = 87;
fn air(d: &[u8], ground: &[u8]) -> Result<Air> {
    let mut r = Reader::new(d);
    let colour = |r: &mut Reader| -> Result<[f32; 3]> {
        let c = r.u32()?;
        Ok([16, 8, 0].map(|s| (c >> s & 255) as f32 / 255.0))
    };
    let sun = colour(&mut r)?;
    let way = [r.u16()?, r.u16()?, r.u16()?].map(|v| v as i16 as f32);
    r.take(6 + 12)?;
    let fog = colour(&mut r)?;
    let thick = r.u16()? as f32;
    let around = around(d);
    // The sky is named behind the tiles.
    let mut g = Reader::new(ground);
    let sky = (|| {
        g.take(8).ok()?;
        (g.u8().ok()? == 0x80).then(|| g.u16().ok())?
    })();
    let l = way.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-3);
    Ok(Air { sun, around, way: way.map(|v| v / l), fog, thick, sky: sky.map(u32::from) })
}

/// Corner of the ground and of things that stand still.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Corner {
    pub pos: [f32; 3],
    /// The last one is 127 for the ground and 64 for grass, which has its colour.
    pub normal: [i8; 4],
    pub uv: [f32; 2],
    pub colour: [u8; 4],
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum How {
    /// Covers what is behind it.
    Solid,
    /// A second kind of ground that fades into the first.
    Fading,
    /// Drawn last, from far to near.
    Glass,
    Water,
    /// The floor of the empty stage: without a texture exactly its colour. Alpha is how much of it is
    /// there, the rest looks like the fog.
    Floor,
}
#[derive(Clone, Debug)]
pub struct Patch {
    pub how: How,
    pub material: i32,
    pub first: u32,
    pub count: u32,
}
/// A corner of something that moves: where it is at rest, and up to four bones with their shares.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Skin {
    pub pos: [f32; 3],
    pub normal: [i8; 4],
    pub bones: [u16; 4],
    pub share: [u8; 4],
}
/// How something moves while nobody touches it.
pub struct Moving {
    animation: Animation,
    rest: Rest,
    scale: Mat,
}
impl Moving {
    /// Nothing for models without its bones, or when nothing moves.
    fn new(m: &Model, animation: Animation, scale: [f32; 3]) -> Option<(Self, Vec<Skin>)> {
        if animation.length.is_nan() || animation.length < 0.1 || !animation.fits(m) {
            return None;
        }
        let rest = Rest::new(m);
        let [a, b, c] = [0.0, 0.37, 0.71].map(|k| animation.bones(&rest, animation.length * k));
        let same = |a: &[Mat], b: &[Mat]| a.iter().flatten().flatten().zip(b.iter().flatten().flatten()).all(|(a, b)| (a - b).abs() < 1e-3);
        if same(&a, &b) && same(&a, &c) || a.len() > 2000 {
            return None;
        }
        let none = a.len() as u16;
        let skin = m.verts.iter().map(|v| {
            let (mut bones, mut share) = ([none; 4], [255, 0, 0, 0]);
            if !animation.is_skeletal() {
                bones[0] = v.bone.min(none);
            } else if v.skin[0].1 > 0 {
                (bones, share) = (v.skin.map(|s| s.0.min(none)), v.skin.map(|s| s.1));
            }
            Skin { pos: v.pos, normal: byte(v.normal), bones, share }
        }).collect();
        Some((Self { animation, rest, scale: scaling(scale) }, skin))
    }
    /// Every bone at this time, and one that does not move. `shift` from 0 to 1 is where it begins.
    pub fn bones(&self, seconds: f32, shift: f32) -> Vec<Mat> {
        let mut all = self.animation.bones(&self.rest, seconds % self.animation.length + shift * self.animation.length);
        all.push(scaling([1.0; 3]));
        all.iter_mut().for_each(|m| *m = times(&self.scale, m));
        all
    }
}
/// Triangles that are drawn together.
#[derive(Default)]
pub struct Mesh {
    pub corners: Vec<Corner>,
    pub index: Vec<u32>,
    pub patches: Vec<Patch>,
    /// For each corner, when it can move.
    pub skin: Vec<Skin>,
    /// A person or monster.
    pub alive: bool,
    /// Only small things, which cannot be seen from far away.
    pub small: bool,
    /// Only there during quests.
    pub quest: bool,
    pub low: [f32; 3],
    pub high: [f32; 3],
}
/// Triangles by the way they are drawn.
#[derive(Default)]
struct Heap {
    corners: Vec<Corner>,
    by: BTreeMap<(How, i32), Vec<u32>>,
}
impl Heap {
    fn done(self) -> Mesh {
        let mut m = Mesh { corners: self.corners, low: [f32::MAX; 3], high: [f32::MIN; 3], ..Default::default() };
        for ((how, material), list) in self.by {
            m.patches.push(Patch { how, material, first: m.index.len() as u32, count: list.len() as u32 });
            m.index.extend(list);
        }
        for c in &m.corners {
            for i in 0..3 {
                m.low[i] = m.low[i].min(c.pos[i]);
                m.high[i] = m.high[i].max(c.pos[i]);
            }
        }
        m.corners.shrink_to_fit();
        m.index.shrink_to_fit();
        m
    }
}
/// A bright green that stands for no colour: the texture alone, or nothing at all without one.
const UNSET: u16 = 20287;

/// Colours as the game itself shows them: even the greys are a little warm or cold.
fn tone(c: u16) -> [f32; 3] {
    let (h, s, l) = ((c >> 10) as f32 / 64.0 + 1.0 / 128.0, (c >> 7 & 7) as f32 / 8.0 + 1.0 / 16.0, (c & 127) as f32 / 127.0);
    let a = s * l.min(1.0 - l);
    [0.0, 8.0, 4.0].map(|n| {
        let k = (n + h * 12.0) % 12.0;
        l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    })
}
fn byte(n: [f32; 3]) -> [i8; 4] {
    let l = n.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
    [(n[0] / l * 127.0) as i8, (n[1] / l * 127.0) as i8, (n[2] / l * 127.0) as i8, 0]
}

/// Three rows of a matrix with the place in the last column.
pub type Mat = [[f32; 4]; 3];
pub fn times(a: &Mat, b: &Mat) -> Mat {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum::<f32>() + if j == 3 { a[i][3] } else { 0.0 }))
}
pub fn point(m: &Mat, p: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| m[i][0] * p[0] + m[i][1] * p[1] + m[i][2] * p[2] + m[i][3])
}
pub(crate) fn shift(p: [f32; 3]) -> Mat {
    [[1.0, 0.0, 0.0, p[0]], [0.0, 1.0, 0.0, p[1]], [0.0, 0.0, 1.0, p[2]]]
}
pub(crate) fn scaling(s: [f32; 3]) -> Mat {
    [[s[0], 0.0, 0.0, 0.0], [0.0, s[1], 0.0, 0.0], [0.0, 0.0, s[2], 0.0]]
}
/// Eighths of a full turn, from north to east.
fn eighths(n: u8) -> Mat {
    turning(n as f32 * std::f32::consts::FRAC_PI_4)
}
/// Radians, from north to east.
pub(crate) fn turning(a: f32) -> Mat {
    let (s, c) = a.sin_cos();
    [[c, 0.0, s, 0.0], [0.0, 1.0, 0.0, 0.0], [-s, 0.0, c, 0.0]]
}
fn turned([x, y, z, w]: [f32; 4]) -> Mat {
    let l = (x * x + y * y + z * z + w * w).sqrt();
    if l < 1e-3 {
        return shift([0.0; 3]);
    }
    let [x, y, z, w] = [x / l, y / l, z / l, w / l];
    [[1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w), 0.0], [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w), 0.0], [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y), 0.0]]
}

/// A model that stands in many places.
pub struct Form {
    pub mesh: Mesh,
    pub centre: [f32; 3],
    pub radius: f32,
    pub moves: Option<Moving>,
    /// Middle and size of what hangs on each bone, for a `Figure`.
    pub reach: Vec<([f32; 3], f32)>,
    /// What its materials look like.
    pub skins: Skins,
}
/// Kept with what needs them: making them again would hold up the picture.
pub type Skins = Vec<(i32, Option<Arc<Surface>>)>;
impl Form {
    /// Middle and size with these bones, in this place.
    pub fn extent(&self, mat: &Mat, bones: Option<&[Mat]>) -> ([f32; 3], f32) {
        let (mut centre, mut radius) = (self.centre, self.radius);
        if let Some(b) = bones.filter(|_| !self.reach.is_empty()) {
            let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
            for ((c, r), m) in self.reach.iter().zip(b).filter(|x| x.0.1 >= 0.0) {
                let (c, r) = (point(m, *c), r * widest(m));
                for i in 0..3 {
                    (lo[i], hi[i]) = (lo[i].min(c[i] - r), hi[i].max(c[i] + r));
                }
            }
            if lo[0] <= hi[0] {
                centre = std::array::from_fn(|i| (lo[i] + hi[i]) / 2.0);
                radius = (0..3).map(|i| (hi[i] - lo[i]).powi(2)).sum::<f32>().sqrt() / 2.0;
            }
        }
        (point(mat, centre), radius * widest(mat))
    }
}
/// The most it makes anything longer.
fn widest(m: &Mat) -> f32 {
    (0..3).map(|j| (0..3).map(|i| m[i][j] * m[i][j]).sum::<f32>()).fold(0.0, f32::max).sqrt()
}
/// A model that every animation made for its bones can move, also short ones and those that stand still.
pub struct Figure {
    rest: Rest,
    /// With the bone groups of classic animations, and with the bones of skeletal ones. The same
    /// one twice when the model has no bones.
    forms: [Arc<Form>; 2],
}
impl Figure {
    pub fn still(&self) -> &Arc<Form> {
        &self.forms[0]
    }
    pub fn rest(&self) -> &Rest {
        &self.rest
    }
    /// What to draw for a time in seconds, and with which bones: one for each the skin uses, and
    /// one last that does not move.
    pub fn pose(&self, a: &Animation, seconds: f32) -> (&Arc<Form>, Option<Vec<Mat>>) {
        let form = &self.forms[a.is_skeletal() as usize];
        if form.mesh.skin.is_empty() {
            return (form, None);
        }
        let mut all = a.bones(&self.rest, seconds);
        all.truncate(form.reach.len() - 1);
        all.resize(form.reach.len(), scaling([1.0; 3]));
        (form, Some(all))
    }
}
/// Someone or something of the world by itself, for other animations than its usual one.
pub struct Acting {
    pub figure: Figure,
    pub mat: Mat,
    /// Tells which animations fit.
    pub model: Model,
}
/// The skin for all animations of one kind, and what `Form::reach` needs.
fn skin_of(m: &Model, skeletal: bool) -> (Vec<Skin>, Vec<([f32; 3], f32)>) {
    let none = if skeletal { m.verts.iter().flat_map(|v| v.skin).filter(|s| s.1 > 0).map(|s| s.0.wrapping_add(1)).max().unwrap_or(0) } else { m.verts.iter().map(|v| v.bone + 1).max().unwrap_or(0) };
    let skin: Vec<Skin> = m.verts.iter().map(|v| {
        let (mut bones, mut share) = ([none; 4], [255, 0, 0, 0]);
        if skeletal && v.skin[0].1 > 0 {
            (bones, share) = (v.skin.map(|s| s.0.min(none)), v.skin.map(|s| s.1));
        } else if !skeletal && v.bone > 0 {
            bones[0] = v.bone;
        }
        Skin { pos: v.pos, normal: byte(v.normal), bones, share }
    }).collect();
    let mut boxes = vec![([f32::MAX; 3], [f32::MIN; 3]); none as usize + 1];
    for s in m.parts.iter().flat_map(|p| &p.index).map(|i| &skin[*i as usize]) {
        for (b, _) in s.bones.iter().zip(s.share).filter(|b| b.1 > 0) {
            let (lo, hi) = &mut boxes[*b as usize];
            for i in 0..3 {
                (lo[i], hi[i]) = (lo[i].min(s.pos[i]), hi[i].max(s.pos[i]));
            }
        }
    }
    // Less than nothing: nobody hangs there.
    let reach = boxes.into_iter().map(|(lo, hi)| if lo[0] > hi[0] { ([0.0; 3], -1.0) } else { (std::array::from_fn(|i| (lo[i] + hi[i]) / 2.0), (0..3).map(|i| (hi[i] - lo[i]).powi(2)).sum::<f32>().sqrt() / 2.0) }).collect();
    (skin, reach)
}
/// One of these places.
pub struct Spot {
    pub form: Arc<Form>,
    pub mat: Mat,
    /// Middle and size there.
    pub centre: [f32; 3],
    pub radius: f32,
    /// Number of the object or person.
    pub id: u32,
    /// Only there during a quest, an event or the like.
    pub quest: bool,
}
/// Colour of a sky where it meets the ground, for the fog of a stage that has one.
pub fn horizon(s: &Sky) -> [f32; 3] {
    match s {
        Sky::Plain(c) => c.map(|c| c as f32 / 255.0),
        Sky::Cube(f) => {
            let (mut sum, mut n) = ([0.0f32; 3], 0.0f32);
            // The middle of the four sides.
            for i in [&f[0], &f[1], &f[4], &f[5]] {
                for p in i.px[i.h * 7 / 16 * i.w * 4..i.h / 2 * i.w * 4].as_chunks::<4>().0 {
                    (0..3).for_each(|k| sum[k] += p[k] as f32 / 255.0);
                    n += 1.0;
                }
            }
            sum.map(|v| v / n.max(1.0))
        }
    }
}
/// What is wanted besides the world as it always is.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Show {
    pub people: bool,
    /// Those who are only there during quests and the like, and such things.
    pub quest: bool,
}
/// A square of the map, ready to be drawn.
pub struct Block {
    pub at: (u8, u8),
    pub meshes: Vec<Mesh>,
    pub spots: Vec<Spot>,
    /// Things that became a part of the ground.
    pub named: Vec<Named>,
    /// People and monsters.
    pub people: Vec<Spot>,
    pub air: Air,
    /// Every form in it once, and the looks of all materials.
    pub forms: Vec<Arc<Form>>,
    pub skins: Skins,
}
impl Block {
    /// Collects what the card needs of it.
    fn gather(mut self, w: &World) -> Self {
        let mut forms: HashMap<*const Form, Arc<Form>> = HashMap::new();
        for s in self.spots.iter().chain(&self.people) {
            forms.entry(Arc::as_ptr(&s.form)).or_insert_with(|| s.form.clone());
        }
        self.forms = forms.into_values().collect();
        let mut skins: BTreeMap<i32, Option<Arc<Surface>>> = self.forms.iter().flat_map(|f| f.skins.iter().cloned()).collect();
        for p in self.meshes.iter().flat_map(|m| &m.patches) {
            skins.entry(p.material).or_insert_with(|| w.surface(p.material));
        }
        self.skins = skins.into_iter().collect();
        self
    }
    pub fn spots(&self, show: Show) -> impl Iterator<Item = &Spot> {
        self.spots.iter().chain(self.people.iter().filter(move |_| show.people)).filter(move |s| show.quest || !s.quest)
    }
    pub fn meshes(&self, show: Show) -> impl Iterator<Item = &Mesh> {
        self.meshes.iter().filter(move |m| show.quest || !m.quest)
    }
    pub fn named(&self, show: Show) -> impl Iterator<Item = &Named> {
        self.named.iter().filter(move |n| show.quest || !n.quest)
    }
}
/// An object of a square: which, and the middle and size of what is seen of it.
#[derive(Clone, Copy, Debug)]
pub struct Named {
    pub id: u32,
    pub centre: [f32; 3],
    pub radius: f32,
    pub quest: bool,
}

/// What the settings of an object say about how it is drawn.
struct Thing {
    /// Only there during a quest.
    quest: bool,
    size: [u8; 2],
    groups: Vec<(u8, Vec<u32>)>,
    recolour: Vec<(u16, u16)>,
    retexture: Vec<(u16, u16)>,
    mirrored: bool,
    scale: [f32; 3],
    by: [f32; 3],
    /// Distance from the wall for things that hang there.
    wall: f32,
    follow: Follow,
    animation: Option<u32>,
    /// How much brighter it is where the sun does not reach.
    ambient: i8,
}
#[derive(Clone, Copy, PartialEq)]
enum Follow {
    No,
    /// All of it goes up and down with the ground.
    All,
    /// Less and less up to this part of its height.
    Up(f32),
    /// It leans with the slope as a whole.
    Lean,
    /// Stretched from the ground up to the floor above, and so much farther. Cliffs are made that way.
    Between(f32),
    /// Hangs from the floor above.
    Below,
}
/// A kind of ground: how it is drawn.
#[derive(Clone, Copy)]
struct Look {
    material: i32,
    colour: Option<[f32; 3]>,
    size: f32,
    /// A path that fades into what lies around it, not one with an edge.
    soft: bool,
    water: bool,
    /// What water looks like where it is deep.
    deep: Option<[f32; 3]>,
}
impl Look {
    /// The colour of deep water. The stored ones are for looking straight into the dark.
    fn depths(&self) -> [f32; 3] {
        match (self.deep, self.colour) {
            (Some(c), _) => c.map(|v| v.powf(0.6)),
            // Swamps and the like. The usual one only stands for the grey texture.
            (None, Some(c)) if ![HOLE, PALE, [1.0; 3]].contains(&c) => c,
            _ => SEA,
        }
    }
}
const PALE: [f32; 3] = [96.0 / 255.0, 118.0 / 255.0, 154.0 / 255.0];
const HOLE: [f32; 3] = [1.0, 0.0, 1.0];
/// Deep water that has no colour of its own.
const SEA: [f32; 3] = [0.13, 0.36, 0.56];
/// Below this one sees no difference any more. The shader knows it as well.
const DEEP: f32 = 4000.0;
/// Water lies a little lower than the shore.
const SINK: f32 = 24.0;

pub struct World {
    pub c: Arc<Cache>,
    under: HashMap<u32, Look>,
    over: HashMap<u32, Look>,
    grounds: Mutex<HashMap<(u8, u8), Option<Arc<Ground>>>>,
    things: Mutex<HashMap<u32, Option<Arc<Thing>>>>,
    forms: Mutex<HashMap<(u32, u8), Option<Arc<Form>>>>,
    surfaces: Mutex<HashMap<i32, Option<Arc<Surface>>>>,
    /// Of particles.
    dust: Mutex<HashMap<i32, Option<Arc<Surface>>>>,
    bodies: Mutex<HashMap<u32, Option<Arc<Form>>>>,
    /// Who is where, for each square.
    folk: HashMap<(u8, u8), Vec<(u32, Place)>>,
    pub(crate) stages: Stages,
    /// Longest side of a texture.
    fine: usize,
    grass: Mutex<HashMap<i32, bool>>,
    /// Models of objects read just now. Many objects share one and differ in colour only.
    models: Mutex<HashMap<u32, Arc<Model>>>,
    /// Builds squares, and leaves some of the processor to the window.
    workers: rayon::ThreadPool,
}
/// Returns memory that was freed to the system. The one of Linux keeps gigabytes otherwise.
pub fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        unsafe { malloc_trim(0) };
    }
}
/// Drops something big without holding up the window.
pub fn forget(ctx: &eframe::egui::Context, what: impl Send + 'static) {
    let ctx = ctx.clone();
    crate::sys::thread::spawn(move || {
        drop(what);
        give_back();
        // The card is tidied up with the next picture.
        ctx.request_repaint();
    });
}
/// The ground of a square and those around it, to look at many places quickly.
struct Near<'a> {
    world: &'a World,
    mid: [i32; 2],
    all: [Option<Arc<Ground>>; 9],
}
impl Near<'_> {
    fn cell(&self, level: usize, x: i32, y: i32) -> Option<Cell> {
        let [i, j] = [x.div_euclid(64) - self.mid[0] + 1, y.div_euclid(64) - self.mid[1] + 1];
        if !(0..3).contains(&i) || !(0..3).contains(&j) {
            return self.world.cell(level, x, y);
        }
        cell_of(self.all[(i * 3 + j) as usize].as_ref()?, level, x, y)
    }
    fn height(&self, level: usize, x: f32, z: f32) -> f32 {
        height_of(&|l, x, y| self.cell(l, x, y), level, x, z)
    }
    /// Colour of the ground without paths.
    fn soil(&self, level: usize, x: f32, z: f32) -> Option<[u8; 3]> {
        let (tx, tz) = ((x / TILE).floor(), (z / TILE).floor());
        let (fx, fz) = (x / TILE - tx, z / TILE - tz);
        let (mut sum, mut all) = ([0.0f32; 3], 0.0);
        for (i, j, k) in [(0, 0, (1.0 - fx) * (1.0 - fz)), (1, 0, fx * (1.0 - fz)), (0, 1, (1.0 - fx) * fz), (1, 1, fx * fz)] {
            if let Some(c) = self.cell(level, tx as i32 + i, tz as i32 + j).filter(|c| c.under > 0) {
                let col = tone(c.colour);
                (0..3).for_each(|n| sum[n] += col[n] * k);
                all += k;
            }
        }
        (all > 0.01).then(|| sum.map(|v| (v / all * 255.0) as u8))
    }
}
fn cell_of(g: &Ground, level: usize, x: i32, y: i32) -> Option<Cell> {
    g.floors[level].as_ref().map(|f| f[(x.rem_euclid(64) + 1) as usize * WIDE + (y.rem_euclid(64) + 1) as usize])
}
/// Height of a corner between tiles. Floors that are not stored are as high as usual.
fn corner_of(cell: &impl Fn(usize, i32, i32) -> Option<Cell>, level: usize, x: i32, y: i32) -> f32 {
    for l in (0..=level).rev() {
        if let Some(c) = cell(l, x, y) {
            return c.high + (level - l) as f32 * STOREY * STEP;
        }
    }
    level as f32 * STOREY * STEP
}
fn height_of(cell: &impl Fn(usize, i32, i32) -> Option<Cell>, level: usize, x: f32, z: f32) -> f32 {
    let (tx, tz) = ((x / TILE).floor(), (z / TILE).floor());
    let (fx, fz) = (x / TILE - tx, z / TILE - tz);
    let (tx, tz) = (tx as i32, tz as i32);
    let [a, b, c, d] = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(i, j)| corner_of(cell, level, tx + i, tz + j));
    // Two triangles, as they are drawn.
    if fx + fz < 1.0 { a + (b - a) * fx + (c - a) * fz } else { d + (c - d) * (1.0 - fx) + (b - d) * (1.0 - fz) }
}

/// Places in a tile, in quarters, as the shapes of the ground use them.
const POINTS: [[f32; 2]; 17] = [
    [0.0, 0.0],
    [0.0, 0.0], [0.5, 0.0], [1.0, 0.0], [1.0, 0.5], [1.0, 1.0], [0.5, 1.0], [0.0, 1.0], [0.0, 0.5],
    [0.5, 0.25], [0.75, 0.5], [0.5, 0.75], [0.25, 0.5], [0.25, 0.25], [0.75, 0.25], [0.75, 0.75], [0.25, 0.75],
];
const SHAPES: [&[u8]; 13] = [&[1, 3, 5, 7], &[1, 3, 5, 7], &[1, 3, 5, 7], &[1, 3, 5, 7, 6], &[1, 3, 5, 7, 6], &[1, 3, 5, 7, 6], &[1, 3, 5, 7, 6], &[1, 3, 5, 7, 2, 6], &[1, 3, 5, 7, 2, 8], &[1, 3, 5, 7, 2, 8], &[1, 3, 5, 7, 11, 12], &[1, 3, 5, 7, 11, 12], &[1, 3, 5, 7, 13, 14]];
/// Triangles: whether it is the upper ground, and three of the places above.
const FACES: [&[[u8; 4]]; 13] = [
    &[[0, 1, 2, 3], [0, 0, 1, 3]],
    &[[1, 1, 2, 3], [1, 0, 1, 3]],
    &[[0, 1, 2, 3], [1, 0, 1, 3]],
    &[[0, 0, 1, 2], [0, 0, 2, 4], [1, 0, 4, 3]],
    &[[0, 0, 1, 4], [0, 0, 4, 3], [1, 1, 2, 4]],
    &[[0, 0, 4, 3], [1, 0, 1, 2], [1, 0, 2, 4]],
    &[[0, 1, 2, 4], [1, 0, 1, 4], [1, 0, 4, 3]],
    &[[0, 4, 1, 2], [0, 4, 2, 5], [1, 0, 4, 5], [1, 0, 5, 3]],
    &[[0, 4, 1, 2], [0, 4, 2, 3], [0, 4, 3, 5], [1, 0, 4, 5]],
    &[[0, 0, 4, 5], [1, 4, 1, 2], [1, 4, 2, 3], [1, 4, 3, 5]],
    &[[0, 0, 1, 5], [0, 1, 4, 5], [0, 1, 2, 4], [1, 0, 5, 3], [1, 5, 4, 3], [1, 4, 2, 3]],
    &[[1, 0, 1, 5], [1, 1, 4, 5], [1, 1, 2, 4], [0, 0, 5, 3], [0, 5, 4, 3], [0, 4, 2, 3]],
    &[[1, 0, 5, 4], [1, 0, 1, 5], [0, 0, 4, 3], [0, 4, 5, 3], [0, 5, 2, 3], [0, 1, 2, 5]],
];
/// The triangles of a tile with this shape: whether it is the upper ground, and its corners.
fn faces(shape: u8) -> impl Iterator<Item = (bool, [[f32; 2]; 3])> {
    let (kind, turn) = (((shape >> 2) as usize + 1).min(12), shape & 3);
    FACES[kind].iter().map(move |f| {
        let at = |i: u8| {
            let p = SHAPES[kind][i as usize];
            let p = match p {
                1..=8 => (p - 1).wrapping_sub(turn * 2) % 8 + 1,
                9..=12 => (p - 9).wrapping_sub(turn) % 4 + 9,
                _ => (p - 13).wrapping_sub(turn) % 4 + 13,
            };
            POINTS[p as usize]
        };
        (f[0] == 1, [at(f[1]), at(f[2]), at(f[3])])
    })
}

fn look(d: &[u8], over: bool) -> Result<Look> {
    let mut r = Reader::new(d);
    let mut l = Look { material: -1, colour: None, size: TILE, soft: false, water: false, deep: None };
    let colour = |r: &mut Reader| -> Result<[f32; 3]> { Ok([r.u8()?, r.u8()?, r.u8()?].map(|v| v as f32 / 255.0)) };
    loop {
        match (r.u8()?, over) {
            (0, _) => break,
            (1, _) => l.colour = Some(colour(&mut r)?),
            (2, false) | (3, true) => l.material = r.u16()? as i16 as i32,
            (3, false) | (9, true) => l.size = (r.u16()? as f32 * 4.0).max(16.0),
            (20 | 22, true) => drop(r.u16()?),
            (7, true) => drop(r.take(3)?),
            (13, true) => l.deep = Some(colour(&mut r)?),
            (2 | 11 | 14 | 16 | 21, true) => drop(r.u8()?),
            (12, true) => l.soft = true,
            (4 | 5, false) | (5 | 8 | 10, true) => {}
            (o, _) => return Err(anyhow!("unknown field {o}")),
        }
    }
    Ok(l)
}

impl World {
    pub fn new(c: Arc<Cache>, fine: usize) -> Result<Self> {
        let places = Places::new(&c)?;
        let mut folk: HashMap<(u8, u8), Vec<(u32, Place)>> = HashMap::new();
        for (id, at) in places.people(&c) {
            folk.entry(((at.0 / 64) as u8, (at.1 / 64) as u8)).or_default().push((id, at));
        }
        let stages = Stages::new(&c)?;
        let list = |archive: u32, over: bool| -> Result<HashMap<u32, Look>> { Ok(c.entries(idx::CONFIG, archive)?.iter().filter_map(|(id, d)| Some((*id, look(d, over).ok()?))).collect()) };
        let (mut under, mut over) = (list(1, false)?, list(4, true)?);
        for l in under.values_mut().chain(over.values_mut()) {
            l.water = l.material >= 0 && c.internal("material", l.material as u32).is_some_and(|n| n.to_uppercase().contains("WATER"));
        }
        let cores = crate::sys::thread::available_parallelism().map_or(4, |n| n.get());
        let workers = crate::sys::pool(rayon::ThreadPoolBuilder::new().num_threads((cores * 2 / 3).max(2)).thread_name(|i| format!("world {i}")))?;
        Ok(Self { c, under, over, grounds: Default::default(), things: Default::default(), forms: Default::default(), surfaces: Default::default(), dust: Default::default(), bodies: Default::default(), folk, stages, fine, grass: Default::default(), models: Default::default(), workers })
    }

    pub fn ground(&self, at: (u8, u8)) -> Option<Arc<Ground>> {
        if let Some(g) = lock(&self.grounds).get(&at) {
            return g.clone();
        }
        let g = self.read(at).ok().map(Arc::new);
        let mut all = lock(&self.grounds);
        // Neighbours are read as well, for things that reach there.
        if all.len() > 200 {
            all.clear();
        }
        all.insert(at, g.clone());
        g
    }
    fn read(&self, (x, y): (u8, u8)) -> Result<Ground> {
        let all = self.c.entries_once(idx::MAPS, x as u32 | (y as u32) << 7)?;
        let part = |n: u32| all.iter().find(|e| e.0 == n).map(|e| &e.1[..]);
        let old = part(3).context("no ground")?;
        let flags = tiles(old)?;
        let floors = cells(part(5).context("no ground")?)?;
        let air = part(6).and_then(|d| air(d, &old[end(old).unwrap_or(old.len())..]).ok()).unwrap_or_default();
        Ok(Ground { floors, flags: flags.iter().map(|t| t.flags).collect(), air })
    }
    fn cell(&self, level: usize, x: i32, y: i32) -> Option<Cell> {
        if x < 0 || y < 0 || x >= 128 * 64 || y >= 256 * 64 {
            return None;
        }
        let g = self.ground(((x / 64) as u8, (y / 64) as u8))?;
        cell_of(&g, level, x, y)
    }
    /// Height of a corner between tiles. Floors that are not stored are as high as usual.
    fn corner(&self, level: usize, x: i32, y: i32) -> f32 {
        corner_of(&|l, x, y| self.cell(l, x, y), level, x, y)
    }
    fn near_to(&self, at: (u8, u8)) -> Near<'_> {
        let mid = [at.0 as i32, at.1 as i32];
        let all = std::array::from_fn(|i| {
            let (x, y) = (mid[0] + i as i32 / 3 - 1, mid[1] + i as i32 % 3 - 1);
            if (0..128).contains(&x) && (0..256).contains(&y) { self.ground((x as u8, y as u8)) } else { None }
        });
        Near { world: self, mid, all }
    }
    /// Height of the ground at any place, in units.
    pub fn height(&self, level: usize, x: f32, z: f32) -> f32 {
        height_of(&|l, x, y| self.cell(l, x, y), level, x, z)
    }
    /// Where someone stands on this floor of the map: bridges are stored one floor higher.
    pub fn stand(&self, level: u8, x: f32, z: f32) -> f32 {
        let (tx, ty) = ((x / TILE) as u32, (z / TILE) as u32);
        let bridge = self.ground(((tx / 64) as u8, (ty / 64) as u8)).is_some_and(|g| g.flags.get(SIDE * SIDE + (tx % 64) as usize * SIDE + (ty % 64) as usize).is_some_and(|f| f & 2 != 0));
        let level = (level as usize + bridge as usize).min(3);
        self.height(level, x, z)
    }

    pub fn surface(&self, id: i32) -> Option<Arc<Surface>> {
        if id < 0 {
            return None;
        }
        if let Some(s) = lock(&self.surfaces).get(&id) {
            return s.clone();
        }
        let s = self.c.material(id as u32).ok().map(|material| {
            let texture = material.texture.and_then(|t| self.c.texture(t, self.fine).ok()).map(|i| if material.alpha == 0 { i.opaque() } else { i });
            let material = texture.as_ref().map_or(material, |i| material.with(i));
            Arc::new(Surface { material, texture: texture.map(MipMap::new) })
        });
        lock(&self.surfaces).entry(id).or_insert(s).clone()
    }
    /// The same for particles, which need the shape of the texture in any case.
    pub fn dust(&self, id: i32) -> Option<Arc<Surface>> {
        if id < 0 {
            return None;
        }
        if let Some(s) = lock(&self.dust).get(&id) {
            return s.clone();
        }
        let s = self.c.material(id as u32).ok().map(|material| {
            let texture = material.texture.and_then(|t| self.c.texture(t, self.fine.max(512)).ok()).map(MipMap::new);
            Arc::new(Surface { material, texture })
        });
        lock(&self.dust).entry(id).or_insert(s).clone()
    }
    /// The sky with this number.
    pub fn sky(&self, id: u32, size: usize) -> Option<Arc<Sky>> {
        let model = self.c.entries(idx::CONFIG, SKIES).ok()?.iter().find(|e| e.0 == id).and_then(|e| dome_of(&e.1))?;
        Sky::dome(&self.c, model, size).ok().map(Arc::new)
    }
    /// See-through as a whole.
    fn how(&self, material: i32, alpha: u8) -> How {
        match self.surface(material).map_or(0, |s| s.material.alpha) {
            2 => How::Glass,
            0 if (1..250).contains(&alpha) => How::Glass,
            _ => How::Solid,
        }
    }

    fn thing(&self, id: u32) -> Option<Arc<Thing>> {
        if let Some(t) = lock(&self.things).get(&id) {
            return t.clone();
        }
        let t = self.load(id, 0).map(Arc::new);
        lock(&self.things).insert(id, t.clone());
        t
    }
    fn load(&self, id: u32, depth: u8) -> Option<Thing> {
        let m = self.c.config(Kind::Object, id).ok()?;
        let get = |k: &str| num(&m, k);
        let near = |k: &str| m.get(k).and_then(|v| v.as_i64()).unwrap_or(0) as f32;
        let groups: Vec<(u8, Vec<u32>)> = m.get("models").and_then(|v| v.as_array()).into_iter().flatten().filter_map(|g| Some((g["shape"].as_u64()? as u8, g["models"].as_array()?.iter().filter_map(|x| x.as_u64()).map(|x| x as u32).collect()))).collect();
        let size = [get("width").unwrap_or(1).clamp(1, 64) as u8, get("length").unwrap_or(1).clamp(1, 64) as u8];
        if groups.is_empty() && depth < 3 {
            // Things that change look as they do for someone new to the game.
            let (first, quest) = self.stages.look(Kind::Object, id, &m).filter(|f| f.0 != id)?;
            // They stand where the whole of it is, no matter how large they are themselves.
            return self.load(first, depth + 1).map(|t| Thing { size, quest: quest || t.quest, ..t });
        }
        if groups.is_empty() {
            return None;
        }
        let pairs = |k: &str| -> Vec<(u16, u16)> { m.get(k).and_then(|v| v.as_array()).into_iter().flatten().filter_map(|p| Some((p["from"].as_u64()? as u16, p["to"].as_u64()? as u16))).collect() };
        let scale = |k: &str| get(k).map_or(1.0, |v| v as f32 / 128.0);
        Some(Thing {
            quest: false,
            size,
            groups,
            recolour: pairs("recolour"),
            retexture: pairs("retexture"),
            mirrored: m.contains_key("mirrored"),
            scale: [scale("scale_x"), scale("scale_y"), scale("scale_z")],
            // Down is positive in the game.
            by: [near("offset_x") * 4.0, near("offset_y") * -4.0, near("offset_z") * 4.0],
            wall: get("wall_offset").map_or(64.0, |v| v as f32 * 4.0),
            // What the list calls under water hangs from the floor above.
            follow: if m.contains_key("follows_ground") { Follow::All } else if m.contains_key("tilt") { Follow::Lean } else if m.contains_key("under_water") { Follow::Below } else if let Some(v) = m.get("ceiling_offset").and_then(|v| v.as_i64()) { Follow::Between(-v as f32) } else { get("unknown_81").map_or(Follow::No, |v| Follow::Up(v as f32 / 256.0)) },
            animation: self.c.own_animations(Kind::Object, id).first().map(|a| a.1),
            ambient: near("ambient").clamp(0.0, 40.0) as i8,
        })
    }
    fn form(&self, id: u32, t: &Thing, group: u8) -> Option<Arc<Form>> {
        let key = (id, group);
        if let Some(f) = lock(&self.forms).get(&key) {
            return f.clone();
        }
        let f = self.shape(t, group).map(Arc::new);
        lock(&self.forms).entry(key).or_insert(f).clone()
    }
    fn model(&self, id: u32) -> Option<Arc<Model>> {
        if let Some(m) = lock(&self.models).get(&id) {
            return Some(m.clone());
        }
        let m = Arc::new(self.c.model(id).ok()?);
        let mut all = lock(&self.models);
        if all.len() >= 1500 {
            all.clear();
        }
        all.insert(id, m.clone());
        Some(m)
    }
    fn shape(&self, t: &Thing, group: u8) -> Option<Form> {
        let mut whole = Model::default();
        for m in &t.groups.iter().find(|g| g.0 == group)?.1 {
            whole.merge(Model::clone(&*self.model(*m)?));
        }
        // As at the beginning of its movement: some are built in another pose.
        let mut moves = None;
        if let Some(a) = t.animation.and_then(|a| self.c.animation(a).ok()).filter(|a| a.fits(&whole)) {
            let still = whole.clone();
            pose(&mut whole, &a);
            // What leans with the ground becomes a part of it and stays as it is.
            moves = if t.follow == Follow::No { Moving::new(&still, a, [1.0; 3]) } else { None };
        }
        whole.recolour(&t.recolour, &t.retexture);
        let mut form = self.mesh(&whole)?;
        // Below nothing, as what is above tells the ground and plants apart.
        form.mesh.corners.iter_mut().for_each(|c| c.normal[3] = -t.ambient);
        if let Some((m, skin)) = moves {
            (form.moves, form.mesh.skin) = (Some(m), skin);
        }
        Some(form)
    }
    pub fn mesh(&self, m: &Model) -> Option<Form> {
        let mut heap = Heap { corners: m.verts.iter().map(|v| {
            let c = if v.hsl == UNSET { [255; 3] } else { tone(v.hsl).map(|v| (v * 255.0) as u8) };
            let n = if v.normal == [0.0; 3] { [0.0, 1.0, 0.0] } else { v.normal };
            Corner { pos: v.pos, normal: byte(n), uv: v.uv, colour: [c[0], c[1], c[2], v.alpha] }
        }).collect(), ..Default::default() };
        for p in &m.parts {
            for t in p.index.as_chunks::<3>().0 {
                let a = m.verts[t[0] as usize].alpha;
                if p.material < 0 && m.verts[t[0] as usize].hsl == UNSET {
                    continue;
                }
                // Black sheets that face the ground are there to be clicked. The game shows no backs.
                if p.material < 0 && t.iter().all(|i| m.verts[*i as usize].hsl == 0 && m.verts[*i as usize].normal[1] < -0.99) {
                    continue;
                }
                // Light that is black adds nothing: the middle of wisps, which one sees through.
                if p.material >= 0 && t.iter().all(|i| m.verts[*i as usize].hsl & 127 == 0) && self.surface(p.material).is_some_and(|s| s.material.glow && s.material.alpha == 0) {
                    continue;
                }
                // Not seen at all: only there for sources of particles and the like.
                if a > 0 {
                    heap.by.entry((self.how(p.material, a), p.material)).or_default().extend(t);
                }
            }
        }
        if heap.by.is_empty() {
            return None;
        }
        let (lo, hi) = m.bounds();
        let centre = std::array::from_fn(|i| (lo[i] + hi[i]) / 2.0);
        let radius = (0..3).map(|i| (hi[i] - lo[i]).powi(2)).sum::<f32>().sqrt() / 2.0;
        let mesh = heap.done();
        let kinds: std::collections::BTreeSet<i32> = mesh.patches.iter().map(|p| p.material).collect();
        let skins = kinds.into_iter().map(|m| (m, self.surface(m))).collect();
        Some(Form { mesh, centre, radius, moves: None, reach: vec![], skins })
    }

    /// For things with a pose of their own. Nothing when the model is only a source of particles.
    pub fn figure(&self, m: &Model, ambient: i8) -> Option<Figure> {
        let mut form = self.mesh(m)?;
        form.mesh.alive = !m.scenery;
        // As in `shape`.
        form.mesh.corners.iter_mut().for_each(|c| c.normal[3] = -ambient);
        let rest = Rest::new(m);
        let (groups, bones) = (m.verts.iter().any(|v| v.bone > 0), m.verts.iter().any(|v| v.skin[0].1 > 0));
        let with = |skeletal: bool| {
            let (skin, reach) = skin_of(m, skeletal);
            let mesh = Mesh { corners: form.mesh.corners.clone(), index: form.mesh.index.clone(), patches: form.mesh.patches.clone(), skin, alive: form.mesh.alive, low: form.mesh.low, high: form.mesh.high, ..Default::default() };
            Arc::new(Form { mesh, centre: form.centre, radius: form.radius, moves: None, reach, skins: form.skins.clone() })
        };
        let forms = match (groups, bones) {
            (true, true) => [with(false), with(true)],
            (true, false) => [with(false), Arc::new(form)],
            (false, true) => {
                let f = with(true);
                [f.clone(), f]
            }
            (false, false) => {
                let f = Arc::new(form);
                [f.clone(), f]
            }
        };
        Some(Figure { rest, forms })
    }
    /// Which one it really is: things that change have models at some steps only.
    pub fn real(&self, kind: Kind, id: u32) -> u32 {
        let mut id = id;
        for _ in 0..4 {
            let Ok(m) = self.c.config(kind, id) else { break };
            if m.contains_key("models") {
                break;
            }
            let next = self.stages.look(kind, id, &m).map(|l| l.0).filter(|n| *n != id).or_else(|| crate::stages::forms(kind, &m).into_iter().find(|n| *n != id));
            let Some(n) = next else { break };
            id = n;
        }
        id
    }
    /// An object by itself: its model, how that is turned over, scaled and moved, how much brighter
    /// it is in the shade, and its animation.
    pub fn object(&self, id: u32) -> Result<(Model, Mat, i8, Option<u32>)> {
        let t = self.thing(self.real(Kind::Object, id)).context("this one has no model")?;
        let group = t.groups.iter().find(|g| g.0 == 10).or(t.groups.first()).context("this one has no model")?;
        let mut whole = Model::default();
        for m in &group.1 {
            whole.merge(self.c.model(*m)?);
        }
        whole.recolour(&t.recolour, &t.retexture);
        whole.scenery = true;
        let mirror = scaling([1.0, 1.0, if t.mirrored { -1.0 } else { 1.0 }]);
        Ok((whole, times(&shift(t.by), &times(&scaling(t.scale), &mirror)), t.ambient, t.animation))
    }
    /// What stands there with this form, able to do more than that.
    pub fn acting(&self, what: What, id: u32, form: &Arc<Form>, mat: Mat) -> Result<Acting> {
        let (model, mat, ambient) = match what {
            What::Person(_) => {
                let [wide, high] = size_of(&self.c.config(Kind::Npc, id)?);
                (self.c.config_model(Kind::Npc, id)?, times(&mat, &scaling([wide, high, wide])), 0)
            }
            _ => {
                let t = self.thing(id).context("this one has no model")?;
                // An object has a model for each of its shapes.
                let group = lock(&self.forms).iter().find(|((i, _), f)| *i == id && f.as_ref().is_some_and(|f| Arc::ptr_eq(f, form))).map(|f| f.0.1);
                let list = t.groups.iter().find(|g| Some(g.0) == group).context("this one has no model")?;
                let mut whole = Model::default();
                for m in &list.1 {
                    whole.merge(self.c.model(*m)?);
                }
                whole.recolour(&t.recolour, &t.retexture);
                whole.scenery = true;
                (whole, mat, t.ambient)
            }
        };
        Ok(Acting { figure: self.figure(&model, ambient).context("there is nothing to see of this one")?, mat, model })
    }
    /// The empty stage of a scene as the square 0, 0: a flat floor of 64 x 64 tiles at height 0. Its air
    /// is that of the stage as well. Only reads the ground, but do not wait for it in the window.
    pub fn stage(&self, s: &crate::kit::Stage) -> Block {
        let colour = s.colour.map(|c| c as f32 / 255.0);
        // From high on the left, behind the usual place of the camera in the south.
        let air = Air { sun: [1.0; 3], around: [0.16, 0.17, 0.2], way: [0.42, -0.78, 0.46], fog: colour, thick: 0.0, sky: None };
        let mut b = Block { at: (0, 0), meshes: vec![], spots: vec![], named: vec![], people: vec![], air, forms: vec![], skins: vec![] };
        if s.bare {
            return b;
        }
        // The ground as the map uses it most.
        let ground = s.ground.map(|g| g as i32).filter(|g| self.surface(*g).is_some_and(|s| s.texture.is_some()));
        let mut uses: BTreeMap<([u8; 3], u32), usize> = BTreeMap::new();
        for l in self.under.values().chain(self.over.values()).filter(|l| Some(l.material) == ground) {
            *uses.entry((l.colour.filter(|c| *c != HOLE).unwrap_or([1.0; 3]).map(|v| (v * 255.0) as u8), l.size as u32)).or_default() += 1;
        }
        let (col, size) = match ground {
            Some(_) => uses.into_iter().max_by_key(|(k, n)| (*n, *k)).map_or(([255; 3], TILE as u32), |u| u.0),
            None => (s.colour, TILE as u32),
        };
        let mut heap = Heap::default();
        for x in 0..=SIDE {
            for z in 0..=SIDE {
                // Its edge fades away.
                let edge = x.min(z).min(SIDE - x).min(SIDE - z).min(5) as f32 / 5.0;
                let much = edge * edge * (3.0 - 2.0 * edge);
                let p = [x as f32 * TILE, 0.0, z as f32 * TILE];
                heap.corners.push(Corner { pos: p, normal: [0, 127, 0, 127], uv: [p[0] / size as f32, p[2] / size as f32], colour: [col[0], col[1], col[2], (much * 255.0) as u8] });
            }
        }
        let list = heap.by.entry((How::Floor, ground.unwrap_or(-1))).or_default();
        for x in 0..SIDE as u32 {
            for z in 0..SIDE as u32 {
                let i = x * (SIDE as u32 + 1) + z;
                let n = i + SIDE as u32 + 1;
                list.extend([i, n, i + 1, n, n + 1, i + 1]);
            }
        }
        b.meshes.push(heap.done());
        b.gather(self)
    }

    /// Everything of a square. Takes a moment, longer the first time.
    pub fn block(&self, at: (u8, u8)) -> Result<Block> {
        self.workers.install(|| self.build(at))
    }
    fn build(&self, at: (u8, u8)) -> Result<Block> {
        let g = self.ground(at).ok_or_else(|| anyhow!("there is nothing here"))?;
        let n = SIDE / PIECE;
        let base = [at.0 as f32 * 64.0 * TILE, at.1 as f32 * 64.0 * TILE];
        let mut heaps: Vec<Heap> = (0..n * n).into_par_iter().map(|i| self.land(&g, base, i / n * PIECE, i % n * PIECE)).collect();
        let all = self.c.entries_once(idx::MAPS, at.0 as u32 | (at.1 as u32) << 7)?;
        let list = all.iter().find(|e| e.0 == 0).map(|e| placed(&e.1)).transpose()?.unwrap_or_default();
        // One of the largest parts of the work, and every kind only once.
        let kinds: std::collections::BTreeSet<u32> = list.iter().map(|l| l.0.id).collect();
        kinds.into_par_iter().for_each(|id| drop(self.thing(id)));
        let made: Vec<_> = list.par_iter().flat_map_iter(|(l, nudge)| self.put(at, l, nudge.as_ref()).into_iter().map(|p| (*l, p))).collect();
        // Small plants on their own, and what belongs to quests, one after the other for each piece.
        heaps.extend((0..n * n * 2).map(|_| Heap::default()));
        let mut spots = vec![];
        let mut named = vec![];
        let mut baked: Vec<Vec<(Spot, Follow, f32, usize)>> = heaps.iter().map(|_| vec![]).collect();
        for (l, (spot, follow, high)) in made {
            if follow == Follow::No {
                spots.push(spot);
            } else {
                let k = (l.x as usize / PIECE) * n + l.y as usize / PIECE + if spot.quest { n * n * 2 } else if spot.radius < 800.0 { n * n } else { 0 };
                named.push(Named { id: l.id, centre: spot.centre, radius: spot.radius, quest: spot.quest });
                baked[k].push((spot, follow, high, l.level as usize));
            }
        }
        let near = self.near_to(at);
        let meshes = heaps.into_par_iter().zip(baked).enumerate().map(|(i, (mut h, list))| {
            for (spot, follow, high, level) in list {
                self.bake(&near, &mut h, &spot, follow, high, level);
            }
            Mesh { small: i / (n * n) == 1, quest: i / (n * n) == 2, ..h.done() }
        }).filter(|m| !m.index.is_empty()).collect();
        let people = self.folk.get(&at).into_par_iter().flatten().filter_map(|(id, p)| self.person(*id, *p)).collect();
        Ok(Block { at, meshes, spots, named, people, air: g.air, forms: vec![], skins: vec![] }.gather(self))
    }
    /// Where the models of an object stand, and how high the ground is there.
    fn put(&self, at: (u8, u8), l: &Loc, nudge: Option<&Nudge>) -> Vec<(Spot, Follow, f32)> {
        let Some(t) = self.thing(l.id) else { return vec![] };
        let (tx, ty) = (at.0 as i32 * 64 + l.x as i32, at.1 as i32 * 64 + l.y as i32);
        // Walls as well: some pieces are three tiles long.
        let [w, h] = if l.turn & 1 != 0 { [t.size[1], t.size[0]] } else { t.size };
        let mid = [(tx as f32 + w as f32 / 2.0) * TILE, (ty as f32 + h as f32 / 2.0) * TILE];
        let high = {
            let (x0, x1) = (tx + (w as i32 >> 1), tx + (w as i32 + 1 >> 1));
            let (y0, y1) = (ty + (h as i32 >> 1), ty + (h as i32 + 1 >> 1));
            [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].iter().map(|(x, y)| self.corner(l.level as usize, *x, *y)).sum::<f32>() / 4.0
        };
        // The model of which shape, how it is turned in eighths, and whether as in a mirror.
        let r = l.turn;
        let list: Vec<(u8, u8, bool, [f32; 2])> = match l.shape {
            2 => vec![(2, r * 2, true, [0.0; 2]), (2, (r + 1 & 3) * 2, false, [0.0; 2])],
            10 => vec![(10, r * 2, false, [0.0; 2])],
            11 => vec![(10, r * 2 + 1, false, [0.0; 2])],
            4 => vec![(4, r * 2, false, [0.0; 2])],
            5 => {
                let way = [[1.0, 0.0], [0.0, -1.0], [-1.0, 0.0], [0.0, 1.0]][r as usize];
                vec![(4, r * 2, false, way.map(|v| v * self.wall(at, l)))]
            }
            6..=8 => {
                let away = |r: u8| [[1.0, -1.0], [-1.0, -1.0], [-1.0, 1.0], [1.0, 1.0]][r as usize & 3].map(|v| v * (self.wall(at, l) / 2.0));
                let one = (4, r * 2 + 1, false, away(r));
                let two = (4, ((r + 2) & 3) * 2 + 1, false, [0.0; 2]);
                match l.shape { 6 => vec![one], 7 => vec![two], _ => vec![one, two] }
            }
            s => vec![(s, r * 2, false, [0.0; 2])],
        };
        // Nothing is above the highest floor.
        let follow = if l.level > 2 && matches!(t.follow, Follow::Between(_) | Follow::Below) { Follow::No } else { t.follow };
        list.into_iter().filter_map(|(group, turn, other, off)| {
            let form = self.form(l.id, &t, group)?;
            let mut m = if t.mirrored != other { scaling([1.0, 1.0, -1.0]) } else { shift([0.0; 3]) };
            if group == 4 && turn & 1 != 0 {
                m = times(&shift([180.0, 0.0, -180.0]), &times(&eighths(1), &m));
                m = times(&eighths(turn - 1), &m);
            } else {
                m = times(&eighths(turn), &m);
            }
            m = times(&shift(t.by), &times(&scaling(t.scale), &m));
            // Down is positive there as well.
            if let Some(n) = nudge {
                m = times(&shift([n.by[0], -n.by[1], n.by[2]]), &times(&turned([-n.turn[0], n.turn[1], -n.turn[2], n.turn[3]]), &times(&scaling(n.scale), &m)));
            }
            m = times(&shift([mid[0] + off[0], high, mid[1] + off[1]]), &m);
            let grow = (0..3).map(|j| (0..3).map(|i| m[i][j] * m[i][j]).sum::<f32>()).fold(0.0, f32::max).sqrt();
            Some((Spot { centre: point(&m, form.centre), radius: form.radius * grow, form, mat: m, id: l.id, quest: t.quest }, follow, high))
        }).collect()
    }
    /// Someone as they stand around.
    fn person(&self, id: u32, (x, y, level): Place) -> Option<Spot> {
        // Who changes is somebody with a number of their own at each time.
        let (id, quest) = self.stages.look(Kind::Npc, id, &self.c.config(Kind::Npc, id).ok()?)?;
        let known = lock(&self.bodies).get(&id).cloned();
        let form = known.unwrap_or_else(|| {
            let f = self.body(id).map(Arc::new);
            lock(&self.bodies).entry(id).or_insert(f).clone()
        })?;
        let m = self.c.config(Kind::Npc, id).ok()?;
        let n = num(&m, "size").unwrap_or(1).clamp(1, 16) as f32;
        let (px, pz) = ((x as f32 + n / 2.0) * TILE, (y as f32 + n / 2.0) * TILE);
        // Not all of them face the same way.
        let turn = (id.wrapping_mul(7) ^ x.wrapping_mul(13) ^ y.wrapping_mul(31)) % 8;
        let mat = times(&shift([px, self.stand(level, px, pz), pz]), &eighths(turn as u8));
        Some(Spot { centre: point(&mat, form.centre), radius: form.radius, form, mat, id, quest })
    }
    fn body(&self, id: u32) -> Option<Form> {
        let mut model = self.c.config_model(Kind::Npc, id).ok()?;
        let own = self.c.own_animations(Kind::Npc, id);
        let idle = own.iter().find(|a| a.0 == "Stand").or(own.first()).and_then(|a| self.c.animation(a.1).ok()).filter(|a| a.fits(&model));
        let [wide, high] = size_of(&self.c.config(Kind::Npc, id).ok()?);
        let mut moves = None;
        if let Some(a) = idle {
            let still = model.clone();
            pose(&mut model, &a);
            moves = Moving::new(&still, a, [wide, high, wide]);
        }
        for v in &mut model.verts {
            v.pos = [v.pos[0] * wide, v.pos[1] * high, v.pos[2] * wide];
        }
        let mut form = self.mesh(&model)?;
        form.mesh.alive = true;
        if let Some((m, skin)) = moves {
            (form.moves, form.mesh.skin) = (Some(m), skin);
        }
        Some(form)
    }
    /// The nearest tile with ground on this floor.
    pub fn near(&self, (x, y, level): Place) -> Option<Place> {
        let ground = |x: i32, y: i32, l: u8| self.cell(l as usize, x, y).is_some_and(|c| c.under > 0 || c.over > 0);
        for l in (0..=level).rev() {
            for r in 0..48i32 {
                for i in -r..=r {
                    for j in if i.abs() == r { (-r..=r).step_by(1) } else { (-r..=r).step_by((2 * r).max(1) as usize) } {
                        let (a, b) = (x as i32 + i, y as i32 + j);
                        if ground(a, b, l) {
                            return Some((a as u32, b as u32, l));
                        }
                    }
                }
            }
        }
        None
    }
    /// The highest floor that is not above these feet.
    pub fn floor_of(&self, [x, y, z]: [f32; 3]) -> u8 {
        let (tx, tz) = ((x / TILE).floor() as i32, (z / TILE).floor() as i32);
        let has = |l: u8| self.cell(l as usize, tx, tz).is_some_and(|c| c.under > 0 || c.over > 0);
        (1..4).rev().find(|l| has(*l) && self.stand(*l, x, z) <= y + 150.0).unwrap_or(0)
    }
    /// Forgets the forms nobody shows any more.
    pub fn tidy(&self) {
        let kept = |f: &Option<Arc<Form>>| f.as_ref().is_none_or(|f| Arc::strong_count(f) > 1);
        lock(&self.forms).retain(|_, f| kept(f));
        lock(&self.bodies).retain(|_, f| kept(f));
        lock(&self.surfaces).retain(|_, s| s.as_ref().is_none_or(|s| Arc::strong_count(s) > 1));
        lock(&self.dust).retain(|_, s| s.as_ref().is_none_or(|s| Arc::strong_count(s) > 1));
        lock(&self.models).clear();
        give_back();
    }
    /// How far things on the wall of a tile stand out: as thick as that wall is.
    fn wall(&self, _: (u8, u8), l: &Loc) -> f32 {
        self.thing(l.id).map_or(64.0, |t| t.wall)
    }
    /// Lays a thing on the slope it stands on.
    fn bake(&self, near: &Near, heap: &mut Heap, s: &Spot, follow: Follow, base: f32, level: usize) {
        let first = heap.corners.len() as u32;
        let (mid, m) = ([s.mat[0][3], s.mat[2][3]], &s.mat);
        let above = matches!(follow, Follow::Between(_) | Follow::Below);
        let top = s.form.mesh.high[1] * m[1][1].abs().max(0.01);
        // How steep it is from one side of the thing to the other.
        let half = (s.radius * 0.6).min(TILE * 1.5);
        let at = |x: f32, z: f32| near.height(level, mid[0] + x, mid[1] + z);
        let lean = [(at(half, 0.0) - at(-half, 0.0)) / (2.0 * half), (at(0.0, half) - at(0.0, -half)) / (2.0 * half)];
        let mut last = ([i32::MIN; 2], 0.0, 0.0);
        for c in &s.form.mesh.corners {
            let mut p = point(m, c.pos);
            // Many corners share a place.
            let key = [p[0] as i32, p[2] as i32];
            if last.0 != key {
                last = (key, near.height(level, p[0], p[2]) - base, if above { near.height(level + 1, p[0], p[2]) - base } else { 0.0 });
            }
            p[1] += match follow {
                Follow::Up(part) => last.1 * (1.0 - (p[1] - m[1][3]) / (top * part).max(1.0)).clamp(0.0, 1.0),
                Follow::Between(more) => last.1 + (p[1] - m[1][3]) * ((last.2 - last.1 + more) / top.max(1.0) - 1.0),
                Follow::Below => last.2 - top,
                Follow::Lean => lean[0] * (p[0] - mid[0]) + lean[1] * (p[2] - mid[1]),
                _ => last.1,
            };
            let n = [c.normal[0] as f32, c.normal[1] as f32, c.normal[2] as f32];
            let n = std::array::from_fn(|i| (0..3).map(|k| m[i][k] * n[k]).sum::<f32>());
            let [x, y, z, _] = byte(n);
            heap.corners.push(Corner { pos: p, normal: [x, y, z, c.normal[3]], ..*c });
        }
        for p in s.form.mesh.patches.iter().filter(|p| self.is_grass(p.material)) {
            for i in &s.form.mesh.index[p.first as usize..][..p.count as usize] {
                let c = &mut heap.corners[(i + first) as usize];
                if let Some(col) = near.soil(level, c.pos[0], c.pos[2]).filter(|_| c.normal[3] <= 0) {
                    // Lit like the ground, or it would stand out again.
                    let n = c.normal.map(|v| v as f32 / 127.0);
                    c.normal = byte([n[0] * 0.35, n[1].abs() * 0.35 + 0.65, n[2] * 0.35]);
                    c.normal[3] = 64;
                    c.colour = [col[0], col[1], col[2], c.colour[3]];
                }
            }
        }
        for p in &s.form.mesh.patches {
            let list = &s.form.mesh.index[p.first as usize..][..p.count as usize];
            heap.by.entry((p.how, p.material)).or_default().extend(list.iter().map(|i| i + first));
        }
    }
    /// The ground of a piece of a square, on all floors.
    fn land(&self, g: &Ground, base: [f32; 2], x0: usize, y0: usize) -> Heap {
        let mut heap = Heap::default();
        for f in g.floors.iter().flatten() {
            let at = |x: usize, y: usize| &f[(x + 1) * WIDE + y + 1];
            let normal = |x: usize, y: usize| {
                let h = |x: usize, y: usize| { let c = &f[x.min(WIDE - 1) * WIDE + y.min(WIDE - 1)]; c.high - c.deep };
                byte([h(x, y + 1) - h(x + 2, y + 1), 2.0 * TILE, h(x + 1, y) - h(x + 1, y + 2)])
            };
            for x in x0..x0 + PIECE {
                for y in y0..y0 + PIECE {
                    let c = at(x, y);
                    let near = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(i, j)| at(x + i, y + j));
                    let light = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(i, j)| normal(x + i, y + j));
                    let place = |p: [f32; 2]| {
                        let h = near.map(|c| c.high - c.deep);
                        let high = if p[0] + p[1] < 1.0 { h[0] + (h[1] - h[0]) * p[0] + (h[2] - h[0]) * p[1] } else { h[3] + (h[2] - h[3]) * (1.0 - p[0]) + (h[1] - h[3]) * (1.0 - p[1]) };
                        [base[0] + (x as f32 + p[0]) * TILE, high, base[1] + (y as f32 + p[1]) * TILE]
                    };
                    let share = |p: [f32; 2]| [(1.0 - p[0]) * (1.0 - p[1]), p[0] * (1.0 - p[1]), (1.0 - p[0]) * p[1], p[0] * p[1]];
                    let slope = |p: [f32; 2]| {
                        let s = share(p);
                        std::array::from_fn(|k| if k == 3 { 127 } else { (0..4).map(|i| light[i][k] as f32 * s[i]).sum::<f32>() as i8 })
                    };
                    let over = if c.over > 0 { self.over.get(&(c.over as u32 - 1)).filter(|o| o.colour != Some(HOLE) || o.material >= 0) } else { None };
                    let hole = c.over > 0 && over.is_none();
                    // What the ground is at a corner: the soil, or a path without an edge.
                    let path = |n: &Cell| if n.over > 0 { self.over.get(&(n.over as u32 - 1)).filter(|o| o.soft && o.material >= 0 && !o.water) } else { None };
                    let kind = |n: &Cell| path(n).or_else(|| self.under.get(&(n.under as u32).checked_sub(1)?)).copied();
                    let same = |a: &Look, b: &Look| a.material == b.material && a.size == b.size;
                    let soft = path(c).is_some();
                    let ends = near.map(kind);
                    // The kinds of ground that meet here. The first covers all, the others fade in.
                    let mut kinds: Vec<Look> = vec![];
                    if c.under > 0 || soft {
                        for l in kind(c).into_iter().chain(ends.into_iter().flatten()) {
                            if !kinds.iter().any(|o| same(o, &l)) {
                                kinds.push(l);
                            }
                        }
                    }
                    let tint: Vec<[f32; 3]> = near.iter().map(|n| match path(n) {
                        Some(o) => o.colour.filter(|c| *c != HOLE).unwrap_or([1.0; 3]),
                        None => tone(if n.under > 0 { n.colour } else { c.colour }),
                    }).collect();
                    // Straight tiles without anything on them need two triangles only.
                    for (upper, t) in faces(if c.over > 0 && !soft { c.shape } else { 0 }) {
                        // On a shore that is where the ground itself goes on below the water.
                        let upper = upper && c.over > 0 && !soft && !(hole && c.water.is_some());
                        if upper {
                            if hole {
                                continue;
                            }
                            let Some(o) = over else { continue };
                            let col = if o.water { o.depths() } else { o.colour.filter(|c| *c != HOLE).unwrap_or([1.0; 3]) }.map(|v| (v * 255.0) as u8);
                            let first = heap.corners.len() as u32;
                            heap.corners.extend(t.map(|p| {
                                let q = place(p);
                                Corner { pos: q, normal: slope(p), uv: [q[0] / o.size, q[2] / o.size].map(|v| v.rem_euclid(4096.0)), colour: [col[0], col[1], col[2], 255] }
                            }));
                            let how = if o.water { How::Water } else { How::Solid };
                            heap.by.entry((how, o.material)).or_default().extend([first, first + 1, first + 2]);
                            continue;
                        }
                        for (n, l) in kinds.iter().enumerate() {
                            let first = heap.corners.len() as u32;
                            heap.corners.extend(t.map(|p| {
                                let (q, s) = (place(p), share(p));
                                let col: [f32; 3] = std::array::from_fn(|c| (0..4).map(|i| tint[i][c] * s[i]).sum());
                                let much = if n == 0 { 1.0 } else { (0..4).map(|i| if ends[i].is_some_and(|x| same(&x, l)) { s[i] } else { 0.0 }).sum() };
                                Corner { pos: q, normal: slope(p), uv: [q[0] / l.size, q[2] / l.size].map(|v| v.rem_euclid(4096.0)), colour: [(col[0] * 255.0) as u8, (col[1] * 255.0) as u8, (col[2] * 255.0) as u8, (much * 255.0) as u8] }
                            }));
                            heap.by.entry((if n == 0 { How::Solid } else { How::Fading }, l.material)).or_default().extend([first, first + 1, first + 2]);
                        }
                    }
                    if let Some(kind) = c.water.filter(|_| near.iter().any(|n| n.deep > 0.0)) {
                        let o = self.over.get(&(kind as u32).saturating_sub(1)).copied().unwrap_or(Look { material: -1, colour: None, size: TILE, soft: false, water: true, deep: None });
                        let col = o.depths().map(|v| (v * 255.0) as u8);
                        let first = heap.corners.len() as u32;
                        heap.corners.extend([(0, 0), (1, 0), (0, 1), (1, 1)].map(|(i, j)| {
                            let n = near[i + 2 * j];
                            let q = [base[0] + (x + i) as f32 * TILE, n.high - SINK, base[1] + (y + j) as f32 * TILE];
                            // Shallow water is clear.
                            Corner { pos: q, normal: [0, 127, 0, 0], uv: [q[0] / o.size, q[2] / o.size].map(|v| v.rem_euclid(4096.0)), colour: [col[0], col[1], col[2], ((n.deep / DEEP).clamp(0.0, 1.0).sqrt() * 255.0) as u8] }
                        }));
                        heap.by.entry((How::Water, o.material)).or_default().extend([0, 1, 2, 1, 3, 2].map(|i| first + i));
                    }
                }
            }
        }
        heap
    }
    fn is_grass(&self, material: i32) -> bool {
        if let Some(g) = lock(&self.grass).get(&material) {
            return *g;
        }
        let g = material >= 0 && self.surface(material).is_some_and(|s| !s.material.old && s.material.tint < 0.5 && s.material.alpha == 1) && self.c.internal("material", material as u32).is_some_and(|n| n.to_uppercase().contains("GRASS"));
        lock(&self.grass).insert(material, g);
        g
    }
    /// Whether a kind of ground, as tiles name it, is water.
    pub(crate) fn wet(&self, over: u16) -> bool {
        over > 0 && self.over.get(&(over as u32 - 1)).is_some_and(|o| o.water)
    }
}
fn pose(m: &mut Model, a: &Animation) {
    let all = a.pose(m, &Rest::new(m), 0.0);
    for (v, p) in m.verts.iter_mut().zip(all) {
        (v.pos, v.normal) = p;
    }
}
/// What a line from the eye meets first.
#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub far: f32,
    /// Square to the surface.
    pub normal: [f32; 3],
    pub what: What,
    /// Middle and size of the whole thing.
    pub centre: [f32; 3],
    pub radius: f32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    Ground,
    Object(u32),
    Person(u32),
}
/// `firm`: only what one can stand on.
pub fn hit<'a>(blocks: impl Iterator<Item = &'a Arc<Block>>, eye: [f32; 3], way: [f32; 3], most: f32, show: Show, firm: bool) -> Option<Hit> {
    let mut best: Option<Hit> = None;
    let far = |b: &Option<Hit>| b.map_or(most, |h| h.far);
    for b in blocks {
        for m in b.meshes(show) {
            // Between the walls of its box.
            let (mut a, mut z) = (0.0f32, far(&best));
            for i in 0..3 {
                let d = if way[i].abs() < 1e-7 { 1e-7 } else { way[i] };
                let (p, q) = ((m.low[i] - eye[i]) / d, (m.high[i] - eye[i]) / d);
                (a, z) = (a.max(p.min(q)), z.min(p.max(q)));
            }
            if a > z {
                continue;
            }
            if let Some((t, n, ground)) = meet(m, eye, way, far(&best), firm) {
                let p: [f32; 3] = std::array::from_fn(|i| eye[i] + way[i] * t);
                let off = |n: &Named| (0..3).map(|i| (n.centre[i] - p[i]).powi(2)).sum::<f32>().sqrt() / n.radius.max(1.0);
                let of = b.named(show).filter(|_| !ground).min_by(|a, b| off(a).total_cmp(&off(b)));
                let (what, centre, radius) = of.map_or((What::Ground, p, 0.0), |n| (What::Object(n.id), n.centre, n.radius));
                best = Some(Hit { far: t, normal: n, what, centre, radius });
            }
        }
        for s in b.spots(Show { people: show.people && !firm, ..show }) {
            let person = s.form.mesh.alive;
            // Nobody climbs on flowers and mugs.
            if firm && s.radius < 900.0 {
                continue;
            }
            let v: [f32; 3] = std::array::from_fn(|i| s.centre[i] - eye[i]);
            let t = (0..3).map(|i| v[i] * way[i]).sum::<f32>();
            if (0..3).map(|i| v[i] * v[i]).sum::<f32>() - t * t > s.radius * s.radius || t + s.radius < 0.0 || t - s.radius > far(&best) {
                continue;
            }
            let Some(back) = undo(&s.mat) else { continue };
            let to = |d: [f32; 3]| std::array::from_fn(|i| (0..3).map(|k| back[i][k] * d[k]).sum::<f32>());
            if let Some((t, n, _)) = meet(&s.form.mesh, point(&back, eye), to(way), far(&best), false) {
                let n: [f32; 3] = std::array::from_fn(|i| (0..3).map(|k| back[k][i] * n[k]).sum::<f32>());
                let l = n.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-9);
                best = Some(Hit { far: t, normal: n.map(|v| v / l), what: if person { What::Person(s.id) } else { What::Object(s.id) }, centre: s.centre, radius: s.radius });
            }
        }
    }
    best
}
pub(crate) fn undo(m: &Mat) -> Option<Mat> {
    let c = |a: usize, b: usize, i: usize, j: usize| m[a][i] * m[b][j] - m[a][j] * m[b][i];
    let det = m[0][0] * c(1, 2, 1, 2) - m[0][1] * c(1, 2, 0, 2) + m[0][2] * c(1, 2, 0, 1);
    if det.abs() < 1e-9 {
        return None;
    }
    let r = [[c(1, 2, 1, 2), -c(0, 2, 1, 2), c(0, 1, 1, 2)], [-c(1, 2, 0, 2), c(0, 2, 0, 2), -c(0, 1, 0, 2)], [c(1, 2, 0, 1), -c(0, 2, 0, 1), c(0, 1, 0, 1)]].map(|r| r.map(|v| v / det));
    Some(std::array::from_fn(|i| [r[i][0], r[i][1], r[i][2], -(0..3).map(|k| r[i][k] * m[k][3]).sum::<f32>()]))
}
/// Distance, direction of the surface, and whether it is ground.
fn meet(m: &Mesh, eye: [f32; 3], way: [f32; 3], most: f32, ground: bool) -> Option<(f32, [f32; 3], bool)> {
    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let mut best = None;
    let mut near = most;
    for p in m.patches.iter().filter(|p| p.how != How::Fading) {
        for t in m.index[p.first as usize..][..p.count as usize].as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| m.corners[i as usize]);
            let soil = a.normal[3] == 127 || p.how == How::Water;
            if ground && !soil {
                continue;
            }
            let (u, v) = (std::array::from_fn(|i| b.pos[i] - a.pos[i]), std::array::from_fn(|i| c.pos[i] - a.pos[i]));
            let h = cross(way, v);
            let d = dot(u, h);
            if d.abs() < 1e-9 {
                continue;
            }
            let s: [f32; 3] = std::array::from_fn(|i| eye[i] - a.pos[i]);
            let x = dot(s, h) / d;
            let q = cross(s, u);
            let y = dot(way, q) / d;
            let far = dot(v, q) / d;
            if x >= 0.0 && y >= 0.0 && x + y <= 1.0 && far > 0.0 && far < near {
                near = far;
                let n = cross(u, v);
                let l = dot(n, n).sqrt().max(1e-9) * if dot(n, way) > 0.0 { -1.0 } else { 1.0 };
                best = Some((far, n.map(|v| v / l), soil));
            }
        }
    }
    best
}
/// Where the tiles end in the older form of the ground.
fn end(d: &[u8]) -> Option<usize> {
    let mut p = 5;
    let step = |p: &mut usize| -> Option<()> {
        *p += if *d.get(*p)? & 0x80 != 0 { 2 } else { 1 };
        Some(())
    };
    for _ in 0..4 * SIDE * SIDE {
        let f = *d.get(p)?;
        p += 1;
        if f & 1 != 0 {
            p += 1;
            step(&mut p)?;
        }
        p += (f >> 1 & 1) as usize;
        if f & 4 != 0 {
            step(&mut p)?;
        }
        p += (f >> 2 & 2) as usize;
    }
    (p <= d.len()).then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths_without_an_edge() {
        // Loose slabs, and planks.
        assert!(look(&[1, 54, 49, 43, 12, 3, 29, 151, 9, 2, 0, 10, 11, 81, 7, 61, 43, 11, 0], true).unwrap().soft);
        assert!(!look(&[3, 20, 86, 1, 102, 70, 46, 11, 126, 0], true).unwrap().soft);
    }
    #[test]
    fn shapes_fill_the_tile() {
        for shape in 0..48u8 {
            let area = |t: &[[f32; 2]; 3]| ((t[1][0] - t[0][0]) * (t[2][1] - t[0][1]) - (t[2][0] - t[0][0]) * (t[1][1] - t[0][1])).abs() / 2.0;
            let all: Vec<_> = faces(shape).collect();
            assert!((all.iter().map(|f| area(&f.1)).sum::<f32>() - 1.0).abs() < 1e-4, "{shape}");
            // The same parts as on the map from above, which are sixteenths.
            let inside = |t: &[[f32; 2]; 3], p: [f32; 2]| {
                let s = |a: [f32; 2], b: [f32; 2]| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
                let d = [s(t[0], t[1]), s(t[1], t[2]), s(t[2], t[0])];
                d.iter().all(|v| *v >= 0.0) || d.iter().all(|v| *v <= 0.0)
            };
            let mut wrong = 0;
            for x in 0..4 {
                for y in 0..4 {
                    let p = [(x as f32 + 0.52) / 4.0, 1.0 - (y as f32 + 0.49) / 4.0];
                    let up = all.iter().any(|f| f.0 && inside(&f.1, p));
                    wrong += (up != crate::map::covered(shape, x, y)) as u32;
                }
            }
            assert!(wrong <= 4, "{shape}: {wrong}");
        }
    }
    #[test]
    fn water_has_its_colour() {
        let of = |d: &[u8]| look(d, true).unwrap().depths();
        // The sea, a swamp with a colour for its depth, and a dark puddle.
        assert_eq!(of(&[1, 0x60, 0x76, 0x9a, 3, 8, 0x6d, 9, 1, 0, 11, 127, 0]), SEA);
        let [r, g, b] = of(&[1, 0x35, 0x78, 0x5e, 3, 8, 0x6b, 13, 0x17, 0x28, 0x1b, 14, 6, 11, 127, 0]);
        assert!(g > r && g > b && g < 0.4);
        assert_eq!(of(&[5, 1, 0x20, 0x28, 0x28, 3, 7, 0x23, 11, 0x41, 12, 0]), [32.0 / 255.0, 40.0 / 255.0, 40.0 / 255.0]);
    }
    #[test]
    fn colours_of_the_game() {
        assert_eq!(tone(127), [1.0; 3]);
        assert_eq!(tone(0), [0.0; 3]);
        let grey = tone(5170);
        assert!(grey[0] > grey[2] && grey[0] - grey[2] < 0.06, "{grey:?}");
        let green = tone(21 << 10 | 7 << 7 | 63);
        assert!(green[1] > 0.9 && green[0] < 0.1 && green[2] < 0.1, "{green:?}");
    }
    #[test]
    fn turns_to_the_east() {
        let p = point(&eighths(2), [0.0, 0.0, 1.0]);
        assert!((p[0] - 1.0).abs() < 1e-6 && p[2].abs() < 1e-6);
        let m = times(&shift([5.0, 0.0, 0.0]), &scaling([2.0; 3]));
        assert_eq!(point(&m, [1.0, 1.0, 1.0]), [7.0, 2.0, 2.0]);
    }
    #[test]
    fn finds_what_is_there() {
        let corner = |x: f32, z: f32| Corner { pos: [x, 0.0, z], normal: [0, 127, 0, 0], ..Default::default() };
        let mut heap = Heap { corners: vec![corner(-10.0, -10.0), corner(10.0, -10.0), corner(0.0, 10.0)], ..Default::default() };
        heap.by.insert((How::Solid, -1), vec![0, 1, 2]);
        let form = Arc::new(Form { mesh: heap.done(), centre: [0.0; 3], radius: 15.0, moves: None, reach: vec![], skins: vec![] });
        let mat = times(&shift([100.0, 50.0, 0.0]), &times(&eighths(2), &scaling([2.0, 1.0, 2.0])));
        let spot = Spot { form, mat, centre: [100.0, 50.0, 0.0], radius: 30.0, id: 7, quest: false };
        let show = Show { people: true, quest: false };
        let b = Arc::new(Block { at: (0, 0), meshes: vec![], spots: vec![spot], named: vec![], people: vec![], air: Air::default(), forms: vec![], skins: vec![] });
        let h = hit([&b].into_iter(), [100.0, 90.0, 0.0], [0.0, -1.0, 0.0], 1e6, show, false).unwrap();
        assert!((h.far - 40.0).abs() < 1e-3 && h.normal[1] > 0.99 && h.what == What::Object(7), "{h:?}");
        // The tip looks to the east now.
        assert!(hit([&b].into_iter(), [117.0, 90.0, 0.0], [0.0, -1.0, 0.0], 1e6, show, false).is_some());
        assert!(hit([&b].into_iter(), [83.0, 90.0, 17.0], [0.0, -1.0, 0.0], 1e6, show, false).is_some());
        assert!(hit([&b].into_iter(), [117.0, 90.0, 17.0], [0.0, -1.0, 0.0], 1e6, show, false).is_none());
        assert!(hit([&b].into_iter(), [100.0, 90.0, 0.0], [0.0, -1.0, 0.0], 30.0, show, false).is_none());
        // Too small to stand on.
        assert!(hit([&b].into_iter(), [100.0, 90.0, 0.0], [0.0, -1.0, 0.0], 1e6, show, true).is_none());
    }
    /// RSCT_CACHE=folder cargo test -- --ignored
    /// Pieces of a wall that are longer than a tile stand in the middle of their tiles. RSCT_CACHE=folder
    #[test]
    #[ignore]
    fn long_walls_leave_no_gaps() {
        let c = Cache::new(crate::source::open_dir(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").as_ref()).unwrap(), None);
        let w = World::new(Arc::new(c), 64).unwrap();
        let b = w.block((50, 53)).unwrap();
        // The staff shop of Varrock: three tiles from 3432 to 3434, on the edge between 3204 and 3205.
        let there = |x: f32, y: f32| b.spots.iter().any(|s| s.id == 135311 && (s.centre[0] / TILE - x).abs() < 0.3 && (s.centre[2] / TILE - y).abs() < 0.1);
        assert!(there(3205.0, 3433.5) && there(3201.0, 3433.5));
    }
    #[test]
    #[ignore]
    fn wisps_are_light() {
        let c = Cache::new(crate::source::open_dir(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").as_ref()).unwrap(), None);
        let w = World::new(Arc::new(c), 64).unwrap();
        // A bright wisp shines, and has nothing black inside.
        let f = w.mesh(&w.c.config_model(Kind::Npc, 18153).unwrap()).unwrap();
        assert!(f.mesh.patches.iter().any(|p| w.surface(p.material).is_some_and(|s| s.material.glow)));
        assert!(f.mesh.index.iter().all(|i| f.mesh.corners[*i as usize].colour[..3] != [0; 3]));
    }
    #[test]
    #[ignore]
    fn weeds_grow_in_their_patch() {
        let c = Cache::new(crate::source::open_dir(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").as_ref()).unwrap(), None);
        let w = World::new(Arc::new(c), 64).unwrap();
        // The herb patch at the farm of Ardougne: two by two tiles, though the weeds do not say so.
        assert_eq!(w.thing(8152).unwrap().size, [2, 2]);
        // And the black sheet below them, which can only be clicked, is left out.
        let f = w.form(8152, &w.thing(8152).unwrap(), 10).unwrap();
        assert!(!f.mesh.patches.is_empty() && f.mesh.patches.iter().all(|p| p.material >= 0));
    }
    #[test]
    #[ignore]
    fn all_squares() {
        let c = Arc::new(Cache::new(crate::source::open_dir(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").as_ref()).unwrap(), None));
        let list: Vec<u32> = c.table(idx::MAPS).unwrap().files.iter().filter(|f| f.1.entries.contains(&3)).map(|f| *f.0).collect();
        let w = World::new(c, 64).unwrap();
        let bad: Vec<String> = list.par_iter().filter_map(|k| w.read(((k & 127) as u8, (k >> 7) as u8)).err().map(|e| format!("{},{}: {e:#}", k & 127, k >> 7))).collect();
        println!("{} of {} squares cannot be read: {:?}", bad.len(), list.len(), &bad[..bad.len().min(12)]);
        for (at, name) in [((50, 50), "Lumbridge"), ((50, 53), "Varrock"), ((46, 52), "Falador")] {
            let t = crate::sys::Instant::now();
            let b = w.block(at).unwrap();
            let first = t.elapsed();
            let forms: std::collections::HashMap<_, _> = b.spots.iter().map(|s| (Arc::as_ptr(&s.form), s.form.mesh.index.len() / 3)).collect();
            println!("{name}: {first:?}, ground and slopes {} triangles, {} things of {} kinds, {} triangles once, {} in all, {} materials, {:?}", b.meshes.iter().map(|m| m.index.len() / 3).sum::<usize>(), b.spots.len(), forms.len(), forms.values().sum::<usize>(), b.spots.iter().map(|s| s.form.mesh.index.len() / 3).sum::<usize>(), lock(&w.surfaces).len(), b.air);
        }
        assert!(bad.is_empty());
    }
    /// Whoever plays an animation stands just where the usual one does.
    #[test]
    #[ignore]
    fn acting_in_place() {
        let c = Arc::new(Cache::new(crate::source::open_dir(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").as_ref()).unwrap(), None));
        let w = World::new(c.clone(), 64).unwrap();
        let (mut people, mut things, mut off) = (0, 0, vec![]);
        let mut known = std::collections::HashSet::new();
        for at in [(50, 53), (50, 50), (46, 52), (41, 51), (45, 53)] {
            let b = w.block(at).unwrap();
            for (s, person) in b.people.iter().map(|s| (s, true)).chain(b.spots.iter().map(|s| (s, false))) {
                let (kind, what) = if person { (Kind::Npc, What::Person(s.id)) } else { (Kind::Object, What::Object(s.id)) };
                if s.form.moves.is_none() || !known.insert((person, s.id)) {
                    continue;
                }
                let a = w.acting(what, s.id, &s.form, s.mat).unwrap();
                let own = c.own_animations(kind, s.id);
                let first = own.iter().find(|a| person && a.0 == "Stand").or(own.first()).unwrap().1;
                let m = c.animation(first).unwrap();
                let (form, bones) = a.figure.pose(&m, 0.0);
                let (centre, radius) = form.extent(&a.mat, bones.as_deref());
                let far = (0..3).map(|i| (centre[i] - s.centre[i]).powi(2)).sum::<f32>().sqrt();
                *(if person { &mut people } else { &mut things }) += 1;
                // The reach of moving bones is only an estimate.
                if far > s.radius * 0.5 + 40.0 || radius < s.radius * 0.6 || radius > s.radius * 2.5 {
                    off.push(format!("{what:?} {far} {radius} instead of {}", s.radius));
                }
            }
        }
        println!("{people} people and {things} things, {} elsewhere: {:?}", off.len(), &off[..off.len().min(20)]);
        assert!(people > 60 && things > 20 && off.len() * 20 < people + things);
    }
    /// The cliffs south of Al Kharid are closed on top, and no ground comes through.
    #[test]
    #[ignore]
    fn cliffs_are_closed() {
        let c = Arc::new(Cache::new(crate::source::open_dir(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").as_ref()).unwrap(), None));
        let b = World::new(c, 64).unwrap().block((51, 48)).unwrap();
        for (x, z) in (3291..3294).flat_map(|x| (3113..3133).map(move |z| (x, z))) {
            let eye = [(x as f32 + 0.45) * TILE, 9000.0, (z as f32 + 0.4) * TILE];
            let first = |ground: bool| b.meshes.iter().filter_map(|m| meet(m, eye, [0.0, -1.0, 0.0], 9000.0, ground)).map(|h| 9000.0 - h.0).fold(0.0, f32::max);
            let top = first(false);
            assert!((3300.0..4200.0).contains(&top) && top >= first(true), "{x}, {z}: {top}, ground {}", first(true));
        }
    }
}
