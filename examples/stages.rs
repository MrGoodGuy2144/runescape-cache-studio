//! For tools/passing.py: who is where in the world, and when, by the game's files. Usage: stages CACHE > stages.tsv
use rsct::cache::{Cache, Kind};
use rsct::stages::{Stages, When, forms};
use std::collections::HashMap;

fn main() -> anyhow::Result<()> {
    let c = Cache::new(rsct::source::open_dir(std::env::args().nth(1).expect("the game's cache").as_ref())?, None);
    let (stages, places) = (Stages::new(&c)?, rsct::places::Places::new(&c)?);
    // Whether somebody is only ever a part of others who are there during quests.
    let mut parts: HashMap<u32, bool> = HashMap::new();
    for r in c.list(Kind::Npc)?.iter() {
        let Ok(m) = c.config(Kind::Npc, r.id) else { continue };
        for f in forms(Kind::Npc, &m) {
            *parts.entry(f).or_insert(true) &= matches!(stages.by_game(Kind::Npc, r.id, &m), When::Quest(_));
        }
    }
    for (id, (x, y, level)) in places.people(&c) {
        let m = c.config(Kind::Npc, id)?;
        let forms = forms(Kind::Npc, &m);
        let name = forms.iter().chain([&id]).find_map(|i| c.name_of("npc", *i as i64)).unwrap_or_default();
        let when = if parts.get(&id) == Some(&true) { "Part".into() } else { format!("{:?}", stages.by_game(Kind::Npc, id, &m)) };
        println!("{id}\t{}\t{name}\t{}\t{}\t{x}\t{y}\t{level}", when.split('(').next().unwrap(), c.internal("npc", id).unwrap_or_default(), forms.iter().map(|f| f.to_string()).collect::<Vec<_>>().join(" "));
    }
    Ok(())
}
