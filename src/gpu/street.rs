//! Draws the world as seen from the ground: see `world`.
use super::{Program, Target, Tex, cube_room, cube_side, upload};
use crate::backdrop::Sky;
use crate::image2d::Img;
use crate::kit::Light;
use crate::particles::{Face, Sprite};
use crate::raster::Surface;
use crate::world::{Air, Block, Corner, Form, How, Mat, Mesh, Show, Skin, Spot, TILE, World};
use anyhow::{Result, anyhow};
use eframe::glow::{self, Context, HasContext, PixelUnpackData};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use crate::sys::Instant;
use std::time::Duration;

/// Something with a place and a pose of its own: see `kit`.
#[derive(Clone)]
pub struct Actor {
    pub form: Arc<Form>,
    pub mat: Mat,
    /// One for each bone the skin of the form uses, and one last that does not move. Nothing: at rest.
    pub bones: Option<Arc<Vec<Mat>>>,
    /// Its own light, which turns with it. No shadows fall on it then.
    pub light: Option<Light>,
}
impl Actor {
    /// Middle and size of what is seen of it.
    pub fn extent(&self) -> ([f32; 3], f32) {
        self.form.extent(&self.mat, self.bones.as_ref().map(|b| &b[..]))
    }
}
/// An actor for one picture: where its bones begin, its middle and its size.
struct Guest<'a> {
    actor: &'a Actor,
    base: f32,
    centre: [f32; 3],
    radius: f32,
}

/// One picture of the world.
#[derive(Clone)]
pub struct Look {
    pub world: Arc<World>,
    pub blocks: Vec<Arc<Block>>,
    /// Not in sight yet: brought to the card while there is nothing else to do.
    pub ahead: Vec<Arc<Block>>,
    pub show: Show,
    /// Number and middle of the one that an actor stands in for.
    pub without: Option<(u32, [f32; 3])>,
    pub actors: Vec<Actor>,
    /// Particles, in the world.
    pub sprites: Vec<Sprite>,
    pub eye: [f32; 3],
    /// From north to east, and up.
    pub yaw: f32,
    pub pitch: f32,
    /// Half the height of the picture at distance one.
    pub wide: f32,
    pub air: Air,
    pub sky: Option<Arc<Sky>>,
    /// How far one can see.
    pub far: f32,
    pub size: [usize; 2],
    pub samples: i32,
    pub shadows: bool,
    /// What the shadows are drawn around, the eye unless that is high above.
    pub mid: [f32; 3],
    /// How far away things still have a shadow.
    pub shade: f32,
    /// People and things move.
    pub idle: bool,
    pub seconds: f32,
    /// The picture is wanted as an image as well.
    pub keep: bool,
}
impl Look {
    fn spots(&self) -> impl Iterator<Item = &Spot> {
        self.blocks.iter().flat_map(|b| b.spots(self.show)).filter(|s| self.without.is_none_or(|w| w != (s.id, s.centre)))
    }
    /// Ahead, to the right and up.
    pub fn axes(yaw: f32, pitch: f32) -> [[f32; 3]; 3] {
        let ((sy, cy), (sp, cp)) = (yaw.sin_cos(), pitch.sin_cos());
        [[sy * cp, sp, cy * cp], [cy, 0.0, -sy], [-sy * sp, cp, -cy * sp]]
    }
}

#[derive(Default)]
pub struct Street {
    broken: AtomicBool,
    /// Not everything is on the card yet.
    more: AtomicBool,
    /// Nor is all that may soon be seen.
    later: AtomicBool,
    /// Where the last whole picture was made. In a new place nothing is there yet, and speed counts.
    settled: Mutex<Option<[f32; 3]>>,
    state: Mutex<Option<State>>,
    pub picture: Mutex<Option<Img>>,
}
impl Street {
    pub fn works(&self) -> bool {
        !self.broken.load(Ordering::Relaxed)
    }
    /// Tries once more after something did not work, with all that is on the card already.
    pub fn again(&self) {
        self.broken.store(false, Ordering::Relaxed);
    }
    /// Milliseconds of the parts of the last picture, see `State`.
    #[cfg(test)]
    pub(crate) fn took(&self) -> [f32; 4] {
        self.state.lock().unwrap().as_ref().map_or([0.0; 4], |s| s.took)
    }
    /// Some things are not on the card yet: draw again.
    pub fn unfinished(&self) -> bool {
        self.more.load(Ordering::Relaxed)
    }
    /// Something is still being brought to the card for later: go on drawing.
    pub fn preparing(&self) -> bool {
        self.later.load(Ordering::Relaxed)
    }
    pub fn paint(&self, gl: &Context, l: &Look, place: [i32; 4]) {
        let mut known = self.settled.lock().unwrap_or_else(|e| e.into_inner());
        let new = known.is_none_or(|k| (0..3).any(|i| (k[i] - l.mid[i]).abs() > TILE * 64.0));
        let done = self.try_paint(gl, l, place, Duration::from_millis(if new { 6 } else { 4 }));
        if !new || !self.unfinished() {
            *known = Some(l.mid);
        }
        drop(known);
        if let Err(e) = done {
            crate::sys::complain(&format!("The graphics card cannot draw the world: {e}"));
            self.broken.store(true, Ordering::Relaxed);
        }
    }
    /// `patience` is how long it may go on bringing things to the card.
    pub fn try_paint(&self, gl: &Context, l: &Look, place: [i32; 4], patience: Duration) -> Result<()> {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            if s.is_none() {
                *s = Some(State::new(gl)?);
            }
            let s = s.as_mut().ok_or_else(|| anyhow!("not ready"))?;
            let into = super::bound(gl);
            let scissor = gl.is_enabled(glow::SCISSOR_TEST);
            gl.disable(glow::SCISSOR_TEST);
            let mut done = s.draw(gl, l, Instant::now() + patience);
            if let (Ok(more), true) = (&done, l.keep) {
                if !more {
                    *self.picture.lock().unwrap_or_else(|e| e.into_inner()) = Some(s.read(gl, l.size));
                }
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, into);
            gl.depth_mask(true);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::POLYGON_OFFSET_FILL);
            gl.disable(glow::SAMPLE_ALPHA_TO_COVERAGE);
            if scissor {
                gl.enable(glow::SCISSOR_TEST);
            }
            gl.viewport(place[0], place[1], place[2], place[3]);
            if let (Ok(more), Some(t)) = (&done, &s.target) {
                self.more.store(*more, Ordering::Relaxed);
                self.later.store(!s.due.is_empty() || !s.old_meshes.is_empty() || !s.old_textures.is_empty(), Ordering::Relaxed);
                gl.use_program(Some(s.show.id));
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, Some(t.texture));
                gl.uniform_1_i32(s.show.at("picture"), 0);
                gl.disable(glow::BLEND);
                gl.bind_vertex_array(Some(s.empty));
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
                gl.enable(glow::BLEND);
                let e = gl.get_error();
                if e != glow::NO_ERROR {
                    done = Err(anyhow!("OpenGL error {e:#x}"));
                }
            }
            gl.active_texture(glow::TEXTURE0);
            gl.bind_vertex_array(None);
            gl.use_program(None);
            done.map(drop)
        }
    }
}

/// A mesh on the card.
struct Held {
    vao: glow::VertexArray,
    buffers: Vec<glow::Buffer>,
}
/// Something for the card that is not needed yet.
enum Due {
    Own(Arc<Block>, usize),
    Form(Arc<Form>),
}
/// Milliseconds of each picture for that.
const SPARE: u64 = 2;
struct State {
    /// The card everything is on.
    home: usize,
    due: std::collections::VecDeque<Due>,
    model: Program,
    dark: Program,
    dots: Program,
    dot_vao: glow::VertexArray,
    dot_data: glow::Buffer,
    /// Pictures of particles, and when they were last seen.
    dust: HashMap<i32, (Option<(Arc<Surface>, Tex)>, Instant)>,
    /// How far away everything solid is, for the edges of particles.
    solid: Option<([i32; 2], glow::Framebuffer, Tex)>,
    /// Forms of actors, and when they were last seen: they may come back soon.
    guests: HashMap<*const Form, (Arc<Form>, Instant)>,
    sky: Program,
    show: Program,
    empty: glow::VertexArray,
    places: glow::Buffer,
    held: HashMap<*const Mesh, Held>,
    textures: HashMap<*const Surface, Tex>,
    /// No longer needed, and still on the card.
    old_meshes: Vec<Held>,
    old_textures: Vec<Tex>,
    white: Tex,
    /// Keep what the addresses above belong to.
    blocks: Vec<Arc<Block>>,
    surfaces: HashMap<i32, Option<Arc<Surface>>>,
    heaven: Option<(Arc<Sky>, Tex)>,
    /// The next one, and how many of its sides are there.
    dawn: Option<(Arc<Sky>, Tex, usize)>,
    target: Option<Target>,
    /// Fine ones close by, and coarse ones as far as wanted.
    shadows: [Option<Shadow>; 2],
    /// Where the bones of all that moves are, four numbers in each point.
    bones: Tex,
    max_samples: i32,
    smooth: f32,
    /// Milliseconds of the last picture: what went and came, bringing things to the card, shadows, the rest.
    took: [f32; 4],
}
unsafe impl Send for State {}
/// What a world that is gone has left on the card. Only the thread of the window can take it away.
enum Left {
    Mesh(Held),
    Texture(Tex),
    Frame(glow::Framebuffer),
    Pixels(glow::Renderbuffer),
    Program(glow::Program),
}
/// And which card it is on.
static LEFT: Mutex<Vec<(usize, Left)>> = Mutex::new(vec![]);
fn home(gl: &Context) -> usize {
    std::ptr::from_ref(gl) as usize
}
/// Whether there is something for `sweep`.
pub fn littered() -> bool {
    !LEFT.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}
/// Takes away what is left of worlds that are gone, for some milliseconds.
pub fn sweep(gl: &Context, patience: Duration) {
    let until = Instant::now() + patience;
    let here = home(gl);
    while Instant::now() < until {
        let some: Vec<Left> = {
            let mut all = LEFT.lock().unwrap_or_else(|e| e.into_inner());
            // Nobody can reach what another window has left.
            all.retain(|l| l.0 == here);
            let n = all.len().saturating_sub(16);
            all.split_off(n).into_iter().map(|l| l.1).collect()
        };
        if some.is_empty() {
            return;
        }
        for l in some {
            unsafe {
                match l {
                    Left::Mesh(h) => {
                        gl.delete_vertex_array(h.vao);
                        h.buffers.iter().for_each(|b| gl.delete_buffer(*b));
                    }
                    Left::Texture(t) => gl.delete_texture(t),
                    Left::Frame(f) => gl.delete_framebuffer(f),
                    Left::Pixels(p) => gl.delete_renderbuffer(p),
                    Left::Program(p) => gl.delete_program(p),
                }
            }
        }
    }
}
impl Drop for State {
    fn drop(&mut self) {
        let mut out: Vec<Left> = self.held.drain().map(|h| h.1).chain(self.old_meshes.drain(..)).map(Left::Mesh).collect();
        out.push(Left::Mesh(Held { vao: self.dot_vao, buffers: vec![self.dot_data, self.places] }));
        out.push(Left::Mesh(Held { vao: self.empty, buffers: vec![] }));
        out.extend([&self.model, &self.dark, &self.dots, &self.sky, &self.show].map(|p| Left::Program(p.id)));
        out.extend(self.textures.drain().map(|t| t.1).chain(self.old_textures.drain(..)).chain([self.white, self.bones]).map(Left::Texture));
        out.extend(self.dust.drain().filter_map(|d| d.1.0).map(|d| Left::Texture(d.1)));
        out.extend(self.heaven.take().map(|h| Left::Texture(h.1)));
        out.extend(self.dawn.take().map(|h| Left::Texture(h.1)));
        let shadows = self.shadows.iter_mut().filter_map(|s| s.take()).flat_map(|s| [Some((s.frame, s.texture)), s.still]).flatten();
        for (f, t) in shadows.chain(self.solid.take().map(|s| (s.1, s.2))) {
            out.extend([Left::Frame(f), Left::Texture(t)]);
        }
        if let Some(t) = self.target.take() {
            out.extend([t.many, t.one].map(Left::Frame));
            out.extend(t.buffers.map(Left::Pixels));
            out.push(Left::Texture(t.texture));
        }
        LEFT.lock().unwrap_or_else(|e| e.into_inner()).extend(out.into_iter().map(|l| (self.home, l)));
    }
}
struct Shadow {
    frame: glow::Framebuffer,
    texture: Tex,
    /// Where it was drawn, for how many things, and how far.
    at: Option<([i32; 3], usize, [bool; 3], [f32; 3], u32, Option<(u32, [f32; 3])>)>,
    rows: [[f32; 4]; 3],
    /// Only what stands still, when something moves.
    still: Option<(glow::Framebuffer, Tex)>,
    /// Whether that is so in the first picture, and whether the second one is up to date.
    pure: bool,
    fresh: bool,
}
/// Seconds until the card forgets what no actor and no particle shows any more.
const LATER: u64 = 20;
/// Pixels along a side of the picture of the shadows, and how far they reach.
fn dark() -> i32 {
    super::side().min(4096) as i32
}
/// Small plants are left out behind this.
const DETAIL: f32 = TILE * 80.0;
pub const REACH: f32 = TILE * 28.0;
/// Nobody sees farther away whether something moves.
const LIVELY: f32 = TILE * 45.0;
/// Bones in a row of their picture.
const ROW: usize = 340;
/// People of one kind do not all do the same at the same time.
const BEATS: u32 = 6;
fn beat(s: &Spot) -> u32 {
    if !s.form.mesh.alive {
        return 0;
    }
    ((s.mat[0][3] / TILE) as u32).wrapping_mul(7).wrapping_add((s.mat[2][3] / TILE) as u32 * 13) % BEATS
}
/// Where the bones of something begin.
type Lively = HashMap<(*const Form, u32), f32>;
/// An empty picture of depths.
unsafe fn depths(gl: &Context) -> Result<(glow::Framebuffer, Tex)> {
    unsafe {
        let (frame, texture) = (gl.create_framebuffer().map_err(|e| anyhow!(e))?, gl.create_texture().map_err(|e| anyhow!(e))?);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::DEPTH_COMPONENT24 as i32, dark(), dark(), 0, glow::DEPTH_COMPONENT, glow::UNSIGNED_INT, PixelUnpackData::Slice(None));
        for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE), (glow::TEXTURE_COMPARE_MODE, glow::COMPARE_REF_TO_TEXTURE), (glow::TEXTURE_COMPARE_FUNC, glow::LEQUAL)] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
        }
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(frame));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::TEXTURE_2D, Some(texture), 0);
        gl.draw_buffers(&[glow::NONE]);
        gl.read_buffer(glow::NONE);
        if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
            return Err(anyhow!("no picture for the shadows"));
        }
        Ok((frame, texture))
    }
}

/// All places of one form.
struct Many<'a> {
    form: &'a Arc<Form>,
    /// And where the bones of each of them begin, or -1.
    mats: Vec<(&'a Mat, f32)>,
    near: f32,
    light: Option<Light>,
    /// How far away each of them is, for actors.
    each: Vec<f32>,
}
/// Something to draw: how far away it is, where its places begin, and how many there are.
struct Draw<'a> {
    far: f32,
    mesh: &'a Mesh,
    first: Option<usize>,
    count: usize,
    light: Option<Light>,
    actor: bool,
}
fn base(lively: &Lively, s: &Spot) -> f32 {
    if s.form.moves.is_none() || lively.is_empty() { -1.0 } else { lively.get(&(Arc::as_ptr(&s.form), beat(s))).copied().unwrap_or(-1.0) }
}
fn gather<'a>(spots: impl Iterator<Item = &'a Spot>, lively: &Lively, seen: impl Fn(&Spot) -> Option<f32>) -> Vec<Many<'a>> {
    let mut at: HashMap<*const Form, usize> = HashMap::new();
    let mut out: Vec<Many> = vec![];
    for s in spots {
        let Some(d) = seen(s) else { continue };
        let i = *at.entry(Arc::as_ptr(&s.form)).or_insert_with(|| {
            out.push(Many { form: &s.form, mats: vec![], near: f32::MAX, light: None, each: vec![] });
            out.len() - 1
        });
        out[i].mats.push((&s.mat, base(lively, s)));
        out[i].near = out[i].near.min(d);
    }
    out
}
/// The same for actors. Those with the same form and light are drawn together.
fn invite<'a>(guests: &[Guest<'a>], seen: impl Fn(&Guest) -> Option<f32>) -> Vec<Many<'a>> {
    let mut at: HashMap<(*const Form, Option<[u32; 5]>), usize> = HashMap::new();
    let mut out: Vec<Many> = vec![];
    for g in guests {
        let Some(d) = seen(g) else { continue };
        let light = g.actor.light.map(|l| [l.ambient, l.sun, l.from[0], l.from[1], l.from[2]].map(f32::to_bits));
        let i = *at.entry((Arc::as_ptr(&g.actor.form), light)).or_insert_with(|| {
            out.push(Many { form: &g.actor.form, mats: vec![], near: f32::MAX, light: g.actor.light, each: vec![] });
            out.len() - 1
        });
        out[i].mats.push((&g.actor.mat, g.base));
        out[i].each.push(d);
        out[i].near = out[i].near.min(d);
    }
    out
}

/// Numbers for each particle.
const DOT: usize = 18;
/// Particles after each other that are drawn in the same way.
struct Run {
    /// Of the farthest one.
    far: f32,
    material: i32,
    glow: bool,
    first: usize,
    count: usize,
}
/// The particles of a picture, the farthest first. `wide` is the size of one picture of a material.
fn dots(l: &Look, wide: &(dyn Fn(i32) -> (f32, usize) + Sync)) -> (Vec<f32>, Vec<Run>) {
    let [ahead, right, up] = Look::axes(l.yaw, l.pitch);
    let lens = [l.size[1] as f32 / l.size[0] as f32 / l.wide, 1.0 / l.wide];
    let mut all: Vec<(f32, [f32; DOT], i32, bool)> = l.sprites.par_iter().filter_map(|s| {
        let d: [f32; 3] = std::array::from_fn(|i| s.pos[i] - l.eye[i]);
        let z = dot(d, ahead);
        let size = s.size[0].max(s.size[1]) * 0.75;
        if !(z > 40.0 && z < l.far * 1.2) || (dot(d, right).abs() - size) * lens[0] > z || (dot(d, up).abs() - size) * lens[1] > z {
            return None;
        }
        let mix = |a: [f32; 3], x: f32, b: [f32; 3], y: f32| -> [f32; 3] { std::array::from_fn(|i| a[i] * x + b[i] * y) };
        let (sin, cos) = s.angle.sin_cos();
        let (r, u) = (s.size[0] / 2.0, s.size[1] / 2.0);
        // Half its width and height in the world.
        let camera = || (mix(right, cos * r, up, -sin * r), mix(right, sin * u, up, cos * u));
        let (mut x, mut y) = match s.face {
            Face::Camera => camera(),
            Face::Along(way) => {
                let v = [dot(way, right), dot(way, up), dot(way, ahead)];
                let (len, flat) = (dot(v, v).sqrt(), v[0].hypot(v[1]));
                if flat < 1e-3 * len.max(1.0) {
                    camera()
                } else {
                    let (a, b, u) = (v[0] / flat, v[1] / flat, u * (flat / len).max(0.05));
                    (mix(right, b * r, up, -a * r), mix(right, a * u, up, b * u))
                }
            }
            Face::Flat([a, b]) => (mix(a, cos * r, b, sin * r), mix(a, -sin * u, b, cos * u)),
        };
        // Never thinner than a pixel, or it would flicker.
        let pixel = z * l.wide * 2.0 / l.size[1] as f32;
        let on = |v: [f32; 3]| dot(v, right).hypot(dot(v, up)) / pixel;
        for v in [&mut x, &mut y] {
            let l = on(*v);
            if l > 1e-4 && l < 0.6 {
                *v = v.map(|v| v * 0.6 / l);
            }
        }
        let (texture, levels) = wide(s.material);
        let across = on(x).max(on(y)).max(0.5) * 2.0;
        let level = ((texture * s.tile[2] / across).max(1.0).log2() as usize).min(levels.max(1) - 1);
        let mut n = [0.0; DOT];
        // What comes right before the eyes fades away.
        let c = [s.colour[0], s.colour[1], s.colour[2], s.colour[3] * ((z - 40.0) / 160.0).min(1.0)];
        for (n, v) in n.iter_mut().zip(s.pos.into_iter().chain(x).chain(y).chain(s.tile).chain(c).chain([level as f32])) {
            *n = v;
        }
        let far = if s.sort == s.pos { z } else { dot(std::array::from_fn(|i| s.sort[i] - l.eye[i]), ahead) };
        Some((far, n, s.material, s.glow))
    }).collect();
    all.par_sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut runs: Vec<Run> = vec![];
    for (i, d) in all.iter().enumerate() {
        match runs.last_mut() {
            Some(r) if r.material == d.2 && r.glow == d.3 => r.count += 1,
            _ => runs.push(Run { far: d.0, material: d.2, glow: d.3, first: i, count: 1 }),
        }
    }
    (all.iter().flat_map(|d| d.1).collect(), runs)
}

impl State {
    unsafe fn new(gl: &Context) -> Result<Self> {
        unsafe {
            let smooth = if gl.supported_extensions().iter().any(|e| e.ends_with("texture_filter_anisotropic")) { gl.get_parameter_f32(glow::MAX_TEXTURE_MAX_ANISOTROPY_EXT).clamp(1.0, 8.0) } else { 1.0 };
            let inputs = ["pos", "normal", "uv", "colour", "m0", "m1", "m2", "base", "rest", "rest_side", "bones", "share"];
            Ok(Self {
                home: home(gl),
                due: Default::default(),
                model: Program::new(gl, &[BEND, VERTEX].concat(), MODEL, &inputs, &["eye", "ahead", "right", "up", "lens", "range", "sun", "around", "way", "fog", "reach", "textured", "tinted", "see_through", "cutoff", "cover", "kind", "seconds", "tex", "dark", "s0", "s1", "s2", "shaded", "glow", "light", "f0", "f1", "f2", "wide", "darker", "skeletons", "own", "from", "portion"])?,
                dark: Program::new(gl, &[BEND, DARK_VERTEX].concat(), DARK_PIXEL, &inputs, &["s0", "s1", "s2", "tex", "cutoff", "skeletons"])?,
                dots: Program::new(gl, DOTS_VERTEX, DOTS, &["p", "x", "y", "tile", "tint", "level"], &["eye", "ahead", "right", "up", "lens", "range", "reach", "fog", "textured", "glow", "tex", "solid"])?,
                dot_vao: gl.create_vertex_array().map_err(|e| anyhow!(e))?,
                dot_data: gl.create_buffer().map_err(|e| anyhow!(e))?,
                dust: HashMap::new(),
                solid: None,
                guests: HashMap::new(),
                sky: Program::new(gl, super::LAST_VERTEX, SKY, &[], &["sky_tex", "has", "ahead", "right", "up", "lens", "fog"])?,
                show: Program::new(gl, super::LAST_VERTEX, SHOW, &[], &["picture"])?,
                empty: gl.create_vertex_array().map_err(|e| anyhow!(e))?,
                places: gl.create_buffer().map_err(|e| anyhow!(e))?,
                white: upload(gl, [(1, 1, vec![255u8; 4].into())].into_iter())?,
                held: HashMap::new(),
                textures: HashMap::new(),
                old_meshes: vec![],
                old_textures: vec![],
                blocks: vec![],
                surfaces: HashMap::new(),
                heaven: None,
                dawn: None,
                target: None,
                shadows: [None, None],
                bones: gl.create_texture().map_err(|e| anyhow!(e))?,
                max_samples: gl.get_parameter_i32(glow::MAX_SAMPLES).max(1),
                smooth,
                took: [0.0; 4],
            })
        }
    }
    /// Forgets what is no longer around.
    unsafe fn change(&mut self, gl: &Context, l: &Look) {
        let all = || l.blocks.iter().chain(&l.ahead);
        let mut same = self.blocks.len() == all().count() && self.blocks.iter().zip(all()).all(|(a, b)| Arc::ptr_eq(a, b));
        let now = Instant::now();
        for a in &l.actors {
            match self.guests.get_mut(&Arc::as_ptr(&a.form)) {
                Some(g) => g.1 = now,
                None => {
                    self.guests.insert(Arc::as_ptr(&a.form), (a.form.clone(), now));
                }
            }
        }
        let old = |t: &Instant| now.duration_since(*t) > Duration::from_secs(LATER);
        self.dust.retain(|_, d| {
            if let (true, Some((_, t))) = (old(&d.1), &d.0) {
                unsafe { gl.delete_texture(*t) };
            }
            !old(&d.1)
        });
        // Kept a little longer: what the addresses belong to must not go before its meshes do.
        let gone: Vec<Arc<Form>> = self.guests.values().filter(|g| old(&g.1)).map(|g| g.0.clone()).collect();
        if !gone.is_empty() {
            self.guests.retain(|_, g| !old(&g.1));
            same = false;
        }
        if same {
            return;
        }
        let forms = || all().flat_map(|b| &b.forms).chain(self.guests.values().map(|g| &g.0));
        let meshes: HashSet<*const Mesh> = all().flat_map(|b| &b.meshes).map(|m| m as *const Mesh).chain(forms().map(|f| &f.mesh as *const Mesh)).collect();
        // All of them have been made already, that would take too long here.
        let skins: HashMap<i32, &Option<Arc<Surface>>> = all().flat_map(|b| &b.skins).chain(self.guests.values().flat_map(|g| &g.0.skins)).map(|(m, s)| (*m, s)).collect();
        self.surfaces.retain(|m, _| skins.contains_key(m));
        for (m, s) in skins {
            self.surfaces.entry(m).or_insert_with(|| s.clone());
        }
        let keep: HashSet<*const Surface> = self.surfaces.values().flatten().map(Arc::as_ptr).collect();
        // Clearing away thousands of them at once would hold up the picture.
        let gone: Vec<*const Surface> = self.textures.keys().filter(|s| !keep.contains(*s)).copied().collect();
        self.old_textures.extend(gone.iter().filter_map(|s| self.textures.remove(s)));
        let gone: Vec<*const Mesh> = self.held.keys().filter(|m| !meshes.contains(*m)).copied().collect();
        self.old_meshes.extend(gone.iter().filter_map(|m| self.held.remove(m)));
        // The closest ones first.
        let away = |b: &Block| (0..2).map(|i| ([b.at.0, b.at.1][i] as f32 + 0.5 - l.mid[i * 2] / TILE / 64.0).powi(2)).sum::<f32>();
        let mut near: Vec<&Arc<Block>> = all().collect();
        near.sort_by(|a, b| away(a).total_cmp(&away(b)));
        let mut seen = HashSet::new();
        self.due.clear();
        for b in near {
            for (i, m) in b.meshes.iter().enumerate() {
                if !self.held.contains_key(&(m as *const Mesh)) {
                    self.due.push_back(Due::Own(b.clone(), i));
                }
            }
            for f in &b.forms {
                if !self.held.contains_key(&(&f.mesh as *const Mesh)) && seen.insert(Arc::as_ptr(f)) {
                    self.due.push_back(Due::Form(f.clone()));
                }
            }
        }
        let old = std::mem::replace(&mut self.blocks, all().cloned().collect());
        // Clearing away a whole square takes a while as well.
        if old.iter().any(|b| Arc::strong_count(b) == 1) {
            crate::sys::thread::spawn(move || drop(old));
        }
    }
    /// Takes some of what is no longer needed from the card.
    unsafe fn clear(&mut self, gl: &Context, until: Instant) {
        unsafe {
            while Instant::now() < until {
                for t in self.old_textures.pop().into_iter().chain(self.old_textures.pop()) {
                    gl.delete_texture(t);
                }
                for h in self.old_meshes.split_off(self.old_meshes.len().saturating_sub(16)) {
                    gl.delete_vertex_array(h.vao);
                    h.buffers.iter().for_each(|b| gl.delete_buffer(*b));
                }
                if self.old_textures.is_empty() && self.old_meshes.is_empty() {
                    break;
                }
            }
        }
    }
    /// Brings some of what may soon be seen to the card.
    unsafe fn provide(&mut self, gl: &Context, until: Instant) -> Result<()> {
        while let Some(d) = self.due.pop_front() {
            let m = match &d {
                Due::Own(b, i) => &b.meshes[*i],
                Due::Form(f) => &f.mesh,
            };
            if !unsafe { self.hold(gl, m, until)? } {
                self.due.push_front(d);
                break;
            }
        }
        Ok(())
    }
    /// Brings a mesh and its textures to the card, unless it is there or there is no time left.
    unsafe fn hold(&mut self, gl: &Context, m: &Mesh, until: Instant) -> Result<bool> {
        for p in &m.patches {
            let Some(Some(s)) = self.surfaces.get(&p.material) else { continue };
            if let (Some(map), false) = (&s.texture, self.textures.contains_key(&Arc::as_ptr(s))) {
                if Instant::now() > until {
                    return Ok(false);
                }
                unsafe {
                    gl.active_texture(glow::TEXTURE0);
                    let t = upload(gl, map.0.iter().map(|i| (i.w, i.h, (&i.px[..]).into())))?;
                    if self.smooth > 1.0 {
                        gl.tex_parameter_f32(glow::TEXTURE_2D, glow::TEXTURE_MAX_ANISOTROPY_EXT, self.smooth);
                    }
                    self.textures.insert(Arc::as_ptr(s), t);
                }
            }
        }
        if self.held.contains_key(&(m as *const Mesh)) {
            return Ok(true);
        }
        if Instant::now() > until {
            return Ok(false);
        }
        unsafe {
            let new = || gl.create_buffer().map_err(|e| anyhow!(e));
            let vao = gl.create_vertex_array().map_err(|e| anyhow!(e))?;
            let mut buffers = vec![new()?, new()?];
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffers[0]));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, std::slice::from_raw_parts(m.corners.as_ptr().cast(), size_of_val(&m.corners[..])), glow::STATIC_DRAW);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(buffers[1]));
            gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, std::slice::from_raw_parts(m.index.as_ptr().cast(), size_of_val(&m.index[..])), glow::STATIC_DRAW);
            let each = size_of::<Corner>() as i32;
            for (i, n, kind, norm, at) in [(0, 3, glow::FLOAT, false, 0), (1, 4, glow::BYTE, true, 12), (2, 2, glow::FLOAT, false, 16), (3, 4, glow::UNSIGNED_BYTE, true, 24)] {
                gl.enable_vertex_attrib_array(i);
                gl.vertex_attrib_pointer_f32(i, n, kind, norm, each, at);
            }
            if !m.skin.is_empty() {
                let b = new()?;
                buffers.push(b);
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(b));
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, std::slice::from_raw_parts(m.skin.as_ptr().cast(), size_of_val(&m.skin[..])), glow::STATIC_DRAW);
                for (i, n, kind, norm, at) in [(8, 3, glow::FLOAT, false, 0), (9, 4, glow::BYTE, true, 12), (10, 4, glow::UNSIGNED_SHORT, false, 16), (11, 4, glow::UNSIGNED_BYTE, true, 24)] {
                    gl.enable_vertex_attrib_array(i);
                    gl.vertex_attrib_pointer_f32(i, n, kind, norm, size_of::<Skin>() as i32, at);
                }
            }
            self.held.insert(m, Held { vao, buffers });
        }
        Ok(true)
    }
    /// Binds a mesh that stands once, or in the places from `first` on.
    unsafe fn take(&self, gl: &Context, m: &Mesh, first: Option<usize>) -> bool {
        let Some(h) = self.held.get(&(m as *const Mesh)) else { return false };
        unsafe {
            gl.bind_vertex_array(Some(h.vao));
            match first {
                Some(n) => {
                    gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.places));
                    gl.enable_vertex_attrib_array(7);
                    gl.vertex_attrib_pointer_f32(7, 1, glow::FLOAT, false, 52, (n * 52 + 48) as i32);
                    gl.vertex_attrib_divisor(7, 1);
                }
                None => {
                    gl.disable_vertex_attrib_array(7);
                    gl.vertex_attrib_1_f32(7, -1.0);
                }
            }
            for i in 0..3u32 {
                match first {
                    Some(n) => {
                        gl.enable_vertex_attrib_array(4 + i);
                        gl.vertex_attrib_pointer_f32(4 + i, 4, glow::FLOAT, false, 52, (n * 52 + i as usize * 16) as i32);
                        gl.vertex_attrib_divisor(4 + i, 1);
                    }
                    None => {
                        gl.disable_vertex_attrib_array(4 + i);
                        let one = |k: u32| if k == i { 1.0 } else { 0.0 };
                        gl.vertex_attrib_4_f32(4 + i, one(0), one(1), one(2), 0.0);
                    }
                }
            }
        }
        true
    }
    unsafe fn places(&self, gl: &Context, all: &[Many]) -> Vec<usize> {
        let mut firsts = vec![];
        let mut data: Vec<f32> = vec![];
        for m in all {
            firsts.push(data.len() / 13);
            for (m, base) in &m.mats {
                data.extend(m.as_flattened());
                data.push(*base);
            }
        }
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.places));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, super::bytes(&data), glow::STREAM_DRAW);
        }
        firsts
    }

    /// Brings the bones of everything close by to the card.
    unsafe fn enliven<'a>(&mut self, gl: &Context, l: &'a Look) -> (Lively, Vec<Guest<'a>>) {
        let step = TILE * 4.0;
        let mid = l.mid.map(|v| (v / step).round() * step);
        let mut seen = HashSet::new();
        let list: Vec<(&Arc<Form>, u32)> = l.spots().filter(|_| l.idle).filter(|s| s.form.moves.is_some()).filter(|s| {
            let d: [f32; 3] = std::array::from_fn(|i| s.centre[i] - mid[i]);
            dot(d, d) < (LIVELY + s.radius).powi(2)
        }).map(|s| (&s.form, beat(s))).filter(|(f, b)| seen.insert((Arc::as_ptr(f), *b))).collect();
        let bones: Vec<Vec<Mat>> = list.par_iter().map(|(f, b)| f.moves.as_ref().map_or(vec![], |m| m.bones(l.seconds, *b as f32 / BEATS as f32))).collect();
        let (mut at, mut data) = (Lively::new(), Vec::<f32>::new());
        // Actors that do just the same share their bones.
        let mut known: HashMap<*const Vec<Mat>, f32> = HashMap::new();
        let guests = l.actors.iter().map(|a| {
            let base = a.bones.as_ref().filter(|b| !a.form.mesh.skin.is_empty() && data.len() / 12 + b.len() <= ROW * 2000).map_or(-1.0, |b| *known.entry(Arc::as_ptr(b)).or_insert_with(|| {
                let first = data.len() / 12;
                data.extend(b.as_flattened().as_flattened());
                first as f32
            }));
            let (centre, radius) = a.extent();
            Guest { actor: a, base, centre, radius }
        }).collect();
        for ((f, b), all) in list.iter().zip(&bones) {
            let first = data.len() / 12;
            if first + all.len() > ROW * 2000 {
                break;
            }
            data.extend(all.as_flattened().as_flattened());
            at.insert((Arc::as_ptr(f), *b), first as f32);
        }
        if data.is_empty() {
            return (at, guests);
        }
        let rows = data.len().div_ceil(ROW * 12);
        data.resize(rows * ROW * 12, 0.0);
        unsafe {
            gl.active_texture(glow::TEXTURE3);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.bones));
            for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::NEAREST), (glow::TEXTURE_MAG_FILTER, glow::NEAREST), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
            }
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA32F as i32, ROW as i32 * 3, rows as i32, 0, glow::RGBA, glow::FLOAT, PixelUnpackData::Slice(Some(super::bytes(&data))));
        }
        (at, guests)
    }

    /// The world from the sun. What stands still is drawn again only after some steps.
    unsafe fn shade(&mut self, gl: &Context, l: &Look, until: Instant, wide: bool, lively: &Lively, guests: &[Guest]) -> Result<bool> {
        let (reach, step, least, deep) = if wide { (l.shade, TILE * 16.0, 250.0, l.shade * 1.3 + TILE * 30.0) } else { (REACH, TILE * 4.0, 40.0, TILE * 60.0) };
        let at = l.mid.map(|v| (v / step).round() as i32);
        let key = (at, l.blocks.len(), [l.show.people, l.show.quest, !lively.is_empty()], l.air.way, reach as u32, l.without);
        let known = self.shadows[wide as usize].as_ref().is_some_and(|s| s.at == Some(key));
        let pure = self.shadows[wide as usize].as_ref().is_some_and(|s| s.pure);
        if known && pure && lively.is_empty() && guests.is_empty() {
            return Ok(true);
        }
        let mid = at.map(|v| v as f32 * step);
        let ahead = l.air.way;
        let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        let unit = |a: [f32; 3]| {
            let l = dot(a, a).sqrt().max(1e-6);
            a.map(|v| v / l)
        };
        let right = unit(cross(if ahead[1].abs() > 0.95 { [0.0, 0.0, 1.0] } else { [0.0, 1.0, 0.0] }, ahead));
        let up = cross(ahead, right);
        let row = |a: [f32; 3], r: f32| [a[0] / r, a[1] / r, a[2] / r, -dot(a, mid) / r];
        let rows = [row(right, reach), row(up, reach), row(ahead, deep)];
        let close = |c: [f32; 3], r: f32| {
            let d = std::array::from_fn(|i| c[i] - mid[i]);
            dot(d, right).abs() < reach + r && dot(d, up).abs() < reach + r && dot(d, ahead).abs() < deep
        };
        let guests = invite(guests, |g| close(g.centre, g.radius).then_some(0.0));
        let moving = !lively.is_empty() || !guests.is_empty();
        let near = |s: &Spot| (close(s.centre, s.radius) && s.radius > least).then_some(0.0);
        unsafe {
            if self.shadows[wide as usize].is_none() {
                let (frame, texture) = depths(gl)?;
                self.shadows[wide as usize] = Some(Shadow { frame, texture, at: None, rows, still: None, pure: false, fresh: false });
            }
            let mut all = true;
            if !known {
                let many = gather(l.spots(), lively, |s| near(s).filter(|_| base(lively, s) < 0.0));
                let meshes: Vec<&Mesh> = l.blocks.iter().flat_map(|b| b.meshes(l.show)).filter(|m| !(wide && m.small)).filter(|m| close(std::array::from_fn(|i| (m.low[i] + m.high[i]) / 2.0), (0..3).map(|i| m.high[i] - m.low[i]).fold(0.0, f32::max))).collect();
                for m in meshes.iter().copied().chain(many.iter().map(|m| &m.form.mesh)) {
                    all &= self.hold(gl, m, until)?;
                }
                let s = self.shadows[wide as usize].as_mut().ok_or_else(|| anyhow!("no shadows"))?;
                (s.rows, s.at) = (rows, all.then_some(key));
                if moving && s.still.is_none() {
                    s.still = Some(depths(gl)?);
                }
                (s.pure, s.fresh) = (!moving, moving);
                let into = s.still.as_ref().filter(|_| moving).map_or(s.frame, |s| s.0);
                self.cast(gl, into, true, &rows, &meshes, &many);
            }
            let Some(s) = self.shadows[wide as usize].as_mut() else { return Ok(all) };
            if !moving && s.pure {
                return Ok(all);
            }
            let copy = |from, into| {
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(from));
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(into));
                gl.blit_framebuffer(0, 0, dark(), dark(), 0, 0, dark(), dark(), glow::DEPTH_BUFFER_BIT, glow::NEAREST);
            };
            // Something begins to move in a picture that was still until now.
            if s.still.is_none() {
                s.still = Some(depths(gl)?);
            }
            let (Some((still, _)), frame) = (s.still, s.frame) else { return Ok(all) };
            if !s.fresh {
                copy(frame, still);
                s.fresh = true;
            }
            copy(still, frame);
            s.pure = !moving;
            if moving {
                let mut many = gather(l.spots(), lively, |s| near(s).filter(|_| base(lively, s) >= 0.0));
                many.extend(guests);
                for m in &many {
                    // The next picture has the rest.
                    all &= self.hold(gl, &m.form.mesh, until)? || m.light.is_none() && m.each.is_empty();
                }
                self.cast(gl, frame, false, &rows, &[], &many);
            }
            Ok(all)
        }
    }
    unsafe fn cast(&self, gl: &Context, into: glow::Framebuffer, new: bool, rows: &[[f32; 4]; 3], meshes: &[&Mesh], many: &[Many]) {
        unsafe {
            let firsts = self.places(gl, many);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(into));
            gl.viewport(0, 0, dark(), dark());
            gl.depth_mask(true);
            if new {
                gl.clear_depth_f32(1.0);
                gl.clear(glow::DEPTH_BUFFER_BIT);
            }
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LESS);
            gl.enable(glow::POLYGON_OFFSET_FILL);
            gl.polygon_offset(2.0, 4.0);
            let p = &self.dark;
            gl.use_program(Some(p.id));
            for (n, r) in ["s0", "s1", "s2"].into_iter().zip(rows) {
                gl.uniform_4_f32_slice(p.at(n), r);
            }
            gl.uniform_1_i32(p.at("tex"), 0);
            gl.uniform_1_i32(p.at("skeletons"), 3);
            gl.active_texture(glow::TEXTURE0);
            // A new picture of depths is still bound here, and browsers refuse to draw into what could be read.
            gl.bind_texture(glow::TEXTURE_2D, Some(self.white));
            for (m, first, n) in meshes.iter().map(|m| (*m, None, 1)).chain(many.iter().zip(&firsts).map(|(m, f)| (&m.form.mesh, Some(*f), m.mats.len()))) {
                if !self.take(gl, m, first) {
                    continue;
                }
                for q in m.patches.iter().filter(|q| q.how == How::Solid) {
                    let s = self.surfaces.get(&q.material).and_then(|s| s.as_ref());
                    let cut = s.filter(|s| s.material.alpha == 1).and_then(|s| Some((s, self.textures.get(&Arc::as_ptr(s))?)));
                    gl.uniform_1_f32(p.at("cutoff"), cut.map_or(-1.0, |c| c.0.material.cutoff as f32 / 255.0));
                    if let Some((_, t)) = cut {
                        gl.bind_texture(glow::TEXTURE_2D, Some(*t));
                    }
                    gl.draw_elements_instanced(glow::TRIANGLES, q.count as i32, glow::UNSIGNED_INT, q.first as i32 * 4, n as i32);
                }
            }
            gl.disable(glow::POLYGON_OFFSET_FILL);
        }
    }

    /// Whether something is still missing.
    unsafe fn draw(&mut self, gl: &Context, l: &Look, until: Instant) -> Result<bool> {
        unsafe {
            while gl.get_error() != glow::NO_ERROR {}
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
            gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
            (0..3).for_each(|i| gl.bind_sampler(i, None));
            gl.disable(glow::CULL_FACE);
            gl.color_mask(true, true, true, true);
            let mut clock = Instant::now();
            let mut lap = || std::mem::replace(&mut clock, Instant::now()).elapsed().as_secs_f32() * 1e3;
            self.change(gl, l);
            self.took[0] = lap();
            self.clear(gl, Instant::now() + Duration::from_millis(1));
            let [ahead, right, up] = Look::axes(l.yaw, l.pitch);
            let (w, h) = (l.size[0] as f32, l.size[1] as f32);
            let lens = [h / w / l.wide, 1.0 / l.wide];
            // Inside of the four sides, and not too far or too small.
            let (sx, sy) = ((1.0 + lens[0] * lens[0]).sqrt(), (1.0 + lens[1] * lens[1]).sqrt());
            let seen = |c: [f32; 3], r: f32| -> Option<f32> {
                let d: [f32; 3] = std::array::from_fn(|i| c[i] - l.eye[i]);
                let (x, y, z) = (dot(d, right), dot(d, up), dot(d, ahead));
                (z > -r && z < l.far + r && (x.abs() * lens[0] - z) / sx < r && (y.abs() * lens[1] - z) / sy < r).then_some(z)
            };
            let spots = l.spots();
            let (lively, guests) = self.enliven(gl, l);
            let mut many = gather(spots, &lively, |s| seen(s.centre, s.radius).filter(|z| s.radius / z.max(1.0) > l.wide * if *z < DETAIL { 0.0022 } else { 0.006 }));
            many.extend(invite(&guests, |g| seen(g.centre, g.radius).filter(|z| g.radius / z.max(1.0) > l.wide * 0.0022)));
            many.sort_by(|a, b| a.near.total_cmp(&b.near));
            let mut meshes: Vec<(f32, &Mesh)> = l.blocks.iter().flat_map(|b| b.meshes(l.show)).filter_map(|m| {
                let c = std::array::from_fn(|i| (m.low[i] + m.high[i]) / 2.0);
                let r = (0..3).map(|i| (m.high[i] - m.low[i]).powi(2)).sum::<f32>().sqrt() / 2.0;
                seen(c, r).filter(|z| !m.small || z - r < DETAIL).map(|z| (z, m))
            }).collect();
            meshes.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut more = false;
            for m in meshes.iter().map(|m| m.1).chain(many.iter().map(|m| &m.form.mesh)) {
                more |= !self.hold(gl, m, until)?;
            }
            if !more && !l.keep {
                self.provide(gl, until.min(Instant::now() + Duration::from_millis(SPARE)))?;
            }
            self.took[1] = lap();
            let wide = l.shadows && l.shade > REACH;
            if l.shadows {
                more |= !self.shade(gl, l, until, false, &lively, &guests)?;
            }
            if wide {
                more |= !self.shade(gl, l, until, true, &Lively::new(), &guests)?;
            } else if let Some(s) = self.shadows[1].take() {
                gl.delete_framebuffer(s.frame);
                gl.delete_texture(s.texture);
                if let Some((f, t)) = s.still {
                    gl.delete_framebuffer(f);
                    gl.delete_texture(t);
                }
            }
            self.took[2] = lap();
            more |= !self.powder(gl, l, until)?;
            let samples = l.samples.clamp(1, self.max_samples);
            let size = l.size.map(|v| v as i32);
            Target::fit(&mut self.target, gl, size, samples)?;
            if !l.sprites.is_empty() {
                self.basin(gl, size)?;
            }
            let (many_frame, one) = self.target.as_ref().map(|t| (t.many, t.one)).ok_or_else(|| anyhow!("no target"))?;
            gl.active_texture(glow::TEXTURE2);
            if let Some(sky) = &l.sky {
                if let Some((_, t, _)) = self.dawn.take_if(|d| !Arc::ptr_eq(&d.0, sky)) {
                    gl.delete_texture(t);
                }
                if self.heaven.as_ref().is_none_or(|h| !Arc::ptr_eq(&h.0, sky)) {
                    if let Sky::Cube(f) = &**sky {
                        let (s, t, mut n) = match self.dawn.take() {
                            Some(d) => d,
                            None => (sky.clone(), cube_room(gl, f)?, 0),
                        };
                        // The old one stays until the new one is whole: one side in each picture.
                        let most = if self.heaven.is_none() || l.keep { 6 } else { n + 1 };
                        while n < most {
                            cube_side(gl, t, n, &f[n]);
                            n += 1;
                        }
                        if n == 6 {
                            if let Some((_, old)) = self.heaven.replace((s, t)) {
                                gl.delete_texture(old);
                            }
                        } else {
                            self.dawn = Some((s, t, n));
                            more = true;
                        }
                    } else if let Some((_, old)) = self.heaven.take() {
                        gl.delete_texture(old);
                    }
                }
            }
            let firsts = self.places(gl, &many);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(many_frame));
            gl.viewport(0, 0, size[0], size[1]);
            gl.depth_mask(true);
            let f = l.air.fog;
            gl.clear_color(f[0], f[1], f[2], 1.0);
            gl.clear_depth_f32(1.0);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.disable(glow::BLEND);
            gl.blend_equation(glow::FUNC_ADD);

            let p = &self.model;
            gl.use_program(Some(p.id));
            for (n, v) in [("eye", &l.eye), ("ahead", &ahead), ("right", &right), ("up", &up), ("sun", &l.air.sun), ("around", &l.air.around), ("way", &l.air.way), ("fog", &l.air.fog)] {
                gl.uniform_3_f32_slice(p.at(n), v);
            }
            gl.uniform_2_f32_slice(p.at("lens"), &lens);
            gl.uniform_2_f32(p.at("range"), 20.0, l.far * 1.5);
            gl.uniform_2_f32(p.at("reach"), l.far * (0.55 - l.air.thick / 8000.0).clamp(0.1, 0.5), l.far);
            gl.uniform_1_f32(p.at("seconds"), l.seconds);
            gl.uniform_1_i32(p.at("tex"), 0);
            gl.uniform_1_i32(p.at("dark"), 1);
            gl.uniform_1_i32(p.at("shaded"), l.shadows as i32);
            gl.uniform_1_i32(p.at("wide"), wide as i32);
            gl.uniform_1_i32(p.at("skeletons"), 3);
            gl.uniform_1_i32(p.at("darker"), 4);
            for (s, unit, names) in [(&self.shadows[0], glow::TEXTURE1, ["s0", "s1", "s2"]), (&self.shadows[1], glow::TEXTURE4, ["f0", "f1", "f2"])] {
                if let Some(s) = s.as_ref().filter(|_| l.shadows) {
                    gl.active_texture(unit);
                    gl.bind_texture(glow::TEXTURE_2D, Some(s.texture));
                    for (n, r) in names.into_iter().zip(&s.rows) {
                        gl.uniform_4_f32_slice(p.at(n), r);
                    }
                }
            }
            gl.active_texture(glow::TEXTURE0);
            let all: Vec<Draw> = meshes.iter().map(|m| Draw { far: m.0, mesh: m.1, first: None, count: 1, light: None, actor: false }).chain(many.iter().zip(&firsts).map(|(m, f)| Draw { far: m.near, mesh: &m.form.mesh, first: Some(*f), count: m.mats.len(), light: m.light, actor: !m.each.is_empty() })).collect();
            // `half` is 1 for what is mostly solid, 2 for the rest, and 0 for all.
            let run = |list: &[&Draw], hows: &[How], half: i32| {
                let p = &self.model;
                gl.uniform_1_i32(p.at("portion"), half);
                for Draw { mesh, first, count: n, light, .. } in list.iter().copied() {
                    if !mesh.patches.iter().any(|q| hows.contains(&q.how)) || !self.take(gl, mesh, *first) {
                        continue;
                    }
                    gl.uniform_3_f32(p.at("own"), light.is_some() as i32 as f32, light.map_or(1.0, |l| l.ambient), light.map_or(1.0, |l| l.sun));
                    gl.uniform_3_f32_slice(p.at("from"), &light.map_or([0.0, 1.0, 0.0], |l| l.from));
                    for q in mesh.patches.iter().filter(|q| hows.contains(&q.how)) {
                        let s = self.surfaces.get(&q.material).and_then(|s| s.as_ref());
                        let t = s.and_then(|s| self.textures.get(&Arc::as_ptr(s)));
                        let m = s.map(|s| s.material);
                        let cut = m.filter(|m| m.alpha == 1 && t.is_some() && q.how == How::Solid);
                        gl.bind_texture(glow::TEXTURE_2D, Some(t.copied().unwrap_or(self.white)));
                        gl.uniform_1_i32(p.at("textured"), t.is_some() as i32);
                        gl.uniform_1_f32(p.at("tinted"), s.map_or(0.0, |s| s.material.seen(!mesh.alive)));
                        gl.uniform_1_i32(p.at("glow"), m.is_some_and(|m| m.glow) as i32);
                        gl.uniform_1_i32(p.at("see_through"), m.is_some_and(|m| m.alpha == 2) as i32);
                        gl.uniform_1_f32(p.at("cutoff"), cut.map_or(-1.0, |m| m.cutoff as f32 / 255.0));
                        gl.uniform_1_i32(p.at("kind"), match q.how { How::Solid => 0, How::Fading => 1, How::Glass => 2, How::Water => 3, How::Floor => 4 });
                        let smooth = cut.is_some() && samples > 1;
                        gl.uniform_1_i32(p.at("cover"), smooth as i32);
                        if smooth {
                            gl.enable(glow::SAMPLE_ALPHA_TO_COVERAGE);
                        }
                        // Light comes on top of what is behind it and hides nothing.
                        let light = q.how == How::Glass && m.is_some_and(|m| m.adds);
                        if light {
                            gl.blend_func_separate(glow::SRC_ALPHA, glow::ONE, glow::ZERO, glow::ONE);
                        }
                        gl.uniform_1_i32(p.at("light"), light as i32);
                        gl.draw_elements_instanced(glow::TRIANGLES, q.count as i32, glow::UNSIGNED_INT, q.first as i32 * 4, *n as i32);
                        if light {
                            gl.blend_func_separate(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA, glow::ZERO, glow::ONE);
                        }
                        if smooth {
                            gl.disable(glow::SAMPLE_ALPHA_TO_COVERAGE);
                        }
                    }
                }
            };
            let near: Vec<_> = all.iter().collect();
            run(&near, &[How::Solid, How::Floor], 0);
            gl.enable(glow::BLEND);
            gl.blend_func_separate(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA, glow::ZERO, glow::ONE);
            gl.depth_mask(false);
            run(&near, &[How::Fading], 0);

            // The sky, wherever nothing is.
            gl.active_texture(glow::TEXTURE2);
            if let Some((_, t)) = &self.heaven {
                gl.bind_texture(glow::TEXTURE_2D_ARRAY, Some(*t));
            }
            let has = l.sky.is_some() && self.heaven.is_some();
            let s = &self.sky;
            gl.disable(glow::BLEND);
            gl.use_program(Some(s.id));
            for (n, v) in [("ahead", &ahead), ("right", &right), ("up", &up), ("fog", &l.air.fog)] {
                gl.uniform_3_f32_slice(s.at(n), v);
            }
            gl.uniform_2_f32_slice(s.at("lens"), &lens);
            gl.uniform_1_i32(s.at("sky_tex"), 2);
            gl.uniform_1_i32(s.at("has"), has as i32);
            gl.bind_vertex_array(Some(self.empty));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            gl.enable(glow::BLEND);
            gl.active_texture(glow::TEXTURE0);
            gl.use_program(Some(self.model.id));
            run(&near, &[How::Water], 0);
            // Every actor on its own, or some would lie in the wrong order.
            let mut far: Vec<Draw> = vec![];
            for d in all.iter().rev().filter(|d| !d.actor && d.mesh.patches.iter().any(|q| q.how == How::Glass)) {
                far.push(Draw { ..*d });
            }
            let glass = |m: &&(&Many, &usize)| !m.0.each.is_empty() && m.0.form.mesh.patches.iter().any(|q| q.how == How::Glass);
            let own: Vec<_> = many.iter().zip(&firsts).collect();
            for (m, first) in own.iter().filter(glass) {
                far.extend(m.each.iter().enumerate().map(|(i, z)| Draw { far: *z, mesh: &m.form.mesh, first: Some(**first + i), count: 1, light: m.light, actor: true }));
            }
            if far.iter().any(|d| d.actor) {
                far.sort_by(|a, b| b.far.total_cmp(&a.far));
            }
            let (data, runs) = if l.sprites.is_empty() { (vec![], vec![]) } else { dots(l, &|m| self.dust.get(&m).and_then(|d| d.0.as_ref()).and_then(|(s, _)| s.texture.as_ref()).map_or((1.0, 1), |t| (t.0[0].w as f32, t.0.len()))) };
            if !runs.is_empty() {
                self.settle(gl, size, many_frame);
                let p = &self.dots;
                gl.use_program(Some(p.id));
                for (n, v) in [("eye", &l.eye), ("ahead", &ahead), ("right", &right), ("up", &up), ("fog", &l.air.fog)] {
                    gl.uniform_3_f32_slice(p.at(n), v);
                }
                gl.uniform_2_f32_slice(p.at("lens"), &lens);
                gl.uniform_2_f32(p.at("range"), 20.0, l.far * 1.5);
                gl.uniform_2_f32(p.at("reach"), l.far * (0.55 - l.air.thick / 8000.0).clamp(0.1, 0.5), l.far);
                gl.uniform_1_i32(p.at("tex"), 0);
                gl.uniform_1_i32(p.at("solid"), 2);
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.dot_data));
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, super::bytes(&data), glow::STREAM_DRAW);
                gl.use_program(Some(self.model.id));
            }
            let sprinkle = |list: &[Run]| {
                let p = &self.dots;
                gl.use_program(Some(p.id));
                gl.bind_vertex_array(Some(self.dot_vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.dot_data));
                for r in list {
                    let t = self.dust.get(&r.material).and_then(|d| d.0.as_ref());
                    gl.bind_texture(glow::TEXTURE_2D, Some(t.map_or(self.white, |t| t.1)));
                    gl.uniform_1_i32(p.at("textured"), t.is_some() as i32);
                    gl.uniform_1_i32(p.at("glow"), r.glow as i32);
                    // Light never gets brighter than white.
                    gl.blend_func_separate(glow::ONE, if r.glow { glow::ONE_MINUS_SRC_COLOR } else { glow::ONE_MINUS_SRC_ALPHA }, glow::ZERO, glow::ONE);
                    super::layout(gl, 0, &[3, 3, 3, 4, 4, 1], 1, r.first * DOT);
                    gl.draw_arrays_instanced(glow::TRIANGLE_STRIP, 0, 4, r.count as i32);
                }
                gl.blend_func_separate(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA, glow::ZERO, glow::ONE);
                gl.use_program(Some(self.model.id));
            };
            let mut done = 0;
            for d in &far {
                // Particles that are farther away than this.
                let next = done + runs[done..].partition_point(|r| r.far > d.far);
                if next > done {
                    sprinkle(&runs[done..next]);
                    done = next;
                }
                if d.actor {
                    // Hair and clothes hide what is behind them where they are mostly solid.
                    gl.depth_mask(true);
                    run(&[d], &[How::Glass], 1);
                    gl.depth_mask(false);
                    run(&[d], &[How::Glass], 2);
                } else {
                    run(&[d], &[How::Glass], 0);
                }
            }
            if done < runs.len() {
                sprinkle(&runs[done..]);
            }
            gl.depth_mask(true);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(many_frame));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(one));
            gl.blit_framebuffer(0, 0, size[0], size[1], 0, 0, size[0], size[1], glow::COLOR_BUFFER_BIT, glow::NEAREST);
            match gl.get_error() {
                glow::NO_ERROR => Ok(more),
                e => Err(anyhow!("OpenGL error {e:#x}")),
            }
        }
    }
    /// Brings the pictures of the particles to the card. False when there was no time for all.
    unsafe fn powder(&mut self, gl: &Context, l: &Look, until: Instant) -> Result<bool> {
        let used: HashSet<i32> = l.sprites.iter().map(|s| s.material).filter(|m| *m >= 0).collect();
        let mut all = true;
        for m in used {
            if let Some(d) = self.dust.get_mut(&m) {
                d.1 = Instant::now();
                continue;
            }
            if Instant::now() > until {
                all = false;
                continue;
            }
            let mut t = None;
            if let Some(s) = l.world.dust(m)
                && let Some(map) = &s.texture
            {
                unsafe {
                    gl.active_texture(glow::TEXTURE0);
                    t = Some((s.clone(), upload(gl, map.0.iter().map(|i| (i.w, i.h, (&i.px[..]).into())))?));
                }
            }
            self.dust.insert(m, (t, Instant::now()));
        }
        Ok(all)
    }
    /// Room for the distances of everything solid.
    unsafe fn basin(&mut self, gl: &Context, size: [i32; 2]) -> Result<()> {
        unsafe {
            gl.active_texture(glow::TEXTURE2);
            if self.solid.as_ref().is_none_or(|s| s.0 != size) {
                if let Some((_, f, t)) = self.solid.take() {
                    gl.delete_framebuffer(f);
                    gl.delete_texture(t);
                }
                let (frame, texture) = (gl.create_framebuffer().map_err(|e| anyhow!(e))?, gl.create_texture().map_err(|e| anyhow!(e))?);
                self.solid = Some((size, frame, texture));
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::DEPTH_COMPONENT24 as i32, size[0], size[1], 0, glow::DEPTH_COMPONENT, glow::UNSIGNED_INT, PixelUnpackData::Slice(None));
                for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::NEAREST), (glow::TEXTURE_MAG_FILTER, glow::NEAREST), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
                }
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(frame));
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::TEXTURE_2D, Some(texture), 0);
                gl.draw_buffers(&[glow::NONE]);
                gl.read_buffer(glow::NONE);
            }
        }
        Ok(())
    }
    /// Copies them to where particles can look at them.
    unsafe fn settle(&self, gl: &Context, size: [i32; 2], from: glow::Framebuffer) {
        unsafe {
            gl.active_texture(glow::TEXTURE2);
            if let Some((_, frame, texture)) = &self.solid {
                gl.bind_texture(glow::TEXTURE_2D, Some(*texture));
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(from));
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(*frame));
                gl.blit_framebuffer(0, 0, size[0], size[1], 0, 0, size[0], size[1], glow::DEPTH_BUFFER_BIT, glow::NEAREST);
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(from));
            gl.active_texture(glow::TEXTURE0);
        }
    }
    unsafe fn read(&self, gl: &Context, [w, h]: [usize; 2]) -> Img {
        let mut img = Img::new(w, h);
        let Some(t) = &self.target else { return img };
        let mut px = vec![0u8; w * h * 4];
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(t.one));
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 4);
            gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
        }
        for (a, b) in img.px.chunks_exact_mut(w * 4).zip(px.chunks_exact(w * 4).rev()) {
            a.copy_from_slice(b);
        }
        img.px.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        img
    }
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Moves a corner with its bones, for everything that has some.
const BEND: &str = "
in float base; in vec3 rest; in vec4 rest_side; in vec4 bones; in vec4 share;
uniform sampler2D skeletons;
void bend(inout vec4 p, inout vec3 n) {
    vec4 a = vec4(0.0), b = vec4(0.0), c = vec4(0.0);
    for (int i = 0; i < 4; i++) if (share[i] > 0.0) {
        int k = int(base + bones[i] + 0.5);
        ivec2 at = ivec2(k % 340 * 3, k / 340);
        a += texelFetch(skeletons, at, 0) * share[i];
        b += texelFetch(skeletons, at + ivec2(1, 0), 0) * share[i];
        c += texelFetch(skeletons, at + ivec2(2, 0), 0) * share[i];
    }
    vec4 r = vec4(rest, 1.0);
    p = vec4(dot(a, r), dot(b, r), dot(c, r), 1.0);
    n = vec3(dot(a.xyz, rest_side.xyz), dot(b.xyz, rest_side.xyz), dot(c.xyz, rest_side.xyz));
}";
const VERTEX: &str = "
in vec3 pos; in vec4 normal; in vec2 uv; in vec4 colour; in vec4 m0; in vec4 m1; in vec4 m2;
uniform vec3 eye, ahead, right, up; uniform vec2 lens, range; uniform vec4 s0, s1, s2, f0, f1, f2;
uniform vec3 way, own, from; flat out vec3 beam;
out vec2 at; out vec4 tint; out vec3 side; out vec3 place; out vec3 shadow; out vec3 wider; out float ground;
void main() {
    vec4 p = vec4(pos, 1.0);
    vec3 n = normal.xyz;
    if (base >= 0.0) bend(p, n);
    vec3 q = vec3(dot(m0, p), dot(m1, p), dot(m2, p));
    side = vec3(dot(m0.xyz, n), dot(m1.xyz, n), dot(m2.xyz, n));
    place = q - eye;
    float z = dot(place, ahead);
    gl_Position = vec4(dot(place, right) * lens.x, dot(place, up) * lens.y, (z * (range.y + range.x) - 2.0 * range.x * range.y) / (range.y - range.x), z);
    shadow = vec3(dot(s0, vec4(q, 1.0)), dot(s1, vec4(q, 1.0)), dot(s2, vec4(q, 1.0)));
    wider = vec3(dot(f0, vec4(q, 1.0)), dot(f1, vec4(q, 1.0)), dot(f2, vec4(q, 1.0)));
    at = uv; tint = colour; ground = normal.w;
    beam = own.x > 0.5 ? -normalize(vec3(dot(m0.xyz, from), dot(m1.xyz, from), dot(m2.xyz, from)) + vec3(0.0, 1e-6, 0.0)) : way;
}";
const MODEL: &str = "
in vec2 at; in vec4 tint; in vec3 side; in vec3 place; in vec3 shadow; in vec3 wider; in float ground;
uniform sampler2D tex; uniform highp sampler2DShadow dark, darker; uniform int wide;
uniform float tinted; uniform int glow, textured, see_through, cover, kind, shaded, light; uniform float cutoff, seconds;
uniform vec3 sun, around, fog, own; uniform vec2 reach; uniform int portion; flat in vec3 beam;
out vec4 result;
float soft(highp sampler2DShadow map, vec3 at) {
    vec3 p = at * 0.5 + 0.5;
    float s = 0.0;
    for (int x = -1; x <= 1; x++) for (int y = -1; y <= 1; y++) s += texture(map, vec3(p.xy + vec2(x, y) * 0.0003, p.z - 0.0004));
    return s / 9.0;
}
// How much of one picture of the shadows counts here: it ends softly.
float part(vec3 at) {
    return abs(at.z) > 0.999 ? 0.0 : 1.0 - clamp((max(abs(at.x), abs(at.y)) - 0.85) / 0.13, 0.0, 1.0);
}
float lit() {
    if (shaded == 0 || own.x > 0.5) return 1.0;
    float near = part(shadow), s = 1.0;
    if (near < 1.0 && wide == 1) {
        float far = part(wider);
        if (far > 0.0) s = mix(1.0, soft(darker, wider), far);
    }
    return near > 0.0 ? mix(s, soft(dark, shadow), near) : s;
}
void main() {
    // Sheets that face straight down have no back: the game puts them where only a click should find something.
    if (kind == 0 && cutoff < 0.0 && ground < 0.25 && place.y < 0.0 && normalize(side + vec3(0.0, 1e-5, 0.0)).y < -0.99) discard;
    vec4 c = tint;
    vec2 q = at;
    // Before anything is left out, after which the neighbours are not known.
    vec3 flat_n = cross(dFdx(place), dFdy(place));
    if (kind == 3) q += vec2(sin(seconds * 0.6 + at.y * 5.0), cos(seconds * 0.5 + at.x * 5.0)) * 0.03 + seconds * 0.01;
    if (textured == 1) {
        vec4 t = texture(tex, q);
        // Old grey textures get their colour from the ground or model, finished ones are shown as they are.
        if (kind == 3) {
            // The texture only has the waves. Clear and light where it is shallow, then blue.
            float deep = c.a * c.a * 4000.0;
            float wave = dot(t.rgb, vec3(1.0)) / max(dot(textureLod(tex, q, 20.0).rgb, vec3(1.0)), 0.05);
            c.rgb = mix(sqrt(c.rgb) * vec3(0.9, 1.06, 0.94), c.rgb, 1.0 - exp(-deep / 900.0)) * mix(1.0, wave, 0.8);
            c.a = 1.0 - exp(-deep / 500.0);
        } else c.rgb = mix(vec3(1.0), c.rgb, tinted) * t.rgb;
        if (cutoff >= 0.0) {
            if (cover == 1) {
                float k = clamp((t.a - cutoff) / max(fwidth(t.a), 0.001) + 0.5, 0.0, 1.0);
                if (k <= 0.0) discard;
                c.a = k;
            } else if (t.a < cutoff) discard;
        }
        if (see_through == 1 && kind == 2) c.a *= t.a;
    }
    if (kind == 4 && textured == 0) {
        // Exactly the colour that was chosen, or a green screen would not be one.
        result = vec4(mix(c.rgb * mix(0.62, 1.0, lit()), fog, 1.0 - tint.a), 1.0);
        return;
    }
    if (kind == 4 || kind == 0 && cover == 0) c.a = 1.0;
    if (portion > 0 && (portion == 1) != (c.a > 0.5)) discard;
    if (c.a < 0.004) discard;
    vec3 n = normalize(side + vec3(0.0, 1e-5, 0.0));
    // Turned over only when the back of the triangle is seen: the smooth normal alone also points away
    // along the edge of round things, which gave trunks and branches a dark line.
    if (dot(flat_n, place) > 0.0) flat_n = -flat_n;
    bool grass = ground > 0.25 && ground < 0.75;
    if (dot(n, flat_n) < 0.0 && kind != 3 && !grass) n = -n;
    float d = max(dot(n, -beam), 0.0);
    // Leaves let part of it through and shade each other.
    if (cutoff >= 0.0) d = 0.12 + d * 0.5;
    // So do single blades of grass, which are a see-through texture on something narrow.
    else if (see_through == 1 && kind == 2) d = 0.3 + d * 0.5;
    // Added up as real light, then brought back to what a screen shows.
    // Older things say how bright they are in the shade, from 64 up.
    float shade = pow(1.0 + max(-ground, 0.0) * 127.0 / 64.0, 2.2 * (textured == 1 ? tinted : 0.0));
    vec3 lamp = (vec3(0.5) + around) * own.y * shade * (0.85 + 0.25 * n.y) + sun * own.z * 2.3 * d * (d > 0.0 ? lit() : 0.0);
    vec3 col = pow(clamp(c.rgb, 0.0, 1.0), vec3(2.2)) * lamp;
    col = col * (1.0 + col / 6.0) / (1.0 + col * 0.8);
    col = pow(clamp(col, 0.0, 1.0), vec3(1.0 / 2.2));
    // The game shows the ground, walls, wood and the like in richer and slightly deeper colours than their textures have.
    if (ground > 0.25 || cutoff < 0.0 && kind == 0) {
        float grey = dot(col, vec3(0.3, 0.59, 0.11));
        vec3 rich = clamp(mix(vec3(grey), col, 1.3), 0.0, 1.0);
        // What is dark already, such as soil, would only turn black: it stays as bright as it was.
        rich = pow(rich, vec3(1.0, 1.08, 1.16));
        rich *= mix(grey / max(dot(rich, vec3(0.3, 0.59, 0.11)), 0.001), 1.0, smoothstep(0.08, 0.3, grey));
        col = clamp(rich, 0.0, 1.0);
    }
    if (glow == 1 && kind != 3) {
        // Its own light, and what is too bright for its colour gets paler.
        col = pow(c.rgb, vec3(1.6)) * 3.0;
        float over = max(max(col.r, col.g), col.b) - 1.0;
        col = mix(min(col, 1.0), vec3(1.0), clamp(over * 0.25, 0.0, 0.35));
    }
    float far = length(place);
    if (kind == 3) {
        // Shows more of the sky the flatter one looks at it.
        float f = pow(1.0 - clamp(-place.y / far, 0.0, 1.0), 3.0);
        col = mix(col, fog, 0.15 + 0.5 * f);
        c.a = mix(c.a, 1.0, 0.5 * f * c.a);
    }
    float k = clamp((far - reach.x) / (reach.y - reach.x), 0.0, 1.0);
    k = k * k * (3.0 - 2.0 * k);
    if (kind == 4) k = max(k, 1.0 - tint.a);
    // Added light gets lost in the distance, instead of adding the mist once more.
    result = light == 1 ? vec4(col, c.a * (1.0 - k)) : vec4(mix(col, fog, k), c.a);
}";
/// Particles, in the world.
const DOTS_VERTEX: &str = "
in vec3 p; in vec3 x; in vec3 y; in vec4 tile; in vec4 tint; in float level;
uniform vec3 eye, ahead, right, up; uniform vec2 lens, range;
out vec2 at; out float deep; flat out vec4 part; flat out vec4 colour; flat out float lod; flat out float far; flat out float edge;
void main() {
    at = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1)) * 2.0 - 1.0;
    vec3 q = p + x * at.x + y * at.y - eye;
    float z = dot(q, ahead);
    gl_Position = vec4(dot(q, right) * lens.x, dot(q, up) * lens.y, (z * (range.y + range.x) - 2.0 * range.x * range.y) / (range.y - range.x), z);
    part = tile; colour = tint; lod = level; far = length(p - eye); deep = z;
    edge = clamp(min(length(x), length(y)) * 0.3, 1.0, 40.0);
}";
const DOTS: &str = "
in vec2 at; in float deep; flat in vec4 part; flat in vec4 colour; flat in float lod; flat in float far; flat in float edge;
uniform sampler2D tex, solid; uniform int textured, glow; uniform vec3 fog; uniform vec2 reach, range;
out vec4 result;
void main() {
    vec4 c = colour;
    if (textured == 1) {
        // Not to the very edge: the next picture of the texture begins there.
        vec2 rim = min(0.5 / vec2(textureSize(tex, int(lod))), part.zw * 0.5);
        vec2 q = part.xy + clamp((vec2(at.x, -at.y) * 0.5 + 0.5) * part.zw, rim, part.zw - rim);
        c *= textureLod(tex, q, lod);
    } else {
        float l = length(at);
        c.a *= clamp((1.0 - l) / max(fwidth(l), 1e-4), 0.0, 1.0);
    }
    // They end softly where something solid begins.
    float d = texelFetch(solid, ivec2(gl_FragCoord.xy), 0).r * 2.0 - 1.0;
    float behind = 2.0 * range.x * range.y / (range.y + range.x - d * (range.y - range.x));
    c.a *= clamp((behind - deep) / edge, 0.0, 1.0);
    if (c.a <= 0.002) discard;
    float k = clamp((far - reach.x) / (reach.y - reach.x), 0.0, 1.0);
    k = k * k * (3.0 - 2.0 * k);
    result = glow == 1 ? vec4(clamp(c.rgb * c.a * (1.0 - k), 0.0, 1.0), 0.0) : vec4(mix(c.rgb, fog, k) * c.a, c.a);
}";
const DARK_VERTEX: &str = "
in vec3 pos; in vec4 normal; in vec2 uv; in vec4 colour; in vec4 m0; in vec4 m1; in vec4 m2;
uniform vec4 s0, s1, s2;
out vec2 at;
void main() {
    vec4 p = vec4(pos, 1.0);
    vec3 n = normal.xyz;
    if (base >= 0.0) bend(p, n);
    vec4 q = vec4(dot(m0, p), dot(m1, p), dot(m2, p), 1.0);
    gl_Position = vec4(dot(s0, q), dot(s1, q), dot(s2, q), 1.0);
    at = uv;
}";
const DARK_PIXEL: &str = "
in vec2 at; uniform sampler2D tex; uniform float cutoff;
void main() { if (cutoff >= 0.0 && texture(tex, at).a < cutoff) discard; }";
const SKY: &str = "
in vec2 at;
uniform sampler2DArray sky_tex; uniform int has; uniform vec3 ahead, right, up, fog; uniform vec2 lens;
out vec4 result;
void main() {
    vec2 p = at * 2.0 - 1.0;
    vec3 d = normalize(ahead + right * p.x / lens.x + up * p.y / lens.y);
    vec3 c = fog;
    if (has == 1) {
        vec3 a = abs(d);
        vec3 r;
        float n;
        if (a.x >= a.y && a.x >= a.z) { n = d.x < 0.0 ? 1.0 : 0.0; r = vec3(d.x < 0.0 ? d.z : -d.z, d.y, a.x); }
        else if (a.y >= a.z) { n = d.y < 0.0 ? 3.0 : 2.0; r = vec3(d.x, d.y < 0.0 ? d.z : -d.z, a.y); }
        else { n = d.z < 0.0 ? 5.0 : 4.0; r = vec3(d.z < 0.0 ? -d.x : d.x, d.y, a.z); }
        c = textureLod(sky_tex, vec3(vec2(r.x, -r.y) / r.z * 0.5 + 0.5, n), 0.0).rgb;
        // Far away things and the sky meet in the haze.
        c = mix(fog, c, smoothstep(-0.02, 0.16, d.y));
    }
    gl_FragDepth = 1.0;
    result = vec4(c, 1.0);
}";
const SHOW: &str = "
in vec2 at; uniform sampler2D picture; out vec4 result;
void main() { result = vec4(texture(picture, at).rgb, 1.0); }";

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::cache::Cache;
    /// RSCT_CACHE=folder RSCT_OUT=folder RSCT_FAR=1 RSCT_AT="name,x,y,floor,yaw,pitch;…" cargo test -- --ignored
    #[test]
    #[ignore]
    fn street_pictures() {
        let c = Arc::new(Cache::new(crate::source::open_dir(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").as_ref()).unwrap(), None));
        let size = [1280, 720];
        let Some((gl, _keep)) = crate::gpu::offscreen::context(size.map(|v| v as i32)) else { return println!("no card here, nothing tested") };
        let world = Arc::new(World::new(c.clone(), 256).unwrap());
        let street = Street::default();
        // Squares around the one in the middle.
        let r: i32 = std::env::var("RSCT_FAR").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
        let spots = std::env::var("RSCT_AT").unwrap_or_else(|_| "lumbridge,3222,3212,0,0,0;varrock,3213,3420,0,0,0;falador,2965,3375,0,0,0".into());
        for s in spots.split(';') {
            let v: Vec<&str> = s.split(',').collect();
            let n = |i: usize| v.get(i).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
            let (x, z) = ((n(1) + 0.5) * TILE, (n(2) + 0.5) * TILE);
            let at = [(n(1) / 64.0) as i32, (n(2) / 64.0) as i32];
            let t = Instant::now();
            let list: Vec<(u8, u8)> = (-r..=r).flat_map(|i| (-r..=r).map(move |j| ((at[0] + i) as u8, (at[1] + j) as u8))).collect();
            let blocks: Vec<Arc<Block>> = list.par_iter().filter_map(|p| world.block(*p).ok().map(Arc::new)).collect();
            let read = t.elapsed();
            let air = blocks.iter().find(|b| b.at == (at[0] as u8, at[1] as u8)).map(|b| b.air).unwrap_or_default();
            let sky = air.sky.and_then(|s| world.sky(s, 512));
            let look = Look { world: world.clone(), blocks, show: Show { people: true, quest: std::env::var_os("RSCT_QUEST").is_some() }, without: None, actors: vec![], sprites: vec![], ahead: vec![], eye: [x, world.stand(n(3) as u8, x, z) + n(6) * TILE + 900.0, z], yaw: n(4).to_radians(), pitch: n(5).to_radians(), wide: 0.6, air, sky: sky.clone(), far: 64.0 * r as f32 * TILE, size, samples: 4, shadows: true, mid: [x, world.stand(n(3) as u8, x, z) + n(6) * TILE + 900.0, z], seconds: std::env::var("RSCT_TIME").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0), shade: std::env::var("RSCT_SHADE").ok().and_then(|v| v.parse().ok()).unwrap_or(28.0) * TILE, idle: std::env::var_os("RSCT_TIME").is_some(), keep: true };
            let t = Instant::now();
            street.try_paint(&gl, &look, [0, 0, size[0] as i32, size[1] as i32], Duration::from_secs(60)).unwrap();
            let first = t.elapsed();
            let img = street.picture.lock().unwrap().take().expect("a picture");
            let t = Instant::now();
            for i in 0..20 {
                street.try_paint(&gl, &Look { yaw: look.yaw + i as f32 * 0.3, seconds: look.seconds + i as f32 / 60.0, keep: false, ..look.clone() }, [0, 0, size[0] as i32, size[1] as i32], Duration::from_secs(1)).unwrap();
                unsafe { gl.finish() };
            }
            println!("{}: read {read:?}, first picture {first:?}, others {:?}, sky {:?} {}", v[0], t.elapsed() / 20, air.sky, sky.is_some());
            if let Some(out) = std::env::var_os("RSCT_OUT") {
                std::fs::write(std::path::Path::new(&out).join(format!("{}.png", v[0])), img.png().unwrap()).unwrap();
            }
            let (lo, hi) = img.px.chunks_exact(4).fold((255, 0), |(l, h), p| (l.min(p[1]), h.max(p[1])));
            println!("  brightness {lo} to {hi}");
            assert!(hi - lo > 60, "{} is empty", v[0]);
        }
    }
}
