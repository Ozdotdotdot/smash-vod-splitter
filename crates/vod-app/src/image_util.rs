use gpui::{RenderImage, Window};
use image::{Frame, RgbaImage};
use smallvec::smallvec;
use std::collections::HashMap;
use std::sync::Arc;
use vod_core::types::BgraFrame;

/// Converts a raw FFmpeg BGRA frame directly into a GPUI `RenderImage` with zero pixel swizzle.
pub fn bgra_to_render_image(frame: &BgraFrame) -> Option<Arc<RenderImage>> {
    let img = RgbaImage::from_raw(frame.width, frame.height, frame.bgra.clone())?;
    let f = Frame::new(img);
    Some(Arc::new(RenderImage::new(smallvec![f])))
}

/// Manages GPU-backed `RenderImage` textures and guarantees every replaced or evicted
/// image is released via `window.drop_image(...)` so VRAM never grows during playback.
#[derive(Default)]
pub struct TexturePool {
    current_video: Option<Arc<RenderImage>>,
    thumbs: HashMap<String, Arc<RenderImage>>,
    edge_frames: Vec<Option<Arc<RenderImage>>>,
    garbage: Vec<Arc<RenderImage>>,
}

impl TexturePool {
    pub fn set_video_frame(&mut self, img: Arc<RenderImage>) {
        if let Some(old) = self.current_video.replace(img) {
            self.garbage.push(old);
        }
    }

    pub fn video_frame(&self) -> Option<Arc<RenderImage>> {
        self.current_video.clone()
    }

    pub fn set_thumb(&mut self, key: String, img: Arc<RenderImage>) {
        if let Some(old) = self.thumbs.insert(key, img) {
            self.garbage.push(old);
        }
    }

    pub fn get_thumb(&self, key: &str) -> Option<Arc<RenderImage>> {
        self.thumbs.get(key).cloned()
    }

    pub fn set_edge_frames(&mut self, frames: Vec<Option<Arc<RenderImage>>>) {
        for old in self.edge_frames.drain(..).flatten() {
            self.garbage.push(old);
        }
        self.edge_frames = frames;
    }

    pub fn edge_frame(&self, idx: usize) -> Option<Arc<RenderImage>> {
        self.edge_frames.get(idx).and_then(|o| o.clone())
    }

    pub fn clear_all(&mut self) {
        if let Some(old) = self.current_video.take() {
            self.garbage.push(old);
        }
        for (_, old) in self.thumbs.drain() {
            self.garbage.push(old);
        }
        for old in self.edge_frames.drain(..).flatten() {
            self.garbage.push(old);
        }
    }

    /// Must be called inside `render(window, cx)` to free stale GPU atlas tiles.
    pub fn flush_garbage(&mut self, window: &mut Window) {
        for img in self.garbage.drain(..) {
            let _ = window.drop_image(img);
        }
    }
}
