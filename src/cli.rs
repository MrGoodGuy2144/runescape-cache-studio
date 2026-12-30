//! Command line. Without a command the window opens.
use crate::cache::{Cache, Kind};
use crate::export::{self, Progress, Sound, What};
use crate::history::{self, Snapshot};
use crate::source::*;
use anyhow::{Result, anyhow, bail, ensure};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

#[derive(Parser)]
#[command(version, about = "Browse, play, view and export everything in the RuneScape 3 cache.\nStart without a command to open the window.")]
pub struct Args {
    /// Cache folder: NXT client, Java client or a snapshot (default: found automatically)
    #[arg(long, global = true)]
    pub cache: Option<PathBuf>,
    /// Read everything from Jagex instead of a folder
    #[arg(long, global = true)]
    pub live: bool,
    /// Download files the cache folder does not have
    #[arg(long, global = true)]
    pub download: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}
#[derive(Subcommand)]
pub enum Command {
    /// Show the indexes and how complete they are
    Info,
    /// List things by name: items, npcs, objects, quests, achievements, effects, enums, structs, params, music
    List {
        kind: String,
        #[arg(default_value = "")]
        find: String,
        /// Only this category, for example Potions; "?" shows all categories
        #[arg(long)]
        category: Option<String>,
    },
    /// Search all game data, music, sounds, models, sprites and textures by name or number
    Search {
        #[arg(required_unless_present = "newest", default_value = "")]
        text: String,
        /// Newest things first, also without a text
        #[arg(long)]
        newest: bool,
        /// Also look at the text of properties, such as descriptions
        #[arg(long)]
        inside: bool,
        /// At most this many of each kind
        #[arg(long, default_value_t = 20)]
        most: usize,
    },
    /// Print one thing as JSON
    Show { kind: String, id: u32 },
    /// List what uses something: items, npcs, objects, models, sprites, sounds, music and so on
    Used { kind: String, id: u32 },
    /// List the places in the world of an item, npc, object or quest
    Where { kind: String, id: u32 },
    /// Save a picture of the world map
    Map {
        out: PathBuf,
        /// Tile in the middle, to the east and to the north
        #[arg(long, default_value = "3222,3240", value_delimiter = ',')]
        at: Vec<u32>,
        /// Tiles from side to side, and from top to bottom
        #[arg(long, default_value = "256,192", value_delimiter = ',')]
        tiles: Vec<u32>,
        #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u8).range(0..4))]
        floor: u8,
        /// Pixels for each tile, 1 to 8
        #[arg(long, default_value_t = 4)]
        scale: usize,
        /// Take the map of the RuneScape Wiki
        #[arg(long)]
        wiki: bool,
    },
    /// Print the link to the RuneScape Wiki: items, npcs, objects, quests, achievements, transmogs or music
    Wiki { kind: String, id: u32 },
    /// Export: all, one of the list kinds, or sprites, textures, interfaces, models, sounds, music, raw:INDEX
    Export {
        what: String,
        /// Only these numbers, for example 1-50,99
        #[arg(long)]
        ids: Option<String>,
        /// Only things whose name contains this text
        #[arg(long)]
        find: Option<String>,
        /// json or csv for data, ogg, flac or wav for sound
        #[arg(long)]
        format: Option<String>,
        #[arg(long, default_value = "export")]
        out: PathBuf,
    },
    /// Save the current game data, to compare with after an update
    Snapshot { folder: PathBuf },
    /// Show what changed since an older cache or snapshot
    Compare { old: PathBuf },
    /// Draws the window to a picture without opening it (for tests)
    #[command(hide = true)]
    Shot { page: String, out: PathBuf, #[arg(default_value = "")] find: String, #[arg(long, default_value_t = 1280)] width: u32, #[arg(long, default_value_t = 800)] height: u32, #[arg(long)] light: bool, #[arg(long)] large: bool, #[arg(long)] click: Vec<String>, #[arg(long)] ground: Option<u32>, #[arg(long)] sky: Option<u32>, #[arg(long)] grid: bool, #[arg(long)] star: Vec<String> },
}

pub fn kind(s: &str) -> Result<Kind> {
    let s = s.to_lowercase();
    let hit = Kind::ALL.into_iter().find(|k| k.key() == s || k.key().trim_end_matches('s') == s);
    hit.ok_or_else(|| anyhow!("unknown kind \"{s}\""))
}

pub fn parse_ids(s: &str) -> Result<Vec<u32>> {
    let mut v = vec![];
    for p in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (a, b) = p.split_once('-').unwrap_or((p, p));
        let (a, b): (u32, u32) = (a.trim().parse()?, b.trim().parse()?);
        if b < a || b - a > 10_000_000 {
            bail!("bad range {p}");
        }
        v.extend(a..=b);
    }
    Ok(v)
}

pub fn open(a: &Args) -> Result<Cache> {
    let live = Arc::new(LiveSource::new(data_dir().join("downloads")));
    if a.live {
        return Ok(Cache::new(live, None));
    }
    let dir = match &a.cache {
        Some(d) => d.clone(),
        None => find_caches().into_iter().next().ok_or_else(|| anyhow!("no RuneScape cache found, use --cache FOLDER or --live"))?,
    };
    let c = Cache::new(open_dir(&dir)?, Some(live));
    c.download.store(a.download, Relaxed);
    Ok(c)
}

/// Ends quietly when the program that reads our output has enough, as `head` does.
#[cfg(unix)]
fn end_with_the_reader() {
    unsafe extern "C" {
        fn signal(which: i32, what: usize) -> usize;
    }
    const SIGPIPE: i32 = 13;
    // SAFETY: 0 is the default action, so no code of ours runs in a signal handler.
    unsafe { signal(SIGPIPE, 0) };
}
#[cfg(not(unix))]
fn end_with_the_reader() {}

pub fn run(a: Args) -> Result<()> {
    end_with_the_reader();
    let c = open(&a)?;
    match a.command.unwrap() {
        Command::Shot { .. } => unreachable!(),
        Command::Info => {
            println!("{}", c.src.label());
            for i in c.src.indexes()? {
                let t = c.table(i)?;
                let have = c.src.present(i)?.map_or(t.files.len(), |p| p.len());
                println!("{i:3} {:24} {have:7} of {:7} files", crate::core::index_name(i), t.files.len());
            }
        }
        Command::List { kind: k, find, category } => {
            let rows = if k == "music" { Arc::new(c.tracks()?) } else { c.list(kind(&k)?)? };
            if category.as_deref() == Some("?") {
                for (group, names) in crate::cache::groups(&rows) {
                    names.iter().for_each(|(n, count)| println!("{group}\t{n}\t{count}"));
                }
                return Ok(());
            }
            let find = find.to_lowercase();
            let fits = |r: &&crate::cache::Row| category.as_ref().is_none_or(|c| r.tags.iter().any(|t| t.name.eq_ignore_ascii_case(c)));
            for r in rows.iter().filter(|r| r.find.contains(&find)).filter(fits) {
                println!("{}\t{}\t{}\t{}", r.id, r.name, r.internal, r.note);
            }
        }
        Command::Search { text, newest, inside, most } => {
            use rayon::prelude::*;
            let q = crate::search::Query::new(&text);
            let pages = crate::gui::Page::lists();
            let lists: Vec<_> = pages.par_iter().map(|p| p.rows(&c)).collect();
            for (p, rows) in pages.iter().zip(lists) {
                match rows {
                    Ok(rows) => {
                        let (best, all) = if newest {
                            q.newest(&rows, most)
                        } else {
                            let (best, _, all) = q.best(&rows, most);
                            (best, all)
                        };
                        for r in best.iter().map(|i| &rows[*i as usize]) {
                            let date = r.date.filter(|_| newest).map(|d| format!("\t{}", crate::core::day(d))).unwrap_or_default();
                            println!("{}\t{}\t{}\t{}\t{}{date}", p.key(), r.id, r.name, r.internal, r.note);
                        }
                        if all > best.len() {
                            eprintln!("{}: {} of {all} shown", p.key(), best.len());
                        }
                    }
                    Err(e) => eprintln!("{}: {e:#}", p.key()),
                }
            }
            for k in Kind::ALL.into_iter().filter(|_| inside) {
                let (list, all) = crate::search::inside(&c, k, &q, newest, most, &Default::default())?;
                list.iter().for_each(|x| println!("{}\t{}\t{}\t\t{}", k.key(), x.id, x.title, x.place));
                if all > list.len() {
                    eprintln!("inside {}: {} of {all} shown", k.key(), list.len());
                }
            }
        }
        Command::Show { kind: k, id } => {
            let k = kind(&k)?;
            println!("{}", serde_json::to_string_pretty(&c.readable(k, c.config(k, id)?))?);
        }
        Command::Where { kind: k, id } => {
            let k = kind(&k)?;
            if !crate::places::has(k) {
                return Err(anyhow!("only items, npcs, objects and quests have places"));
            }
            let w = crate::places::Places::new(&c)?;
            for p in w.of(&c, k, id)?.at {
                println!("{},{},{}\t{}", p.0, p.1, p.2, w.name(p));
            }
        }
        Command::Used { kind: k, id } => {
            let p = crate::gui::Page::parse(&k).ok_or_else(|| anyhow!("unknown kind {k:?}"))?;
            let u = crate::used::Used::new(&c)?;
            for x in u.of(p, id) {
                let l = x.page.rows(&c)?;
                let name = l.binary_search_by_key(&x.id, |r| r.id).map_or("", |i| l[i].title());
                println!("{}\t{}\t{name}\t{}", x.page.key(), x.id, u.field(x));
            }
        }
        Command::Map { out, at, tiles, floor, scale, wiki } => {
            let two = |v: Vec<u32>| <[u32; 2]>::try_from(v).map_err(|_| anyhow!("two numbers are needed, such as 3222,3240"));
            let (at, tiles) = (two(at)?, two(tiles)?);
            ensure!(at[0] < 8192 && at[1] < 16384, "{},{} is not on the map, which ends at 8191,16383", at[0], at[1]);
            ensure!(tiles.iter().all(|t| (1..=8192).contains(t)), "a picture shows between 1 and 8192 tiles each way");
            let from = [0, 1].map(|k| at[k].saturating_sub(tiles[k] / 2));
            let i = if wiki {
                crate::wikimap::WikiMap::new(data_dir().join("wiki map"))?.picture(from, tiles, floor, scale, &Progress::default())?
            } else {
                crate::map::Map::new(Arc::new(c))?.picture(from, tiles, floor, scale, &Progress::default())?
            };
            write_file(&out, &i.png()?)?;
        }
        Command::Wiki { kind: k, id } => {
            let p = crate::gui::Page::parse(&k).filter(|p| crate::wiki::has(*p)).ok_or_else(|| anyhow!("the wiki has no pages for \"{k}\""))?;
            println!("{}", crate::wiki::of(&c, p, id).ok_or_else(|| anyhow!("{k} {id} does not exist or has no name"))?);
        }
        Command::Export { what, ids, find, format, out } => {
            let f = format.as_deref();
            let sound = || {
                let f = f.unwrap_or("ogg");
                Sound::ALL.into_iter().find(|s| s.ext() == f).ok_or_else(|| anyhow!("unknown sound format {f}"))
            };
            if what == "all" {
                let p = Progress::default();
                let f = if f.is_some() { sound()? } else { Sound::Ogg };
                if ids.is_some() || find.is_some() {
                    bail!("--ids and --find do not work for all");
                }
                let steps = export::everything(false, f, [true; 7]);
                let path = std::thread::scope(|s| {
                    let t = s.spawn(|| export::run_all(&c, steps, &out, &p));
                    while !t.is_finished() {
                        eprint!("\r{}: {} of {}        ", p.step.lock().unwrap(), p.done.load(Relaxed), p.total.load(Relaxed));
                        std::thread::sleep(std::time::Duration::from_millis(200));
                    }
                    t.join().unwrap()
                });
                let e = p.errors.lock().unwrap();
                eprintln!("\n{} not in the cache, {} failed", p.missing.load(Relaxed), e.len());
                e.iter().take(20).for_each(|e| eprintln!("  {e}"));
                println!("{}", path?.display());
                return Ok(());
            }
            let w = match what.as_str() {
                "sprites" => What::Sprites,
                "textures" => What::Textures,
                "interfaces" => What::Interfaces,
                "models" => What::Models,
                "sounds" => What::Sounds(sound()?),
                "music" => What::Music(sound()?),
                r if r.starts_with("raw:") => What::Raw(r[4..].parse()?),
                k => match f.unwrap_or("json") {
                    "json" => What::Json(kind(k)?),
                    "csv" => What::Csv(kind(k)?),
                    f => bail!("unknown format {f}"),
                },
            };
            let mut ids = ids.map(|s| parse_ids(&s)).transpose()?;
            if let Some(find) = find.map(|f| f.to_lowercase()) {
                let rows = match w {
                    What::Json(k) | What::Csv(k) => c.list(k)?.to_vec(),
                    What::Music(_) => c.tracks()?,
                    What::Sounds(_) => c.index_rows(crate::core::idx::SOUNDS)?,
                    What::Models => c.index_rows(crate::core::idx::MODELS)?,
                    What::Sprites => c.index_rows(crate::core::idx::SPRITES)?,
                    What::Interfaces => crate::interface::rows(&c)?,
                    _ => bail!("--find does not work for {what}"),
                };
                let hit: Vec<u32> = rows.iter().filter(|r| r.find.contains(&find)).map(|r| r.id).collect();
                ids = Some(match ids {
                    Some(i) => i.into_iter().filter(|i| hit.contains(i)).collect(),
                    None => hit,
                });
            }
            let p = Progress::default();
            let path = std::thread::scope(|s| {
                let t = s.spawn(|| export::run(&c, w, ids, &out, &p));
                while !t.is_finished() {
                    eprint!("\r{} of {}  ", p.done.load(Relaxed), p.total.load(Relaxed));
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
                t.join().unwrap()
            })?;
            let e = p.errors.lock().unwrap();
            eprintln!("\r{} done, {} not in the cache, {} failed", p.done.load(Relaxed), p.missing.load(Relaxed), e.len());
            e.iter().take(20).for_each(|e| eprintln!("  {e}"));
            println!("{}", path.display());
            if !e.is_empty() {
                bail!("not everything could be exported");
            }
        }
        Command::Snapshot { folder } => {
            Snapshot::save(&*c.src, &folder, false)?;
            println!("{}", folder.display());
        }
        Command::Compare { old } => {
            let r = history::compare(&Cache::new(open_dir(&old)?, None), &c)?;
            for (i, a, ch, rm) in &r.indexes {
                println!("{:24} {a} new, {ch} changed, {rm} removed files", crate::core::index_name(*i));
            }
            for d in &r.diffs {
                println!("{:?}\t{}\t{}\t{}\t{}", d.change, d.page.key(), d.id, d.title, d.fields);
            }
            r.notes.iter().for_each(|n| println!("note: {n}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn ids() {
        assert_eq!(super::parse_ids("1-3, 9").unwrap(), [1, 2, 3, 9]);
        assert!(super::parse_ids("5-1").is_err() && super::parse_ids("x").is_err());
    }
}
