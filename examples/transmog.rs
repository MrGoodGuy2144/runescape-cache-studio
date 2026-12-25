//! transmog FOLDER OUT.png ITEM[:FORM]...   eight pictures of each; "all" checks every form instead
use rsct::{anim::{Motion, Rest}, cache::Cache, image2d::Img, raster::Camera, source::open_dir, transmog};
fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let c = Cache::new(open_dir(a[0].as_ref())?, None);
    let list = transmog::all(&c)?;
    if a[2] == "all" {
        let (mut good, mut forms) = (0, 0);
        for t in &list {
            if t.things.is_empty() { println!("nothing for {} {:?}", t.item, c.internal("item", t.item)); }
            for f in 0..t.things.len() {
                forms += 1;
                match transmog::show(&c, t, f, f % 2, 16) {
                    Ok((s, w)) => { good += 1; assert_eq!(w.pose(&s.model, &Rest::new(&s.model), 1.0).len(), s.model.verts.len()) }
                    Err(e) => println!("{} form {f} {:?}: {e:#}", t.item, t.things[f]),
                }
            }
        }
        println!("{} items, {good} of {forms} forms work", list.len());
        return Ok(());
    }
    const S: usize = 190;
    const N: usize = 8;
    let mut out = Img::new(S * N, S * (a.len() - 2));
    for (y, x) in a[2..].iter().enumerate() {
        let (i, f) = x.split_once(':').unwrap_or((x, "0"));
        let t = list.iter().find(|t| t.item.to_string() == i).unwrap();
        let (s, w) = transmog::show(&c, t, f.parse()?, 0, 256)?;
        println!("{x} {} {:?} length {:.2} marks {:?}", c.internal("item", t.item).unwrap_or_default(), t.things[0], w.length(), w.marks);
        let rest = Rest::new(&s.model);
        let [b, m, e] = w.marks;
        for n in 0..N {
            let t = match n { 0 => 0.5, 1..=4 => b + (m - b) * (n as f32 / 4.5), 5 => m + 0.1, 6 => (m + e) / 2.0, _ => e + (w.length() - e) * 0.5 - 0.01 };
            let i = s.render_posed(S, S, &Camera { zoom: 0.85, ..Default::default() }, 2, Some(&w.pose(&s.model, &rest, t)), &[]);
            for l in 0..S { let at = ((y * S + l) * out.w + n * S) * 4; out.px[at..at + S * 4].copy_from_slice(&i.px[l * S * 4..(l + 1) * S * 4]); }
        }
    }
    out.px.chunks_mut(4).for_each(|p| { let k = p[3] as u32; for c in 0..3 { p[c] = ((p[c] as u32 * k + 60 * (255 - k)) / 255) as u8 } p[3] = 255 });
    Ok(std::fs::write(&a[1], out.png()?)?)
}
