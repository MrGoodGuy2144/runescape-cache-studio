//! The browser. The whole program runs in workers, never on the thread of the page: only workers
//! may wait for each other. The page (web/main.js) starts the workers, passes on mouse and
//! keyboard, and does what only a page can do. `web/worker.js` is what each worker runs.
use crate::gui::App;
use crate::jcache::{Jcache, ReadAt};
use crate::source::Source;
use anyhow::{Result, anyhow, bail};
use eframe::{egui, egui_glow, glow};
use js_sys::{Array, Object, Reflect, Uint8Array};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::time::Duration;
use wasm_bindgen::prelude::*;
pub use web_time::{SystemTime, UNIX_EPOCH};

pub fn pid() -> u32 {
    1
}

fn scope() -> web_sys::DedicatedWorkerGlobalScope {
    js_sys::global().unchecked_into()
}
/// Tells the page something: what, and its parts.
fn tell(what: &str, parts: &[(&str, JsValue)]) {
    let o = Object::new();
    let _ = Reflect::set(&o, &"what".into(), &what.into());
    for (k, v) in parts {
        let _ = Reflect::set(&o, &(*k).into(), v);
    }
    let _ = scope().post_message(&o);
}

// ---------------------------------------------------------------------- time

/// Counted from the same moment in all workers, unlike `performance.now()` alone.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Instant(Duration);
thread_local! {
    static CLOCK: web_sys::Performance = scope().performance().expect("a clock");
}
impl Instant {
    pub fn now() -> Self {
        Self(Duration::from_secs_f64(CLOCK.with(|c| c.time_origin() + c.now()).max(0.0) / 1000.0))
    }
    pub fn duration_since(&self, t: Self) -> Duration {
        self.0.saturating_sub(t.0)
    }
    pub fn elapsed(&self) -> Duration {
        Self::now().duration_since(*self)
    }
}
impl std::ops::Add<Duration> for Instant {
    type Output = Self;
    fn add(self, d: Duration) -> Self {
        Self(self.0 + d)
    }
}
impl std::ops::Sub<Duration> for Instant {
    type Output = Self;
    fn sub(self, d: Duration) -> Self {
        Self(self.0.saturating_sub(d))
    }
}
impl std::ops::Sub for Instant {
    type Output = Duration;
    fn sub(self, t: Self) -> Duration {
        self.duration_since(t)
    }
}

// ------------------------------------------------------------------- threads

type Work = Box<dyn FnOnce() + Send>;
static CORES: AtomicU32 = AtomicU32::new(4);

/// As much of `std::thread` as this program needs.
pub mod thread {
    use super::*;
    struct Shared<T> {
        done: Mutex<(bool, Option<T>)>,
        bell: Condvar,
    }
    /// Also when the work died.
    struct Ring<T>(Arc<Shared<T>>);
    impl<T> Drop for Ring<T> {
        fn drop(&mut self) {
            self.0.done.lock().unwrap_or_else(|e| e.into_inner()).0 = true;
            self.0.bell.notify_all();
        }
    }
    pub struct JoinHandle<T>(Arc<Shared<T>>);
    impl<T> JoinHandle<T> {
        pub fn join(self) -> std::thread::Result<T> {
            let mut d = self.0.done.lock().unwrap_or_else(|e| e.into_inner());
            while !d.0 {
                d = self.0.bell.wait(d).unwrap_or_else(|e| e.into_inner());
            }
            d.1.take().ok_or_else(|| Box::new("the thread died") as _)
        }
        pub fn is_finished(&self) -> bool {
            self.0.done.lock().unwrap_or_else(|e| e.into_inner()).0
        }
    }
    pub fn spawn<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> JoinHandle<T> {
        let shared = Arc::new(Shared { done: Mutex::new((false, None)), bell: Condvar::new() });
        let ring = Ring(shared.clone());
        start(Box::new(move || {
            let r = f();
            ring.0.done.lock().unwrap_or_else(|e| e.into_inner()).1 = Some(r);
            drop(ring);
        }));
        JoinHandle(shared)
    }
    #[derive(Default)]
    pub struct Builder;
    impl Builder {
        pub fn new() -> Self {
            Self
        }
        pub fn name(self, _: String) -> Self {
            self
        }
        pub fn spawn<T: Send + 'static>(self, f: impl FnOnce() -> T + Send + 'static) -> std::io::Result<JoinHandle<T>> {
            Ok(spawn(f))
        }
    }
    pub fn available_parallelism() -> std::io::Result<std::num::NonZeroUsize> {
        std::num::NonZeroUsize::new(CORES.load(Relaxed) as usize).ok_or_else(|| std::io::Error::other("unknown"))
    }
}
/// The page starts it, because it never waits; a worker that waits cannot start another one.
fn start(w: Work) {
    let p = Box::into_raw(Box::new(w)) as u32;
    tell("thread", &[("work", p.into())]);
}
/// Called by a new worker with what `start` left for it.
#[wasm_bindgen]
pub fn thread_run(work: u32) {
    // SAFETY: made by `start`, and the page passes each one on exactly once.
    let w = unsafe { Box::from_raw(work as *mut Work) };
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(w));
}
pub fn for_rayon(t: rayon::ThreadBuilder) -> std::io::Result<()> {
    start(Box::new(move || t.run()));
    Ok(())
}

// --------------------------------------------------------------------- files

struct Wanted {
    file: u32,
    pos: f64,
    len: usize,
    to: mpsc::Sender<Result<Vec<u8>>>,
}
/// Workers that read.
const READERS: usize = 6;
/// The files the user picked. Only the browser's own objects can read them, and those cannot be
/// shared between threads, so a few workers do nothing but read.
struct Picked {
    name: String,
    files: Vec<(String, u64)>,
    queue: Mutex<(VecDeque<Wanted>, bool)>,
    bell: Condvar,
}
static PICKED: Mutex<Option<Arc<Picked>>> = Mutex::new(None);

struct OneFile {
    all: Arc<Picked>,
    number: u32,
}
impl ReadAt for OneFile {
    fn size(&self) -> u64 {
        self.all.files[self.number as usize].1
    }
    fn read_at(&self, pos: u64, len: usize) -> Result<Vec<u8>> {
        self.read_many(&[(pos, len)])?.pop().ok_or_else(|| anyhow!("nothing was read"))
    }
    /// Shared out among the readers.
    fn read_many(&self, parts: &[(u64, usize)]) -> Result<Vec<Vec<u8>>> {
        let mut answers = vec![];
        {
            let mut q = self.all.queue.lock().unwrap_or_else(|e| e.into_inner());
            if q.1 {
                bail!("another folder was opened");
            }
            for (pos, len) in parts {
                let (to, from) = mpsc::channel();
                answers.push(from);
                let w = Wanted { file: self.number, pos: *pos as f64, len: *len, to };
                // Long lists can wait; what is looked at now goes first.
                if parts.len() == 1 { q.0.push_front(w) } else { q.0.push_back(w) }
            }
        }
        self.all.bell.notify_all();
        answers.into_iter().map(|a| a.recv().map_err(|_| anyhow!("another folder was opened"))?).collect()
    }
}
/// A worker that reads, until another folder is opened.
#[wasm_bindgen]
pub fn reader_run(picked: u32, files: Array) {
    // SAFETY: made by `app_picked`, one for each reader.
    let all = unsafe { Arc::from_raw(picked as *const Picked) };
    let Ok(reader) = web_sys::FileReaderSync::new() else { return };
    loop {
        let w = {
            let mut q = all.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if q.1 {
                    return;
                }
                match q.0.pop_front() {
                    Some(w) => break w,
                    None => q = all.bell.wait(q).unwrap_or_else(|e| e.into_inner()),
                }
            }
        };
        let read = || -> std::result::Result<Vec<u8>, JsValue> {
            let f: web_sys::File = files.get(w.file).unchecked_into();
            let part = f.slice_with_f64_and_f64(w.pos, w.pos + w.len as f64)?;
            Ok(Uint8Array::new(&reader.read_as_array_buffer(&part)?.into()).to_vec())
        };
        let r = match read() {
            Ok(d) if d.len() == w.len => Ok(d),
            _ => Err(anyhow!("the browser cannot read {} any more. The game probably changed it: open the folder again", all.files[w.file as usize].0)),
        };
        let _ = w.to.send(r);
    }
}

pub struct WebSource {
    name: String,
    files: HashMap<u8, Jcache>,
}
impl WebSource {
    fn open(all: Arc<Picked>) -> Result<Self> {
        let mut files = HashMap::new();
        for (n, (name, _)) in all.files.iter().enumerate() {
            let Some(i) = name.strip_prefix("js5-").and_then(|n| n.strip_suffix(".jcache")).and_then(|n| n.parse().ok()) else { continue };
            // One damaged or empty file does not spoil the rest.
            match Jcache::open(Box::new(OneFile { all: all.clone(), number: n as u32 })) {
                Ok(j) => drop(files.insert(i, j)),
                Err(e) => log(&format!("{name}: {e:#}")),
            }
        }
        anyhow::ensure!(!files.is_empty(), "there are no js5-*.jcache files in {}", all.name);
        Ok(Self { name: all.name.clone(), files })
    }
    fn one(&self, index: u8) -> Result<&Jcache> {
        self.files.get(&index).ok_or_else(|| anyhow!("index {index} is not in this cache"))
    }
}
impl Source for WebSource {
    fn label(&self) -> String {
        self.name.clone()
    }
    fn nxt_layout(&self) -> bool {
        true
    }
    fn indexes(&self) -> Result<Vec<u8>> {
        let mut v: Vec<u8> = self.files.iter().filter(|(_, j)| !matches!(j.table(), Ok(None))).map(|x| *x.0).collect();
        v.sort_unstable();
        Ok(v)
    }
    fn table(&self, index: u8) -> Result<Vec<u8>> {
        self.one(index)?.table()?.ok_or_else(|| anyhow!("index {index} has no file list"))
    }
    fn file(&self, index: u8, id: u32, _: Option<&crate::core::FileInfo>) -> Result<Option<Vec<u8>>> {
        self.files.get(&index).map_or(Ok(None), |j| j.file(id))
    }
    fn present(&self, index: u8) -> Result<Option<BTreeSet<u32>>> {
        self.one(index)?.ids().map(Some)
    }
}
/// A whole cache of the archive, as web/archive.js keeps it.
pub struct Packs {
    name: String,
    /// Of each index: its file, and length and place of what is in it.
    all: HashMap<u8, (OneFile, HashMap<u32, (usize, u64)>)>,
}
impl Packs {
    fn open(all: Arc<Picked>) -> Result<Self> {
        let number = |name: &str| all.files.iter().position(|f| f.0 == name).map(|n| OneFile { all: all.clone(), number: n as u32 });
        let mut packs = HashMap::new();
        for i in 0..=255u8 {
            let (Some(pack), Some(list)) = (number(&format!("{i}.pack")), number(&format!("{i}.list"))) else { continue };
            let d = list.read_at(0, list.size() as usize)?;
            let one = |r: &[u8; 16]| {
                let [a, b, c, d] = [0, 4, 8, 12].map(|k| [r[k], r[k + 1], r[k + 2], r[k + 3]]);
                let at = f64::from_bits(u64::from(u32::from_le_bytes(d)) << 32 | u64::from(u32::from_le_bytes(c)));
                (u32::from_le_bytes(a), (u32::from_le_bytes(b) as usize, at as u64))
            };
            packs.insert(i, (pack, d.as_chunks::<16>().0.iter().map(one).collect()));
        }
        anyhow::ensure!(packs.contains_key(&255), "the downloaded cache is damaged. Delete it on the start page and download it again");
        Ok(Self { name: all.name.clone(), all: packs })
    }
    fn read(&self, index: u8, id: u32) -> Result<Option<Vec<u8>>> {
        let Some((pack, list)) = self.all.get(&index) else { return Ok(None) };
        list.get(&id).map(|(len, at)| pack.read_at(*at, *len)).transpose()
    }
}
impl Source for Packs {
    fn label(&self) -> String {
        self.name.clone()
    }
    fn nxt_layout(&self) -> bool {
        false
    }
    fn indexes(&self) -> Result<Vec<u8>> {
        let mut v: Vec<u8> = self.all[&255].1.keys().filter(|i| **i < 255).map(|i| *i as u8).collect();
        v.sort_unstable();
        Ok(v)
    }
    fn table(&self, index: u8) -> Result<Vec<u8>> {
        self.read(255, index as u32)?.ok_or_else(|| anyhow!("index {index} is not in this cache"))
    }
    fn file(&self, index: u8, id: u32, info: Option<&crate::core::FileInfo>) -> Result<Option<Vec<u8>>> {
        let d = self.read(index, id)?;
        if let (Some(d), Some(i)) = (&d, info) {
            anyhow::ensure!(crc32fast::hash(d) == i.crc, "file {index}/{id} was damaged while it was downloaded");
        }
        Ok(d)
    }
    fn present(&self, index: u8) -> Result<Option<BTreeSet<u32>>> {
        Ok(Some(self.all.get(&index).map(|p| p.1.keys().copied().collect()).unwrap_or_default()))
    }
}
/// What was picked: the folder of the game, or a downloaded cache.
pub fn open() -> Result<Arc<dyn Source>> {
    let all = PICKED.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or_else(|| anyhow!("no folder is open"))?;
    if all.files.iter().any(|f| f.0 == "255.pack") {
        return Ok(Arc::new(Packs::open(all)?));
    }
    Ok(Arc::new(WebSource::open(all)?))
}
/// The name of the open folder.
pub fn folder() -> Option<String> {
    PICKED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|p| p.name.clone())
}
pub fn ask_folder() {
    tell("folder", &[]);
}
pub fn download(name: &str, data: &[u8]) {
    // A copy: the page cannot make a file out of shared memory.
    tell("save", &[("name", name.into()), ("data", Uint8Array::from(data).into())]);
}
pub fn log(text: &str) {
    tell("log", &[("text", text.into())]);
}
/// Waits for an answer from another site. None when there is no such file.
pub fn get(url: &str) -> Result<Option<Vec<u8>>> {
    let ask = || -> std::result::Result<(u16, Vec<u8>), JsValue> {
        let x = web_sys::XmlHttpRequest::new()?;
        x.open_with_async("GET", url, false)?;
        x.set_response_type(web_sys::XmlHttpRequestResponseType::Arraybuffer);
        x.send()?;
        Ok((x.status()?, Uint8Array::new(&x.response()?).to_vec()))
    };
    match ask() {
        Ok((200, d)) => Ok(Some(d)),
        Ok((404, _)) => Ok(None),
        Ok((n, _)) => bail!("{url} answered with {n}"),
        Err(_) => bail!("{url} cannot be reached from this page"),
    }
}

// ------------------------------------------------------------------- archive

const ARCHIVE: &str = "https://archive.openrs2.org/caches";
/// Requests at the same time, out of consideration for a site run by volunteers.
const REQUESTS: usize = 16;

/// Single files that are not here, from the newest complete cache of the OpenRS2 Archive, which
/// answers other sites, unlike Jagex. (web/archive.js downloads whole caches.)
/// What was fetched is kept by the browser for as long as the archive allows (a day).
pub struct LiveSource {
    /// Which cache, and the checksum of each list of files (None when there is no such index).
    newest: Mutex<Option<Arc<Newest>>>,
    busy: Mutex<usize>,
    bell: Condvar,
}
struct Newest {
    id: u64,
    label: String,
    lists: Vec<Option<u32>>,
}
/// "2026-12-14T13:15:26.641246Z" as "14 December 2026".
fn day(stamp: &str) -> Option<String> {
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let mut p = stamp.get(..10)?.split('-');
    let (y, m, d) = (p.next()?, p.next()?.parse::<usize>().ok()?, p.next()?.parse::<u32>().ok()?);
    Some(format!("{d} {} {y}", MONTHS.get(m.checked_sub(1)?)?))
}
impl LiveSource {
    pub fn new(_: std::path::PathBuf) -> Self {
        Self { newest: Mutex::new(None), busy: Mutex::new(0), bell: Condvar::new() }
    }
    fn ask(&self, url: &str) -> Result<Option<Vec<u8>>> {
        let mut n = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        while *n >= REQUESTS {
            n = self.bell.wait(n).unwrap_or_else(|e| e.into_inner());
        }
        *n += 1;
        drop(n);
        // One failed request among hundreds should not spoil a whole list.
        let r = get(url).or_else(|_| {
            std::thread::sleep(Duration::from_millis(700));
            get(url)
        });
        *self.busy.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        self.bell.notify_one();
        r
    }
    fn group(&self, cache: u64, index: u8, id: u32) -> Result<Option<Vec<u8>>> {
        self.ask(&format!("{ARCHIVE}/runescape/{cache}/archives/{index}/groups/{id}.dat"))
    }
    fn newest(&self) -> Result<Arc<Newest>> {
        let mut known = self.newest.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = &*known {
            return Ok(n.clone());
        }
        let d = self.ask(&format!("{ARCHIVE}.json"))?.ok_or_else(|| anyhow!("the OpenRS2 Archive has no list of caches"))?;
        let all: Vec<serde_json::Value> = serde_json::from_slice(&d)?;
        let whole = |c: &serde_json::Value| ["indexes", "groups"].iter().all(|k| c[*k].as_u64().is_some_and(|n| n > 0 && c[format!("valid_{k}")].as_u64() == Some(n)));
        let fits = |c: &&serde_json::Value| c["scope"] == "runescape" && c["game"] == "runescape" && c["environment"] == "live" && c["language"] == "en" && whole(c);
        let stamp = |c: &serde_json::Value| c["timestamp"].as_str().unwrap_or("").to_string();
        let c = all.iter().filter(fits).max_by_key(|c| stamp(c)).ok_or_else(|| anyhow!("the OpenRS2 Archive has no complete cache"))?;
        let id = c["id"].as_u64().ok_or_else(|| anyhow!("the OpenRS2 Archive did not say which cache is the newest"))?;
        let raw = self.group(id, 255, 255)?.ok_or_else(|| anyhow!("cache {id} of the OpenRS2 Archive has no list of indexes"))?;
        let d = crate::core::unpack(&raw)?;
        let mut r = crate::core::Reader::new(&d);
        let mut lists = vec![];
        for _ in 0..r.u8()? {
            let (crc, _, count) = (r.u32()?, r.u32()?, r.u32()?);
            r.take(4 + 64)?;
            lists.push((count > 0).then_some(crc));
        }
        let label = format!("OpenRS2 Archive, {}", day(&stamp(c)).unwrap_or_else(|| format!("cache {id}")));
        Ok(known.insert(Arc::new(Newest { id, label, lists })).clone())
    }
    fn checked(&self, index: u8, id: u32, crc: u32) -> Result<Vec<u8>> {
        let d = self.group(self.newest()?.id, index, id)?.ok_or_else(|| anyhow!("the OpenRS2 Archive does not have file {index}/{id}"))?;
        let got = crc32fast::hash(&d);
        anyhow::ensure!(got == crc, "the OpenRS2 Archive has another version of {index}/{id} (checksum {got:08x}, expected {crc:08x})");
        Ok(d)
    }
}
impl Source for LiveSource {
    fn label(&self) -> String {
        // Asked for with every picture, so this never waits for the network.
        self.newest.try_lock().ok().and_then(|n| n.as_ref().map(|n| n.label.clone())).unwrap_or_else(|| "OpenRS2 Archive".into())
    }
    fn nxt_layout(&self) -> bool {
        false
    }
    fn indexes(&self) -> Result<Vec<u8>> {
        Ok(self.newest()?.lists.iter().enumerate().filter(|x| x.1.is_some()).map(|x| x.0 as u8).collect())
    }
    fn table(&self, index: u8) -> Result<Vec<u8>> {
        let crc = self.newest()?.lists.get(index as usize).copied().flatten().ok_or_else(|| anyhow!("index {index} does not exist"))?;
        self.checked(255, index as u32, crc)
    }
    fn file(&self, index: u8, id: u32, info: Option<&crate::core::FileInfo>) -> Result<Option<Vec<u8>>> {
        info.map(|i| self.checked(index, id, i.crc)).transpose()
    }
    fn present(&self, _: u8) -> Result<Option<BTreeSet<u32>>> {
        Ok(None)
    }
}

// --------------------------------------------------------------------- sound

/// Asks the page for an output. It gives the ring of that to `sound_run`, or says `app_mute`.
pub fn sound(f: crate::audio::Feed) {
    tell("sound", &[("player", (Box::into_raw(Box::new(f)) as u32).into())]);
}
#[wasm_bindgen]
pub fn app_mute(player: u32) {
    // SAFETY: made by `sound`, and the page gives each one back once, here or in `sound_run`.
    drop(unsafe { Box::from_raw(player as *mut crate::audio::Feed) });
    due(Duration::ZERO);
}
/// A worker that keeps the ring of web/sound.js filled, a little ahead of what is heard.
#[wasm_bindgen]
pub fn sound_run(player: u32, ring: js_sys::SharedArrayBuffer, rate: f32) {
    // SAFETY: as above.
    let feed = unsafe { Box::from_raw(player as *mut crate::audio::Feed) };
    let count = js_sys::Int32Array::new_with_byte_offset_and_length(&ring, 0, 2);
    let data = js_sys::Float32Array::new_with_byte_offset(&ring, 8);
    let room = data.length() / 2;
    let ahead = ((rate * 0.12) as u32).min(room);
    let get = |i| js_sys::Atomics::load(&count, i).unwrap_or(0) as u32;
    let mut part = [0f32; 512];
    let step = part.len() as u32 / 2;
    let mut quiet = Instant::now();
    tell("loud", &[("on", true.into())]);
    loop {
        if feed.playing() {
            quiet = Instant::now();
        } else if quiet.elapsed() > Duration::from_secs(2) {
            tell("loud", &[("on", false.into())]);
            feed.wait();
            tell("loud", &[("on", true.into())]);
            quiet = Instant::now();
        }
        let mut at = get(0);
        while feed.playing() && at.wrapping_sub(get(1)) + step <= ahead {
            feed.fill(&mut part, rate as u32);
            // The ring is a whole number of parts.
            let k = at % room * 2;
            data.subarray(k, k + step * 2).copy_from(&part);
            at = at.wrapping_add(step);
            let _ = js_sys::Atomics::store(&count, 0, at as i32);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

// ------------------------------------------------------------------ settings

static STORED: OnceLock<Option<String>> = OnceLock::new();
/// The settings the browser kept.
pub fn stored() -> Option<String> {
    STORED.get().cloned().flatten()
}
pub fn store(settings: &str) {
    tell("settings", &[("text", settings.into())]);
}

// -------------------------------------------------------------------- window

struct Window {
    ctx: egui::Context,
    app: App,
    gl: Arc<glow::Context>,
    painter: egui_glow::Painter,
    canvas: web_sys::OffscreenCanvas,
    raw: egui::RawInput,
    held: egui::Modifiers,
    /// Of the canvas in pixels, and pixels for each point.
    size: [u32; 2],
    scale: f32,
    begin: Instant,
    cursor: egui::CursorIcon,
    full: bool,
}
thread_local! {
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
}
/// When the next picture is due, as milliseconds.
static DUE: AtomicU64 = AtomicU64::new(0);
fn due(after: Duration) {
    // The clocks of two workers can differ a little.
    if after.is_zero() {
        return DUE.store(0, Relaxed);
    }
    let now = Instant::now().0.as_millis() as u64;
    DUE.fetch_min(now.saturating_add(after.as_millis().min(1 << 40) as u64), Relaxed);
}

#[wasm_bindgen]
pub fn app_start(canvas: web_sys::OffscreenCanvas, settings: Option<String>, cores: u32) -> std::result::Result<(), JsValue> {
    let bad = |e: String| JsValue::from_str(&e);
    std::panic::set_hook(Box::new(|p| log(&format!("PANIC {p}"))));
    CORES.store(cores.clamp(2, 16), Relaxed);
    let _ = STORED.set(settings);
    rayon::ThreadPoolBuilder::new().num_threads(cores.clamp(2, 16) as usize).spawn_handler(for_rayon).build_global().map_err(|e| bad(e.to_string()))?;
    let look = Object::new();
    for (k, v) in [("alpha", false), ("depth", false), ("stencil", false), ("antialias", false)] {
        Reflect::set(&look, &k.into(), &v.into())?;
    }
    let gl: web_sys::WebGl2RenderingContext = canvas.get_context_with_context_options("webgl2", &look)?.ok_or_else(|| bad("This browser has no WebGL 2".into()))?.dyn_into()?;
    // Drawing into pictures with fine colours has to be asked for.
    gl.get_extension("EXT_color_buffer_float")?;
    gl.get_extension("OES_texture_float_linear")?;
    let gl = Arc::new(glow::Context::from_webgl2_context(gl));
    let painter = egui_glow::Painter::new(gl.clone(), "", None, false).map_err(|e| bad(e.to_string()))?;
    let ctx = egui::Context::default();
    ctx.set_request_repaint_callback(|i| due(i.delay));
    let app = App::on_the_web(&ctx, &gl);
    let raw = egui::RawInput { max_texture_side: Some(painter.max_texture_side()), focused: true, ..Default::default() };
    WINDOW.set(Some(Window { ctx, app, gl, painter, canvas, raw, held: Default::default(), size: [1, 1], scale: 1.0, begin: Instant::now(), cursor: Default::default(), full: false }));
    Ok(())
}

#[wasm_bindgen]
pub fn app_size(w: u32, h: u32, scale: f32, full: bool) {
    with(|a| {
        (a.size, a.scale, a.full) = ([w.max(1), h.max(1)], scale, full);
        a.canvas.set_width(w.max(1));
        a.canvas.set_height(h.max(1));
    });
}
fn with(f: impl FnOnce(&mut Window)) {
    WINDOW.with_borrow_mut(|w| {
        if let Some(w) = w {
            f(w);
            due(Duration::ZERO);
        }
    });
}
fn modifiers(bits: u32) -> egui::Modifiers {
    let [alt, ctrl, shift, meta] = [0, 1, 2, 3].map(|i| bits >> i & 1 == 1);
    egui::Modifiers { alt, ctrl, shift, mac_cmd: false, command: ctrl || meta }
}
/// `a` and `b` are the place of the mouse, or how far its wheel turned.
#[wasm_bindgen]
pub fn app_event(what: &str, a: f32, b: f32, number: u32, bits: u32, text: &str) {
    with(|w| {
        let m = modifiers(bits);
        if std::mem::replace(&mut w.held, m) != m {
            w.raw.events.push(egui::Event::ModifiersChanged(m));
        }
        let zoom = w.ctx.zoom_factor();
        let pos = egui::pos2(a / zoom, b / zoom);
        let e = &mut w.raw.events;
        match what {
            "move" => e.push(egui::Event::PointerMoved(pos)),
            "motion" => e.push(egui::Event::MouseMoved(egui::vec2(a, b))),
            "leave" => e.push(egui::Event::PointerGone),
            "down" | "up" => {
                use egui::PointerButton::*;
                let Some(button) = [Primary, Middle, Secondary, Extra1, Extra2].get(number as usize).copied() else { return };
                e.push(egui::Event::PointerMoved(pos));
                e.push(egui::Event::PointerButton { pos, button, pressed: what == "down", modifiers: m });
            }
            "wheel" => {
                let unit = [egui::MouseWheelUnit::Point, egui::MouseWheelUnit::Line, egui::MouseWheelUnit::Page][number.min(2) as usize];
                e.push(egui::Event::MouseWheel { unit, delta: egui::vec2(-a, -b), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: m });
            }
            "key" | "release" => {
                // What is printed on the key, and where it is, for letters that are not Latin.
                let (name, code) = text.split_once('\n').unwrap_or((text, ""));
                let at = egui::Key::from_name(code.strip_prefix("Key").or(code.strip_prefix("Digit")).unwrap_or(code));
                if let Some(key) = egui::Key::from_name(name).or_else(|| egui::Key::from_name(&name.to_uppercase())).or(at) {
                    e.push(egui::Event::Key { key, physical_key: at, pressed: what == "key", repeat: number == 1, modifiers: m });
                }
            }
            "text" => e.push(egui::Event::Text(text.into())),
            "paste" => e.push(egui::Event::Paste(text.into())),
            "copy" => e.push(egui::Event::Copy),
            "cut" => e.push(egui::Event::Cut),
            "focus" => {
                w.raw.focused = number == 1;
                e.push(egui::Event::WindowFocused(number == 1));
            }
            _ => {}
        }
    });
}
/// Sticks and triggers, the buttons held and those pressed just now.
#[wasm_bindgen]
pub fn app_pad(axes: Vec<f32>, held: u32, pressed: u32, sony: bool) {
    let Ok(axes) = axes.try_into() else { return };
    // Whether this needs a new picture depends on the page that is open.
    WINDOW.with_borrow(|w| {
        if let Some(w) = w {
            w.app.controller(axes, held, pressed, sony);
        }
    });
}
/// Files of a folder that was picked. The page gives them to as many readers as the answer has.
#[wasm_bindgen]
pub fn app_picked(name: String, names: Vec<String>, sizes: Vec<f64>) -> Vec<u32> {
    let files = names.into_iter().zip(sizes.into_iter().map(|s| s as u64)).collect();
    let p = Arc::new(Picked { name, files, queue: Default::default(), bell: Condvar::new() });
    let old = PICKED.lock().unwrap_or_else(|e| e.into_inner()).replace(p.clone());
    if let Some(o) = old {
        let mut q = o.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.1 = true;
        q.0.clear();
        drop(q);
        o.bell.notify_all();
    }
    with(|w| w.app.picked());
    (0..READERS).map(|_| Arc::into_raw(p.clone()) as u32).collect()
}

/// Called with every picture of the screen; does nothing when nothing changed.
#[wasm_bindgen]
pub fn app_frame() {
    if DUE.load(Relaxed) > Instant::now().0.as_millis() as u64 {
        return;
    }
    DUE.store(u64::MAX, Relaxed);
    WINDOW.with_borrow_mut(|w| {
        if let Some(w) = w {
            w.frame();
        }
    });
}
impl Window {
    fn frame(&mut self) {
        let mut raw = self.raw.take();
        let points = self.scale * self.ctx.zoom_factor();
        raw.screen_rect = Some(egui::Rect::from_min_size(Default::default(), egui::vec2(self.size[0] as f32, self.size[1] as f32) / points));
        raw.time = Some(self.begin.elapsed().as_secs_f64());
        let v = raw.viewports.entry(egui::ViewportId::ROOT).or_default();
        (v.native_pixels_per_point, v.fullscreen, v.focused) = (Some(self.scale), Some(self.full), Some(raw.focused));
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(raw, |ui| app.frame(ui));
        for c in std::mem::take(&mut out.platform_output.commands) {
            match c {
                egui::OutputCommand::CopyText(t) => tell("copy", &[("text", t.into())]),
                egui::OutputCommand::OpenUrl(u) => tell("open", &[("url", u.url.into())]),
                _ => {}
            }
        }
        if let Some(v) = out.viewport_output.get(&egui::ViewportId::ROOT) {
            for c in &v.commands {
                match c {
                    egui::ViewportCommand::Fullscreen(on) => tell("full", &[("on", (*on).into())]),
                    egui::ViewportCommand::CursorGrab(g) => tell("lock", &[("on", (*g != egui::CursorGrab::None).into())]),
                    _ => {}
                }
            }
        }
        let cursor = out.platform_output.cursor_icon;
        if cursor != std::mem::replace(&mut self.cursor, cursor) {
            tell("cursor", &[("name", css(cursor).into())]);
        }
        let list = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        unsafe {
            use glow::HasContext;
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
        self.painter.clear(self.size, [0.09, 0.1, 0.12, 1.0]);
        self.painter.paint_and_update_textures(self.size, out.pixels_per_point, &list, &mut out.textures_delta);
    }
}
fn css(c: egui::CursorIcon) -> &'static str {
    use egui::CursorIcon::*;
    match c {
        None => "none",
        PointingHand => "pointer",
        Text => "text",
        VerticalText => "vertical-text",
        Grab => "grab",
        Grabbing => "grabbing",
        Crosshair => "crosshair",
        Move | AllScroll => "move",
        NotAllowed | NoDrop => "not-allowed",
        Wait => "wait",
        Progress => "progress",
        Help => "help",
        ResizeHorizontal | ResizeColumn | ResizeEast | ResizeWest => "ew-resize",
        ResizeVertical | ResizeRow | ResizeNorth | ResizeSouth => "ns-resize",
        ResizeNeSw | ResizeNorthEast | ResizeSouthWest => "nesw-resize",
        ResizeNwSe | ResizeNorthWest | ResizeSouthEast => "nwse-resize",
        ZoomIn => "zoom-in",
        ZoomOut => "zoom-out",
        _ => "default",
    }
}
