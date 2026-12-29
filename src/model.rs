//! 3D models and materials.
use crate::core::Reader;
use crate::particles::Emitter;
use anyhow::{Result, bail, ensure};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    /// Jagex packed HSL colour.
    pub hsl: u16,
    pub alpha: u8,
    /// Bone group for classic animations plus one; 0 never moves.
    pub bone: u16,
    /// Bones and their weights (together 255) for skeletal animations.
    pub skin: [(u16, u8); 4],
}
#[derive(Clone, Debug, Default)]
pub struct Part {
    /// Material number, or -1 for plain vertex colours.
    pub material: i32,
    pub index: Vec<u32>,
}
#[derive(Clone, Debug, Default)]
pub struct Model {
    pub verts: Vec<Vertex>,
    pub parts: Vec<Part>,
    pub emitters: Vec<Emitter>,
    /// Part of the world, not a character or an item: some materials look different on those.
    pub scenery: bool,
}

fn half(v: u16) -> f32 {
    let sign = if v & 0x8000 != 0 { -1.0 } else { 1.0 };
    let (e, m) = ((v >> 10 & 31) as i32, (v & 1023) as f32);
    sign * match e {
        0 => m * 2f32.powi(-24),
        31 => 0.0,
        e => (1.0 + m / 1024.0) * 2f32.powi(e - 15),
    }
}

/// Reads `left` parts (returned last first), or None if they do not end `tail` bytes before the end.
fn read_parts(r: &Reader, left: u8, verts: usize, tail: usize, tries: &mut u32) -> Option<Vec<Option<Part>>> {
    if left == 0 {
        return (r.remaining() == tail).then(Vec::new);
    }
    let mut r = r.clone();
    let flags = r.u8().ok()?;
    r.u32().ok()?;
    let material = r.u16le().ok()? as i32 - 1;
    r.u8().ok()?;
    let mut count = r.u16le().ok()? as usize;
    let width = if verts <= 0xffff { 2 } else { 4 };
    while count * width <= r.remaining() && *tries > 0 {
        *tries -= 1;
        let mut next = r.clone();
        let raw = next.take(count * width).ok()?;
        if let Some(mut rest) = read_parts(&next, left - 1, verts, tail, tries) {
            let index = if width == 2 {
                raw.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c) as u32).collect()
            } else {
                raw.as_chunks::<4>().0.iter().map(|c| u32::from_be_bytes(*c)).collect()
            };
            rest.push((flags & 16 == 0 && count > 0).then_some(Part { material, index }));
            return Some(rest);
        }
        count += 0x10000;
    }
    None
}

impl Model {
    pub fn parse(d: &[u8]) -> Result<Self> {
        let mut r = Reader::new(d);
        let (format, version) = (r.u8()?, r.u8()?);
        ensure!(format == 2, "model format {format} is not supported");
        r.u8()?;
        let meshes = r.u8()?;
        let extra = r.take(if version >= 5 { 5 } else { 4 })?;
        let tail = extra[1] as usize * 39 + extra[2] as usize * 50 + extra[3] as usize * 18;
        let mut m = Model::default();
        if version > 3 {
            m.read_shared(&mut r, meshes, tail)?;
            if let Some(at) = d.len().checked_sub(tail) {
                m.read_emitters(&mut Reader::new(&d[at + extra[1] as usize * 39..]), extra[2])?;
            }
        } else {
            for _ in 0..meshes {
                m.read_mesh(&mut r)?;
            }
        }
        let n = m.verts.len() as u32;
        for p in &mut m.parts {
            p.index.truncate(p.index.len() / 3 * 3);
            ensure!(p.index.iter().all(|i| *i < n), "model refers to a missing vertex");
        }
        Ok(m)
    }

    fn read_verts(&mut self, r: &mut Reader, n: usize, float_pos: bool) -> Result<usize> {
        let first = self.verts.len();
        let bytes = n * if float_pos { 12 } else { 6 };
        ensure!(bytes <= r.remaining(), "model is cut off");
        self.verts.resize(first + n, Vertex { alpha: 255, ..Default::default() });
        let v = &mut self.verts[first..];
        for x in v.iter_mut() {
            for p in &mut x.pos {
                *p = if float_pos { r.f32()? } else { r.i16le()? as f32 };
            }
        }
        for x in v.iter_mut() {
            for p in &mut x.normal {
                *p = r.i8()? as f32 / 127.0;
            }
        }
        r.take(n * 4)?; // tangents
        for x in v.iter_mut() {
            // The only numbers here with the high byte first.
            x.uv = [half(r.u16()?), half(r.u16()?)];
        }
        Ok(first)
    }

    /// Triangles that let particles loose. Their corners become vertices that nothing draws.
    fn read_emitters(&mut self, r: &mut Reader, n: u8) -> Result<()> {
        for _ in 0..n {
            let kind = r.u16le()? as u32;
            let first = self.verts.len() as u32;
            for _ in 0..3 {
                let pos = [r.u32le()?, r.u32le()?, r.u32le()?].map(f32::from_bits);
                ensure!(pos.iter().all(|p| p.is_finite()), "a particle source without a place");
                let (bone, skin) = (r.u16le()?.wrapping_add(1), r.u16le()?);
                let mut v = Vertex { pos, bone, ..Default::default() };
                v.skin[0] = (skin, if skin == u16::MAX { 0 } else { 255 });
                self.verts.push(v);
            }
            self.emitters.push(Emitter { kind, at: [first, first + 1, first + 2] });
        }
        Ok(())
    }

    fn read_bones(&mut self, r: &mut Reader, first: usize, n: usize) -> Result<()> {
        let mut ids = Reader::new(r.take(n * 2)?);
        for v in self.verts.iter_mut().skip(first).take(n) {
            v.bone = ids.u16le()?.wrapping_add(1);
        }
        Ok(())
    }

    /// Version 4 and up: one vertex list shared by all parts.
    fn read_shared(&mut self, r: &mut Reader, meshes: u8, tail: usize) -> Result<()> {
        let flags = r.u8()?;
        let floats = match r.u8()? {
            0 => false,
            1 => true,
            f => bail!("vertex format {f} is not supported"),
        };
        r.u16le()?;
        let n = r.u32le()? as usize;
        ensure!(n <= r.remaining(), "model is cut off");
        if flags & 1 != 0 {
            self.read_verts(r, n, floats)?;
        }
        if flags & 8 != 0 {
            self.read_bones(r, 0, n)?;
        }
        if flags & 32 != 0 {
            for i in 0..n {
                let k = r.u16le()? as usize;
                let mut ids = Reader::new(r.take(k * 2)?);
                let k2 = r.u16le()? as usize;
                let weights = r.take(k2)?;
                if let Some(v) = self.verts.get_mut(i) {
                    let mut left = 255u8;
                    for (slot, w) in v.skin.iter_mut().zip(weights).take(k) {
                        // A weight of zero means: all that is left.
                        let w = if *w == 0 { left } else { (*w).min(left) };
                        *slot = (ids.u16le()?, w);
                        left -= w;
                    }
                }
            }
        }
        if flags & 1 != 0 {
            for v in &mut self.verts {
                v.hsl = r.u16le()?;
            }
            for v in &mut self.verts {
                v.alpha = r.u8()?;
            }
        }
        if flags & 4 != 0 {
            r.take(n * 2)?;
        }
        // The 16 bit length of a part overflows in very large models. Only a reading that ends
        // exactly at the closing blocks is right, so try the longer lengths until one does.
        let mut tries = 2000;
        let parts = match read_parts(r, meshes, n, tail, &mut tries) {
            Some(p) => p,
            None => bail!("the parts of this model do not fit together"),
        };
        self.parts.extend(parts.into_iter().rev().flatten());
        Ok(())
    }

    /// Version 3 and below: every part has its own vertices and per-face colours.
    fn read_mesh(&mut self, r: &mut Reader) -> Result<()> {
        let flags = r.u8()?;
        r.u32()?;
        let material = r.u16le()? as i32 - 1;
        let faces = r.u16le()? as usize;
        let mut colours = vec![];
        if flags & 1 != 0 {
            for _ in 0..faces {
                colours.push(r.u16le()?);
            }
        }
        let alphas = if flags & 2 != 0 { r.take(faces)? } else { &[] };
        if flags & 4 != 0 {
            r.take(faces * 2)?;
        }
        let mut index = vec![];
        for lod in 0..r.u8()? {
            let n = r.u16le()? as usize;
            let raw = r.take(n * 2)?;
            if lod == 0 {
                index = raw.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c) as u32).collect();
            }
        }
        if flags & 1 == 0 {
            return Ok(());
        }
        let n = r.u16le()? as usize;
        let first = self.read_verts(r, n, false)?;
        if flags & 8 != 0 {
            self.read_bones(r, first, n)?;
        }
        if flags & 32 != 0 {
            let k = r.u32le()? as usize;
            let mut ids = Reader::new(r.take(k.saturating_mul(2))?);
            let mut weights = Reader::new(r.take(k)?);
            for v in &mut self.verts[first..] {
                let mut left = 255u8;
                for slot in &mut v.skin {
                    let (id, w) = (ids.u16le()?, weights.u8()?);
                    let real = if w == 0 { left } else { w.min(left) };
                    *slot = (id, real);
                    left -= real;
                    if w == 0 {
                        break;
                    }
                }
            }
        }
        ensure!(index.iter().all(|i| (*i as usize) < n), "model refers to a missing vertex");
        for (f, tri) in index.chunks(3).enumerate() {
            for i in tri {
                let v = &mut self.verts[first + *i as usize];
                v.hsl = colours.get(f).copied().unwrap_or(0);
                v.alpha = alphas.get(f).copied().unwrap_or(255);
            }
        }
        if flags & 16 == 0 {
            index.iter_mut().for_each(|i| *i += first as u32);
            self.parts.push(Part { material, index });
        }
        Ok(())
    }

    /// Puts a part of the same body on. Every part comes with the light it would have alone, which
    /// draws a line where two of them touch, such as between a face and its jaw.
    pub fn join(&mut self, mut o: Model) {
        let (mine, other) = (self.light(), o.light());
        let mut both = std::collections::HashMap::new();
        for (at, a) in &mine {
            // Hard edges are there on purpose, and two sides of a thin sheet have nothing in common.
            let Some((a, b)) = a.as_ref().zip(other.get(at).and_then(Option::as_ref)) else { continue };
            let n: [f32; 3] = std::array::from_fn(|i| (a.0[i] + b.0[i]) / (a.1 + b.1));
            if n.iter().map(|x| x * x).sum::<f32>() > 0.01 {
                both.insert(*at, n);
            }
        }
        for v in self.verts.iter_mut().chain(&mut o.verts) {
            if let Some(n) = both.get(&v.pos.map(f32::to_bits)) {
                v.normal = *n;
            }
        }
        self.merge(o);
    }
    /// The directions of all corners of triangles at each place, added up, and how many there are.
    /// None where they differ.
    fn light(&self) -> std::collections::HashMap<[u32; 3], Option<([f32; 3], f32)>> {
        let mut all = std::collections::HashMap::new();
        for v in self.parts.iter().flat_map(|p| &p.index).map(|i| &self.verts[*i as usize]) {
            let e = all.entry(v.pos.map(f32::to_bits)).or_insert(Some(([0.0; 3], 0.0)));
            if let Some((sum, n)) = e {
                if *n > 0.0 && apart(sum.map(|x| x / *n), v.normal) > 0.001 {
                    *e = None;
                } else {
                    (0..3).for_each(|i| sum[i] += v.normal[i]);
                    *n += 1.0;
                }
            }
        }
        all
    }
    pub fn merge(&mut self, mut o: Model) {
        // Where two parts touch they must move together, or a gap opens: the first one decides.
        let key = |v: &Vertex| v.pos.map(f32::to_bits);
        let seam: std::collections::HashMap<_, _> = self.verts.iter().filter(|v| v.bone > 0).map(|v| (key(v), v.bone)).collect();
        for v in &mut o.verts {
            if let Some(b) = seam.get(&key(v)) {
                v.bone = *b;
            }
        }
        let first = self.verts.len() as u32;
        self.verts.extend(o.verts);
        self.parts.extend(o.parts.into_iter().map(|mut p| {
            p.index.iter_mut().for_each(|i| *i += first);
            p
        }));
        self.emitters.extend(o.emitters.into_iter().map(|e| Emitter { at: e.at.map(|i| i + first), ..e }));
    }
    /// Some worn pieces have corners the game forgot to put into a group. They would stay where
    /// they are while all around them moves, so they go with what they are attached to.
    pub fn join_loose(&mut self) {
        let mut used: Vec<u32> = self.parts.iter().flat_map(|p| &p.index).copied().collect();
        used.sort_unstable();
        used.dedup();
        if used.iter().all(|i| self.verts[*i as usize].bone > 0) {
            return;
        }
        let key = |v: &Vertex| v.pos.map(f32::to_bits);
        loop {
            // The same place in another triangle, or else the nearest corner of its own one.
            let at: std::collections::HashMap<_, _> = used.iter().map(|i| &self.verts[*i as usize]).filter(|v| v.bone > 0).map(|v| (key(v), v.bone)).collect();
            let mut found: std::collections::BTreeMap<u32, (f32, u16)> = used.iter().filter(|i| self.verts[**i as usize].bone == 0).filter_map(|i| Some((*i, (0.0, *at.get(&key(&self.verts[*i as usize]))?)))).collect();
            if found.is_empty() {
                for t in self.parts.iter().flat_map(|p| p.index.as_chunks::<3>().0) {
                    for i in t.iter().filter(|i| self.verts[**i as usize].bone == 0) {
                        for v in t.iter().map(|j| &self.verts[*j as usize]).filter(|v| v.bone > 0) {
                            let d = apart(v.pos, self.verts[*i as usize].pos);
                            let n = found.entry(*i).or_insert((f32::MAX, v.bone));
                            if d < n.0 {
                                *n = (d, v.bone);
                            }
                        }
                    }
                }
            }
            if found.is_empty() {
                break;
            }
            found.into_iter().for_each(|(i, (_, b))| self.verts[i as usize].bone = b);
        }
    }
    /// The same for corners that are attached to nothing: they go with the nearest place of a
    /// body that hangs on the same bone. Those without a bone are meant to stay.
    pub fn join_body(&mut self, body: &Model) {
        let main = |v: &Vertex| v.skin.iter().filter(|s| s.1 > 0).max_by_key(|s| s.1).map(|s| s.0);
        for v in self.verts.iter_mut().filter(|v| v.bone == 0) {
            let Some(bone) = main(v) else { continue };
            let same = body.verts.iter().filter(|b| b.bone > 0 && main(b) == Some(bone));
            if let Some(b) = same.min_by(|a, b| apart(a.pos, v.pos).total_cmp(&apart(b.pos, v.pos))) {
                v.bone = b.bone;
            }
        }
    }
    /// Places that belong to the character as a whole, such as the ground it runs over, stay
    /// where they are instead of going up and down with the hips.
    pub fn free_loose(&mut self) {
        // Neither of these is moved by what people do.
        for v in self.verts.iter_mut().filter(|v| matches!(v.bone, 0 | 181) && v.skin.iter().all(|s| s.1 == 0 || s.0 <= 2)) {
            (v.bone, v.skin) = (0, Default::default());
        }
    }
    pub fn recolour(&mut self, colours: &[(u16, u16)], materials: &[(u16, u16)]) {
        for v in &mut self.verts {
            if let Some(c) = colours.iter().find(|c| c.0 == v.hsl) {
                v.hsl = c.1;
            }
        }
        for p in &mut self.parts {
            if let Some(m) = materials.iter().find(|m| m.0 as i32 == p.material) {
                p.material = m.1 as i32;
            }
        }
        self.hide();
    }
    /// Leaves out what the game does not show.
    pub fn hide(&mut self) {
        self.parts.retain(|p| !HIDDEN.contains(&p.material));
    }
    pub fn triangles(&self) -> usize {
        self.parts.iter().map(|p| p.index.len() / 3).sum()
    }
    /// Smallest and largest corner of everything that is drawn.
    pub fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for i in self.parts.iter().flat_map(|p| &p.index) {
            for a in 0..3 {
                let v = self.verts[*i as usize].pos[a];
                lo[a] = lo[a].min(v);
                hi[a] = hi[a].max(v);
            }
        }
        if lo[0] > hi[0] { ([0.0; 3], [0.0; 3]) } else { (lo, hi) }
    }
}

pub fn hsl_to_rgb(c: u16) -> [f32; 3] {
    let h = (c >> 10 & 63) as f32 / 63.0;
    let s = (c >> 7 & 7) as f32 / 7.0;
    let l = (c & 127) as f32 / 127.0;
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let f = |t: f32| {
        let t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [f(h + 1.0 / 3.0), f(h), f(h - 1.0 / 3.0)]
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Material {
    pub texture: Option<u32>,
    /// How much the colours of the model count, 0 to 1. With 0 the texture has its own.
    pub tint: f32,
    /// Described in the way of older things.
    pub old: bool,
    /// The texture is nothing but white, see [`Self::seen`].
    pub plain: bool,
    /// It shines by itself, whatever falls on it.
    pub glow: bool,
    /// And its light comes on top of what is behind it.
    pub adds: bool,
    /// 0 solid, 1 cut-out, 2 see-through.
    pub alpha: u8,
    pub cutoff: u8,
}

fn apart(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

/// Drawn only without a graphics card, HTML5_ and RUNETEK_HIDE_IN_HARDWARE, or never, INVISIBLE.
const HIDDEN: [i32; 3] = [3709, 4310, 11042];

impl Material {
    /// With what its texture shows.
    pub fn with(mut self, i: &crate::image2d::Img) -> Self {
        self.plain = !i.px.is_empty() && i.px.iter().all(|v| *v > 250);
        self
    }
    /// How much the colours of a model count: water and light of creatures and items are white
    /// all over, and would be nothing without them.
    pub fn seen(&self, scenery: bool) -> f32 {
        if self.old && self.plain && !scenery { 1.0 } else { self.tint }
    }
    pub fn parse(d: &[u8], id: u32) -> Result<Self> {
        let mut r = Reader::new(d);
        if r.u8()? == 0 {
            let mut m = Self::parse_old(&mut r, id)?;
            // Before the mean colour at the end: how much the colours are whitened.
            if let [.., white, _, _] = d {
                m.tint = 1.0 - *white as f32 / 255.0;
            }
            if let [.., effect, _, _, _, _, _, _, _, _, _, _, glow, _, _, _] = d {
                // Lava, fire, magic and skies have the sixth effect.
                m.glow = *effect == 6;
                m.adds = m.glow && *glow == 255 && m.alpha == 2;
            }
            return Ok(m);
        }
        let f = r.u32()?;
        let on = |b: u32| f >> b & 1 != 0;
        let mut texture = None;
        for b in 5..8 {
            if on(b) {
                r.u8()?;
                let t = r.u32()?;
                if b == 5 {
                    texture = Some(t);
                }
            }
        }
        let skip = [(13, 4), (14, 4), (15, 4), (18, 4), (16, 4), (12, 4), (11, 12), (19, 20), (6, 4), (17, 4), (8, 2), (9, 2)];
        // How much the vertex colours count. Mostly given to say that they do not.
        let mut tint = 1.0;
        for (b, n) in skip {
            if on(b) {
                let d = r.take(n)?;
                if b == 14 {
                    tint = f32::from_be_bytes([d[0], d[1], d[2], d[3]]);
                }
            }
        }
        r.take(3)?;
        let alpha = r.u8()?;
        let cutoff = if alpha == 1 { r.u8()? } else { 128 };
        let tint = tint.clamp(0.0, 1.0);
        Ok(Self { texture, tint, old: false, plain: false, glow: false, adds: false, alpha, cutoff })
    }
    fn parse_old(r: &mut Reader, id: u32) -> Result<Self> {
        r.take(3)?;
        if r.u8()? == 16 {
            r.take(3)?;
        }
        let mut own = false;
        loop {
            match r.u8()? {
                0 => break,
                op => {
                    r.u16()?;
                    own |= op == 1;
                }
            }
        }
        let flags = r.u8()?;
        let mut texture = if flags & 17 != 0 { Some(r.u32()?) } else { None };
        if flags & 10 != 0 {
            r.u32()?;
        }
        if own || texture == Some(0) {
            texture = Some(id);
        }
        r.take(1)?;
        let sky = [r.u8()?, r.u8()?, r.u8()?];
        let _ = sky;
        if r.u8()? & 16 != 0 {
            r.take(8)?;
        }
        if r.u8()? == 255 {
            r.take(19)?;
        }
        if flags & 16 != 0 {
            r.u8()?;
        }
        if flags & 2 != 0 {
            r.take(4)?;
        }
        if flags & 1 != 0 && r.u8()? == 2 {
            r.u8()?;
        }
        let alpha = r.u8()?;
        let cutoff = if alpha == 1 { r.u8()? } else { 128 };
        Ok(Self { texture, tint: 1.0, old: true, plain: false, glow: false, adds: false, alpha, cutoff })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tint_of_materials() {
        let of = |flags: u32, tint: &[u8]| {
            let d = [&[1u8][..], &flags.to_be_bytes(), &[1, 0, 0, 0, 7], tint, &[9, 1, 0, 0, 255, 255, 1]].concat();
            let m = Material::parse(&d, 5).unwrap();
            (m.texture, m.tint > 0.5)
        };
        assert_eq!(of(1 << 5, &[]), (Some(7), true));
        assert_eq!(of(1 << 5 | 1 << 14, &0f32.to_be_bytes()), (Some(7), false));
        assert_eq!(of(1 << 5 | 1 << 14, &1f32.to_be_bytes()), (Some(7), true));
        // A wooden fence, dark wood, and plain wood of the older kind.
        let old = |s: &str| Material::parse(&(0..s.len() / 2).map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap()).collect::<Vec<_>>(), 5).unwrap();
        assert_eq!(old("000202000000030000449300004494090020000c3f4000000001000001000000000000000000000100ff0000").tint, 0.0);
        let dark = old("00010100000001000031b0090020000c0001000001000000000000000002000100640c32");
        assert!((dark.tint - 0.608).abs() < 0.001 && dark.old && dark.texture == Some(0x31b0));
        // Green light in a rift, water of magic, and stone.
        let glow = |d: &[u8]| Material::parse(d, 5).map(|m| (m.glow, m.adds)).unwrap();
        assert_eq!(glow(&[0, 0, 0, 0, 0, 0, 9, 0, 0, 63, 151, 0, 0, 63, 152, 9, 0, 32, 0, 13, 1, 1, 0, 0, 1, 6, 1, 0, 0, 0, 0, 0, 0, 2, 0, 1, 0, 0, 0, 123]), (true, false));
        assert_eq!(glow(&[0, 1, 1, 0, 0, 0, 9, 0, 0, 23, 57, 0, 0, 23, 58, 9, 0, 32, 0, 13, 1, 1, 2, 1, 64, 128, 1, 6, 1, 0, 0, 0, 0, 0, 0, 2, 0, 0, 255, 0, 116, 118]), (true, true));
        assert_eq!(glow(&[0, 1, 1, 0, 0, 0, 1, 0, 0, 61, 106, 9, 0, 32, 0, 12, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 1, 0, 0, 0, 74]), (false, false));
        assert_eq!(old("0001010000000100003eba090020000c0001000001000000000000000002000100000069").tint, 1.0);
    }
    #[test]
    fn colours_of_the_model_count_where_the_texture_has_none() {
        let img = |v: u8| crate::image2d::Img { w: 2, h: 1, px: vec![v; 8] };
        let old = Material { old: true, tint: 0.0, ..Default::default() };
        assert_eq!((old.with(&img(90)).seen(false), old.with(&img(90)).seen(true)), (0.0, 0.0));
        assert_eq!((old.with(&img(255)).seen(false), old.with(&img(255)).seen(true)), (1.0, 0.0));
        assert_eq!(Material { old: false, ..old }.with(&img(255)).seen(false), 0.0);
        let part = |material| Part { material, index: vec![0, 0, 0] };
        let mut m = Model { parts: vec![part(-1), part(3709), part(7)], ..Default::default() };
        m.recolour(&[], &[(7, 4310)]);
        assert_eq!(m.parts.iter().map(|p| p.material).collect::<Vec<_>>(), [-1]);
    }
    #[test]
    fn numbers() {
        assert_eq!((half(0x3c00), half(0xc000), half(0)), (1.0, -2.0, 0.0));
        assert_eq!(hsl_to_rgb(127), [1.0; 3]);
        assert_eq!(hsl_to_rgb(0), [0.0; 3]);
        let red = hsl_to_rgb(7 << 7 | 63);
        assert!(red[0] > 0.98 && red[1] < 0.01 && red[2] < 0.01);
    }
}
