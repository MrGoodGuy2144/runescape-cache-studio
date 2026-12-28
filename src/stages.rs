//! Who and what is only there during a quest. Things that change have a list of what they are at each step of
//! something, and quests tell at which step they begin and end.
use crate::cache::{Cache, Kind};
use crate::core::idx;
use anyhow::Result;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::LazyLock;

/// What the game's files do not say, made by tools/passing.py: people who are only there during a quest or an event,
/// and others who come and go but belong to the world.
static LISTED: LazyLock<HashMap<u32, bool>> = LazyLock::new(|| {
    let line = |l: &str| Some((l.get(1..)?.split(' ').next()?.parse().ok()?, l.starts_with('q')));
    include_str!("passing.txt").lines().filter_map(line).collect()
});

/// What the game remembers: which value, and which of its bits.
type Var = (u8, u16, u8, u8);

/// What something is at each step.
#[derive(Debug, PartialEq)]
struct Steps {
    varbit: Option<u32>,
    varp: Option<u16>,
    list: Vec<Option<u32>>,
    /// After the last of them.
    rest: Option<u32>,
}
fn steps(kind: Kind, m: &Map<String, Value>) -> Option<Steps> {
    let (v, two) = ["variants", "variants_2", "variants_old", "variants_2_old"].iter().find_map(|k| Some((m.get(*k)?, k.contains("_2"))))?;
    let (key, none) = if kind == Kind::Npc { ("npcs", 0xffff) } else { ("objects", 0x7fff) };
    let id = |v: &Value| v.as_u64().map(|v| v as u32).filter(|v| *v != none && *v < 0x7fff_ffff);
    // What is called the default is the last of the list.
    let list = v[key].as_array()?.iter().chain(v.get("default")).map(id).collect();
    let var = |k: &str, none: u64| v[k].as_u64().filter(|v| *v < none);
    Some(Steps { varbit: var("varbit", 0xffff).map(|v| v as u32), varp: var("varp", 0xffff).map(|v| v as u16), list, rest: if two { id(&v["fallback"]) } else { None } })
}
impl Steps {
    fn at(&self, step: i64) -> Option<u32> {
        usize::try_from(step).ok().and_then(|s| self.list.get(s).copied()).unwrap_or(self.rest)
    }
    fn any(&self) -> Option<u32> {
        self.list.iter().copied().chain([self.rest]).flatten().next()
    }
}
/// Everything that something which changes can be, in order.
pub fn forms(kind: Kind, m: &Map<String, Value>) -> Vec<u32> {
    let mut out: Vec<u32> = vec![];
    for id in steps(kind, m).into_iter().flat_map(|s| s.list.into_iter().chain([s.rest])).flatten() {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum When {
    /// Already for someone new to the game.
    Always(u32),
    /// Since some step of a quest, and still when it is over.
    After(u32),
    /// Only at some steps of a quest.
    Quest(u32),
    /// Only at some steps of something else.
    Sometimes(u32),
    Never,
}

pub struct Stages {
    bits: HashMap<u32, Var>,
    /// When quests are over.
    ends: HashMap<Var, i64>,
}
impl Stages {
    pub fn new(c: &Cache) -> Result<Self> {
        let bits: HashMap<u32, Var> = c.entries(idx::CONFIG, 69)?.iter().filter_map(|(id, d)| Some((*id, bits(d)?))).collect();
        let mut ends = HashMap::new();
        for q in c.list(Kind::Quest)?.iter() {
            let Ok(m) = c.config(Kind::Quest, q.id) else { continue };
            for (k, key) in [("varps", "varp"), ("varbits", "varbit"), ("varbits_old", "varbit")] {
                for v in m.get(k).and_then(|v| v.as_array()).into_iter().flatten() {
                    let (Some(id), Some(end)) = (v[key].as_u64(), v["end"].as_i64()) else { continue };
                    if let Some(var) = if key == "varp" { Some((0, id as u16, 0, 31)) } else { bits.get(&(id as u32)).copied() } {
                        ends.insert(var, end);
                    }
                }
            }
        }
        Ok(Self { bits, ends })
    }
    /// What to show of something, and whether it is only there during a quest, an event or the like.
    /// Things that come and go without a quest are left out.
    pub fn look(&self, kind: Kind, id: u32, m: &Map<String, Value>) -> Option<(u32, bool)> {
        let listed = LISTED.get(&id).filter(|_| kind == Kind::Npc);
        match self.by_game(kind, id, m) {
            When::Always(id) => Some((id, listed == Some(&true))),
            // Something else may stand there before that.
            When::After(id) => (kind == Kind::Npc).then_some((id, listed == Some(&true))),
            When::Quest(id) => Some((id, true)),
            When::Sometimes(id) => (kind == Kind::Npc).then_some((id, listed != Some(&false))),
            When::Never => None,
        }
    }
    /// When something is there, and what it is then.
    pub fn by_game(&self, kind: Kind, id: u32, m: &Map<String, Value>) -> When {
        let Some(s) = steps(kind, m).filter(|_| !m.contains_key("models")) else { return When::Always(id) };
        if let Some(id) = s.at(0) {
            return When::Always(id);
        }
        let Some(any) = s.any() else { return When::Never };
        let var = s.varbit.and_then(|v| self.bits.get(&v).copied()).or(s.varp.map(|v| (0, v, 0, 31)));
        match var.and_then(|v| self.ends.get(&v)) {
            Some(end) => s.at(*end).map_or(When::Quest(any), When::After),
            None => When::Sometimes(any),
        }
    }
}
fn bits(d: &[u8]) -> Option<Var> {
    let mut r = crate::core::Reader::new(d);
    let mut v = (0, 0, 0, 31);
    loop {
        match r.u8().ok()? {
            0 => return Some(v),
            1 => (v.0, v.1) = (r.u8().ok()?, r.u16().ok()?),
            2 => (v.2, v.3) = (r.u8().ok()?, r.u8().ok()?),
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn before_during_and_after() {
        let stages = Stages { bits: HashMap::from([(7, (0, 40, 2, 5)), (8, (0, 41, 0, 0))]), ends: HashMap::from([((0, 40, 2, 5), 3)]) };
        let when = |kind, key: &str, v: Value| stages.by_game(kind, 9, json!({ key: v }).as_object().unwrap());
        let npc = |list: Value, last: u32| when(Kind::Npc, "variants", json!({ "varbit": 7, "varp": 65535, "npcs": list, "default": last }));
        assert_eq!(npc(json!([65535, 20, 21]), 65535), When::Quest(20));
        assert_eq!(npc(json!([65535, 20, 65535]), 21), When::After(21));
        // Past the end of the list there is nobody.
        assert_eq!(npc(json!([65535, 20]), 21), When::Quest(20));
        // An empty list has only the last one.
        assert_eq!(npc(json!([]), 21), When::Always(21));
        assert_eq!(npc(json!([65535]), 65535), When::Never);
        let object = |list: Value, last: u32| when(Kind::Object, "variants_2", json!({ "varbit": 8, "varp": 65535, "fallback": 50, "objects": list, "default": last }));
        assert_eq!(object(json!([32767]), 33), When::Sometimes(33));
        assert_eq!(object(json!([65535]), 33), When::Always(65535));
        assert_eq!(when(Kind::Npc, "models", json!([1])), When::Always(9));
        let m = json!({ "variants_2": { "varbit": 8, "varp": 65535, "fallback": 50, "objects": [32767, 4, 4], "default": 33 } });
        assert_eq!(forms(Kind::Object, m.as_object().unwrap()), [4, 33, 50]);
    }

    #[test]
    fn list() {
        let lines = include_str!("passing.txt").lines().filter(|l| !l.starts_with('#')).count();
        assert!(LISTED.len() == lines && lines > 300);
        assert_eq!((LISTED.get(&4501), LISTED.get(&13112)), (Some(&true), Some(&false)));
    }

    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn people_of_quests() {
        let dir = std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE");
        let c = Cache::new(crate::source::open_dir(std::path::Path::new(&dir)).unwrap(), None);
        let stages = Stages::new(&c).unwrap();
        let look = |kind, id| stages.look(kind, id, &c.config(kind, id).unwrap());
        // Mossfists and Slimetoes, a mercenary, a customer of Ali and the lady of a dream.
        for id in [5889, 5890, 15886, 11644, 4502] {
            assert!(look(Kind::Npc, id).unwrap().1, "{id}");
        }
        // The squire of the Void Knights, Doris, a tool leprechaun, a jadinko and a banker.
        for id in [3790, 3381, 3021, 13112, 496] {
            assert!(!look(Kind::Npc, id).unwrap().1, "{id}");
        }
        // Anya's parasol, a trail nobody has made, and an ordinary chair.
        assert!(look(Kind::Object, 141032).unwrap().1);
        assert_eq!(look(Kind::Object, 19441), None);
        assert_eq!((stages.ends.len() > 200, stages.bits.len() > 40000), (true, true));
    }
}
