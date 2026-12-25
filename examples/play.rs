//! Plays a sound silently and checks that the position moves: play FOLDER INDEX ID
use rsct::{audio::Player, cache::Cache, source::open_dir};
use std::{sync::Arc, thread::sleep, time::Duration};
fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let c = Cache::new(open_dir(a[1].as_ref())?, None);
    let pcm = c.sound(a[2].parse()?, a[3].parse()?)?;
    let mut p = Player::default();
    p.set_volume(0.0);
    p.play(Arc::new(pcm))?;
    sleep(Duration::from_millis(700));
    let one = p.position();
    p.set_playing(false)?;
    sleep(Duration::from_millis(200));
    let paused = p.position();
    sleep(Duration::from_millis(200));
    let still = p.position();
    p.seek((p.length() - 0.4).max(0.0));
    p.set_playing(true)?;
    sleep(Duration::from_millis(1000));
    println!("length {:.2} after 0.7 s: {one:.2}, paused {paused:.2} = {still:.2}, ended: {}", p.length(), p.take_ended());
    Ok(())
}
