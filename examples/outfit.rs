//! Pictures of outfits: `CACHE list`, `CACHE check` or `CACHE OUT.png NAME...` (a name with * at the end is a woman).
use rsct::{cache::Cache, image2d::Img, outfit::*, raster::Camera, source::open_dir};
fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let c = Cache::new(open_dir(a[0].as_ref())?, None);
    let t = std::time::Instant::now();
    let w = Wardrobe::load(&c)?;
    if a[1] == "list" {
        println!("{} pieces, {} outfits in {:.2} s", w.pieces.len(), w.presets.len(), t.elapsed().as_secs_f64());
        for g in GROUPS {
            let v: Vec<_> = w.presets.iter().filter(|p| p.group == g).collect();
            println!("\n## {g}: {}", v.len());
            println!("{}", v.iter().map(|p| format!("{} [{}]", p.name, p.items[0].len())).collect::<Vec<_>>().join(", "));
        }
        return Ok(());
    }
    if a[1] == "check" {
        use rayon::prelude::*;
        let bad: Vec<String> = w.presets.par_iter().flat_map_iter(|p| [false, true].map(|woman| (p, woman))).filter_map(|(p, woman)| {
            let mut l = Look { woman, ..Default::default() };
            w.put_on(&mut l, p);
            let lost = p.items[woman as usize].len() - l.worn.len();
            match model(&c, &w, &l) {
                Ok((_, m)) if m.is_empty() && lost == 0 => None,
                Ok((_, m)) => Some(format!("{} ({}): missing {m:?}, {lost} do not go together", p.name, p.group)),
                Err(e) => Some(format!("{}: {e:#}", p.name)),
            }
        }).collect();
        println!("{} outfits for man and woman, {} with something missing", w.presets.len(), bad.len());
        bad.iter().take(40).for_each(|b| println!("  {b}"));
        return Ok(());
    }
    let n = a.len() - 2;
    let (cols, cw, ch) = (n.min(7), 260, 380);
    let mut out = Img::new(cols * cw, n.div_ceil(cols) * ch);
    for (i, name) in a[2..].iter().enumerate() {
        let mut l = Look { woman: name.ends_with('*'), ..Default::default() };
        match w.presets.iter().find(|p| p.name.eq_ignore_ascii_case(name.trim_end_matches('*'))) {
            Some(p) => w.put_on(&mut l, p),
            None => println!("{name}: no such outfit, plain"),
        }
        let (s, missing) = scene(&c, &w, &l, 512)?;
        if !missing.is_empty() {
            println!("{name}: missing {missing:?}");
        }
        let anim = c.animation(movements(&c, &w, &l)[0].1)?;
        let rest = rsct::anim::Rest::new(&s.model);
        let p = anim.pose(&s.model, &rest, 0.3);
        let img = s.render_posed(cw, ch, &Camera { zoom: 1.35, ..Default::default() }, 2, Some(&p), &[]);
        for y in 0..ch {
            for x in 0..cw {
                let (f, t) = ((y * cw + x) * 4, (((i / cols) * ch + y) * out.w + (i % cols) * cw + x) * 4);
                let k = img.px[f + 3] as u32;
                for q in 0..3 {
                    out.px[t + q] = ((img.px[f + q] as u32 * k + 60 * (255 - k)) / 255) as u8;
                }
                out.px[t + 3] = 255;
            }
        }
    }
    std::fs::write(&a[1], out.png()?)?;
    Ok(())
}
