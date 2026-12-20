//! Derived images: resized, lossy WebP (with alpha when the source has it).
//!
//! Each variant is keyed by the source's hash, the width and the quality, and kept in the cache
//! folder, so it is encoded once and every later build only reads it back.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use image::GenericImageView;

pub struct Images {
    cache: PathBuf,
    /// URL path -> bytes, collected for the build output.
    pub files: Mutex<Vec<(String, Vec<u8>)>>,
}

#[derive(Debug, Clone)]
pub struct Source {
    pub stem: String,
    pub bytes: std::sync::Arc<Vec<u8>>,
    pub key: String,
    pub width: u32,
    pub height: u32,
}

impl Images {
    pub fn new(cache: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&cache);
        Images { cache, files: Mutex::new(Vec::new()) }
    }

    /// Read a source image's header only (size), not its pixels.
    pub fn source(&self, path: &Path) -> Option<Source> {
        let bytes = std::fs::read(path).ok()?;
        let (width, height) = image::ImageReader::new(std::io::Cursor::new(&bytes))
            .with_guessed_format()
            .ok()?
            .into_dimensions()
            .ok()?;
        let name = path.file_name()?.to_string_lossy();
        let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(&name).to_string();
        Some(Source { stem, key: blake3::hash(&bytes).to_hex()[..10].to_string(), bytes: bytes.into(), width, height })
    }

    /// A WebP of `src` at `width` px wide (never upscaled). Returns its URL.
    pub fn variant(&self, src: &Source, width: u32, quality: f32) -> Option<String> {
        let w = width.min(src.width);
        let name = format!("{}.{}-{w}q{}.webp", src.stem, src.key, quality as u32);
        let cached = self.cache.join(&name);
        let bytes = match std::fs::read(&cached) {
            Ok(b) => b,
            Err(_) => {
                let img = image::load_from_memory(&src.bytes).ok()?;
                let h = ((src.height as u64 * w as u64) / src.width as u64).max(1) as u32;
                let img = if w < src.width { img.resize_exact(w, h, image::imageops::FilterType::Lanczos3) } else { img };
                let encoded = if img.color().has_alpha() {
                    let rgba = img.to_rgba8();
                    webp::Encoder::from_rgba(&rgba, rgba.width(), rgba.height()).encode(quality).to_vec()
                } else {
                    let rgb = img.to_rgb8();
                    webp::Encoder::from_rgb(&rgb, rgb.width(), rgb.height()).encode(quality).to_vec()
                };
                let _ = std::fs::write(&cached, &encoded);
                let _ = img.dimensions();
                encoded
            }
        };
        let url = format!("/assets/img/{name}");
        self.files.lock().unwrap().push((url.clone(), bytes));
        Some(url)
    }

    /// `srcset` for a set of widths, plus the URL of the largest one (for `src`).
    pub fn srcset(&self, src: &Source, widths: &[u32], quality: f32) -> Option<(String, String)> {
        let mut parts = Vec::new();
        let mut last = String::new();
        let mut seen = std::collections::HashSet::new();
        for &w in widths {
            let w = w.min(src.width);
            if !seen.insert(w) {
                continue;
            }
            last = self.variant(src, w, quality)?;
            parts.push(format!("{last} {w}w"));
        }
        Some((parts.join(", "), last))
    }
}
