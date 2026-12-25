//! Transmogrifications: items that turn the player into something else.
//!
//! The game files hold the items, the things and the movements, but not which belongs to which:
//! that is decided on the server. The table below joins them by their internal names, which are
//! mostly the same (item POSTBAG_TRANSMOG_AHRIM, NPC POSTBAG_TRANSMOG_AHRIM).
use crate::anim::{Animation, Motion, Rest};
use crate::cache::{Cache, Kind, Row, Tag};
use crate::model::{Model, Part, Vertex};
use crate::raster::Scene;
use anyhow::{Result, anyhow};
use serde_json::{Map, Value};
use std::sync::Arc;

/// item, list, what it turns into, and optionally:
/// `start=PLAYER+EFFECT` and `back=PLAYER+EFFECT` movements (`*`: one further for each form),
/// `hold=PLAYER` while transformed, `with` where the thing's effect starts together with the player's
/// movement, `gone` where the player is not seen during it, `puff=SECONDS` for smoke at that moment
/// (the game's smoke is made of particles, which are drawn by its engine and not in a model), and
/// `?` where the files do not settle what it turns into.
const TABLE: &str = "
6583 main 2626
22560 main 14702
22562 main 14703
22564 main 14704
22566 main 14705
41906 main 25166-25175
41908 main 25176-25185
34936 main 21134
34938 main 21134
36165 main fx5939 start=27848+5938 hold=27850 back=27853+5940
7927 main 3689-3694
40730 main 24786
19832 main fx2838 start=14870 back=14884 with gone
42393 main 25428-25443
42386 main 25415-25427
44179 main 25886-25891
35884 main 21366-21369 ?
36221 main model108230 hold=27926 ?
5733 main JMOD ?
44220 main 25922-25925
44217 main 25919
44218 main 25920
44219 main 25921
44216 main 25918
48543 main 21366-21369 ?
50182 main 27012
50536 main 27249,27250,27253,27251,27252,27254,27255
53072 main 28993
53272 main 29174-29177
53203 main 29004-29018
53570 main 29457-29470
54066 main 29656-29659
56178 main 30761-30764
56179 main 30765
57616 main 31326
58699 main fx6230 hold=28903 ?
59764 main 32343,32344
60011 main 17520
60012 main 17521
60013 main 17522
60015 main 17797
60014 main 17523
11809 quest 33024-33029 start=7304+1248* back=7303+1254*
57155 quest 31131-31133
4031 quest 1487
4029 quest 1485
4030 quest 1486
4024 quest 1480
4025 quest 1481
4026 quest 1482
4027 quest 1483
4028 quest 1484
10595 quest 5446 start=5714+1015 back=5716+1016
20690 quest 13579
42353 quest 25359
51471 quest 26576
31197 hunter fx4786 start=23301 back=23302 puff=1.7
31200 hunter fx4786 start=23301 back=23302 puff=1.7
31198 hunter fx4782 start=23293 back=23297 with puff=1.2
31201 hunter fx4782 start=23293 back=23297 with puff=1.2
31196 hunter fx4785 start=23298 back=23300 with
31199 hunter fx4785 start=23298 back=23300 with
25371 hunter 15972
37201 blast 22526,22527
42296 blast 23225
20801 hats 2598,2216 start=534
20802 hats 2599,2239 start=534
20803 hats 2604,2358 start=412+121
20804 hats 2613,2432 start=412+121
20805 hats 2649,2433 start=361+122
20806 hats 2650,2434 start=361+122
20795 hats 3297,2719 start=317
20796 hats 3379,2720 start=318
20797 hats 3417,2721 start=507+91
20798 hats 3462,3092 start=508+91
20799 hats 3468,3131 start=512+92
20800 hats 3480,3224 start=513+92
52816 hats 3297,2719 start=317
52817 hats 3379,2720 start=318
52818 hats 3417,2721 start=507+91
52819 hats 3462,3092 start=508+91
52820 hats 3468,3131 start=512+92
52821 hats 3480,3224 start=513+92
42641 post 8080
42642 post 8081
42643 post 25465
42644 post 25466
42645 post 25467
42646 post 25468
42647 post 25469
42648 post 25470
44376 post 25964
44377 post 25965
44378 post 25966
44379 post 25967
44380 post 25968
44381 post 25969
42649 post 25471
42650 post 25472
42651 post 25473
42652 post 25474
42653 post 25475
";
/// Groups as on the wiki's page about transmogrification.
const LISTS: [(&str, &str); 6] =
    [("main", "Rings and other items"), ("post", "Postbag from the Hedge"), ("quest", "Quest items"), ("hunter", "Treasure Hunter"), ("blast", "GameBlast"), ("hats", "Death hats")];
/// The game's own transmogrification menu, and its three categories.
const MENU: u32 = 15103;
const MENU_KINDS: [(u32, &str); 3] = [(15105, "Barrows"), (15106, "Inanimate"), (15107, "NPC")];
/// Who is transformed: the game's plain man and woman.
pub const PEOPLE: [(&str, u32); 2] = [("Man", 1), ("Woman", 4)];
const STAND: u32 = 808;
const EFFECTS: [(u32, &str); 6] = [(5939, "Present"), (2838, "Pile of bones"), (4786, "Rabbit"), (4782, "Lamb"), (4785, "Chick"), (6230, "Rocking horse")];
/// Length of a puff of smoke in seconds.
const PUFF: f32 = 1.1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Thing {
    Npc(u32),
    /// Part of the movement itself, not a creature.
    Effect(u32),
    /// A bare model around the person.
    Model(u32),
}
impl Thing {
    /// None as kind for a bare model.
    pub fn place(self) -> (Option<Kind>, u32) {
        match self {
            Thing::Npc(i) => (Some(Kind::Npc), i),
            Thing::Effect(i) => (Some(Kind::Effect), i),
            Thing::Model(i) => (None, i),
        }
    }
}
/// Movement of the player and an effect with it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Change {
    pub player: u32,
    pub effect: Option<u32>,
    each: bool,
}
impl Change {
    fn parse(s: &str) -> Option<Self> {
        let each = s.ends_with('*');
        let (p, e) = s.trim_end_matches('*').split_once('+').map_or((s, None), |(p, e)| (p, e.parse().ok()));
        Some(Self { player: p.parse().ok()?, effect: e, each })
    }
    pub fn effect_for(&self, form: usize) -> Option<u32> {
        self.effect.map(|e| if self.each { e + form as u32 } else { e })
    }
}
#[derive(Clone, Debug, Default)]
pub struct Transmog {
    pub item: u32,
    pub list: &'static str,
    pub things: Vec<Thing>,
    pub start: Option<Change>,
    pub back: Option<Change>,
    pub hold: Option<u32>,
    with: bool,
    gone: bool,
    puff: Option<f32>,
    /// False where nothing in the files confirms the match.
    pub sure: bool,
}

/// The table, or one line of it.
fn table(c: &Cache, only: Option<u32>) -> Vec<Transmog> {
    let mut out = vec![];
    for l in TABLE.lines().filter(|l| !l.is_empty()) {
        let mut w = l.split_whitespace();
        let (Some(item), Some(list), Some(things)) = (w.next().and_then(|i| i.parse().ok()), w.next(), w.next()) else { continue };
        if only.is_some_and(|o| o != item) {
            continue;
        }
        let mut t = Transmog { item, sure: true, ..Default::default() };
        t.list = LISTS.iter().find(|x| x.0 == list).map_or("", |x| x.1);
        for p in things.split(',') {
            if let Some(m) = p.strip_prefix("model") {
                t.things.extend(m.parse().ok().map(Thing::Model));
            } else if p == "JMOD" {
                let staff = |i: &u32| c.internal("npc", *i).is_some_and(|n| n.starts_with("JMOD_") && n.contains("TRANSMOG"));
                t.things.extend((0..c.last_npc()).filter(staff).map(Thing::Npc));
            } else if let Some(f) = p.strip_prefix("fx") {
                t.things.extend(f.parse().ok().map(Thing::Effect));
            } else {
                let (a, b) = p.split_once('-').unwrap_or((p, p));
                let (a, b): (u32, u32) = (a.parse().unwrap_or(1), b.parse().unwrap_or(0));
                t.things.extend((a..=b).map(Thing::Npc));
            }
        }
        for x in w {
            match x.split_once('=') {
                Some(("start", v)) => t.start = Change::parse(v),
                Some(("back", v)) => t.back = Change::parse(v),
                Some(("hold", v)) => t.hold = v.parse().ok(),
                Some(("puff", v)) => t.puff = v.parse().ok(),
                _ if x == "with" => t.with = true,
                _ if x == "gone" => t.gone = true,
                _ => t.sure = false,
            }
        }
        out.push(t);
    }
    out
}

/// One from the table, without looking through the whole menu.
pub fn one(c: &Cache, item: u32) -> Option<Transmog> {
    table(c, Some(item)).pop()
}
/// All of them: the table, and whatever the game's menu has gained since.
pub fn all(c: &Cache) -> Result<Vec<Transmog>> {
    let mut out = table(c, None);
    let menu = c.enum_values(MENU).unwrap_or_default();
    let new: Vec<u32> = menu.values().filter_map(|v| Some(v.as_u64()? as u32)).filter(|i| !out.iter().any(|t| t.item == *i)).collect();
    if !new.is_empty() {
        let npcs: std::collections::HashMap<String, u32> = (0..c.last_npc()).filter_map(|i| Some((c.internal("npc", i)?, i))).collect();
        for item in new {
            let name = c.internal("item", item).unwrap_or_default();
            let numbered = (1..40).map(|n| format!("{name}_NPC_{n}"));
            let things = [name.clone(), format!("{name}_NPC")].into_iter().chain(numbered).filter_map(|n| npcs.get(&n)).map(|i| Thing::Npc(*i)).collect();
            out.push(Transmog { item, list: LISTS[0].1, things, ..Default::default() });
        }
    }
    // Things from an older cache may not be there yet.
    out.retain(|t| c.raw_config(Kind::Item, t.item).is_ok());
    for t in &mut out {
        t.things.retain(|x| {
            let (kind, id) = x.place();
            kind.map_or_else(|| c.model(id).is_ok(), |k| c.raw_config(k, id).is_ok())
        });
    }
    Ok(out)
}

pub fn thing_name(c: &Cache, t: Thing) -> String {
    let (Some(kind), id) = t.place() else { return "Bubble".into() };
    // Effects have no names for people.
    if let Some(n) = EFFECTS.iter().find(|e| t == Thing::Effect(e.0)) {
        return n.1.into();
    }
    let internal = c.names_of(kind, id).unwrap_or_default();
    // Statues are all called the same; only their internal names tell them apart.
    for (part, name) in [("_M_V", "Statue of a man"), ("_F_V", "Statue of a woman")] {
        if internal.starts_with("DHAT_") && internal.contains(part) {
            return name.into();
        }
    }
    let name = c.config(kind, id).ok().and_then(|m| Some(m.get("name")?.as_str()?.to_string())).unwrap_or_default();
    // Names can hold colour codes such as <col=B8D1D1>.
    let mut plain = String::new();
    let mut inside = false;
    for ch in name.chars() {
        match ch {
            '<' => inside = true,
            '>' => inside = false,
            _ if !inside => plain.push(ch),
            _ => {}
        }
    }
    if !plain.is_empty() {
        return plain;
    }
    let short = internal.rsplit("TRANSMOG_").next().unwrap_or("").replace('_', " ").to_lowercase();
    if short.is_empty() { format!("Form {id}") } else { crate::cache::nice(&short) }
}

pub fn rows(c: &Cache) -> Result<Vec<Row>> {
    let kinds: Vec<_> = MENU_KINDS.iter().enumerate().map(|(i, (e, n))| (i as u32, *n, c.enum_values(*e).unwrap_or_default())).collect();
    let tag = |group, order, name: &str| Tag { group, order, name: name.into() };
    let mut out = vec![];
    for t in all(c)? {
        let m = c.config(Kind::Item, t.item)?;
        let internal = c.internal("item", t.item).unwrap_or_default();
        let mut name = m.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if internal.starts_with("DHAT_") {
            name += &format!(" (tier {})", internal.rsplit('_').next().unwrap_or(""));
        }
        let note = match t.things.len() {
            0 => "not known".into(),
            1 => String::new(),
            n => format!("{n} forms"),
        };
        let mut r = Row::new(t.item, name, internal, note);
        // Also found by what it turns into.
        for x in &t.things {
            r.find += &format!(" {}", thing_name(c, *x).to_lowercase());
        }
        let list = LISTS.iter().position(|l| l.1 == t.list).unwrap_or(0) as u32;
        r.tags.push(tag("Category", list, t.list));
        for (i, n, e) in &kinds {
            // The menu puts the Barrows brothers under NPC as well.
            if e.contains_key(&(t.item as i64)) {
                r.tags.push(tag("In the game's menu", *i, n));
            }
        }
        let own = if t.start.is_some() { "Has its own" } else { "None in the files" };
        r.tags.push(tag("Transform animation", t.start.is_none() as u32, own));
        out.push(r);
    }
    Ok(out)
}

/// Something that is visible for part of the time.
struct Clip {
    model: Model,
    rest: Rest,
    anim: Option<Arc<Animation>>,
    from: f32,
    to: f32,
    scale: [f32; 2],
    smoke: bool,
}
impl Clip {
    fn pose(&self, t: f32) -> Vec<([f32; 3], [f32; 3])> {
        let t = t - self.from;
        if self.smoke {
            return smoke_pose(&self.model, t / PUFF);
        }
        let mut p = match &self.anim {
            Some(a) => a.pose(&self.model, &self.rest, if a.once { t.min(a.length - 1e-3) } else { t }),
            None => self.model.verts.iter().map(|v| (v.pos, v.normal)).collect(),
        };
        let [w, h] = self.scale;
        if self.scale != [1.0; 2] {
            p.iter_mut().for_each(|p| p.0 = [p.0[0] * w, p.0[1] * h, p.0[2] * w]);
        }
        p
    }
}

const PUFFS: usize = 16;
/// Round clouds, all in the middle; `smoke_pose` spreads them.
fn smoke() -> Model {
    balls(PUFFS, 6, 10, 100, 110)
}
/// The game's bubble is made of particles as well: its model is empty.
fn bubble() -> Model {
    let mut m = balls(1, 16, 28, 37 << 10 | 4 << 7 | 95, 70);
    m.verts.iter_mut().for_each(|v| (v.pos, v.bone) = ([v.pos[0] * 560.0, v.pos[1] * 560.0 + 440.0, v.pos[2] * 560.0], 0));
    m
}
/// See-through balls of size 1. The bone tells which one.
fn balls(n: usize, rings: u32, sides: u32, hsl: u16, alpha: u8) -> Model {
    let mut m = Model::default();
    let mut index = vec![];
    for k in 0..n {
        let first = m.verts.len() as u32;
        for r in 0..=rings {
            let (y, w) = (std::f32::consts::PI * r as f32 / rings as f32).sin_cos();
            for s in 0..=sides {
                let (z, x) = (std::f32::consts::TAU * s as f32 / sides as f32).sin_cos();
                let n = [x * y, w, z * y];
                m.verts.push(Vertex { pos: n, normal: n, hsl, alpha, bone: k as u16, ..Default::default() });
            }
        }
        for r in 0..rings {
            for s in 0..sides {
                let a = first + r * (sides + 1) + s;
                let b = a + sides + 1;
                index.extend([a, a + 1, b, b, a + 1, b + 1]);
            }
        }
    }
    m.parts.push(Part { material: -1, index });
    m
}
fn smoke_pose(m: &Model, k: f32) -> Vec<([f32; 3], [f32; 3])> {
    let out = 1.0 - (1.0 - k.clamp(0.0, 1.0)).powi(3);
    let size = 170.0 * (0.35 + out) * (1.0 - k.clamp(0.0, 1.0).powi(3));
    let place = |b: u16| {
        // Turning by the golden angle spreads them evenly.
        let (s, c) = (b as f32 * 2.4).sin_cos();
        let up = b as f32 / PUFFS as f32;
        let r = (80.0 + 190.0 * out) * (0.45 + 0.55 * ((b as f32 * 0.618).fract()));
        ([c * r, 60.0 + up * 700.0 + out * 60.0, s * r], size * (0.65 + 0.5 * (b as f32 * 0.37).fract()))
    };
    m.verts.iter().map(|v| {
        let (p, r) = place(v.bone);
        (std::array::from_fn(|i| p[i] + v.pos[i] * r), v.normal)
    }).collect()
}

/// A little play: the person, the change, and the thing.
pub struct Show {
    key: u32,
    clips: Vec<Clip>,
    length: f32,
    /// When the change begins, when it is done, and when the way back begins, in seconds.
    pub marks: [f32; 3],
}
impl Show {
    /// Triangles that can be seen at a time.
    pub fn triangles(&self, t: f32) -> usize {
        self.clips.iter().filter(|c| t >= c.from && t < c.to && !c.smoke).map(|c| c.model.triangles()).sum()
    }
}
impl Motion for Show {
    fn key(&self) -> u32 {
        self.key
    }
    fn length(&self) -> f32 {
        self.length
    }
    fn pose(&self, _: &Model, _: &Rest, t: f32) -> Vec<([f32; 3], [f32; 3])> {
        let t = t.rem_euclid(self.length);
        let mut out = vec![];
        for c in &self.clips {
            if t >= c.from && t < c.to {
                out.extend(c.pose(t));
            } else {
                // Everything in one point draws nothing.
                out.extend(c.model.verts.iter().map(|_| ([0.0; 3], [0.0; 3])));
            }
        }
        out
    }
}

/// The model of a thing by itself.
pub fn thing_model(c: &Cache, t: &Transmog, form: usize) -> Result<Model> {
    let (kind, id) = t.things.get(form).ok_or_else(|| anyhow!("the game files do not tell what this turns into"))?.place();
    let Some(kind) = kind else {
        let m = c.model(id)?;
        return Ok(if m.triangles() == 0 { bubble() } else { m });
    };
    let mut model = c.config_model(kind, id)?;
    let [w, h] = size_of(&c.config(kind, id)?);
    model.verts.iter_mut().for_each(|v| v.pos = [v.pos[0] * w, v.pos[1] * h, v.pos[2] * w]);
    Ok(model)
}
fn size_of(m: &Map<String, Value>) -> [f32; 2] {
    ["scale_xz", "scale_y"].map(|k| m.get(k).and_then(|v| v.as_u64()).map_or(1.0, |v| v as f32 / 128.0))
}

/// Builds the play for one form, with the scene to draw it in.
pub fn show(c: &Cache, t: &Transmog, form: usize, person: usize, texture: usize) -> Result<(Scene, Show)> {
    let whole = thing_model(c, t, form)?;
    let thing = t.things[form];
    let load = |id: u32, once: bool| -> Result<Arc<Animation>> {
        let mut a = c.animation(id)?;
        if !once {
            a = a.looping();
        }
        a.once = once;
        Ok(Arc::new(a))
    };
    let man = c.config_model(Kind::Npc, PEOPLE[person.min(1)].1)?;
    let stand = load(STAND, false)?;
    let mut clips: Vec<Clip> = vec![];
    let mut add = |model: &Model, anim: Option<Arc<Animation>>, from: f32, to: f32, scale: [f32; 2]| {
        if to > from {
            clips.push(Clip { rest: Rest::new(model), model: model.clone(), anim, from, to, scale, smoke: false });
        }
    };
    let effect = |id: u32, once: bool| -> Result<(Model, Option<Arc<Animation>>, [f32; 2])> {
        let m = c.config(Kind::Effect, id)?;
        let a = m.get("animation").and_then(|v| v.as_u64()).map(|a| load(a as u32, once)).transpose()?;
        Ok((c.config_model(Kind::Effect, id)?, a, size_of(&m)))
    };
    let length = |a: &Option<Arc<Animation>>| a.as_ref().map_or(3.0, |a| a.length);
    const ONE: [f32; 2] = [1.0; 2];
    let mut puffs = vec![];

    // First a person who does nothing, then the change.
    let begin = 1.4;
    add(&man, Some(stand.clone()), 0.0, begin, ONE);
    let mut turned = begin + 0.3;
    if let Some(s) = t.start {
        let a = load(s.player, true)?;
        turned = begin + a.length;
        if !t.gone {
            add(&man, Some(a), begin, turned, ONE);
        }
        if let Some(e) = s.effect_for(form) {
            let (m, a, k) = effect(e, true)?;
            let l = length(&a);
            add(&m, a, begin, begin + l, k);
        }
        puffs.extend(t.puff.map(|p| begin + p));
    } else {
        add(&man, Some(stand), begin, turned, ONE);
        puffs.push(begin);
    }

    // Then the thing.
    let mut now = turned;
    match thing {
        Thing::Npc(id) => {
            let scale = size_of(&c.config(Kind::Npc, id)?);
            let model = c.config_model(Kind::Npc, id)?;
            let own = c.own_animations(Kind::Npc, id);
            let find = |n: &str| own.iter().find(|x| x.0 == n).and_then(|x| load(x.1, false).ok());
            // Whole rounds, long enough to see it move, but nobody wants to wait a minute.
            let rounds = |a: &Option<Arc<Animation>>, least: f32| a.as_ref().map_or(least, |a| (a.length * (least / a.length).ceil().max(1.0)).min(7.0));
            let idle = find("Stand").or_else(|| own.first().and_then(|x| load(x.1, false).ok()));
            let l = rounds(&idle, 3.0);
            add(&model, idle, now, now + l, scale);
            now += l;
            let walk = find("Walk");
            if walk.is_some() {
                let l = rounds(&walk, 2.4);
                add(&model, walk, now, now + l, scale);
                now += l;
            }
        }
        Thing::Effect(_) | Thing::Model(_) => {
            let (m, a, k) = match thing {
                Thing::Effect(id) => effect(id, t.with)?,
                _ => (whole.clone(), None, ONE),
            };
            if t.with {
                now = now.max(begin + length(&a));
                add(&m, a, begin, now, k);
                turned = begin + t.puff.unwrap_or(1.0);
            } else {
                let l = length(&a).max(if a.is_none() && t.hold.is_some() { 6.0 } else { 3.0 });
                if let Some(h) = t.hold {
                    add(&man, Some(load(h, false)?), now, now + l, ONE);
                }
                add(&m, a, now, now + l, k);
                now += l;
            }
        }
    }

    // And back again, where the game has a movement for that.
    let ended = now;
    if let Some(b) = t.back {
        let a = load(b.player, true)?;
        now += a.length;
        add(&man, Some(a), ended, now, ONE);
        if let Some(e) = b.effect_for(form) {
            let (m, a, k) = effect(e, true)?;
            let l = length(&a);
            add(&m, a, ended, ended + l, k);
        }
        puffs.extend(t.puff.map(|_| ended));
    }
    for p in puffs {
        clips.push(Clip { model: smoke(), rest: Rest::new(&Model::default()), anim: None, from: p, to: p + PUFF, scale: ONE, smoke: true });
    }

    // Seen from where person and thing fit; big effects may push the camera back a little.
    let mut both = whole;
    both.merge(man);
    let (lo, hi) = both.bounds();
    let far = Scene::new(both, Default::default()).radius * 0.5;
    let (mut a, mut b) = (lo, hi);
    for k in clips.iter().filter(|k| !k.smoke) {
        let used: std::collections::HashSet<u32> = k.model.parts.iter().flat_map(|p| p.index.iter().copied()).filter(|i| k.model.verts[*i as usize].alpha > 0).collect();
        for n in 0..6 {
            let p = k.pose(k.from + (k.to - k.from) * (n as f32 + 0.5) / 6.0);
            for v in used.iter().map(|i| p[*i as usize].0) {
                for i in 0..3 {
                    a[i] = a[i].min(v[i].max(lo[i] - far));
                    b[i] = b[i].max(v[i].min(hi[i] + far));
                }
            }
        }
    }
    let mut all = Model::default();
    clips.iter().for_each(|k| all.merge(k.model.clone()));
    let mut scene = c.scene(all, texture);
    scene.centre = std::array::from_fn(|i| (a[i] + b[i]) / 2.0);
    scene.floor = 0.0;
    scene.radius = (0..3).map(|i| (b[i] - a[i]).powi(2)).sum::<f32>().sqrt() / 2.0;
    let key = 1 << 31 | t.item << 10 | (form as u32) << 1 | person as u32;
    Ok((scene, Show { key, clips, length: now, marks: [begin, turned, ended] }))
}

/// Whether an item is on the list, for a link from its own page.
pub fn has(item: u32) -> bool {
    TABLE.lines().any(|l| l.split(' ').next().and_then(|i| i.parse().ok()) == Some(item))
}
/// How sure the form is, and where the change comes from.
pub fn notes(t: &Transmog) -> [(&'static str, &'static str); 2] {
    let form = match (t.things.is_empty(), t.sure) {
        (true, _) => "not in the game files",
        _ if t.things.iter().any(|x| matches!(x, Thing::Model(_))) => "bubble drawn here, not the game's own",
        (_, false) => "best guess, not confirmed by the files",
        _ => "matched from names in the files",
    };
    [("form", form), ("change", if t.start.is_some() { "the game's own animation" } else { "none in the files; smoke added here" })]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_is_complete() {
        let lines: Vec<&str> = TABLE.lines().filter(|l| !l.is_empty()).collect();
        let mut seen = std::collections::HashSet::new();
        for l in &lines {
            let w: Vec<&str> = l.split_whitespace().collect();
            assert!(w.len() >= 3 && LISTS.iter().any(|x| x.0 == w[1]), "{l}");
            assert!(seen.insert(w[0]), "twice: {l}");
            for x in &w[3..] {
                let known = matches!(*x, "?" | "with" | "gone") || x.split_once('=').is_some_and(|(k, v)| match k {
                    "start" | "back" => Change::parse(v).is_some(),
                    "hold" => v.parse::<u32>().is_ok(),
                    "puff" => v.parse::<f32>().is_ok(),
                    _ => false,
                });
                assert!(known, "{l}: {x}");
            }
        }
        assert!(has(6583) && !has(4151));
    }
    #[test]
    fn smoke_grows_and_goes() {
        let m = smoke();
        let wide = |k: f32| smoke_pose(&m, k).iter().map(|p| p.0[0].abs()).fold(0.0, f32::max);
        assert!(wide(0.5) > wide(0.0));
        let last = smoke_pose(&m, 1.0);
        assert!(m.parts[0].index.chunks(3).all(|t| last[t[0] as usize].0 == last[t[1] as usize].0));
    }
}
