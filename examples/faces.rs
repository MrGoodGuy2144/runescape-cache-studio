//! Close pictures of NPC heads, at rest and while they move: `CACHE OUT.png [size=N] [anim=N] [yaw=N] [at=x,y,z,radius] [head] [loose] NPC...`
use rsct::{anim::Rest, cache::{Cache, Kind}, image2d::Img, raster::Camera, source::open_dir};
fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let c = Cache::new(open_dir(a[0].as_ref())?, None);
    let opt = |k: &str| a.iter().find_map(|x| x.strip_prefix(k).map(str::to_string));
    let n: usize = opt("size=").map_or(230, |s| s.parse().unwrap());
    let yaw: Option<f32> = opt("yaw=").map(|s| s.parse().unwrap());
    let cols = 6;
    let mut rows = vec![];
    for id in a[2..].iter().filter_map(|x| x.parse::<u32>().ok()) {
        let head = a.iter().any(|x| x == "head");
        let m = if head { let Some(l) = c.looks(Kind::Npc, id).into_iter().find(|l| l.0 == "Chat head") else { println!("{id} has no head"); continue }; c.look_model(Kind::Npc, id, &l.1)? } else { c.config_model(Kind::Npc, id)? };
        let m = if a.iter().any(|x| x == "loose") {
            // Every part keeps its own groups.
            let mut o = rsct::model::Model::default();
            let cfg = c.config(Kind::Npc, id)?;
            for i in cfg["models"].as_array().unwrap() {
                let x = c.model(i.as_u64().unwrap() as u32)?;
                let first = o.verts.len() as u32;
                o.verts.extend(x.verts);
                o.parts.extend(x.parts.into_iter().map(|mut p| { p.index.iter_mut().for_each(|i| *i += first); p }));
            }
            let by: std::collections::HashMap<_, _> = o.verts.iter().zip(&m.verts).map(|(a, b)| (a.hsl, b.hsl)).collect();
            o.verts.iter_mut().for_each(|v| v.hsl = by[&v.hsl]);
            o
        } else { m };
        let own = c.own_animations(Kind::Npc, id);
        let an = c.animation(opt("anim=").map_or(own.first().map_or(808, |o| o.1), |s| s.parse().unwrap()))?;
        let s = c.scene(m, 256);
        let rest = Rest::new(&s.model);
        let (lo, hi) = s.model.bounds();
        // The head: upper part that is furthest in front (models face -z).
        let tall = hi[1] - lo[1];
        let deep = hi[2] - lo[2];
        let (at, r) = if let Some(p) = opt("at=") { let v: Vec<f32> = p.split(',').map(|x| x.parse().unwrap()).collect(); ([v[0], v[1], v[2]], v[3]) }
            else if head { (std::array::from_fn(|i| (lo[i] + hi[i]) / 2.0), tall * 0.55) }
            else if deep > tall * 1.1 { let front: Vec<_> = s.model.verts.iter().filter(|v| v.pos[2] < lo[2] + deep * 0.25 && v.pos[0].abs() < 80.0).collect(); let y = front.iter().map(|v| v.pos[1]).sum::<f32>() / front.len().max(1) as f32; ([0.0, y, lo[2] + deep * 0.15], deep * 0.3) }
            else { ([0.0, hi[1] - tall * 0.13, -20.0], tall * 0.2) };
        println!("{id} {} skeletal {} skeleton {} at {at:?} {r}", c.config(Kind::Npc, id)?.get("name").map(|v| v.to_string()).unwrap_or_default(), an.is_skeletal(), an.skeleton);
        let s2 = { let mut x = c.scene(s.model.clone(), 256); x.centre = at; x.radius = r; x };
        let cam = |y: f32| Camera { yaw: yaw.unwrap_or(y), pitch: 0.05, zoom: 1.0, ..Default::default() };
        rows.push((0..cols).map(|i| {
            let y = if i % 2 == 0 { 1.5 } else { 0.6 };
            if i < 2 { s2.render(n, n, &cam(y), 2) } else {
                // Follow the head with the camera: middle of what is near it at rest.
                let p = an.pose(&s.model, &rest, an.length * (i / 2) as f32 / 3.0);
                let near: Vec<usize> = (0..p.len()).filter(|k| (0..3).map(|x| (s.model.verts[*k].pos[x] - at[x]).powi(2)).sum::<f32>().sqrt() < r).collect();
                let by: [f32; 3] = std::array::from_fn(|x| near.iter().map(|k| p[*k].0[x] - s.model.verts[*k].pos[x]).sum::<f32>() / near.len().max(1) as f32);
                let mut s3 = s2.with(s.model.clone(), std::array::from_fn(|x| at[x] + by[x]), r);
                s3.floor = lo[1];
                s3.render_posed(n, n, &cam(y), 2, Some(&p), &[])
            }
        }).collect::<Vec<_>>());
    }
    let mut out = Img::new(n * cols, n * rows.len());
    for (y, r) in rows.iter().enumerate() {
        for (x, i) in r.iter().enumerate() {
            for l in 0..n {
                let at = ((y * n + l) * out.w + x * n) * 4;
                out.px[at..at + n * 4].copy_from_slice(&i.px[l * n * 4..(l + 1) * n * 4]);
            }
        }
    }
    out.px.chunks_mut(4).for_each(|p| { let k = p[3] as u32; for c in 0..3 { p[c] = ((p[c] as u32 * k + 110 * (255 - k)) / 255) as u8 } p[3] = 255 });
    Ok(std::fs::write(&a[1], out.png()?)?)
}
