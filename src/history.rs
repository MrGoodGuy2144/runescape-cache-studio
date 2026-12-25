//! Snapshots of the game data and the differences between two caches.
use crate::cache::{Cache, Kind};
use crate::core::*;
use crate::source::{Source, write_file};
use anyhow::{Context, Result, anyhow};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// Small indexes that are stored completely; for all others only the file list is kept.
const FULL: [u8; 10] = [2, 16, 17, 18, 19, 21, 22, 26, 57, 67];

pub struct Snapshot {
    dir: PathBuf,
    nxt: bool,
}
impl Snapshot {
    pub fn is_one(dir: &Path) -> bool {
        dir.join("snapshot.json").is_file()
    }
    pub fn open(dir: &Path) -> Result<Self> {
        let d = std::fs::read(dir.join("snapshot.json")).context("not a snapshot folder")?;
        let v: serde_json::Value = serde_json::from_slice(&d)?;
        Ok(Self { dir: dir.into(), nxt: v["nxt_layout"].as_bool().ok_or_else(|| anyhow!("damaged snapshot"))? })
    }
    /// Saves the state of `src` to `dir`. The description file is written last, so an
    /// interrupted snapshot is never mistaken for a complete one.
    pub fn save(src: &dyn Source, dir: &Path, label: &str) -> Result<()> {
        for i in src.indexes()? {
            let raw = src.table(i)?;
            write_file(&dir.join("255").join(format!("{i}.bin")), &raw)?;
            if FULL.contains(&i) {
                for (id, info) in &RefTable::parse(&unpack(&raw)?)?.files {
                    if let Some(d) = src.file(i, *id, Some(info))? {
                        write_file(&dir.join(i.to_string()).join(format!("{id}.bin")), &d)?;
                    }
                }
            }
        }
        let info = serde_json::json!({"label": label, "nxt_layout": src.nxt_layout()});
        write_file(&dir.join("snapshot.json"), &serde_json::to_vec_pretty(&info)?)
    }
    fn ids(&self, index: u8) -> BTreeSet<u32> {
        let files = std::fs::read_dir(self.dir.join(index.to_string())).into_iter().flatten().flatten();
        files.filter_map(|f| f.file_name().to_str()?.strip_suffix(".bin")?.parse().ok()).collect()
    }
}
impl Source for Snapshot {
    fn label(&self) -> String {
        format!("Snapshot {}", self.dir.file_name().unwrap_or_default().to_string_lossy())
    }
    fn nxt_layout(&self) -> bool {
        self.nxt
    }
    fn indexes(&self) -> Result<Vec<u8>> {
        Ok(self.ids(255).into_iter().map(|i| i as u8).collect())
    }
    fn table(&self, index: u8) -> Result<Vec<u8>> {
        std::fs::read(self.dir.join("255").join(format!("{index}.bin"))).with_context(|| format!("index {index} is not in this snapshot"))
    }
    fn file(&self, index: u8, id: u32, _: Option<&FileInfo>) -> Result<Option<Vec<u8>>> {
        match std::fs::read(self.dir.join(index.to_string()).join(format!("{id}.bin"))) {
            Ok(d) => Ok(Some(d)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    fn present(&self, index: u8) -> Result<Option<BTreeSet<u32>>> {
        Ok(Some(self.ids(index)))
    }
}

/// All snapshots in our data folder, newest name first.
pub fn snapshots(root: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| Snapshot::is_one(p)).collect();
    v.sort();
    v.reverse();
    v
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Change {
    Added,
    Changed,
    Removed,
}
#[derive(Clone, Debug)]
pub struct Diff {
    pub kind: Kind,
    pub change: Change,
    pub id: u32,
    pub title: String,
    /// Names of the fields that differ.
    pub fields: String,
}
#[derive(Default, Debug)]
pub struct Report {
    /// index, added, changed, removed
    pub indexes: Vec<(u8, usize, usize, usize)>,
    pub diffs: Vec<Diff>,
    pub notes: Vec<String>,
}

/// What is new in `new` compared to `old`.
pub fn compare(old: &Cache, new: &Cache) -> Result<Report> {
    let mut rep = Report::default();
    let (a, b): (BTreeSet<u8>, BTreeSet<u8>) = (old.src.indexes()?.into_iter().collect(), new.src.indexes()?.into_iter().collect());
    let mut touched = BTreeSet::new();
    for i in a.intersection(&b) {
        let (x, y) = (old.table(*i)?, new.table(*i)?);
        let added = y.files.keys().filter(|k| !x.files.contains_key(k)).count();
        let removed = x.files.keys().filter(|k| !y.files.contains_key(k)).count();
        let differs = |k: &u32, f: &FileInfo| x.files.get(k).is_some_and(|g| (g.crc, g.version) != (f.crc, f.version));
        let changed = y.files.iter().filter(|(k, f)| differs(k, f)).count();
        if added + removed + changed > 0 {
            rep.indexes.push((*i, added, changed, removed));
            touched.insert(*i);
        }
    }
    for kind in Kind::ALL.into_iter().filter(|k| touched.contains(&k.index())) {
        let load = |c: &Cache| -> Result<HashMap<u32, Vec<u8>>> { Ok(c.all_raw(kind)?.into_iter().collect()) };
        let (x, y) = match (load(old), load(new)) {
            (Ok(x), Ok(y)) => (x, y),
            (Err(e), _) | (_, Err(e)) => {
                rep.notes.push(format!("{} could not be compared: {e:#}", kind.plural()));
                continue;
            }
        };
        let (lx, ly) = (old.list(kind)?, new.list(kind)?);
        let title = |l: &[crate::cache::Row], id: u32| l.binary_search_by_key(&id, |r| r.id).map_or(String::new(), |i| l[i].title().to_string());
        let mut found: BTreeMap<(Change, u32), (String, String)> = BTreeMap::new();
        for (id, d) in &y {
            match x.get(id) {
                None => drop(found.insert((Change::Added, *id), (title(&ly, *id), String::new()))),
                Some(o) if o != d => {
                    let dec = |d: &[u8]| kind.schema().decode(d).map(|m| new.readable(kind, m));
                    let mut f = vec![];
                    if let (Ok(p), Ok(q)) = (dec(o), dec(d)) {
                        let keys: BTreeSet<&String> = p.keys().chain(q.keys()).collect();
                        for k in keys.into_iter().filter(|k| p.get(*k) != q.get(*k)) {
                            match (k.as_str(), p.get(k).and_then(|v| v.as_object()), q.get(k).and_then(|v| v.as_object())) {
                                ("params", Some(p), Some(q)) => {
                                    let n: BTreeSet<&String> = p.keys().chain(q.keys()).filter(|k| p.get(*k) != q.get(*k)).collect();
                                    f.extend(n.into_iter().cloned());
                                }
                                _ => f.push(k.clone()),
                            }
                        }
                    }
                    if f.is_empty() {
                        continue; // same content in another order
                    }
                    found.insert((Change::Changed, *id), (title(&ly, *id), f.join(", ")));
                }
                _ => {}
            }
        }
        for id in x.keys().filter(|k| !y.contains_key(k)) {
            found.insert((Change::Removed, *id), (title(&lx, *id), String::new()));
        }
        rep.diffs.extend(found.into_iter().map(|((change, id), (title, fields))| Diff { kind, change, id, title, fields }));
    }
    Ok(rep)
}
