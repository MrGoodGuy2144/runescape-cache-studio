//! The Creator's Kit: scenes with models that move along a timeline, and models forged from parts.
//! Follows the RuneLite plugin of the same name by ScreteMonge (see THIRD-PARTY.md).
//!
//! Units, everywhere here: 512 units are a tile, x is east, y is up and z is north. Angles are
//! radians from north to east. Time is in game ticks of 0.6 seconds unless it says seconds.
pub mod clip;
pub mod ease;
pub mod film;
pub mod forge;
pub mod import;
pub mod marks;
pub mod path;
pub mod play;
pub mod stock;

use anyhow::{Context as _, Result, ensure};
use ease::Ease;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Seconds in a game tick.
pub const TICK: f64 = 0.6;
/// How fast people turn while walking, in degrees per second.
pub const TURN: f32 = 281.25;
/// Newest version of the file format.
pub const VERSION: u32 = 1;
/// Extension of saved scenes, and of saved lists of parts.
pub const SCENE: &str = "rsscene";
pub const PARTS: &str = "rsparts";

/// Everything of a scene. This is what is saved, and what undo goes back to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup {
    pub version: u32,
    pub place: Place,
    pub actors: Vec<Actor>,
    pub folders: Vec<Folder>,
    pub forged: Vec<Forged>,
    /// Always `Act::Camera`, sorted by time.
    pub camera: Vec<Key>,
    /// Last number given to an actor, folder or forged model.
    pub last: u32,
    /// Ticks to show and to save; 0 is up to the end of the last keyframe.
    pub length: f64,
}
impl Default for Setup {
    fn default() -> Self {
        Self { version: VERSION, place: Place::default(), actors: vec![], folders: vec![], forged: vec![], camera: vec![], last: 0, length: 0.0 }
    }
}
/// Where it plays.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Place {
    /// In the world, seen first from this place.
    World(View),
    /// On a flat floor of 64 x 64 tiles at height 0; its middle is tile 32, 32.
    Stage(Stage),
}
impl Default for Place {
    fn default() -> Self {
        Place::Stage(Stage::default())
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stage {
    /// Material of the floor (as in `backdrop`), or the plain colour.
    pub ground: Option<u32>,
    pub sky: Option<u32>,
    /// Of what has no ground or sky: a green screen, for example.
    pub colour: [u8; 3],
    /// No floor at all, only the colour.
    pub bare: bool,
}
impl Default for Stage {
    fn default() -> Self {
        Self { ground: None, sky: None, colour: [92, 98, 108], bare: false }
    }
}

/// Eyes in the world, as `gpu::street::Look` has them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub eye: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    /// Half the height of the picture at distance one.
    pub wide: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Folder {
    pub id: u32,
    pub name: String,
    pub parent: Option<u32>,
    pub colour: Option<[u8; 3]>,
    pub closed: bool,
}

/// What something looks like.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Source {
    Item(u32),
    Npc(u32),
    Object(u32),
    /// The model of an effect, without an end.
    Effect(u32),
    /// A single model of the cache.
    Model(u32),
    Person(Box<crate::outfit::Look>),
    /// Number of one of the forged models of the setup.
    Forged(u32),
}
impl Default for Source {
    fn default() -> Self {
        Source::Person(Default::default())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Actor {
    pub id: u32,
    pub name: String,
    pub folder: Option<u32>,
    pub colour: Option<[u8; 3]>,
    /// Not shown at all, whatever the keyframes say.
    pub hidden: bool,
    pub source: Source,
    /// Where it stands without a movement: tiles to the east and north (.5 is the middle of a tile).
    pub at: [f32; 2],
    pub level: u8,
    /// Units above the ground, always added.
    pub lift: f32,
    pub facing: f32,
    pub scale: f32,
    /// Instead of standing still by itself.
    pub animation: Option<u32>,
    /// Never empty lists, sorted by time, at most one key at each time.
    pub tracks: BTreeMap<Track, Vec<Key>>,
    /// Shown in the overview of the timeline.
    pub summary: [Track; 3],
}
impl Default for Actor {
    fn default() -> Self {
        Self { id: 0, name: String::new(), folder: None, colour: None, hidden: false, source: Source::default(), at: [32.5; 2], level: 0, lift: 0.0, facing: std::f32::consts::PI, scale: 1.0, animation: None, tracks: BTreeMap::new(), summary: [Track::Move, Track::Animate, Track::Turn] }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Track {
    Camera,
    Move,
    Animate,
    Turn,
    Show,
    Model,
    Effect1,
    Effect2,
    Text,
    Overhead,
    Health,
    Hit1,
    Hit2,
    Hit3,
    Hit4,
}
impl Track {
    /// Those of an actor.
    pub const ALL: [Track; 14] = [Track::Move, Track::Animate, Track::Turn, Track::Show, Track::Model, Track::Effect1, Track::Effect2, Track::Text, Track::Overhead, Track::Health, Track::Hit1, Track::Hit2, Track::Hit3, Track::Hit4];
    pub const HITS: [Track; 4] = [Track::Hit1, Track::Hit2, Track::Hit3, Track::Hit4];
    pub const EFFECTS: [Track; 2] = [Track::Effect1, Track::Effect2];
    pub fn title(self) -> &'static str {
        match self {
            Track::Camera => "Camera",
            Track::Move => "Movement",
            Track::Animate => "Animation",
            Track::Turn => "Orientation",
            Track::Show => "Spawn",
            Track::Model => "Model",
            Track::Effect1 => "Effect 1",
            Track::Effect2 => "Effect 2",
            Track::Text => "Text",
            Track::Overhead => "Overhead",
            Track::Health => "Health",
            Track::Hit1 => "Hitsplat 1",
            Track::Hit2 => "Hitsplat 2",
            Track::Hit3 => "Hitsplat 3",
            Track::Hit4 => "Hitsplat 4",
        }
    }
    /// Whether this belongs on the track.
    pub fn takes(self, a: &Act) -> bool {
        use Track::*;
        match a {
            Act::Camera(_) => self == Camera,
            Act::Move(_) => self == Move,
            Act::Animate(_) => self == Animate,
            Act::Turn(_) => self == Turn,
            Act::Show(_) => self == Show,
            Act::Model(_) => self == Model,
            Act::Effect(_) => matches!(self, Effect1 | Effect2),
            Act::Text(_) => self == Text,
            Act::Overhead(_) => self == Overhead,
            Act::Health(_) => self == Health,
            Act::Hit(_) => matches!(self, Hit1 | Hit2 | Hit3 | Hit4),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub tick: f64,
    pub act: Act,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Act {
    Camera(Shot),
    Move(Walk),
    Animate(Moves),
    Turn(Turn),
    Show(bool),
    Model(Source),
    Effect(Effect),
    Text(Text),
    Overhead(Overhead),
    Health(Health),
    Hit(Hit),
}

/// A camera keyframe. `ease` says how it becomes the next one.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shot {
    pub ease: Ease,
    /// The eyes. When following only the angles and `wide` count.
    pub view: View,
    pub follow: Option<Follow>,
}
/// Looks at the middle of an actor from this far away.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Follow {
    pub actor: u32,
    pub distance: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Walk {
    pub level: u8,
    /// Every tile it goes over, the first one is where it starts.
    pub path: Vec<[i32; 2]>,
    pub looping: bool,
    /// Tiles per tick: 1 is walking, 2 is running.
    pub speed: f32,
    /// Degrees per second.
    pub turn: f32,
}
impl Default for Walk {
    fn default() -> Self {
        Self { level: 0, path: vec![], looping: false, speed: 1.0, turn: TURN }
    }
}
/// Animations for standing and going; nothing is what belongs to the model by itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Poses {
    pub idle: Option<u32>,
    pub walk: Option<u32>,
    pub run: Option<u32>,
    pub back: Option<u32>,
    pub right: Option<u32>,
    pub left: Option<u32>,
    pub idle_right: Option<u32>,
    pub idle_left: Option<u32>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Moves {
    /// Plays instead of the poses, such as an attack or an emote.
    pub active: Option<u32>,
    /// Seconds into it at the beginning.
    pub start: f32,
    pub looping: bool,
    /// Stays at `start`.
    pub freeze: bool,
    pub poses: Poses,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Turn {
    pub from: f32,
    pub to: f32,
    /// Ticks.
    pub lasts: f64,
    /// Degrees per second.
    pub rate: f32,
}
impl Default for Turn {
    fn default() -> Self {
        Self { from: 0.0, to: 0.0, lasts: 1.0, rate: TURN }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Effect {
    pub id: u32,
    pub looping: bool,
    /// Units above the feet.
    pub height: f32,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Text {
    pub lasts: f64,
    pub text: String,
}
impl Default for Text {
    fn default() -> Self {
        Self { lasts: 5.0, text: String::new() }
    }
}
/// Names of signs in `marks::SKULLS` and `marks::PRAYERS`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Overhead {
    pub skull: Option<String>,
    pub prayer: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Health {
    pub lasts: f64,
    /// Name of a bar in `marks::BARS`.
    pub bar: String,
    pub most: u32,
    pub now: u32,
}
impl Default for Health {
    fn default() -> Self {
        Self { lasts: 10.0, bar: "Health".into(), most: 9900, now: 9900 }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hit {
    /// Ticks; nothing is the usual time of 5/3.
    pub lasts: Option<f64>,
    /// Name of a hitsplat in `marks::HITS`.
    pub kind: String,
    /// Without a number when there is none.
    pub damage: Option<u32>,
}
impl Default for Hit {
    fn default() -> Self {
        Self { lasts: None, kind: "Melee".into(), damage: Some(100) }
    }
}
impl Hit {
    pub const USUAL: f64 = 5.0 / 3.0;
}

/// A model made of parts in the anvil.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Forged {
    pub id: u32,
    pub name: String,
    pub parts: Vec<Part>,
    /// How the light falls on it; nothing is the light of the place.
    pub light: Option<Light>,
    pub scale: f32,
    /// Later parts lie a little above earlier ones, against flicker.
    pub priority: bool,
}
impl Default for Forged {
    fn default() -> Self {
        Self { id: 0, name: String::new(), parts: vec![], light: None, scale: 1.0, priority: false }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Light {
    /// From 0 to 2, 1 is as usual: how bright it is in the shade, and how strong the sun is.
    pub ambient: f32,
    pub sun: f32,
    /// Where the sun is, seen from the model. Need not have length one.
    pub from: [f32; 3],
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Shape {
    Model(u32),
    /// Something whole, such as a dressed person. Not `Source::Forged`.
    Thing(Source),
    Mesh(Arc<Raw>),
}
/// An imported model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Raw {
    /// In units, y is up.
    pub verts: Vec<[f32; 3]>,
    pub faces: Vec<[u32; 3]>,
    /// Packed HSL as in `model::Vertex`, one for each corner of each face.
    pub colours: Vec<[u16; 3]>,
    pub alpha: Vec<u8>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Part {
    pub name: String,
    pub shape: Shape,
    pub group: u32,
    pub hidden: bool,
    /// Whole tiles to the east, up and north, and 1/128 of a tile.
    pub tiles: [i32; 3],
    pub fine: [i32; 3],
    /// 128 is the usual size; less than nothing mirrors it.
    pub scale: [i32; 3],
    /// Degrees around each axis.
    pub turn: [f32; 3],
    /// Shows the other side of every face.
    pub invert: bool,
    /// Hangs on the parts without this, such as a hat on a head, and moves with the bone it is
    /// closest to (0), the next one (1), and so on.
    pub rides: Option<u8>,
    pub colours: Vec<(u16, u16)>,
    pub materials: Vec<(u16, u16)>,
}
impl Default for Part {
    fn default() -> Self {
        Self { name: String::new(), shape: Shape::Model(0), group: 1, hidden: false, tiles: [0; 3], fine: [0; 3], scale: [128; 3], turn: [0.0; 3], invert: false, rides: None, colours: vec![], materials: vec![] }
    }
}

impl Setup {
    pub fn parse(d: &[u8]) -> Result<Self> {
        known(d, "scene")?;
        let mut s: Self = serde_json::from_slice(d)?;
        s.version = VERSION;
        s.tidy();
        Ok(s)
    }
    pub fn save(&self) -> Result<Vec<u8>> {
        let d = serde_json::to_vec_pretty(self)?;
        // Better no file than one that cannot be opened again.
        Self::parse(&d).context("the scene could not be read again")?;
        Ok(d)
    }
    /// Puts everything in order that others rely on.
    pub fn tidy(&mut self) {
        self.mend();
        let ids: Vec<u32> = self.actors.iter().map(|a| a.id).chain(self.folders.iter().map(|f| f.id)).chain(self.forged.iter().map(|f| f.id)).collect();
        let most = ids.iter().copied().max().unwrap_or(0);
        self.last = self.last.max(most);
        // Only a damaged file, or one changed by hand, has none, the same twice, or is near the end of the numbers.
        if self.last > u32::MAX / 2 || ids.contains(&0) || ids.iter().collect::<std::collections::BTreeSet<_>>().len() < ids.len() {
            self.renumber();
        }
        sort(&mut self.camera, Track::Camera);
        for a in &mut self.actors {
            a.tracks.iter_mut().for_each(|(t, k)| sort(k, *t));
            a.tracks.retain(|_, k| !k.is_empty());
        }
    }
    /// New numbers for everything. Of two with the same one, the first keeps what pointed at it.
    fn renumber(&mut self) {
        let mut n = 0;
        let mut new = |id: &mut u32, known: &mut BTreeMap<u32, u32>| {
            n += 1;
            known.entry(*id).or_insert(n);
            *id = n;
        };
        let [mut actors, mut folders, mut forged] = [const { BTreeMap::new() }; 3];
        self.actors.iter_mut().for_each(|a| new(&mut a.id, &mut actors));
        self.folders.iter_mut().for_each(|f| new(&mut f.id, &mut folders));
        self.forged.iter_mut().for_each(|f| new(&mut f.id, &mut forged));
        self.last = n;
        let source = |s: &mut Source| {
            if let Source::Forged(f) = s {
                *f = forged.get(f).copied().unwrap_or(0);
            }
        };
        self.folders.iter_mut().for_each(|f| f.parent = f.parent.and_then(|p| folders.get(&p).copied()));
        for a in &mut self.actors {
            a.folder = a.folder.and_then(|f| folders.get(&f).copied());
            source(&mut a.source);
            a.tracks.values_mut().flatten().for_each(|k| if let Act::Model(s) = &mut k.act { source(s) });
        }
        for k in &mut self.camera {
            if let Act::Camera(c) = &mut k.act {
                c.follow = c.follow.and_then(|f| Some(Follow { actor: *actors.get(&f.actor)?, ..f }));
            }
        }
    }
    /// Keeps all numbers where the rest of the program can work with them, and a file can hold them.
    pub fn mend(&mut self) {
        if let Place::World(v) = &mut self.place {
            v.mend();
        }
        ticks(&mut self.length);
        for a in &mut self.actors {
            a.at.iter_mut().for_each(|v| within(v, -FAR, FAR));
            within(&mut a.lift, -HIGH, HIGH);
            within(&mut a.facing, -SPIN, SPIN);
            within(&mut a.scale, 0.001, 1000.0);
        }
        for k in self.actors.iter_mut().flat_map(|a| a.tracks.values_mut().flatten()).chain(&mut self.camera) {
            ticks(&mut k.tick);
            match &mut k.act {
                Act::Camera(c) => {
                    c.view.mend();
                    c.follow.iter_mut().for_each(|f| within(&mut f.distance, 0.0, HIGH));
                }
                Act::Move(w) => {
                    w.path.iter_mut().flatten().for_each(|v| *v = (*v).clamp(-FAR as i32, FAR as i32));
                    within(&mut w.speed, 0.0, 1000.0);
                    within(&mut w.turn, 0.0, SPIN);
                }
                Act::Animate(m) => within(&mut m.start, 0.0, SPIN),
                Act::Turn(t) => {
                    within(&mut t.from, -SPIN, SPIN);
                    within(&mut t.to, -SPIN, SPIN);
                    within(&mut t.rate, 0.0, SPIN);
                    ticks(&mut t.lasts);
                }
                Act::Effect(e) => within(&mut e.height, -HIGH, HIGH),
                Act::Text(t) => ticks(&mut t.lasts),
                Act::Health(h) => ticks(&mut h.lasts),
                Act::Hit(h) => h.lasts.iter_mut().for_each(ticks),
                Act::Show(_) | Act::Model(_) | Act::Overhead(_) => {}
            }
        }
        self.forged.iter_mut().for_each(Forged::mend);
    }
    pub fn number(&mut self) -> u32 {
        self.last += 1;
        self.last
    }
    pub fn actor(&self, id: u32) -> Option<&Actor> {
        self.actors.iter().find(|a| a.id == id)
    }
    pub fn actor_mut(&mut self, id: u32) -> Option<&mut Actor> {
        self.actors.iter_mut().find(|a| a.id == id)
    }
    pub fn forged(&self, id: u32) -> Option<&Forged> {
        self.forged.iter().find(|f| f.id == id)
    }
    /// The keys of an actor's track, or of the camera when there is no actor.
    pub fn keys(&self, actor: Option<u32>, t: Track) -> &[Key] {
        match actor {
            None => &self.camera,
            Some(a) => self.actor(a).and_then(|a| a.tracks.get(&t)).map_or(&[], |k| k),
        }
    }
    /// Adds a key, or replaces the one at the same time. Returns the old one.
    pub fn put(&mut self, actor: Option<u32>, t: Track, k: Key) -> Option<Key> {
        debug_assert!(t.takes(&k.act));
        let list = match actor {
            None => &mut self.camera,
            Some(a) => self.actor_mut(a)?.tracks.entry(t).or_default(),
        };
        match list.binary_search_by(|x| x.tick.total_cmp(&k.tick)) {
            Ok(i) => Some(std::mem::replace(&mut list[i], k)),
            Err(i) => {
                list.insert(i, k);
                None
            }
        }
    }
    pub fn take(&mut self, actor: Option<u32>, t: Track, tick: f64) -> Option<Key> {
        let list = match actor {
            None => &mut self.camera,
            Some(a) => self.actor_mut(a)?.tracks.get_mut(&t)?,
        };
        let k = list.iter().position(|k| k.tick == tick).map(|i| list.remove(i));
        if let Some(a) = actor.and_then(|a| self.actor_mut(a)) {
            a.tracks.retain(|_, k| !k.is_empty());
        }
        k
    }
}
/// Tiles from the corner of the map, units up, and degrees: more than anybody needs.
const FAR: f32 = 100_000.0;
const HIGH: f32 = 1e6;
const SPIN: f32 = 1e5;
/// The last tick there is, more than a week.
pub const END: f64 = 1e6;
fn within(v: &mut f32, least: f32, most: f32) {
    *v = if v.is_nan() { 0.0f32.clamp(least, most) } else { v.clamp(least, most) };
}
fn ticks(v: &mut f64) {
    *v = if v.is_nan() { 0.0 } else { v.clamp(0.0, END) };
}
impl View {
    fn mend(&mut self) {
        self.eye.iter_mut().for_each(|v| within(v, -FAR * 512.0, FAR * 512.0));
        within(&mut self.yaw, -SPIN, SPIN);
        within(&mut self.pitch, -SPIN, SPIN);
        within(&mut self.wide, 0.0, 100.0);
    }
}
impl Forged {
    pub fn mend(&mut self) {
        within(&mut self.scale, 0.001, 1000.0);
        if let Some(l) = &mut self.light {
            within(&mut l.ambient, 0.0, 100.0);
            within(&mut l.sun, 0.0, 100.0);
            l.from.iter_mut().for_each(|v| within(v, -HIGH, HIGH));
        }
        for p in &mut self.parts {
            p.tiles.iter_mut().chain(&mut p.fine).chain(&mut p.scale).for_each(|v| *v = (*v).clamp(-1_000_000, 1_000_000));
            p.turn.iter_mut().for_each(|v| within(v, -SPIN, SPIN));
        }
    }
}
/// Refuses files of a later version, which may hold things nobody here has heard of.
fn known(d: &[u8], what: &str) -> Result<()> {
    #[derive(Deserialize)]
    struct Head {
        #[serde(default)]
        version: u32,
    }
    let h: Head = serde_json::from_slice(d).with_context(|| format!("this is not a {what}"))?;
    ensure!(h.version <= VERSION, "this {what} was made with a newer version of the program");
    Ok(())
}
fn sort(k: &mut Vec<Key>, t: Track) {
    k.retain(|k| k.tick.is_finite() && t.takes(&k.act));
    k.iter_mut().for_each(|k| k.tick = k.tick.max(0.0));
    k.sort_by(|a, b| a.tick.total_cmp(&b.tick));
    k.dedup_by(|b, a| a.tick == b.tick);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_and_read_again() {
        let mut s = Setup::default();
        let id = s.number();
        s.actors.push(Actor { id, name: "Bob".into(), ..Default::default() });
        for (t, act) in [(Track::Move, Act::Move(Walk { path: vec![[1, 2], [1, 3]], ..Default::default() })), (Track::Hit2, Act::Hit(Hit::default())), (Track::Model, Act::Model(Source::Npc(1)))] {
            assert!(s.put(Some(id), t, Key { tick: 2.5, act }).is_none());
        }
        s.put(None, Track::Camera, Key { tick: 1.0, act: Act::Camera(Shot::default()) });
        s.forged.push(Forged { id: 7, parts: vec![Part { shape: Shape::Mesh(Arc::new(Raw { verts: vec![[0.1; 3]], ..Default::default() })), ..Default::default() }], ..Default::default() });
        s.tidy();
        assert_eq!(s.last, 7);
        assert_eq!(Setup::parse(&s.save().unwrap()).unwrap(), s);
        assert!(s.put(Some(id), Track::Hit2, Key { tick: 2.5, act: Act::Hit(Hit { damage: None, ..Default::default() }) }).is_some());
        assert!(s.take(Some(id), Track::Hit2, 2.5).is_some());
        assert!(s.keys(Some(id), Track::Hit2).is_empty() && !s.actor(id).unwrap().tracks.contains_key(&Track::Hit2));
        assert!(Setup::parse(br#"{"version": 99}"#).is_err());
    }
    #[test]
    fn newer_files_say_so() {
        let e = Setup::parse(br#"{"version": 2, "camera": [{"tick": 0, "act": {"Sound": 5}}]}"#).unwrap_err();
        assert!(e.to_string().contains("newer version"), "{e:#}");
        assert!(forge::read_parts(br#"{"version": 2, "model": {"parts": 5}}"#).unwrap_err().to_string().contains("newer version"));
    }
    #[test]
    fn whatever_is_typed_can_be_opened_again() {
        let mut s = Setup { length: f64::INFINITY, ..Default::default() };
        for id in [1, 2] {
            s.actors.push(Actor { id, at: [f32::NAN, f32::INFINITY], lift: 1e38, facing: f32::NEG_INFINITY, scale: f32::NAN, ..Default::default() });
        }
        let eye = [f32::INFINITY, f32::NAN, 0.0];
        s.put(None, Track::Camera, Key { tick: 1e300, act: Act::Camera(Shot { view: View { eye, ..Default::default() }, follow: Some(Follow { actor: 2, distance: f32::NAN }), ..Default::default() }) });
        s.put(Some(1), Track::Effect1, Key { tick: 1.0, act: Act::Effect(Effect { height: f32::NAN, ..Default::default() }) });
        s.forged.push(Forged { id: 3, parts: vec![Part { turn: [f32::NAN; 3], ..Default::default() }], ..Default::default() });
        s.tidy();
        assert_eq!(Setup::parse(&s.save().unwrap()).unwrap(), s);
        assert!(s.length <= END && s.camera[0].tick <= END);
    }
    #[test]
    fn damaged_numbers() {
        let a = |id| Actor { id, folder: Some(9), source: Source::Forged(9), ..Default::default() };
        let mut s = Setup { actors: vec![a(5), a(5)], folders: vec![Folder { id: 9, ..Default::default() }], forged: vec![Forged { id: 9, ..Default::default() }], last: u32::MAX, ..Default::default() };
        s.put(None, Track::Camera, Key { tick: 0.0, act: Act::Camera(Shot { follow: Some(Follow { actor: 5, distance: 1.0 }), ..Default::default() }) });
        s.tidy();
        assert_eq!(s.actors.iter().map(|a| a.id).collect::<Vec<_>>(), [1, 2]);
        assert!(s.actors.iter().all(|a| a.folder == Some(s.folders[0].id) && a.source == Source::Forged(s.forged[0].id)));
        assert!(matches!(&s.camera[0].act, Act::Camera(Shot { follow: Some(Follow { actor: 1, .. }), .. })));
        assert_eq!(s.number(), 5);
        // What is in order stays as it is.
        let was = s.clone();
        s.tidy();
        assert_eq!(s, was);
    }
}
