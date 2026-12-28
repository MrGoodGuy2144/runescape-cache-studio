//! Sprites and textures.
use crate::core::Reader;
use anyhow::{Result, anyhow, bail, ensure};

/// Straight (not premultiplied) RGBA picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Img {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Img {
    pub fn new(w: usize, h: usize) -> Self {
        Self { w, h, px: vec![0; w * h * 4] }
    }
    pub fn png(&self) -> Result<Vec<u8>> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::write_buffer_with_format(
            &mut out,
            &self.px,
            self.w as u32,
            self.h as u32,
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        )?;
        Ok(out.into_inner())
    }
    /// Material textures carry a repeated border of 32 pixels (at full size) on every side.
    pub fn without_border(self) -> Self {
        for b in [32usize, 16, 8, 4, 2, 1] {
            let ok = |n: usize| n > 2 * b && (n - 2 * b).is_power_of_two() && n - 2 * b >= 2 * b;
            if ok(self.w) && ok(self.h) {
                let mut o = Img::new(self.w - 2 * b, self.h - 2 * b);
                for y in 0..o.h {
                    let from = ((y + b) * self.w + b) * 4;
                    let n = o.w * 4;
                    o.px[y * n..(y + 1) * n].copy_from_slice(&self.px[from..from + n]);
                }
                return o;
            }
        }
        self
    }
    /// One halving step.
    /// Some textures say "see-through" everywhere although their material is solid.
    pub fn opaque(mut self) -> Self {
        self.px.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        self
    }
    pub fn half(&self) -> Self {
        self.clone().shrink_to(self.w.max(self.h) - 1)
    }
    /// Halves the size until it fits, averaging pixels.
    pub fn shrink_to(mut self, max: usize) -> Self {
        while self.w.max(self.h) > max && self.w > 1 && self.h > 1 {
            let (w, h) = (self.w / 2, self.h / 2);
            let mut o = Img::new(w, h);
            for y in 0..h {
                for x in 0..w {
                    let mut s = [0u32; 4];
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let i = ((y * 2 + dy) * self.w + x * 2 + dx) * 4;
                        let a = self.px[i + 3] as u32;
                        for c in 0..3 {
                            s[c] += self.px[i + c] as u32 * a;
                        }
                        s[3] += a;
                    }
                    let i = (y * w + x) * 4;
                    if s[3] > 0 {
                        for c in 0..3 {
                            o.px[i + c] = (s[c] / s[3]) as u8;
                        }
                        o.px[i + 3] = (s[3] / 4) as u8;
                    } else {
                        // Not seen, but mixed into what is next to it when drawn: black would give that a dark edge.
                        for c in 0..3 {
                            let at = |dx, dy| self.px[((y * 2 + dy) * self.w + x * 2 + dx) * 4 + c] as u32;
                            o.px[i + c] = ((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1)) / 4) as u8;
                        }
                    }
                }
            }
            self = o;
        }
        self
    }
}

/// All frames of a sprite file, each on its full canvas.
pub fn sprites(d: &[u8]) -> Result<Vec<Img>> {
    ensure!(d.len() >= 2, "empty sprite");
    let tail = u16::from_be_bytes([d[d.len() - 2], d[d.len() - 1]]);
    let count = (tail & 0x7fff) as usize;
    if tail & 0x8000 != 0 {
        let mut r = Reader::new(d);
        ensure!(r.u8()? == 0, "unknown sprite type");
        let alpha = r.u8()? & 1 != 0;
        let (w, h) = (r.u16()? as usize, r.u16()? as usize);
        let rgb = r.take(w * h * 3)?;
        let a = if alpha { Some(r.take(w * h)?) } else { None };
        let mut img = Img::new(w, h);
        for (i, p) in img.px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            p[..3].copy_from_slice(&rgb[i * 3..i * 3 + 3]);
            p[3] = a.map_or(255, |a| a[i]);
        }
        return Ok(vec![img]);
    }
    let foot = d.len().checked_sub(7 + 8 * count).ok_or_else(|| anyhow!("sprite too short"))?;
    let mut r = Reader { data: d, pos: foot };
    let (cw, ch, colours) = (r.u16()? as usize, r.u16()? as usize, r.u8()? as usize);
    let col = |r: &mut Reader| -> Result<Vec<usize>> { (0..count).map(|_| Ok(r.u16()? as usize)).collect() };
    let (xs, ys, ws, hs) = (col(&mut r)?, col(&mut r)?, col(&mut r)?, col(&mut r)?);
    let start = foot.checked_sub(colours * 3).ok_or_else(|| anyhow!("sprite too short"))?;
    let palette = &d[start..foot];
    let mut r = Reader::new(&d[..start]);
    let mut out = Vec::new();
    for i in 0..count {
        let (w, h) = (ws[i], hs[i]);
        let mut img = Img::new(cw.max(xs[i] + w), ch.max(ys[i] + h));
        if w > 0 && h > 0 {
            let flags = r.u8()?;
            let index = r.take(w * h)?;
            let alpha = if flags & 2 != 0 { Some(r.take(w * h)?) } else { None };
            for y in 0..h {
                for x in 0..w {
                    let at = if flags & 1 != 0 { y + x * h } else { x + y * w };
                    let c = index[at] as usize;
                    if c == 0 {
                        continue;
                    }
                    let rgb = palette.get(c * 3 - 3..c * 3).ok_or_else(|| anyhow!("bad palette index"))?;
                    let o = ((y + ys[i]) * img.w + x + xs[i]) * 4;
                    img.px[o..o + 3].copy_from_slice(rgb);
                    img.px[o + 3] = alpha.map_or(255, |a| a[at]);
                }
            }
        }
        out.push(img);
    }
    Ok(out)
}

fn bc_colours(b: &[u8], punch: bool) -> [[u8; 4]; 4] {
    let c = |v: u16| {
        let (r, g, b) = ((v >> 11) as u32, (v >> 5 & 63) as u32, (v & 31) as u32);
        [(r * 255 / 31) as u8, (g * 255 / 63) as u8, (b * 255 / 31) as u8, 255]
    };
    let (a, z) = (u16::from_le_bytes([b[0], b[1]]), u16::from_le_bytes([b[2], b[3]]));
    let (p, q) = (c(a), c(z));
    let mix = |m: u32, n: u32| {
        let f = |i: usize| ((p[i] as u32 * m + q[i] as u32 * n) / (m + n)) as u8;
        [f(0), f(1), f(2), 255]
    };
    if punch && a <= z { [p, q, mix(1, 1), [0; 4]] } else { [p, q, mix(2, 1), mix(1, 2)] }
}

fn bc_alpha(b: &[u8]) -> [u8; 16] {
    let (a, z) = (b[0] as u32, b[1] as u32);
    let bits = u64::from_le_bytes([b[2], b[3], b[4], b[5], b[6], b[7], 0, 0]);
    std::array::from_fn(|i| {
        let k = (bits >> (3 * i) & 7) as u32;
        (match k {
            0 => a,
            1 => z,
            k if a > z => ((8 - k) * a + (k - 1) * z) / 7,
            6 => 0,
            7 => 255,
            k => ((6 - k) * a + (k - 1) * z) / 5,
        }) as u8
    })
}

/// Decodes a DDS file (DXT1 or DXT5), using the largest stored size that is at most `max`.
pub fn dds(d: &[u8], max: usize) -> Result<Img> {
    ensure!(d.starts_with(b"DDS ") && d.len() >= 128, "not a DDS file");
    let at = |o: usize| u32::from_le_bytes(d[o..o + 4].try_into().unwrap()) as usize;
    let (mut h, mut w, mips) = (at(12), at(16), at(28).max(1));
    ensure!(w > 0 && h > 0 && w <= 16384 && h <= 16384, "bad texture size");
    let block = match &d[84..88] {
        b"DXT1" => 8,
        b"DXT5" => 16,
        f => bail!("texture format {} is not supported", String::from_utf8_lossy(f)),
    };
    let mut pos = 128;
    for m in 0..mips {
        let size = w.div_ceil(4) * h.div_ceil(4) * block;
        if w.max(h) <= max || m + 1 == mips {
            let data = d.get(pos..pos + size).ok_or_else(|| anyhow!("texture too short"))?;
            let mut img = Img::new(w, h);
            for (n, b) in data.chunks_exact(block).enumerate() {
                let (bx, by) = (n % w.div_ceil(4) * 4, n / w.div_ceil(4) * 4);
                let alpha = if block == 16 { Some(bc_alpha(b)) } else { None };
                let c = &b[block - 8..];
                let pal = bc_colours(c, block == 8);
                let bits = u32::from_le_bytes([c[4], c[5], c[6], c[7]]);
                for i in 0..16 {
                    let (x, y) = (bx + i % 4, by + i / 4);
                    if x < w && y < h {
                        let mut p = pal[(bits >> (2 * i) & 3) as usize];
                        if let Some(a) = &alpha {
                            p[3] = a[i];
                        }
                        let o = (y * w + x) * 4;
                        img.px[o..o + 4].copy_from_slice(&p);
                    }
                }
            }
            return Ok(img);
        }
        pos += size;
        w = (w / 2).max(1);
        h = (h / 2).max(1);
    }
    bail!("texture without pictures")
}

/// Decodes a texture file of index 52 (DDS), 53 (PNG) or 54 (raw RGBA).
pub fn texture(d: &[u8], max: usize) -> Result<Img> {
    // Newer files start with one extra count byte.
    for skip in [1usize, 2] {
        let Some(size) = d.get(skip..skip + 4) else { break };
        let size = u32::from_be_bytes(size.try_into().unwrap()) as usize;
        let Some(body) = d.get(skip + 4..) else { break };
        let body = &body[..size.min(body.len())];
        if body.starts_with(b"DDS ") {
            return dds(body, max);
        }
        if body.starts_with(b"\x89PNG") {
            let i = image::load_from_memory_with_format(body, image::ImageFormat::Png)?.to_rgba8();
            return Ok(Img { w: i.width() as usize, h: i.height() as usize, px: i.into_raw() }.shrink_to(max));
        }
    }
    let mut r = Reader::new(d);
    let mips = r.u8()?;
    let (mut w, mut h) = (r.u32()? as usize, r.u32()? as usize);
    ensure!(mips > 0 && w > 0 && h > 0 && w <= 16384 && h <= 16384, "unknown texture format");
    for m in 0..mips {
        let px = r.take(w * h * 4)?;
        if w.max(h) <= max || m + 1 == mips {
            return Ok(Img { w, h, px: px.to_vec() }.shrink_to(max));
        }
        w = (w / 2).max(1);
        h = (h / 2).max(1);
    }
    bail!("texture without pictures")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn indexed_sprite() {
        // 2x2 canvas, one 1x2 frame at (1,0), two palette colours, one transparent pixel.
        let mut d = vec![0u8, 1, 0]; // flags, pixels
        d.extend([10, 20, 30]); // palette
        d.extend([0, 2, 0, 2, 1, 0, 1, 0, 0, 0, 1, 0, 2, 0, 1]);
        let s = sprites(&d).unwrap();
        assert_eq!((s.len(), s[0].w, s[0].h), (1, 2, 2));
        assert_eq!(&s[0].px[4..8], [10, 20, 30, 255]);
        assert_eq!(&s[0].px[12..16], [0; 4]);
        for n in 0..d.len() {
            let _ = sprites(&d[..n]);
        }
        let png = s[0].png().unwrap();
        assert_eq!(image::load_from_memory(&png).unwrap().to_rgba8().into_raw(), s[0].px);
    }
    #[test]
    fn block_compression() {
        // Pure red and blue end points, first pixel index 1.
        let c = bc_colours(&[0, 0xf8, 0x1f, 0], true);
        assert_eq!((c[0], c[1]), ([255, 0, 0, 255], [0, 0, 255, 255]));
        assert_eq!(bc_alpha(&[200, 100, 1, 0, 0, 0, 0, 0])[..2], [100, 200]);
    }
    #[test]
    fn half_keeps_the_colour_of_what_is_not_seen() {
        let mut i = Img::new(4, 2);
        i.px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| *p = [90, 120, 40, 0]);
        i.px[3] = 200;
        let h = i.half();
        assert_eq!((h.w, h.h, h.px), (2, 1, vec![90, 120, 40, 50, 90, 120, 40, 0]));
    }
}
