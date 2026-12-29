pub mod detect;
pub mod export;
pub mod ffmpeg;
pub mod matroska;
pub mod model;
pub mod ocr;
pub mod player;
pub mod scan;
pub mod startgg;
pub mod store;
pub mod types;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
