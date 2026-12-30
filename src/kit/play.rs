//! What a scene looks like at a time. Depends on nothing but the setup and the time, so that
//! playing, dragging the time and saving a film all show the same.
//!
//! Facing is not stepped through: between two corners of a path somebody turns evenly towards the
//! next direction, so it is enough to know the facing at each corner. These are found once for
//! each actor and kept as long as its movement and orientation keys stay the same.
use super::{Act, Actor, Effect, Follow, Health, Hit, Key, Moves, Overhead, Poses, Setup, Shot, Source, TICK, Track, Turn, View, Walk};
use std::f64::consts::{PI, TAU};

/// What has to be known about the things of the cache. Nothing while it is still being read.
pub trait Facts {
    /// Seconds an animation takes.
    fn length(&self, animation: u32) -> Option<f32>;
    /// Seconds an effect takes, with its particles.
    fn effect_length(&self, effect: u32) -> Option<f32>;
    /// Its own animations.
    fn poses(&self, s: &Source) -> Poses;
    /// Units from the feet to the top.
    fn height(&self, s: &Source) -> Option<f32>;
    /// Height of the ground, x and z in units.
    fn ground(&self, level: u8, x: f32, z: f32) -> f32;
}

/// An actor at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub id: u32,
    pub source: Source,
    /// Feet, in units.
    pub pos: [f32; 3],
    pub level: u8,
    pub facing: f32,
    pub scale: f32,
    /// Units per second over the ground, to the east and north. For particles that stay behind.
    pub speed: [f32; 2],
    /// Animation and seconds into it, already within its length.
    pub motion: Option<(u32, f32)>,
    /// And seconds since they began.
    pub effects: Vec<(Effect, f32)>,
    pub text: Option<String>,
    pub overhead: Overhead,
    pub health: Option<Health>,
    /// Place 0 to 3, the hitsplat, and from 0 to 1 how much of its time is over.
    pub hits: Vec<(u8, Hit, f32)>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// Those that are there, in the order of the setup.
    pub actors: Vec<Shown>,
    /// Nothing without camera keyframes.
    pub camera: Option<View>,
}

/// Units of a tile.
const TILE: f64 = 512.0;
/// Times are rounded in many places: a key counts from this much before its tick.
const NEAR: f64 = 1e-9;
/// Height while the model is still being read: about a person.
const PERSON: f32 = 900.0;
/// A looping path is followed for this many rounds until somebody turns the same way in each.
const ROUNDS: usize = 64;

/// Remembers what is expensive between calls, but the result never depends on earlier calls.
#[derive(Default)]
pub struct Play {
    /// In the order of the actors.
    tours: Vec<Tour>,
}
impl Play {
    pub fn at(&mut self, s: &Setup, tick: f64, f: &dyn Facts) -> State {
        let tick = if tick.is_finite() { tick.max(0.0) } else { 0.0 };
        self.tours.resize_with(s.actors.len(), Tour::default);
        let mut actors = Vec::with_capacity(s.actors.len());
        let mut seen = Vec::with_capacity(s.actors.len());
        for (a, tour) in s.actors.iter().zip(&mut self.tours) {
            let there = !a.hidden && !matches!(now(keys(a, Track::Show), tick), Some(Key { act: Act::Show(false), .. }));
            // The camera goes on following somebody who is hidden.
            if there || s.camera.iter().any(|k| shot(k).is_some_and(|c| c.follow.is_some_and(|f| f.actor == a.id))) {
                tour.renew(a);
                actors.push(show(a, tour, tick, f));
                seen.push(there);
            }
        }
        let camera = camera(&s.camera, tick, &actors, f);
        let mut seen = seen.into_iter();
        actors.retain(|_| seen.next().unwrap_or(true));
        State { actors, camera }
    }
}
/// Ticks until everything has ended, or the chosen length. What loops counts once.
pub fn length(s: &Setup, f: &dyn Facts) -> f64 {
    if s.length > 0.0 {
        return s.length;
    }
    // A key ends the one before it on the same track. Only a movement without a path does nothing.
    let empty = |k: &&Key| matches!(&k.act, Act::Move(w) if w.path.is_empty());
    let tracks = s.actors.iter().filter(|a| !a.hidden).flat_map(|a| a.tracks.values());
    tracks.chain([&s.camera]).flat_map(|k| k.iter().rfind(|k| !empty(k)).into_iter().chain(k.last())).map(|k| k.tick + lasts(&k.act, f)).fold(0.0, f64::max)
}
/// Ticks something takes if no other key ends it, once if it loops. Nothing for what just stays.
pub fn lasts(a: &Act, f: &dyn Facts) -> f64 {
    let t = match a {
        Act::Move(w) => Leg::new(0.0, w).map_or(0.0, |l| l.lasts),
        Act::Animate(Moves { active: Some(a), freeze: false, start, .. }) => f.length(*a).map_or(0.0, |l| (l - start.max(0.0)) as f64 / TICK),
        Act::Turn(t) => t.lasts,
        Act::Effect(e) => f.effect_length(e.id).map_or(0.0, |l| l as f64 / TICK),
        Act::Text(t) => t.lasts,
        Act::Health(h) => h.lasts,
        Act::Hit(h) => h.lasts.unwrap_or(Hit::USUAL),
        Act::Camera(_) | Act::Animate(_) | Act::Show(_) | Act::Model(_) | Act::Overhead(_) => 0.0,
    };
    if t.is_finite() { t.max(0.0) } else { 0.0 }
}

fn keys(a: &Actor, t: Track) -> &[Key] {
    a.tracks.get(&t).map_or(&[], |k| k)
}
/// How many keys have begun.
fn begun(k: &[Key], tick: f64) -> usize {
    k.partition_point(|k| k.tick <= tick + NEAR)
}
fn now(k: &[Key], tick: f64) -> Option<&Key> {
    k[..begun(k, tick)].last()
}
/// From more than half a turn to the left up to half a turn to the right.
fn wrap(a: f64) -> f64 {
    let a = (a + PI).rem_euclid(TAU) - PI;
    // Exactly half a turn goes to the right, whatever the rounding says.
    if a < 1e-5 - PI { a + TAU } else { a }
}
/// Turns the short way, but not further than `by`.
fn turn(from: f64, to: f64, by: f64) -> f64 {
    let d = wrap(to - from);
    if d.abs() <= by { to } else { wrap(from + by.copysign(d)) }
}
/// From degrees per second to radians per tick.
fn rate(degrees: f32) -> f64 {
    (degrees as f64).max(0.0).to_radians() * TICK
}

/// A movement key.
struct Leg {
    start: f64,
    /// Ticks for all of it, or for one round.
    lasts: f64,
    looping: bool,
    speed: f64,
    /// Full ticks at that speed, and the tiles that are left for one slower tick.
    full: f64,
    rest: f64,
    /// Every tile with the steps up to it. A looping one ends where it starts.
    way: Vec<([i32; 2], f64)>,
    level: u8,
    turn: f64,
    /// Since when it goes without a stop, also through keys before this one.
    walks: f64,
    /// Since when it stands if this key does not move it.
    stands: f64,
}
impl Leg {
    fn new(start: f64, w: &Walk) -> Option<Self> {
        let first = *w.path.first()?;
        let mut way = vec![(first, 0.0)];
        let speed = w.speed as f64;
        if speed > 0.0 && speed.is_finite() {
            for &p in w.path[1..].iter().chain((w.looping && w.path.last() != Some(&first)).then_some(&first)) {
                let (q, sum) = way[way.len() - 1];
                way.push((p, sum + p[0].abs_diff(q[0]).max(p[1].abs_diff(q[1])).max(1) as f64));
            }
        }
        let total = way[way.len() - 1].1;
        let looping = w.looping && total > 0.0;
        let full = if total > 0.0 { (total / speed + 1e-6).floor() } else { 0.0 };
        let rest = Some(total - full * speed).filter(|r| *r > 1e-5).unwrap_or(0.0);
        let lasts = if looping { total / speed } else { full + if rest > 0.0 { 1.0 } else { 0.0 } };
        Some(Self { start, lasts, looping, speed, full, rest, way, level: w.level, turn: rate(w.turn), walks: start, stands: start })
    }
    fn end(&self) -> f64 {
        if self.looping { f64::INFINITY } else { self.start + self.lasts }
    }
    /// Steps done and tiles per tick.
    fn gone(&self, tick: f64) -> (f64, f64) {
        let t = (tick - self.start).max(0.0);
        if self.looping {
            ((t % self.lasts) * self.speed, self.speed)
        } else if t >= self.lasts {
            (self.way[self.way.len() - 1].1, 0.0)
        } else if t >= self.full {
            (self.full * self.speed + (t - self.full) * self.rest, self.rest)
        } else {
            (t * self.speed, self.speed)
        }
    }
    /// Ticks from the start until so many steps are done, in the first round.
    fn when(&self, steps: f64) -> f64 {
        let even = self.full * self.speed;
        if self.looping || steps <= even || self.rest == 0.0 { steps / self.speed } else { self.full + (steps - even) / self.rest }
    }
    /// The part of the way after so many steps; nothing for a single tile.
    fn part(&self, steps: f64) -> Option<usize> {
        (self.way.len() > 1).then(|| (self.way.partition_point(|w| w.1 <= steps).max(1) - 1).min(self.way.len() - 2))
    }
    /// Tiles to the east and north for each step there.
    fn step(&self, part: usize) -> [f64; 2] {
        let ((a, from), (b, to)) = (self.way[part], self.way[part + 1]);
        [0, 1].map(|i| (b[i] as f64 - a[i] as f64) / (to - from))
    }
    /// Direction of a part; nothing where it waits.
    fn heading(&self, part: usize) -> Option<f64> {
        let [x, z] = self.step(part);
        (x != 0.0 || z != 0.0).then(|| x.atan2(z))
    }
    fn first_heading(&self) -> Option<f64> {
        (0..self.way.len() - 1).find_map(|i| self.heading(i))
    }
}

/// Turning evenly from one moment on.
struct Corner {
    at: f64,
    from: f64,
    to: f64,
}
/// What decides the facing from one moment on.
struct Stage {
    at: f64,
    /// Radians per tick.
    rate: f64,
    /// No more turning after this.
    until: f64,
    corners: Vec<Corner>,
    /// From here on it repeats after so many ticks.
    round: Option<(f64, f64)>,
}
impl Stage {
    /// Facing, and what it turns to.
    fn at(&self, tick: f64) -> (f64, f64) {
        let mut t = tick.min(self.until);
        if let Some((from, lasts)) = self.round.filter(|r| t > r.0) {
            t = from + (t - from) % lasts;
        }
        let c = &self.corners[self.corners.partition_point(|c| c.at <= t).max(1) - 1];
        let a = turn(c.from, c.to, self.rate * (t - c.at).max(0.0));
        (a, if tick < self.until { c.to } else { a })
    }
    fn turns(t: &Turn, at: f64) -> Self {
        let (from, to) = (t.from as f64, t.to as f64);
        // No time at all means at once.
        let from = if t.lasts > 0.0 { from } else { to };
        Self { at, rate: rate(t.rate), until: at + t.lasts.max(0.0), corners: vec![Corner { at, from, to }], round: None }
    }
    /// Along the path between two moments, looking somewhere at first.
    fn follows(l: &Leg, at: f64, end: f64, from: f64) -> Self {
        let mut s = Self { at, rate: l.turn, until: f64::INFINITY, corners: vec![], round: None };
        let headings: Vec<(f64, f64)> = (0..l.way.len() - 1).filter_map(|i| Some((l.when(l.way[i].1), l.heading(i)?))).collect();
        // Up to now, or the end of the round before.
        let t = at - l.start;
        let begun = if l.looping { (t / l.lasts + NEAR).floor() } else { 0.0 };
        let t = t - begun * l.lasts;
        let before = headings.iter().rfind(|h| h.0 <= t + NEAR).or(headings.last().filter(|_| begun > 0.0));
        s.corners.push(Corner { at, from, to: before.map_or(from, |h| h.1) });
        let mut last: Option<(f64, f64)> = None;
        for i in 0..if l.looping { ROUNDS } else { 1 } {
            let start = l.start + (begun + i as f64) * l.lasts;
            if start >= end {
                break;
            }
            if i > 0 {
                let a = s.at(start).0;
                if let Some(r) = last.filter(|r| i + 1 == ROUNDS || wrap(r.1 - a).abs() < 1e-9) {
                    s.round = Some((r.0, l.lasts));
                    break;
                }
                last = Some((start, a));
            }
            for &(t, to) in &headings {
                let t = start + t;
                if t > at + NEAR && t < end && s.corners[s.corners.len() - 1].to != to {
                    s.corners.push(Corner { at: t, from: s.at(t).0, to });
                }
            }
        }
        s
    }
}

/// Where somebody goes and looks, over the whole time.
#[derive(Default)]
struct Tour {
    /// Made from these.
    facing: f32,
    moves: Vec<Key>,
    turns: Vec<Key>,
    legs: Vec<Leg>,
    stages: Vec<Stage>,
}
impl Tour {
    fn renew(&mut self, a: &Actor) {
        let (moves, turns) = (keys(a, Track::Move), keys(a, Track::Turn));
        if self.facing != a.facing || self.moves != moves || self.turns != turns {
            *self = Self::new(a.facing, moves, turns);
        }
    }
    fn new(facing: f32, moves: &[Key], turns: &[Key]) -> Self {
        let mut legs: Vec<Leg> = vec![];
        for k in moves {
            let Act::Move(w) = &k.act else { continue };
            let Some(mut l) = Leg::new(k.tick, w) else { continue };
            match legs.last() {
                Some(p) if p.lasts > 0.0 && p.end() + 1e-6 >= l.start => l.walks = p.walks,
                Some(p) => l.stands = if p.lasts > 0.0 { p.end() } else { p.stands },
                None => l.stands = 0.0,
            }
            legs.push(l);
        }
        let list: Vec<(f64, &Turn)> = turns.iter().filter_map(|k| if let Act::Turn(t) = &k.act { Some((k.tick, t)) } else { None }).collect();
        // The one that comes first says where it looks before.
        let first = legs.first().filter(|l| list.first().is_none_or(|t| l.start < t.0)).and_then(|l| l.first_heading());
        let mut times: Vec<f64> = legs.iter().map(|l| l.start).chain(list.iter().flat_map(|(at, t)| [*at, at + t.lasts.max(0.0)])).collect();
        times.sort_by(f64::total_cmp);
        times.dedup();
        let mut look = first.unwrap_or(facing as f64);
        let mut stages: Vec<Stage> = vec![];
        for (i, &at) in times.iter().enumerate() {
            let end = times.get(i + 1).copied().unwrap_or(f64::INFINITY);
            let leg = legs[..legs.partition_point(|l| l.start <= at)].last();
            let key = list[..list.partition_point(|t| t.0 <= at)].last();
            // An orientation counts until it is over, and stays if the way was over before it.
            let stage = match (leg, key) {
                (Some(l), Some((from, t))) if at >= from + t.lasts.max(0.0) && from + t.lasts.max(0.0) < l.end() => Stage::follows(l, at, end, look),
                (_, Some((from, t))) => Stage { at, ..Stage::turns(t, *from) },
                (Some(l), None) => Stage::follows(l, at, end, look),
                (None, None) => continue,
            };
            if end.is_finite() {
                look = stage.at(end).0;
            }
            stages.push(stage);
        }
        if stages.first().is_none_or(|s| s.at > 0.0) {
            let look = first.unwrap_or(facing as f64);
            stages.insert(0, Stage { at: 0.0, rate: 0.0, until: 0.0, corners: vec![Corner { at: 0.0, from: look, to: look }], round: None });
        }
        Self { facing, moves: moves.to_vec(), turns: turns.to_vec(), legs, stages }
    }
}

fn show(a: &Actor, tour: &Tour, tick: f64, f: &dyn Facts) -> Shown {
    // Before the first movement it already stands where that starts.
    let leg = tour.legs[..tour.legs.partition_point(|l| l.start <= tick + NEAR)].last();
    let (mut at, mut level, mut speed, mut heading) = (a.at.map(|v| v as f64), a.level, [0.0; 2], None);
    // Since when it goes or stands.
    let mut since = 0.0;
    let mut pace = 0.0;
    if let Some(l) = leg.or(tour.legs.first()) {
        let (steps, tiles) = if leg.is_some() { l.gone(tick) } else { (0.0, 0.0) };
        level = l.level;
        at = l.way[0].0.map(|v| v as f64 + 0.5);
        since = if leg.is_none() { 0.0 } else if l.lasts > 0.0 { l.end() } else { l.stands };
        if let Some(i) = l.part(steps) {
            let (step, (from, before)) = (l.step(i), l.way[i]);
            at = [0, 1].map(|k| from[k] as f64 + 0.5 + step[k] * (steps - before));
            if tiles > 0.0 {
                heading = l.heading(i);
                // Waiting on a tile is standing.
                pace = if heading.is_some() { tiles } else { 0.0 };
                speed = step.map(|v| (v * tiles * TILE / TICK) as f32);
                since = if heading.is_some() { l.walks } else { tick - (steps - before) / tiles };
            }
        }
    }
    let stage = &tour.stages[..tour.stages.partition_point(|s| s.at <= tick + NEAR)];
    let (facing, goal) = stage.last().map_or((a.facing as f64, a.facing as f64), |s| s.at(tick));
    let source = match now(keys(a, Track::Model), tick) {
        Some(Key { act: Act::Model(s), .. }) => s,
        _ => &a.source,
    };
    let gait = Gait { pace, off: wrap(heading.unwrap_or(goal) - facing), since };
    let [x, z] = at.map(|v| (v * TILE) as f32);
    let mut s = Shown {
        id: a.id,
        source: source.clone(),
        pos: [x, f.ground(level, x, z) + a.lift, z],
        level,
        facing: facing as f32,
        scale: a.scale,
        speed,
        motion: motion(a, source, &gait, tick, f),
        ..Default::default()
    };
    for t in Track::EFFECTS {
        if let Some(Key { tick: at, act: Act::Effect(e) }) = now(keys(a, t), tick) {
            let t = seconds(tick - at);
            if e.looping || f.effect_length(e.id).is_none_or(|l| t < l as f64) {
                s.effects.push((*e, t as f32));
            }
        }
    }
    // Still there at the very end, so that the last picture of a scene has it.
    let over = |at: f64, lasts: f64| tick > at + lasts + NEAR;
    if let Some(Key { tick: at, act: Act::Text(t) }) = now(keys(a, Track::Text), tick)
        && !over(*at, t.lasts)
        && !t.text.is_empty()
    {
        s.text = Some(t.text.clone());
    }
    if let Some(Key { act: Act::Overhead(o), .. }) = now(keys(a, Track::Overhead), tick) {
        s.overhead = o.clone();
    }
    if let Some(Key { tick: at, act: Act::Health(h) }) = now(keys(a, Track::Health), tick)
        && !over(*at, h.lasts)
    {
        s.health = Some(h.clone());
    }
    for (i, t) in Track::HITS.into_iter().enumerate() {
        if let Some(Key { tick: at, act: Act::Hit(h) }) = now(keys(a, t), tick) {
            let lasts = h.lasts.unwrap_or(Hit::USUAL);
            if !over(*at, lasts) {
                let k = if lasts > 0.0 { ((tick - at) / lasts).clamp(0.0, 1.0) } else { 0.0 };
                s.hits.push((i as u8, h.clone(), k as f32));
            }
        }
    }
    s
}
fn seconds(ticks: f64) -> f64 {
    ticks.max(0.0) * TICK
}

/// How somebody goes or stands.
struct Gait {
    /// Tiles per tick, 0 while standing.
    pace: f64,
    /// Where it goes or turns to, seen from where it looks: more than 0 is to the right.
    off: f64,
    /// Tick at which it began to go or stand.
    since: f64,
}
impl Gait {
    fn pose(&self, p: &Poses) -> Option<u32> {
        // The plugin counts 2048 for a full turn, and has these limits.
        const AHEAD: f64 = 256.0 * TAU / 2048.0 + 1e-6;
        const SIDE: f64 = 736.0 * TAU / 2048.0;
        if self.pace <= 0.0 {
            let turning = if self.off > 1e-4 { p.idle_right } else if self.off < -1e-4 { p.idle_left } else { None };
            return turning.or(p.idle);
        }
        let ahead = p.run.filter(|_| self.pace > 1.0 + 1e-6).or(p.walk);
        let side = match self.off {
            o if o.abs() <= AHEAD => None,
            o if o.abs() >= SIDE => p.back,
            o if o > 0.0 => p.right,
            _ => p.left,
        };
        side.or(ahead).or(p.idle)
    }
}
/// Seconds into an animation that goes on and on. Its beginning while the length is not known.
fn round(id: u32, t: f64, f: &dyn Facts) -> (u32, f32) {
    let l = f.length(id).filter(|l| *l > 0.0 && l.is_finite());
    // Rounding must not reach the end.
    (id, l.map_or(0.0, |l| Some((t % l as f64) as f32).filter(|t| *t < l).unwrap_or(0.0)))
}
fn motion(a: &Actor, source: &Source, g: &Gait, tick: f64, f: &dyn Facts) -> Option<(u32, f32)> {
    let list = keys(a, Track::Animate);
    let list = &list[..begun(list, tick)];
    let key = match list.last() {
        Some(Key { tick: at, act: Act::Animate(m) }) => Some((*at, m)),
        _ => None,
    };
    let mut since = g.since;
    let mut own = Poses::default();
    let mut start = 0.0;
    if let Some((at, m)) = key {
        let begin = m.start.max(0.0) as f64;
        if let Some(id) = m.active {
            let t = begin + seconds(tick - at);
            let l = f.length(id);
            if m.freeze {
                return Some((id, l.map_or(begin as f32, |l| m.start.max(0.0).min(l.max(0.0)))));
            } else if m.looping {
                return Some(round(id, t, f));
            }
            match l {
                None => return Some((id, begin as f32)),
                Some(l) if t < l as f64 => return Some((id, (t as f32).min(l))),
                _ => {}
            }
        } else {
            start = begin;
        }
        own = m.poses;
        if g.pace <= 0.0 {
            since = since.max(calm(a, list, f).min(tick));
        }
    } else if let Some(id) = a.animation {
        return Some(round(id, seconds(tick), f));
    }
    let p = f.poses(source);
    let p = Poses {
        idle: own.idle.or(p.idle),
        walk: own.walk.or(p.walk),
        run: own.run.or(p.run),
        back: own.back.or(p.back),
        right: own.right.or(p.right),
        left: own.left.or(p.left),
        idle_right: own.idle_right.or(p.idle_right),
        idle_left: own.idle_left.or(p.idle_left),
    };
    g.pose(&p).map(|id| round(id, start + seconds(tick - since), f))
}
/// When the last animation ended that was not a pose. All of these keys have begun.
fn calm(a: &Actor, list: &[Key], f: &dyn Facts) -> f64 {
    let mut next = f64::INFINITY;
    for k in list.iter().rev() {
        if let Act::Animate(m) = &k.act
            && m.active.is_some()
        {
            return if m.looping || m.freeze { next } else { next.min(k.tick + lasts(&k.act, f)) };
        }
        next = k.tick;
    }
    if a.animation.is_some() { next } else { 0.0 }
}

/// Looking at a point from a distance.
struct Orbit {
    to: [f64; 3],
    distance: f64,
    yaw: f64,
    pitch: f64,
    wide: f64,
}
impl Orbit {
    fn new(s: &Shot, actors: &[Shown], f: &dyn Facts) -> Option<Self> {
        let Follow { actor, distance } = s.follow?;
        let a = actors.iter().find(|a| a.id == actor)?;
        let half = f.height(&a.source).unwrap_or(PERSON) * a.scale / 2.0;
        let v = &s.view;
        Some(Self { to: [a.pos[0], a.pos[1] + half, a.pos[2]].map(|v| v as f64), distance: distance as f64, yaw: v.yaw as f64, pitch: v.pitch as f64, wide: v.wide as f64 })
    }
    fn view(&self) -> View {
        // Ahead as in `gpu::street::Look::axes`.
        let ((sy, cy), (sp, cp)) = (self.yaw.sin_cos(), self.pitch.sin_cos());
        let ahead = [sy * cp, sp, cy * cp];
        let eye = std::array::from_fn(|i| (self.to[i] - ahead[i] * self.distance) as f32);
        View { eye, yaw: self.yaw as f32, pitch: self.pitch as f32, wide: self.wide as f32 }
    }
}
fn shot(k: &Key) -> Option<&Shot> {
    if let Act::Camera(s) = &k.act { Some(s) } else { None }
}
fn camera(k: &[Key], tick: f64, actors: &[Shown], f: &dyn Facts) -> Option<View> {
    let i = begun(k, tick);
    let a = shot(k.get(i.max(1) - 1)?)?;
    let from = Orbit::new(a, actors, f);
    let view = |s: &Shot, o: &Option<Orbit>| o.as_ref().map_or(s.view, Orbit::view);
    let Some((next, b)) = k.get(i).filter(|_| i > 0).and_then(|k| Some((k.tick, shot(k)?))) else {
        return Some(view(a, &from));
    };
    let start = k[i - 1].tick;
    let e = a.ease.at((tick - start) / (next - start));
    let mix = |a: f64, b: f64| a + (b - a) * e;
    let spin = |a: f64, b: f64| a + wrap(b - a) * e;
    let to = Orbit::new(b, actors, f);
    // From one that follows to another: around what it looks at.
    if let (Some(a), Some(b)) = (&from, &to) {
        let to = std::array::from_fn(|i| mix(a.to[i], b.to[i]));
        return Some(Orbit { to, distance: mix(a.distance, b.distance), yaw: spin(a.yaw, b.yaw), pitch: mix(a.pitch, b.pitch), wide: mix(a.wide, b.wide) }.view());
    }
    let (a, b) = (view(a, &from), view(b, &to));
    let m = |a: f32, b: f32| mix(a as f64, b as f64) as f32;
    Some(View { eye: std::array::from_fn(|i| m(a.eye[i], b.eye[i])), yaw: spin(a.yaw as f64, b.yaw as f64) as f32, pitch: m(a.pitch, b.pitch), wide: m(a.wide, b.wide) })
}

#[cfg(test)]
mod tests {
    use super::super::{Text, ease::Ease};
    use super::*;
    use std::f64::consts::FRAC_PI_2;

    /// An animation takes as many seconds as its number, 99 and above are still being read.
    /// Effects take twice as long. The ground rises to the east.
    struct Fake;
    const POSES: Poses = Poses { idle: Some(3), walk: Some(4), run: Some(5), back: Some(6), right: Some(7), left: Some(8), idle_right: Some(9), idle_left: Some(10) };
    impl Facts for Fake {
        fn length(&self, a: u32) -> Option<f32> {
            (a < 99).then_some(a as f32)
        }
        fn effect_length(&self, e: u32) -> Option<f32> {
            (e < 99).then_some(e as f32 * 2.0)
        }
        fn poses(&self, s: &Source) -> Poses {
            match s {
                Source::Person(_) => POSES,
                Source::Npc(n) => Poses { idle: Some(*n), ..Default::default() },
                _ => Poses::default(),
            }
        }
        fn height(&self, s: &Source) -> Option<f32> {
            matches!(s, Source::Person(_)).then_some(800.0)
        }
        fn ground(&self, level: u8, x: f32, _z: f32) -> f32 {
            level as f32 * 1000.0 + x / 8.0
        }
    }
    /// Knows nothing yet.
    struct Blank;
    impl Facts for Blank {
        fn length(&self, _: u32) -> Option<f32> {
            None
        }
        fn effect_length(&self, _: u32) -> Option<f32> {
            None
        }
        fn poses(&self, _: &Source) -> Poses {
            Poses::default()
        }
        fn height(&self, _: &Source) -> Option<f32> {
            None
        }
        fn ground(&self, _: u8, _: f32, _: f32) -> f32 {
            0.0
        }
    }

    fn scene(keys: Vec<(Track, f64, Act)>) -> Setup {
        let mut s = Setup { actors: vec![Actor { id: 1, ..Default::default() }], ..Default::default() };
        for (t, tick, act) in keys {
            s.put((t != Track::Camera).then_some(1), t, Key { tick, act });
        }
        s
    }
    fn walk(path: &[[i32; 2]], speed: f32) -> Walk {
        Walk { path: path.to_vec(), speed, ..Default::default() }
    }
    fn at(s: &Setup, tick: f64) -> Shown {
        Play::default().at(s, tick, &Fake).actors.remove(0)
    }
    fn tile(s: &Setup, tick: f64) -> [f32; 2] {
        let p = at(s, tick).pos;
        [p[0] / 512.0, p[2] / 512.0]
    }
    fn close(a: &[f32], b: &[f32]) {
        assert!(a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 2e-3), "{a:?} is not {b:?}");
    }
    fn looks(s: &Setup, tick: f64, degrees: f64) {
        let a = at(s, tick).facing as f64;
        assert!(wrap(a - degrees.to_radians()).abs() < 1e-3, "at {tick}: {} is not {degrees}", a.to_degrees());
    }
    const L: [[i32; 2]; 5] = [[10, 10], [10, 11], [10, 12], [11, 12], [12, 12]];
    const SQUARE: [[i32; 2]; 4] = [[5, 5], [5, 6], [6, 6], [6, 5]];

    #[test]
    fn without_keys() {
        let mut s = scene(vec![]);
        s.actors[0] = Actor { id: 1, at: [3.25, 4.5], level: 2, lift: 50.0, facing: 1.25, scale: 2.0, ..Default::default() };
        let a = at(&s, 7.0);
        assert_eq!((a.id, a.level, a.facing, a.scale, a.speed), (1, 2, 1.25, 2.0, [0.0; 2]));
        close(&a.pos, &[1664.0, 2000.0 + 208.0 + 50.0, 2304.0]);
        let (id, t) = a.motion.unwrap();
        assert_eq!(id, 3);
        close(&[t], &[1.2]);
        s.actors[0].animation = Some(2);
        assert_eq!(at(&s, 5.0).motion.unwrap().0, 2);
        s.actors[0].hidden = true;
        assert!(Play::default().at(&s, 0.0, &Fake).actors.is_empty());
        assert_eq!((Play::default().at(&s, 0.0, &Fake).camera, length(&s, &Fake)), (None, 0.0));
    }
    #[test]
    fn along_the_path() {
        let s = scene(vec![(Track::Move, 2.0, Act::Move(Walk { level: 1, ..walk(&L, 1.0) }))]);
        // Before it starts it stands there already, and looks along the path.
        close(&tile(&s, 0.0), &[10.5, 10.5]);
        looks(&s, 0.0, 0.0);
        assert_eq!((at(&s, 0.0).motion.unwrap().0, at(&s, 0.0).level), (3, 1));
        close(&tile(&s, 3.25), &[10.5, 11.75]);
        close(&tile(&s, 4.5), &[11.0, 12.5]);
        close(&tile(&s, 6.0), &[12.5, 12.5]);
        close(&tile(&s, 600.0), &[12.5, 12.5]);
        let a = at(&s, 3.0);
        close(&a.speed, &[0.0, 512.0 / 0.6]);
        close(&at(&s, 4.5).pos[1..2], &[1000.0 + 11.0 * 64.0]);
        assert_eq!((a.motion.unwrap().0, at(&s, 6.0).motion.unwrap().0, at(&s, 6.0).speed), (4, 3, [0.0; 2]));
        assert!((length(&s, &Fake) - 6.0).abs() < 1e-9);
    }
    #[test]
    fn slower_last_step() {
        // Four steps, three each tick: one full tick, then one tick for the last tile, as walking.
        let s = scene(vec![(Track::Move, 0.0, Act::Move(walk(&[[0, 0], [0, 1], [0, 2], [0, 3], [0, 4]], 3.0)))]);
        for (t, z) in [(0.5, 1.5), (1.0, 3.0), (1.5, 3.5), (2.0, 4.0), (9.0, 4.0)] {
            close(&tile(&s, t), &[0.5, z + 0.5]);
        }
        assert_eq!((at(&s, 0.5).motion.unwrap().0, at(&s, 1.5).motion.unwrap().0), (5, 4));
        // Half a tile each tick, and speeds that cannot be written exactly.
        for (n, speed, ticks) in [(1, 0.5, 2.0), (10, 0.1, 100.0), (6, 2.0, 3.0), (7, 2.0, 4.0), (3, 0.7, 5.0)] {
            let path: Vec<[i32; 2]> = (0..=n).map(|i| [i, i]).collect();
            let w = Act::Move(walk(&path, speed));
            assert!((lasts(&w, &Fake) - ticks).abs() < 1e-4, "{n} at {speed}: {}", lasts(&w, &Fake));
            let s = scene(vec![(Track::Move, 0.0, w)]);
            close(&tile(&s, ticks), &[n as f32 + 0.5; 2]);
            // It never stands still or jumps on the way.
            let all: Vec<f32> = (0..=1000).map(|i| tile(&s, ticks * i as f64 / 1000.0)[0]).collect();
            let most = speed * ticks as f32 / 1000.0 + 1e-3;
            assert!(all.windows(2).all(|w| w[1] > w[0] - 1e-3 && w[1] - w[0] < most), "{n} at {speed}");
        }
    }
    #[test]
    fn turns_at_corners() {
        let s = scene(vec![(Track::Move, 0.0, Act::Move(walk(&L, 1.0)))]);
        looks(&s, 1.99, 0.0);
        // 281.25 degrees each second: a quarter turn takes 0.533 ticks.
        looks(&s, 2.25, 281.25 * 0.6 * 0.25);
        looks(&s, 2.6, 90.0);
        // Sideways as long as it looks elsewhere.
        assert_eq!([2.1, 2.5, 3.0].map(|t| at(&s, t).motion.unwrap().0), [7, 4, 4]);
        // Half a turn goes to the right, first backwards.
        let s = scene(vec![(Track::Move, 0.0, Act::Move(Walk { turn: 100.0, ..walk(&[[0, 0], [0, 1], [0, 0], [0, -9]], 1.0) }))]);
        looks(&s, 1.5, 30.0);
        assert_eq!([1.5, 2.2, 3.3].map(|t| at(&s, t).motion.unwrap().0), [6, 7, 4]);
        // And to the left. It goes on turning after the last step.
        let s = scene(vec![(Track::Move, 0.0, Act::Move(Walk { turn: 45.0, ..walk(&[[0, 0], [0, 1], [-1, 1]], 1.0) }))]);
        looks(&s, 2.0, -27.0);
        looks(&s, 3.0, -54.0);
        looks(&s, 30.0, -90.0);
        assert_eq!([1.9, 2.5, 30.0].map(|t| at(&s, t).motion.unwrap().0), [8, 10, 3]);
        assert_eq!(at(&scene(vec![(Track::Move, 0.0, Act::Move(Walk { turn: 45.0, ..walk(&[[0, 0], [0, 1], [-1, 2], [-2, 1]], 1.0) }))]), 2.1).motion.unwrap().0, 8);
    }
    #[test]
    fn next_movement_starts_from_the_last_facing() {
        let s = scene(vec![(Track::Move, 0.0, Act::Move(walk(&[[0, 0], [1, 0]], 1.0))), (Track::Move, 5.0, Act::Move(walk(&[[3, 3], [3, 4]], 1.0))), (Track::Move, 9.0, Act::Move(walk(&[[7, 7]], 1.0)))]);
        looks(&s, 4.9, 90.0);
        close(&tile(&s, 4.9), &[1.5, 0.5]);
        looks(&s, 5.1, 90.0 - 281.25 * 0.06);
        close(&tile(&s, 5.0), &[3.5, 3.5]);
        // A single tile only puts it there.
        close(&tile(&s, 9.0), &[7.5, 7.5]);
        looks(&s, 20.0, 0.0);
        // One that begins earlier wins over the rest of the one before.
        let s = scene(vec![(Track::Move, 0.0, Act::Move(walk(&L, 1.0))), (Track::Move, 1.5, Act::Move(walk(&[[0, 0], [0, 1]], 1.0)))]);
        close(&tile(&s, 2.0), &[0.5, 1.0]);
        // Nothing to go along is no key, no speed is standing at the start.
        let s = scene(vec![(Track::Move, 0.0, Act::Move(walk(&L, 1.0))), (Track::Move, 1.0, Act::Move(walk(&[], 1.0)))]);
        close(&tile(&s, 2.0), &[10.5, 12.5]);
        assert_eq!(length(&s, &Fake), 4.0);
        for speed in [0.0, -1.0, f32::NAN] {
            let s = scene(vec![(Track::Move, 0.0, Act::Move(walk(&L, speed)))]);
            close(&tile(&s, 3.0), &[10.5, 10.5]);
        }
    }
    #[test]
    fn round_and_round() {
        let w = Walk { looping: true, ..walk(&SQUARE, 2.0) };
        assert_eq!(lasts(&Act::Move(w.clone()), &Fake), 2.0);
        let s = scene(vec![(Track::Move, 1.0, Act::Move(w))]);
        for round in [0.0, 1.0, 7.0, 5000.0] {
            let t = 1.0 + round * 2.0;
            close(&tile(&s, t + 0.25), &[5.5, 6.0]);
            close(&tile(&s, t + 1.75), &[6.0, 5.5]);
            assert_eq!(at(&s, t + 1.75).speed[0] < 0.0, true);
        }
        // Closed already: the same way.
        let mut p = SQUARE.to_vec();
        p.push(SQUARE[0]);
        assert_eq!(lasts(&Act::Move(Walk { looping: true, ..walk(&p, 2.0) }), &Fake), 2.0);
        // Rounds repeat exactly as if each had been worked out, also when it turns too slowly.
        for turn in [30.0, 150.0, 281.25, 1000.0] {
            let l = Leg::new(1.0, &Walk { looping: true, turn, ..walk(&SQUARE, 1.7) }).unwrap();
            let s = Stage::follows(&l, 1.0, f64::INFINITY, 0.3);
            let (mut a, step) = (0.3, 0.0005);
            for i in 0..60000 {
                let t = 1.0 + i as f64 * step;
                assert!(wrap(s.at(t).0 - a).abs() < 0.03, "turn {turn} at {t}: {} {a}", s.at(t).0);
                a = turn_by_hand(&l, a, t, step);
            }
        }
    }
    fn turn_by_hand(l: &Leg, a: f64, t: f64, step: f64) -> f64 {
        turn(a, l.heading(l.part(l.gone(t).0).unwrap()).unwrap(), l.turn * step)
    }
    #[test]
    fn orientation_or_movement() {
        let key = |from: f64, to: f64, lasts, rate| Act::Turn(Turn { from: from.to_radians() as f32, to: to.to_radians() as f32, lasts, rate });
        // Alone: the actor's own facing first (south), then as the key says, the short way.
        let s = scene(vec![(Track::Turn, 2.0, key(170.0, -170.0, 1.0, 50.0))]);
        looks(&s, 1.0, 180.0);
        looks(&s, 2.2, 176.0);
        assert_eq!(at(&s, 2.2).motion.unwrap().0, 9);
        looks(&s, 9.0, -170.0);
        assert_eq!(at(&s, 9.0).motion.unwrap().0, 3);
        // Too slow: it ends where the time is over.
        looks(&scene(vec![(Track::Turn, 0.0, key(0.0, 90.0, 1.0, 50.0))]), 9.0, 30.0);
        looks(&scene(vec![(Track::Turn, 0.0, key(0.0, 90.0, 0.0, 50.0))]), 0.0, 90.0);
        // While going north for 6 ticks it looks to the east for a while, then ahead again.
        let north: Vec<[i32; 2]> = (0..7).map(|z| [0, z]).collect();
        let go = |at| (Track::Move, at, Act::Move(walk(&north, 1.0)));
        let s = scene(vec![go(0.0), (Track::Turn, 2.0, key(90.0, 90.0, 2.0, 100.0))]);
        looks(&s, 1.9, 0.0);
        looks(&s, 2.0, 90.0);
        assert_eq!(at(&s, 3.0).motion.unwrap().0, 8);
        looks(&s, 4.1, 90.0 - 281.25 * 0.06);
        looks(&s, 5.0, 0.0);
        // Longer than the way: it stays.
        let s = scene(vec![go(0.0), (Track::Turn, 2.0, key(90.0, 90.0, 4.0, 100.0))]);
        looks(&s, 99.0, 90.0);
        // An orientation that began before the movement counts to its end.
        let s = scene(vec![go(1.0), (Track::Turn, 0.0, key(90.0, 90.0, 3.0, 100.0))]);
        looks(&s, 0.5, 90.0);
        looks(&s, 2.9, 90.0);
        looks(&s, 5.0, 0.0);
        // Before both: a movement that comes first counts, else the actor.
        looks(&scene(vec![go(2.0), (Track::Turn, 4.0, key(90.0, 90.0, 1.0, 100.0))]), 0.0, 0.0);
        looks(&scene(vec![go(4.0), (Track::Turn, 2.0, key(90.0, 90.0, 1.0, 100.0))]), 0.0, 180.0);
        // Loops never end, so the movement always comes back.
        let s = scene(vec![(Track::Move, 0.0, Act::Move(Walk { looping: true, ..walk(&SQUARE, 1.0) })), (Track::Turn, 40.0, key(45.0, 45.0, 4.0, 100.0))]);
        looks(&s, 43.9, 45.0);
        looks(&s, 44.9, 0.0);
        looks(&s, 45.9, 90.0);
    }
    #[test]
    fn steady_steps() {
        // Two movements without a stop between them, and corners: the walk just goes on.
        let more = [[12, 12], [12, 13], [12, 14]];
        let s = scene(vec![(Track::Move, 1.0, Act::Move(Walk { turn: 1e6, ..walk(&L, 1.0) })), (Track::Move, 5.0, Act::Move(Walk { turn: 1e6, ..walk(&more, 1.0) })), (Track::Animate, 3.3, Act::Animate(Moves::default()))]);
        let mut before = at(&s, 1.013).motion.unwrap();
        for i in 1..590 {
            let m = at(&s, 1.013 + i as f64 * 0.01).motion.unwrap();
            assert_eq!(m.0, 4);
            close(&[(m.1 - before.1).rem_euclid(4.0)], &[0.006]);
            before = m;
        }
        // Then it stands from the beginning of that animation.
        close(&[at(&s, 7.5).motion.unwrap().1], &[0.3]);
        // The same tile twice is a pause.
        let s = scene(vec![(Track::Move, 0.0, Act::Move(walk(&[[0, 0], [0, 1], [0, 1], [0, 2]], 1.0)))]);
        assert_eq!([0.5, 1.5, 2.5].map(|t| at(&s, t).motion.unwrap().0), [4, 3, 4]);
        close(&[at(&s, 1.5).motion.unwrap().1, at(&s, 2.5).motion.unwrap().1], &[0.3, 1.5]);
    }
    #[test]
    fn animations() {
        let key = |m: Moves| Act::Animate(m);
        let once = Moves { active: Some(2), start: 0.5, ..Default::default() };
        let mut s = scene(vec![(Track::Animate, 5.0, key(once.clone()))]);
        s.actors[0].animation = Some(11);
        let m = |s: &Setup, t| at(s, t).motion.unwrap();
        assert_eq!(m(&s, 4.9).0, 11);
        assert_eq!(m(&s, 5.0), (2, 0.5));
        close(&[m(&s, 6.0).1], &[1.1]);
        // Over after 1.5 seconds: then it stands, from the beginning.
        assert_eq!((m(&s, 7.49).0, m(&s, 7.6).0), (2, 3));
        close(&[m(&s, 7.6).1], &[0.06]);
        assert!((length(&s, &Fake) - 7.5).abs() < 1e-6);
        // A key that changes nothing does not start the standing again.
        s.put(Some(1), Track::Animate, Key { tick: 8.0, act: key(Moves::default()) });
        close(&[m(&s, 8.5).1], &[0.6]);
        // Around, and frozen.
        let s = scene(vec![(Track::Animate, 0.0, key(Moves { looping: true, ..once.clone() })), (Track::Animate, 100.0, key(Moves { freeze: true, ..once.clone() })), (Track::Animate, 200.0, key(Moves { start: 9.0, freeze: true, ..once.clone() }))]);
        close(&[m(&s, 50.0).1], &[(0.5 + 30.0) % 2.0]);
        assert_eq!((m(&s, 150.0), m(&s, 250.0)), ((2, 0.5), (2, 2.0)));
        assert_eq!(length(&s, &Fake), 200.0);
        // Own poses of the key, others as usual. While attacking no walk is seen.
        let poses = Poses { walk: Some(20), ..Default::default() };
        let s = scene(vec![(Track::Move, 0.0, Act::Move(walk(&L, 0.5))), (Track::Animate, 0.0, key(Moves { active: Some(1), poses, ..Default::default() }))]);
        assert_eq!([1.0, 2.0, 9.0].map(|t| m(&s, t).0), [1, 20, 3]);
        close(&[m(&s, 2.0).1], &[1.2]);
        // Still being read.
        let s = scene(vec![(Track::Animate, 0.0, key(Moves { active: Some(99), ..Default::default() }))]);
        assert_eq!(m(&s, 50.0), (99, 0.0));
    }
    #[test]
    fn missing_poses() {
        let g = |pace, off: f64, p: &Poses| Gait { pace, off: off.to_radians(), since: 0.0 }.pose(p);
        let all = [(0.0, 0.0, 3), (0.0, 20.0, 9), (0.0, -20.0, 10), (1.0, 45.0, 4), (2.0, -45.0, 5), (1.0, 46.0, 7), (2.0, -100.0, 8), (1.0, 130.0, 6), (1.0, -130.0, 6), (1.0, 180.0, 6)];
        for (pace, off, want) in all {
            assert_eq!(g(pace, off, &POSES), Some(want), "{pace} {off}");
        }
        let few = Poses { idle: Some(3), walk: Some(4), ..Default::default() };
        for (pace, off, want) in all.map(|(p, o, _)| (p, o, if p > 0.0 { 4 } else { 3 })) {
            assert_eq!(g(pace, off, &few), Some(want), "{pace} {off}");
        }
        assert_eq!((g(2.0, 0.0, &Poses { idle: Some(3), ..Default::default() }), g(1.0, 0.0, &Poses::default())), (Some(3), None));
    }
    #[test]
    fn other_tracks() {
        let hit = |lasts| Act::Hit(Hit { lasts, ..Default::default() });
        let effect = |id, looping| Act::Effect(Effect { id, looping, height: 7.0 });
        let text = |s: &str| Act::Text(Text { lasts: 5.0, text: s.into() });
        let s = scene(vec![
            (Track::Show, 20.0, Act::Show(false)),
            (Track::Show, 30.0, Act::Show(true)),
            (Track::Model, 4.0, Act::Model(Source::Npc(12))),
            (Track::Effect1, 1.0, effect(3, false)),
            (Track::Effect2, 2.0, effect(1, true)),
            (Track::Text, 1.0, text("one")),
            (Track::Text, 3.0, text("two")),
            (Track::Text, 6.0, text("")),
            (Track::Overhead, 2.0, Act::Overhead(Overhead { skull: Some("White".into()), prayer: None })),
            (Track::Overhead, 8.0, Act::Overhead(Overhead::default())),
            (Track::Health, 2.0, Act::Health(Health { lasts: 3.0, ..Default::default() })),
            (Track::Hit1, 1.0, hit(None)),
            (Track::Hit3, 1.0, hit(Some(4.0))),
            (Track::Hit3, 3.0, hit(Some(2.0))),
        ]);
        let all = |t| Play::default().at(&s, t, &Fake).actors;
        assert_eq!([0.0, 19.9, 20.0, 29.9, 30.0].map(|t| all(t).len()), [1, 1, 0, 0, 1]);
        assert_eq!([3.9, 4.0].map(|t| at(&s, t).motion.unwrap().0), [3, 12]);
        assert_eq!(at(&s, 4.0).source, Source::Npc(12));
        // Six seconds are ten ticks.
        let effects = |t| at(&s, t).effects.iter().map(|e| (e.0.id, e.1)).collect::<Vec<_>>();
        assert!(effects(0.5).is_empty());
        assert_eq!(effects(10.9).len(), 2);
        assert_eq!(effects(12.0), [(1, 6.0)]);
        assert_eq!([0.9, 1.0, 3.0, 5.9, 6.0].map(|t| at(&s, t).text), [None, Some("one"), Some("two"), Some("two"), None].map(|t| t.map(String::from)));
        assert_eq!([1.9, 2.0, 7.9, 8.0].map(|t| at(&s, t).overhead.skull.is_some()), [false, true, true, false]);
        assert_eq!([1.9, 2.0, 5.0, 5.1].map(|t| at(&s, t).health.is_some()), [false, true, true, false]);
        let hits = |t| at(&s, t).hits.iter().map(|h| (h.0, h.2)).collect::<Vec<_>>();
        assert_eq!(hits(2.0), [(0, 0.6), (2, 0.25)]);
        assert_eq!(hits(4.0), [(2, 0.5)]);
        assert!(hits(5.1).is_empty());
        assert_eq!(length(&s, &Fake), 30.0);
        assert_eq!(length(&Setup { length: 12.5, ..s.clone() }, &Fake), 12.5);
    }
    #[test]
    fn fixed_camera() {
        let shot = |x, yaw: f64, wide, ease| Act::Camera(Shot { ease, view: View { eye: [x, 0.0, 0.0], yaw: yaw.to_radians() as f32, pitch: 0.1, wide }, follow: None });
        let s = scene(vec![(Track::Camera, 2.0, shot(0.0, 170.0, 0.5, Ease::InQuad)), (Track::Camera, 6.0, shot(100.0, -170.0, 1.0, Ease::Linear))]);
        let v = |t| Play::default().at(&s, t, &Fake).camera.unwrap();
        assert_eq!((v(0.0), v(2.0)), (v(1.0), v(1.0)));
        close(&[v(4.0).eye[0], v(4.0).yaw.to_degrees(), v(4.0).pitch, v(4.0).wide], &[25.0, 175.0, 0.1, 0.625]);
        assert_eq!((v(6.0), v(99.0).eye[0], v(99.0).yaw), (v(99.0), 100.0, -170f32.to_radians()));
        assert_eq!(length(&s, &Fake), 6.0);
    }
    #[test]
    fn following_camera() {
        let shot = |yaw: f32, distance, actor| Act::Camera(Shot { ease: Ease::Linear, view: View { eye: [1.0, 2.0, 3.0], yaw, pitch: -0.5, wide: 0.6 }, follow: Some(Follow { actor, distance }) });
        let still = Act::Camera(Shot { ease: Ease::Linear, view: View { eye: [0.0; 3], yaw: 0.0, pitch: 0.0, wide: 0.6 }, follow: None });
        let mut s = scene(vec![(Track::Move, 0.0, Act::Move(walk(&[[0, 0], [10, 0]], 1.0))), (Track::Camera, 0.0, shot(0.0, 1000.0, 1)), (Track::Camera, 4.0, shot(FRAC_PI_2 as f32, 2000.0, 1)), (Track::Camera, 8.0, still), (Track::Camera, 12.0, shot(0.0, 500.0, 77))]);
        s.actors[0].scale = 2.0;
        let mut p = Play::default();
        // The middle of the actor lies straight ahead, at the distance between both.
        for (t, far) in [(0.0, 1000.0), (1.0, 1250.0), (3.0, 1750.0), (4.0, 2000.0)] {
            let s = p.at(&s, t, &Fake);
            let (v, a) = (s.camera.unwrap(), &s.actors[0]);
            let ahead = crate::gpu::street::Look::axes(v.yaw, v.pitch)[0];
            let to: [f32; 3] = std::array::from_fn(|i| v.eye[i] + ahead[i] * far);
            assert!([a.pos[0], a.pos[1] + 800.0, a.pos[2]].iter().zip(to).all(|(a, b)| (a - b).abs() < 0.5), "{to:?} {:?}", a.pos);
        }
        // To a fixed one without a jump.
        let views: Vec<View> = (0..=1200).map(|i| p.at(&s, i as f64 / 100.0, &Fake).camera.unwrap()).collect();
        assert!(views.windows(2).all(|w| (0..3).all(|i| (w[0].eye[i] - w[1].eye[i]).abs() < 25.0)));
        assert_eq!(views[800].eye, [0.0; 3]);
        // Nobody there: the view as it is.
        assert_eq!(views[1200].eye, [1.0, 2.0, 3.0]);
        // Hidden: nothing to see, but the camera does not jump.
        s.actors[0].hidden = true;
        let hidden = p.at(&s, 3.0, &Fake);
        assert!(hidden.actors.is_empty() && hidden.camera == Some(views[300]));
    }

    /// Everything at once, many times.
    fn crowd(n: u32) -> Setup {
        let mut s = Setup::default();
        for i in 0..n {
            let mut a = Actor { id: i + 1, ..Default::default() };
            let mut add = |t: Track, tick: f64, act: Act| a.tracks.entry(t).or_default().push(Key { tick, act });
            let k = i as i32;
            for j in 0..6 {
                let path = (0..30).map(|p| [k + p * (j % 3 - 1), if p % 7 < 3 { p } else { 2 * j }]).collect();
                add(Track::Move, j as f64 * 17.3 + 1.0, Act::Move(Walk { path, looping: (k + j) % 3 == 0, speed: 0.7 + j as f32 * 0.4, turn: 90.0 + 40.0 * j as f32, ..Default::default() }));
                add(Track::Turn, j as f64 * 13.1 + 3.0, Act::Turn(Turn { from: j as f32, to: k as f32, lasts: j as f64, rate: 100.0 }));
                add(Track::Animate, j as f64 * 11.7, Act::Animate(Moves { active: (j % 2 == 0).then_some(2 + j as u32), looping: j == 4, ..Default::default() }));
                add(Track::Effect1, j as f64 * 9.0, Act::Effect(Effect { id: 1 + j as u32, looping: j == 3, height: 0.0 }));
                add(Track::Hit1, j as f64 * 8.0, Act::Hit(Hit::default()));
                add(Track::Show, j as f64 * 21.0 + 5.0, Act::Show(j % 2 == 1));
            }
            s.actors.push(a);
        }
        for j in 0..5 {
            s.camera.push(Key { tick: j as f64 * 20.0, act: Act::Camera(Shot { follow: (j % 2 == 0).then_some(Follow { actor: 1 + j, distance: 3000.0 }), ..Default::default() }) });
        }
        s
    }
    #[test]
    fn depends_on_nothing_but_the_time() {
        let mut s = crowd(8);
        let times: Vec<f64> = (0..1200).map(|i| i as f64 * 0.1037).collect();
        let mut p = Play::default();
        let forward: Vec<State> = times.iter().map(|t| p.at(&s, *t, &Fake)).collect();
        for (t, want) in times.iter().zip(&forward).rev() {
            assert_eq!(p.at(&s, *t, &Fake), *want);
        }
        for i in (0..1200).map(|i| i * 487 % 1200) {
            assert_eq!(p.at(&s, times[i], &Fake), forward[i]);
            assert_eq!(Play::default().at(&s, times[i], &Fake), forward[i]);
        }
        // Changes are noticed, also when actors go away or swap places.
        s.actors.swap(0, 5);
        s.actors.remove(2);
        s.actors[3].facing = 1.0;
        if let Some(Act::Move(w)) = s.actors[1].tracks.get_mut(&Track::Move).map(|k| &mut k[0].act) {
            w.path[3] = [100, 100];
        }
        for t in &times {
            assert_eq!(p.at(&s, *t, &Fake), Play::default().at(&s, *t, &Fake));
        }
    }
    #[test]
    fn nothing_known_yet() {
        let mut s = crowd(8);
        s.actors[0].tracks.clear();
        s.actors[0].animation = Some(5);
        let mut p = Play::default();
        for t in [f64::NAN, f64::NEG_INFINITY, f64::INFINITY, -1.0, 1e12].into_iter().chain((0..1200).map(|i| i as f64 * 0.1)) {
            let s = p.at(&s, t, &Blank);
            assert!(s.actors.iter().all(|a| a.facing.is_finite() && a.pos.iter().chain(&a.speed).all(|v| v.is_finite())));
            assert!(s.camera.unwrap().eye.iter().all(|v| v.is_finite()));
        }
        assert!(length(&s, &Blank) > 80.0);
        assert_eq!(length(&Setup::default(), &Blank), 0.0);
    }
    #[test]
    fn fast_enough() {
        let mut s = crowd(100);
        s.actors.iter_mut().for_each(|a| drop(a.tracks.remove(&Track::Show)));
        let mut p = Play::default();
        let start = crate::sys::Instant::now();
        p.at(&s, 0.0, &Fake);
        let first = start.elapsed();
        let start = crate::sys::Instant::now();
        let n = (0..1000).map(|i| p.at(&s, i as f64 * 0.12, &Fake).actors.len()).sum::<usize>();
        let each = start.elapsed() / 1000;
        println!("100 actors: first {first:?}, then {each:?} for each picture, {} shown", n / 1000);
        // A picture at 240 Hz has 4.2 ms. Generous, as other programs may be busy.
        assert!(each.as_micros() < 2000, "{each:?}");
    }
}
