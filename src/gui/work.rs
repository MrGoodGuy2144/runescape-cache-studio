//! Background work: single tasks and the picture loader for lists.
use super::Page;
use crate::cache::{Cache, Kind};
use crate::image2d::Img;
use crate::raster::Camera;
use anyhow::Result;
use eframe::egui;
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Condvar, Mutex, mpsc};

/// Asks for a new picture of the window when it goes away.
struct Wake(egui::Context);
impl Drop for Wake {
    fn drop(&mut self) {
        self.0.request_repaint();
    }
}

/// Something being computed on another thread.
pub struct Task<T>(mpsc::Receiver<T>);
impl<T: Send + 'static> Task<T> {
    pub fn new(ctx: &egui::Context, f: impl FnOnce() -> T + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        crate::sys::thread::spawn(move || {
            // Also when it dies: the window must notice that nothing comes. The sender goes first.
            let _wake = Wake(ctx);
            let tx = tx;
            let _ = tx.send(f());
        });
        Self(rx)
    }
    /// The result, once. `Err` when the thread died.
    pub fn poll(&self) -> Option<Result<T, ()>> {
        match self.0.try_recv() {
            Ok(v) => Some(Ok(v)),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(())),
        }
    }
}
/// Takes the result out of an optional task when it is ready.
pub fn take<T: Send + 'static>(t: &mut Option<Task<Result<T>>>) -> Option<Result<T>> {
    let r = t.as_ref()?.poll()?;
    *t = None;
    Some(r.unwrap_or_else(|_| Err(anyhow::anyhow!("an internal error stopped this, please report it"))))
}

pub fn to_texture(ctx: &egui::Context, name: &str, i: &Img) -> egui::TextureHandle {
    let c = egui::ColorImage::from_rgba_unmultiplied([i.w.max(1), i.h.max(1)], if i.px.is_empty() { &[0; 4] } else { &i.px });
    ctx.load_texture(name, c, egui::TextureOptions::LINEAR)
}

pub type Key = (Page, u32);
struct Queue<K> {
    jobs: Vec<K>,
    open: bool,
}
/// Makes pictures on a few threads, the most recently wanted ones first.
pub struct Loader<K> {
    name: &'static str,
    shared: Arc<(Mutex<Queue<K>>, Condvar)>,
    rx: mpsc::Receiver<(K, Option<Img>)>,
    done: HashMap<K, (u64, Option<egui::TextureHandle>)>,
    waiting: HashMap<K, u64>,
    frame: u64,
}
/// Small pictures of things.
pub type Thumbs = Loader<Key>;
/// Pixels of finished pictures that are kept although nothing shows them.
const ROOM: usize = 40_000_000;

pub const THUMB: usize = 96;

fn draw(c: &Cache, (page, id): Key) -> Result<Img> {
    let model = match page {
        Page::Data(Kind::Quest) | Page::Data(Kind::Achievement) => {
            let Page::Data(k) = page else { unreachable!() };
            let s = c.config(k, id)?.get("sprite").and_then(|v| v.as_u64()).unwrap_or(u32::MAX as u64);
            return draw(c, (Page::Sprites, s as u32));
        }
        Page::Sprites => {
            let all = c.sprite(id)?;
            return Ok(all.into_iter().find(|i| i.w > 0 && i.h > 0).unwrap_or(Img::new(1, 1)).shrink_to(THUMB * 2));
        }
        Page::Interfaces => return Ok(crate::interface::Interface::new(c, id)?.draw(c, false).img.shrink_to(THUMB * 2)),
        Page::Textures => return Ok(c.texture(id, THUMB * 2)?.shrink_to(THUMB * 2)),
        Page::Transmogs => {
            let t = crate::transmog::one(c, id).ok_or_else(|| anyhow::anyhow!("not on the list"))?;
            crate::transmog::thing_model(c, &t, 0)?
        }
        Page::Models => c.model(id)?,
        Page::Data(k) => c.config_model(k, id)?,
        _ => anyhow::bail!("no picture"),
    };
    Ok(c.scene(model, 128).render(THUMB, THUMB, &camera_for(c, page, id), 2))
}
/// Items start with the angles of their inventory icon.
pub fn camera_for(c: &Cache, page: Page, id: u32) -> Camera {
    let a = if page == Page::Data(Kind::Item) { c.icon_angles(id) } else { None };
    a.map_or(Camera::default(), |[pitch, yaw, roll]| Camera { pitch, yaw, roll, ..Default::default() })
}

pub fn thumbs(ctx: &egui::Context, cache: Arc<Cache>) -> Thumbs {
    Loader::new(ctx, "thumb", 3, move |k| draw(&cache, k).ok())
}

impl<K: Copy + Eq + Hash + Send + 'static> Loader<K> {
    pub fn new(ctx: &egui::Context, name: &'static str, threads: usize, draw: impl Fn(K) -> Option<Img> + Send + Sync + 'static) -> Self {
        let draw = Arc::new(draw);
        let shared = Arc::new((Mutex::new(Queue { jobs: vec![], open: true }), Condvar::new()));
        let (tx, rx) = mpsc::channel();
        for _ in 0..threads {
            let (shared, tx, ctx, draw) = (shared.clone(), tx.clone(), ctx.clone(), draw.clone());
            crate::sys::thread::spawn(move || {
                loop {
                    let mut q = shared.0.lock().unwrap();
                    let key = loop {
                        if !q.open {
                            return;
                        }
                        match q.jobs.pop() {
                            Some(k) => break k,
                            None => q = shared.1.wait(q).unwrap(),
                        }
                    };
                    drop(q);
                    // A damaged file must not take the loader down with it.
                    let img = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw(key))).ok().flatten();
                    if tx.send((key, img)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Self { name, shared, rx, done: HashMap::new(), waiting: HashMap::new(), frame: 0 }
    }
    /// Call once per frame.
    pub fn update(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        for (k, img) in self.rx.try_iter() {
            self.waiting.remove(&k);
            self.done.insert(k, (self.frame, img.map(|i| to_texture(ctx, self.name, &i))));
        }
        let now = self.frame;
        let pixels = |t: &Option<egui::TextureHandle>| t.as_ref().map_or(64, |t| t.resolution()[0] * t.resolution()[1]);
        if self.done.values().map(|d| pixels(&d.1)).sum::<usize>() > ROOM {
            self.done.retain(|_, v| v.0 + 60 > now);
        }
        // Forget requests for rows that have scrolled away.
        let old: Vec<K> = self.waiting.iter().filter(|w| *w.1 + 2 < now).map(|w| *w.0).collect();
        if !old.is_empty() {
            let mut q = self.shared.0.lock().unwrap();
            q.jobs.retain(|j| {
                let gone = old.contains(j);
                if gone {
                    self.waiting.remove(j);
                }
                !gone
            });
        }
    }
    /// The picture; None while loading. The inner None means there is no picture.
    pub fn get(&mut self, k: K) -> Option<Option<egui::TextureHandle>> {
        if let Some(d) = self.done.get_mut(&k) {
            d.0 = self.frame;
            return Some(d.1.clone());
        }
        if self.waiting.insert(k, self.frame).is_none() {
            self.shared.0.lock().unwrap().jobs.push(k);
            self.shared.1.notify_one();
        }
        None
    }
    /// Only when it is there already.
    pub fn peek(&mut self, k: K) -> Option<Option<egui::TextureHandle>> {
        let d = self.done.get_mut(&k)?;
        d.0 = self.frame;
        Some(d.1.clone())
    }
    pub fn busy(&self) -> bool {
        !self.waiting.is_empty()
    }
}
impl<K> Drop for Loader<K> {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap().open = false;
        self.shared.1.notify_all();
    }
}

/// Opens a folder in the system's file manager.
pub fn open_folder(p: &std::path::Path) {
    if crate::sys::WEB {
        return;
    }
    let p = if p.is_dir() { p } else { p.parent().unwrap_or(p) };
    let cmd = if cfg!(windows) { "explorer" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    if let Ok(mut c) = std::process::Command::new(cmd).arg(p).spawn() {
        crate::sys::thread::spawn(move || c.wait());
    }
}

/// Runs a system file dialog. macOS only allows that on the main thread.
pub fn dialog<T: Send + 'static>(ctx: &egui::Context, f: impl FnOnce() -> T + Send + 'static) -> Task<T> {
    if cfg!(target_os = "macos") {
        let (tx, rx) = mpsc::channel();
        let _ = tx.send(f());
        ctx.request_repaint();
        Task(rx)
    } else {
        Task::new(ctx, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_dead_thread_is_noticed() {
        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel();
        ctx.set_request_repaint_callback(move |_| _ = tx.send(()));
        let mut t: Option<Task<Result<()>>> = Some(Task::new(&ctx, || panic!("on purpose")));
        rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
        assert!(take(&mut t).unwrap().is_err());
    }
}
