//! Writes what tools/places.py needs from the game: `cargo run --release --example places CACHE game.tsv`
use rsct::{cache::*, core::{Reader, idx}, source::open_dir};
use std::io::Write;

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let c = Cache::new(open_dir(a[1].as_ref())?, None);
    let mut o = std::io::BufWriter::new(std::fs::File::create(&a[2])?);
    for (id, d) in c.entries(idx::WORLD_MAP, 0)?.iter() {
        let mut r = Reader::new(d);
        r.string()?;
        r.string()?;
        r.u32()?;
        r.take(7)?;
        // The floor, a part of the world, and where the map in the game shows it.
        for _ in 0..r.u8()? {
            let level = r.u8()?;
            let v = (0..8).map(|_| r.u16().map(|v| v.to_string())).collect::<Result<Vec<_>, _>>()?;
            writeln!(o, "area\t{id}\t{level}\t{}", v.join("\t"))?;
        }
    }
    for (k, f) in &c.table(idx::MAPS)?.files {
        if f.entries.contains(&3) {
            writeln!(o, "square\t{}\t{}", k & 127, k >> 7)?;
        }
    }
    for (kind, name) in [(Kind::Npc, "npc"), (Kind::Item, "item")] {
        for r in c.list(kind)?.iter() {
            writeln!(o, "{name}\t{}\t{}", r.id, r.name)?;
        }
    }
    Ok(())
}
