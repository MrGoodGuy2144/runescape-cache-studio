//! The map of the RuneScape Wiki: ready-made pictures of the whole world, seen from above. They use
//! the places of the game, so everything known about our own map fits on it. What was looked at once
//! is kept on the disk.
use crate::export::Progress;
use crate::image2d::Img;
use anyhow::{Context, Result, anyhow, ensure};
use rayon::prelude::*;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

/// Where it comes from and what may be done with it.
pub const PAGE: &str = "https://runescape.wiki/w/RuneScape:Map";
pub const CREDIT: &str = "Map: RuneScape Wiki, CC BY-NC-SA 3.0";
const HOST: &str = "https://maps.runescape.wiki/rs/versions";
/// Shows one small map; the answer has the address of its picture, and that has the newest version.
const ASK: &str = "https://runescape.wiki/api.php?action=parse&contentmodel=wikitext&prop=text&format=json&formatversion=2&text=%3Cmapframe%20mapID%3D%22-1%22%20plane%3D%220%22%20width%3D%22100%22%20height%3D%22100%22%20x%3D%223222%22%20y%3D%223222%22%20zoom%3D%222%22%3E%3C%2Fmapframe%3E";
/// Pixels along one side of a picture.
pub const SIZE: usize = 256;
/// From far to near. At 2 a picture shows 64 tiles, each step nearer halves that.
pub const ZOOMS: [i8; 2] = [-2, 3];

/// Tiles along one side of a picture.
pub fn span(zoom: i8) -> u32 {
    1 << (8 - zoom)
}
/// The farthest zoom that still has so many pixels for each tile.
pub fn zoom_for(pixels: f32) -> i8 {
    (ZOOMS[0]..ZOOMS[1]).find(|z| SIZE as f32 / span(*z) as f32 >= pixels).unwrap_or(ZOOMS[1])
}
fn version_in(text: &str) -> Option<&str> {
    let v = text.split_once("/rs/versions/")?.1.split('/').next()?;
    // It becomes the name of a folder.
    (!v.is_empty() && v.len() < 40 && v.starts_with(|c: char| c.is_ascii_digit()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then_some(v)
}

/// Zoom, floor, and the place counted in pictures from the south-west.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Key {
    pub zoom: i8,
    pub level: u8,
    pub x: u16,
    pub y: u16,
}

#[cfg(not(target_arch = "wasm32"))]
type Agent = ureq::Agent;
#[cfg(target_arch = "wasm32")]
type Agent = ();

pub struct WikiMap {
    dir: PathBuf,
    agent: Agent,
}
impl WikiMap {
    /// Asks the wiki for its newest map. Without a connection the one used last does.
    pub fn new(dir: PathBuf) -> Result<Self> {
        #[cfg(target_arch = "wasm32")]
        let agent = ();
        #[cfg(not(target_arch = "wasm32"))]
        let agent: Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(30))).user_agent("runescape-cache-studio").build().into();
        let have: Vec<String> = std::fs::read_dir(&dir).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| version_in(&format!("/rs/versions/{n}/")).is_some()).collect();
        let asked = get(&agent, ASK).and_then(|d| version_in(&String::from_utf8_lossy(&d.unwrap_or_default())).map(str::to_string).context("the wiki did not say where its map is"));
        let version = match (asked, have.iter().max()) {
            (Ok(v), _) => {
                // Pictures of older versions are never used again.
                have.iter().filter(|h| **h != v).for_each(|h| drop(std::fs::remove_dir_all(dir.join(h))));
                v
            }
            (Err(_), Some(v)) => v.clone(),
            (Err(e), None) => return Err(e.context("the map of the RuneScape Wiki cannot be reached")),
        };
        Ok(Self { dir: dir.join(version), agent })
    }
    pub fn version(&self) -> String {
        self.dir.file_name().unwrap_or_default().to_string_lossy().into()
    }
    /// One picture, north at the top. Places without a map are black.
    pub fn draw(&self, k: Key) -> Result<Img> {
        let name = format!("{}_{}_{}.png", k.level, k.x, k.y);
        let file = self.dir.join(k.zoom.to_string()).join(&name);
        if let Some(i) = std::fs::read(&file).ok().and_then(|d| read(&d).ok()) {
            return Ok(i);
        }
        let Some(d) = get(&self.agent, &format!("{HOST}/{}/map_squares/-1/{}/{name}", self.version(), k.zoom))? else {
            let mut i = Img::new(SIZE, SIZE);
            i.px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| *p = [0, 0, 0, 255]);
            return Ok(i);
        };
        let i = read(&d)?;
        // Not being able to keep it is no reason not to show it.
        let _ = crate::source::write_file(&file, &d);
        Ok(i)
    }
    /// A part of the map with at most `most` pixels for each tile; fewer when it is large, so that
    /// not too much has to be fetched.
    pub fn picture(&self, from: [u32; 2], tiles: [u32; 2], level: u8, most: usize, p: &Progress) -> Result<Img> {
        ensure!(tiles.iter().all(|t| *t > 0), "the picture would be empty");
        let range = |z: i8, i: usize| from[i] / span(z)..=(from[i] + tiles[i] - 1) / span(z);
        let zoom = (0..=zoom_for(most as f32)).rev().find(|z| range(*z, 0).count() * range(*z, 1).count() <= 150).ok_or_else(|| anyhow!("the picture would be too large"))?;
        let scale = SIZE / span(zoom) as usize;
        let mut out = Img::new(tiles[0] as usize * scale, tiles[1] as usize * scale);
        let all: Vec<(u32, u32)> = range(zoom, 0).flat_map(|x| range(zoom, 1).map(move |y| (x, y))).collect();
        p.total.store(all.len(), Relaxed);
        for part in all.chunks(4) {
            ensure!(!p.cancel.load(Relaxed), "stopped");
            let done: Vec<Img> = part.par_iter().map(|(x, y)| self.draw(Key { zoom, level, x: *x as u16, y: *y as u16 })).collect::<Result<_>>()?;
            for ((x, y), i) in part.iter().zip(done) {
                let left = (*x as i64 * span(zoom) as i64 - from[0] as i64) * scale as i64;
                let top = ((from[1] + tiles[1]) as i64 - (*y as i64 + 1) * span(zoom) as i64) * scale as i64;
                for (n, px) in i.px.as_chunks::<4>().0.iter().enumerate() {
                    let (a, b) = (left + (n % i.w) as i64, top + (n / i.w) as i64);
                    if (0..out.w as i64).contains(&a) && (0..out.h as i64).contains(&b) {
                        out.px[(b as usize * out.w + a as usize) * 4..][..4].copy_from_slice(px);
                    }
                }
                p.done.fetch_add(1, Relaxed);
            }
        }
        Ok(out)
    }
}
fn read(d: &[u8]) -> Result<Img> {
    let i = image::load_from_memory_with_format(d, image::ImageFormat::Png)?.to_rgba8();
    ensure!(i.dimensions() == (SIZE as u32, SIZE as u32), "a map picture has an unknown size");
    Ok(Img { w: SIZE, h: SIZE, px: i.into_raw() })
}
#[cfg(target_arch = "wasm32")]
fn get(_: &Agent, url: &str) -> Result<Option<Vec<u8>>> {
    // The wiki answers other sites only when they ask for it like this.
    let origin = if url.contains("api.php") { "&origin=*" } else { "" };
    crate::sys::web::get(&format!("{url}{origin}"))
}
/// None when there is no such file.
#[cfg(not(target_arch = "wasm32"))]
fn get(agent: &ureq::Agent, url: &str) -> Result<Option<Vec<u8>>> {
    match agent.get(url).call() {
        Ok(mut r) => Ok(Some(r.body_mut().with_config().limit(8 << 20).read_to_vec()?)),
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distances() {
        assert_eq!((span(2), span(3), span(-2)), (64, 32, 1024));
        assert_eq!([0.1, 0.25, 0.3, 4.0, 4.1, 48.0].map(zoom_for), [-2, -2, -1, 2, 3, 3]);
    }
    #[test]
    fn versions() {
        assert_eq!(version_in("url(https://maps.runescape.wiki/rs/versions/2026-12-14/map_icon_squares/-1/2/0_50_50.png)"), Some("2026-12-14"));
        assert_eq!(version_in("/rs/versions/2023-08-07_b/x"), Some("2023-08-07_b"));
        for bad in ["", "/rs/versions//x", "/rs/versions/../x", "/rs/versions/2\\..\\x/", "/rs/versions/.x/"] {
            assert_eq!(version_in(bad), None, "{bad}");
        }
    }
    /// Pictures on the disk are enough, and they are put together at the right places.
    #[test]
    fn from_the_disk() {
        let dir = std::env::temp_dir().join(format!("rsct-wikimap-{}", crate::sys::pid()));
        for (x, y) in [(100u16, 100u16), (101, 100), (100, 101), (101, 101)] {
            let mut i = Img::new(SIZE, SIZE);
            i.px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| *p = [x as u8, y as u8, 7, 255]);
            crate::source::write_file(&dir.join("2026-01-01/3").join(format!("0_{x}_{y}.png")), &i.png().unwrap()).unwrap();
        }
        let m = WikiMap { dir: dir.join("2026-01-01"), agent: ureq::Agent::new_with_defaults() };
        let i = m.picture([3216, 3216], [32, 32], 0, 8, &Default::default()).unwrap();
        assert_eq!((i.w, i.h), (256, 256));
        let at = |x: usize, y: usize| i.px[(y * i.w + x) * 4..][..2].to_vec();
        // North is at the top.
        assert_eq!([at(0, 0), at(255, 0), at(0, 255), at(255, 255), at(127, 128)], [[100, 101], [101, 101], [100, 100], [101, 100], [100, 100]]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    #[ignore = "asks the RuneScape Wiki"]
    fn asks() {
        let dir = std::env::temp_dir().join(format!("rsct-wikimap-net-{}", crate::sys::pid()));
        let m = WikiMap::new(dir.clone()).unwrap();
        let k = Key { zoom: 3, level: 0, x: 100, y: 100 };
        let i = m.draw(k).unwrap();
        assert!(i.px.as_chunks::<4>().0.iter().filter(|p| p[0] > 200 && p[1] > 200 && p[2] > 200).count() > 500, "the walls of the castle");
        assert!(m.dir.join("3/0_100_100.png").is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
