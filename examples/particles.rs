//! Particles of things: `CACHE check` or `CACHE OUT.png KIND=NUMBER[,TIME[,ZOOM]]...` (item, npc, object, effect, model).
use rayon::prelude::*;
use rsct::{cache::{Cache, Kind}, core::idx, image2d::Img, particles::{Cloud, Source}, raster::Camera, source::open_dir};
fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let c = Cache::new(open_dir(a[0].as_ref())?, None);
    if a[1] == "check" {
        let old = c.entries(idx::PARTICLES, 0)?.iter().map(|x| x.0).collect::<Vec<_>>();
        let new = c.table(idx::VFX)?.files.keys().map(|k| k | 0x8000).collect::<Vec<_>>();
        for (name, all) in [("old", old), ("new", new)] {
            let bad: Vec<String> = all.par_iter().filter_map(|k| Source::load(&c, *k).err().map(|e| format!("{k}: {e:#}"))).collect();
            println!("{name}: {} of {} read; {:?}", all.len() - bad.len(), all.len(), bad.iter().take(5).collect::<Vec<_>>());
        }
        return Ok(());
    }
    let (w, h) = (420, 420);
    let mut out = Img::new(w * (a.len() - 2).min(4), h * (a.len() - 2).div_ceil(4));
    for (n, x) in a[2..].iter().enumerate() {
        let (kind, rest) = x.split_once('=').unwrap();
        let v: Vec<f32> = rest.split(',').map(|v| v.parse().unwrap()).collect();
        let id = v[0] as u32;
        let m = match kind {
            "item" => c.worn_model(id, false)?,
            "npc" => c.config_model(Kind::Npc, id)?,
            "object" => c.config_model(Kind::Object, id)?,
            "effect" => c.config_model(Kind::Effect, id)?,
            _ => c.model(id)?,
        };
        let s = c.scene(m, 256);
        let begin = std::time::Instant::now();
        let dots = Cloud::new(&s, None).at(v.get(1).copied().unwrap_or(1.0), [0.0; 2]);
        println!("{x}: {} sources, {} particles, {:.1} ms", s.model.emitters.len(), dots.len(), begin.elapsed().as_secs_f32() * 1000.0);
        let i = s.render_posed(w, h, &Camera { zoom: v.get(2).copied().unwrap_or(0.8), yaw: v.get(3).copied().unwrap_or(0.45), ..Default::default() }, 2, None, &dots);
        for y in 0..h {
            for x in 0..w {
                let (f, t) = ((y * w + x) * 4, (((n / 4) * h + y) * out.w + (n % 4) * w + x) * 4);
                let k = i.px[f + 3] as u32;
                (0..3).for_each(|z| out.px[t + z] = ((i.px[f + z] as u32 * k + 40 * (255 - k)) / 255) as u8);
                out.px[t + 3] = 255;
            }
        }
    }
    std::fs::write(&a[1], out.png()?)?;
    Ok(())
}
