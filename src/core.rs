//! Low level building blocks: byte reader, containers, reference tables and archives.
use anyhow::{Context, Result, anyhow, bail, ensure};
use std::collections::BTreeMap;
use std::io::Read;

/// Upper limit for one unpacked file, protects against damaged length fields.
const MAX_UNPACKED: usize = 1 << 30;

#[derive(Clone)]
pub struct Reader<'a> {
    pub data: &'a [u8],
    pub pos: usize,
}

macro_rules! be {
    ($name:ident, $t:ty, $n:expr) => {
        pub fn $name(&mut self) -> Result<$t> {
            Ok(<$t>::from_be_bytes(self.take($n)?.try_into().unwrap()))
        }
    };
}
macro_rules! le {
    ($name:ident, $t:ty, $n:expr) => {
        pub fn $name(&mut self) -> Result<$t> {
            Ok(<$t>::from_le_bytes(self.take($n)?.try_into().unwrap()))
        }
    };
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    pub fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }
    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        ensure!(n <= self.remaining(), "unexpected end of data at byte {}", self.pos);
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    be!(u8, u8, 1);
    be!(i8, i8, 1);
    be!(u16, u16, 2);
    be!(i16, i16, 2);
    be!(u32, u32, 4);
    be!(i32, i32, 4);
    be!(f32, f32, 4);
    le!(u16le, u16, 2);
    le!(i16le, i16, 2);
    le!(u32le, u32, 4);
    le!(f32le, f32, 4);
    pub fn u24(&mut self) -> Result<u32> {
        let b = self.take(3)?;
        Ok((b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32)
    }
    /// One byte below 128, otherwise two bytes.
    pub fn var16(&mut self) -> Result<u16> {
        let b = self.u8()?;
        if b < 128 { Ok(b as u16) } else { Ok(((b as u16 & 0x7f) << 8) | self.u8()? as u16) }
    }
    /// Signed version of [`Self::var16`], centred on 64 / 16384.
    pub fn vari16(&mut self) -> Result<i32> {
        let small = self.data.get(self.pos).is_some_and(|b| *b < 128);
        let v = self.var16()? as i32;
        Ok(if small { v - 64 } else { v - 0x4000 })
    }
    /// Two bytes when the top bit is clear, otherwise four bytes.
    pub fn var32(&mut self) -> Result<u32> {
        let hi = self.u16()? as u32;
        if hi & 0x8000 == 0 { Ok(hi) } else { Ok((hi & 0x7fff) << 16 | self.u16()? as u32) }
    }
    /// Zero terminated Windows-1252 text.
    pub fn string(&mut self) -> Result<String> {
        let rest = &self.data[self.pos..];
        let end = rest.iter().position(|b| *b == 0).ok_or_else(|| anyhow!("text without end"))?;
        self.pos += end + 1;
        Ok(cp1252(&rest[..end]))
    }
}

pub fn cp1252(bytes: &[u8]) -> String {
    const HIGH: [char; 32] = [
        '€', '?', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '?', 'Ž', '?', '?', '‘', '’', '“', '”', '•',
        '–', '—', '˜', '™', 'š', '›', 'œ', '?', 'ž', 'Ÿ',
    ];
    bytes.iter().map(|b| if (128..160).contains(b) { HIGH[*b as usize - 128] } else { *b as char }).collect()
}

fn read_exact_size(mut r: impl Read, size: usize) -> Result<Vec<u8>> {
    ensure!(size <= MAX_UNPACKED, "unpacked size {size} is not believable");
    let mut out = Vec::with_capacity(size.min(64 << 20));
    r.by_ref().take(size as u64 + 1).read_to_end(&mut out)?;
    ensure!(out.len() == size, "unpacked to {} bytes, expected {size}", out.len());
    Ok(out)
}

/// Unpacks one stored file. Handles the NXT `ZLB` wrapper and the classic container
/// (none, bzip2, gzip, lzma). Two trailing version bytes, as in the Java cache, are allowed.
pub fn unpack(raw: &[u8]) -> Result<Vec<u8>> {
    let mut r = Reader::new(raw);
    if raw.starts_with(b"ZLB\x01") {
        r.pos = 4;
        let size = r.u32()? as usize;
        return read_exact_size(flate2::read::ZlibDecoder::new(&raw[8..]), size).context("zlib");
    }
    let kind = r.u8()?;
    let packed = r.u32()? as usize;
    if kind == 0 {
        return Ok(r.take(packed)?.to_vec());
    }
    let size = r.u32()? as usize;
    ensure!(size <= MAX_UNPACKED, "unpacked size {size} is not believable");
    let body = r.take(packed)?;
    match kind {
        1 => {
            let whole = (&b"BZh1"[..]).chain(body);
            read_exact_size(bzip2::read::BzDecoder::new(whole), size).context("bzip2")
        }
        2 => read_exact_size(flate2::read::GzDecoder::new(body), size).context("gzip"),
        3 => {
            use lzma_rs::decompress::raw::{LzmaDecoder, LzmaParams, LzmaProperties};
            ensure!(body.len() > 5, "lzma data too short");
            let p = body[0] as u32;
            ensure!(p < 225, "bad lzma properties");
            let props = LzmaProperties { lc: p % 9, lp: p / 9 % 5, pb: p / 45 };
            let dict = u32::from_le_bytes(body[1..5].try_into().unwrap()).max(4096);
            let mut out = Vec::with_capacity(size.min(64 << 20));
            LzmaDecoder::new(LzmaParams::new(props, dict, Some(size as u64)), None)
                .and_then(|mut d| d.decompress(&mut &body[5..], &mut out))
                .map_err(|e| anyhow!("lzma: {e:?}"))?;
            ensure!(out.len() == size, "lzma unpacked to {} bytes, expected {size}", out.len());
            Ok(out)
        }
        k => bail!("unknown compression type {k}"),
    }
}

/// Length of a classic container including its header, or None if the header is incomplete.
pub fn container_len(raw: &[u8]) -> Option<usize> {
    let n = u32::from_be_bytes(raw.get(1..5)?.try_into().ok()?) as usize;
    Some(n + if raw[0] == 0 { 5 } else { 9 })
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct FileInfo {
    pub name_hash: Option<i32>,
    pub crc: u32,
    pub version: u32,
    pub packed: u32,
    pub unpacked: u32,
    pub entries: Vec<u32>,
}

impl FileInfo {
    /// When this file was added or last changed, in seconds since 1970. Old files have a counter instead.
    pub fn date(&self) -> Option<u32> {
        Some(self.version).filter(|v| *v > 1_000_000_000)
    }
}
/// Year, month and day of a moment in seconds since 1970.
pub fn civil(seconds: u32) -> [u32; 3] {
    let leap = |y: u32| y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let (mut d, mut y, mut m) = (seconds / 86400, 1970, 0);
    while d >= 365 + leap(y) as u32 {
        d -= 365 + leap(y) as u32;
        y += 1;
    }
    loop {
        let n = [31, 28 + leap(y) as u32, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][m];
        if d < n {
            return [y, m as u32 + 1, d + 1];
        }
        d -= n;
        m += 1;
    }
}
/// The same to read, such as 9 Dec 2026.
pub fn day(seconds: u32) -> String {
    let [y, m, d] = civil(seconds);
    let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{d} {} {y}", months[m as usize - 1])
}

/// Lists every file of one index.
#[derive(Clone, Debug, Default)]
pub struct RefTable {
    pub version: u32,
    pub files: BTreeMap<u32, FileInfo>,
}

impl RefTable {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let format = r.u8()?;
        ensure!((5..=7).contains(&format), "reference table format {format} is not supported");
        let version = if format >= 6 { r.u32()? } else { 0 };
        let flags = r.u8()?;
        let num = |r: &mut Reader| -> Result<u32> { if format >= 7 { r.var32() } else { Ok(r.u16()? as u32) } };
        let count = num(&mut r)? as usize;
        ensure!(count <= data.len(), "damaged reference table");
        let mut ids = Vec::with_capacity(count);
        let mut id = 0u32;
        for _ in 0..count {
            id = id.wrapping_add(num(&mut r)?);
            ids.push(id);
        }
        let mut f = vec![FileInfo::default(); count];
        if flags & 1 != 0 {
            for x in &mut f {
                x.name_hash = Some(r.i32()?);
            }
        }
        for x in &mut f {
            x.crc = r.u32()?;
        }
        if flags & 8 != 0 {
            r.take(4 * count)?; // checksum of the unpacked data
        }
        if flags & 2 != 0 {
            r.take(64 * count)?; // whirlpool digests
        }
        if flags & 4 != 0 {
            for x in &mut f {
                x.packed = r.u32()?;
                x.unpacked = r.u32()?;
            }
        }
        for x in &mut f {
            x.version = r.u32()?;
        }
        let mut counts = Vec::with_capacity(count);
        for _ in 0..count {
            counts.push(num(&mut r)?);
        }
        for (x, n) in f.iter_mut().zip(counts) {
            let mut e = 0u32;
            for _ in 0..n {
                e = e.wrapping_add(num(&mut r)?);
                x.entries.push(e);
            }
        }
        Ok(Self { version, files: ids.into_iter().zip(f).collect() })
    }
}

/// Splits an archive into its entries. `nxt` picks the header-first layout of the SQLite cache.
pub fn split(data: Vec<u8>, ids: &[u32], nxt: bool) -> Result<Vec<(u32, Vec<u8>)>> {
    if ids.len() <= 1 {
        return Ok(vec![(ids.first().copied().unwrap_or(0), data)]);
    }
    let n = ids.len();
    let mut out: Vec<Vec<u8>> = vec![Vec::new(); n];
    if nxt {
        let mut r = Reader::new(&data);
        let chunks = r.u8()? as usize;
        ensure!(chunks > 0, "archive without chunks");
        let mut offsets = Vec::with_capacity(n * chunks + 1);
        for _ in 0..=n * chunks {
            offsets.push(r.u32()? as usize);
        }
        for (i, w) in offsets.windows(2).enumerate() {
            out[i % n].extend_from_slice(data.get(w[0]..w[1]).ok_or_else(|| anyhow!("damaged archive"))?);
        }
    } else {
        let chunks = *data.last().ok_or_else(|| anyhow!("empty archive"))? as usize;
        ensure!(chunks > 0, "archive without chunks");
        let table = (data.len() - 1).checked_sub(4 * chunks * n).ok_or_else(|| anyhow!("damaged archive"))?;
        let mut sizes = Reader { data: &data, pos: table };
        let mut body = Reader::new(&data[..table]);
        for _ in 0..chunks {
            let mut size = 0i32;
            for o in &mut out {
                size = size.wrapping_add(sizes.i32()?);
                ensure!(size >= 0, "damaged archive");
                o.extend_from_slice(body.take(size as usize)?);
            }
        }
    }
    Ok(ids.iter().copied().zip(out).collect())
}

/// Best guess for a file extension from the first bytes.
pub fn guess_ext(d: &[u8]) -> &'static str {
    const M: &[(&[u8], &str)] = &[
        (b"OggS", "ogg"),
        (b"JAGA", "jaga"),
        (b"\x89PNG", "png"),
        (b"GIF8", "gif"),
        (b"DDS ", "dds"),
        (b"\xabKTX", "ktx"),
        (b"MThd", "mid"),
        (b"RIFF", "wav"),
        (b"\xff\xd8\xff", "jpg"),
        (b"PK\x03\x04", "zip"),
        (b"\x1f\x8b", "gz"),
        (b"OTTO", "otf"),
        (b"\0\x01\0\0\0", "ttf"),
    ];
    M.iter().find(|(m, _)| d.starts_with(m)).map_or("dat", |x| x.1)
}

/// Index numbers used by the tool.
pub mod idx {
    pub const SKELETONS: u8 = 1;
    pub const CONFIG: u8 = 2;
    pub const INTERFACES: u8 = 3;
    pub const MAPS: u8 = 5;
    pub const SPRITES: u8 = 8;
    pub const SOUNDS: u8 = 14;
    pub const OBJECTS: u8 = 16;
    pub const ENUMS: u8 = 17;
    pub const NPCS: u8 = 18;
    pub const ITEMS: u8 = 19;
    pub const ANIMATIONS: u8 = 20;
    pub const EFFECTS: u8 = 21;
    pub const STRUCTS: u8 = 22;
    pub const MATERIALS: u8 = 26;
    pub const PARTICLES: u8 = 27;
    /// The newer kind.
    pub const VFX: u8 = 61;
    pub const MUSIC: u8 = 40;
    pub const WORLD_MAP: u8 = 23;
    pub const MAP_LABELS: u8 = 41;
    pub const MODELS: u8 = 47;
    pub const FRAMES: u8 = 48;
    pub const TEXTURES_DDS: u8 = 52;
    pub const SKELETAL: u8 = 56;
    pub const TEXTURES_RAW: u8 = 54;
    pub const ACHIEVEMENTS: u8 = 57;
    pub const FONTS: u8 = 58;
    pub const VECTOR_FONTS: u8 = 59;
    pub const NAMES: u8 = 67;
}

pub fn index_name(i: u8) -> &'static str {
    match i {
        0 => "Animation frames (old)",
        1 => "Animation skeletons",
        2 => "Game configs",
        3 => "Interfaces",
        5 => "Map squares",
        7 => "Models (old)",
        8 => "Sprites",
        10 => "Binary",
        12 => "Client scripts",
        13 => "Font metrics (old)",
        14 => "Sound effects",
        16 => "Objects",
        17 => "Enums",
        18 => "NPCs",
        19 => "Items",
        20 => "Animations",
        21 => "Visual effects",
        22 => "Structs",
        23 => "World map",
        24 => "Quick chat",
        25 => "Quick chat (global)",
        26 => "Materials",
        27 => "Particles",
        28 => "Defaults",
        29 => "Billboards",
        35 => "Cutscenes (old)",
        40 => "Music",
        41 => "World map labels",
        42 => "World map areas",
        47 => "Models",
        48 => "Animation frames",
        49 => "Database lookup tables",
        52 => "Textures (DDS)",
        53 => "Textures (PNG)",
        54 => "Textures (raw)",
        55 => "Textures (KTX)",
        56 => "Skeletal animations",
        57 => "Achievements",
        58 => "Font metrics",
        59 => "Vector fonts",
        60 => "Interface styles",
        61 => "Particle effects",
        62 => "Animation blending",
        66 => "Cutscenes",
        67 => "Internal names",
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn containers() {
        let text = b"Bronze dagger ".repeat(50);
        let head = |k: u8, body: &[u8]| {
            let mut v = vec![k];
            v.extend((body.len() as u32).to_be_bytes());
            if k > 0 {
                v.extend((text.len() as u32).to_be_bytes());
            }
            v.extend(body);
            v
        };
        assert_eq!(unpack(&head(0, &text)).unwrap(), text);
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
        z.write_all(&text).unwrap();
        let mut v = b"ZLB\x01".to_vec();
        v.extend((text.len() as u32).to_be_bytes());
        v.extend(z.finish().unwrap());
        assert_eq!(unpack(&v).unwrap(), text);
        let mut g = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        g.write_all(&text).unwrap();
        assert_eq!(unpack(&head(2, &g.finish().unwrap())).unwrap(), text);
        let mut b = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
        b.write_all(&text).unwrap();
        assert_eq!(unpack(&head(1, &b.finish().unwrap()[4..])).unwrap(), text);
        // Damaged input must give an error, never a panic.
        for n in 0..v.len() {
            assert!(unpack(&v[..n]).is_err());
        }
        assert!(unpack(&[1, 255, 255, 255, 255, 255, 255, 255, 255, 0]).is_err());
    }

    #[test]
    fn archives() {
        let want = vec![(3, b"ab".to_vec()), (9, b"cde".to_vec())];
        let old = [&b"abcde"[..], &2i32.to_be_bytes(), &1i32.to_be_bytes(), &[1]].concat();
        assert_eq!(split(old, &[3, 9], false).unwrap(), want);
        let new = [&[1][..], &13u32.to_be_bytes(), &15u32.to_be_bytes(), &18u32.to_be_bytes(), b"abcde"].concat();
        assert_eq!(split(new, &[3, 9], true).unwrap(), want);
        assert!(split(vec![1, 0, 0], &[1, 2], true).is_err());
        assert!(split(vec![9], &[1, 2], false).is_err());
    }
}
