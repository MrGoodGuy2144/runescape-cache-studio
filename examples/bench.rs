//! How long moving pictures of outfits take: `CACHE WIDTH HEIGHT NAME...`
use rsct::{anim::Rest, cache::Cache, outfit::*, particles::Cloud, raster::Camera, source::open_dir};
fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let c = Cache::new(open_dir(a[0].as_ref())?, None);
    let (cw, ch): (usize, usize) = (a[1].parse()?, a[2].parse()?);
    let w = Wardrobe::load(&c)?;
    for name in &a[3..] {
        let mut l = Look::default();
        w.put_on(&mut l, w.presets.iter().find(|p| p.name == *name).ok_or_else(|| anyhow::anyhow!("no outfit {name}"))?);
        let (s, _) = scene(&c, &w, &l, 1024)?;
        let an = c.animation(movements(&c, &w, &l)[0].1)?;
        let r = Rest::new(&s.model);
        let cloud = Cloud::new(&s, Some((&an, &r)));
        for zoom in [1.0, 3.0] {
            for aa in [1, 2] {
                for dots in [false, true] {
                    let mut ms: Vec<f32> = (0..25).map(|i| {
                        let t = i as f32 * 0.09;
                        let begin = std::time::Instant::now();
                        let d = if dots { cloud.at(t, [0.0; 2]) } else { vec![] };
                        let p = an.pose(&s.model, &r, t);
                        std::hint::black_box(s.render_posed(cw, ch, &Camera { zoom, ..Default::default() }, aa, Some(&p), &d));
                        begin.elapsed().as_secs_f32() * 1000.0
                    }).collect();
                    ms.sort_by(f32::total_cmp);
                    println!("{name}, zoom {zoom}, {aa}x{aa} samples, particles {dots}: {:.1} ms, slowest {:.1}", ms[12], ms[24]);
                }
            }
        }
    }
    Ok(())
}
