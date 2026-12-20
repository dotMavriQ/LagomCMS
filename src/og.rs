//! /og/<post>.png: the picture shown when a link to a post is shared.
//!
//!     ┌────────────────────────────────────────────┐
//!     │ // productivity                            │
//!     │                                  ┌───────┐ │
//!     │ Cognitive Load                   │ cover │ │
//!     │ Theory                           │  art  │ │
//!     │                                  └───────┘ │
//!     │ ────────────────────────────────────────── │
//!     │ ADA LOVELACE                  example.com  │
//!     └────────────────────────────────────────────┘
//!
//! 1200 by 630, the size every network asks for. The cover sits to the right of the title
//! in the same ink as the text; a post without one gives the title the whole width.
//!
//! The letters come from font files in the theme (`og/*.ttf`), so a server with no fonts
//! installed draws exactly the same card. Each card is made once per title, tag, cover and
//! theme, and kept in the cache.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use base64::Engine;

const WIDTH: u32 = 1200;
const HEIGHT: u32 = 630;
const LEFT: f32 = 112.0;
const RIGHT: f32 = 1088.0;
const TITLE_TOP: f32 = 176.0;
const TITLE_BOTTOM: f32 = 440.0;
const ART: u32 = 300;
const ART_GAP: f32 = 48.0;
/// Every character of a monospaced font is the same width: 0.6 of its size.
const ADVANCE: f32 = 0.6;
const LINE_HEIGHT: f32 = 1.14;

pub struct Card<'a> {
    pub title: &'a str,
    pub kicker: &'a str,
    pub author: &'a str,
    pub host: &'a str,
    /// The cover file: ink on a transparent background.
    pub art: Option<&'a Path>,
}

#[derive(Clone)]
pub struct Style {
    bg: String,
    fg: String,
    fonts: Arc<usvg::FontdbResolver>,
    stamp: String,
}

impl Style {
    /// The theme's fonts and colours. None when the theme ships no fonts for cards.
    pub fn load(theme: &Path, scheme: &str) -> Option<Style> {
        let dir = theme.join("og");
        let mut db = usvg::fontdb::Database::new();
        let mut stamp = blake3::Hasher::new();
        for f in ["JetBrainsMono-Regular.ttf", "JetBrainsMono-Bold.ttf"] {
            let bytes = std::fs::read(dir.join(f)).ok()?;
            stamp.update(&bytes);
            db.load_font_data(bytes);
        }
        let all: serde_json::Value = std::fs::read(dir.join("card.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        // card.json is either {"bg", "fg"} or one such pair per colour scheme.
        // No scheme chosen: the theme's first one.
        let first = std::fs::read(theme.join("theme.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).and_then(|m| m["schemes"][0].as_str().map(String::from)).unwrap_or_default();
        let colours = if all[scheme].is_object() {
            all[scheme].clone()
        } else if all[&first].is_object() {
            all[&first].clone()
        } else {
            all
        };
        let bg = colours["bg"].as_str().unwrap_or("#fbf1c7").to_string();
        let fg = colours["fg"].as_str().unwrap_or("#654735").to_string();
        stamp.update(bg.as_bytes());
        stamp.update(fg.as_bytes());
        stamp.update(b"card v1");
        Some(Style { bg, fg, fonts: Arc::new(usvg::FontdbResolver::new(move || db)), stamp: stamp.finalize().to_hex()[..16].to_string() })
    }
}

/// One card as PNG bytes, from the cache when it was made before.
pub fn card(style: &Style, cache: &Path, c: &Card) -> Option<Vec<u8>> {
    let art = c.art.and_then(|p| std::fs::read(p).ok());
    let mut key = blake3::Hasher::new();
    for part in [style.stamp.as_str(), c.title, c.kicker, c.author, c.host] {
        key.update(part.as_bytes());
        key.update(&[0]);
    }
    if let Some(a) = &art {
        key.update(a);
    }
    let key = key.finalize().to_hex();
    let file = cache.join("og").join(format!("{}.png", &key[..32]));
    if let Ok(b) = std::fs::read(&file) {
        return Some(b);
    }
    let png = draw(style, c, art.as_deref())?;
    let _ = std::fs::create_dir_all(file.parent()?);
    let tmp = file.with_extension(format!("tmp{}", std::process::id()));
    if std::fs::write(&tmp, &png).is_ok() {
        let _ = std::fs::rename(&tmp, &file);
    }
    Some(png)
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// "#fbf1c7" mixed with another colour, `amount` (0 to 1) of the other.
fn mix(a: &str, b: &str, amount: f32) -> String {
    let parts = |h: &str| [1, 3, 5].map(|i| u8::from_str_radix(h.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0) as f32);
    let (x, y) = (parts(a), parts(b));
    let c: Vec<String> = (0..3).map(|i| format!("{:02x}", (x[i] + (y[i] - x[i]) * amount).round() as u8)).collect();
    format!("#{}", c.concat())
}

/// Lines of at most `columns` characters, broken at spaces. None if a word cannot fit.
fn wrap(text: &str, columns: usize) -> Option<Vec<String>> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let n = word.chars().count();
        if n > columns {
            return None;
        }
        if !line.is_empty() && line.chars().count() + 1 + n > columns {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    Some(lines)
}

/// The largest size at which the title fits its box, and its lines at that size.
fn fit_title(text: &str, width: f32, height: f32) -> (f32, Vec<String>) {
    let mut size = 92.0;
    while size >= 36.0 {
        if let Some(lines) = wrap(text, (width / (size * ADVANCE)) as usize) {
            if lines.len() as f32 * size * LINE_HEIGHT <= height {
                return (size, lines);
            }
        }
        size -= 4.0;
    }
    // One enormous word: cut short rather than left off.
    let size = 36.0;
    let columns = (width / (size * ADVANCE)) as usize;
    let lines = wrap(text, columns).unwrap_or_else(|| vec![format!("{}…", text.chars().take(columns - 1).collect::<String>())]);
    (size, lines.into_iter().take((height / (size * LINE_HEIGHT)) as usize).collect())
}

/// The cover as a stencil: its shape, trimmed of empty margins, filled with the ink colour.
fn stencil(bytes: &[u8], fg: &str) -> Option<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if p[3] > 8 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    if x1 < x0 || y1 < y0 {
        return None;
    }
    let cropped = image::imageops::crop_imm(&img, x0, y0, x1 - x0 + 1, y1 - y0 + 1).to_image();
    let scale = ART as f32 / cropped.width().max(cropped.height()) as f32;
    let (nw, nh) = (((cropped.width() as f32 * scale).round() as u32).max(1), ((cropped.height() as f32 * scale).round() as u32).max(1));
    let small = image::imageops::resize(&cropped, nw, nh, image::imageops::FilterType::Lanczos3);
    let ink = |i: usize| u8::from_str_radix(&fg[1 + i * 2..3 + i * 2], 16).unwrap_or(0);
    let (r, g, b) = (ink(0), ink(1), ink(2));
    let out = image::RgbaImage::from_fn(nw, nh, |x, y| image::Rgba([r, g, b, small.get_pixel(x, y)[3]]));
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(out).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some((png, nw, nh))
}

fn draw(style: &Style, c: &Card, art: Option<&[u8]>) -> Option<Vec<u8>> {
    let (bg, fg) = (style.bg.as_str(), style.fg.as_str());
    let surface = mix(bg, "#ffffff", 0.35);
    let muted = mix(fg, bg, 0.3);
    let rules = mix(bg, fg, 0.07);
    let art = art.and_then(|a| stencil(a, fg));

    let title_width = RIGHT - LEFT - if art.is_some() { ART as f32 + ART_GAP } else { 0.0 };
    let (size, lines) = fit_title(c.title, title_width, TITLE_BOTTOM - TITLE_TOP);
    let line_height = size * LINE_HEIGHT;
    // Centred by eye: measured from the top of the capitals (0.73 of the size).
    let block = (lines.len() as f32 - 1.0) * line_height + size * 0.73;
    let first = TITLE_TOP + (TITLE_BOTTOM - TITLE_TOP - block) / 2.0 + size * 0.73;

    let mut svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{HEIGHT}" viewBox="0 0 {WIDTH} {HEIGHT}"><rect width="{WIDTH}" height="{HEIGHT}" fill="{bg}"/>"#);
    for i in 0..HEIGHT.div_ceil(6) {
        svg.push_str(&format!(r#"<rect y="{}" width="{WIDTH}" height="1" fill="{rules}"/>"#, i * 6));
    }
    svg.push_str(&format!(r#"<rect x="60" y="60" width="1104" height="534" fill="{fg}"/><rect x="48" y="48" width="1104" height="534" fill="{surface}" stroke="{fg}" stroke-width="3"/>"#));
    let text = |s: &str, x: f32, y: f32, size: f32, weight: u16, fill: &str, tracking: f32, anchor: &str| {
        format!(
            r#"<text x="{x}" y="{y}" font-family="JetBrains Mono" font-size="{size}" font-weight="{weight}" fill="{fill}" letter-spacing="{}" text-anchor="{anchor}">{}</text>"#,
            size * tracking / 1000.0,
            esc(s)
        )
    };
    if !c.kicker.is_empty() {
        svg.push_str(&text(&format!("// {}", c.kicker), LEFT, 136.0, 30.0, 400, &muted, 120.0, "start"));
    }
    for (i, l) in lines.iter().enumerate() {
        svg.push_str(&text(l, LEFT, first + i as f32 * line_height, size, 700, fg, 0.0, "start"));
    }
    svg.push_str(&format!(r#"<rect x="{LEFT}" y="463" width="{}" height="3" fill="{fg}"/>"#, RIGHT - LEFT));
    if !c.author.is_empty() {
        svg.push_str(&text(&c.author.to_uppercase(), LEFT, 516.0, 26.0, 700, fg, 200.0, "start"));
    }
    if !c.host.is_empty() {
        svg.push_str(&text(c.host, RIGHT, 516.0, 26.0, 400, &muted, 40.0, "end"));
    }
    if let Some((png, w, h)) = art {
        // Centred in its square, like `fit: contain`.
        let x = RIGHT - ART as f32 + (ART - w) as f32 / 2.0;
        let y = ((TITLE_TOP + (TITLE_BOTTOM - TITLE_TOP - ART as f32) / 2.0) - 8.0).round() + (ART - h) as f32 / 2.0;
        svg.push_str(&format!(
            r#"<image x="{x}" y="{y}" width="{w}" height="{h}" href="data:image/png;base64,{}"/>"#,
            base64::engine::general_purpose::STANDARD.encode(&png)
        ));
    }
    svg.push_str("</svg>");

    let opt = usvg::Options::default();
    let resolvers = usvg::Resolvers { font: style.fonts.as_ref(), ..usvg::Resolvers::default() };
    let tree = usvg::Tree::from_str(&svg, &opt, &resolvers).map_err(|e| eprintln!("share image for {:?}: {e}", c.title)).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(WIDTH, HEIGHT)?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    pixmap.encode_png().ok()
}

/// Shared between builds: each theme's fonts are loaded once per colour scheme.
pub fn style_for(theme: &Path, scheme: &str) -> Option<Style> {
    static STYLES: OnceLock<std::sync::Mutex<std::collections::HashMap<(std::path::PathBuf, String), Option<Style>>>> = OnceLock::new();
    let mut styles = STYLES.get_or_init(Default::default).lock().unwrap();
    styles.entry((theme.to_path_buf(), scheme.to_string())).or_insert_with(|| Style::load(theme, scheme)).clone()
}

impl Style {
    pub fn colours(&self) -> (&str, &str) {
        (&self.bg, &self.fg)
    }
}

/// A square icon: the letter on a rounded tile, as SVG.
pub fn icon_svg(letter: &str, bg: &str, fg: &str) -> String {
    let letter = esc(letter);
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512"><rect width="512" height="512" rx="112" fill="{fg}"/><text x="256" y="256" dy=".35em" text-anchor="middle" font-family="JetBrains Mono, ui-monospace, monospace" font-weight="700" font-size="300" fill="{bg}">{letter}</text></svg>"##
    )
}

/// The same icon as a PNG of `size` pixels, drawn with the theme's own font.
pub fn icon_png(style: &Style, letter: &str, size: u32) -> Option<Vec<u8>> {
    let svg = icon_svg(letter, &style.bg, &style.fg);
    let opt = usvg::Options::default();
    let resolvers = usvg::Resolvers { font: style.fonts.as_ref(), ..usvg::Resolvers::default() };
    let tree = usvg::Tree::from_str(&svg, &opt, &resolvers).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(size, size)?;
    let scale = size as f32 / 512.0;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    pixmap.encode_png().ok()
}

pub use resvg::{tiny_skia, usvg};
