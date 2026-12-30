//! Reads the game's `js5-*.jcache` files without SQLite, for places where that cannot run. They
//! are plain SQLite files with the tables `cache` and `cache_index`, both with the columns
//! KEY (the row number), DATA, VERSION and CRC. Nothing is ever written.
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// A file that can be read anywhere, from any thread.
pub trait ReadAt: Send + Sync {
    fn size(&self) -> u64;
    /// Exactly this part, which lies inside of the file.
    fn read_at(&self, pos: u64, len: usize) -> Result<Vec<u8>>;
    /// Several parts, each a place and a length.
    fn read_many(&self, parts: &[(u64, usize)]) -> Result<Vec<Vec<u8>>> {
        parts.iter().map(|(p, n)| self.read_at(*p, *n)).collect()
    }
}

/// Reading so much more takes no longer than asking a second time (measured in a browser).
const GAP: u64 = 192 << 10;
/// The most that is read at once.
const RUN: u64 = 4 << 20;
/// Read at once, because asking for each page would take far longer than reading.
const BLOCK: u64 = 64 << 10;
/// No row of a real cache is nearly as large; more than this is damage.
const MOST: u64 = 256 << 20;
/// Blocks kept for each file.
const KEEP: usize = 48;

#[derive(Default)]
struct Blocks {
    have: HashMap<u64, (u64, Arc<Vec<u8>>)>,
    clock: u64,
}

pub struct Jcache {
    file: Box<dyn ReadAt>,
    page: u64,
    /// Bytes of a page that hold data.
    usable: usize,
    blocks: Mutex<Blocks>,
    cache: Option<u32>,
    index: Option<u32>,
    ids: Mutex<Option<BTreeSet<u32>>>,
}

/// Where a row begins, and how much of it there is.
struct Row {
    /// All of it: header and columns.
    size: usize,
    /// The part on the page of the tree.
    local: Vec<u8>,
    /// The first page of the rest.
    rest: u32,
}
enum Node {
    /// Pages below, each with the highest key in it; the last one has no limit.
    Inner(Vec<(i64, u32)>),
    Leaf(Vec<u8>),
}

fn be(d: &[u8], at: usize, n: usize) -> Result<u64> {
    let d = d.get(at..at + n).context("the file is damaged")?;
    Ok(d.iter().fold(0, |a, b| a << 8 | *b as u64))
}
/// SQLite's numbers of one to nine bytes.
fn varint(d: &[u8], at: &mut usize) -> Result<u64> {
    let mut v = 0;
    for i in 0..9 {
        let b = *d.get(*at).context("the file is damaged")?;
        *at += 1;
        if i == 8 {
            return Ok(v << 8 | b as u64);
        }
        v = v << 7 | (b & 127) as u64;
        if b < 128 {
            break;
        }
    }
    Ok(v)
}
/// Bytes of a column of this type.
fn width(kind: u64) -> u64 {
    match kind {
        0..=4 => kind,
        5 => 6,
        6 | 7 => 8,
        8..=11 => 0,
        k => (k - 12) / 2,
    }
}

impl Jcache {
    pub fn open(file: Box<dyn ReadAt>) -> Result<Self> {
        ensure!(file.size() >= 512, "the file is empty");
        let h = file.read_at(0, 100)?;
        ensure!(h.starts_with(b"SQLite format 3\0"), "not a file of the game's cache");
        let page = match be(&h, 16, 2)? {
            1 => 65536,
            p if p.is_power_of_two() && p >= 512 => p,
            _ => bail!("the file is damaged"),
        };
        let usable = page as usize - h[20] as usize;
        ensure!(usable >= 480, "the file is damaged");
        let mut s = Self { file, page, usable, blocks: Default::default(), cache: None, index: None, ids: Mutex::new(None) };
        // The list of tables: type, name, table, first page, text.
        for row in s.rows(1)? {
            let d = s.whole(&row)?;
            let c = columns(&d)?;
            let [kind, name, _, root, ..] = c[..] else { continue };
            if &d[kind.0..kind.0 + kind.1] != b"table" {
                continue;
            }
            let root = Some(be(&d, root.0, root.1)? as u32);
            match &d[name.0..name.0 + name.1] {
                b"cache" => s.cache = root,
                b"cache_index" => s.index = root,
                _ => {}
            }
        }
        Ok(s)
    }
    fn block(&self, n: u64) -> Result<Arc<Vec<u8>>> {
        let lock = || self.blocks.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut b = lock();
            b.clock += 1;
            let now = b.clock;
            if let Some(x) = b.have.get_mut(&n) {
                x.0 = now;
                return Ok(x.1.clone());
            }
        }
        // Not under the lock: others can go on with what is there.
        let at = n * BLOCK;
        ensure!(at < self.file.size(), "the file is shorter than it should be");
        let d = Arc::new(self.file.read_at(at, BLOCK.min(self.file.size() - at) as usize)?);
        let mut b = lock();
        if b.have.len() >= KEEP {
            if let Some(old) = b.have.iter().min_by_key(|x| x.1.0).map(|x| *x.0) {
                b.have.remove(&old);
            }
        }
        let now = b.clock;
        b.have.insert(n, (now, d.clone()));
        Ok(d)
    }
    fn page(&self, n: u32) -> Result<Vec<u8>> {
        ensure!(n > 0, "the file is damaged");
        let at = (n as u64 - 1) * self.page;
        let (b, from) = (self.block(at / BLOCK)?, (at % BLOCK) as usize);
        Ok(b.get(from..from + self.page as usize).context("the file is shorter than it should be")?.to_vec())
    }
    fn node(&self, n: u32) -> Result<Node> {
        let d = self.page(n)?;
        let h = if n == 1 { 100 } else { 0 };
        let count = be(&d, h + 3, 2)? as usize;
        match d[h] {
            13 => Ok(Node::Leaf(d)),
            5 => {
                let mut v = Vec::with_capacity(count + 1);
                for i in 0..count {
                    let mut at = be(&d, h + 12 + i * 2, 2)? as usize;
                    let below = be(&d, at, 4)? as u32;
                    at += 4;
                    v.push((varint(&d, &mut at)? as i64, below));
                }
                v.push((i64::MAX, be(&d, h + 8, 4)? as u32));
                Ok(Node::Inner(v))
            }
            _ => bail!("the file is damaged"),
        }
    }
    /// Key, size and place of each row of a leaf.
    fn cells(&self, n: u32, d: &[u8]) -> Result<Vec<(i64, usize, usize)>> {
        let h = if n == 1 { 100 } else { 0 };
        ensure!(d[h] == 13, "the file is damaged");
        (0..be(d, h + 3, 2)? as usize)
            .map(|i| {
                let mut at = be(d, h + 8 + i * 2, 2)? as usize;
                let size = varint(d, &mut at)?;
                ensure!(size <= MOST, "the file is damaged");
                let size = size as usize;
                Ok((varint(d, &mut at)? as i64, size, at))
            })
            .collect()
    }
    fn row(&self, d: &[u8], (_, size, at): (i64, usize, usize)) -> Result<Row> {
        let u = self.usable;
        let local = if size <= u - 35 {
            size
        } else {
            let least = (u - 12) * 32 / 255 - 23;
            let k = least + (size - least) % (u - 4);
            if k <= u - 35 { k } else { least }
        };
        let rest = if local < size { be(d, at + local, 4)? as u32 } else { 0 };
        Ok(Row { size, local: d.get(at..at + local).context("the file is damaged")?.to_vec(), rest })
    }
    /// All leaves below a page, in the order of the file so that the disk is read forwards.
    fn leaves(&self, root: u32) -> Result<Vec<u32>> {
        let mut level = vec![root];
        // Damage can make a page lead to itself.
        let mut seen = HashSet::new();
        for _ in 0..20 {
            level.sort_unstable();
            for n in &level {
                ensure!(seen.insert(*n), "the file is damaged");
            }
            // All leaves are equally deep, so one of them tells.
            let Some(first) = level.first() else { return Ok(level) };
            if matches!(self.node(*first)?, Node::Leaf(_)) {
                return Ok(level);
            }
            let mut below = vec![];
            for n in &level {
                let Node::Inner(v) = self.node(*n)? else { bail!("the file is damaged") };
                below.extend(v.into_iter().map(|x| x.1));
                // More pages than the file has.
                ensure!(below.len() as u64 <= self.file.size() / self.page, "the file is damaged");
            }
            level = below;
        }
        bail!("the file is damaged")
    }
    fn rows(&self, root: u32) -> Result<Vec<Row>> {
        let mut v = vec![];
        for n in self.leaves(root)? {
            let d = self.page(n)?;
            for c in self.cells(n, &d)? {
                v.push(self.row(&d, c)?);
            }
        }
        Ok(v)
    }
    fn whole(&self, r: &Row) -> Result<Vec<u8>> {
        ensure!(r.size as u64 <= self.file.size(), "the file is damaged");
        let mut out = Vec::with_capacity(r.size);
        out.extend(&r.local);
        let mut next = r.rest;
        while out.len() < r.size {
            ensure!(next > 0, "the file is damaged");
            let at = (next as u64 - 1) * self.page;
            let (b, from) = (self.block(at / BLOCK)?, (at % BLOCK) as usize);
            let d = b.get(from..from + self.usable).context("the file is shorter than it should be")?;
            next = be(d, 0, 4)? as u32;
            out.extend(&d[4..4 + (self.usable - 4).min(r.size - out.len())]);
        }
        Ok(out)
    }
    fn data(&self, r: &Row) -> Result<Vec<u8>> {
        let mut d = self.whole(r)?;
        let (from, len) = *columns(&d)?.get(1).context("the file is damaged")?;
        d.truncate(from + len);
        d.drain(..from);
        Ok(d)
    }
    fn find(&self, root: u32, key: i64) -> Result<Option<Row>> {
        let mut n = root;
        for _ in 0..20 {
            match self.node(n)? {
                Node::Inner(v) => n = v[v.partition_point(|x| x.0 < key)].1,
                Node::Leaf(d) => return self.cells(n, &d)?.into_iter().find(|c| c.0 == key).map(|c| self.row(&d, c)).transpose(),
            }
        }
        bail!("the file is damaged")
    }

    /// The packed list of files, which an index that was never filled does not have.
    pub fn table(&self) -> Result<Option<Vec<u8>>> {
        let Some(mut n) = self.index else { return Ok(None) };
        for _ in 0..20 {
            match self.node(n)? {
                Node::Inner(v) => n = v[0].1,
                Node::Leaf(d) => return self.cells(n, &d)?.first().map(|c| self.data(&self.row(&d, *c)?)).transpose(),
            }
        }
        bail!("the file is damaged")
    }
    pub fn file(&self, id: u32) -> Result<Option<Vec<u8>>> {
        let Some(root) = self.cache else { return Ok(None) };
        self.find(root, id as i64)?.map(|r| self.data(&r)).transpose()
    }
    pub fn ids(&self) -> Result<BTreeSet<u32>> {
        let mut known = self.ids.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = &*known {
            return Ok(v.clone());
        }
        // There can be a hundred thousand leaves all over the file, far too many to ask for each.
        let leaves = self.cache.map_or(Ok(vec![]), |r| self.leaves(r))?;
        let mut v = BTreeSet::new();
        let mut runs: Vec<(u64, u64, Vec<u32>)> = vec![];
        for n in leaves {
            ensure!(n > 0 && n as u64 * self.page <= self.file.size(), "the file is damaged");
            let (from, to) = ((n as u64 - 1) * self.page, n as u64 * self.page);
            match runs.last_mut() {
                Some(r) if from <= r.1 + GAP && to - r.0 <= RUN => {
                    r.1 = to;
                    r.2.push(n);
                }
                _ => runs.push((from, to, vec![n])),
            }
        }
        for some in runs.chunks(24) {
            let parts: Vec<(u64, usize)> = some.iter().map(|r| (r.0, (r.1 - r.0) as usize)).collect();
            for (r, d) in some.iter().zip(self.file.read_many(&parts)?) {
                for n in &r.2 {
                    let at = ((*n as u64 - 1) * self.page - r.0) as usize;
                    v.extend(self.cells(*n, &d[at..at + self.page as usize])?.into_iter().map(|c| c.0 as u32));
                }
            }
        }
        *known = Some(v.clone());
        Ok(v)
    }
}
/// Place and size of each column of a row.
fn columns(d: &[u8]) -> Result<Vec<(usize, usize)>> {
    let mut at = 0;
    let head = varint(d, &mut at)?;
    ensure!(head <= d.len() as u64, "the file is damaged");
    let (head, mut place) = (head as usize, head as usize);
    let mut v = vec![];
    // No table has more than five.
    while at < head && v.len() < 8 {
        let n = width(varint(d, &mut at)?);
        ensure!(n <= (d.len() - place) as u64, "the file is damaged");
        v.push((place, n as usize));
        place += n as usize;
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::path::Path;

    struct Disk(Mutex<std::fs::File>, u64);
    impl ReadAt for Disk {
        fn size(&self) -> u64 {
            self.1
        }
        fn read_at(&self, pos: u64, len: usize) -> Result<Vec<u8>> {
            use std::io::{Read, Seek, SeekFrom};
            let mut f = self.0.lock().unwrap();
            f.seek(SeekFrom::Start(pos))?;
            let mut d = vec![0; len];
            f.read_exact(&mut d)?;
            Ok(d)
        }
    }
    fn open(p: &Path) -> Jcache {
        let f = std::fs::File::open(p).unwrap();
        let n = f.metadata().unwrap().len();
        Jcache::open(Box::new(Disk(Mutex::new(f), n))).unwrap()
    }
    /// Every size around the limits where a row leaves its page.
    #[test]
    fn reads_what_sqlite_wrote() {
        let dir = std::env::temp_dir().join(format!("rsct-jcache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.jcache");
        let db = Connection::open(&p).unwrap();
        db.execute_batch("CREATE TABLE cache(KEY INTEGER PRIMARY KEY,DATA BLOB,VERSION INTEGER,CRC INTEGER);CREATE TABLE cache_index(KEY INTEGER PRIMARY KEY,DATA BLOB,VERSION INTEGER,CRC INTEGER)").unwrap();
        assert!(open(&p).table().unwrap().is_none() && open(&p).ids().unwrap().is_empty());
        let sizes: Vec<usize> = (0..40).chain(440..520).chain(4030..4110).chain(8130..8200).chain([70_000, 300_001]).collect();
        let blob = |i: usize, n: usize| (0..n).map(|k| (k * 31 + i * 7) as u8).collect::<Vec<u8>>();
        db.execute_batch("BEGIN").unwrap();
        for (i, n) in sizes.iter().enumerate() {
            db.execute("INSERT INTO cache VALUES(?1,?2,?3,?4)", (i as i64 * 3, blob(i, *n), 5, -7)).unwrap();
        }
        db.execute("INSERT INTO cache_index VALUES(1,?1,2,3)", [blob(9, 9000)]).unwrap();
        db.execute_batch("COMMIT").unwrap();
        let j = open(&p);
        for (i, n) in sizes.iter().enumerate() {
            assert!(j.file(i as u32 * 3).unwrap().unwrap() == blob(i, *n), "{n} bytes");
            assert!(j.file(i as u32 * 3 + 1).unwrap().is_none());
        }
        assert_eq!(j.table().unwrap().unwrap(), blob(9, 9000));
        assert!(j.ids().unwrap().into_iter().eq((0..sizes.len() as u32).map(|i| i * 3)));
        std::fs::remove_dir_all(&dir).unwrap();
    }
    /// Damage gives an error or wrong data, but never ends the program or takes forever.
    #[test]
    fn survives_damage() {
        struct Mem(Vec<u8>);
        impl ReadAt for Mem {
            fn size(&self) -> u64 {
                self.0.len() as u64
            }
            fn read_at(&self, pos: u64, len: usize) -> Result<Vec<u8>> {
                Ok(self.0[pos as usize..pos as usize + len].to_vec())
            }
        }
        let p = std::env::temp_dir().join(format!("rsct-damage-{}", std::process::id()));
        let db = Connection::open(&p).unwrap();
        db.execute_batch("PRAGMA page_size=512;CREATE TABLE cache(KEY INTEGER PRIMARY KEY,DATA BLOB,VERSION INTEGER,CRC INTEGER);CREATE TABLE cache_index(KEY INTEGER PRIMARY KEY,DATA BLOB,VERSION INTEGER,CRC INTEGER);BEGIN").unwrap();
        for i in 0..200i64 {
            db.execute("INSERT INTO cache VALUES(?1,?2,1,1)", (i, vec![i as u8; i as usize * 9])).unwrap();
        }
        db.execute("INSERT INTO cache_index VALUES(1,?1,1,1)", [vec![1u8; 2000]]).unwrap();
        db.execute_batch("COMMIT").unwrap();
        drop(db);
        let good = std::fs::read(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        let mut seed = 0x1234_5678_9abc_def1u64;
        let mut dice = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for round in 0..4000 {
            let mut d = good.clone();
            for _ in 0..=dice(12) {
                // Mostly heads of pages, where it hurts.
                let at = dice(d.len() / 512) * 512 + if round % 2 == 0 { dice(24) } else { dice(512) };
                d[at] = [0, 1, 2, 5, 13, 127, 128, 255][dice(8)];
            }
            if dice(5) == 0 {
                d.truncate(dice(d.len()));
            }
            let Ok(j) = Jcache::open(Box::new(Mem(d))) else { continue };
            let _ = (j.table(), j.ids());
            for id in [0, 7, 100, 199, 500] {
                let _ = j.file(id);
            }
        }
    }
    /// The same as SQLite for the real cache: all numbers, and a sample of the files.
    #[test]
    #[ignore = "needs RSCT_CACHE"]
    fn agrees_with_sqlite() {
        let dir = std::path::PathBuf::from(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE"));
        for i in 0..=254 {
            let p = dir.join(format!("js5-{i}.jcache"));
            if !p.is_file() {
                continue;
            }
            let (j, db) = (open(&p), Connection::open_with_flags(&p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap());
            let ids: BTreeSet<u32> = db.prepare("SELECT KEY FROM cache").unwrap().query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect();
            assert!(j.ids().unwrap() == ids, "numbers of {i}");
            assert_eq!(j.table().unwrap(), db.query_row("SELECT DATA FROM cache_index LIMIT 1", [], |r| r.get(0)).ok(), "list of {i}");
            for id in ids.iter().step_by(ids.len() / 60 + 1) {
                let d: Vec<u8> = db.query_row("SELECT DATA FROM cache WHERE KEY=?1", [id], |r| r.get(0)).unwrap();
                assert!(j.file(*id).unwrap().unwrap() == d, "{i}/{id}");
            }
        }
    }
}
