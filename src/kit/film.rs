//! Saves a scene as a film.
use crate::export::{GifQuality, GifWriter, delay};
use crate::image2d::Img;
use crate::palette::Palette;
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use crate::sys::thread::JoinHandle;
use crate::sys::Instant;
use std::time::{Duration, SystemTime};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Mp4,
    Gif,
}
impl Kind {
    pub fn ext(self) -> &'static str {
        match self {
            Kind::Mp4 => "mp4",
            Kind::Gif => "gif",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilmLook {
    pub kind: Kind,
    pub size: [u32; 2],
    pub fps: u32,
    /// 0 is a small file, 1 is normal and 2 is the best.
    pub quality: u8,
}
impl Default for FilmLook {
    fn default() -> Self {
        Self { kind: Kind::Mp4, size: [1920, 1080], fps: 60, quality: 1 }
    }
}

/// How many pictures may wait to be written. Large ones have 33 MB each.
const WAITING: usize = 3;
/// When nothing at all happens for this long, ffmpeg is taken for dead.
const PATIENCE: Duration = Duration::from_secs(120);

/// Where ffmpeg is, if it is installed. Looks at the disk every time.
pub fn ffmpeg() -> Option<PathBuf> {
    program("ffmpeg")
}
fn program(name: &str) -> Option<PathBuf> {
    let name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let path = std::env::var_os("PATH").unwrap_or_default();
    // Programs that are not started from a terminal get a short list on a Mac.
    let more = if cfg!(target_os = "macos") { &["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"][..] } else { &[] };
    std::env::split_paths(&path).chain(more.iter().map(PathBuf::from)).filter(|d| d.is_absolute()).map(|d| d.join(&name)).find(|p| runs(p))
}
#[cfg(unix)]
fn runs(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}
#[cfg(not(unix))]
fn runs(p: &Path) -> bool {
    p.is_file()
}
/// Starts without a window of its own, and never waits for the keyboard.
fn command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
    c
}
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the writer and its thread both know.
#[derive(Default)]
struct Shared {
    /// Pictures in the queue.
    waiting: AtomicUsize,
    /// Goes up with everything that gets done.
    steps: AtomicUsize,
    stop: AtomicBool,
    /// Running, so that it can be stopped while the thread waits for it.
    child: Mutex<Option<Child>>,
}
impl Shared {
    fn kill(&self) {
        self.stop.store(true, SeqCst);
        if let Some(c) = lock(&self.child).as_mut() {
            let _ = c.kill();
        }
    }
    fn go_on(&self) -> Result<()> {
        ensure!(!self.stop.load(SeqCst), "stopped");
        Ok(())
    }
}
/// A file with a name nobody else has, removed again unless it got its real name.
struct Unfinished(PathBuf);
impl Unfinished {
    fn new(beside: &Path) -> Result<Self> {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let dir = match beside.parent() {
            Some(d) if !d.as_os_str().is_empty() => d,
            _ => Path::new("."),
        };
        ensure!(dir.is_dir(), "the folder {} does not exist", dir.display());
        ensure!(beside.file_name().is_some() && !beside.is_dir(), "{} is a folder", beside.display());
        loop {
            let p = dir.join(format!("film-{}-{}.part", crate::sys::pid(), COUNT.fetch_add(1, SeqCst)));
            match File::create_new(&p) {
                Ok(_) => return Ok(Self(p)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e).with_context(|| format!("cannot write into {}", dir.display())),
            }
        }
    }
    fn rename(self, to: &Path) -> Result<()> {
        std::fs::rename(&self.0, to).with_context(|| format!("cannot write {}", to.display()))
    }
}
impl Drop for Unfinished {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Takes one picture after the other and writes them in the background.
pub struct Writer {
    size: [u32; 2],
    queue: Option<SyncSender<Img>>,
    thread: Option<JoinHandle<Result<()>>>,
    shared: Arc<Shared>,
    part: PathBuf,
    patience: Duration,
}
impl Writer {
    /// `frames` is how many will come.
    pub fn begin(how: FilmLook, frames: usize, to: &Path) -> Result<Self> {
        let program = match how.kind {
            Kind::Mp4 => Some(ffmpeg().context("MP4 films need the free program ffmpeg, which was not found. Install it, or save a GIF instead.")?),
            Kind::Gif => None,
        };
        Self::with(how, frames, to, program)
    }
    fn with(how: FilmLook, frames: usize, to: &Path, program: Option<PathBuf>) -> Result<Self> {
        ensure!(how.size.iter().all(|s| (2..=16384).contains(s)), "a film cannot be {} x {} points large", how.size[0], how.size[1]);
        ensure!(frames > 0, "there is nothing to save");
        let how = FilmLook { fps: how.fps.clamp(1, 240), ..how };
        let part = Unfinished::new(to)?;
        let (queue, pictures) = sync_channel(WAITING);
        let shared = Arc::new(Shared::default());
        let (s, to, name) = (shared.clone(), to.to_path_buf(), part.0.clone());
        let thread = crate::sys::thread::Builder::new().name("film".into()).spawn(move || {
            match &program {
                Some(p) => mp4(p, how, &pictures, &part.0, &s)?,
                None => gif(how, frames, &pictures, &part.0, &s)?,
            }
            s.go_on()?;
            part.rename(&to)
        })?;
        Ok(Self { size: how.size, queue: Some(queue), thread: Some(thread), shared, part: name, patience: PATIENCE })
    }
    fn over(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }
    /// Whether another picture fits without waiting. Also when it has failed: `push` tells why.
    pub fn ready(&self) -> bool {
        self.shared.waiting.load(SeqCst) < WAITING || self.over()
    }
    /// Waits while the queue is full.
    pub fn push(&mut self, img: Img) -> Result<()> {
        ensure!([img.w, img.h] == self.size.map(|s| s as usize) && img.px.len() == img.w * img.h * 4, "a picture of {} x {} points does not fit into this film", img.w, img.h);
        let mut watch = Watch::new(self);
        let mut img = Some(img);
        while let (Some(q), Some(i)) = (&self.queue, img.take()) {
            self.shared.waiting.fetch_add(1, SeqCst);
            match q.try_send(i) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    self.shared.waiting.fetch_sub(1, SeqCst);
                    let TrySendError::Full(i) = e else { break };
                    img = Some(i);
                }
            }
            watch.rest(self)?;
        }
        self.result()?;
        bail!("this film is already finished")
    }
    /// Waits for the end. Dropping it instead stops, and removes the unfinished file.
    pub fn finish(mut self) -> Result<()> {
        self.result()
    }
    /// Lets the thread come to its end and says how it went.
    fn result(&mut self) -> Result<()> {
        self.queue = None;
        let mut watch = Watch::new(self);
        while !self.over() {
            watch.rest(self)?;
        }
        match self.thread.take() {
            Some(t) => t.join().unwrap_or_else(|_| Err(anyhow!("the film could not be written"))),
            None => bail!("the film was not written"),
        }
    }
}
impl Drop for Writer {
    fn drop(&mut self) {
        self.shared.kill();
        self.queue = None;
        // It ends at once now. Should it not, the program must still go on.
        let end = Instant::now() + Duration::from_secs(5);
        while !self.over() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}
/// Notices when nothing goes on any more.
struct Watch {
    last: (usize, Option<(u64, SystemTime)>),
    since: Instant,
    looked: Instant,
}
impl Watch {
    fn new(w: &Writer) -> Self {
        Self { last: Self::look(w), since: Instant::now(), looked: Instant::now() }
    }
    fn look(w: &Writer) -> (usize, Option<(u64, SystemTime)>) {
        (w.shared.steps.load(SeqCst), std::fs::metadata(&w.part).ok().and_then(|m| Some((m.len(), m.modified().ok()?))))
    }
    /// A short pause.
    fn rest(&mut self, w: &Writer) -> Result<()> {
        std::thread::sleep(Duration::from_millis(1));
        if self.looked.elapsed() > w.patience / 100 {
            self.looked = Instant::now();
            let now = Self::look(w);
            if now != self.last {
                (self.last, self.since) = (now, Instant::now());
            } else if self.since.elapsed() > w.patience {
                w.shared.kill();
                bail!("the film was stopped, because nothing went on for {} seconds", w.patience.as_secs());
            }
        }
        Ok(())
    }
}
/// The next picture, or nothing at the end.
fn next(pictures: &Receiver<Img>, s: &Shared) -> Result<Option<Img>> {
    let i = pictures.recv().ok();
    s.go_on()?;
    if i.is_some() {
        s.waiting.fetch_sub(1, SeqCst);
        s.steps.fetch_add(1, SeqCst);
    }
    Ok(i)
}

/// What ffmpeg calls its ways to make H.264. The first one looks best for its size, the others
/// are parts of the system or of the graphics card.
const ENCODERS: [&str; 7] = ["libx264", "h264_videotoolbox", "h264_nvenc", "h264_qsv", "h264_amf", "h264_mf", "libopenh264"];
/// Those in the list that `ffmpeg -encoders` prints.
fn listed(text: &str) -> Vec<&'static str> {
    let has: Vec<&str> = text.lines().filter_map(|l| l.split_whitespace().nth(1)).collect();
    ENCODERS.into_iter().filter(|e| has.contains(e)).collect()
}
/// Runs until its end or until the film is stopped. Gives what it printed, the errors second.
fn run(c: &mut Command, s: &Shared) -> Result<(ExitStatus, String, String)> {
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().context("ffmpeg does not start")?;
    let (out, err) = (child.stdout.take().map(Said::by), child.stderr.take().map(Said::by));
    let status = wait(child, s)?;
    let text = |t: Option<Said>| t.map(|t| t.text()).unwrap_or_default();
    Ok((status, text(out), text(err)))
}
/// Waits for the end of a program, which can be stopped meanwhile.
fn wait(child: Child, s: &Shared) -> Result<ExitStatus> {
    *lock(&s.child) = Some(child);
    let mut pause = 1;
    loop {
        let mut c = lock(&s.child);
        let Some(child) = c.as_mut() else { bail!("stopped") };
        if s.stop.load(SeqCst) {
            let _ = child.kill();
        }
        if let Some(status) = child.try_wait()? {
            *c = None;
            s.go_on()?;
            return Ok(status);
        }
        drop(c);
        std::thread::sleep(Duration::from_millis(pause));
        pause = (pause * 2).min(20);
    }
}
/// What a program prints, read beside it so that it never has to wait.
struct Said(Arc<Mutex<Vec<u8>>>, JoinHandle<()>);
impl Said {
    fn by(mut from: impl Read + Send + 'static) -> Self {
        let text = Arc::new(Mutex::new(vec![]));
        let to = text.clone();
        Self(text, crate::sys::thread::spawn(move || {
            let mut b = [0; 4096];
            while let Ok(n @ 1..) = from.read(&mut b) {
                let mut t = lock(&to);
                if t.len() < 1 << 20 {
                    t.extend(&b[..n]);
                }
            }
        }))
    }
    /// All of it. Others can still hold the pipe after its end, so this does not wait for long.
    fn text(self) -> String {
        let end = Instant::now() + Duration::from_secs(1);
        while !self.1.is_finished() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(1));
        }
        String::from_utf8_lossy(&lock(&self.0)).into_owned()
    }
}
/// The end of what ffmpeg says about an error.
fn reason(err: &str, status: ExitStatus) -> anyhow::Error {
    let lines: Vec<&str> = err.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() { anyhow!("ffmpeg failed ({status})") } else { anyhow!("ffmpeg failed: {}", lines[lines.len().saturating_sub(4)..].join("\n")) }
}

/// How a film is squeezed. Only the first one can be told how good it has to look, the others
/// get so many bits per second.
fn squeeze(encoder: &str, how: FilmLook) -> Vec<String> {
    let q = how.quality.min(2) as usize;
    let mut a = vec!["-c:v".to_string(), encoder.to_string()];
    if encoder == "libx264" {
        a.extend(["-preset", ["medium", "medium", "slow"][q], "-crf", ["28", "20", "14"][q]].map(String::from));
    } else {
        let bits = how.size[0] as f64 * how.size[1] as f64 * how.fps as f64 * [0.05, 0.12, 0.25][q];
        a.extend(["-b:v".to_string(), format!("{}", (bits as u64).clamp(300_000, 200_000_000))]);
    }
    a.extend(["-pix_fmt", "yuv420p"].map(String::from));
    a
}
/// ffmpeg reads this as a file, whatever is in its name.
fn file_arg(p: &Path) -> OsString {
    let mut a = OsString::from("file:");
    a.push(p);
    a
}
fn mp4(program: &Path, how: FilmLook, pictures: &Receiver<Img>, to: &Path, s: &Shared) -> Result<()> {
    let (status, list, err) = run(command(program).args(["-hide_banner", "-encoders"]), s)?;
    ensure!(status.success(), reason(&err, status));
    let list = listed(&list);
    // The others are there even when the computer does not have what they need.
    let works = |e: &&&str| {
        let mut c = command(program);
        c.args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=s=320x240:r=30", "-frames:v", "5"]).args(squeeze(e, FilmLook { size: [320, 240], ..how })).args(["-f", "null", "-"]);
        **e == "libx264" || run(&mut c, s).is_ok_and(|r| r.0.success())
    };
    let encoder = list.iter().find(works);
    s.go_on()?;
    let encoder = encoder.context("this ffmpeg cannot make H.264 films. Install one with libx264, or save a GIF instead.")?;
    let ([w, h], fps) = (how.size, how.fps.to_string());
    let mut c = command(program);
    c.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-f", "rawvideo", "-pix_fmt", "rgb0", "-s", &format!("{w}x{h}"), "-framerate", &fps, "-i", "pipe:0", "-an"]);
    // Players want even sides: one row or column of points is cut off then.
    c.args(["-vf", &format!("crop={}:{}:0:0,scale=out_color_matrix=bt709:out_range=tv:flags=bicubic+accurate_rnd+full_chroma_int,format=yuv420p,setparams=range=tv:colorspace=bt709:color_primaries=bt709:color_trc=bt709", w & !1, h & !1)]);
    c.args(squeeze(encoder, how));
    c.args(["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv", "-movflags", "+faststart", "-f", "mp4"]).arg(file_arg(to));
    let mut child = c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().context("ffmpeg does not start")?;
    let (pipe, said) = (child.stdin.take(), child.stderr.take().map(Said::by));
    *lock(&s.child) = Some(child);
    let mut pipe = pipe.context("ffmpeg does not listen")?;
    let mut count = 0;
    let fed = loop {
        match next(pictures, s) {
            Ok(Some(i)) => {
                // Fails when ffmpeg has ended: it says why.
                if pipe.write_all(&i.px).is_err() {
                    break Ok(());
                }
                count += 1;
            }
            Ok(None) => break Ok(()),
            Err(e) => break Err(e),
        }
    };
    let failed = fed.is_ok() && pipe.flush().is_err();
    drop(pipe);
    let child = lock(&s.child).take().context("stopped")?;
    let status = wait(child, s)?;
    fed?;
    ensure!(status.success() && !failed, reason(&said.map(|t| t.text()).unwrap_or_default(), status));
    ensure!(count > 0, "there was nothing to save");
    Ok(())
}

/// Every so many points are looked at to see whether the colours still fit.
fn some(img: &Img) -> Img {
    let step = (img.w * img.h / 20_000).max(1) | 1;
    let px: Vec<u8> = img.px.as_chunks::<4>().0.iter().step_by(step).flatten().copied().collect();
    Img { w: px.len() / 4, h: 1, px }
}
/// How far the colours of a palette are from those in a picture.
fn misfit(p: &Palette, some: &Img) -> f32 {
    let i = p.index(some, false);
    let all: f32 = i.iter().zip(some.px.as_chunks::<4>().0).map(|(i, c)| Palette::apart(p.colour(*i), [c[0], c[1], c[2]])).sum();
    all / i.len().max(1) as f32
}
fn gif(how: FilmLook, frames: usize, pictures: &Receiver<Img>, to: &Path, s: &Shared) -> Result<()> {
    let quality = [GifQuality::Small, GifQuality::Normal, GifQuality::Best][how.quality.min(2) as usize];
    let file = BufWriter::new(File::options().write(true).truncate(true).open(to)?);
    let mut to = GifWriter::new(file, how.size.map(|s| s as u16), None, true, false)?;
    // Nobody shows more than 50 in a second: some are left out then, and the length stays.
    let all = ((frames as u64 * 100 + how.fps as u64 / 2) / how.fps as u64).max(2);
    let n = (frames as u64).min(all / 2);
    let (mut came, mut wrote) = (0u64, 0u64);
    // Used until the pictures look too different: steady colours do not flicker.
    let mut last: Option<(Palette, f32)> = None;
    while let Some(img) = next(pictures, s)? {
        came += 1;
        if came - 1 != wrote * frames as u64 / n {
            continue;
        }
        let img = img.opaque();
        let look = some(&img);
        if quality == GifQuality::Best || last.as_ref().is_none_or(|(p, was)| misfit(p, &look) > was * 1.5 + 10.0) {
            let p = Palette::new(std::slice::from_ref(&img), None, quality.colours());
            let fit = misfit(&p, &look);
            last = Some((p, fit));
        }
        if let Some((p, _)) = &last {
            let index = p.index(&img, quality.mixes());
            to.push(&img, p, true, index, delay(all, n, wrote))?;
        }
        wrote += 1;
        s.steps.fetch_add(1, SeqCst);
    }
    ensure!(wrote > 0, "there was nothing to save");
    to.finish()?.flush().context("cannot write the film")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own, removed at the end.
    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("rsct-film-{}-{name}", crate::sys::pid()));
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }
        fn names(&self) -> Vec<String> {
            let mut v: Vec<_> = std::fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            v.sort();
            v
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    /// A square that moves over a coloured ground. Not solid, as pictures of a graphics card can be.
    fn picture(size: [u32; 2], i: usize) -> Img {
        let mut m = Img::new(size[0] as usize, size[1] as usize);
        let w = m.w;
        for (n, p) in m.px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (n % w, n / w);
            *p = if (i * 3..i * 3 + 20).contains(&x) && (10..30).contains(&y) { [220, 30, 20, 0] } else { [30, 90, 160, 0] };
        }
        m
    }
    fn film(how: FilmLook, n: usize, to: &Path) -> Result<()> {
        let mut w = Writer::begin(how, n, to)?;
        for i in 0..n {
            w.push(picture(how.size, i))?;
        }
        w.finish()
    }
    fn tools() -> bool {
        let there = ffmpeg().is_some() && program("ffprobe").is_some();
        if !there {
            println!("no ffmpeg here: not tested");
        }
        there
    }

    #[test]
    fn an_mp4() {
        if !tools() {
            return;
        }
        let d = Dir::new("mp4");
        // Odd sides, and names that could be taken for something else.
        for (name, quality) in [("-y film: one%d.mp4", 1u8), ("plain.mp4", 2)] {
            #[cfg(windows)]
            let name = &name.replace(':', "");
            let to = d.0.join(name);
            std::fs::write(&to, "old").unwrap();
            let how = FilmLook { size: [161, 91], fps: 30, quality, ..Default::default() };
            film(how, 45, &to).unwrap();
            let ask = ["-v", "error", "-count_frames", "-show_entries", "stream=codec_name,width,height,pix_fmt,color_space,color_transfer,color_primaries,color_range,r_frame_rate,nb_read_frames:format=duration,nb_streams", "-of", "default=nw=1"];
            let out = Command::new(program("ffprobe").unwrap()).args(ask).arg(file_arg(&to)).output().unwrap();
            let t = String::from_utf8(out.stdout).unwrap();
            for want in ["codec_name=h264", "width=160", "height=90", "pix_fmt=yuv420p", "color_range=tv", "color_space=bt709", "color_transfer=bt709", "color_primaries=bt709", "r_frame_rate=30/1", "nb_read_frames=45", "duration=1.500000", "nb_streams=1"] {
                assert!(t.lines().any(|l| l == want), "{want} is not in {t}");
            }
            let data = std::fs::read(&to).unwrap();
            let at = |k: &[u8]| data.windows(4).position(|w| w == k).unwrap();
            assert!(at(b"moov") < at(b"mdat"), "can start before all of it is there");
            // The colours are those that were given.
            let one = Command::new(ffmpeg().unwrap()).args(["-v", "error", "-i"]).arg(file_arg(&to)).args(["-frames:v", "1", "-vf", "scale=in_color_matrix=bt709", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]).output().unwrap().stdout;
            let dot = |x: usize, y: usize| &one[(y * 160 + x) * 3..][..3];
            assert!(dot(100, 60).iter().zip([30u8, 90, 160]).all(|(a, b)| a.abs_diff(b) < 6) && dot(9, 20).iter().zip([220u8, 30, 20]).all(|(a, b)| a.abs_diff(b) < 10), "{:?} {:?}", dot(100, 60), dot(9, 20));
        }
        assert_eq!(d.names().len(), 2, "{:?}", d.names());
    }
    #[test]
    fn stopping_halfway() {
        let d = Dir::new("stop");
        for kind in [Kind::Gif, Kind::Mp4] {
            if kind == Kind::Mp4 && !tools() {
                continue;
            }
            let to = d.0.join(format!("a.{}", kind.ext()));
            std::fs::write(&to, "old").unwrap();
            let how = FilmLook { kind, size: [640, 360], fps: 25, quality: 2 };
            for sent in [0, 1, 12] {
                let mut w = Writer::begin(how, 40, &to).unwrap();
                (0..sent).for_each(|i| w.push(picture(how.size, i)).unwrap());
                let t = Instant::now();
                drop(w);
                // Dropping waits for 5 seconds at most.
                assert!(t.elapsed() < Duration::from_secs(6), "{:?}", t.elapsed());
            }
            assert_eq!(std::fs::read(&to).unwrap(), b"old");
            // The same when nothing came at all.
            assert!(Writer::begin(how, 40, &to).unwrap().finish().is_err());
            assert_eq!(std::fs::read(&to).unwrap(), b"old");
        }
        assert!(d.names().iter().all(|n| n.starts_with("a.")), "{:?}", d.names());
    }
    #[test]
    fn places_that_are_not_there() {
        let d = Dir::new("none");
        for kind in [Kind::Gif, Kind::Mp4] {
            if kind == Kind::Mp4 && !tools() {
                continue;
            }
            let how = FilmLook { kind, size: [64, 64], ..Default::default() };
            let e = Writer::begin(how, 5, &d.0.join("nowhere/film")).err().unwrap();
            assert!(format!("{e:#}").contains("does not exist"), "{e:#}");
            assert!(Writer::begin(how, 5, &d.0).is_err(), "a folder");
            assert!(Writer::begin(FilmLook { size: [0, 5], ..how }, 5, &d.0.join("a")).is_err());
            let mut w = Writer::begin(how, 5, &d.0.join("a")).unwrap();
            assert!(w.push(Img::new(63, 64)).is_err(), "another size");
        }
        assert!(d.names().is_empty(), "{:?}", d.names());
    }
    /// Programs that are not ffmpeg, or one that breaks down.
    #[cfg(unix)]
    #[test]
    fn a_broken_ffmpeg() {
        use std::os::unix::fs::PermissionsExt;
        let d = Dir::new("broken");
        let how = FilmLook { size: [640, 360], ..Default::default() };
        let list = "case \"$*\" in *-encoders*) echo ' V..... libx264 x'; exit 0;; esac\n";
        let go = |name: &str, script: String, patience: Duration| -> String {
            let p = d.0.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{script}")).unwrap();
            std::fs::set_permissions(&p, PermissionsExt::from_mode(0o755)).unwrap();
            let t = Instant::now();
            let mut w = Writer::with(how, 100, &d.0.join("film.mp4"), Some(p.clone())).unwrap();
            w.patience = patience;
            let mut out = Ok(());
            for i in 0..100 {
                out = w.push(picture(how.size, i));
                if out.is_err() {
                    break;
                }
            }
            let e = out.and_then(|_| w.finish()).unwrap_err();
            assert!(t.elapsed() < Duration::from_secs(20), "{name} {:?}", t.elapsed());
            std::fs::remove_file(p).unwrap();
            format!("{e:#}")
        };
        let long = PATIENCE;
        let e = go("dies", format!("{list}head -c 2000000 > /dev/null; echo 'the disk is full' >&2; exit 1"), long);
        assert!(e.contains("the disk is full"), "{e}");
        let e = go("never starts", "echo no library >&2; exit 127".into(), long);
        assert!(e.contains("no library"), "{e}");
        let e = go("has no h264", "echo ' V..... mpeg4 x'".into(), long);
        assert!(e.contains("H.264"), "{e}");
        let e = go("hangs", format!("{list}exec sleep 60"), Duration::from_millis(500));
        assert!(e.contains("nothing went on"), "{e}");
        let e = go("fails at the end", format!("{list}cat > /dev/null; echo 'no space' >&2; exit 1"), long);
        assert!(e.contains("no space"), "{e}");
        assert!(d.names().is_empty(), "{:?}", d.names());
    }
    #[test]
    fn a_gif() {
        use image::AnimationDecoder;
        let d = Dir::new("gif");
        for (fps, frames, quality) in [(25u32, 30usize, 1u8), (60, 61, 0), (7, 9, 2), (30, 1, 1)] {
            let to = d.0.join("a.gif");
            let how = FilmLook { kind: Kind::Gif, size: [121, 67], fps, quality };
            film(how, frames, &to).unwrap();
            let f = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(std::fs::read(&to).unwrap())).unwrap().into_frames().collect_frames().unwrap();
            let length: f32 = f.iter().map(|f| f.delay().numer_denom_ms()).map(|(a, b)| a as f32 / b as f32).sum();
            assert!((length - frames as f32 * 1000.0 / fps as f32).abs() <= 10.0, "{fps} {length}");
            assert!(f.iter().all(|f| f.delay().numer_denom_ms().0 >= 20) && (fps > 50 || f.len() == frames), "{}", f.len());
            // The square is where it was at that time.
            for (k, f) in f.iter().enumerate() {
                let i = k * frames / f_len(frames, fps);
                let want = picture(how.size, i);
                let bad = f.buffer().pixels().zip(want.px.as_chunks::<4>().0).filter(|(a, b)| (0..3).any(|c| a.0[c].abs_diff(b[c]) > 8)).count();
                assert!(bad == 0, "picture {k}: {bad}");
            }
        }
        assert_eq!(d.names(), ["a.gif"]);
    }
    fn f_len(frames: usize, fps: u32) -> usize {
        frames.min(((frames as f32 * 100.0 / fps as f32).round() as usize).max(2) / 2)
    }
    #[test]
    fn ways_to_make_h264() {
        let t = "Encoders:\n V..... = Video\n ------\n V....D h264_nvenc  NVIDIA\n V....D libx264rgb  x\n V....D libx264    libx264 H.264\n A....D aac  x\n";
        assert_eq!(listed(t), ["libx264", "h264_nvenc"]);
        assert!(squeeze("h264_nvenc", FilmLook::default()).contains(&"-b:v".to_string()));
    }
}
