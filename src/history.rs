//! Snapshots of the game data and the differences between two caches.
use crate::cache::{Cache, Kind};
use crate::core::*;
use crate::gui::Page;
use crate::source::{Source, write_file};
use anyhow::{Context, Result, anyhow};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// Small indexes that are stored completely; for all others only the file list is kept.
const FULL: [u8; 10] = [2, 16, 17, 18, 19, 21, 22, 26, 57, 67];

pub struct Snapshot {
    dir: PathBuf,
    nxt: bool,
    /// Where it was taken from.
    pub from: String,
    /// Made by the program itself after an update.
    pub auto: bool,
}
impl Snapshot {
    pub fn is_one(dir: &Path) -> bool {
        dir.join("snapshot.json").is_file()
    }
    pub fn open(dir: &Path) -> Result<Self> {
        let d = std::fs::read(dir.join("snapshot.json")).context("not a snapshot folder")?;
        let v: serde_json::Value = serde_json::from_slice(&d)?;
        Ok(Self { dir: dir.into(), nxt: v["nxt_layout"].as_bool().ok_or_else(|| anyhow!("damaged snapshot"))?, from: v["label"].as_str().unwrap_or("").into(), auto: v["auto"] == true })
    }
    /// Saves the state of `src` to `dir`. The description file is written last, so an
    /// interrupted snapshot is never mistaken for a complete one.
    pub fn save(src: &dyn Source, dir: &Path, auto: bool) -> Result<()> {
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
        let info = serde_json::json!({"label": src.label(), "nxt_layout": src.nxt_layout(), "auto": auto});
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

/// A folder that does not exist yet: two snapshots can be made in the same second.
fn free(root: &Path, name: &str) -> PathBuf {
    (1..).map(|n| root.join(if n == 1 { name.to_string() } else { format!("{name} ({n})") })).find(|p| !p.exists()).unwrap()
}
/// Snapshots the program made itself that are kept.
const KEEP: usize = 3;
/// Saves a snapshot when the game was updated since the last one. Gives the newest snapshot of
/// an older state, to compare with. Nothing happens while the game is still downloading an update.
pub fn remember(src: &dyn Source, root: &Path) -> Result<Option<PathBuf>> {
    let state = |s: &dyn Source| FULL.iter().map(|i| s.table(*i).ok()).collect::<Vec<_>>();
    let now = state(src);
    let mine: Vec<(PathBuf, Snapshot)> = snapshots(root).into_iter().filter_map(|p| Snapshot::open(&p).ok().map(|s| (p, s))).filter(|x| x.1.from == src.label()).collect();
    let (same, older): (Vec<_>, Vec<_>) = mine.into_iter().partition(|x| state(&x.1) == now);
    let before = older.first().map(|x| x.0.clone());
    if !same.is_empty() {
        return Ok(before);
    }
    for (i, t) in FULL.iter().zip(&now) {
        if let Some(t) = t {
            if !src.complete(*i, &RefTable::parse(&unpack(t)?)?)? {
                return Ok(before);
            }
        }
    }
    // Under another name until it is complete.
    let part = root.join(format!("unfinished-{}", std::process::id()));
    let done = Snapshot::save(src, &part, true).and_then(|_| Ok(std::fs::rename(&part, free(root, &stamp()))?));
    if done.is_err() {
        let _ = std::fs::remove_dir_all(&part);
    }
    done?;
    // Only its own ones are ever deleted, never those the user saved.
    for (p, _) in older.iter().filter(|x| x.1.auto).skip(KEEP - 1) {
        std::fs::remove_dir_all(p).ok();
    }
    Ok(before)
}
/// The time now as a name for a folder that sorts by time.
pub fn stamp() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let ([y, m, d], s) = (civil(t as u32), t % 86400);
    format!("{y:04}-{m:02}-{d:02} {:02}.{:02}.{:02}", s / 3600, s / 60 % 60, s % 60)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Change {
    Added,
    Changed,
    Removed,
}
#[derive(Clone, Debug)]
pub struct Diff {
    pub page: Page,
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
        rep.diffs.extend(found.into_iter().map(|((change, id), (title, fields))| Diff { page: Page::Data(kind), change, id, title, fields }));
    }
    for page in [Page::Music, Page::Sounds, Page::Models, Page::Sprites, Page::Textures, Page::Interfaces].into_iter().filter(|p| touched.contains(&p.index())) {
        let (x, y) = (old.table(page.index())?, new.table(page.index())?);
        let names = |c: &Cache| page.rows(c).map(|r| r.iter().map(|r| (r.id, if r.title() == "(no name)" { String::new() } else { r.title().to_string() })).collect::<HashMap<_, _>>());
        let (nx, ny) = (names(old).unwrap_or_default(), names(new).unwrap_or_default());
        let ids: BTreeSet<u32> = x.files.keys().chain(y.files.keys()).copied().collect();
        let mut found = vec![];
        for id in ids {
            let change = match (x.files.get(&id), y.files.get(&id)) {
                (None, _) => Change::Added,
                (_, None) => Change::Removed,
                (Some(a), Some(b)) if (a.crc, a.version) != (b.crc, b.version) => Change::Changed,
                _ => continue,
            };
            // Music is stored in many pieces; only the ones that are a track count.
            let Some(title) = ny.get(&id).or_else(|| nx.get(&id)) else { continue };
            found.push(Diff { page, change, id, title: title.clone(), fields: String::new() });
        }
        found.sort_by_key(|d| (d.change, d.id));
        rep.diffs.extend(found);
    }
    Ok(rep)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Arc;

    /// The cache as it could have been before an update: the last files of some lists are missing.
    pub struct Older(pub Arc<dyn Source>);
    impl Source for Older {
        fn label(&self) -> String {
            self.0.label()
        }
        fn nxt_layout(&self) -> bool {
            self.0.nxt_layout()
        }
        fn indexes(&self) -> Result<Vec<u8>> {
            self.0.indexes()
        }
        fn table(&self, index: u8) -> Result<Vec<u8>> {
            let raw = self.0.table(index)?;
            if ![idx::ITEMS, idx::MODELS, idx::SPRITES].contains(&index) {
                return Ok(raw);
            }
            let mut t = RefTable::parse(&unpack(&raw)?)?;
            t.files.pop_last();
            let var = |v: u32| if v < 0x8000 { (v as u16).to_be_bytes().to_vec() } else { (v | 1 << 31).to_be_bytes().to_vec() };
            let mut d = vec![7];
            d.extend(t.version.to_be_bytes());
            d.push(0);
            d.extend(var(t.files.len() as u32));
            let deltas = |v: &mut dyn Iterator<Item = u32>| v.scan(0, |a, x| Some(var(x - std::mem::replace(a, x)))).flatten().collect::<Vec<u8>>();
            d.extend(deltas(&mut t.files.keys().copied()));
            t.files.values().for_each(|f| d.extend(f.crc.to_be_bytes()));
            t.files.values().for_each(|f| d.extend(f.version.to_be_bytes()));
            t.files.values().for_each(|f| d.extend(var(f.entries.len() as u32)));
            t.files.values().for_each(|f| d.extend(deltas(&mut f.entries.iter().copied())));
            let mut out = vec![0];
            out.extend((d.len() as u32).to_be_bytes());
            out.extend(d);
            Ok(out)
        }
        fn file(&self, index: u8, id: u32, info: Option<&FileInfo>) -> Result<Option<Vec<u8>>> {
            self.0.file(index, id, info)
        }
        fn present(&self, index: u8) -> Result<Option<BTreeSet<u32>>> {
            self.0.present(index)
        }
        fn complete(&self, index: u8, t: &RefTable) -> Result<bool> {
            self.0.complete(index, t)
        }
    }
    /// The same while the game is still downloading.
    struct Halfway(Older);
    impl Source for Halfway {
        fn label(&self) -> String {
            self.0.label()
        }
        fn nxt_layout(&self) -> bool {
            true
        }
        fn indexes(&self) -> Result<Vec<u8>> {
            self.0.indexes()
        }
        fn table(&self, index: u8) -> Result<Vec<u8>> {
            self.0.table(index)
        }
        fn file(&self, index: u8, id: u32, info: Option<&FileInfo>) -> Result<Option<Vec<u8>>> {
            self.0.file(index, id, info)
        }
        fn present(&self, _: u8) -> Result<Option<BTreeSet<u32>>> {
            Ok(Some(BTreeSet::new()))
        }
    }

    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn remembers_updates() {
        let now = crate::source::open_dir(Path::new(&std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE"))).unwrap();
        let root = std::env::temp_dir().join(format!("rsct-remember-{}", std::process::id()));
        assert_eq!(remember(&Halfway(Older(now.clone())), &root).unwrap(), None);
        assert!(snapshots(&root).is_empty(), "nothing is saved in the middle of an update");
        let old = Older(now.clone());
        assert_eq!(remember(&old, &root).unwrap(), None);
        let first = snapshots(&root);
        assert!(first.len() == 1 && Snapshot::open(&first[0]).unwrap().auto);
        assert_eq!((remember(&old, &root).unwrap(), snapshots(&root).len()), (None, 1), "nothing new");
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert_eq!(remember(&*now, &root).unwrap(), Some(first[0].clone()));
        assert_eq!(remember(&*now, &root).unwrap(), Some(first[0].clone()));
        assert_eq!(snapshots(&root).len(), 2);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2, "no unfinished ones");
        let r = compare(&Cache::new(crate::source::open_dir(&first[0]).unwrap(), None), &Cache::new(now, None)).unwrap();
        for p in [Page::Data(Kind::Item), Page::Models, Page::Sprites] {
            let v: Vec<_> = r.diffs.iter().filter(|d| d.page == p).collect();
            assert!(!v.is_empty() && v.iter().all(|d| d.change == Change::Added && !d.title.is_empty()), "{p:?} {}", v.len());
        }
        assert!(r.diffs.iter().all(|d| [Page::Data(Kind::Item), Page::Models, Page::Sprites].contains(&d.page)));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
