//! The parts of eframe the program uses in a browser. The real one wants the thread of the page
//! for itself; there `src/sys/web.rs` does its work in a worker.
pub use {egui, egui_glow, glow};
