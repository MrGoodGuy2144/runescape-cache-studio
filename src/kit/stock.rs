//! Models, animations and effects of a scene, read in the background and ready for the card.
use super::play::{Facts, State};
use super::{Act, Effect, Forged, Light, Part, Poses, Setup, Shape, Source};
use crate::anim::{Animation, Motion, Rest};
use crate::cache::{Kind, num};
use crate::core::idx;
use crate::gpu::street::Actor;
use crate::model::Model;
use crate::outfit;
use crate::particles::{Cloud, Face, LOOP, Source as Spray, Sprite, Vec3};
use crate::raster::{Scene, Surface};
use crate::transmog::size_of;
use crate::vfx;
use crate::world::{Figure, Mat, World, point, scaling, shift, times, turning, undo};
use anyhow::{Context, Result, anyhow, ensure};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

type Wake = Arc<dyn Fn() + Send + Sync>;
/// Threads that read at the same time.
const HANDS: usize = 3;
/// Seconds that particles of an effect are followed after its end, at most.
const LONGEST: f32 = 10.0;

pub struct Stock {
    shared: Arc<Shared>,
    /// Heights are 0 there.
    pub stage: bool,
}
struct Shared {
    world: Arc<World>,
    wardrobe: OnceLock<Result<outfit::Shared, String>>,
    store: Mutex<Store>,
}
/// A source as a name for what is kept of it.
#[derive(Clone, PartialEq)]
struct Key(Source);
impl Eq for Key {}
impl Hash for Key {
    fn hash<H: Hasher>(&self, h: &mut H) {
        std::mem::discriminant(&self.0).hash(h);
        match &self.0 {
            Source::Item(i) | Source::Npc(i) | Source::Object(i) | Source::Effect(i) | Source::Model(i) | Source::Forged(i) => i.hash(h),
            Source::Person(l) => (l.woman, &l.worn, &l.parts, &l.colours).hash(h),
        }
    }
}
enum Slot<T> {
    Busy,
    Done(Arc<T>),
    Failed(String),
}
impl<T> Slot<T> {
    fn done(&self) -> Option<&Arc<T>> {
        if let Slot::Done(t) = self { Some(t) } else { None }
    }
    fn of(r: Result<T>) -> Self {
        r.map_or_else(|e| Slot::Failed(format!("{e:#}")), |t| Slot::Done(Arc::new(t)))
    }
}
/// What something looks like.
struct Body {
    /// Nothing for what only lets loose particles.
    figure: Option<Figure>,
    /// Its own size and place, before anything the scene does.
    size: Mat,
    poses: Poses,
    height: f32,
    /// The model, and the kinds of particles.
    scene: Scene,
    rest: Rest,
    /// What could not be read of it.
    missing: Vec<String>,
    /// So that the card finds the pictures without reading them again.
    _keep: Vec<Arc<Surface>>,
}
/// An animation that goes round and round, and the same one with an end.
struct Move {
    round: Arc<Animation>,
    once: Arc<Animation>,
}
/// A source with an animation.
struct Pair {
    fits: bool,
    cloud: Option<Cloud>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
enum Job {
    Body(Key),
    Move(u32),
    Pair(Key, Option<u32>),
    Burst(u32),
}
/// Puts what was found into its place.
type Put<'a> = Box<dyn FnOnce(&mut Store) + 'a>;
#[derive(Default)]
struct Store {
    wake: Option<Wake>,
    jobs: VecDeque<Job>,
    /// Being worked on now.
    hands: Vec<Job>,
    threads: usize,
    /// The sources that are needed, with animations besides their own.
    wanted: HashMap<Key, HashSet<u32>>,
    effects: HashSet<u32>,
    /// Actors with animations they only play once.
    once: HashSet<(u32, u32)>,
    forged: HashMap<u32, Forged>,
    bodies: HashMap<Key, Slot<Body>>,
    moves: HashMap<u32, Slot<Move>>,
    pairs: HashMap<(Key, Option<u32>), Slot<Pair>>,
    bursts: HashMap<u32, Slot<Burst>>,
}
impl Store {
    fn body(&self, k: &Key) -> Option<&Arc<Body>> {
        self.bodies.get(k).and_then(Slot::done)
    }
    /// The animations of a source that may be seen.
    fn moves_of(&self, k: &Key) -> HashSet<u32> {
        let own = self.body(k).map(|b| b.poses);
        self.wanted.get(k).into_iter().flatten().copied().chain(own.into_iter().flat_map(all_poses)).collect()
    }
    /// Whether nobody is still reading it.
    fn read(&self, m: Option<u32>) -> bool {
        m.is_none_or(|m| self.moves.get(&m).is_some_and(|m| !matches!(m, Slot::Busy)))
    }
    fn add(&mut self, j: Job) {
        if !self.jobs.contains(&j) {
            self.jobs.push_back(j);
        }
    }
    /// Forgets what is not needed and begins with what is missing.
    fn go_on(&mut self) {
        let wanted: Vec<(Key, HashSet<u32>)> = self.wanted.keys().map(|k| (k.clone(), self.moves_of(k))).collect();
        let moves: HashSet<u32> = wanted.iter().flat_map(|w| w.1.iter().copied()).collect();
        let pairs: HashSet<(Key, Option<u32>)> = wanted.iter().flat_map(|(k, m)| m.iter().map(|m| Some(*m)).chain([None]).map(|m| (k.clone(), m))).collect();
        self.moves.retain(|m, _| moves.contains(m));
        self.bodies.retain(|k, _| self.wanted.contains_key(k));
        self.bursts.retain(|e, _| self.effects.contains(e));
        self.pairs.retain(|p, _| pairs.contains(p));
        for m in moves.into_iter().filter(|m| !self.moves.contains_key(m)).collect::<Vec<_>>() {
            self.moves.insert(m, Slot::Busy);
            self.add(Job::Move(m));
        }
        for (k, _) in wanted {
            if !self.bodies.contains_key(&k) {
                self.bodies.insert(k.clone(), Slot::Busy);
                self.add(Job::Body(k));
            }
        }
        for p in pairs {
            // Both have to be there first.
            if !self.pairs.contains_key(&p) && self.body(&p.0).is_some() && self.read(p.1) {
                self.pairs.insert(p.clone(), Slot::Busy);
                self.add(Job::Pair(p.0, p.1));
            }
        }
        for e in self.effects.iter().copied().collect::<Vec<_>>() {
            if !self.bursts.contains_key(&e) && self.body(&Key(Source::Effect(e))).is_some_and(|b| self.read(b.poses.idle)) {
                self.bursts.insert(e, Slot::Busy);
                self.add(Job::Burst(e));
            }
        }
        let Self { jobs, bodies, moves, pairs, bursts, .. } = self;
        jobs.retain(|j| match j {
            Job::Body(k) => bodies.contains_key(k),
            Job::Move(m) => moves.contains_key(m),
            Job::Pair(k, m) => pairs.contains_key(&(k.clone(), *m)),
            Job::Burst(e) => bursts.contains_key(e),
        });
    }
    /// Puts a result where it belongs, unless nobody wants it any more.
    fn failed(&mut self, j: &Job, why: String) {
        match j {
            Job::Body(k) => put(&mut self.bodies, k, Slot::Failed(why)),
            Job::Move(m) => put(&mut self.moves, m, Slot::Failed(why)),
            Job::Pair(k, m) => put(&mut self.pairs, &(k.clone(), *m), Slot::Failed(why)),
            Job::Burst(e) => put(&mut self.bursts, e, Slot::Failed(why)),
        }
    }
}
fn put<K: Eq + Hash, T>(all: &mut HashMap<K, Slot<T>>, k: &K, v: Slot<T>) {
    if let Some(s) = all.get_mut(k) {
        *s = v;
    }
}
fn all_poses(p: Poses) -> impl Iterator<Item = u32> {
    [p.idle, p.walk, p.run, p.back, p.right, p.left, p.idle_right, p.idle_left].into_iter().flatten()
}

impl Shared {
    fn store(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// More threads when there is more to do.
    fn hire(self: &Arc<Self>, s: &mut Store) {
        while s.threads < HANDS.min(s.jobs.len() + s.hands.len()) {
            s.threads += 1;
            let shared = self.clone();
            crate::sys::thread::spawn(move || shared.work());
        }
    }
    fn work(self: Arc<Self>) {
        loop {
            let mut s = self.store();
            let Some(job) = s.jobs.pop_front() else {
                s.threads -= 1;
                return;
            };
            s.hands.push(job.clone());
            drop(s);
            // A damaged file must not stop everything else.
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.make(&job)));
            let mut s = self.store();
            match done {
                Ok(put) => put(&mut s),
                Err(_) => s.failed(&job, "it cannot be read".into()),
            }
            if let Some(i) = s.hands.iter().position(|j| *j == job) {
                s.hands.swap_remove(i);
            }
            s.go_on();
            self.hire(&mut s);
            let wake = s.wake.clone();
            drop(s);
            if let Some(w) = wake {
                w();
            }
        }
    }
    fn make<'a>(&self, job: &'a Job) -> Put<'a> {
        match job {
            Job::Move(m) => {
                let r = Slot::of(self.read(*m));
                Box::new(move |s| put(&mut s.moves, m, r))
            }
            Job::Body(k) => {
                let recipe = if let Source::Forged(f) = &k.0 { self.store().forged.get(f).cloned() } else { None };
                let r = Slot::of(self.body(&k.0, recipe.as_ref()));
                Box::new(move |s| {
                    put(&mut s.bodies, k, r);
                    s.pairs.retain(|p, _| p.0 != *k);
                    // Changed again while it was made.
                    if let Source::Forged(f) = &k.0
                        && !alike(recipe.as_ref(), s.forged.get(f))
                        && s.bodies.contains_key(k)
                    {
                        s.add(Job::Body(k.clone()));
                    }
                })
            }
            Job::Pair(k, m) => {
                let (body, a) = {
                    let s = self.store();
                    (s.body(k).cloned(), m.and_then(|m| s.moves.get(&m)?.done().cloned()))
                };
                let r = body.as_ref().map(|b| pair(b, a.as_ref().map(|a| &*a.round)));
                Box::new(move |s| {
                    let key = (k.clone(), *m);
                    // Not when the body is another one by now.
                    match (r, s.body(k), &body) {
                        (Some(r), Some(a), Some(b)) if Arc::ptr_eq(a, b) => put(&mut s.pairs, &key, Slot::Done(Arc::new(r))),
                        _ => drop(s.pairs.remove(&key)),
                    }
                })
            }
            Job::Burst(e) => {
                let (body, a) = {
                    let s = self.store();
                    let b = s.body(&Key(Source::Effect(*e))).cloned();
                    let a = b.as_ref().and_then(|b| s.moves.get(&b.poses.idle?)?.done().cloned());
                    (b, a)
                };
                let r = Slot::of(body.map(|b| Burst::new(&b, a.as_ref().map(|a| &a.once))).context("the effect is gone"));
                Box::new(move |s| put(&mut s.bursts, e, r))
            }
        }
    }
    fn read(&self, id: u32) -> Result<Move> {
        let c = &self.world.c;
        let round = Arc::new(c.animation(id)?.looping());
        // Only classic ones go from their last picture back to the first.
        let once = if round.is_skeletal() {
            round.clone()
        } else {
            let mut a = c.animation(id)?;
            a.once = true;
            Arc::new(a)
        };
        Ok(Move { round, once })
    }
    fn wardrobe(&self) -> Result<&outfit::Shared> {
        self.wardrobe.get_or_init(|| outfit::Wardrobe::load(&self.world.c).map(Arc::new).map_err(|e| format!("{e:#}"))).as_ref().map_err(|e| anyhow!("{e}"))
    }
    fn body(&self, s: &Source, recipe: Option<&Forged>) -> Result<Body> {
        let (w, c) = (&*self.world, &*self.world.c);
        let mut size = scaling([1.0; 3]);
        let (mut ambient, mut missing, mut poses, mut top) = (0, vec![], Poses::default(), None);
        let first = |kind, id| c.own_animations(kind, id).first().map(|a| a.1);
        let model = match s {
            Source::Item(id) => {
                poses.idle = first(Kind::Item, *id);
                c.config_model(Kind::Item, *id)?
            }
            Source::Npc(id) => {
                let id = w.real(Kind::Npc, *id);
                let m = c.config(Kind::Npc, id)?;
                let [wide, high] = size_of(&m);
                size = scaling([wide, high, wide]);
                poses = num(&m, "animation_set").and_then(|s| self.set(s)).unwrap_or_default();
                poses.idle = poses.idle.or_else(|| first(Kind::Npc, id));
                c.config_model(Kind::Npc, id)?
            }
            Source::Object(id) => {
                let m;
                (m, size, ambient, poses.idle) = w.object(*id)?;
                m
            }
            Source::Effect(id) => {
                let [wide, high] = size_of(&c.config(Kind::Effect, *id)?);
                size = scaling([wide, high, wide]);
                poses.idle = first(Kind::Effect, *id);
                c.config_model(Kind::Effect, *id)?
            }
            Source::Model(id) => c.model(*id)?,
            Source::Person(l) => {
                let all = self.wardrobe()?;
                poses = self.person(all, l);
                let m;
                (m, missing) = outfit::model(c, all, l)?;
                // The top of the head, not of a cape or a staff.
                let mut bare = (**l).clone();
                bare.worn.retain(|s, _| !matches!(s, 1 | 3 | 5 | 14 | 18));
                top = outfit::model(c, all, &bare).ok().map(|m| m.0.bounds().1[1]);
                m
            }
            Source::Forged(_) => super::forge::forge(c, recipe.context("this model has been deleted")?)?,
        };
        let figure = w.figure(&model, ambient);
        let mut keep: Vec<Arc<Surface>> = figure.iter().flat_map(|f| &f.still().mesh.patches).filter_map(|p| w.surface(p.material)).collect();
        let kinds: HashSet<u32> = model.emitters.iter().map(|e| e.kind).collect();
        let sparks: HashMap<u32, Arc<Spray>> = kinds.into_iter().filter_map(|k| Some((k, Arc::new(Spray::load(c, k).ok()?)))).collect();
        keep.extend(sparks.values().flat_map(|s| s.materials()).filter_map(|m| w.dust(m)));
        ensure!(figure.is_some() || !sparks.is_empty(), "there is nothing to see of this one");
        let rest = Rest::new(&model);
        // As it stands: many are built in another pose.
        let height = top.unwrap_or_else(|| {
            let pose = poses.idle.and_then(|a| c.animation(a).ok()).filter(|a| a.fits(&model)).map(|a| a.pose(&model, &rest, 0.0));
            let place = |i: usize| pose.as_ref().map_or(model.verts[i].pos, |p| p[i].0);
            model.parts.iter().flat_map(|p| &p.index).map(|i| point(&size, place(*i as usize))[1]).fold(0.0, f32::max)
        });
        let scene = Scene { sparks, ..Scene::new(model, HashMap::new()) };
        Ok(Body { figure, size, poses, height, scene, rest, missing, _keep: keep })
    }
    /// Standing and going, as the game keeps it for creatures and weapons.
    fn set(&self, id: u32) -> Option<Poses> {
        let all = self.world.c.entries(idx::CONFIG, 32).ok()?;
        let m = crate::schema::animset().decode(&all.iter().find(|e| e.0 == id)?.1).ok()?;
        let good = |v: &serde_json::Value| v.as_u64().map(|a| a as u32).filter(|a| !matches!(a, 0x7fff | 0xffff | 0x7fff_ffff));
        let get = |k: &str| m.get(k).and_then(good);
        let both = |k: &str| m.get("stand_walk").and_then(|v| good(&v[k]));
        let more = || m.get("stand_variations").and_then(|v| good(&v.as_array()?.first()?["animation"]));
        let turn = get("turn");
        Some(Poses { idle: both("stand").or_else(more), walk: both("walk"), run: get("run"), back: get("walk_back"), right: get("walk_right"), left: get("walk_left"), idle_left: turn, idle_right: get("turn_other_way").or(turn) })
    }
    fn person(&self, w: &outfit::Wardrobe, l: &outfit::Look) -> Poses {
        let held = l.worn.get(&3).and_then(|i| w.pieces.get(i)).and_then(|p| p.stance).and_then(|s| self.set(s));
        // What the game uses with empty hands.
        let bare = Poses { idle: Some(808), walk: Some(819), run: Some(824), back: Some(820), right: Some(822), left: Some(821), idle_right: Some(823), idle_left: Some(823) };
        let Some(h) = held.filter(|h| h.idle.is_some() || h.walk.is_some()) else { return bare };
        // Sets without steps to the side go forwards instead.
        Poses { idle: h.idle.or(bare.idle), walk: h.walk.or(bare.walk), run: h.run.or(bare.run), ..h }
    }
}
fn pair(b: &Body, a: Option<&Animation>) -> Pair {
    let fits = a.is_none_or(|a| a.fits(&b.scene.model));
    let cloud = (!b.scene.sparks.is_empty()).then(|| Cloud::new(&b.scene, a.filter(|_| fits).map(|a| (a as &dyn Motion, &b.rest))));
    Pair { fits, cloud }
}
/// Whether both make the same model.
fn alike(a: Option<&Forged>, b: Option<&Forged>) -> bool {
    let (Some(a), Some(b)) = (a, b) else { return a.is_none() && b.is_none() };
    // Named one by one, so that nobody forgets what comes later. The light comes on top.
    let Forged { id: _, name: _, parts, light: _, scale, priority } = a;
    (scale, priority, parts.len()) == (&b.scale, &b.priority, b.parts.len()) && parts.iter().zip(&b.parts).all(|(a, b)| {
        let Part { name: _, shape, group: _, hidden, tiles, fine, scale, turn, invert, rides, colours, materials } = a;
        let shapes = match (shape, &b.shape) {
            (Shape::Mesh(a), Shape::Mesh(b)) if Arc::ptr_eq(a, b) => true,
            (a, b) => a == b,
        };
        shapes && (hidden, tiles, fine, scale, turn, invert, rides, colours, materials) == (&b.hidden, &b.tiles, &b.fine, &b.scale, &b.turn, &b.invert, &b.rides, &b.colours, &b.materials)
    })
}

/// The particles of an effect that begins and ends: there are none before, and the last ones
/// are left alone when the rest is gone.
struct Burst {
    /// Seconds of its model, and of the particles after that.
    end: f32,
    tail: f32,
    old: Option<Cloud>,
    new: Vec<Jet>,
}
/// An emitter of the newer kind: how the effect sits on it, and where it is at even steps.
struct Jet {
    kind: Arc<Spray>,
    seat: [Vec3; 3],
    path: Vec<[Vec3; 3]>,
}
/// Lets the older emitters go when the animation is over.
struct Ending<'a> {
    a: Option<&'a Arc<Animation>>,
    end: f32,
    all: f32,
}
impl Motion for Ending<'_> {
    fn key(&self) -> u32 {
        0
    }
    fn length(&self) -> f32 {
        self.all
    }
    fn pose(&self, m: &Model, rest: &Rest, t: f32) -> Vec<(Vec3, Vec3)> {
        match self.a {
            // Nothing comes from a triangle without a size.
            _ if t >= self.end => vec![([0.0; 3], [0.0; 3]); m.verts.len()],
            Some(a) => a.pose(m, rest, t),
            None => m.verts.iter().map(|v| (v.pos, v.normal)).collect(),
        }
    }
}
/// Pictures of an emitter in a second.
const PACE: f32 = 50.0;
impl Burst {
    fn new(b: &Body, a: Option<&Arc<Animation>>) -> Self {
        let a = a.filter(|a| a.fits(&b.scene.model));
        let s = &b.scene;
        let end = a.map_or(LOOP, |a| a.length.max(0.01));
        let tail = s.sparks.values().map(|s| s.lasts()).fold(0.0, f32::max).min(LONGEST);
        let part = |old: bool| s.sparks.iter().filter(|k| matches!(**k.1, Spray::Old(_)) == old).map(|(k, s)| (*k, s.clone())).collect::<HashMap<_, _>>();
        let (first, second) = (part(true), part(false));
        let old = (!first.is_empty()).then(|| {
            let s = Scene { sparks: first, ..Scene::new(s.model.clone(), HashMap::new()) };
            Cloud::new(&s, Some((&Ending { a, end, all: end + tail + 0.1 }, &b.rest)))
        });
        let on: Vec<_> = s.model.emitters.iter().filter_map(|e| Some((e, second.get(&e.kind)?))).collect();
        let few = Model { verts: on.iter().flat_map(|e| e.0.at.map(|i| s.model.verts[i as usize])).collect(), ..Default::default() };
        let corners = |i: usize, p: &dyn Fn(usize) -> Vec3| -> [Vec3; 3] { std::array::from_fn(|k| p(i * 3 + k)) };
        let mut new: Vec<Jet> = on.iter().enumerate().map(|(i, e)| Jet { kind: e.1.clone(), seat: seat(&corners(i, &|n| few.verts[n].pos)), path: vec![] }).collect();
        let steps = if new.is_empty() || a.is_none() { 1 } else { (end * PACE).ceil().clamp(1.0, 1000.0) as usize + 1 };
        for n in 0..steps {
            let pose = a.map(|a| a.pose(&few, &b.rest, (end * n as f32 / (steps - 1).max(1) as f32).min(end - 1e-3)));
            for (i, j) in new.iter_mut().enumerate() {
                j.path.push(corners(i, &|n| pose.as_ref().map_or(few.verts[n].pos, |p| p[n].0)));
            }
        }
        Self { end, tail, old, new }
    }
    fn at(&self, now: f32, speed: [f32; 2]) -> Vec<Sprite> {
        let mut out = vec![];
        if now < 0.0 || now >= self.end + self.tail {
            return out;
        }
        if let Some(c) = &self.old {
            out = c.at(now, speed);
        }
        for (n, j) in self.new.iter().enumerate() {
            let Spray::New(e) = &*j.kind else { continue };
            let at = |t: f32| {
                // Nothing is born before it begins or after its end, but what is there still has a place.
                if t == now || (0.0..=self.end).contains(&t) { j.frame(t.clamp(0.0, self.end) / self.end) } else { None }
            };
            e.sprites(n as u64, now, self.end, &at, speed, 6000, &mut out);
        }
        out
    }
}
impl Jet {
    fn frame(&self, part: f32) -> Option<vfx::Frame> {
        let last = self.path.len() - 1;
        let step = part * last as f32;
        let a = (step as usize).min(last);
        let (b, k) = ((a + 1).min(last), step - a as f32);
        let c: [Vec3; 3] = std::array::from_fn(|i| std::array::from_fn(|j| self.path[a][i][j] * (1.0 - k) + self.path[b][i][j] * k));
        let own = axes(&c)?;
        let pos = std::array::from_fn(|i| (c[0][i] + c[1][i] + c[2][i]) / 3.0);
        Some(vfx::Frame { turn: std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|n| own[i][n] * self.seat[n][j]).sum())), pos })
    }
}
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn unit(a: Vec3) -> Option<Vec3> {
    let l = dot(a, a).sqrt();
    (l > 1e-6).then(|| a.map(|x| x / l))
}
/// Right, up and back as columns, and how an effect sits on them: as in `particles`.
fn axes(c: &[Vec3; 3]) -> Option<[Vec3; 3]> {
    let to = |i: usize, j: usize| -> Vec3 { std::array::from_fn(|x| c[j][x] - c[i][x]) };
    let x = unit(to(1, 2))?;
    let y = unit(cross(to(0, 1), to(0, 2)))?;
    let z = cross(x, y);
    Some(std::array::from_fn(|i| [x[i], y[i], z[i]]))
}
fn seat(c: &[Vec3; 3]) -> [Vec3; 3] {
    let Some(own) = axes(c) else { return vfx::STILL };
    let [a, b, d] = own.map(|r| r[1]);
    let tilted = if b < -0.9999 {
        [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]]
    } else {
        let k = 1.0 / (1.0 + b);
        [[1.0 - a * a * k, a, -a * d * k], [-a, b, -d], [-a * d * k, d, 1.0 - d * d * k]]
    };
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|n| own[n][i] * tilted[n][j]).sum()))
}

/// Something of one moment, before anything is worked out.
struct Plan {
    id: u32,
    body: Arc<Body>,
    /// Its model can be seen, not only what is left of its particles.
    seen: bool,
    motion: Option<(Arc<Animation>, f32)>,
    mat: Mat,
    light: Option<Light>,
    puff: Option<(Puff, f32)>,
    speed: [f32; 2],
}
enum Puff {
    Cloud(Arc<Pair>),
    Burst(Arc<Burst>),
}
impl Plan {
    fn actor(&self) -> Option<Actor> {
        let figure = self.body.figure.as_ref().filter(|_| self.seen)?;
        let (form, bones) = match &self.motion {
            // The end is still a part of it, not the beginning again.
            Some((a, t)) => figure.pose(a, t.clamp(0.0, (a.length - 1e-3).max(0.0))),
            None => (figure.still(), None),
        };
        Some(Actor { form: form.clone(), mat: self.mat, bones: bones.map(Arc::new), light: self.light })
    }
    fn sprites(&self) -> Vec<Sprite> {
        let Some((p, t)) = &self.puff else { return vec![] };
        // Particles know the speed as the model sees it.
        let speed = undo(&self.mat).map_or([0.0; 2], |b| [0, 2].map(|i| b[i][0] * self.speed[0] + b[i][2] * self.speed[1]));
        let mut all = match p {
            Puff::Cloud(p) => p.cloud.as_ref().map_or(vec![], |c| c.at(*t, speed)),
            Puff::Burst(b) => b.at(*t, speed),
        };
        settle(&mut all, &self.mat);
        all
    }
}
/// Brings particles from a model into the world.
fn settle(all: &mut [Sprite], m: &Mat) {
    let way = |v: Vec3| -> Vec3 { std::array::from_fn(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2]) };
    let grow = dot(way([1.0, 0.0, 0.0]), cross(way([0.0, 1.0, 0.0]), way([0.0, 0.0, 1.0]))).abs().cbrt().max(1e-6);
    for s in all {
        let place = point(m, s.pos);
        s.sort = if s.sort == s.pos { place } else { point(m, s.sort) };
        s.pos = place;
        s.size = s.size.map(|v| v * grow);
        s.face = match s.face {
            Face::Camera => Face::Camera,
            Face::Along(v) => Face::Along(way(v)),
            Face::Flat(v) => Face::Flat(v.map(|v| way(v).map(|v| v / grow))),
        };
    }
}

impl Stock {
    pub fn new(world: Arc<World>, stage: bool) -> Self {
        Self { shared: Arc::new(Shared { world, wardrobe: OnceLock::new(), store: Mutex::default() }), stage }
    }
    /// The clothes, when somebody has read them already. Else they are read for the first person.
    pub fn lend(&self, w: outfit::Shared) {
        let _ = self.shared.wardrobe.set(Ok(w));
    }
    /// Begins to read what the setup needs and forgets what it no longer needs. Calls `wake`
    /// from another thread whenever something is ready. Cheap when nothing changed.
    pub fn want(&self, setup: &Setup, wake: &Arc<dyn Fn() + Send + Sync>) {
        let mut wanted: HashMap<Key, HashSet<u32>> = HashMap::new();
        let (mut effects, mut once, mut round) = (HashSet::new(), HashSet::new(), HashSet::new());
        for a in setup.actors.iter().filter(|a| !a.hidden) {
            let mut moves: HashSet<u32> = a.animation.into_iter().collect();
            let mut looks = vec![&a.source];
            round.extend(a.animation.map(|m| (a.id, m)));
            for k in a.tracks.values().flatten() {
                match &k.act {
                    Act::Animate(m) => {
                        moves.extend(m.active.into_iter().chain(all_poses(m.poses)));
                        round.extend(all_poses(m.poses).map(|p| (a.id, p)));
                        if let Some(id) = m.active {
                            if m.looping { &mut round } else { &mut once }.insert((a.id, id));
                        }
                    }
                    Act::Model(s) => looks.push(s),
                    Act::Effect(e) => {
                        wanted.entry(Key(Source::Effect(e.id))).or_default();
                        effects.insert(e.id);
                    }
                    _ => {}
                }
            }
            for s in looks {
                wanted.entry(Key(s.clone())).or_default().extend(&moves);
            }
        }
        once.retain(|o| !round.contains(o));
        let mut s = self.shared.store();
        s.wake = Some(wake.clone());
        for k in wanted.keys() {
            let Source::Forged(id) = k.0 else { continue };
            let now = setup.forged(id);
            let changed = !alike(now, s.forged.get(&id));
            match (now, s.forged.get_mut(&id)) {
                (Some(f), Some(old)) if !changed => old.light = f.light,
                (Some(f), _) => drop(s.forged.insert(id, f.clone())),
                (None, _) => drop(s.forged.remove(&id)),
            }
            // The old one stays until the new one is there. What is being made now is made again after that.
            if changed && s.bodies.contains_key(k) && !s.hands.contains(&Job::Body(k.clone())) {
                s.add(Job::Body(k.clone()));
            }
        }
        s.forged.retain(|id, _| wanted.contains_key(&Key(Source::Forged(*id))));
        if (&s.wanted, &s.effects) != (&wanted, &effects) {
            (s.wanted, s.effects) = (wanted, effects);
            s.go_on();
        }
        s.once = once;
        self.shared.hire(&mut s);
    }
    /// Something is still being read.
    pub fn busy(&self) -> bool {
        let s = self.shared.store();
        !s.jobs.is_empty() || !s.hands.is_empty()
    }
    /// What cannot be shown, and why.
    pub fn problems(&self) -> Vec<(Source, String)> {
        let s = self.shared.store();
        let mut out: Vec<(Source, String)> = vec![];
        let misfit = |k: &Key, m: &u32| s.pairs.get(&(k.clone(), Some(*m))).and_then(Slot::done).is_some_and(|p| !p.fits);
        for (k, b) in &s.bodies {
            match b {
                Slot::Failed(e) => out.push((k.0.clone(), e.clone())),
                Slot::Done(b) if !b.missing.is_empty() => out.push((k.0.clone(), format!("cannot be read: {}", b.missing.join(", ")))),
                _ => {}
            }
        }
        for (k, chosen) in &s.wanted {
            for m in s.moves_of(k) {
                if let Some(Slot::Failed(e)) = s.moves.get(&m) {
                    out.push((k.0.clone(), format!("animation {m}: {e}")));
                }
            }
            // Only those somebody has chosen, and not when another look of the actor uses it.
            for m in chosen {
                if misfit(k, m) && s.wanted.iter().all(|(o, w)| !w.contains(m) || misfit(o, m)) {
                    out.push((k.0.clone(), format!("animation {m} is made for other bones and does not move it")));
                }
            }
        }
        out.sort_by_cached_key(|o| (format!("{:?}", o.0), o.1.clone()));
        out
    }
    fn plans(&self, state: &State, clock: f32) -> Vec<Plan> {
        let s = self.shared.store();
        // Nothing when it is still being read. Without an animation, or with a broken one, it is at rest.
        let step = |k: &Key, m: Option<(u32, f32)>, once: bool| {
            let motion = match m.map(|(m, t)| (s.moves.get(&m), t)) {
                Some((Some(Slot::Busy), _)) => return None,
                Some((Some(Slot::Done(m)), t)) => Some((if once { &m.once } else { &m.round }.clone(), t)),
                _ => None,
            };
            let p = s.pairs.get(&(k.clone(), m.map(|m| m.0))).and_then(Slot::done).cloned();
            Some((motion.filter(|_| p.as_ref().is_none_or(|p| p.fits)), p))
        };
        let mut out = vec![];
        for a in &state.actors {
            let feet = times(&shift(a.pos), &times(&turning(a.facing + std::f32::consts::PI), &scaling([a.scale; 3])));
            let key = Key(a.source.clone());
            if let Some(body) = s.body(&key)
                && let Some((motion, p)) = step(&key, a.motion, a.motion.is_some_and(|m| s.once.contains(&(a.id, m.0))))
            {
                let t = motion.as_ref().map_or(clock, |m| m.1);
                let light = if let Source::Forged(f) = &a.source { s.forged.get(f).and_then(|f| f.light) } else { None };
                out.push(Plan { id: a.id, body: body.clone(), seen: true, motion, mat: times(&feet, &body.size), light, puff: p.map(|p| (Puff::Cloud(p), t)), speed: a.speed });
            }
            for (Effect { id, looping, height }, t) in &a.effects {
                let key = Key(Source::Effect(*id));
                let Some(body) = s.body(&key) else { continue };
                let Some((mut motion, p)) = step(&key, body.poses.idle.map(|m| (m, *t)), !looping) else { continue };
                let (mut seen, mut puff) = (true, None);
                if *looping {
                    if let Some(m) = &mut motion {
                        m.1 = m.1.rem_euclid(m.0.length.max(0.01));
                    }
                    puff = p.map(|p| (Puff::Cloud(p), *t));
                } else if let Some(b) = s.bursts.get(id).and_then(Slot::done) {
                    seen = *t < b.end;
                    puff = Some((Puff::Burst(b.clone()), *t));
                }
                let mat = times(&shift([0.0, *height, 0.0]), &times(&feet, &body.size));
                out.push(Plan { id: a.id, body: body.clone(), seen, motion, mat, light: None, puff, speed: a.speed });
            }
        }
        out
    }
    /// Everything of a moment for `gpu::street::Look`. What is not there yet is left out.
    /// `seconds` of the scene move the particles of whatever has no animation.
    pub fn show_at(&self, s: &State, seconds: f32) -> (Vec<Actor>, Vec<Sprite>) {
        let all: Vec<(Option<Actor>, Vec<Sprite>)> = self.plans(s, seconds).par_iter().map(|p| (p.actor(), p.sprites())).collect();
        let (mut actors, mut sprites) = (vec![], vec![]);
        for (a, d) in all {
            actors.extend(a);
            sprites.extend(d);
        }
        (actors, sprites)
    }
    /// The same at the beginning of the scene.
    pub fn show(&self, s: &State) -> (Vec<Actor>, Vec<Sprite>) {
        self.show_at(s, 0.0)
    }
    /// Which actor of the state a line from the eye meets first, and how far away.
    pub fn hit(&self, s: &State, eye: [f32; 3], way: [f32; 3]) -> Option<(u32, f32)> {
        let way = unit(way)?;
        let near = |c: Vec3, r: f32| {
            let v = std::array::from_fn(|i| c[i] - eye[i]);
            let t = dot(v, way);
            (dot(v, v) - t * t <= r * r && t + r > 0.0).then_some(t.max(0.0))
        };
        let far = self.plans(s, 0.0).into_par_iter().filter_map(|p| {
            let Some(a) = p.actor() else {
                // Only particles: about where they come from.
                return near(point(&p.mat, [0.0, 100.0, 0.0]), 150.0).filter(|_| p.seen).map(|t| (p.id, t));
            };
            let (c, r) = a.extent();
            near(c, r)?;
            meet(&a, eye, way).map(|t| (p.id, t))
        });
        far.min_by(|a, b| a.1.total_cmp(&b.1))
    }
}
impl Drop for Stock {
    fn drop(&mut self) {
        let mut s = self.shared.store();
        (s.wanted, s.effects, s.wake) = Default::default();
        s.go_on();
    }
}
/// How far away a line meets it, in the pose it has.
fn meet(a: &Actor, eye: Vec3, way: Vec3) -> Option<f32> {
    let m = &a.form.mesh;
    let place = |i: usize| match a.bones.as_ref().filter(|_| !m.skin.is_empty()) {
        Some(b) => {
            let s = &m.skin[i];
            let mut sum = [0.0; 3];
            for (n, k) in s.bones.iter().zip(s.share).filter(|k| k.1 > 0) {
                let p = b.get(*n as usize).map_or(s.pos, |b| point(b, s.pos));
                (0..3).for_each(|i| sum[i] += p[i] * k as f32 / 255.0);
            }
            point(&a.mat, sum)
        }
        None => point(&a.mat, m.corners[i].pos),
    };
    let at: Vec<Vec3> = (0..m.corners.len()).map(place).collect();
    let minus = |a: Vec3, b: Vec3| -> Vec3 { std::array::from_fn(|i| a[i] - b[i]) };
    let mut best: Option<f32> = None;
    for [a, b, c] in m.index.as_chunks::<3>().0.iter().map(|t| t.map(|i| at[i as usize])) {
        let (u, v, s) = (minus(b, a), minus(c, a), minus(eye, a));
        let h = cross(way, v);
        let d = dot(u, h);
        if d.abs() < 1e-9 {
            continue;
        }
        let q = cross(s, u);
        let (x, y, t) = (dot(s, h) / d, dot(way, q) / d, dot(v, q) / d);
        if x >= 0.0 && y >= 0.0 && x + y <= 1.0 && t > 0.0 && best.is_none_or(|b| t < b) {
            best = Some(t);
        }
    }
    best
}
impl Facts for Stock {
    /// Of one round, without a last picture that is the same as the first. 0 for a broken one.
    fn length(&self, animation: u32) -> Option<f32> {
        match self.shared.store().moves.get(&animation)? {
            Slot::Busy => None,
            Slot::Done(m) => Some(m.round.length),
            Slot::Failed(_) => Some(0.0),
        }
    }
    fn effect_length(&self, effect: u32) -> Option<f32> {
        let s = self.shared.store();
        if let Slot::Failed(_) = s.bodies.get(&Key(Source::Effect(effect)))? {
            return Some(0.0);
        }
        match s.bursts.get(&effect)? {
            Slot::Busy => None,
            Slot::Done(b) => Some(b.end + b.tail),
            Slot::Failed(_) => Some(0.0),
        }
    }
    fn poses(&self, s: &Source) -> Poses {
        self.shared.store().body(&Key(s.clone())).map(|b| b.poses).unwrap_or_default()
    }
    /// Before the scale of the actor.
    fn height(&self, s: &Source) -> Option<f32> {
        match self.shared.store().bodies.get(&Key(s.clone()))? {
            Slot::Busy => None,
            Slot::Done(b) => Some(b.height),
            Slot::Failed(_) => Some(0.0),
        }
    }
    fn ground(&self, level: u8, x: f32, z: f32) -> f32 {
        if self.stage { 0.0 } else { self.shared.world.stand(level, x, z) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::{Actor as Thing, Key as KeyFrame, Moves, Track};
    #[test]
    fn same_recipe() {
        let mesh = Arc::new(crate::kit::Raw { verts: vec![[1.0; 3]], ..Default::default() });
        let part = |shape| Part { shape, ..Default::default() };
        let a = Forged { id: 1, parts: vec![part(Shape::Model(5)), part(Shape::Mesh(mesh.clone()))], ..Default::default() };
        let mut b = a.clone();
        (b.name, b.parts[0].group, b.light) = ("New".into(), 7, Some(Light { ambient: 1.0, sun: 1.0, from: [0.0, 1.0, 0.0] }));
        assert!(alike(Some(&a), Some(&b)) && alike(None, None) && !alike(Some(&a), None));
        // The same content in another place is the same as well.
        b.parts[1].shape = Shape::Mesh(Arc::new((*mesh).clone()));
        assert!(alike(Some(&a), Some(&b)));
        b.parts[1].turn[0] = 5.0;
        assert!(!alike(Some(&a), Some(&b)));
    }
    #[test]
    fn reads_what_is_needed() {
        let (a, e) = (Key(Source::Model(1)), Key(Source::Effect(2)));
        let body = |idle| {
            let m = Model { verts: vec![Default::default()], ..Default::default() };
            let rest = Rest::new(&m);
            Slot::Done(Arc::new(Body { figure: None, size: scaling([1.0; 3]), poses: Poses { idle, ..Default::default() }, height: 0.0, scene: Scene::new(m, HashMap::new()), rest, missing: vec![], _keep: vec![] }))
        };
        let mut s = Store { wanted: [(a.clone(), [5].into()), (e.clone(), [].into())].into(), effects: [2].into(), ..Default::default() };
        let next = |s: &mut Store| {
            s.go_on();
            std::mem::take(&mut s.jobs).into_iter().collect::<HashSet<_>>()
        };
        assert!(next(&mut s) == [Job::Move(5), Job::Body(a.clone()), Job::Body(e.clone())].into());
        assert!(next(&mut s).is_empty(), "nothing is asked for twice");
        // Its own animation comes to light with the model, the particles after that.
        put(&mut s.bodies, &e, body(Some(9)));
        assert!(next(&mut s) == [Job::Move(9), Job::Pair(e.clone(), None)].into());
        // A broken one stops nothing.
        s.failed(&Job::Move(9), "broken".into());
        assert!(next(&mut s) == [Job::Burst(2), Job::Pair(e.clone(), Some(9))].into());
        // Nobody wants the effect any more; what comes in late is thrown away.
        (s.wanted, s.effects) = ([(a.clone(), [5].into())].into(), [].into());
        assert!(next(&mut s).is_empty());
        put(&mut s.bodies, &e, body(None));
        assert!(!s.bodies.contains_key(&e) && !s.moves.contains_key(&9) && s.moves.contains_key(&5) && s.pairs.is_empty() && s.bursts.is_empty());
    }
    #[test]
    fn particles_go_along() {
        let dot = |face| Sprite { pos: [0.0, 10.0, -100.0], size: [4.0, 8.0], angle: 0.3, colour: [1.0; 4], material: -1, face, glow: true, sort: [0.0; 3], tile: [0.0, 0.0, 1.0, 1.0] };
        let mut all = [dot(Face::Along([0.0, 0.0, -1.0])), dot(Face::Flat([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]))];
        all[1].sort = all[1].pos;
        // Twice as large, and what looked to the south looks to the east.
        let m = times(&shift([1000.0, 0.0, 2000.0]), &times(&turning(std::f32::consts::FRAC_PI_2 + std::f32::consts::PI), &scaling([2.0; 3])));
        settle(&mut all, &m);
        let near = |a: Vec3, b: Vec3| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01);
        assert!(near(all[0].pos, [1200.0, 20.0, 2000.0]) && near(all[0].sort, [1000.0, 0.0, 2000.0]), "{all:?}");
        assert!((all[0].size[1] - 16.0).abs() < 1e-3 && all[1].sort == all[1].pos);
        let (Face::Along(v), Face::Flat([a, b])) = (all[0].face, all[1].face) else { panic!() };
        assert!(v[0] > 1.9 && near(a, [0.0, 0.0, 1.0]) && near(b, [0.0, 1.0, 0.0]), "{v:?} {a:?}");
    }
    #[test]
    fn effects_sit_as_in_the_viewer() {
        // Tilted, but not turned round, whichever corner comes first.
        for c in [[[-40.0, 29.0, -40.0], [0.0, 29.0, 40.0], [40.0, 29.0, -40.0]], [[8.0, 5.0, -5.0], [0.0, 5.0, -18.0], [-8.0, 5.0, -5.0]]] {
            let j = Jet { kind: Arc::new(Spray::Old(Default::default())), seat: seat(&c), path: vec![c, c.map(|p| [p[0], p[1] + 10.0, p[2]])] };
            let f = j.frame(0.5).unwrap();
            assert!(f.turn.iter().flatten().zip(vfx::STILL.iter().flatten()).all(|(a, b)| (a - b).abs() < 1e-4));
            assert!((f.pos[1] - c[0][1] - 5.0).abs() < 1e-3);
        }
    }

    #[cfg(target_os = "linux")]
    mod pictures {
        use super::*;
        use crate::cache::Cache;
        use crate::gpu::street::{Look, Street};
        use crate::image2d::Img;
        use crate::kit::Stage;
        use crate::kit::play::Shown;
        use crate::world::{Show, TILE, horizon};
        use crate::sys::Instant;
use std::time::Duration;

        const SIZE: [usize; 2] = [1280, 720];
        fn open() -> Arc<World> {
            let c = Cache::new(crate::source::open_dir(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").as_ref()).unwrap(), None);
            Arc::new(World::new(Arc::new(c), 512).unwrap())
        }
        fn save(name: &str, i: &Img) {
            if let Some(out) = std::env::var_os("RSCT_OUT") {
                std::fs::write(std::path::Path::new(&out).join(format!("{name}.png")), i.png().unwrap()).unwrap();
            }
        }
        /// Reads everything for these, as if they were actors of a scene.
        fn ready(stock: &Stock, list: &[Shown]) {
            let mut s = Setup::default();
            for a in list {
                let mut t = Thing { id: a.id, source: a.source.clone(), ..Default::default() };
                if let Some((m, _)) = a.motion {
                    t.tracks.insert(Track::Animate, vec![KeyFrame { tick: 0.0, act: Act::Animate(Moves { active: Some(m), looping: true, ..Default::default() }) }]);
                }
                for (e, _) in &a.effects {
                    t.tracks.entry(Track::Effect1).or_default().push(KeyFrame { tick: 0.0, act: Act::Effect(*e) });
                }
                s.actors.push(t);
            }
            let wake: Wake = Arc::new(|| ());
            let t = Instant::now();
            stock.want(&s, &wake);
            while stock.busy() {
                assert!(t.elapsed() < Duration::from_secs(90), "still reading");
                std::thread::sleep(Duration::from_millis(5));
            }
            println!("read in {:?}, problems {:?}", t.elapsed(), stock.problems());
        }
        fn person(w: &World, name: &str) -> (Source, outfit::Shared) {
            let all = Arc::new(outfit::Wardrobe::load(&w.c).unwrap());
            let mut l = outfit::Look::default();
            all.put_on(&mut l, all.presets.iter().find(|p| p.name.contains(name)).unwrap_or(&all.presets[0]));
            (Source::Person(Box::new(l)), all)
        }
        fn npc(w: &World, name: &str) -> Source {
            Source::Npc(w.c.list(Kind::Npc).unwrap().iter().find(|r| r.name == name).unwrap_or_else(|| panic!("no {name}")).id)
        }
        fn look(world: &Arc<World>, block: Vec<Arc<crate::world::Block>>, eye: [f32; 3], to: [f32; 3]) -> Look {
            let d: [f32; 3] = std::array::from_fn(|i| to[i] - eye[i]);
            let air = block[0].air;
            Look { world: world.clone(), blocks: block, ahead: vec![], show: Show::default(), without: None, actors: vec![], sprites: vec![], eye, yaw: d[0].atan2(d[2]), pitch: d[1].atan2(d[0].hypot(d[2])), wide: 0.4, air, sky: None, far: 400.0 * TILE, size: SIZE, samples: 4, shadows: true, mid: to, shade: 28.0 * TILE, idle: false, seconds: 0.0, keep: true }
        }
        fn draw(gl: &eframe::glow::Context, street: &Street, l: &Look) -> Img {
            street.try_paint(gl, l, [0, 0, SIZE[0] as i32, SIZE[1] as i32], Duration::from_secs(60)).unwrap();
            assert!(!street.unfinished());
            street.picture.lock().unwrap().take().expect("a picture")
        }

        /// RSCT_CACHE=folder RSCT_OUT=folder cargo test -- --ignored kit_stage
        #[test]
        #[ignore]
        fn kit_stage() {
            let Some((gl, _keep)) = crate::gpu::offscreen::context(SIZE.map(|v| v as i32)) else { return println!("no card here, nothing tested") };
            let w = open();
            let stock = Stock::new(w.clone(), true);
            let (man, all) = person(&w, "Necromancy");
            stock.lend(all);
            let at = |id: u32, x: f32, z: f32, source: Source| Shown { id, source, pos: [x * TILE, 0.0, z * TILE], scale: 1.0, facing: std::f32::consts::PI, ..Default::default() };
            let effect = |id: u32| Effect { id, looping: false, height: 0.0 };
            let mut list = vec![
                at(1, 29.0, 32.0, man.clone()),
                at(2, 30.5, 32.5, man.clone()),
                at(3, 32.0, 32.0, npc(&w, "Hans")),
                at(4, 33.0, 31.0, Source::Item(4151)),
                at(5, 34.0, 32.5, npc(&w, "Ghost")),
                at(6, 35.5, 33.5, man.clone()),
                at(7, 38.5, 34.5, npc(&w, "General Graardor")),
                at(8, 27.0, 33.0, Source::Object(1276)),
            ];
            (list[0].facing, list[1].facing) = (0.0, std::f32::consts::FRAC_PI_2);
            list[5].effects = vec![(effect(9516), 1.2)];
            ready(&stock, &list);
            for (i, a) in list.iter_mut().enumerate() {
                let p = stock.poses(&a.source);
                a.motion = if i == 0 { p.walk } else { p.idle }.map(|m| (m, 0.35));
                println!("{}: height {:?}, {p:?}", a.id, stock.height(&a.source));
            }
            println!("effect takes {:?}", stock.effect_length(9516));
            let street = Street::default();
            let show = |list: &[Shown]| stock.show_at(&State { actors: list.to_vec(), camera: None }, 1.0);
            let picture = |name: &str, stage: &Stage, sky: Option<u32>, list: &[Shown], eye: Vec3, to: Vec3| {
                let b = Arc::new(w.stage(stage));
                let mut l = look(&w, vec![b], eye, to);
                l.sky = sky.map(|m| Arc::new(crate::backdrop::Sky::dome(&w.c, m, 512).unwrap()));
                if let Some(s) = &l.sky {
                    l.air.fog = horizon(s);
                }
                (l.actors, l.sprites) = show(list);
                println!("{name}: {} actors, {} particles", l.actors.len(), l.sprites.len());
                let i = draw(&gl, &street, &l);
                save(name, &i);
                (i, l)
            };
            let (eye, to) = ([32.5 * TILE, 1900.0, 24.0 * TILE], [32.8 * TILE, 500.0, 33.0 * TILE]);
            let green = Stage { colour: [0, 177, 64], ..Default::default() };
            let (i, l) = picture("green", &green, None, &list, eye, to);
            // Exactly that colour, all around and on most of the floor.
            let same = i.px.as_chunks::<4>().0.iter().filter(|p| p[..3] == [0, 177, 64]).count();
            println!("{} of {} pixels are green", same, i.w * i.h);
            assert!(same * 2 > i.w * i.h && i.px[..3] == [0, 177, 64] && i.px[i.px.len() - 4..][..3] == [0, 177, 64]);
            // The effect is only particles.
            assert_eq!((l.actors.len(), l.sprites.len() > 1500), (8, true));
            // Pointing at the middle of each of them.
            for a in &list {
                let h = stock.height(&a.source).unwrap() * 0.5;
                let way = [a.pos[0] - eye[0], h - eye[1], a.pos[2] - eye[2]];
                println!("hit {}: {:?}", a.id, stock.hit(&State { actors: list.clone(), camera: None }, eye, way));
            }
            let (bare, _) = picture("bare", &Stage { bare: true, ..green.clone() }, None, &list[..1], eye, to);
            assert!(bare.px.as_chunks::<4>().0.iter().any(|p| p[..3] != [0, 177, 64]));
            let ground = crate::backdrop::grounds(&w.c).unwrap().iter().find(|g| g.name.contains("grass")).unwrap().material;
            let sky = crate::backdrop::skies(&w.c).unwrap()[0].model;
            picture("grass", &Stage { ground: Some(ground), sky: Some(sky), ..Default::default() }, Some(sky), &list, eye, to);
            picture("person", &Stage::default(), None, &list[..2], [29.8 * TILE, 900.0, 28.5 * TILE], [29.8 * TILE, 450.0, 32.0 * TILE]);
            picture("ghost", &Stage::default(), None, &list[2..5], [33.8 * TILE, 900.0, 28.5 * TILE], [33.5 * TILE, 450.0, 32.0 * TILE]);
            // One effect from its beginning to its end.
            let mut one = list[5].clone();
            for t in [0.0, 0.3, 0.9, 1.7, 2.2, 10.0] {
                one.effects[0].1 = t;
                picture(&format!("effect-{t}"), &Stage::default(), None, std::slice::from_ref(&one), [35.5 * TILE, 1200.0, 28.0 * TILE], [35.5 * TILE, 450.0, 33.5 * TILE]);
            }
        }
        /// The same person in the world, also in the shade of others.
        #[test]
        #[ignore]
        fn kit_world() {
            let Some((gl, _keep)) = crate::gpu::offscreen::context(SIZE.map(|v| v as i32)) else { return println!("no card here, nothing tested") };
            let w = open();
            let stock = Stock::new(w.clone(), false);
            let (man, all) = person(&w, "Necromancy");
            stock.lend(all);
            let blocks: Vec<_> = [(50, 50), (50, 49)].into_par_iter().map(|p| Arc::new(w.block(p).unwrap())).collect();
            let place = |x: f32, z: f32| [x * TILE, stock.ground(0, x * TILE, z * TILE), z * TILE];
            let mut list: Vec<Shown> = [(3222.5, 3218.5), (3224.5, 3219.5), (3220.5, 3221.5)].iter().enumerate().map(|(i, p)| Shown { id: i as u32, source: man.clone(), pos: place(p.0, p.1), scale: 1.0, facing: 2.6, ..Default::default() }).collect();
            list[1].effects = vec![(Effect { id: 9516, looping: false, height: 0.0 }, 1.2)];
            ready(&stock, &list);
            for (a, t) in list.iter_mut().zip([0.1, 0.4, 0.8]) {
                a.motion = stock.poses(&a.source).walk.map(|m| (m, t));
            }
            let (eye, to) = ([3225.5 * TILE, list[0].pos[1] + 900.0, 3213.0 * TILE], [3222.5 * TILE, list[0].pos[1] + 450.0, 3219.0 * TILE]);
            let street = Street::default();
            let mut l = look(&w, blocks, eye, to);
            (l.far, l.sky) = (100.0 * TILE, l.air.sky.and_then(|s| w.sky(s, 512)));
            (l.show.people, l.idle) = (true, true);
            let empty = draw(&gl, &street, &l);
            (l.actors, l.sprites) = stock.show(&State { actors: list, camera: None });
            let full = draw(&gl, &street, &l);
            save("world", &full);
            // From farther away, with the shadows that reach far.
            let mut high = Look { eye: [3225.0 * TILE, to[1] + 9000.0, 3214.0 * TILE], shade: 90.0 * TILE, ..l.clone() };
            let d: Vec3 = std::array::from_fn(|i| to[i] - high.eye[i]);
            (high.yaw, high.pitch, high.wide, high.mid) = (d[0].atan2(d[2]), d[1].atan2(d[0].hypot(d[2])), 0.2, [3260.0 * TILE, to[1], 3180.0 * TILE]);
            save("world-far", &draw(&gl, &street, &high));
            // And everything as before when they are gone.
            (l.actors, l.sprites) = (vec![], vec![]);
            let again = draw(&gl, &street, &l);
            let far = |a: &Img, b: &Img| a.px.iter().zip(&b.px).filter(|(a, b)| a.abs_diff(**b) > 2).count();
            println!("{} numbers differ with them, {} without", far(&empty, &full), far(&empty, &again));
            assert!(far(&empty, &full) > 20_000 && far(&empty, &again) < 50);
        }
        /// The same person in the same pose as in the Model viewer, side by side.
        #[test]
        #[ignore]
        fn kit_like_the_viewer() {
            let Some((gl, _keep)) = crate::gpu::offscreen::context(SIZE.map(|v| v as i32)) else { return println!("no card here, nothing tested") };
            let w = open();
            let (man, all) = person(&w, &std::env::var("RSCT_WHO").unwrap_or("Necromancy".into()));
            let Source::Person(l) = &man else { panic!() };
            let (s, _) = outfit::scene(&w.c, &all, l, 512).unwrap();
            let stock = Stock::new(w.clone(), true);
            stock.lend(all.clone());
            let mut a = Shown { id: 1, source: man.clone(), pos: [32.5 * TILE, 0.0, 32.5 * TILE], scale: 1.0, facing: std::f32::consts::PI, ..Default::default() };
            ready(&stock, std::slice::from_ref(&a));
            // RSCT_MOVE=new takes one of the newer kind.
            let walk = match std::env::var_os("RSCT_MOVE") {
                Some(_) => (30000..40000).find(|a| w.c.internal("animation", *a).is_some_and(|n| n.starts_with("HUMAN") || n.starts_with("PLAYER")) && w.c.animation(*a).is_ok_and(|a| a.is_skeletal() && a.fits(&s.model) && a.length > 1.0)).unwrap(),
                None => stock.poses(&man).walk.unwrap(),
            };
            println!("animation {walk} {:?}", w.c.internal("animation", walk));
            let t = 0.35;
            a.motion = Some((walk, t));
            ready(&stock, std::slice::from_ref(&a));
            // From where the viewer looks.
            let cam = crate::raster::Camera { yaw: 0.45, pitch: 0.2, ..Default::default() };
            let ahead = cam.back([0.0, 0.0, 1.0]);
            let mid = [a.pos[0] + s.centre[0], s.centre[1], a.pos[2] + s.centre[2]];
            let eye = std::array::from_fn(|i| mid[i] - ahead[i] * s.radius * 3.6);
            let mut l = look(&w, vec![Arc::new(w.stage(&Stage { bare: true, colour: [30; 3], ..Default::default() }))], eye, mid);
            (l.wide, l.shadows) = (1.0 / 3.4, false);
            (l.actors, l.sprites) = stock.show(&State { actors: vec![a], camera: None });
            let one = draw(&gl, &Street::default(), &l);
            let (an, rest) = (w.c.animation(walk).unwrap().looping(), Rest::new(&s.model));
            let dots = Cloud::new(&s, Some((&an, &rest))).at(t, [0.0; 2]);
            assert_eq!(dots.len(), l.sprites.len());
            let two = s.render_posed(SIZE[0], SIZE[1], &cam, 2, Some(&an.pose(&s.model, &rest, t)), &dots);
            let mut both = Img::new(SIZE[0], SIZE[1]);
            let (mut mine, mut theirs, mut shared) = (0, 0, 0);
            for y in 0..SIZE[1] {
                for x in 0..SIZE[0] {
                    let k = (y * SIZE[0] + x) * 4;
                    let seen = [one.px[k..k + 3].iter().any(|v| v.abs_diff(30) > 4), two.px[k + 3] > 60];
                    (mine, theirs, shared) = (mine + seen[0] as usize, theirs + seen[1] as usize, shared + (seen[0] && seen[1]) as usize);
                    let half = SIZE[0] / 2;
                    let from = (y * SIZE[0] + x % half + half / 2) * 4;
                    let c = |i: usize| if x < half { one.px[from + i] } else { ((two.px[from + i] as u32 * two.px[from + 3] as u32 + 30 * (255 - two.px[from + 3] as u32)) / 255) as u8 };
                    both.px[k..k + 4].copy_from_slice(&[c(0), c(1), c(2), 255]);
                }
            }
            save("viewer", &both);
            println!("{mine} pixels here, {theirs} in the viewer, {shared} in both, {} particles", dots.len());
            assert!(shared * 100 > theirs.max(mine) * 85);
        }
        /// The same model without a light of its own and with each of those of the anvil, from left to right.
        #[test]
        #[ignore]
        fn kit_lights() {
            let Some((gl, _keep)) = crate::gpu::offscreen::context(SIZE.map(|v| v as i32)) else { return println!("no card here, nothing tested") };
            let w = open();
            let stock = Stock::new(w.clone(), true);
            let parts = crate::kit::forge::parts_of(&w.c, &npc(&w, "Hans")).unwrap();
            let mut s = Setup::default();
            for (i, light) in std::iter::once(None).chain(crate::kit::forge::LIGHTS.map(|l| Some(l.1))).enumerate() {
                let id = i as u32 + 1;
                s.forged.push(Forged { id: id + 100, parts: parts.clone(), light, ..Default::default() });
                s.actors.push(Thing { id, source: Source::Forged(id + 100), at: [30.0 + i as f32, 32.5], ..Default::default() });
            }
            stock.want(&s, &(Arc::new(|| ()) as Arc<dyn Fn() + Send + Sync>));
            while stock.busy() {
                std::thread::sleep(Duration::from_millis(5));
            }
            let state = crate::kit::play::Play::default().at(&s, 0.0, &stock);
            let mut l = look(&w, vec![Arc::new(w.stage(&Stage::default()))], [32.5 * TILE, 700.0, 27.5 * TILE], [32.5 * TILE, 420.0, 32.5 * TILE]);
            (l.actors, l.sprites) = stock.show_at(&state, 0.0);
            assert_eq!(l.actors.len(), 6);
            let img = draw(&gl, &Street::default(), &l);
            save("lights", &img);
            // How bright each of them is: columns of the picture around their middle.
            let [ahead, right, _] = Look::axes(l.yaw, l.pitch);
            let bright: Vec<u32> = state.actors.iter().map(|a| {
                let d: [f32; 3] = std::array::from_fn(|i| a.pos[i] + if i == 1 { 500.0 } else { 0.0 } - l.eye[i]);
                let dot = |v: [f32; 3]| (0..3).map(|i| v[i] * d[i]).sum::<f32>();
                let x = SIZE[0] as f32 / 2.0 + dot(right) / dot(ahead) / l.wide * SIZE[1] as f32 / 2.0;
                (0..SIZE[1]).flat_map(|y| (-20..20).map(move |dx| (y, (x as i32 + dx) as usize))).filter_map(|(y, x)| {
                    let p = &img.px[(y * SIZE[0] + x) * 4..][..3];
                    (p[2].abs_diff(108) > 6 || p[0].abs_diff(92) > 6).then_some(p.iter().map(|v| *v as u32).sum::<u32>())
                }).sum::<u32>() / 1000
            }).collect();
            println!("{bright:?}");
            assert!(bright.iter().all(|b| *b > 0));
        }
        /// A whole scene as it is played: somebody walks, casts something and becomes a model of parts.
        #[test]
        #[ignore]
        fn kit_scene() {
            let Some((gl, _keep)) = crate::gpu::offscreen::context(SIZE.map(|v| v as i32)) else { return println!("no card here, nothing tested") };
            let w = open();
            let stock = Stock::new(w.clone(), true);
            let (man, all) = person(&w, "Necromancy");
            stock.lend(all);
            let parts = crate::kit::forge::parts_of(&w.c, &Source::Item(4151)).unwrap();
            let mut a = Thing { id: 7, source: man, ..Default::default() };
            a.at = [30.5, 32.5];
            let key = |tick: f64, act: Act| vec![KeyFrame { tick, act }];
            a.tracks.insert(Track::Move, key(0.0, Act::Move(crate::kit::Walk { path: (30..36).map(|x| [x, 32]).collect(), ..Default::default() })));
            a.tracks.insert(Track::Animate, key(0.0, Act::Animate(Moves { poses: Poses { idle: Some(808), walk: Some(819), run: Some(824), ..Default::default() }, ..Default::default() })));
            a.tracks.insert(Track::Effect1, key(2.0, Act::Effect(Effect { id: 9516, looping: false, height: 0.0 })));
            a.tracks.insert(Track::Model, key(12.0, Act::Model(Source::Forged(3))));
            let mut s = Setup { actors: vec![a], forged: vec![Forged { id: 3, parts, scale: 4.0, ..Default::default() }], ..Default::default() };
            let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let wake: Wake = {
                let n = woken.clone();
                Arc::new(move || {
                    n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                })
            };
            let wait = |s: &Setup| {
                stock.want(s, &wake);
                while stock.busy() {
                    std::thread::sleep(Duration::from_millis(2));
                }
            };
            wait(&s);
            println!("problems {:?}, woken {woken:?}, effect {:?}, walk {:?}", stock.problems(), stock.effect_length(9516), stock.length(819));
            assert!(stock.problems().is_empty());
            let mut play = crate::kit::play::Play::default();
            let street = Street::default();
            let mut l = look(&w, vec![Arc::new(w.stage(&Stage::default()))], [33.0 * TILE, 1500.0, 25.0 * TILE], [33.0 * TILE, 400.0, 32.5 * TILE]);
            for t in [1.0, 3.0, 7.0, 13.0] {
                let state = play.at(&s, t, &stock);
                (l.actors, l.sprites) = stock.show_at(&state, t as f32 * 0.6);
                println!("{t}: {:?} {:?} {:?} {:?}, {} particles", state.actors[0].pos, state.actors[0].motion, state.actors[0].speed, state.actors[0].effects, l.sprites.len());
                assert_eq!(l.actors.len(), 1);
                save(&format!("scene-{t}"), &draw(&gl, &street, &l));
            }
            // A new light needs nothing new, another size does, and nobody disappears meanwhile.
            let n = woken.load(std::sync::atomic::Ordering::Relaxed);
            let light = Light { ambient: 1.0, sun: 0.0, from: [0.0, 1.0, 0.0] };
            s.forged[0].light = Some(light);
            wait(&s);
            let state = play.at(&s, 13.0, &stock);
            assert_eq!((woken.load(std::sync::atomic::Ordering::Relaxed), stock.show(&state).0[0].light), (n, Some(light)));
            let old = stock.show(&state).0[0].extent().1;
            s.forged[0].scale = 8.0;
            stock.want(&s, &wake);
            assert_eq!(stock.show(&state).0.len(), 1);
            wait(&s);
            assert!((stock.show(&state).0[0].extent().1 / old - 2.0).abs() < 0.05);
            s.forged.clear();
            wait(&s);
            assert_eq!((stock.show(&state).0.len(), stock.problems().len()), (0, 1));
        }
        #[test]
        #[ignore]
        fn kit_speed() {
            let Some((gl, _keep)) = crate::gpu::offscreen::context(SIZE.map(|v| v as i32)) else { return println!("no card here, nothing tested") };
            let w = open();
            let stock = Stock::new(w.clone(), true);
            let (man, all) = person(&w, "Necromancy");
            stock.lend(all);
            let kinds = [man, npc(&w, "Hans"), npc(&w, "Ghost"), npc(&w, "General Graardor"), npc(&w, "Goblin")];
            let mut list: Vec<Shown> = (0..50).map(|i| Shown { id: i, source: kinds[i as usize % 5].clone(), pos: [(27 + i % 10) as f32 * TILE, 0.0, (29 + i / 10 * 2) as f32 * TILE], scale: 1.0, facing: i as f32, ..Default::default() }).collect();
            ready(&stock, &list);
            for a in &mut list {
                a.motion = stock.poses(&a.source).walk.map(|m| (m, 0.0));
            }
            let street = Street::default();
            let mut l = look(&w, vec![Arc::new(w.stage(&Stage::default()))], [32.0 * TILE, 3000.0, 20.0 * TILE], [32.0 * TILE, 300.0, 33.0 * TILE]);
            (l.actors, l.sprites) = stock.show(&State { actors: list.clone(), camera: None });
            save("fifty", &draw(&gl, &street, &l));
            l.keep = false;
            let (mut work, mut paint, mut card) = (vec![], vec![], vec![]);
            for f in 0..200 {
                for (i, a) in list.iter_mut().enumerate() {
                    if let Some((m, t)) = &mut a.motion {
                        *t = (f as f32 / 60.0 + i as f32 * 0.07) % stock.length(*m).unwrap();
                    }
                }
                let t = Instant::now();
                (l.actors, l.sprites) = stock.show(&State { actors: list.clone(), camera: None });
                work.push(t.elapsed());
                let t = Instant::now();
                street.try_paint(&gl, &l, [0, 0, SIZE[0] as i32, SIZE[1] as i32], Duration::from_millis(9)).unwrap();
                paint.push(t.elapsed());
                unsafe { eframe::glow::HasContext::finish(&*gl) };
                card.push(t.elapsed());
            }
            [&mut work, &mut paint, &mut card].into_iter().for_each(|v| v.sort());
            // Each kind by itself, on one thread.
            for (a, k) in stock.plans(&State { actors: list[..5].to_vec(), camera: None }, 0.0).iter().zip(["person", "Hans", "ghost", "Graardor", "goblin"]) {
                let time = |f: &dyn Fn()| {
                    let t = Instant::now();
                    (0..50).for_each(|_| f());
                    t.elapsed() / 50
                };
                println!("{k}: bones {:?}, particles {:?}", time(&|| drop(a.actor())), time(&|| drop(a.sprites())));
            }
            println!("{} actors, {} particles; bones and particles {:?} (slowest {:?}), painting {:?}, with the card {:?} (slowest {:?})", l.actors.len(), l.sprites.len(), work[100], work[199], paint[100], card[100], card[199]);
        }
    }
}
