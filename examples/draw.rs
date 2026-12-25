//! Draws configs to PNG: `draw FOLDER OUT KIND:ID...`
use rsct::{cache::*, raster::Camera, source::*};
fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let c = Cache::new(open_dir(a[1].as_ref())?, None);
    let n = a.len() - 3;
    let (cols, s) = (4usize, 300usize);
    let mut sheet = rsct::image2d::Img::new(cols * s, n.div_ceil(cols) * s);
    for (i, x) in a[3..].iter().enumerate() {
        let (k, id) = x.split_once(':').unwrap();
        let m = match (|| anyhow::Ok(match Kind::ALL.iter().find(|y| y.key() == k) { Some(k) => c.config_model(*k, id.parse()?)?, None => c.model(id.parse()?)? }))() { Ok(m) => m, Err(e) => { println!("{x}: {e:#}"); continue } };
        let cam = match (k == "items").then(|| c.icon_angles(id.parse().unwrap())).flatten() { Some(a) => Camera { pitch: a[0], yaw: a[1], roll: a[2], ..Default::default() }, None => Camera::default() };
        let t = std::time::Instant::now();
        let sc = c.scene(m, 512);
        let t1 = t.elapsed();
        let t = std::time::Instant::now();
        let im = sc.render(s, s, &cam, 2);
        println!("{x}: {} triangles, load {t1:.1?}, draw {:.1?}, bounds {:?}, mats {:?}", sc.model.triangles(), t.elapsed(), sc.model.bounds(), sc.surfaces.iter().map(|(m, s)| (*m, s.material.tinted, s.material.alpha, s.texture.as_ref().map(|t| t.0[0].w))).collect::<Vec<_>>());
        for y in 0..s { for xx in 0..s {
            let p = &im.px[(y * s + xx) * 4..][..4];
            let o = ((y + i / cols * s) * cols * s + xx + i % cols * s) * 4;
            for q in 0..3 { sheet.px[o + q] = ((p[q] as u32 * p[3] as u32 + 40 * (255 - p[3] as u32)) / 255) as u8 }
            sheet.px[o + 3] = 255;
        } }
    }
    std::fs::write(&a[2], sheet.png()?)?;
    Ok(())
}
