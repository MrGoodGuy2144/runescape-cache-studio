//! Decodes everything in a real cache and reports what fails: `check FOLDER [WHAT]`.
use rayon::prelude::*;
use rsct::{cache::*, core::*, source::*};
use std::{collections::BTreeMap, sync::Arc, time::Instant};

fn report<T: Send>(what: &str, ids: Vec<u32>, f: impl Fn(u32) -> anyhow::Result<T> + Sync) {
    let t = Instant::now();
    let n = ids.len();
    let bad: Vec<_> = ids.into_par_iter().filter_map(|i| f(i).err().map(|e| (i, format!("{:#}", e.root_cause())))).collect();
    println!("{what}: {n} checked, {} failed, {:.1?}", bad.len(), t.elapsed());
    let mut g: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for (i, e) in bad { g.entry(e).or_default().push(i) }
    let mut g: Vec<_> = g.into_iter().collect();
    g.sort_by_key(|x| std::cmp::Reverse(x.1.len()));
    for (e, i) in g.iter().take(6) { println!("   {}x {e}  e.g. {:?}", i.len(), &i[..i.len().min(4)]) }
}

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let c = Cache::new(open_dir(a[1].as_ref())?, None);
    let want = |w: &str| a.get(2).is_none_or(|x| x == w);
    let step = |ids: Vec<u32>, max: usize| { let s = (ids.len() / max).max(1); ids.into_iter().step_by(s).collect::<Vec<_>>() };
    let have = |i: u8| c.src.present(i).map(|p| p.unwrap_or_default().into_iter().collect::<Vec<u32>>());
    if want("configs") {
        for k in Kind::ALL {
            let t = Instant::now();
            let l = c.list(k)?;
            let e = c.errors.lock().unwrap();
            println!("{}: {} rows, {} named, {} errors, {:.1?}", k.key(), l.len(), l.iter().filter(|r| r.title() != "(no name)").count(), e[&k].len(), t.elapsed());
            for x in e[&k].iter().take(4) { println!("   {x}") }
        }
    }
    let part = |ids: Vec<u32>| match a.get(3).and_then(|x| x.split_once('/')) {
        Some((i, n)) => { let (i, n): (usize, usize) = (i.parse().unwrap(), n.parse().unwrap()); ids.into_iter().skip(i).step_by(n).collect() }
        None => ids,
    };
    if want("live") {
        let dir = std::env::temp_dir().join(format!("rsct-live-{}", std::process::id()));
        let l = Arc::new(LiveSource::new(dir));
        let t = Instant::now();
        println!("live indexes {:?} {:.1?}", l.indexes()?, t.elapsed());
        let c = Cache::new(l.clone(), None);
        println!("item 1205 = {:?}", c.config(Kind::Item, 1205)?.get("name"));
        let c = Cache::new(open_dir(a[1].as_ref())?, Some(l));
        c.download.store(true, std::sync::atomic::Ordering::Relaxed);
        let r = c.tracks()?.iter().find(|r| r.name == "Soundscape").unwrap().clone();
        let t = Instant::now();
        let p = c.sound(idx::MUSIC, r.id)?;
        println!("{} ({}) {:.1} s, {:.1?}", r.name, r.note, p.seconds(), t.elapsed());
        return Ok(());
    }
    if want("sprites") { report("sprites", part(have(idx::SPRITES)?), |i| c.sprite(i)) }
    if want("materials") { report("materials", c.entries(idx::MATERIALS, 0)?.iter().map(|x| x.0).collect(), |i| c.material(i)) }
    if want("models") { report("models", part(have(idx::MODELS)?), |i| c.model(i)) }
    if want("textures") { report("textures", step(have(idx::TEXTURES_DDS)?, 1500), |i| c.texture(i, 128)) }
    if want("rawtextures") { report("raw textures", step(have(idx::TEXTURES_RAW)?, 150), |i| rsct::image2d::texture(&c.file(idx::TEXTURES_RAW, i)?, 128)) }
    if want("sounds") { report("sounds", have(idx::SOUNDS)?, |i| c.sound(idx::SOUNDS, i)) }
    if want("music") {
        let t = c.tracks()?;
        println!("{} titled tracks, {} not downloaded, first {:?}", t.len(), t.iter().filter(|r| !r.note.is_empty()).count(), t.first().map(|r| r.title().to_string()));
        report("music", step(t.iter().filter(|r| r.note.is_empty()).map(|r| r.id).collect(), 60), |i| c.sound(idx::MUSIC, i));
    }
    let _ = Arc::strong_count(&c.src);
    Ok(())
}
