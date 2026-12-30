//! Music and sound effects: joining chunks, decoding, writing files, playing.
use crate::core::Reader;
use anyhow::{Context, Result, anyhow, ensure};
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

/// One piece of a track: the data itself or the file that holds it.
pub enum Chunk {
    Here(Vec<u8>),
    File(u32),
}

/// Reads a `JAGA` file: a list of Ogg Vorbis pieces of which the first is included.
pub fn jaga(d: &[u8]) -> Result<Vec<Chunk>> {
    let mut r = Reader::new(d);
    ensure!(r.take(4)? == b"JAGA", "not a sound file");
    r.take(16)?;
    let n = r.u32()? as usize;
    ensure!(n * 8 <= r.remaining(), "sound file is cut off");
    let mut list = Vec::new();
    for _ in 0..n {
        list.push((r.u32()? as usize, r.u32()?));
    }
    let mut out = Vec::new();
    for (i, (len, id)) in list.into_iter().enumerate() {
        // Included pieces have file number 0.
        if i == 0 || id == 0 {
            let len = if i == 0 && len == 0 { r.remaining() } else { len.min(r.remaining()) };
            out.push(Chunk::Here(r.take(len)?.to_vec()));
        } else {
            out.push(Chunk::File(id));
        }
    }
    Ok(out)
}

/// Decoded sound, interleaved 16 bit samples.
#[derive(Clone, Default)]
pub struct Pcm {
    pub rate: u32,
    pub channels: u16,
    pub samples: Vec<i16>,
}
impl Pcm {
    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels.max(1) as usize
    }
    pub fn seconds(&self) -> f32 {
        self.frames() as f32 / self.rate.max(1) as f32
    }
}

pub fn decode(pieces: &[Vec<u8>]) -> Result<Pcm> {
    let mut out = Pcm::default();
    for (i, p) in pieces.iter().enumerate() {
        let mut s = lewton::inside_ogg::OggStreamReader::new(Cursor::new(p)).with_context(|| format!("piece {i}"))?;
        let (rate, ch) = (s.ident_hdr.audio_sample_rate, s.ident_hdr.audio_channels as u16);
        if i == 0 {
            (out.rate, out.channels) = (rate, ch);
        }
        ensure!((rate, ch) == (out.rate, out.channels), "pieces with different sound formats");
        while let Some(x) = s.read_dec_packet_itl().with_context(|| format!("piece {i}"))? {
            out.samples.extend(x);
        }
    }
    ensure!(out.rate > 0 && out.channels > 0, "no sound in this file");
    Ok(out)
}

type Tags<'a> = &'a [(&'a str, &'a str)];

fn comments(tags: Tags) -> Vec<u8> {
    let mut v = Vec::new();
    let mut put = |s: &str| {
        v.extend((s.len() as u32).to_le_bytes());
        v.extend(s.as_bytes());
    };
    put("RuneScape Cache Studio");
    let mut list = Vec::new();
    std::mem::swap(&mut list, &mut v);
    list.extend((tags.len() as u32).to_le_bytes());
    for (k, t) in tags {
        let s = format!("{k}={t}");
        list.extend((s.len() as u32).to_le_bytes());
        list.extend(s.as_bytes());
    }
    list
}

/// One plain Ogg Vorbis stream. A sound that is a single file keeps its original data and only
/// gets tags. Music comes in separately encoded pieces of about four seconds with padding at the
/// ends; those are decoded and encoded again, slightly above the original quality, because
/// a chain of original pieces confuses seeking and track length in many players.
pub fn write_ogg(pieces: &[Vec<u8>], tags: Tags) -> Result<Vec<u8>> {
    match pieces {
        [one] => retag(one, tags),
        _ => encode_ogg(&decode(pieces)?, tags),
    }
}

fn retag(piece: &[u8], tags: Tags) -> Result<Vec<u8>> {
    use ogg::writing::PacketWriteEndInfo::*;
    let mut out = Vec::new();
    let mut w = ogg::PacketWriter::new(&mut out);
    let mut r = ogg::PacketReader::new(Cursor::new(piece));
    let mut i = 0;
    while let Some(k) = r.read_packet()? {
        let end = if k.last_in_stream() {
            EndStream
        } else if k.last_in_page() {
            EndPage
        } else {
            NormalPacket
        };
        let pos = k.absgp_page();
        let data = if i == 1 { [&b"\x03vorbis"[..], &comments(tags), &[1]].concat() } else { k.data };
        w.write_packet(data, 1, end, pos)?;
        i += 1;
    }
    drop(w);
    Ok(out)
}

#[cfg(target_arch = "wasm32")]
fn encode_ogg(_: &Pcm, _: Tags) -> Result<Vec<u8>> {
    anyhow::bail!("the website cannot write OGG yet, choose FLAC or WAV")
}
#[cfg(not(target_arch = "wasm32"))]
fn encode_ogg(p: &Pcm, tags: Tags) -> Result<Vec<u8>> {
    use vorbis_rs::{VorbisBitrateManagementStrategy::QualityVbr, VorbisEncoderBuilder};
    let (rate, ch) = (p.rate.try_into()?, u8::try_from(p.channels)?.try_into()?);
    let mut e = VorbisEncoderBuilder::new_with_serial(rate, ch, Vec::new(), 1)
        .comment_tags(tags.iter().copied())?
        .bitrate_management_strategy(QualityVbr { target_quality: 0.7 })
        .build()?;
    let n = p.channels as usize;
    for block in p.samples.chunks(n * 4096) {
        let split: Vec<Vec<f32>> = (0..n).map(|c| block.iter().skip(c).step_by(n).map(|s| *s as f32 / 32768.0).collect()).collect();
        e.encode_audio_block(&split)?;
    }
    Ok(e.finish()?)
}

pub fn write_wav(p: &Pcm) -> Vec<u8> {
    let n = (p.samples.len() * 2) as u32;
    let mut v = Vec::with_capacity(n as usize + 44);
    v.extend(b"RIFF");
    v.extend((n + 36).to_le_bytes());
    v.extend(b"WAVEfmt \x10\0\0\0\x01\0");
    v.extend(p.channels.to_le_bytes());
    v.extend(p.rate.to_le_bytes());
    v.extend((p.rate * p.channels as u32 * 2).to_le_bytes());
    v.extend((p.channels * 2).to_le_bytes());
    v.extend(b"\x10\0data");
    v.extend(n.to_le_bytes());
    v.extend(p.samples.iter().flat_map(|s| s.to_le_bytes()));
    v
}

pub fn write_flac(p: &Pcm, tags: Tags) -> Result<Vec<u8>> {
    use flacenc::{bitsink::ByteSink, component::BitRepr, error::Verify};
    let s: Vec<i32> = p.samples.iter().map(|s| *s as i32).collect();
    let cfg = flacenc::config::Encoder::default().into_verified().map_err(|e| anyhow!("flac: {e:?}"))?;
    let src = flacenc::source::MemSource::from_samples(&s, p.channels as usize, 16, p.rate as usize);
    let st = flacenc::encode_with_fixed_block_size(&cfg, src, cfg.block_size).map_err(|e| anyhow!("flac: {e:?}"))?;
    let mut sink = ByteSink::new();
    st.write(&mut sink).map_err(|e| anyhow!("flac: {e:?}"))?;
    let d = sink.as_slice();
    // Add a tag block after the stream info block (4 + 4 + 34 bytes).
    ensure!(d.len() > 42 && d[4] & 0x7f == 0, "flac: unexpected header");
    let c = comments(tags);
    let mut out = Vec::with_capacity(d.len() + c.len() + 4);
    out.extend(&d[..4]);
    out.push(0);
    out.extend(&d[5..42]);
    out.push(4 | (d[4] & 0x80));
    out.extend(&(c.len() as u32).to_be_bytes()[1..]);
    out.extend(c);
    out.extend(&d[42..]);
    Ok(out)
}

// ------------------------------------------------------------------ playback

struct Shared {
    pcm: Mutex<Arc<Pcm>>,
    /// Position in source frames, as f64 bits.
    pos: AtomicU64,
    volume: AtomicU32,
    playing: AtomicBool,
    ended: AtomicBool,
    broken: AtomicBool,
    /// Rung when something begins to play.
    #[cfg(target_arch = "wasm32")]
    bell: (Mutex<()>, std::sync::Condvar),
}
/// What fills the output of the browser.
#[cfg(target_arch = "wasm32")]
pub struct Feed(Arc<Shared>);
#[cfg(target_arch = "wasm32")]
impl Feed {
    pub fn fill(&self, out: &mut [f32], rate: u32) {
        self.0.fill(out, 2, rate);
    }
    pub fn playing(&self) -> bool {
        self.0.playing.load(Relaxed)
    }
    pub fn wait(&self) {
        let mut g = self.0.bell.0.lock().unwrap_or_else(|e| e.into_inner());
        while !self.playing() {
            g = self.0.bell.1.wait(g).unwrap_or_else(|e| e.into_inner());
        }
    }
}
/// Also when whoever fills it died.
#[cfg(target_arch = "wasm32")]
impl Drop for Feed {
    fn drop(&mut self) {
        self.0.broken.store(true, Relaxed);
    }
}
pub struct Player {
    shared: Arc<Shared>,
    #[cfg(not(target_arch = "wasm32"))]
    stream: Option<cpal::Stream>,
    #[cfg(target_arch = "wasm32")]
    stream: Option<()>,
    /// The last time another output was looked for.
    tried: Option<crate::sys::Instant>,
}

impl Default for Player {
    fn default() -> Self {
        let shared = Shared {
            pcm: Mutex::new(Arc::new(Pcm::default())),
            pos: AtomicU64::new(0),
            volume: AtomicU32::new(0.6f32.to_bits()),
            playing: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            broken: AtomicBool::new(false),
            #[cfg(target_arch = "wasm32")]
            bell: Default::default(),
        };
        Self { shared: Arc::new(shared), stream: None, tried: None }
    }
}

impl Shared {
    /// Fills one output buffer, resampling as needed.
    fn fill(&self, out: &mut [f32], channels: usize, rate: u32) {
        out.fill(0.0);
        if !self.playing.load(Relaxed) {
            return;
        }
        let pcm = self.pcm.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let (n, ch) = (pcm.frames(), pcm.channels as usize);
        let start = self.pos.load(Relaxed);
        let mut pos = f64::from_bits(start);
        let vol = f32::from_bits(self.volume.load(Relaxed));
        let vol = vol * vol;
        let step = pcm.rate as f64 / rate as f64;
        for frame in out.chunks_mut(channels) {
            let i = pos as usize;
            if i >= n {
                self.playing.store(false, Relaxed);
                self.ended.store(true, Relaxed);
                break;
            }
            let t = (pos - i as f64) as f32;
            let at = |f: usize, c: usize| pcm.samples[f.min(n - 1) * ch + c.min(ch - 1)] as f32 / 32768.0;
            for (c, o) in frame.iter_mut().enumerate().take(2) {
                *o = (at(i, c) * (1.0 - t) + at(i + 1, c) * t) * vol;
            }
            pos += step;
        }
        // Skipped when the user moved the position in the meantime.
        let _ = self.pos.compare_exchange(start, pos.to_bits(), Relaxed, Relaxed);
    }
}

impl Player {
    #[cfg(target_arch = "wasm32")]
    fn open(&mut self) -> Result<()> {
        if self.shared.broken.swap(false, Relaxed) {
            self.stream = None;
            // The next try asks for a new one.
            anyhow::bail!("this browser has no sound output");
        }
        if self.stream.is_none() {
            crate::sys::web::sound(Feed(self.shared.clone()));
            self.stream = Some(());
        }
        Ok(())
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn open(&mut self) -> Result<()> {
        use cpal::traits::*;
        if self.stream.is_some() && !self.shared.broken.load(Relaxed) {
            return Ok(());
        }
        self.stream = None;
        self.shared.broken.store(false, Relaxed);
        let dev = cpal::default_host().default_output_device().ok_or_else(|| anyhow!("no sound output found"))?;
        let cfg = dev.default_output_config().context("sound output")?;
        let (ch, rate) = (cfg.channels() as usize, cfg.sample_rate());
        let sc: cpal::StreamConfig = cfg.config();
        let (s, bad) = (self.shared.clone(), self.shared.clone());
        let on_err = move |e| {
            // A short gap is no reason to begin again.
            if !matches!(e, cpal::StreamError::BufferUnderrun) {
                bad.broken.store(true, Relaxed);
            }
        };
        macro_rules! build {
            ($t:ty, $conv:expr) => {{
                let mut buf = Vec::new();
                dev.build_output_stream(
                    &sc,
                    move |out: &mut [$t], _: &cpal::OutputCallbackInfo| {
                        buf.resize(out.len(), 0f32);
                        s.fill(&mut buf, ch, rate);
                        for (o, x) in out.iter_mut().zip(&buf) {
                            *o = $conv(*x);
                        }
                    },
                    on_err,
                    None,
                )
            }};
        }
        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => build!(f32, |x| x),
            cpal::SampleFormat::I16 => build!(i16, |x: f32| (x * 32767.0) as i16),
            cpal::SampleFormat::I32 => build!(i32, |x: f32| (x as f64 * 2147483647.0) as i32),
            cpal::SampleFormat::U16 => build!(u16, |x: f32| (x * 32767.0 + 32768.0) as u16),
            f => anyhow::bail!("sound output format {f} is not supported"),
        }
        .context("sound output")?;
        stream.play().context("sound output")?;
        self.stream = Some(stream);
        Ok(())
    }
    pub fn play(&mut self, pcm: Arc<Pcm>) -> Result<()> {
        self.open()?;
        self.shared.playing.store(false, Relaxed);
        *self.shared.pcm.lock().unwrap_or_else(|e| e.into_inner()) = pcm;
        self.seek(0.0);
        self.shared.ended.store(false, Relaxed);
        self.start(true);
        Ok(())
    }
    pub fn set_playing(&mut self, on: bool) -> Result<()> {
        if on {
            self.open()?;
            if self.at_end() {
                self.seek(0.0);
            }
        }
        self.start(on);
        Ok(())
    }
    fn start(&self, on: bool) {
        self.shared.playing.store(on, Relaxed);
        #[cfg(target_arch = "wasm32")]
        if on {
            drop(self.shared.bell.0.lock());
            self.shared.bell.1.notify_all();
        }
    }
    pub fn stop(&mut self) {
        self.shared.playing.store(false, Relaxed);
        // The browser keeps its output, which rests by itself.
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.stream = None;
        }
    }
    pub fn playing(&self) -> bool {
        self.shared.playing.load(Relaxed)
    }
    /// True once after a track reached its end.
    pub fn take_ended(&self) -> bool {
        self.shared.ended.swap(false, Relaxed)
    }
    /// Goes on with another output when the one in use went away, such as headphones that were
    /// unplugged. Without any other it stops.
    pub fn mend(&mut self) -> Result<()> {
        if !self.playing() || !self.shared.broken.load(Relaxed) || self.tried.is_some_and(|t| t.elapsed().as_secs() < 1) {
            return Ok(());
        }
        self.tried = Some(crate::sys::Instant::now());
        self.open().inspect_err(|_| self.shared.playing.store(false, Relaxed))
    }
    /// Counted in samples: seconds are too coarse for that in long tracks.
    fn at_end(&self) -> bool {
        let n = self.shared.pcm.lock().unwrap_or_else(|e| e.into_inner()).frames();
        f64::from_bits(self.shared.pos.load(Relaxed)) >= n as f64
    }
    fn rate(&self) -> f64 {
        self.shared.pcm.lock().unwrap_or_else(|e| e.into_inner()).rate.max(1) as f64
    }
    pub fn position(&self) -> f32 {
        (f64::from_bits(self.shared.pos.load(Relaxed)) / self.rate()) as f32
    }
    pub fn length(&self) -> f32 {
        self.shared.pcm.lock().unwrap_or_else(|e| e.into_inner()).seconds()
    }
    pub fn seek(&self, seconds: f32) {
        self.shared.pos.store((seconds.max(0.0) as f64 * self.rate()).to_bits(), Relaxed);
    }
    pub fn set_volume(&self, v: f32) {
        self.shared.volume.store(v.clamp(0.0, 1.0).to_bits(), Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn playback_position_and_end() {
        let p = Player::default();
        let pcm = Pcm { rate: 100, channels: 1, samples: vec![16384; 100] };
        *p.shared.pcm.lock().unwrap() = Arc::new(pcm);
        p.set_volume(1.0);
        p.shared.playing.store(true, Relaxed);
        let mut out = [0f32; 100];
        p.shared.fill(&mut out, 2, 200); // 50 output frames = 25 source frames
        assert!((p.position() - 0.25).abs() < 1e-3 && (out[99] - 0.5).abs() < 1e-3);
        p.seek(0.9);
        p.shared.fill(&mut out, 2, 200);
        assert!(!p.playing() && p.take_ended() && !p.take_ended());
        assert_eq!(out[99], 0.0);
    }
    #[test]
    fn long_tracks_begin_again() {
        // Whatever the length is, a finished track is at its end.
        for n in (16_780_000..16_900_000).step_by(9_973) {
            let p = Player::default();
            *p.shared.pcm.lock().unwrap() = Arc::new(Pcm { rate: 44100, channels: 1, samples: vec![0; n] });
            p.shared.playing.store(true, Relaxed);
            p.shared.pos.store((n as f64 - 3.0).to_bits(), Relaxed);
            assert!(!p.at_end());
            p.shared.fill(&mut [0f32; 32], 2, 48000);
            assert!(p.take_ended() && p.at_end(), "{n}");
        }
    }
    #[test]
    fn wav_header() {
        let w = write_wav(&Pcm { rate: 44100, channels: 2, samples: vec![1, 2, 3, 4] });
        assert_eq!((w.len(), &w[36..40]), (52, &b"data"[..]));
    }
}
