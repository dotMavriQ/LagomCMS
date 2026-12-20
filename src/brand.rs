//! What every site needs and a theme may not ship: favicon and app icons, the web app
//! manifest, robots.txt. Anything the theme (or the site's own static files) already has
//! is left alone.
use crate::og::Style;
use crate::site::SiteCfg;

type Files = Vec<(String, Vec<u8>)>;

pub fn defaults(files: &mut Files, cfg: &SiteCfg, style: Option<&Style>) {
    let has = |files: &Files, p: &str| files.iter().any(|(k, _)| k == p);
    let (bg, fg) = style.map(|s| s.colours()).map(|(b, f)| (b.to_string(), f.to_string())).unwrap_or(("#fbfbfa".into(), "#1f2328".into()));
    let letter: String = cfg.short_name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "L".into());

    // An uploaded favicon, scaled; otherwise the site's initial on a tile.
    let uploaded = cfg.favicon.as_ref().and_then(|p| files.iter().find(|(k, _)| k == p)).and_then(|(_, b)| image::load_from_memory(b).ok());
    for (path, size) in [("/icon-192.png", 192), ("/icon-512.png", 512), ("/apple-touch-icon.png", 180)] {
        if has(files, path) {
            continue;
        }
        let png = match &uploaded {
            Some(img) => {
                let mut out = std::io::Cursor::new(Vec::new());
                img.resize_to_fill(size, size, image::imageops::FilterType::Lanczos3).write_to(&mut out, image::ImageFormat::Png).ok().map(|_| out.into_inner())
            }
            None => style.and_then(|s| crate::og::icon_png(s, &letter, size)),
        };
        if let Some(png) = png {
            files.push((path.into(), png));
        }
    }
    if !has(files, "/favicon.svg") && !has(files, "/favicon.ico") && uploaded.is_none() {
        files.push(("/favicon.svg".into(), crate::og::icon_svg(&letter, &bg, &fg).into_bytes()));
    }
    if !has(files, "/site.webmanifest") {
        let manifest = serde_json::json!({
            "name": cfg.name, "short_name": cfg.short_name, "start_url": "/", "display": "standalone",
            "background_color": bg, "theme_color": bg,
            "icons": [
                {"src": "/icon-192.png", "sizes": "192x192", "type": "image/png"},
                {"src": "/icon-512.png", "sizes": "512x512", "type": "image/png"},
            ],
        });
        files.push(("/site.webmanifest".into(), serde_json::to_vec_pretty(&manifest).unwrap_or_default()));
    }
    if !has(files, "/robots.txt") {
        files.push(("/robots.txt".into(), format!("User-agent: *\nAllow: /\n\nSitemap: {}/sitemap.xml\n", cfg.url).into_bytes()));
    }
}
