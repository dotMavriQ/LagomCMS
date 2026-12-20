//! Serving: the whole site lives in memory, every text file already compressed with
//! Brotli and gzip. A request is a map lookup plus a header check; nothing is rendered.

use std::collections::HashMap;
use std::io::Write;
use std::sync::Arc;

use axum::Router;
use bytes::Bytes;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Response, StatusCode, header};
use rayon::prelude::*;
use tokio::sync::RwLock;

pub struct Entry {
    mime: &'static str,
    etag: HeaderValue,
    raw: Bytes,
    br: Option<Bytes>,
    gz: Option<Bytes>,
    immutable: bool,
}

pub type Store = Arc<RwLock<HashMap<String, Arc<Entry>>>>;

fn mime_for(path: &str) -> &'static str {
    let ext = path.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "xml" if path == "/social/atom.xml" => "application/atom+xml; charset=utf-8",
        "xml" if path == "/social/rss.xml" => "application/rss+xml; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "xml" => "application/xml; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "webmanifest" => "application/manifest+json",
        "woff2" => "font/woff2",
        "webp" => "image/webp",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "ico" => "image/x-icon",
        "gmi" => "text/gemini; charset=utf-8",
        "" => "text/html; charset=utf-8",
        _ => mime_guess::from_ext(ext).first_raw().unwrap_or("application/octet-stream"),
    }
}

fn compressible(mime: &str) -> bool {
    mime.starts_with("text/") || mime.contains("json") || mime.contains("xml") || mime.contains("svg") || mime.contains("javascript")
}

/// Compress once, at build time. Hashed assets get the slowest, smallest setting:
/// they are compressed once per deploy and then cached by browsers for a year.
pub fn prepare(files: &std::collections::BTreeMap<String, Arc<Vec<u8>>>) -> HashMap<String, Arc<Entry>> {
    prepare_with(files, None)
}

/// Same, but a file whose bytes did not change keeps its compressed copies from `old`:
/// after an edit only the pages that changed are compressed again.
pub fn prepare_with(files: &std::collections::BTreeMap<String, Arc<Vec<u8>>>, old: Option<&HashMap<String, Arc<Entry>>>) -> HashMap<String, Arc<Entry>> {
    files
        .par_iter()
        .map(|(path, raw)| {
            if let Some(e) = old.and_then(|o| o.get(path)) {
                if e.raw.as_ref() == raw.as_slice() {
                    return (path.clone(), e.clone());
                }
            }
            let mime = mime_for(path);
            let immutable = path.starts_with("/assets/");
            let (br, gz) = if compressible(mime) && raw.len() > 512 {
                // Full strength for the first build; after an edit, fast enough to keep saves snappy.
                let q = if old.is_some() { 6 } else { 11 };
                let mut br = Vec::new();
                {
                    let mut w = brotli::CompressorWriter::new(&mut br, 4096, q, 22);
                    w.write_all(raw).unwrap();
                }
                let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
                gz.write_all(raw).unwrap();
                (Some(Bytes::from(br)), Some(Bytes::from(gz.finish().unwrap())))
            } else {
                (None, None)
            };
            let etag = HeaderValue::from_str(&format!("\"{}\"", &blake3::hash(raw).to_hex()[..16])).unwrap();
            (path.clone(), Arc::new(Entry { mime, etag, raw: Bytes::from(raw.as_ref().clone()), br, gz, immutable }))
        })
        .collect()
}

fn resolve<'a>(map: &'a HashMap<String, Arc<Entry>>, path: &str) -> Option<&'a Arc<Entry>> {
    let p = if path.len() > 1 { path.trim_end_matches('/') } else { path };
    if let Some(e) = map.get(p) {
        return Some(e);
    }
    if p == "/" {
        return map.get("/index");
    }
    map.get(&format!("{p}/index"))
}

pub async fn handle(State(store): State<Store>, req: Request) -> Response<Body> {
    let path = req.uri().path().to_string();
    let map = store.read().await;
    let (entry, status) = match resolve(&map, &path) {
        Some(e) => (e.clone(), StatusCode::OK),
        // LagomCMS 2 also answered at /cv.html and /index.html: send those to the one address.
        None if path.ends_with(".html") && resolve(&map, path.trim_end_matches(".html").trim_end_matches("/index")).is_some() => {
            let clean = match path.trim_end_matches(".html").trim_end_matches("/index") {
                "" => "/".to_string(),
                p => p.to_string(),
            };
            let to = match req.uri().query() {
                Some(q) => format!("{clean}?{q}"),
                None => clean,
            };
            return Response::builder().status(StatusCode::MOVED_PERMANENTLY).header(header::LOCATION, to).body(Body::empty()).unwrap();
        }
        None => match map.get("/404") {
            Some(e) => (e.clone(), StatusCode::NOT_FOUND),
            None => return Response::builder().status(404).body(Body::from("not found")).unwrap(),
        },
    };
    drop(map);
    respond(&entry, status, req.headers())
}

pub fn respond(e: &Entry, status: StatusCode, h: &HeaderMap) -> Response<Body> {
    let mut b = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, e.mime)
        .header(header::ETAG, e.etag.clone())
        .header(header::VARY, "Accept-Encoding")
        .header("X-Content-Type-Options", "nosniff")
        .header(
            header::CACHE_CONTROL,
            if e.immutable { "public, max-age=31536000, immutable" } else { "public, max-age=0, must-revalidate" },
        );
    if status == StatusCode::OK && h.get(header::IF_NONE_MATCH) == Some(&e.etag) {
        return b.status(StatusCode::NOT_MODIFIED).body(Body::empty()).unwrap();
    }
    let accept = h.get(header::ACCEPT_ENCODING).and_then(|v| v.to_str().ok()).unwrap_or("");
    if let (Some(br), true) = (&e.br, accept.contains("br")) {
        b = b.header(header::CONTENT_ENCODING, "br");
        return b.body(Body::from(br.clone())).unwrap();
    }
    if let (Some(gz), true) = (&e.gz, accept.contains("gzip")) {
        b = b.header(header::CONTENT_ENCODING, "gzip");
        return b.body(Body::from(gz.clone())).unwrap();
    }
    b.body(Body::from(e.raw.clone())).unwrap()
}

/// What the runtime endpoints need: the fediverse archive and where thumbnails go.
pub struct Live {
    pub social: std::sync::RwLock<(crate::social::Settings, Option<Arc<crate::social::Archive>>)>,
    pub thumbs: std::path::PathBuf,
}

#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub live: Arc<Live>,
}

impl axum::extract::FromRef<AppState> for Store {
    fn from_ref(s: &AppState) -> Store {
        s.store.clone()
    }
}

fn json_response(status: StatusCode, v: &serde_json::Value, cache: &str) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, cache)
        .body(Body::from(v.to_string()))
        .unwrap()
}

type Q = axum::extract::Query<HashMap<String, String>>;

/// GET /api/v1/social/feed?page=2: one page of the fediverse archive.
async fn social_feed(State(live): State<Arc<Live>>, q: Q) -> Response<Body> {
    let n = q.get("page").and_then(|p| p.parse().ok()).unwrap_or(1);
    let social = live.social.read().unwrap();
    let archive = social.1.clone();
    match archive {
        Some(a) => json_response(StatusCode::OK, &a.page(n, social.0.per_page), "public, max-age=60"),
        None => json_response(StatusCode::SERVICE_UNAVAILABLE, &serde_json::json!({"error": "warming_up"}), "no-store"),
    }
}

/// GET /api/v1/social/tag?tag=linux: every archived post with that hashtag.
async fn social_tag(State(live): State<Arc<Live>>, q: Q) -> Response<Body> {
    let tag = q.get("tag").map(|t| t.trim().trim_start_matches('#').to_string()).unwrap_or_default();
    if tag.is_empty() || tag.chars().count() > 100 {
        return json_response(StatusCode::BAD_REQUEST, &serde_json::json!({"error": "tag_required"}), "no-store");
    }
    let social = live.social.read().unwrap();
    let archive = social.1.clone();
    match archive {
        Some(a) => json_response(StatusCode::OK, &serde_json::json!({"tag": tag, "data": a.tagged(&tag)}), "public, max-age=60"),
        None => json_response(StatusCode::SERVICE_UNAVAILABLE, &serde_json::json!({"error": "warming_up"}), "no-store"),
    }
}

const THUMB_WIDTHS: [u32; 9] = [96, 176, 320, 480, 640, 960, 1280, 1600, 2400];

fn to_original(src: &str) -> Response<Body> {
    Response::builder().status(StatusCode::FOUND).header(header::LOCATION, src).header(header::CACHE_CONTROL, "public, max-age=3600").body(Body::empty()).unwrap()
}

/// Only https images on the configured media host, plain paths, no credentials or ports.
fn accepts(src: &str, host: &str) -> bool {
    if host.is_empty() || src.len() > 2048 {
        return false;
    }
    let Some(rest) = src.strip_prefix("https://") else { return false };
    let (h, path) = rest.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((rest, String::new()));
    h.eq_ignore_ascii_case(host) && !path.is_empty() && path.bytes().all(|b| b.is_ascii_alphanumeric() || b"._~/%-".contains(&b))
}

/// Fetch, turn upright, shrink, encode. None means "use the original".
fn shrink(src: &str, width: u32) -> Option<Vec<u8>> {
    use image::ImageDecoder;
    let mut res = ureq::get(src).call().ok()?;
    let bytes = res.body_mut().with_config().limit(40 * 1024 * 1024).read_to_vec().ok()?;
    let reader = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format().ok()?;
    if reader.format() == Some(image::ImageFormat::Gif) {
        return None;
    }
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let (w, h) = decoder.dimensions();
    if (w as u64) * (h as u64) > 40_000_000 {
        return None;
    }
    let mut img = image::DynamicImage::from_decoder(decoder).ok()?;
    img.apply_orientation(orientation);
    if img.width() <= width {
        return None;
    }
    let height = ((img.height() as u64 * width as u64) / img.width() as u64).max(1) as u32;
    let small = img.resize_exact(width, height, image::imageops::FilterType::CatmullRom);
    let out = if small.color().has_alpha() {
        let rgba = small.to_rgba8();
        webp::Encoder::from_rgba(&rgba, rgba.width(), rgba.height()).encode(80.0).to_vec()
    } else {
        let rgb = small.to_rgb8();
        webp::Encoder::from_rgb(&rgb, rgb.width(), rgb.height()).encode(80.0).to_vec()
    };
    Some(out)
}

/// GET /api/v1/social/image?src=...&w=960: a small copy of a fediverse image, made once.
async fn social_image(State(live): State<Arc<Live>>, q: Q) -> Response<Body> {
    let src = q.get("src").cloned().unwrap_or_default();
    if !accepts(&src, &live.social.read().unwrap().0.media_host) {
        return Response::builder().status(404).body(Body::from("no such image")).unwrap();
    }
    let want: u32 = q.get("w").and_then(|w| w.parse().ok()).unwrap_or(0);
    let width = THUMB_WIDTHS.iter().copied().find(|w| want <= *w).unwrap_or(2400);
    let key = blake3::hash(src.as_bytes()).to_hex().to_string();
    let dir = live.thumbs.join(&key[..2]);
    let copy = dir.join(format!("{key}-{width}.webp"));
    let marker = dir.join(format!("{key}-{width}.original"));
    let forever = |bytes: Vec<u8>| {
        Response::builder()
            .header(header::CONTENT_TYPE, "image/webp")
            .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
            .body(Body::from(bytes))
            .unwrap()
    };
    if let Ok(b) = tokio::fs::read(&copy).await {
        return forever(b);
    }
    if marker.exists() {
        return to_original(&src);
    }
    let s2 = src.clone();
    let made = tokio::task::spawn_blocking(move || shrink(&s2, width)).await.ok().flatten();
    let _ = std::fs::create_dir_all(&dir);
    match made {
        Some(b) => {
            // Temporary name, then rename: nobody ever reads half a file.
            let tmp = dir.join(format!(".{key}-{width}-{}", std::process::id()));
            if std::fs::write(&tmp, &b).is_ok() {
                let _ = std::fs::rename(&tmp, &copy);
            }
            forever(b)
        }
        None => {
            let _ = std::fs::write(&marker, b"");
            to_original(&src)
        }
    }
}

impl axum::extract::FromRef<AppState> for Arc<Live> {
    fn from_ref(s: &AppState) -> Arc<Live> {
        s.live.clone()
    }
}

pub fn router(store: Store, live: Arc<Live>) -> Router {
    use axum::routing::get;
    Router::new()
        // For uptime checks: answers when the site is being served.
        .route("/api/v1/system/health", get(|| async { json_response(StatusCode::OK, &serde_json::json!({"status": "ok"}), "no-store") }))
        .route("/api/v1/social/feed", get(social_feed))
        .route("/api/v1/social/tag", get(social_tag))
        .route("/api/v1/social/image", get(social_image))
        .fallback(handle)
        .with_state(AppState { store, live })
}
