//! Where things are in the world. Objects and the starts of quests come from the game's files, and so do some
//! people; most people and the items on the ground are from the RuneScape Wiki.
use crate::cache::{Cache, Kind, plain};
use crate::core::{Reader, idx};
use crate::map::{self, Area};
use crate::routes::Place;
use anyhow::Result;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::LazyLock;

/// From the wiki, made by tools/places.py.
static WIKI: LazyLock<HashMap<(Kind, u32), &str>> = LazyLock::new(|| {
    let line = |l: &'static str| {
        let (id, at) = l.split_once(' ')?;
        let kind = if id.starts_with('n') { Kind::Npc } else { Kind::Item };
        Some(((kind, id.get(1..)?.parse().ok()?), at))
    };
    include_str!("places.txt").lines().filter(|l| !l.starts_with('#')).filter_map(line).collect()
});

pub fn has(kind: Kind) -> bool {
    matches!(kind, Kind::Object | Kind::Npc | Kind::Item | Kind::Quest)
}

pub struct Places {
    /// The few people whose places the game's files tell.
    people: HashMap<u32, Vec<Place>>,
    areas: Vec<Area>,
    /// Names written on the map, with their size.
    towns: Vec<(String, u8, u32, u32)>,
}
#[derive(Default, Debug)]
pub struct Found {
    pub at: Vec<Place>,
    /// How many of them are from the wiki.
    pub wiki: usize,
}

impl Places {
    pub fn new(c: &Cache) -> Result<Self> {
        let mut people: HashMap<u32, Vec<Place>> = HashMap::new();
        for (k, _) in c.table(idx::MAPS)?.files.iter().filter(|(_, f)| f.entries.contains(&2) && f.entries.contains(&3)) {
            let Ok(d) = c.entry_once(idx::MAPS, *k, 2) else { continue };
            for p in d.as_chunks::<4>().0 {
                let at = u16::from_be_bytes([p[0], p[1]]) as u32;
                let place = ((k & 127) * 64 + (at >> 7 & 63), (k >> 7) * 64 + (at & 63), (at >> 14) as u8);
                people.entry(u16::from_be_bytes([p[2], p[3]]) as u32).or_default().push(place);
            }
        }
        let signs: HashMap<u32, map::Sign> = c.entries(idx::CONFIG, 36)?.iter().filter_map(|(id, d)| Some((*id, map::sign(d).ok()?))).filter(|s| !s.1.name.is_empty()).collect();
        let mut towns = vec![];
        let all: Vec<u32> = c.table(idx::MAP_LABELS)?.files.keys().copied().collect();
        let all: Vec<_> = all.into_par_iter().filter_map(|id| c.entries_once(idx::MAP_LABELS, id).ok()).collect();
        for list in &all {
            for (_, d) in list.iter().filter(|e| e.0 == 1) {
                let mut r = Reader::new(d);
                for _ in 0..r.u16()? {
                    let (at, what, _) = (r.u32()?, r.u16()? as u32, r.u8()?);
                    // Those lie within other places.
                    let part = |n: &str| n.ends_with("Dig Site") || n.starts_with("Start of ");
                    if let Some(s) = signs.get(&what).filter(|s| !part(&s.name)) {
                        towns.push((plain(&s.name).trim_matches(['(', ')']).to_string(), s.size, at >> 14 & 0x3fff, at & 0x3fff));
                    }
                }
            }
        }
        towns.sort();
        towns.dedup();
        Ok(Self { people, areas: map::areas(&c.entries(idx::WORLD_MAP, 0)?), towns })
    }

    /// All people and monsters with a known place.
    pub fn people(&self, c: &Cache) -> Vec<(u32, Place)> {
        let mut ids: Vec<u32> = self.people.keys().copied().chain(known(Kind::Npc)).collect();
        ids.sort();
        ids.dedup();
        ids.into_iter().flat_map(|id| self.of(c, Kind::Npc, id).unwrap_or_default().at.into_iter().map(move |p| (id, p))).collect()
    }
    /// Reads the whole world for an object, which takes about half a second; the others are quick.
    pub fn of(&self, c: &Cache, kind: Kind, id: u32) -> Result<Found> {
        let mut out = match kind {
            Kind::Object => map::places(c, &[id])?,
            Kind::Npc => self.people.get(&id).cloned().unwrap_or_default(),
            Kind::Quest => quest(c, id)?,
            _ => vec![],
        };
        out.sort();
        out.dedup();
        let game = out.len();
        // Someone who walks around is noted a few tiles away there.
        let near = |a: &Place, b: &Place| a.2 == b.2 && a.0.abs_diff(b.0).max(a.1.abs_diff(b.1)) <= 5;
        let more: Vec<Place> = wiki(kind, id).filter(|p| !out.iter().any(|o| near(o, p))).collect();
        out.extend(more);
        Ok(Found { wiki: out.len() - game, at: out })
    }

    /// The dungeon, or on the surface the nearest name on the map.
    pub fn name(&self, at: Place) -> &str {
        self.place(at).unwrap_or(if self.areas.iter().any(|a| a.has(at.0, at.1)) { "Surface" } else { "Unnamed part of the world" })
    }
    /// What one enters: a dungeon, a town, or outside of those a smaller place. No kingdoms, as they
    /// would be named on every road between two towns.
    pub fn entered(&self, (x, y, level): Place) -> Option<&str> {
        if self.areas.iter().filter(|a| a.has(x, y)).min_by_key(|a| a.tiles()).is_some_and(|a| a.name != "RuneScape Surface") {
            return self.place((x, y, level));
        }
        let far = |t: &&(String, u8, u32, u32)| t.2.abs_diff(x).max(t.3.abs_diff(y));
        let near = |size: u8, most: u32| self.towns.iter().filter(|t| t.1.min(2) == size && far(t) <= most && !t.0.starts_with("Kingdom of ")).min_by_key(far);
        near(1, 45).or_else(|| near(0, 25)).or_else(|| near(1, 70)).or_else(|| near(2, 160)).map(|t| &t.0[..])
    }
    /// The same as the name, or nothing without one close by.
    pub fn place(&self, (x, y, _): Place) -> Option<&str> {
        let area = self.areas.iter().filter(|a| a.has(x, y)).min_by_key(|a| a.tiles());
        let surface = area.is_none_or(|a| a.name == "RuneScape Surface");
        if let Some(a) = area.filter(|_| !surface) {
            return Some(&a.name);
        }
        // A town reaches farther than a single building.
        let far = |t: &&(String, u8, u32, u32)| t.2.abs_diff(x).max(t.3.abs_diff(y));
        let size = |t: &&(String, u8, u32, u32)| t.1.min(2) as usize;
        let best = self.towns.iter().filter(|t| far(t) <= [30, 80, 160][size(t)]).min_by_key(|t| far(t) * [8, 4, 2][size(t)]);
        best.map(|t| &t.0[..])
    }
}

/// More than one when there are several ways to begin.
fn quest(c: &Cache, id: u32) -> Result<Vec<Place>> {
    let m = c.config(Kind::Quest, id)?;
    Ok(m.get("path").and_then(|p| p.as_array()).into_iter().flatten().filter_map(|p| p.as_u64()).map(|p| map_place(p as u32)).collect())
}
pub fn map_place(at: u32) -> Place {
    (at >> 14 & 0x3fff, at & 0x3fff, (at >> 28 & 3) as u8)
}
fn wiki(kind: Kind, id: u32) -> impl Iterator<Item = Place> {
    WIKI.get(&(kind, id)).into_iter().flat_map(|l| l.split(' ')).filter_map(crate::routes::place)
}
/// Everything of these kinds with a known place, except objects.
pub fn known(kind: Kind) -> impl Iterator<Item = u32> {
    WIKI.keys().filter(move |k| k.0 == kind).map(|k| k.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list() {
        let lines = include_str!("places.txt").lines().filter(|l| !l.starts_with('#')).count();
        assert_eq!(WIKI.len(), lines);
        assert!(WIKI.iter().all(|((k, i), l)| wiki(*k, *i).count() == l.split(' ').count()));
        assert_eq!(wiki(Kind::Item, 556).collect::<Vec<_>>(), [(2938, 3158, 0), (3030, 3637, 0)]);
        assert_eq!(map_place(53251483), (3250, 3483, 0));
    }

    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn in_the_world() {
        let dir = std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE");
        let c = Cache::new(crate::source::open_dir(std::path::Path::new(&dir)).unwrap(), None);
        let t = crate::sys::Instant::now();
        let p = Places::new(&c).unwrap();
        println!("{} people of the game, {} names, {} ms", p.people.len(), p.towns.len(), t.elapsed().as_millis());
        let squares = &c.table(idx::MAPS).unwrap().files;
        let exists = |(x, y, l): &Place| *l < 4 && squares.contains_key(&(x / 64 | y / 64 << 7));
        for kind in [Kind::Npc, Kind::Item, Kind::Quest] {
            let ids: Vec<u32> = c.list(kind).unwrap().iter().map(|r| r.id).collect();
            let found: Vec<_> = ids.iter().map(|i| (*i, p.of(&c, kind, *i).unwrap())).filter(|f| !f.1.at.is_empty()).collect();
            let bad: Vec<_> = found.iter().filter(|f| !f.1.at.iter().all(exists)).map(|f| f.0).collect();
            println!("{kind:?}: {} of {} have a place, {} places, {} outside {:?}", found.len(), ids.len(), found.iter().map(|f| f.1.at.len()).sum::<usize>(), bad.len(), &bad[..bad.len().min(8)]);
            assert!(found.len() > 200 && bad.len() * 50 < found.len());
            for (i, f) in found.iter().step_by(found.len() / 25) {
                println!("  {:?} {:?} {}", c.name_of(kind.key().trim_end_matches('s'), *i as i64), f.at[0], p.name(f.at[0]));
            }
        }
        let quest = p.of(&c, Kind::Quest, 51).unwrap();
        assert_eq!((quest.at[0], quest.wiki, p.name(quest.at[0])), ((3250, 3483, 0), 0, "Varrock"));
        let banker = p.of(&c, Kind::Npc, 496).unwrap();
        assert!(banker.at.iter().all(|a| p.name(*a) == "Al Kharid"), "{}", p.name(banker.at[0]));
        assert!(p.of(&c, Kind::Object, 782).unwrap().at.len() > 10);
    }
    /// The names one meets on the way, as street view writes them.
    #[test]
    #[ignore]
    fn on_the_way() {
        let c = Cache::new(crate::source::open_dir(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").as_ref()).unwrap(), None);
        let p = Places::new(&c).unwrap();
        let mut met: Vec<&str> = vec![];
        let way = [(3213u32, 3424u32), (3213, 3380), (3230, 3300), (3222, 3218), (3105, 3250), (2965, 3380)];
        for w in way.windows(2) {
            for i in 0..=100u32 {
                let at = |a: u32, b: u32| (a * (100 - i) + b * i) / 100;
                let n = p.entered((at(w[0].0, w[1].0), at(w[0].1, w[1].1), 0)).unwrap_or("-");
                if met.last() != Some(&n) {
                    met.push(n);
                }
            }
        }
        println!("{met:?}");
        assert!(["Varrock", "Lumbridge", "Draynor Village", "Falador"].iter().all(|n| met.iter().filter(|m| *m == n).count() == 1));
        assert_eq!(p.name((3213, 3424, 0)), "Varrock");
        for (at, name) in [((3112, 3155), "Wizards' Tower"), ((2928, 3286), "Crafting Guild"), ((3200, 3700), "Wilderness"), ((3165, 3490), "Grand Exchange"), ((3126, 3244), "Draynor Village"), ((2965, 3380), "Falador")] {
            assert_eq!(p.entered((at.0, at.1, 0)), Some(name));
        }
    }
}
