//! anim FOLDER check I/N        reads all animations (one shard)
//! anim FOLDER OUT KIND:ID:ANIM...  one row of six pictures per animation; ANIM may be "all"; a fourth number picks another look
use rsct::{anim::Rest, cache::Cache, cli, image2d::Img, raster::Camera, source::open_dir};
use std::collections::BTreeMap;
fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let c = Cache::new(open_dir(a[0].as_ref())?, None);
    if a[1] == "check" {
        let (i, n) = a[2].split_once('/').unwrap();
        let (i, n): (usize, usize) = (i.parse()?, n.parse()?);
        let (mut good, mut bones, mut bad) = (0, 0, BTreeMap::<String, (usize, u32)>::new());
        for id in c.animation_ids()?.into_iter().skip(i).step_by(n) {
            match c.animation(id) {
                Ok(x) => { good += 1; bones += x.is_skeletal() as usize }
                Err(e) => { let b = bad.entry(format!("{e:#}").replace(&id.to_string(), "N")).or_default(); b.0 += 1; b.1 = id }
            }
        }
        println!("{good} good, {bones} of them skeletal");
        bad.iter().take(12).for_each(|(e, n)| println!("  {n:?} {e}"));
        return Ok(());
    }
    if a[1] == "save" {
        // anim FOLDER save NAME KIND:ID:ANIM
        let p: Vec<&str> = a[3].split(':').collect();
        let s = c.scene(c.config_model(cli::kind(p[0])?, p[1].parse()?)?, 256);
        let (rest, an) = (Rest::new(&s.model), c.animation(p[2].parse()?)?);
        std::fs::write(format!("{}.glb", a[2]), rsct::export::glb_moving(&s, Some((&an, "test")))?)?;
        std::fs::write(format!("{}.gif", a[2]), rsct::export::gif(&s, Some((&an, &rest)), &Camera::default(), Default::default(), [30, 30, 30], &Default::default(), true, &Default::default())?)?;
        std::fs::write(format!("{}.stl", a[2]), rsct::export::stl(&s.model, None)?)?;
        // Where every corner should be at some moments, to compare with the file.
        let mut o = vec![];
        for i in 0..5 {
            for (p, _) in an.pose(&s.model, &rest, (an.length * i as f32 / 5.0 * 25.0).round() / 25.0) { p.iter().for_each(|x| o.extend(x.to_le_bytes())) }
        }
        std::fs::write(format!("{}.pose", a[2]), o)?;
        let t = std::time::Instant::now();
        for i in 0..20 { s.render_posed(1050, 520, &Camera::default(), 1, Some(&an.pose(&s.model, &rest, i as f32 * 0.03)), &[]); }
        eprintln!("one frame of the large view: {:.1} ms", t.elapsed().as_secs_f32() * 50.0);
        println!("{} {}", an.length, s.model.verts.len());
        return Ok(());
    }
    const S: usize = 220;
    let mut rows = vec![];
    for x in &a[2..] {
        let p: Vec<&str> = x.split(':').collect();
        let (k, id) = (cli::kind(p[0])?, p[1].parse()?);
        let own = c.own_animations(k, id);
        println!("{x}: {own:?} looks {:?}", c.looks(k, id).iter().map(|l| &l.0).collect::<Vec<_>>());
        let list = if p[2] == "all" { own.iter().take(3).map(|x| x.1).collect() } else { vec![p[2].parse()?] };
        let m = match p.get(3) { Some(l) => c.look_model(k, id, &c.looks(k, id)[l.parse::<usize>()?].1)?, None => c.config_model(k, id)? };
        let s = c.scene(m, 256);
        let rest = Rest::new(&s.model);
        for an in list {
            let t = std::time::Instant::now();
            let an = c.animation(an)?;
            println!("  {} {:.2} s, skeletal {}, fits {}, skeleton {}, loaded in {:?}", an.id, an.length, an.is_skeletal(), an.fits(&s.model), an.skeleton, t.elapsed());
            let cam = Camera { zoom: 0.8, ..Default::default() };
            rows.push((0..6).map(|i| if i == 0 { s.render(S, S, &cam, 2) } else { s.render_posed(S, S, &cam, 2, Some(&an.pose(&s.model, &rest, an.length * (i - 1) as f32 / 5.0)), &[]) }).collect::<Vec<_>>());
        }
    }
    let mut out = Img::new(S * 6, S * rows.len());
    for (y, r) in rows.iter().enumerate() {
        for (x, i) in r.iter().enumerate() {
            for l in 0..S {
                let at = ((y * S + l) * out.w + x * S) * 4;
                out.px[at..at + S * 4].copy_from_slice(&i.px[l * S * 4..(l + 1) * S * 4]);
            }
        }
    }
    out.px.chunks_mut(4).for_each(|p| { let k = p[3] as u32; for c in 0..3 { p[c] = ((p[c] as u32 * k + 60 * (255 - k)) / 255) as u8 } p[3] = 255 });
    Ok(std::fs::write(&a[1], out.png()?)?)
}
