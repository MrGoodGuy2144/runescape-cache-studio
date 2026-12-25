//! Looks for triangles that movements pull apart: `CACHE all|own|hands OUTFIT...` ("-" wears
//! nothing; "hands" tries every eighth movement, and looks at the hands only)
use rayon::prelude::*;
use rsct::{anim::Rest, cache::Cache, outfit::*, source::open_dir};
use std::collections::{BTreeMap, BTreeSet};
fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let c = Cache::new(open_dir(a[0].as_ref())?, None);
    let w = Wardrobe::load(&c)?;
    for name in &a[2..] {
        let mut l = Look::default();
        if name != "-" {
            w.put_on(&mut l, w.presets.iter().find(|p| p.name == *name).ok_or_else(|| anyhow::anyhow!("no outfit {name}"))?);
        }
        let m = scene(&c, &w, &l, 16)?.0.model;
        let rest = Rest::new(&m);
        let none = m.verts.iter().filter(|v| v.skin[0].1 == 0).count();
        println!("== {name}: {} corners, {none} without weights, {} without a group", m.verts.len(), m.verts.iter().filter(|v| v.bone == 0).count());
        let mut ids: BTreeMap<u32, String> = movements(&c, &w, &l).into_iter().map(|(n, i)| (i, n)).collect();
        if a[1] != "own" {
            let kinds: BTreeSet<u32> = ids.keys().filter_map(|i| Some(c.animation(*i).ok()?.skeleton)).collect();
            for k in kinds { ids.extend(c.animations_with(k)?.into_iter().step_by(if a[1] == "hands" { 8 } else { 1 })) }
        }
        let tris: Vec<[usize; 3]> = m.parts.iter().flat_map(|p| p.index.as_chunks::<3>().0).map(|t| t.map(|i| i as usize)).filter(|t| a[1] != "hands" || t.iter().all(|i| { let p = m.verts[*i].pos; p[0].abs() > 95.0 && (300.0..420.0).contains(&p[1]) })).collect();
        let len = |a: [f32; 3], b: [f32; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt();
        type Found = (usize, f32, u32, String, bool, BTreeMap<(u16, u16), usize>);
        let mut out: Vec<Found> = ids.par_iter().filter_map(|(id, n)| {
            let an = c.animation(*id).ok()?;
            let mut worst: Found = (0, 0.0, *id, n.clone(), an.is_skeletal(), Default::default());
            for k in 0..24 {
                let t = an.length * k as f32 / 24.0;
                let p = an.pose(&m, &rest, t);
                let (mut count, mut pairs) = (0, BTreeMap::new());
                for t3 in &tris {
                    for (x, y) in [(0, 1), (1, 2), (2, 0)] {
                        let (i, j) = (t3[x], t3[y]);
                        if len(p[i].0, p[j].0) > len(m.verts[i].pos, m.verts[j].pos) * 3.0 + 60.0 {
                            count += 1;
                            let g = |i: usize| if an.is_skeletal() { m.verts[i].skin[0].0 } else { m.verts[i].bone };
                            *pairs.entry((g(i).min(g(j)), g(i).max(g(j)))).or_insert(0) += 1;
                        }
                    }
                }
                if count > worst.0 { worst = (count, t, *id, n.clone(), an.is_skeletal(), pairs) }
            }
            Some(worst)
        }).collect();
        println!("{} movements, {} skeletal; pulled apart: {}, skeletal {}", out.len(), out.iter().filter(|o| o.4).count(), out.iter().filter(|o| o.0 > 0).count(), out.iter().filter(|o| o.0 > 0 && o.4).count());
        out.sort_by_key(|o| std::cmp::Reverse(o.0));
        for o in out.iter().filter(|o| o.0 > 0).take(9) {
            let mut p: Vec<_> = o.5.iter().collect();
            p.sort_by_key(|x| std::cmp::Reverse(x.1));
            println!("  {} edges at {:.2} s, {} {} skeletal {}: {:?}", o.0, o.1, o.2, o.3, o.4, &p[..p.len().min(6)]);
        }
        let mut all: BTreeMap<(bool, (u16, u16)), (usize, u32)> = BTreeMap::new();
        out.iter().for_each(|o| o.5.keys().for_each(|k| { let e = all.entry((o.4, *k)).or_default(); *e = (e.0 + 1, o.2) }));
        let mut all: Vec<_> = all.into_iter().collect();
        all.sort_by_key(|x| std::cmp::Reverse(x.1));
        println!("  pairs (skeletal, groups, movements, one of them): {:?}", &all[..all.len().min(12)]);
    }
    Ok(())
}
