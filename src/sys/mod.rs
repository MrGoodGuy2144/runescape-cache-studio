//! What differs between a computer and a browser. On a computer these are the ones of `std`.
#[cfg(target_arch = "wasm32")]
pub mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{Instant, SystemTime, UNIX_EPOCH, pid, thread};

#[cfg(not(target_arch = "wasm32"))]
pub use std::{
    process::id as pid,
    thread,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// This is the website.
pub const WEB: bool = cfg!(target_arch = "wasm32");

/// Where missing files are downloaded from.
pub const FROM: &str = if WEB { "the OpenRS2 Archive" } else { "Jagex" };

/// Threads for rayon. In a browser it cannot start its own.
pub fn pool(b: rayon::ThreadPoolBuilder) -> Result<rayon::ThreadPool, rayon::ThreadPoolBuildError> {
    #[cfg(target_arch = "wasm32")]
    return b.spawn_handler(web::for_rayon).build();
    #[cfg(not(target_arch = "wasm32"))]
    b.build()
}

/// System file dialogs. A browser saves without one, and lets nobody look for folders by itself.
pub mod dialog {
    use std::path::PathBuf;
    #[cfg(not(target_arch = "wasm32"))]
    mod imp {
        use super::PathBuf;
        pub fn folder() -> Option<PathBuf> {
            rfd::FileDialog::new().pick_folder()
        }
        fn with(filter: Option<(&str, &str)>) -> rfd::FileDialog {
            filter.map_or(rfd::FileDialog::new(), |(n, e)| rfd::FileDialog::new().add_filter(n, &[e]))
        }
        pub fn save(name: &str, filter: Option<(&str, &str)>) -> Option<PathBuf> {
            with(filter).set_file_name(name).save_file()
        }
        pub fn open(filter: Option<(&str, &str)>) -> Option<PathBuf> {
            with(filter).pick_file()
        }
        pub fn open_many(filter: Option<(&str, &str)>) -> Option<Vec<PathBuf>> {
            with(filter).pick_files()
        }
    }
    #[cfg(target_arch = "wasm32")]
    mod imp {
        use super::PathBuf;
        /// The answer comes later, through `App::picked`.
        pub fn folder() -> Option<PathBuf> {
            crate::sys::web::ask_folder();
            None
        }
        pub fn save(name: &str, _: Option<(&str, &str)>) -> Option<PathBuf> {
            Some(name.into())
        }
        pub fn open(_: Option<(&str, &str)>) -> Option<PathBuf> {
            None
        }
        pub fn open_many(_: Option<(&str, &str)>) -> Option<Vec<PathBuf>> {
            None
        }
    }
    pub use imp::*;
}

/// Writes a file the user asked for, which is a download in a browser.
pub fn save(path: &std::path::Path, data: &[u8]) -> anyhow::Result<()> {
    #[cfg(target_arch = "wasm32")]
    {
        web::download(&path.to_string_lossy(), data);
        Ok(())
    }
    #[cfg(not(target_arch = "wasm32"))]
    crate::source::write_file(path, data)
}

/// Something for those who look for errors: on the terminal, or in the console of the browser.
pub fn complain(text: &str) {
    #[cfg(target_arch = "wasm32")]
    web::log(text);
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("{text}");
}
