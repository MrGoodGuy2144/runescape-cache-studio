//! Picks the 256 colours a GIF may have, and paints pictures with them.
use crate::image2d::Img;
use rayon::prelude::*;

type Colour = [f32; 3];
/// How far apart two colours look, roughly.
fn apart(a: Colour, b: Colour) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    d[0] * d[0] * 3.0 + d[1] * d[1] * 5.0 + d[2] * d[2] * 2.0
}
pub struct Palette {
    colours: Vec<[u8; 3]>,
    /// The nearest one for every colour with 6 bits per channel.
    near: Vec<u8>,
}
fn cell(c: [u8; 3]) -> usize {
    (c[0] as usize >> 2) << 12 | (c[1] as usize >> 2) << 6 | c[2] as usize >> 2
}
fn nearest(all: &[Colour], c: Colour) -> usize {
    (0..all.len()).min_by(|a, b| apart(all[*a], c).total_cmp(&apart(all[*b], c))).unwrap_or(0)
}
impl Palette {
    /// At most `size` colours, up to 256, for all that is not see-through. `keep` is in it for certain.
    pub fn new(look: &[Img], keep: Option<[u8; 3]>, size: usize) -> Self {
        let mut count = vec![(0u32, [0u64; 3]); 1 << 18];
        for p in look.iter().flat_map(|i| i.px.as_chunks::<4>().0).filter(|p| p[3] > 0) {
            let c = &mut count[cell([p[0], p[1], p[2]])];
            c.0 += 1;
            (0..3).for_each(|i| c.1[i] += p[i] as u64);
        }
        // Small bright things matter as well as big dull ones.
        let used: Vec<(Colour, f32)> = count.iter().filter(|c| c.0 > 0).map(|c| (c.1.map(|v| v as f32 / c.0 as f32), (c.0 as f32).powf(0.5))).collect();
        let most = size.clamp(2, 256) - keep.is_some() as usize;
        // Split the box with the most disorder until there are enough.
        let mut boxes = vec![used.clone()];
        let spread = |b: &[(Colour, f32)]| -> (f32, usize) {
            let w: f32 = b.iter().map(|c| c.1).sum();
            let one = |i: usize| {
                let m = b.iter().map(|c| c.0[i] * c.1).sum::<f32>() / w;
                b.iter().map(|c| (c.0[i] - m).powi(2) * c.1).sum::<f32>() * [3.0, 5.0, 2.0][i]
            };
            (0..3).map(|i| (one(i), i)).max_by(|a, b| a.0.total_cmp(&b.0)).unwrap()
        };
        let mut rank: Vec<(f32, usize)> = boxes.iter().map(|b| if b.is_empty() { (0.0, 0) } else { spread(b) }).collect();
        while boxes.len() < most {
            let i = (0..rank.len()).max_by(|a, b| rank[*a].0.total_cmp(&rank[*b].0)).unwrap();
            let (much, axis) = rank[i];
            if much <= 0.0 || boxes[i].len() < 2 {
                break;
            }
            let mut b = std::mem::take(&mut boxes[i]);
            b.sort_by(|p, q| p.0[axis].total_cmp(&q.0[axis]));
            let w: f32 = b.iter().map(|c| c.1).sum();
            let mean = b.iter().map(|c| c.0[axis] * c.1).sum::<f32>() / w;
            let at = b.partition_point(|c| c.0[axis] <= mean).clamp(1, b.len() - 1);
            let rest = b.split_off(at);
            (rank[i], boxes[i]) = (spread(&b), b);
            rank.push(spread(&rest));
            boxes.push(rest);
        }
        let middle = |b: &[(Colour, f32)]| -> Colour {
            let w: f32 = b.iter().map(|c| c.1).sum();
            std::array::from_fn(|i| b.iter().map(|c| c.0[i] * c.1).sum::<f32>() / w)
        };
        let mut all: Vec<Colour> = boxes.iter().filter(|b| !b.is_empty()).map(|b| middle(b)).collect();
        // Let every colour choose its nearest, and move to the middle of those who came.
        for _ in 0..6 {
            let to: Vec<usize> = used.par_iter().map(|c| nearest(&all, c.0)).collect();
            let mut sum = vec![([0.0f32; 3], 0.0f32); all.len()];
            for (c, t) in used.iter().zip(to) {
                (0..3).for_each(|i| sum[t].0[i] += c.0[i] * c.1);
                sum[t].1 += c.1;
            }
            for (a, s) in all.iter_mut().zip(sum).filter(|x| x.1.1 > 0.0) {
                *a = s.0.map(|v| v / s.1);
            }
        }
        all.extend(keep.map(|k| k.map(|v| v as f32)));
        if all.is_empty() {
            all.push([0.0; 3]);
        }
        let mut near: Vec<u8> = (0..1usize << 18).into_par_iter().map(|i| nearest(&all, [i >> 12, i >> 6 & 63, i & 63].map(|v| v as f32 * 4.0 + 1.5)) as u8).collect();
        if let Some(k) = keep {
            near[cell(k)] = (all.len() - 1) as u8;
        }
        Self { colours: all.iter().map(|c| c.map(|v| v.round() as u8)).collect(), near }
    }
    /// Red, green and blue of all colours, and of the unused one.
    pub fn bytes(&self) -> Vec<u8> {
        self.colours.iter().chain([&[0; 3]]).flatten().copied().collect()
    }
    pub fn colour(&self, i: u8) -> [u8; 3] {
        self.colours[i as usize]
    }
    /// A number no colour has, when it was made with less than 256.
    pub fn unused(&self) -> u8 {
        self.colours.len().min(255) as u8
    }
    pub fn apart(a: [u8; 3], b: [u8; 3]) -> f32 {
        apart(a.map(|v| v as f32), b.map(|v| v as f32))
    }
    /// The number of the nearest colour for each point. With `mix`, those in between become a
    /// fine, steady pattern of two that are there: that looks better, but makes bigger files.
    pub fn index(&self, img: &Img, mix: bool) -> Vec<u8> {
        const ORDER: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
        let w = img.w;
        let one = |(n, p): (usize, &[u8; 4])| {
            let c = [p[0], p[1], p[2]];
            let i = self.near[cell(c)];
            let a = self.colours[i as usize];
            let f = |c: [u8; 3]| c.map(|v| v as f32);
            if mix && apart(f(a), f(c)) > 30.0 {
                // The one on the other side of the wanted colour.
                let j = self.near[cell(std::array::from_fn(|i| (c[i] as i32 * 2 - a[i] as i32).clamp(0, 255) as u8))];
                let b = self.colours[j as usize];
                let (d, e): (Colour, Colour) = (std::array::from_fn(|i| b[i] as f32 - a[i] as f32), std::array::from_fn(|i| c[i] as f32 - a[i] as f32));
                let l = d.iter().map(|v| v * v).sum::<f32>();
                let k = if l > 0.0 { (d[0] * e[0] + d[1] * e[1] + d[2] * e[2]) / l } else { 0.0 };
                if k > (ORDER[n / w % 4 * 4 + n % w % 4] as f32 + 0.5) / 16.0 {
                    return j;
                }
            }
            i
        };
        img.px.as_chunks::<4>().0.iter().enumerate().map(one).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn small_bright_things_keep_their_colour() {
        // Thousands of greys, a flat background and a few green pixels.
        let mut i = Img::new(256, 256);
        for (n, p) in i.px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (n % 256, n / 256);
            *p = if y < 100 { [20, 21, 22, 255] } else if x < 8 && y < 108 { [30, 230, 90, 255] } else { [(x / 2 + y / 3) as u8, (x / 2 + y / 4) as u8, (y / 2 + 40) as u8, 255] };
        }
        let before = i.clone();
        let p = Palette::new(std::slice::from_ref(&i), Some([20, 21, 22]), 256);
        for (n, k) in p.index(&i.clone(), true).into_iter().enumerate() {
            let c = p.colour(k);
            i.px[n * 4..n * 4 + 3].copy_from_slice(&c);
        }
        let mut seen = std::collections::HashSet::new();
        for (a, b) in before.px.as_chunks::<4>().0.iter().zip(i.px.as_chunks::<4>().0) {
            seen.insert(*b);
            let d = (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap();
            assert!(d < 28 && (a[0] != 30 || d < 6) && (a[..3] != [20, 21, 22] || d == 0), "{a:?} became {b:?}");
        }
        assert!(seen.len() <= 256);
    }
}
