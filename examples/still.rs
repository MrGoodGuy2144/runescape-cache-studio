//! How long movements stand still where they start again: `CACHE [ID...]`
use rayon::prelude::*;
use rsct::{anim::*, cache::Cache, outfit::*, source::open_dir};
fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let c = Cache::new(open_dir(a[0].as_ref())?, None);
    let w = Wardrobe::load(&c)?;
    let m = model(&c, &w, &Look::default())?.0;
    let rest = Rest::new(&m);
    let some = a.len() > 1;
    let ids: Vec<u32> = if some { a[1..].iter().filter_map(|i| i.parse().ok()).collect() } else { c.animations_with(c.animation(808)?.skeleton)?.into_iter().map(|x| x.0).step_by(6).collect() };
    let pick: Vec<usize> = (0..m.verts.len()).step_by(40).collect();
    let mut out: Vec<(f32, f32, bool, u32, f32)> = ids.par_iter().filter_map(|id| {
        let an = c.animation(*id).ok()?.looping();
        let n = ((an.length / 0.01) as usize).clamp(4, 1200);
        let step = an.length / n as f32;
        let at = |i: usize| { let b = an.bones(&rest, (i % n) as f32 * step); pick.iter().map(|k| { let v = &m.verts[*k]; if an.is_skeletal() { point(b.get(v.skin[0].0 as usize).unwrap_or(&IDENTITY), v.pos) } else { point(b.get(v.bone as usize).unwrap_or(&IDENTITY), v.pos) } }).collect::<Vec<_>>() };
        let p: Vec<_> = (0..n).map(at).collect();
        let go: Vec<f32> = (0..n).map(|i| p[i].iter().zip(&p[(i + 1) % n]).map(|(a, b)| (0..3).map(|c| (a[c] - b[c]).abs()).fold(0.0, f32::max)).fold(0.0, f32::max) / step).collect();
        let still = |v: &f32| *v < 1.0;
        let before = go.iter().rev().take_while(|v| still(v)).count();
        let after = go.iter().take_while(|v| still(v)).count();
        if before == n { return None }
        Some((before as f32 * step, after as f32 * step, an.is_skeletal(), *id, an.length))
    }).collect();
    println!("{} movements", out.len());
    for sk in [false, true] {
        let k: Vec<_> = out.iter().filter(|o| o.2 == sk).collect();
        println!("skeletal {sk}: {}, still at the end {}, of these also at the start {}", k.len(), k.iter().filter(|o| o.0 > 0.0).count(), k.iter().filter(|o| o.0 > 0.0 && o.1 > 0.0).count());
        for b in [0.03, 0.05, 0.09, 0.13, 0.25, 0.5, 1.0, 99.0] { print!("  <{b}: {}", k.iter().filter(|o| o.0 > 0.0 && o.0 < b).count()) }
        println!();
    }
    out.sort_by(|a, b| b.0.total_cmp(&a.0));
    for o in out.iter().step_by((out.len() / 14).max(1)) { println!("  {} {}: still {:.2} s before the end, {:.2} after, of {:.2}", o.3, c.internal("animation", o.3).unwrap_or_default(), o.0, o.1, o.4) }
    for o in &out { if [808, 819, 820, 821, 822, 823, 824, 9754, 15070, 15076].contains(&o.3) { println!("  * {o:?}") } }
    Ok(())
}
