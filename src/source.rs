//! Places a cache can come from: the NXT client folder, the old Java client folder and
//! Jagex's own content server. Game folders are only ever opened for reading.
use crate::core::*;
use anyhow::{Context, Result, anyhow, bail, ensure};
use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Seek, SeekFrom, Write};
#[cfg(not(target_arch = "wasm32"))]
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

pub trait Source: Send + Sync {
    fn label(&self) -> String;
    /// True when archives use the header-first layout of the SQLite cache.
    fn nxt_layout(&self) -> bool;
    fn indexes(&self) -> Result<Vec<u8>>;
    /// Packed reference table of an index.
    fn table(&self, index: u8) -> Result<Vec<u8>>;
    /// Packed file, or None if this source does not have it.
    fn file(&self, index: u8, id: u32, info: Option<&FileInfo>) -> Result<Option<Vec<u8>>>;
    /// Ids that are really present, or None when everything listed can be fetched.
    fn present(&self, index: u8) -> Result<Option<BTreeSet<u32>>>;
    /// True when every file of the index is here in the version its list asks for.
    fn complete(&self, index: u8, t: &RefTable) -> Result<bool> {
        Ok(self.present(index)?.is_none_or(|p| t.files.keys().all(|k| p.contains(k))))
    }
}

// ---------------------------------------------------------------- NXT client
#[cfg(not(target_arch = "wasm32"))]
pub use nxt::NxtSource;
#[cfg(not(target_arch = "wasm32"))]
mod nxt {
use super::*;
use rusqlite::{Connection, OpenFlags, OptionalExtension};

pub struct NxtSource {
    dir: PathBuf,
    dbs: HashMap<u8, Mutex<Connection>>,
}

impl NxtSource {
    pub fn open(dir: &Path) -> Result<Self> {
        let mut dbs = HashMap::new();
        for i in 0..=254u8 {
            let path = dir.join(format!("js5-{i}.jcache"));
            if path.is_file() {
                let db = Connection::open_with_flags(
                    &path,
                    OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                )
                .with_context(|| format!("cannot open {}", path.display()))?;
                // The game may be running and writing at the same time.
                db.busy_timeout(Duration::from_secs(5))?;
                dbs.insert(i, Mutex::new(db));
            }
        }
        ensure!(!dbs.is_empty(), "no js5-*.jcache files in {}", dir.display());
        Ok(Self { dir: dir.into(), dbs })
    }
    fn db(&self, index: u8) -> Result<std::sync::MutexGuard<'_, Connection>> {
        let m = self.dbs.get(&index).ok_or_else(|| anyhow!("index {index} is not in this cache"))?;
        Ok(m.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

impl Source for NxtSource {
    fn label(&self) -> String {
        self.dir.display().to_string()
    }
    fn nxt_layout(&self) -> bool {
        true
    }
    fn indexes(&self) -> Result<Vec<u8>> {
        // The game makes some files long before it puts anything into them.
        let empty = |i: u8| match self.db(i).map(|d| d.query_row("SELECT 1 FROM cache_index LIMIT 1", [], |_| Ok(()))) {
            Ok(Err(rusqlite::Error::QueryReturnedNoRows)) => true,
            Ok(Err(e)) => e.to_string().contains("no such table"),
            _ => false,
        };
        let mut v: Vec<u8> = self.dbs.keys().copied().filter(|i| !empty(*i)).collect();
        v.sort();
        Ok(v)
    }
    fn table(&self, index: u8) -> Result<Vec<u8>> {
        self.db(index)?
            .query_row("SELECT DATA FROM cache_index LIMIT 1", [], |r| r.get(0))
            .with_context(|| format!("index {index} has no file list"))
    }
    fn file(&self, index: u8, id: u32, _: Option<&FileInfo>) -> Result<Option<Vec<u8>>> {
        if !self.dbs.contains_key(&index) {
            return Ok(None);
        }
        let db = self.db(index)?;
        Ok(db.prepare_cached("SELECT DATA FROM cache WHERE KEY=?1")?.query_row([id], |r| r.get(0)).optional()?)
    }
    fn present(&self, index: u8) -> Result<Option<BTreeSet<u32>>> {
        let db = self.db(index)?;
        let mut q = db.prepare_cached("SELECT KEY FROM cache")?;
        let ids = q.query_map([], |r| r.get::<_, i64>(0))?;
        Ok(Some(ids.map(|x| x.map(|v| v as u32)).collect::<Result<_, _>>()?))
    }
    fn complete(&self, index: u8, t: &RefTable) -> Result<bool> {
        // While the game updates, files of the version before are still there.
        let db = self.db(index)?;
        let mut q = db.prepare_cached("SELECT KEY, VERSION FROM cache")?;
        let have = q.query_map([], |r| Ok((r.get::<_, i64>(0)? as u32, r.get::<_, i64>(1)? as u32)))?.collect::<Result<HashMap<_, _>, _>>()?;
        Ok(t.files.iter().all(|(k, f)| have.get(k) == Some(&f.version)))
    }
}
}

// --------------------------------------------------------------- Java client

/// `main_file_cache.dat2` with `.idx0` to `.idx255`, as used by the Java client and Old School.
pub struct JavaSource {
    dir: PathBuf,
    data: Mutex<std::fs::File>,
}

impl JavaSource {
    pub fn open(dir: &Path) -> Result<Self> {
        let path = dir.join("main_file_cache.dat2");
        let data = std::fs::File::open(&path).with_context(|| format!("cannot open {}", path.display()))?;
        Ok(Self { dir: dir.into(), data: Mutex::new(data) })
    }
    fn read(&self, index: u8, id: u32) -> Result<Option<Vec<u8>>> {
        let path = self.dir.join(format!("main_file_cache.idx{index}"));
        let Ok(mut f) = std::fs::File::open(&path) else { return Ok(None) };
        if f.metadata()?.len() < (id as u64 + 1) * 6 {
            return Ok(None);
        }
        f.seek(SeekFrom::Start(id as u64 * 6))?;
        let mut e = [0u8; 6];
        f.read_exact(&mut e)?;
        let mut r = Reader::new(&e);
        let (size, mut sector) = (r.u24()? as usize, r.u24()?);
        if size == 0 || sector == 0 {
            return Ok(None);
        }
        let mut dat = self.data.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::with_capacity(size);
        let mut chunk = 0u16;
        while out.len() < size {
            ensure!(sector != 0, "file {index}/{id} ends too early");
            let mut buf = Vec::with_capacity(520);
            dat.seek(SeekFrom::Start(sector as u64 * 520))?;
            Read::by_ref(&mut *dat).take(520).read_to_end(&mut buf)?;
            let mut r = Reader::new(&buf);
            let got = if id > 0xffff { r.u32()? } else { r.u16()? as u32 };
            let (n, next, owner) = (r.u16()?, r.u24()?, r.u8()?);
            ensure!(got == id && n == chunk && owner == index, "file {index}/{id} is damaged");
            let want = (size - out.len()).min(520 - r.pos);
            out.extend_from_slice(r.take(want)?);
            sector = next;
            chunk = chunk.wrapping_add(1);
        }
        Ok(Some(out))
    }
}

impl Source for JavaSource {
    fn label(&self) -> String {
        self.dir.display().to_string()
    }
    fn nxt_layout(&self) -> bool {
        false
    }
    fn indexes(&self) -> Result<Vec<u8>> {
        let ids = (0..255u8).filter(|i| self.dir.join(format!("main_file_cache.idx{i}")).is_file());
        Ok(ids.filter(|i| matches!(self.read(255, *i as u32), Ok(Some(_)))).collect())
    }
    fn table(&self, index: u8) -> Result<Vec<u8>> {
        self.read(255, index as u32)?.ok_or_else(|| anyhow!("index {index} has no file list"))
    }
    fn file(&self, index: u8, id: u32, _: Option<&FileInfo>) -> Result<Option<Vec<u8>>> {
        self.read(index, id)
    }
    fn present(&self, index: u8) -> Result<Option<BTreeSet<u32>>> {
        let d = std::fs::read(self.dir.join(format!("main_file_cache.idx{index}")))?;
        let has = |c: &[u8]| c[..3] != [0; 3] && c[3..] != [0; 3];
        Ok(Some(d.as_chunks::<6>().0.iter().enumerate().filter(|(_, c)| has(&c[..])).map(|(i, _)| i as u32).collect()))
    }
}

// ------------------------------------------------------------ content server

const HOST: &str = "content.runescape.com:43594";
const CONFIG_URL: &str = "http://world21.runescape.com/jav_config.ws?binaryType=2";
const BLOCK: usize = 102_400;

/// Downloads from Jagex. Everything fetched is kept in our own folder, never in the game's.
pub struct LiveSource {
    store: PathBuf,
    conn: Mutex<Option<Conn>>,
    master: Mutex<Option<Arc<Vec<(u32, u32, u32)>>>>,
}

#[cfg(not(target_arch = "wasm32"))]
/// The first address that answers, without waiting minutes for one that does not.
fn connect(host: &str) -> std::io::Result<TcpStream> {
    let mut last = std::io::Error::other("it has no address");
    for a in host.to_socket_addrs()? {
        match TcpStream::connect_timeout(&a, Duration::from_secs(10)) {
            Ok(s) => return Ok(s),
            Err(e) => last = e,
        }
    }
    Err(last)
}

#[cfg(not(target_arch = "wasm32"))]
struct Conn {
    s: TcpStream,
    version: u16,
}

#[cfg(not(target_arch = "wasm32"))]
impl Conn {
    fn open() -> Result<Self> {
        let body = ureq::get(CONFIG_URL)
            .config()
            .timeout_global(Some(Duration::from_secs(20)))
            .build()
            .call()
            .context("cannot reach runescape.com")?
            .body_mut()
            .read_to_string()?;
        let mut version = None;
        let mut key = None;
        for line in body.lines() {
            if let Some(v) = line.strip_prefix("server_version=") {
                version = v.trim().parse::<u32>().ok();
            } else if let Some((_, v)) = line.strip_prefix("param=").and_then(|p| p.split_once('=')) {
                if v.len() == 32 {
                    key = Some(v.to_string());
                }
            }
        }
        let mut major = version.ok_or_else(|| anyhow!("the server did not tell its version"))?;
        let key = key.ok_or_else(|| anyhow!("the server did not give a download key"))?;
        for _ in 0..5 {
            let mut s = connect(HOST).context("cannot reach the content server")?;
            s.set_read_timeout(Some(Duration::from_secs(20)))?;
            s.set_write_timeout(Some(Duration::from_secs(20)))?;
            s.set_nodelay(true)?;
            let mut hello = vec![15u8, 9 + key.len() as u8 + 1];
            hello.extend(major.to_be_bytes());
            hello.extend(1u32.to_be_bytes());
            hello.extend(key.as_bytes());
            hello.extend([0, 0]); // end of text, English
            s.write_all(&hello)?;
            let mut answer = [0u8];
            s.read_exact(&mut answer)?;
            match answer[0] {
                0 => {
                    for op in [6u8, 3] {
                        let v = (major as u16).to_be_bytes();
                        s.write_all(&[op, 0, 0, 5, 0, 0, v[0], v[1], 0, 0])?;
                    }
                    return Ok(Self { s, version: major as u16 });
                }
                6 => major += 1,
                code => bail!("the content server refused the connection (code {code})"),
            }
        }
        bail!("the content server keeps saying this version is outdated")
    }

    fn get(&mut self, index: u8, id: u32) -> Result<Vec<u8>> {
        let mut req = vec![if index == 255 && id == 255 { 0x21 } else { 1 }, index];
        req.extend(id.to_be_bytes());
        req.extend(self.version.to_be_bytes());
        req.extend([0, 0]);
        self.s.write_all(&req)?;
        let mut out: Vec<u8> = Vec::new();
        let mut total = usize::MAX;
        while out.len() < total {
            let mut h = [0u8; 5];
            self.s.read_exact(&mut h)?;
            let got = u32::from_be_bytes(h[1..].try_into().unwrap()) & 0x7fff_ffff;
            ensure!(h[0] == index && got == id, "the server sent {}/{got} instead of {index}/{id}", h[0]);
            let mut room = BLOCK - 5;
            if total == usize::MAX {
                let mut c = [0u8; 5];
                self.s.read_exact(&mut c)?;
                room -= 5;
                out.extend(c);
                total = container_len(&c).unwrap();
                ensure!(total < 1 << 29, "the server announced a file of {total} bytes");
            }
            let n = room.min(total - out.len());
            let at = out.len();
            out.resize(at + n, 0);
            self.s.read_exact(&mut out[at..])?;
        }
        Ok(out)
    }
}

/// Browsers cannot talk to that server.
#[cfg(target_arch = "wasm32")]
struct Conn;
#[cfg(target_arch = "wasm32")]
impl Conn {
    fn open() -> Result<Self> {
        bail!("this file is not in the cache, and the website cannot download from Jagex")
    }
    fn get(&mut self, _: u8, _: u32) -> Result<Vec<u8>> {
        Self::open().map(|_| vec![])
    }
}

impl LiveSource {
    pub fn new(store: PathBuf) -> Self {
        Self { store, conn: Mutex::new(None), master: Mutex::new(None) }
    }
    fn fetch(&self, index: u8, id: u32) -> Result<Vec<u8>> {
        let mut c = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        // The server closes idle connections, so one retry on a fresh one is normal.
        let had = c.is_some();
        for attempt in 0..2 {
            if c.is_none() {
                *c = Some(Conn::open()?);
            }
            match c.as_mut().unwrap().get(index, id) {
                Ok(d) => return Ok(d),
                Err(e) => {
                    *c = None;
                    if attempt == 1 || !had {
                        return Err(e.context(format!("download of {index}/{id} failed")));
                    }
                }
            }
        }
        unreachable!()
    }
    #[cfg(target_arch = "wasm32")]
    fn fetch_http(&self, index: u8, id: u32, _: u32, _: u32) -> Result<Vec<u8>> {
        self.fetch(index, id)
    }
    #[cfg(not(target_arch = "wasm32"))]
    /// Music is only served over HTTP.
    fn fetch_http(&self, index: u8, id: u32, crc: u32, version: u32) -> Result<Vec<u8>> {
        let build = {
            let mut c = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            if c.is_none() {
                *c = Some(Conn::open()?);
            }
            c.as_ref().unwrap().version
        };
        let url = format!("http://content.runescape.com/ms?m=0&a={index}&k={build}&g={id}&c={}&v={version}", crc as i32);
        let get = || -> Result<Vec<u8>> {
            let mut r = ureq::get(&url).config().timeout_global(Some(Duration::from_secs(60))).build().call()?;
            Ok(r.body_mut().with_config().limit(256 << 20).read_to_vec()?)
        };
        get().or_else(|_| get()).with_context(|| format!("download of {index}/{id} failed"))
    }
    /// (crc, version, file count) per index.
    fn master(&self) -> Result<Arc<Vec<(u32, u32, u32)>>> {
        let mut m = self.master.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(x) = &*m {
            return Ok(x.clone());
        }
        let d = unpack(&self.fetch(255, 255)?)?;
        let mut r = Reader::new(&d);
        let n = r.u8()?;
        let mut v = Vec::new();
        for _ in 0..n {
            v.push((r.u32()?, r.u32()?, r.u32()?));
            r.take(4 + 64)?;
        }
        let v = Arc::new(v);
        *m = Some(v.clone());
        Ok(v)
    }
    fn cached(&self, index: u8, id: u32, crc: u32, version: Option<u32>) -> Result<Vec<u8>> {
        let path = self.store.join(index.to_string()).join(format!("{id}-{crc:08x}.bin"));
        if let Ok(d) = std::fs::read(&path) {
            if crc32fast::hash(&d) == crc {
                return Ok(d);
            }
        }
        let d = match version {
            Some(v) if index == idx::MUSIC => self.fetch_http(index, id, crc, v)?,
            _ => self.fetch(index, id)?,
        };
        let got = crc32fast::hash(&d);
        if got != crc {
            // Most often the game was updated since the list of all files was read.
            *self.master.lock().unwrap_or_else(|e| e.into_inner()) = None;
            bail!("Jagex has another version of {index}/{id} now (checksum {got:08x}, expected {crc:08x}). The game was probably updated: start it once if you use its folder, then open this program again");
        }
        write_file(&path, &d)?;
        Ok(d)
    }
}

/// Writes through a temporary file, so an interrupted write never leaves half a file.
pub fn write_file(path: &Path, data: &[u8]) -> Result<()> {
    write(path, data, false)
}
/// The same for what cannot be made again: on the disk before it takes the place of the old file,
/// so that not even a power cut leaves an empty one.
pub fn write_safely(path: &Path, data: &[u8]) -> Result<()> {
    write(path, data, true)
}
fn write(path: &Path, data: &[u8], sync: bool) -> Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).with_context(|| format!("cannot create {}", p.display()))?;
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{:?}.part", std::thread::current().id()).replace(['(', ')'], ""));
    let tmp = path.with_file_name(name);
    let put = || {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        if sync { f.sync_all() } else { Ok(()) }
    };
    let done = put().and_then(|_| std::fs::rename(&tmp, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done.with_context(|| format!("cannot write {}", path.display()))
}

impl Source for LiveSource {
    fn label(&self) -> String {
        "Live from Jagex".into()
    }
    fn nxt_layout(&self) -> bool {
        false
    }
    fn indexes(&self) -> Result<Vec<u8>> {
        Ok(self.master()?.iter().enumerate().filter(|(_, x)| x.2 > 0).map(|(i, _)| i as u8).collect())
    }
    fn table(&self, index: u8) -> Result<Vec<u8>> {
        let get = |m: &[(u32, u32, u32)]| {
            let x = m.get(index as usize).filter(|x| x.2 > 0).ok_or_else(|| anyhow!("index {index} does not exist"))?;
            self.cached(255, index as u32, x.0, None)
        };
        let known = self.master()?;
        let e = match get(&known) {
            Ok(d) => return Ok(d),
            Err(e) => e,
        };
        // The list of all of them is forgotten when the game was updated since it was read.
        if self.master.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            return Err(e);
        }
        get(&self.master()?)
    }
    fn file(&self, index: u8, id: u32, info: Option<&FileInfo>) -> Result<Option<Vec<u8>>> {
        match info {
            Some(i) => self.cached(index, id, i.crc, Some(i.version)).map(Some),
            None => Ok(None),
        }
    }
    fn present(&self, _: u8) -> Result<Option<BTreeSet<u32>>> {
        Ok(None)
    }
}

// ------------------------------------------------------------------- finding

/// Opens a folder, whichever of the two client formats it holds.
pub fn open_dir(dir: &Path) -> Result<Arc<dyn Source>> {
    #[cfg(target_arch = "wasm32")]
    return crate::sys::web::WebSource::open().map(|s| Arc::new(s) as _).with_context(|| dir.display().to_string());
    #[cfg(not(target_arch = "wasm32"))]
    {
        if dir.join("main_file_cache.dat2").is_file() {
            Ok(Arc::new(JavaSource::open(dir)?))
        } else if crate::history::Snapshot::is_one(dir) {
            Ok(Arc::new(crate::history::Snapshot::open(dir)?))
        } else {
            Ok(Arc::new(NxtSource::open(dir)?))
        }
    }
}

pub fn is_cache_dir(d: &Path) -> bool {
    d.join("js5-2.jcache").is_file() || d.join("main_file_cache.dat2").is_file()
}

/// All cache folders found in the usual places on Linux, Windows and macOS.
pub fn find_caches() -> Vec<PathBuf> {
    #[cfg(target_arch = "wasm32")]
    return crate::sys::web::folder().into_iter().map(PathBuf::from).collect();
    #[cfg(not(target_arch = "wasm32"))]
    find_on_disk()
}
#[cfg(not(target_arch = "wasm32"))]
fn find_on_disk() -> Vec<PathBuf> {
    let mut c: Vec<PathBuf> = Vec::new();
    if let Some(d) = std::env::var_os("ProgramData") {
        c.push(PathBuf::from(d).join("Jagex/RuneScape"));
    }
    if let Some(h) = dirs::home_dir() {
        for p in [
            "Jagex/RuneScape",
            ".local/share/bolt-launcher/Jagex/RuneScape",
            ".var/app/com.adamcake.Bolt/data/bolt-launcher/Jagex/RuneScape",
            ".var/app/com.jagex.RuneScape/data/user_home/Jagex/RuneScape",
            "snap/runescape/common/Jagex/RuneScape",
            "Library/Application Support/Jagex/RuneScape",
            ".wine/drive_c/ProgramData/Jagex/RuneScape",
            "jagexcache/runescape/LIVE",
            "jagexcache/oldschool/LIVE",
        ] {
            c.push(h.join(p));
        }
        for b in [".var/app/com.usebottles.bottles/data/bottles/bottles", ".local/share/bottles/bottles"] {
            for e in std::fs::read_dir(h.join(b)).into_iter().flatten().flatten() {
                c.push(e.path().join("drive_c/ProgramData/Jagex/RuneScape"));
            }
        }
    }
    c.retain(|d| is_cache_dir(d));
    let mut seen = BTreeSet::new();
    c.retain(|d| seen.insert(d.canonicalize().unwrap_or_else(|_| d.clone())));
    // The most recently updated one first.
    let age = |d: &PathBuf| ["js5-2.jcache", "main_file_cache.dat2"].iter().find_map(|f| std::fs::metadata(d.join(f)).ok()?.modified().ok());
    c.sort_by_key(|d| std::cmp::Reverse(age(d)));
    c
}

/// Our own data folder (downloads and settings).
pub fn data_dir() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(|| if crate::sys::WEB { PathBuf::new() } else { std::env::temp_dir() }).join("runescape-cache-studio")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn an_empty_index_spoils_nothing() {
        let dir = std::env::temp_dir().join(format!("rsct-empty-{}", crate::sys::pid()));
        std::fs::create_dir_all(&dir).unwrap();
        for (i, tables, row) in [(2, true, true), (3, true, false), (4, false, false)] {
            let db = Connection::open(dir.join(format!("js5-{i}.jcache"))).unwrap();
            if tables {
                db.execute_batch("CREATE TABLE cache_index (KEY INTEGER PRIMARY KEY, DATA BLOB); CREATE TABLE cache (KEY INTEGER PRIMARY KEY, DATA BLOB);").unwrap();
            }
            if row {
                db.execute("INSERT INTO cache_index VALUES (1, x'00')", []).unwrap();
            }
        }
        let s = NxtSource::open(&dir).unwrap();
        assert_eq!(s.indexes().unwrap(), [2]);
        drop(s);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn java_cache() {
        let dir = std::env::temp_dir().join(format!("rsct-java-{}", crate::sys::pid()));
        std::fs::create_dir_all(&dir).unwrap();
        // One file of 700 bytes in sectors 1 and 2, stored as index 7, file 1.
        let body: Vec<u8> = (0..700).map(|i| i as u8).collect();
        let mut dat = vec![0u8; 520];
        for (n, part) in body.chunks(512).enumerate() {
            dat.extend([0, 1, 0, n as u8, 0, 0, if n == 0 { 2 } else { 0 }, 7]);
            dat.extend(part);
            dat.resize(520 * (n + 2), 0);
        }
        std::fs::write(dir.join("main_file_cache.dat2"), dat).unwrap();
        std::fs::write(dir.join("main_file_cache.idx7"), [0, 0, 0, 0, 0, 0, 0, 2, 188, 0, 0, 1]).unwrap();
        let s = JavaSource::open(&dir).unwrap();
        assert_eq!(s.file(7, 1, None).unwrap().unwrap(), body);
        assert!(s.file(7, 0, None).unwrap().is_none());
        assert!(s.file(7, 5, None).unwrap().is_none());
        assert_eq!(s.present(7).unwrap().unwrap().into_iter().collect::<Vec<_>>(), [1]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
