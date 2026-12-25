// No console window next to the program on Windows; output to an existing console still works.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
use clap::Parser;
use rsct::{cli, gui};

#[cfg(windows)]
fn attach_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(id: u32) -> i32;
    }
    unsafe { AttachConsole(u32::MAX) };
}
#[cfg(not(windows))]
fn attach_console() {}

fn main() -> anyhow::Result<()> {
    attach_console();
    let a = cli::Args::parse();
    match a.command {
        None => gui::run(a.cache, a.live),
        Some(cli::Command::Shot { page, out, find, width, height, light, large, click, ground, sky, grid, star }) => {
            let o = gui::shot::Shot { page, find, size: [width, height], cache: a.cache, light, large, click, around: [ground, sky], grid, star };
            rsct::source::write_file(&out, &gui::shot::shoot(&o)?.png()?)
        }
        Some(_) => cli::run(a),
    }
}
