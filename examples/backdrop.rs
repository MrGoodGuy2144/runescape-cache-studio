//! backdrop FOLDER list | check | sky OUT.png FIRST | ground OUT.png FIRST    contact sheets of 40
use rsct::{backdrop::*, cache::{Cache, Kind}, image2d::Img, raster::Camera, source::open_dir};
fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let c = Cache::new(open_dir(a[0].as_ref())?, None);
    let (g, s) = (grounds(&c)?, skies(&c)?);
    if a[1] == "list" {
        g.iter().for_each(|g| println!("ground {g:?}"));
        s.iter().for_each(|s| println!("sky {s:?} {:?}", c.model(s.model).map(|m| m.bounds())));
        return Ok(());
    }
    if a[1] == "check" {
        let bad = |what: &str, e: Option<anyhow::Error>| e.map(|e| println!("{what}: {e:#}")).is_some() as usize;
        let n: usize = g.iter().map(|g| bad(&g.name, Floor::ground(&c, g).err())).sum();
        println!("{} grounds, {n} fail", g.len());
        let n: usize = s.iter().map(|s| bad(&s.name, Sky::dome(&c, s.model, 64).err())).sum();
        println!("{} skies, {n} fail", s.len());
        let t = std::time::Instant::now();
        Sky::dome(&c, s[s.len() / 2].model, 1024)?;
        println!("one in full size: {:.2?}", t.elapsed());
        return Ok(());
    }
    let (first, w, h) = (a[3].parse::<usize>()?, 240, 160);
    let mut man = c.scene(c.config_model(Kind::Npc, 1)?, 256);
    man.floor = 0.0;
    let grass = g.iter().find(|g| g.name.to_lowercase().contains("2019 grass full var"));
    let mut o = Img::new(w * 8, h * 5);
    for k in 0..40 {
        let b = if a[1] == "sky" {
            let Some(x) = s.get(first + k) else { break };
            println!("{k} {} {}", x.name, x.model);
            Backdrop { sky: Some(Sky::dome(&c, x.model, 512)?.into()), floor: grass.filter(|_| k % 2 == 1).map(|g| Floor::ground(&c, g)).transpose()?.map(Into::into), grid: false }
        } else {
            let Some(x) = g.get(first + k) else { break };
            println!("{k} {x:?}");
            Backdrop { sky: None, floor: Some(Floor::ground(&c, x)?.into()), grid: false }
        };
        let cam = Camera { zoom: 0.8, pitch: if a[1] == "sky" { 0.1 } else { 0.35 }, ..Default::default() };
        let mut i = man.render(w - 4, h - 4, &cam, 1);
        b.paint(&mut i, &man, &cam);
        for y in 0..i.h { let at = ((k / 8 * h + y) * o.w + k % 8 * w) * 4; o.px[at..at + i.w * 4].copy_from_slice(&i.px[y * i.w * 4..(y + 1) * i.w * 4]); }
    }
    Ok(std::fs::write(&a[2], o.png()?)?)
}
