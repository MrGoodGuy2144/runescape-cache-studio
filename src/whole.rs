//! Many sprites are pieces of a larger picture. The game puts them together while it runs and
//! does not store how, but the names of the pieces and their edges tell.
use crate::cache::Cache;
use crate::image2d::Img;
use rayon::prelude::*;
use std::collections::HashMap;

pub struct Whole {
    pub img: Img,
    /// Sprite numbers of the pieces.
    pub parts: Vec<u32>,
    /// A frame can have any size in the game; this is one example.
    pub frame: bool,
}

/// Sprite numbers by name.
pub struct Pieces(HashMap<String, u32>);
impl Pieces {
    pub fn new(c: &Cache) -> Self {
        Self(c.names(49).by_name())
    }

    /// The picture this sprite is a piece of.
    pub fn whole(&self, c: &Cache, id: u32) -> Option<Whole> {
        let name = c.internal("sprite", id)?.to_lowercase();
        self.frame(c, &name).or_else(|| {
            self.lists(&name).into_iter().find_map(|(parts, cols)| {
                let p = pictures(c, &parts)?;
                Some(Whole { img: join(&p, grid(&p, cols)?)?, parts, frame: false })
            })
        })
    }

    /// Sprites that may belong together according to their names, in order, with the number of
    /// columns if the names tell.
    fn lists(&self, name: &str) -> Vec<(Vec<u32>, Option<usize>)> {
        let mut out = vec![];
        let runs = runs(name);
        // PICTURE_0_0, PICTURE_0_1, ...: row and column.
        if let [.., a, b] = runs[..] {
            if b.0 - a.1 == 1 {
                let row = |r: &str| self.series(&format!("{}{r}{}", &name[..a.0], &name[a.1..]), (b.0 + r.len() - (a.1 - a.0), b.1 + r.len() - (a.1 - a.0)));
                let rows: Vec<Vec<u32>> = self.numbers(name, a).iter().map(|r| row(r)).collect();
                let n = rows.first().map_or(0, |r| r.len());
                if rows.len() > 1 && n > 1 && rows.iter().all(|r| r.len() == n) {
                    out.push((rows.concat(), Some(n)));
                }
            }
        }
        // PICTURE_0, PICTURE_1, ...
        // An earlier number tells pictures apart when a later one counts the pieces.
        if !name.split('_').any(|w| w.starts_with("icons")) {
            out.extend(runs.into_iter().rev().map(|r| (self.series(name, r), None)).find(|l| l.0.len() > 1));
        }
        // PICTURE_LEFT and PICTURE_RIGHT or PICTURE_TOP and PICTURE_BOTTOM, perhaps with a middle.
        const MIDDLE: [&str; 5] = ["middle", "tile", "centre", "center", "mid"];
        let words: Vec<&str> = name.split('_').collect();
        for (k, w) in words.iter().enumerate().rev() {
            let with = |x: &str| {
                let mut v = words.clone();
                v[k] = x;
                self.0.get(&v.join("_")).copied()
            };
            // With all four sides these are the walls of a room or the edges of a frame.
            if ["left", "right", "top", "bottom"].iter().all(|x| with(x).is_some()) {
                continue;
            }
            for (a, b) in [("left", "right"), ("top", "bottom")] {
                if a == "top" && words.iter().enumerate().any(|(n, x)| n != k && ["corner", "tile"].contains(x)) {
                    continue;
                }
                if *w == a || *w == b || MIDDLE.contains(w) {
                    if let (Some(first), Some(last)) = (with(a), with(b)) {
                        let ids: Vec<u32> = [Some(first), MIDDLE.iter().find_map(|m| with(m)), Some(last)].into_iter().flatten().collect();
                        let cols = if a == "left" { ids.len() } else { 1 };
                        out.push((ids, Some(cols)));
                    }
                }
            }
        }
        out.retain(|l| (2..=MOST).contains(&l.0.len()));
        out
    }

    /// All numbers without a gap that can stand in this place of the name, as they are written.
    fn numbers(&self, name: &str, (a, b): (usize, usize)) -> Vec<String> {
        let Ok(here) = name[a..b].parse::<u32>() else { return vec![] };
        let zeros = name[a..b].starts_with('0') && b - a > 1;
        let written = |n: u32| if zeros { format!("{n:0w$}", w = b - a) } else { n.to_string() };
        // Counting on from _09 to _10 works for both ways to write them.
        let has = |n: u32| self.0.contains_key(&format!("{}{}{}", &name[..a], written(n), &name[b..]));
        let first = (0..here).rev().take_while(|n| has(*n)).last().unwrap_or(here);
        (first..).take_while(|n| has(*n)).take(MOST + 1).map(written).collect()
    }
    fn series(&self, name: &str, at: (usize, usize)) -> Vec<u32> {
        self.numbers(name, at).iter().filter_map(|n| self.0.get(&format!("{}{n}{}", &name[..at.0], &name[at.1..])).copied()).collect()
    }

    /// Windows are made of a left corner, which is mirrored for the right, and edges that repeat.
    fn frame(&self, c: &Cache, name: &str) -> Option<Whole> {
        const PARTS: [&[&str]; 6] = [
            &["top_corner", "corner_top"],
            &["top_tile"],
            &["side_tile"],
            &["bottom_corner", "corner_bottom"],
            &["bottom_tile"],
            &["centre_tile", "center_tile", "content_tile"],
        ];
        let start = PARTS.iter().flat_map(|p| *p).find_map(|p| name.strip_suffix(p))?;
        let ids = PARTS.map(|p| p.iter().find_map(|p| self.0.get(&format!("{start}{p}")).copied()));
        let load = |i: usize| c.sprite(ids[i]?).ok()?.into_iter().next().filter(|i| i.w > 0 && i.h > 0);
        let [top, along, side, bottom, below] = [load(0)?, load(1)?, load(2)?, load(3)?, load(4)?];
        let (w, h) = (2 * top.w.max(bottom.w) + 200, top.h + bottom.h + 140);
        let mut out = Img::new(w, h);
        if let Some(fill) = load(5) {
            repeat(&mut out, &fill, (side.w, along.h), (w - side.w, h - below.h));
        }
        repeat(&mut out, &along, (top.w, 0), (w - top.w, along.h));
        repeat(&mut out, &below, (bottom.w, h - below.h), (w - bottom.w, h));
        repeat(&mut out, &side, (0, top.h), (side.w, h - bottom.h));
        repeat(&mut out, &mirrored(&side), (w - side.w, top.h), (w, h - bottom.h));
        for (i, y) in [(&top, 0), (&bottom, h - bottom.h)] {
            repeat(&mut out, i, (0, y), (i.w, y + i.h));
            repeat(&mut out, &mirrored(i), (w - i.w, y), (w, y + i.h));
        }
        Some(Whole { img: out, parts: ids.into_iter().flatten().collect(), frame: true })
    }
}

/// No picture is cut into more pieces.
const MOST: usize = 100;

/// Where digits stand in a name.
fn runs(name: &str) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = vec![];
    for (i, _) in name.bytes().enumerate().filter(|b| b.1.is_ascii_digit()) {
        match out.last_mut() {
            Some(r) if r.1 == i => r.1 = i + 1,
            _ => out.push((i, i + 1)),
        }
    }
    out
}

fn pictures(c: &Cache, ids: &[u32]) -> Option<Vec<Img>> {
    ids.par_iter().map(|i| c.sprite(*i).ok().filter(|v| v.len() == 1)?.pop().filter(|i| i.w > 0 && i.h > 0)).collect()
}

fn mirrored(i: &Img) -> Img {
    let mut out = i.clone();
    for (a, b) in out.px.chunks_exact_mut(i.w * 4).zip(i.px.chunks_exact(i.w * 4)) {
        a.as_chunks_mut::<4>().0.iter_mut().zip(b.as_chunks::<4>().0.iter().rev()).for_each(|(a, b)| *a = *b);
    }
    out
}
/// Fills an area with copies; clear pixels leave what is there.
fn repeat(out: &mut Img, i: &Img, from: (usize, usize), to: (usize, usize)) {
    for y in from.1..to.1.min(out.h) {
        for x in from.0..to.0.min(out.w) {
            let s = ((y - from.1) % i.h * i.w + (x - from.0) % i.w) * 4;
            if i.px[s + 3] > 0 {
                let d = (y * out.w + x) * 4;
                out.px[d..d + 4].copy_from_slice(&i.px[s..s + 4]);
            }
        }
    }
}

/// Positions of the pieces: the number of columns, and whether they are counted downwards.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Grid {
    cols: usize,
    down: bool,
    /// Rows of one picture, when there are several below each other, like the states of a button.
    block: Option<usize>,
}
impl Grid {
    fn at(self, col: usize, row: usize, rows: usize) -> usize {
        if self.down { col * rows + row } else { row * self.cols + col }
    }
    /// Whether another picture begins below this row.
    fn ends(self, row: usize) -> bool {
        self.block.is_some_and(|b| (row + 1) % b == 0)
    }
}

/// Clear rows between separate pictures.
const SPACE: usize = 4;

fn join(p: &[Img], g: Grid) -> Option<Img> {
    let rows = p.len().div_ceil(g.cols);
    let xs: Vec<usize> = (0..g.cols).map(|c| p[g.at(c, 0, rows)].w).collect();
    let ys: Vec<usize> = (0..rows).map(|r| p[g.at(0, r, rows)].h).collect();
    let (w, h) = (xs.iter().sum::<usize>(), ys.iter().sum::<usize>() + g.block.map_or(0, |b| (rows / b - 1) * SPACE));
    if w * h > 64_000_000 {
        return None;
    }
    let mut out = Img::new(w, h);
    for r in 0..rows {
        for c in 0..g.cols {
            let Some(i) = p.get(g.at(c, r, rows)) else { continue };
            let (x, y) = (xs[..c].iter().sum::<usize>(), ys[..r].iter().sum::<usize>() + g.block.map_or(0, |b| r / b * SPACE));
            for (l, line) in i.px.chunks_exact(i.w * 4).enumerate() {
                let d = ((y + l) * w + x) * 4;
                out.px[d..d + line.len()].copy_from_slice(line);
            }
        }
    }
    Some(out)
}

type Edge = Vec<[f32; 4]>;
/// Left, right, top and bottom edge, and the difference to the pixels next to them, sideways and
/// downwards.
struct Piece {
    edge: [Edge; 4],
    step: [f32; 2],
}
impl Piece {
    fn new(i: &Img) -> Self {
        let p = |x: usize, y: usize| {
            let q = &i.px[(y * i.w + x) * 4..][..4];
            let a = q[3] as f32 / 255.0;
            [q[0] as f32 * a, q[1] as f32 * a, q[2] as f32 * a, q[3] as f32]
        };
        let col = |x: usize| (0..i.h).map(|y| p(x, y)).collect::<Edge>();
        let row = |y: usize| (0..i.w).map(|x| p(x, y)).collect::<Edge>();
        let edge = [col(0), col(i.w - 1), row(0), row(i.h - 1)];
        let near = [col(1.min(i.w - 1)), col(i.w.max(2) - 2), row(1.min(i.h - 1)), row(i.h.max(2) - 2)];
        let step = [0, 2].map(|k| (Fit::of(&edge[k], &near[k]).mean() + Fit::of(&edge[k + 1], &near[k + 1]).mean()) / 2.0);
        Self { edge, step }
    }
}
/// Sum of the differences, pixels that are not clear on both sides, and all pixels.
#[derive(Default, Clone, Copy)]
struct Fit(f32, f32, f32);
impl Fit {
    fn of(a: &Edge, b: &Edge) -> Self {
        let mut f = Self(0.0, 0.0, a.len() as f32);
        for (a, b) in a.iter().zip(b).filter(|(a, b)| a[3] + b[3] > 0.0) {
            f.0 += (0..4).map(|k| (a[k] - b[k]).abs()).sum::<f32>() / 4.0;
            f.1 += 1.0;
        }
        f
    }
    fn plus(self, o: Self) -> Self {
        Self(self.0 + o.0, self.1 + o.1, self.2 + o.2)
    }
    fn mean(self) -> f32 {
        self.0 / self.1.max(1.0)
    }
}

/// How well pieces fit in some order.
#[derive(Clone, Copy, Debug)]
struct Score {
    /// How often the neighbour fits better than another piece would.
    better: f32,
    /// Difference along the cuts.
    gap: f32,
    /// Its share of the difference to pieces that are no neighbours.
    share: f32,
    /// Difference between the pixels at the cuts and the next ones inside.
    step: f32,
    /// Share of the cuts that is not clear.
    solid: f32,
    cuts: f32,
}
impl Score {
    /// Icons and buttons that only look alike have outlines, or fit as well in any order.
    fn good(&self) -> bool {
        let outlined = self.step > 4.0 + self.gap * 6.0;
        let least = if outlined { 0.95 } else { 0.9 };
        self.cuts > 0.0 && self.better > least && self.share < 0.5 && self.gap < 20.0 && self.solid > 0.15 && !(outlined && self.cuts < 2.0)
    }
    /// Two pieces are little evidence. Numbered ones may also be two separate pictures.
    fn pair(&self, named: bool, g: Grid) -> bool {
        self.solid > 0.5 && (named || (g.cols == 2 && self.gap < 14.0))
    }
}
fn score(e: &[Piece], g: Grid) -> Option<Score> {
    let rows = e.len().div_ceil(g.cols);
    let at = |c, r| g.at(c, r, rows);
    let (mut good, mut bad) = (Fit::default(), Fit::default());
    let (mut better, mut step, mut cuts) = (0.0, 0.0, 0.0f32);
    for r in 0..rows {
        for c in 0..g.cols {
            let Some(here) = e.get(at(c, r)) else { continue };
            // Pieces of one row have the same height, those of one column the same width.
            if here.edge[0].len() != e[at(0, r)].edge[0].len() || here.edge[2].len() != e[at(c, 0)].edge[2].len() {
                return None;
            }
            for (way, next) in [(c + 1 < g.cols).then(|| at(c + 1, r)), (r + 1 < rows && !g.ends(r)).then(|| at(c, r + 1))].into_iter().enumerate() {
                let Some(next) = next.filter(|n| *n < e.len()) else { continue };
                let a = &here.edge[way * 2 + 1];
                let fit = Fit::of(a, &e[next].edge[way * 2]);
                good = good.plus(fit);
                step += here.step[way];
                cuts += 1.0;
                let (mut n, mut less) = (0.0f32, 0.0);
                for (_, other) in e.iter().enumerate().filter(|o| o.0 != next && o.1.edge[way * 2].len() == a.len()) {
                    let f = Fit::of(a, &other.edge[way * 2]);
                    bad = bad.plus(f);
                    n += 1.0;
                    less += (fit.mean() < f.mean() * 0.9) as u8 as f32;
                }
                better += less / n.max(1.0);
            }
        }
    }
    Some(Score { better: better / cuts, gap: good.mean(), share: good.mean() / bad.mean().max(0.01), step: step / cuts, solid: good.1 / good.2, cuts })
}

/// Finds the order in which the edges fit, if there is one.
fn grid(p: &[Img], cols: Option<usize>) -> Option<Grid> {
    let e: Vec<_> = p.par_iter().map(Piece::new).collect();
    best(&e, cols).filter(|b| b.1.good() && (p.len() > 2 || b.1.pair(cols.is_some(), b.0))).map(|b| b.0)
}
fn best(e: &[Piece], cols: Option<usize>) -> Option<(Grid, Score)> {
    let n = e.len();
    // Sliding puzzles lack the last piece.
    let hole = |c: usize| (n + 1) % c == 0 && c > 1 && c * 2 <= n && cols.is_none();
    let tried = (1..=n).filter(|c| (n % c == 0 && cols.is_none_or(|x| x == *c)) || hole(*c));
    let mut ways: Vec<Grid> = tried.map(|cols| Grid { cols, down: false, block: None }).collect();
    if cols.is_none() {
        ways.extend(ways.clone().into_iter().filter(|g| g.cols > 1 && g.cols < n).map(|g| Grid { down: true, ..g }));
        // Buttons are made of a left end, a middle and a right end; boxes of three such rows.
        ways.extend([1, 3].into_iter().filter(|b| n % (3 * b) == 0 && n > 3 * b).map(|b| Grid { cols: 3, down: false, block: Some(b) }));
    }
    // More cuts that all fit are better evidence: dark borders let the end of a row fit the next.
    let worth = |(_, s): &(Grid, Score)| if s.good() { 1000.0 } else { 0.0 } + s.cuts * (s.better - s.share - 0.5);
    ways.into_iter().filter_map(|g| Some((g, score(e, g)?))).max_by(|a, b| worth(a).total_cmp(&worth(b)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Something like a painting: soft shapes that differ everywhere.
    fn painting(w: usize, h: usize) -> Img {
        let mut i = Img::new(w, h);
        for (n, p) in i.px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = ((n % w) as f32, (n / w) as f32);
            let c = |a: f32, b: f32| (127.0 + 120.0 * ((x * a).sin() * (y * b).cos())) as u8;
            *p = [c(0.031, 0.047), c(0.053, 0.022), c(0.017, 0.061), 255];
        }
        i
    }
    fn cut(i: &Img, x: usize, y: usize, w: usize, h: usize) -> Img {
        let mut o = Img::new(w, h);
        for (l, row) in o.px.chunks_exact_mut(w * 4).enumerate() {
            row.copy_from_slice(&i.px[((y + l) * i.w + x) * 4..][..w * 4]);
        }
        o
    }

    #[test]
    fn finds_the_order() {
        let all = painting(240, 160);
        let mut p: Vec<Img> = (0..12).map(|n| cut(&all, n % 4 * 60, n / 4 * 53, 60, if n / 4 == 2 { 54 } else { 53 })).collect();
        let g = grid(&p, None).unwrap();
        assert_eq!(g, Grid { cols: 4, down: false, block: None });
        assert_eq!(join(&p, g).unwrap(), all);
        // Without the last piece.
        p.pop();
        let less = join(&p, grid(&p, None).unwrap()).unwrap();
        assert_eq!((less.w, less.px[less.px.len() - 1], &less.px[..4]), (240, 0, &all.px[..4]));
        // Counted downwards.
        let p: Vec<Img> = (0..12).map(|n| cut(&all, n / 3 * 60, n % 3 * 53, 60, 53)).collect();
        assert_eq!(grid(&p, None), Some(Grid { cols: 4, down: true, block: None }));
        // Pictures that have nothing to do with each other, and the same one again.
        let other: Vec<Img> = [(3, 90), (170, 7), (60, 41), (111, 77), (20, 12), (150, 99)].map(|(x, y)| cut(&all, x, y, 40, 40)).into();
        assert_eq!(grid(&other, None), None);
        assert_eq!(grid(&vec![cut(&all, 0, 0, 40, 40); 4], None), None);
        assert_eq!((runs("tier_10_0"), runs("a1b")), (vec![(5, 7), (8, 9)], vec![(1, 2)]));
    }

    /// RSCT_CACHE=folder cargo test -- --ignored
    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn real_sprites() {
        let c = Cache::new(crate::source::open_dir(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").as_ref()).unwrap(), None);
        let p = Pieces::new(&c);
        for (name, size) in [
            ("ADVENTURE_GUIDE_JOURNEY_MAIN_BG_TIER_10_4", (1920, 1080)),
            ("RS3_UI_QUEST_COMPLETE_BACKGROUND_9", (640, 360)),
            ("AIF_EASTERN_LANDS_MAP_31", (1104, 340)),
            ("RS3_LOGINSCREEN_XMAS23_0", (1920, 1080)),
            ("WORLDMAP_05", (384, 384)),
            ("THAS_GIELINOR_MAP_0", (512, 384)),
            ("TREASURE_TRAIL_PUZZLE_C_3", (245, 245)),
            ("ARDRAGONS_KETHSI_MURAL_RIGHT", (512, 256)),
            ("AIF_BUTTON_STANDARD_TEXT_BLUE_7", (45, 146)),
            ("RS3_CONTENT_CONTAINER_0", (24, 108)),
        ] {
            let w = p.whole(&c, p.0[&name.to_lowercase()]).unwrap_or_else(|| panic!("{name}"));
            assert_eq!((w.img.w, w.img.h, w.frame), (size.0, size.1, false), "{name}");
        }
        assert!(p.whole(&c, p.0["rs3_edit_mode_blue_side_tile"]).unwrap().frame);
        // Alike or beside each other, but not pieces.
        for name in ["AIF_LEVEL_UP_GRAPHIC_BKGD_0", "AIF_6AWE2_BUFF_ICONS_LARGE_0", "SEPT16_ICON_STAR_0", "AIF_FLAG_PACK_1_14", "RUNEPASS_LEFT_ARROW_ON", "SWORD1A_14", "RS3_BTN_ICON_BANKPIN_0"] {
            assert!(p.whole(&c, p.0[&name.to_lowercase()]).is_none(), "{name}");
        }
    }
}
