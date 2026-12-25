//! Prints configs as JSON: `show FOLDER KIND:ID...`
use rsct::{cache::*, source::*};
fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let c = Cache::new(open_dir(a[1].as_ref())?, None);
    for x in &a[2..] {
        let (k, id) = x.split_once(':').unwrap();
        let k = *Kind::ALL.iter().find(|y| y.key() == k).unwrap();
        println!("{x} {}", serde_json::to_string(&c.readable(k, c.config(k, id.parse()?)?))?);
    }
    Ok(())
}
