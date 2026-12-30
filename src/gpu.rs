//! Draws the 3D view on the graphics card, with the same picture as `raster`. Everything that
//! can go wrong there (old drivers, no driver at all) ends in an error, and the view goes on
//! with the pictures of `raster`.
use crate::backdrop::{Backdrop, Floor, Sky, TILE};
use crate::model::hsl_to_rgb;
use crate::particles::Sprite;
use crate::raster::{Camera, MipMap, Scene, Surface};
use anyhow::{Result, anyhow, bail};
use eframe::glow::{self, Context, HasContext, PixelUnpackData};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub mod street;

/// One picture, ready for the card. Can be made on any thread.
pub struct Frame {
    scene: Arc<Scene>,
    size: [usize; 2],
    samples: i32,
    cam: Camera,
    /// Places and normals of the corners, six numbers each. Without a movement those of the model.
    verts: Option<Vec<f32>>,
    dots: Vec<f32>,
    runs: Vec<Run>,
    around: Backdrop,
}
/// Particles after each other that are drawn in the same way.
struct Run {
    glow: bool,
    material: Option<i32>,
    first: usize,
    count: usize,
}
/// Numbers for each particle.
const DOT: usize = 18;

impl Frame {
    /// `samples` for each pixel.
    pub fn new(scene: Arc<Scene>, size: [usize; 2], cam: Camera, samples: i32, pose: Option<&[([f32; 3], [f32; 3])]>, sprites: &[Sprite], around: Backdrop) -> Self {
        let verts = pose.map(|p| {
            let rest = scene.model.verts.iter().skip(p.len()).map(|v| (v.pos, v.normal));
            p.iter().copied().take(scene.model.verts.len()).chain(rest).flat_map(|(p, n)| [p[0], p[1], p[2], n[0], n[1], n[2]]).collect()
        });
        let mut dots = vec![];
        let mut runs: Vec<Run> = vec![];
        for (i, d) in scene.dots(size, &cam, sprites).iter().enumerate() {
            let material = d.tex.map(|_| d.material);
            match runs.last_mut() {
                Some(r) if r.glow == d.glow && r.material == material => r.count += 1,
                _ => runs.push(Run { glow: d.glow, material, first: i, count: 1 }),
            }
            for v in [&d.p[..], &d.x, &d.y, &d.tile, &d.colour] {
                dots.extend_from_slice(v);
            }
            dots.push(d.level as f32);
        }
        Self { scene, size, samples, cam, verts, dots, runs, around }
    }
}

/// The longest side of a picture on the card. Some browsers allow little, to hide which card it is.
static SIDE: AtomicUsize = AtomicUsize::new(16384);
pub fn side() -> usize {
    SIDE.load(Ordering::Relaxed)
}
/// The same shape, small enough for the card.
pub fn within(size: [usize; 2]) -> [usize; 2] {
    fit_into(size, side())
}
fn fit_into(size: [usize; 2], most: usize) -> [usize; 2] {
    let long = size[0].max(size[1]);
    if long <= most { size } else { size.map(|v| (v * most / long).max(1)) }
}
/// Sides of a sky that is too fine for the card are made smaller.
fn face(f: &crate::image2d::Img) -> std::borrow::Cow<'_, crate::image2d::Img> {
    if f.w.max(f.h) > side() { std::borrow::Cow::Owned(f.clone().shrink_to(side())) } else { std::borrow::Cow::Borrowed(f) }
}

/// The framebuffer in use. In a browser that is always the screen, and asking would panic.
unsafe fn bound(gl: &Context) -> Option<glow::Framebuffer> {
    if crate::sys::WEB {
        return None;
    }
    unsafe { gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING) }
}

/// The card, shared by all 3D views of the window.
#[derive(Default)]
pub struct Gpu {
    broken: AtomicBool,
    state: Mutex<Option<State>>,
}
impl Gpu {
    /// Nothing when this card or its driver cannot do it, or only pretends to be a card.
    pub fn new(gl: &Context) -> Option<Self> {
        let v = gl.version();
        let most = unsafe { gl.get_parameter_i32(glow::MAX_RENDERBUFFER_SIZE).min(gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE)) };
        SIDE.store(most.max(1024) as usize, Ordering::Relaxed);
        let new = if v.is_embedded { v.major >= 3 } else { (v.major, v.minor) >= (3, 3) };
        let name = unsafe { gl.get_parameter_string(glow::RENDERER) }.to_lowercase();
        let software = ["llvmpipe", "softpipe", "swrast", "swiftshader", "software", "gdi generic", "basic render"].iter().any(|n| name.contains(n));
        (new && !software).then(Self::default)
    }
    /// False after something went wrong.
    pub fn works(&self) -> bool {
        !self.broken.load(Ordering::Relaxed)
    }
    /// Draws into the framebuffer that is bound, at x, y, width and height from below.
    pub fn paint(&self, gl: &Context, f: &Arc<Frame>, place: [i32; 4]) {
        if let Err(e) = self.try_paint(gl, f, place) {
            crate::sys::complain(&format!("The graphics card cannot draw the 3D view, going on without it: {e}"));
            self.broken.store(true, Ordering::Relaxed);
        }
    }
    pub fn try_paint(&self, gl: &Context, f: &Arc<Frame>, place: [i32; 4]) -> Result<()> {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            if s.is_none() {
                *s = Some(State::new(gl)?);
            }
            let s = s.as_mut().ok_or_else(|| anyhow!("not ready"))?;
            let into = bound(gl);
            let scissor = gl.is_enabled(glow::SCISSOR_TEST);
            gl.disable(glow::SCISSOR_TEST);
            let mut done = Ok(());
            if !s.last.as_ref().is_some_and(|l| Arc::ptr_eq(l, f)) {
                done = s.draw(gl, f);
                s.last = done.is_ok().then(|| f.clone());
            }
            // As the window expects it.
            gl.bind_framebuffer(glow::FRAMEBUFFER, into);
            gl.depth_mask(true);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::SAMPLE_ALPHA_TO_COVERAGE);
            if scissor {
                gl.enable(glow::SCISSOR_TEST);
            }
            gl.viewport(place[0], place[1], place[2], place[3]);
            if done.is_ok() {
                done = s.finish(gl, f);
            }
            gl.active_texture(glow::TEXTURE0);
            gl.bind_vertex_array(None);
            gl.use_program(None);
            done
        }
    }
}

type Tex = glow::Texture;
struct State {
    model: Program,
    dots: Program,
    last_step: Program,
    empty: glow::VertexArray,
    dot_vao: glow::VertexArray,
    dot_data: glow::Buffer,
    scenes: Vec<Loaded>,
    textures: HashMap<*const Surface, (Arc<Surface>, Tex)>,
    floor: Option<(Arc<Floor>, Tex)>,
    sky: Option<(Arc<Sky>, Tex)>,
    target: Option<Target>,
    last: Option<Arc<Frame>>,
    max_samples: i32,
}
// The pointers are only names for the surfaces next to them.
unsafe impl Send for State {}

struct Loaded {
    scene: Arc<Scene>,
    vao: glow::VertexArray,
    places: glow::Buffer,
    looks: glow::Buffer,
    index: glow::Buffer,
    /// The places are those of a movement.
    moved: bool,
    parts: Vec<Piece>,
}
struct Piece {
    surface: Option<Arc<Surface>>,
    glass: bool,
    first: i32,
    count: i32,
}
struct Target {
    size: [i32; 2],
    samples: i32,
    many: glow::Framebuffer,
    buffers: [glow::Renderbuffer; 2],
    one: glow::Framebuffer,
    texture: Tex,
}
impl Target {
    /// Somewhere to draw, of this size.
    unsafe fn fit(slot: &mut Option<Self>, gl: &Context, size: [i32; 2], samples: i32) -> Result<()> {
        if slot.as_ref().is_some_and(|t| t.size == size && t.samples == samples) {
            return Ok(());
        }
        unsafe {
            if let Some(t) = slot.take() {
                gl.delete_framebuffer(t.many);
                gl.delete_framebuffer(t.one);
                t.buffers.into_iter().for_each(|b| gl.delete_renderbuffer(b));
                gl.delete_texture(t.texture);
            }
            let many = gl.create_framebuffer().map_err(|e| anyhow!(e))?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(many));
            let mut buffers = vec![];
            for (format, at) in [(glow::RGBA16F, glow::COLOR_ATTACHMENT0), (glow::DEPTH_COMPONENT24, glow::DEPTH_ATTACHMENT)] {
                let b = gl.create_renderbuffer().map_err(|e| anyhow!(e))?;
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(b));
                if samples > 1 {
                    gl.renderbuffer_storage_multisample(glow::RENDERBUFFER, samples, format, size[0], size[1]);
                } else {
                    gl.renderbuffer_storage(glow::RENDERBUFFER, format, size[0], size[1]);
                }
                gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, at, glow::RENDERBUFFER, Some(b));
                buffers.push(b);
            }
            let good = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            let one = gl.create_framebuffer().map_err(|e| anyhow!(e))?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(one));
            let texture = gl.create_texture().map_err(|e| anyhow!(e))?;
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA16F as i32, size[0], size[1], 0, glow::RGBA, glow::HALF_FLOAT, PixelUnpackData::Slice(None));
            for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
            }
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
            let good = good && gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            *slot = Some(Target { size, samples, many, buffers: [buffers[0], buffers[1]], one, texture });
            if !good {
                bail!("no picture of {} x {} with {samples} samples", size[0], size[1]);
            }
        }
        Ok(())
    }
}
struct Program {
    id: glow::Program,
    places: HashMap<&'static str, Option<glow::UniformLocation>>,
}
impl Program {
    unsafe fn new(gl: &Context, vertex: &str, fragment: &str, inputs: &[&str], uniforms: &[&'static str]) -> Result<Self> {
        unsafe {
            let head = if gl.version().is_embedded { "#version 300 es\nprecision highp float;\nprecision highp int;\nprecision highp sampler2D;\nprecision highp sampler2DArray;\n" } else { "#version 330\n" };
            let id = gl.create_program().map_err(|e| anyhow!(e))?;
            let mut shaders = vec![];
            for (kind, text) in [(glow::VERTEX_SHADER, vertex), (glow::FRAGMENT_SHADER, fragment)] {
                let s = gl.create_shader(kind).map_err(|e| anyhow!(e))?;
                gl.shader_source(s, &format!("{head}{text}"));
                gl.compile_shader(s);
                if !gl.get_shader_compile_status(s) {
                    bail!("shader: {}", gl.get_shader_info_log(s));
                }
                gl.attach_shader(id, s);
                shaders.push(s);
            }
            for (i, n) in inputs.iter().enumerate() {
                gl.bind_attrib_location(id, i as u32, n);
            }
            gl.link_program(id);
            if !gl.get_program_link_status(id) {
                bail!("shaders: {}", gl.get_program_info_log(id));
            }
            for s in shaders {
                gl.detach_shader(id, s);
                gl.delete_shader(s);
            }
            Ok(Self { id, places: uniforms.iter().map(|n| (*n, gl.get_uniform_location(id, n))).collect() })
        }
    }
    fn at(&self, name: &str) -> Option<&glow::UniformLocation> {
        self.places.get(name).and_then(|p| p.as_ref())
    }
}

fn bytes(v: &[f32]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), size_of_val(v)) }
}
/// Inputs of a program that lie next to each other in a buffer.
unsafe fn layout(gl: &Context, first: u32, sizes: &[i32], each: u32, offset: usize) {
    let stride = sizes.iter().sum::<i32>() * 4;
    let mut at = offset as i32 * 4;
    for (i, n) in sizes.iter().enumerate() {
        let i = first + i as u32;
        unsafe {
            gl.enable_vertex_attrib_array(i);
            gl.vertex_attrib_pointer_f32(i, *n, glow::FLOAT, false, stride, at);
            gl.vertex_attrib_divisor(i, each);
        }
        at += n * 4;
    }
}
/// A texture with its smaller versions, each width x height x RGBA.
unsafe fn upload<'a>(gl: &Context, levels: impl Iterator<Item = (usize, usize, std::borrow::Cow<'a, [u8]>)>) -> Result<Tex> {
    unsafe {
        let t = gl.create_texture().map_err(|e| anyhow!(e))?;
        gl.bind_texture(glow::TEXTURE_2D, Some(t));
        let mut last = 0;
        // Without the finest ones when they are too large for this card.
        let mut levels = levels.peekable();
        let mut first = levels.next();
        while let Some((w, h, _)) = &first
            && (*w).max(*h) > side()
            && levels.peek().is_some()
        {
            first = levels.next();
        }
        for (i, (w, h, px)) in first.into_iter().chain(levels).enumerate() {
            gl.tex_image_2d(glow::TEXTURE_2D, i as i32, glow::RGBA8 as i32, w as i32, h as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, PixelUnpackData::Slice(Some(&px)));
            last = i as i32;
        }
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, last);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::REPEAT as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::REPEAT as i32);
        Ok(t)
    }
}

/// The six sides of a sky.
unsafe fn cube(gl: &Context, faces: &[crate::image2d::Img; 6]) -> Result<Tex> {
    unsafe {
        let t = cube_room(gl, faces)?;
        (0..6).for_each(|i| cube_side(gl, t, i, &faces[i]));
        Ok(t)
    }
}
/// One of the sides.
unsafe fn cube_side(gl: &Context, t: Tex, i: usize, f: &crate::image2d::Img) {
    let f = face(f);
    unsafe {
        gl.bind_texture(glow::TEXTURE_2D_ARRAY, Some(t));
        gl.tex_sub_image_3d(glow::TEXTURE_2D_ARRAY, 0, 0, 0, i as i32, f.w as i32, f.h as i32, 1, glow::RGBA, glow::UNSIGNED_BYTE, PixelUnpackData::Slice(Some(&f.px)));
    }
}
/// Room for them.
unsafe fn cube_room(gl: &Context, faces: &[crate::image2d::Img; 6]) -> Result<Tex> {
    let one = face(&faces[0]);
    unsafe {
        let t = gl.create_texture().map_err(|e| anyhow!(e))?;
        gl.bind_texture(glow::TEXTURE_2D_ARRAY, Some(t));
        gl.tex_image_3d(glow::TEXTURE_2D_ARRAY, 0, glow::RGBA8 as i32, one.w as i32, one.h as i32, 6, 0, glow::RGBA, glow::UNSIGNED_BYTE, PixelUnpackData::Slice(None));
        for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
            gl.tex_parameter_i32(glow::TEXTURE_2D_ARRAY, k, v as i32);
        }
        Ok(t)
    }
}

impl State {
    unsafe fn new(gl: &Context) -> Result<Self> {
        unsafe {
            Ok(Self {
                model: Program::new(gl, MODEL_VERTEX, MODEL, &["pos", "normal", "uv", "colour"], &["centre", "turn", "dist", "least", "scale", "size", "pan", "textured", "tinted", "see_through", "cutoff", "glass", "cover", "tex"])?,
                dots: Program::new(gl, DOTS_VERTEX, DOTS, &["p", "x", "y", "tile", "tint", "level"], &["size", "least", "textured", "glow", "tex"])?,
                last_step: Program::new(gl, LAST_VERTEX, LAST, &[], &["picture", "floor_tex", "sky_tex", "size", "pan", "scale", "back", "eye", "centre", "ground", "up", "reach", "floor_kind", "floor_colour", "floor_size", "floor_level", "sky_kind", "sky_colour", "grid", "tile"])?,
                empty: gl.create_vertex_array().map_err(|e| anyhow!(e))?,
                dot_vao: gl.create_vertex_array().map_err(|e| anyhow!(e))?,
                dot_data: gl.create_buffer().map_err(|e| anyhow!(e))?,
                scenes: vec![],
                textures: HashMap::new(),
                floor: None,
                sky: None,
                target: None,
                last: None,
                max_samples: gl.get_parameter_i32(glow::MAX_SAMPLES).max(1),
            })
        }
    }
    /// Loads a model, and forgets those from before the last one.
    unsafe fn load(&mut self, gl: &Context, scene: &Arc<Scene>) -> Result<usize> {
        if let Some(i) = self.scenes.iter().position(|s| Arc::ptr_eq(&s.scene, scene)) {
            return Ok(i);
        }
        unsafe {
            while self.scenes.len() > 1 {
                let old = self.scenes.remove(0);
                gl.delete_vertex_array(old.vao);
                [old.places, old.looks, old.index].into_iter().for_each(|b| gl.delete_buffer(b));
            }
            let new = || gl.create_buffer().map_err(|e| anyhow!(e));
            let vao = gl.create_vertex_array().map_err(|e| anyhow!(e))?;
            gl.bind_vertex_array(Some(vao));
            let (places, looks, index) = (new()?, new()?, new()?);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(places));
            layout(gl, 0, &[3, 3], 0, 0);
            let data: Vec<f32> = scene
                .model
                .verts
                .iter()
                .flat_map(|v| {
                    let c = hsl_to_rgb(v.hsl);
                    [v.uv[0], v.uv[1], c[0], c[1], c[2], v.alpha as f32 / 255.0]
                })
                .collect();
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(looks));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(&data), glow::STATIC_DRAW);
            layout(gl, 2, &[2, 4], 0, 0);
            let (mut all, mut parts) = (vec![], vec![]);
            for (_, p, glass) in scene.ordered() {
                parts.push(Piece { surface: scene.surfaces.get(&p.material).cloned(), glass, first: all.len() as i32, count: p.index.len() as i32 / 3 * 3 });
                all.extend_from_slice(&p.index);
            }
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(index));
            gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, std::slice::from_raw_parts(all.as_ptr().cast(), all.len() * 4), glow::STATIC_DRAW);
            self.scenes.push(Loaded { scene: scene.clone(), vao, places, looks, index, moved: true, parts });
            // Textures none of the models needs any more.
            let scenes = &self.scenes;
            self.textures.retain(|_, (s, t)| {
                let used = scenes.iter().any(|l| l.scene.surfaces.values().any(|x| Arc::ptr_eq(x, s)));
                if !used {
                    gl.delete_texture(*t);
                }
                used
            });
        }
        Ok(self.scenes.len() - 1)
    }
    /// Binds the texture of a surface to the first place.
    unsafe fn bind(&mut self, gl: &Context, s: &Arc<Surface>, map: &MipMap) -> Result<()> {
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            if let Some((_, t)) = self.textures.get(&Arc::as_ptr(s)) {
                gl.bind_texture(glow::TEXTURE_2D, Some(*t));
                return Ok(());
            }
            let t = upload(gl, map.0.iter().map(|i| (i.w, i.h, (&i.px[..]).into())))?;
            self.textures.insert(Arc::as_ptr(s), (s.clone(), t));
        }
        Ok(())
    }
    /// Model and particles, on nothing. Alpha holds how much of the background still shows.
    unsafe fn draw(&mut self, gl: &Context, f: &Frame) -> Result<()> {
        let (w, h) = (f.size[0] as f32, f.size[1] as f32);
        let (s, cam) = (&f.scene, &f.cam);
        let least = s.radius * 0.05;
        unsafe {
            while gl.get_error() != glow::NO_ERROR {}
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
            gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
            gl.bind_sampler(0, None);
            let samples = f.samples.clamp(1, self.max_samples);
            Target::fit(&mut self.target, gl, f.size.map(|v| v as i32), samples)?;
            let i = self.load(gl, s)?;
            let target = self.target.as_ref().ok_or_else(|| anyhow!("no target"))?;
            let (many, one) = (target.many, target.one);

            let l = &mut self.scenes[i];
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(l.places));
            if let Some(v) = &f.verts {
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(v), glow::STREAM_DRAW);
                l.moved = true;
            } else if l.moved {
                let v: Vec<f32> = s.model.verts.iter().flat_map(|v| [v.pos[0], v.pos[1], v.pos[2], v.normal[0], v.normal[1], v.normal[2]]).collect();
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(&v), glow::STATIC_DRAW);
                l.moved = false;
            }
            let vao = l.vao;
            let pieces: Vec<_> = l.parts.iter().map(|p| (p.surface.clone(), p.glass, p.first, p.count)).collect();

            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(many));
            gl.viewport(0, 0, f.size[0] as i32, f.size[1] as i32);
            gl.disable(glow::CULL_FACE);
            gl.color_mask(true, true, true, true);
            gl.depth_mask(true);
            gl.clear_color(0.0, 0.0, 0.0, 1.0);
            gl.clear_depth_f32(1.0);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LESS);
            gl.enable(glow::BLEND);
            gl.blend_equation(glow::FUNC_ADD);

            // The same turns as in `Scene::draw`, as columns.
            let (sy, cy) = cam.yaw.sin_cos();
            let (sp, cp) = (-cam.pitch).sin_cos();
            let (sr, cr) = cam.roll.sin_cos();
            let turn = |p: [f32; 3]| {
                let (x, z) = (p[0] * cy + p[2] * sy, p[2] * cy - p[0] * sy);
                let y = p[1] * cp - z * sp;
                [x * cr - y * sr, y * cr + x * sr, z * cp + p[1] * sp]
            };
            let columns = [turn([1., 0., 0.]), turn([0., 1., 0.]), turn([0., 0., 1.])];
            let p = &self.model;
            gl.use_program(Some(p.id));
            gl.uniform_3_f32_slice(p.at("centre"), &s.middle(cam));
            gl.uniform_matrix_3_f32_slice(p.at("turn"), false, columns.as_flattened());
            gl.uniform_1_f32(p.at("dist"), s.radius * 3.6);
            gl.uniform_1_f32(p.at("least"), least);
            gl.uniform_1_f32(p.at("scale"), w.min(h) * 0.5 * 3.4 * cam.zoom);
            gl.uniform_2_f32(p.at("size"), w, h);
            gl.uniform_2_f32_slice(p.at("pan"), &cam.pan);
            gl.uniform_1_i32(p.at("tex"), 0);
            for (surface, glass, first, count) in &pieces {
                let map = surface.as_ref().filter(|_| cam.textures).and_then(|s| Some((s, s.texture.as_ref()?)));
                if let Some((s, map)) = map {
                    self.bind(gl, s, map)?;
                }
                gl.bind_vertex_array(Some(vao));
                let p = &self.model;
                let m = surface.as_ref().map(|s| s.material);
                let cut = m.filter(|m| m.alpha == 1 && map.is_some());
                gl.uniform_1_i32(p.at("textured"), map.is_some() as i32);
                gl.uniform_1_f32(p.at("tinted"), m.map_or(0.0, |m| m.tint));
                gl.uniform_1_i32(p.at("see_through"), m.is_some_and(|m| m.alpha == 2) as i32);
                gl.uniform_1_f32(p.at("cutoff"), cut.map_or(-1.0, |m| m.cutoff as f32 / 255.0));
                let smooth = cut.is_some() && samples > 1 && !glass;
                gl.uniform_1_i32(p.at("cover"), smooth as i32);
                let draw = |pass: i32| {
                    gl.uniform_1_i32(p.at("glass"), pass);
                    gl.draw_elements(glow::TRIANGLES, *count, glow::UNSIGNED_INT, first * 4);
                };
                if *glass {
                    gl.blend_func_separate(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA, glow::ZERO, glow::ONE_MINUS_SRC_ALPHA);
                    // Only what is more than half solid hides things behind it.
                    draw(1);
                    gl.depth_mask(false);
                    draw(2);
                    gl.depth_mask(true);
                } else {
                    // The share of samples follows from alpha, and what is there is solid.
                    gl.blend_func_separate(glow::ONE, glow::ZERO, glow::ZERO, glow::ZERO);
                    if smooth {
                        gl.enable(glow::SAMPLE_ALPHA_TO_COVERAGE);
                    }
                    draw(0);
                    gl.disable(glow::SAMPLE_ALPHA_TO_COVERAGE);
                }
            }

            if !f.runs.is_empty() {
                gl.depth_mask(false);
                gl.bind_vertex_array(Some(self.dot_vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.dot_data));
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(&f.dots), glow::STREAM_DRAW);
                let p = &self.dots;
                gl.use_program(Some(p.id));
                gl.uniform_2_f32(p.at("size"), w, h);
                gl.uniform_1_f32(p.at("least"), least);
                gl.uniform_1_i32(p.at("tex"), 0);
                let mut bound = None;
                for r in &f.runs {
                    if bound != Some(r.material) {
                        bound = Some(r.material);
                        let surface = r.material.and_then(|m| s.surfaces.get(&m));
                        let map = surface.and_then(|s| Some((s, s.texture.as_ref()?)));
                        if let Some((s, map)) = map {
                            self.bind(gl, s, map)?;
                        }
                        gl.uniform_1_i32(self.dots.at("textured"), map.is_some() as i32);
                    }
                    gl.blend_func_separate(glow::ONE, if r.glow { glow::ONE } else { glow::ONE_MINUS_SRC_ALPHA }, glow::ZERO, glow::ONE_MINUS_SRC_ALPHA);
                    gl.uniform_1_i32(self.dots.at("glow"), r.glow as i32);
                    layout(gl, 0, &[3, 3, 3, 4, 4, 1], 1, r.first * DOT);
                    gl.draw_arrays_instanced(glow::TRIANGLE_STRIP, 0, 4, r.count as i32);
                }
                gl.depth_mask(true);
            }
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(many));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(one));
            let [w, h] = f.size.map(|v| v as i32);
            gl.blit_framebuffer(0, 0, w, h, 0, 0, w, h, glow::COLOR_BUFFER_BIT, glow::NEAREST);
            match gl.get_error() {
                glow::NO_ERROR => Ok(()),
                e => Err(anyhow!("OpenGL error {e:#x}")),
            }
        }
    }

    /// Lays the picture over floor and sky, and all of it over the window.
    unsafe fn finish(&mut self, gl: &Context, f: &Frame) -> Result<()> {
        let (s, cam, b) = (&f.scene, &f.cam, &f.around);
        let (w, h) = (f.size[0] as f32, f.size[1] as f32);
        unsafe {
            gl.bind_sampler(0, None);
            gl.active_texture(glow::TEXTURE1);
            if let Some(floor) = &b.floor
                && let Floor::Texture(map, _) = &**floor
            {
                match &self.floor {
                    Some((l, t)) if Arc::ptr_eq(l, floor) => gl.bind_texture(glow::TEXTURE_2D, Some(*t)),
                    old => {
                        if let Some((_, t)) = old {
                            gl.delete_texture(*t);
                        }
                        let levels = map.iter().map(|t| (t.w, t.h, t.px.iter().flat_map(|p| [p[0] as u8, p[1] as u8, p[2] as u8, 255]).collect::<Vec<u8>>().into()));
                        self.floor = Some((floor.clone(), upload(gl, levels)?));
                    }
                }
            }
            gl.active_texture(glow::TEXTURE2);
            if let Some(sky) = &b.sky
                && let Sky::Cube(faces) = &**sky
            {
                match &self.sky {
                    Some((l, t)) if Arc::ptr_eq(l, sky) => gl.bind_texture(glow::TEXTURE_2D_ARRAY, Some(*t)),
                    old => {
                        if let Some((_, t)) = old {
                            gl.delete_texture(*t);
                        }
                        let t = cube(gl, faces)?;
                        self.sky = Some((sky.clone(), t));
                    }
                }
            }
            let (sy, cy) = cam.yaw.sin_cos();
            let (sp, cp) = (-cam.pitch).sin_cos();
            let (sr, cr) = cam.roll.sin_cos();
            let back = |[x, y, z]: [f32; 3]| {
                let (x, y) = (x * cr + y * sr, y * cr - x * sr);
                let (y, z) = (y * cp + z * sp, z * cp - y * sp);
                [x * cy - z * sy, y, x * sy + z * cy]
            };
            let eye = back([0.0, 0.0, -s.radius * 3.6]);
            let middle = s.middle(cam);
            let eye: [f32; 3] = std::array::from_fn(|i| eye[i] + middle[i]);
            let columns = [back([1., 0., 0.]), back([0., 1., 0.]), back([0., 0., 1.])];
            let reach = b.reach(s, cam);
            let grid = b.floor.as_ref().map_or((128.0, 0.7), |f| if f.brightness() > 95.0 { (10.0, 0.6) } else { (235.0, 0.5) });
            let plain = |c: &[u8; 3]| c.map(|v| v as f32 / 255.0);
            let (floor, colour, size, level) = match b.floor.as_deref() {
                None => (0, [0.0; 3], 1.0, [1.0, 0.0]),
                Some(Floor::Plain(c)) => (1, plain(c), 1.0, [1.0, 0.0]),
                Some(Floor::Texture(m, size)) => (2, [0.0; 3], *size, [m[0].w as f32, (m.len() - 1) as f32]),
            };
            let (sky, sky_colour) = match b.sky.as_deref() {
                None => (0, [0.0; 3]),
                Some(Sky::Plain(c)) => (1, plain(c)),
                Some(Sky::Cube(_)) => (2, [0.0; 3]),
            };
            let p = &self.last_step;
            gl.use_program(Some(p.id));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, self.target.as_ref().map(|t| t.texture));
            for (i, n) in ["picture", "floor_tex", "sky_tex"].into_iter().enumerate() {
                gl.uniform_1_i32(p.at(n), i as i32);
            }
            gl.uniform_2_f32(p.at("size"), w, h);
            gl.uniform_2_f32_slice(p.at("pan"), &cam.pan);
            gl.uniform_1_f32(p.at("scale"), w.min(h) * 0.5 * 3.4 * cam.zoom);
            gl.uniform_matrix_3_f32_slice(p.at("back"), false, columns.as_flattened());
            gl.uniform_3_f32_slice(p.at("eye"), &eye);
            gl.uniform_3_f32_slice(p.at("centre"), &middle);
            gl.uniform_2_f32_slice(p.at("ground"), &cam.ground);
            gl.uniform_1_f32(p.at("up"), eye[1] - s.floor);
            gl.uniform_2_f32(p.at("reach"), reach.0, reach.1);
            gl.uniform_1_i32(p.at("floor_kind"), floor);
            gl.uniform_3_f32_slice(p.at("floor_colour"), &colour);
            gl.uniform_1_f32(p.at("floor_size"), size);
            gl.uniform_2_f32_slice(p.at("floor_level"), &level);
            gl.uniform_1_i32(p.at("sky_kind"), sky);
            gl.uniform_3_f32_slice(p.at("sky_colour"), &sky_colour);
            gl.uniform_2_f32(p.at("grid"), grid.0 / 255.0, if b.grid { grid.1 } else { 0.0 });
            gl.uniform_1_f32(p.at("tile"), TILE);
            gl.color_mask(true, true, true, true);
            gl.enable(glow::BLEND);
            gl.blend_equation(glow::FUNC_ADD);
            gl.blend_func_separate(glow::ONE, glow::ONE_MINUS_SRC_ALPHA, glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.bind_vertex_array(Some(self.empty));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            match gl.get_error() {
                glow::NO_ERROR => Ok(()),
                e => Err(anyhow!("OpenGL error {e:#x}")),
            }
        }
    }
}

const MODEL_VERTEX: &str = "
in vec3 pos; in vec3 normal; in vec2 uv; in vec4 colour;
uniform vec3 centre; uniform mat3 turn; uniform float dist, least, scale; uniform vec2 size, pan;
out vec2 at; out vec4 tint; out float shade;
void main() {
    vec3 q = turn * (pos - centre);
    vec3 n = turn * normal;
    // Not limited: the card cuts off what is behind the camera.
    float z = q.z + dist;
    float l = length(n);
    shade = l < 0.01 ? 1.0 : 0.62 + 0.55 * max(dot(n, normalize(vec3(-0.45, 0.75, -0.6))) / l, -0.35);
    // Thin things have a front and a back in the same place: let the front win.
    float near = least * (n.z > 0.0 ? 0.997 : 1.0);
    vec2 p = vec2(q.x, q.y) * scale * 2.0 / size + vec2(pan.x, -pan.y) * 2.0 * z;
    // Depth changes evenly on the screen with 1 / distance; 1 is far away.
    gl_Position = vec4(p, z - 2.0 * near, z);
    at = uv; tint = colour;
}";
const MODEL: &str = "
in vec2 at; in vec4 tint; in float shade;
uniform sampler2D tex; uniform float tinted; uniform int textured, see_through, glass, cover; uniform float cutoff;
out vec4 result;
void main() {
    vec4 c = tint;
    if (textured == 1) {
        vec4 t = texture(tex, at);
        c.rgb = mix(vec3(1.0), c.rgb, tinted) * t.rgb;
        if (cutoff >= 0.0) {
            if (cover == 1) {
                float k = clamp((t.a - cutoff) / max(fwidth(t.a), 0.001) + 0.5, 0.0, 1.0);
                if (k <= 0.0 || tint.a < 0.004) discard;
                c.a = k;
            } else if (t.a < cutoff) discard;
        }
        if (see_through == 1) c.a *= t.a;
    }
    if (glass == 0) {
        if (tint.a < 0.004) discard;
        if (cover == 0) c.a = 1.0;
    } else if (c.a < 0.004 || (glass == 1) != (c.a > 0.5)) discard;
    // The game lights and tone-maps its scenes: lift the mid tones.
    vec3 x = clamp(c.rgb * shade, 0.0, 1.0);
    // Textures are as bright as they should be, only the colours of models are not.
    if (textured == 1) x *= mix(sqrt(sqrt(x)), vec3(1.0), tinted);
    result = vec4(pow(x, vec3(0.8)), c.a);
}";
const DOTS_VERTEX: &str = "
in vec3 p; in vec3 x; in vec3 y; in vec4 tile; in vec4 tint; in float level;
uniform vec2 size; uniform float least;
out vec2 at; flat out vec4 part; flat out vec4 colour; flat out float lod; flat out float wide;
void main() {
    at = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1)) * 2.0 - 1.0;
    vec3 q = p + x * at.x + y * at.y;
    gl_Position = vec4(q.x / size.x * 2.0 - 1.0, 1.0 - q.y / size.y * 2.0, 1.0 - 2.0 * least * q.z, 1.0);
    part = tile; colour = tint; lod = level; wide = max(length(x.xy), 1.0);
}";
const DOTS: &str = "
in vec2 at; flat in vec4 part; flat in vec4 colour; flat in float lod; flat in float wide;
uniform sampler2D tex; uniform int textured, glow;
out vec4 result;
void main() {
    vec4 c = colour;
    if (textured == 1) {
        // Not to the very edge: the next picture of the texture begins there.
        vec2 rim = min(0.5 / vec2(textureSize(tex, int(lod))), part.zw * 0.5);
        vec2 q = part.xy + clamp((vec2(at.x, -at.y) * 0.5 + 0.5) * part.zw, rim, part.zw - rim);
        c *= textureLod(tex, q, lod);
    } else c.a *= clamp((1.0 - length(at)) * wide, 0.0, 1.0);
    if (c.a <= 0.002) discard;
    vec3 light = c.rgb * c.a;
    // For glowing ones: how much of the background they cover follows from their light.
    result = vec4(light, glow == 1 ? min(max(light.r, max(light.g, light.b)), 1.0) : c.a);
}";
const LAST_VERTEX: &str = "
out vec2 at;
void main() {
    at = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    gl_Position = vec4(at * 2.0 - 1.0, 0.0, 1.0);
}";
const LAST: &str = "
in vec2 at;
uniform sampler2D picture, floor_tex; uniform sampler2DArray sky_tex;
uniform vec2 size, pan, ground, reach, floor_level, grid; uniform float scale, up, floor_size, tile;
uniform mat3 back; uniform vec3 eye, centre, floor_colour, sky_colour; uniform int floor_kind, sky_kind;
out vec4 result;
vec4 sky(vec3 d) {
    if (sky_kind == 0) return vec4(0.0);
    if (sky_kind == 1) return vec4(sky_colour, 1.0);
    vec3 a = abs(d);
    vec3 r;
    float n;
    if (a.x >= a.y && a.x >= a.z) { n = d.x < 0.0 ? 1.0 : 0.0; r = vec3(d.x < 0.0 ? d.z : -d.z, d.y, a.x); }
    else if (a.y >= a.z) { n = d.y < 0.0 ? 3.0 : 2.0; r = vec3(d.x, d.y < 0.0 ? d.z : -d.z, a.y); }
    else { n = d.z < 0.0 ? 5.0 : 4.0; r = vec3(d.z < 0.0 ? -d.x : d.x, d.y, a.z); }
    return vec4(textureLod(sky_tex, vec3(vec2(r.x, -r.y) / r.z * 0.5 + 0.5, n), 0.0).rgb, 1.0);
}
void main() {
    vec2 p = vec2(at.x, 1.0 - at.y) * size;
    vec3 d = back * vec3((p.x - size.x * (0.5 + pan.x)) / scale, (size.y * (0.5 + pan.y) - p.y) / scale, 1.0);
    vec4 under = sky(d);
    if ((floor_kind > 0 || grid.y > 0.0) && d.y < -1e-6 && up > 0.0) {
        float t = up / -d.y;
        vec2 g = eye.xz + d.xz * t;
        float fade = 1.0 - clamp((length(g - centre.xz) - reach.x) / (reach.y - reach.x), 0.0, 1.0);
        g += ground;
        if (fade > 0.0) {
            float pixel = t / scale * sqrt(length(d) / -d.y);
            vec4 c = vec4(vec3(grid.x), 0.0);
            if (floor_kind == 1) c = vec4(floor_colour, 1.0);
            if (floor_kind == 2) c = vec4(textureLod(floor_tex, g / floor_size, clamp(log2(max(pixel / floor_size * floor_level.x, 1.0)), 0.0, floor_level.y)).rgb, 1.0);
            // The model stands in the middle of a tile.
            vec2 l = g / tile + 0.5;
            l = abs(l - floor(l + 0.5)) * tile / pixel;
            float k = grid.y * clamp(1.2 - min(l.x, l.y), 0.0, 1.0) * min(tile / pixel / 6.0, 1.0);
            c.rgb = mix(c.rgb, vec3(grid.x), k);
            c.a += (1.0 - c.a) * k;
            c.a *= fade * fade * (3.0 - 2.0 * fade);
            float all = c.a + under.a * (1.0 - c.a);
            if (all > 0.0) under = vec4((c.rgb * c.a + under.rgb * under.a * (1.0 - c.a)) / all, all);
        }
    }
    vec4 m = texture(picture, at);
    float solid = 1.0 - m.a;
    result = vec4(min(m.rgb, vec3(solid)) + under.rgb * under.a * m.a, solid + under.a * m.a);
}";

/// A card without a window, for tests.
#[cfg(all(test, target_os = "linux"))]
pub mod offscreen {
    use super::*;
    use glutin::api::egl::{device::Device, display::Display};
    use glutin::config::{ConfigSurfaceTypes, ConfigTemplateBuilder};
    use glutin::context::{ContextApi, ContextAttributesBuilder, Version};
    use glutin::prelude::*;
    /// The second one must be kept for as long as the first is used.
    pub fn context(size: [i32; 2]) -> Option<(Arc<Context>, Box<dyn std::any::Any>)> {
        for d in Device::query_devices().ok()? {
            let Ok(display) = (unsafe { Display::with_device(&d, None) }) else { continue };
            let Ok(mut configs) = (unsafe { display.find_configs(ConfigTemplateBuilder::new().with_surface_type(ConfigSurfaceTypes::empty()).build()) }) else { continue };
            let Some(c) = configs.next() else { continue };
            let a = ContextAttributesBuilder::new().with_context_api(ContextApi::OpenGl(Some(Version::new(3, 3)))).build(None);
            let Ok(x) = (unsafe { display.create_context(&c, &a) }) else { continue };
            let Ok(x) = x.make_current_surfaceless() else { continue };
            unsafe {
                let gl = Context::from_loader_function_cstr(|s| display.get_proc_address(s));
                let t = gl.create_texture().ok()?;
                gl.bind_texture(glow::TEXTURE_2D, Some(t));
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, size[0], size[1], 0, glow::RGBA, glow::UNSIGNED_BYTE, PixelUnpackData::Slice(None));
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(gl.create_framebuffer().ok()?));
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(t), 0);
                return Some((Arc::new(gl), Box::new(x)));
            }
        }
        None
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::image2d::Img;
    use crate::model::{Material, Model, Part, Vertex};
    use crate::particles::Face;
    /// Solid, cut-out and see-through parts, floor and particles look as in `raster`.
    #[test]
    fn small_cards_get_small_pictures() {
        assert_eq!(fit_into([1920, 1080], 16384), [1920, 1080]);
        assert_eq!(fit_into([2048, 2048], 2048), [2048, 2048]);
        assert_eq!(fit_into([3200, 1800], 2048), [2048, 1152]);
        assert_eq!(fit_into([1, 5000], 2048), [1, 2048]);
    }
    #[test]
    fn same_as_the_processor() {
        const N: usize = 200;
        let Some((gl, _keep)) = offscreen::context([N as i32; 2]) else { return println!("no card here, nothing tested") };
        let square = |z: f32, x: f32, hsl: u16, alpha: u8| {
            [[-60.0, -60.0], [60.0, -60.0], [60.0, 60.0], [-60.0, 60.0]].map(|p| Vertex { pos: [p[0] + x, p[1], z], normal: [0.0, 0.0, -1.0], uv: [p[0] / 60.0, p[1] / 60.0], hsl, alpha, ..Default::default() })
        };
        let verts = [square(0.0, 0.0, 7 << 7 | 63, 255), square(-40.0, 50.0, 43 << 10 | 7 << 7 | 63, 120), square(-20.0, -50.0, 21 << 10 | 7 << 7 | 90, 255)].concat();
        let part = |material, i: u32| Part { material, index: vec![i, i + 1, i + 2, i, i + 2, i + 3] };
        let mut dots = Img::new(64, 64);
        for (i, p) in dots.px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = ((i % 64) as f32 - 31.5, (i / 64) as f32 - 31.5);
            *p = [250, 200, 90, ((24.0 - x.hypot(y)) * 40.0 + 128.0).clamp(0.0, 255.0) as u8];
        }
        let surface = Surface { material: Material { alpha: 1, cutoff: 128, tint: 1.0, ..Default::default() }, texture: Some(MipMap::new(dots)) };
        let model = Model { verts, parts: vec![part(-1, 0), part(-1, 4), part(5, 8)], ..Default::default() };
        let s = Arc::new(Scene::new(model, HashMap::from([(5, Arc::new(surface))])));
        let dot = |x: f32, z: f32, glow| Sprite { pos: [x, 30.0, z], size: [50.0, 50.0], angle: 0.4, colour: [0.2, 0.5, 1.0, 0.7], material: -1, face: Face::Camera, glow, sort: [x, 30.0, z], tile: [0.0, 0.0, 1.0, 1.0] };
        let sprites = [dot(0.0, -60.0, true), dot(-20.0, -50.0, false), dot(30.0, 30.0, true)];
        let card = Gpu::default();
        for floor in [None, Some(Arc::new(Floor::Plain([90, 140, 60])))] {
            // The second time on its way over the ground.
            let gone = if floor.is_some() { [70.0, 130.0] } else { [0.0; 2] };
            let cam = Camera { yaw: 0.3, pitch: 0.3, pan: [0.05, -0.1], ground: gone, aim: gone.map(|v| v * -0.3), wide: floor.is_some(), ..Default::default() };
            let around = Backdrop { grid: floor.is_some(), floor, sky: None };
            let f = Arc::new(Frame::new(s.clone(), [N; 2], cam, 4, None, &sprites, around.clone()));
            let mut a = Img::new(N, N);
            unsafe {
                gl.clear_color(0.0, 0.0, 0.0, 0.0);
                gl.clear(glow::COLOR_BUFFER_BIT);
                card.try_paint(&gl, &f, [0, 0, N as i32, N as i32]).unwrap();
                gl.read_pixels(0, 0, N as i32, N as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut a.px)));
            }
            let mut b = s.render_posed(N, N, &cam, 2, None, &sprites);
            around.paint(&mut b, &s, &cam);
            assert!(b.px.as_chunks::<4>().0.iter().filter(|p| p[3] > 200).count() > N * N / 8);
            let far = (0..N * N).filter(|i| {
                let (p, q) = (&a.px[((N - 1 - i / N) * N + i % N) * 4..][..4], &b.px[i * 4..][..4]);
                (0..3).any(|c| (p[c] as i32 - q[c] as i32 * q[3] as i32 / 255).abs() > 12) || p[3].abs_diff(q[3]) > 12
            });
            let far = far.count();
            assert!(far < N * N / 40, "{far} of {} pixels differ", N * N);
        }
    }
}
