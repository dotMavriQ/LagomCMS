//! The admin: signing in, the editor's pages, the JSON API it saves through, and
//! republishing. A save writes the Markdown file, rebuilds the site in memory and swaps
//! it in, so "View on the site" shows the change the moment the save returns.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Form, Multipart, Path as UrlPath, Query, Request, State};
use axum::http::{HeaderMap, Method, Response, StatusCode, header};
use axum::routing::{get, post};
use minijinja::{Environment, Value as JV, context};
use serde_json::{Map, Value, json};

use crate::accounts::{Accounts, COOKIE, Current, Role, same};
use crate::collections::{Collections, clean};
use crate::content::{Content, Doc, split_front_matter};
use crate::i18n::Language;
use crate::serve::{Entry, Store};
use crate::site::Paths;

const SEO: [&str; 4] = ["seo_title", "seo_description", "canonical", "noindex"];
const MEDIA_TYPES: [&str; 7] = ["jpg", "jpeg", "png", "webp", "avif", "gif", "pdf"];
const MAX_UPLOAD: usize = 25 * 1024 * 1024;

#[derive(Debug, Clone, serde::Serialize)]
pub struct PublishStatus {
    pub state: &'static str,
    pub finished: u64,
    pub seconds: f64,
    pub message: String,
}

pub struct Admin {
    pub paths: Paths,
    pub collections: Collections,
    pub accounts: Accounts,
    env: Environment<'static>,
    pub content: RwLock<Arc<Content>>,
    publish: Mutex<PublishStatus>,
    build_lock: tokio::sync::Mutex<()>,
    store: Store,
    live: Arc<crate::serve::Live>,
    files: HashMap<String, Arc<Entry>>,
    version: String,
    trash: PathBuf,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// "3 minutes ago", the way people say it.
/// Where the revision of a document file lives: `revision.md` beside `index.md`,
/// `revision.sv.md` beside `index.sv.md`. Neither name is read as content, and the
/// media route never serves `.md`, so a revision is only ever seen in the admin.
pub fn revision_path(live: &Path) -> PathBuf {
    let name = live.file_name().and_then(|n| n.to_str()).unwrap_or("index.md");
    live.with_file_name(name.replacen("index", "revision", 1))
}

fn ago(ts: i64, lang: &str) -> String {
    let d = (now() as i64 - ts).max(0);
    let (n, unit) = match d {
        0..=59 => return match lang { "sv" => "nyss", "pt-PT" => "agora mesmo", _ => "just now" }.into(),
        60..=3599 => (d / 60, "minute"),
        3600..=86_399 => (d / 3600, "hour"),
        86_400..=2_591_999 => (d / 86_400, "day"),
        2_592_000..=31_535_999 => (d / 2_592_000, "month"),
        _ => (d / 31_536_000, "year"),
    };
    if lang == "sv" {
        let term = match (unit, n) {
            ("minute", 1) => "minut", ("minute", _) => "minuter",
            ("hour", 1) => "timme", ("hour", _) => "timmar",
            ("day", 1) => "dag", ("day", _) => "dagar",
            ("month", 1) => "månad", ("month", _) => "månader",
            _ => "år",
        };
        return format!("för {n} {term} sedan");
    }
    if lang == "pt-PT" {
        let term = match unit {
            "minute" => "minuto", "hour" => "hora", "day" => "dia",
            "month" if n != 1 => return format!("há {n} meses"), "month" => "mês", _ => "ano",
        };
        return format!("há {n} {term}{}", if n == 1 { "" } else { "s" });
    }
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

fn icon(name: &str) -> JV {
    let paths = match name {
        "search" => r#"<circle cx="11" cy="11" r="7"/><path d="m21 21-4.3-4.3"/>"#,
        "plus" => r#"<path d="M12 5v14M5 12h14"/>"#,
        "chevron" => r#"<path d="m9 6 6 6-6 6"/>"#,
        "external" => r#"<path d="M15 3h6v6M10 14 21 3M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>"#,
        "trash" => r#"<path d="M3 6h18M8 6V4h8v2M19 6l-1 14H6L5 6M10 11v6M14 11v6"/>"#,
        "revise" => r#"<path d="M13 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h3"/><path d="M13 3v5h5"/><path d="M18 8v1.5"/><path d="M12.5 21v-2.6l6.2-6.2a1.8 1.8 0 0 1 2.6 2.6L15.1 21z"/>"#,
        "sun" => r#"<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/>"#,
        "logout" => r#"<path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4M16 17l5-5-5-5M21 12H9"/>"#,
        "sidebar" => r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M9 4v16"/>"#,
        "list" => r#"<path d="M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01"/>"#,
        "eye" => r#"<path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/>"#,
        "focus" => r#"<path d="M3 8V5a2 2 0 0 1 2-2h3M16 3h3a2 2 0 0 1 2 2v3M21 16v3a2 2 0 0 1-2 2h-3M8 21H5a2 2 0 0 1-2-2v-3"/>"#,
        _ => "",
    };
    JV::from_safe_string(format!(
        r#"<svg class="icon" viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">{paths}</svg>"#
    ))
}

/// Where a collection's documents show up on the site, for "View on the site" and the circle.
pub fn view_path(collection: &str, slug: &str) -> Option<String> {
    Some(match collection {
        "posts" => format!("/blog/{slug}"),
        "home" | "site" => "/".into(),
        "projects" => "/portfolio".into(),
        "cv" | "cv_roles" | "cv_skills" | "cv_references" => "/cv".into(),
        "about" | "about_eras" | "stack" => "/about".into(),
        "contact" => "/contact".into(),
        "social" => "/social".into(),
        _ => return None,
    })
}

pub fn slugify(title: &str) -> String {
    let folded: String = title
        .chars()
        .map(|c| match c {
            'å' | 'ä' | 'á' | 'à' | 'â' | 'ã' => 'a',
            'Å' | 'Ä' | 'Á' | 'À' | 'Â' | 'Ã' => 'a',
            'ö' | 'ó' | 'ò' | 'ô' | 'õ' | 'ø' | 'Ö' | 'Ó' | 'Ø' => 'o',
            'é' | 'è' | 'ê' | 'ë' | 'É' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ú' | 'ù' | 'û' | 'ü' | 'Ü' => 'u',
            'ç' | 'Ç' => 'c',
            'ñ' => 'n',
            c => c.to_ascii_lowercase(),
        })
        .collect();
    let mut out = String::new();
    for c in folded.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').chars().take(80).collect()
}

pub fn valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes().next().is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn load_files(dir: &Path, base: &Path, out: &mut BTreeMap<String, Arc<Vec<u8>>>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            load_files(&p, base, out);
        } else if let Ok(b) = std::fs::read(&p) {
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
            out.insert(format!("/admin/{rel}"), Arc::new(b));
        }
    }
}

// ---- responses ----------------------------------------------------------------------

fn html(status: u16, body: String) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header("X-Frame-Options", "SAMEORIGIN")
        .header("Referrer-Policy", "same-origin")
        .body(Body::from(body))
        .unwrap()
}

fn redirect(to: &str, cookies: &[String]) -> Response<Body> {
    let mut b = Response::builder().status(303).header(header::LOCATION, to).header(header::CACHE_CONTROL, "no-store");
    for c in cookies {
        b = b.header(header::SET_COOKIE, c);
    }
    b.body(Body::empty()).unwrap()
}

fn api(status: u16, v: Value) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(v.to_string()))
        .unwrap()
}

fn api_error(status: u16, code: &str, message: impl Into<String>) -> Response<Body> {
    api(status, json!({"error": code, "message": message.into()}))
}

fn cookie_value(h: &HeaderMap, name: &str) -> String {
    for v in h.get_all(header::COOKIE) {
        for part in v.to_str().unwrap_or("").split(';') {
            if let Some((k, val)) = part.trim().split_once('=') {
                if k == name {
                    return val.to_string();
                }
            }
        }
    }
    String::new()
}

fn secure(h: &HeaderMap) -> bool {
    h.get("x-forwarded-proto").is_some_and(|v| v == "https")
}

/// A write that came from another site is refused, whatever cookies it carries.
fn same_origin(h: &HeaderMap) -> bool {
    let Some(origin) = h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else { return true };
    let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    origin.split_once("://").map(|(_, rest)| rest) == Some(host)
}

fn client_ip(h: &HeaderMap, peer: SocketAddr) -> String {
    if peer.ip().is_loopback() {
        if let Some(ip) = h.get("x-real-ip").and_then(|v| v.to_str().ok()) {
            return ip.to_string();
        }
    }
    peer.ip().to_string()
}

fn safe_back(back: &str) -> &str {
    if back.starts_with('/') && !back.starts_with("//") && !back.starts_with("/\\") { back } else { "/admin" }
}

// ---- the admin ----------------------------------------------------------------------

impl Admin {
    pub fn new(paths: Paths, root: &Path, store: Store, content: Content, live: Arc<crate::serve::Live>) -> Arc<Self> {
        let mut env = Environment::new();
        env.set_loader(minijinja::path_loader(root.join("admin/templates")));
        env.set_formatter(crate::site::html_formatter);
        env.add_filter("tr", |state: &minijinja::State, label: String| {
            let code = state.lookup("user").and_then(|u| u.get_attr("editor_language").ok());
            let dict = crate::i18n::editor_strings(code.as_ref().and_then(JV::as_str).unwrap_or("en"));
            dict[&label].as_str().map(str::to_owned).unwrap_or(label)
        });
        env.add_function("icon", |name: &str| icon(name));
        let mut raw = BTreeMap::new();
        let public = root.join("admin/public");
        load_files(&public, &public, &mut raw);
        let version = blake3::hash(
            &raw.iter().filter(|(k, _)| k.ends_with(".js") || k.ends_with(".css")).flat_map(|(_, v)| v.iter().copied()).collect::<Vec<u8>>(),
        )
        .to_hex()[..10]
            .to_string();
        let files = crate::serve::prepare(&raw);
        let var = paths.cache.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("var"));
        Arc::new(Admin {
            collections: {
                let mut c = Collections::load(&paths.collection_dirs());
                c.fill_choices(&paths.themes());
                c
            },
            accounts: Accounts::open(var.join("accounts.json")),
            trash: var.join("trash"),
            paths,
            env,
            content: RwLock::new(Arc::new(content)),
            publish: Mutex::new(PublishStatus { state: "published", finished: now(), seconds: 0.0, message: String::new() }),
            build_lock: tokio::sync::Mutex::new(()),
            store,
            live,
            files,
            version,
        })
    }

    fn content(&self) -> Arc<Content> {
        self.content.read().unwrap().clone()
    }

    fn user(&self, h: &HeaderMap) -> Option<Current> {
        self.accounts.current(&cookie_value(h, COOKIE))
    }

    fn doc_path(&self, collection: &str, slug: &str) -> PathBuf {
        if collection == slug {
            self.paths.content.join(collection).join("index.md")
        } else {
            self.paths.content.join(collection).join(slug).join("index.md")
        }
    }

    fn render(&self, name: &str, ctx: JV) -> String {
        match self.env.get_template(name).and_then(|t| t.render(ctx)) {
            Ok(s) => s,
            Err(e) => {
                let mut msg = format!("{e:#}");
                let mut src = std::error::Error::source(&e);
                while let Some(s) = src {
                    msg.push_str(&format!("\n{s}"));
                    src = s.source();
                }
                eprintln!("template {name}: {msg}");
                format!("<pre>{}</pre>", msg.replace('<', "&lt;"))
            }
        }
    }

    /// Rebuild the site from the files and swap it in. Unchanged files keep their
    /// compressed copies, so this costs the build plus whatever actually changed.
    pub async fn republish(self: &Arc<Self>) -> Result<(), String> {
        let _one_at_a_time = self.build_lock.lock().await;
        let started = Instant::now();
        self.publish.lock().unwrap().state = "building";
        let me = self.clone();
        let old = self.store.read().await.clone();
        let made = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            let content = Content::load(&me.paths.content)?;
            let built = crate::site::build_from(&me.paths, &content, Vec::new())?;
            Ok((content, built.social, crate::serve::prepare_with(&built.files, Some(&old))))
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r.map_err(|e| format!("{e:#}")));
        match made {
            Ok((content, archive, map)) => {
                let settings = crate::social::Settings::from_fields(content.single("social").map(|d| &d.fields));
                *self.live.social.write().unwrap() = (settings, archive.map(Arc::new));
                *self.content.write().unwrap() = Arc::new(content);
                *self.store.write().await = map;
                *self.publish.lock().unwrap() = PublishStatus { state: "published", finished: now(), seconds: (started.elapsed().as_secs_f64() * 100.0).round() / 100.0, message: String::new() };
                eprintln!("republished in {:.1} ms", started.elapsed().as_secs_f64() * 1000.0);
                Ok(())
            }
            Err(e) => {
                *self.publish.lock().unwrap() = PublishStatus { state: "failed", finished: now(), seconds: 0.0, message: e.clone() };
                Err(e)
            }
        }
    }

    /// The sidebar, the quick switcher's list, and what every page needs.
    fn page(&self, status: u16, template: &str, user: &Current, title: &str, current: Option<&str>, mut data: Map<String, Value>) -> Response<Body> {
        let content = self.content();
        let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
        let mut outline = Vec::new();
        for d in &self.collections.defs {
            if d["hidden"].as_bool().unwrap_or(false) {
                continue;
            }
            let name = d["name"].as_str().unwrap_or("");
            // Only list what this account may change: an editor never lands on a form
            // the server will refuse to save.
            if !self.collections.allows(name, "update", Some(user.role), None) && !self.collections.allows(name, "create", Some(user.role), None) {
                continue;
            }
            let singleton = d["singleton"].as_bool().unwrap_or(false);
            let group = d["group"].as_str().unwrap_or("Content").to_string();
            let docs = content.list(name);
            if singleton {
                outline.push(json!({"title": d["label"], "where": group, "url": format!("/admin/{name}"), "edited": docs.first().map(|x| x.modified_at).unwrap_or(0)}));
            } else {
                for x in docs {
                    outline.push(json!({
                        "title": x.str("title").unwrap_or(&x.slug), "where": d["label"], "status": x.str("status"),
                        "url": format!("/admin/{name}/{}", x.slug), "edited": x.modified_at,
                    }));
                }
            }
            if !d["parent"].is_null() {
                continue;
            }
            let entry = json!({"definition": d, "count": docs.len()});
            match groups.iter_mut().find(|(g, _)| *g == group) {
                Some((_, v)) => v.push(entry),
                None => groups.push((group, vec![entry])),
            }
        }
        outline.sort_by_key(|o| -o["edited"].as_i64().unwrap_or(0));
        let settings = groups.iter().position(|(g, _)| g == "Settings").map(|i| groups.remove(i).1).unwrap_or_default();
        if current == Some("site") {
            if let Some((_, integrations)) = groups.iter().find(|(group, _)| group == "Integrations") {
                data.insert("integrations".into(), json!(integrations));
            }
        }
        let menu: Vec<Vec<Value>> = groups.into_iter().map(|(_, v)| v).collect();
        data.insert("title".into(), json!(title));
        data.insert("user".into(), json!(user));
        data.insert("interface_languages".into(), json!(crate::i18n::interface_languages()));
        let inner = self.render(template, JV::from(minijinja::value::Serde(&data)));
        let publishing = self.publish.lock().unwrap().clone();
        let page = self.render(
            "layout.html",
            context! {
                title, user => JV::from(minijinja::value::Serde(user)), menu => JV::from(minijinja::value::Serde(&menu)), settings => JV::from(minijinja::value::Serde(&settings)),
                editor_js => JV::from(minijinja::value::Serde(&crate::i18n::editor_strings(&user.editor_language)["_js"])),
                current, outline => JV::from(minijinja::value::Serde(&outline)), publishing => JV::from(minijinja::value::Serde(&publishing)),
                content => JV::from_safe_string(inner), v => &self.version,
                is_start => data.get("is_start").is_some(), is_account => template == "account.html",
            },
        );
        html(status, page)
    }

    fn tabs(&self, def: &Value) -> Vec<Value> {
        self.collections.family(def["name"].as_str().unwrap_or("")).into_iter().cloned().collect()
    }

    fn dashboard(&self, user: &Current) -> Response<Body> {
        let content = self.content();
        let posts = content.list("posts");
        let mut counts = json!({"published": 0, "draft": 0, "archived": 0});
        let (mut words, mut latest): (usize, Option<&Doc>) = (0, None);
        let (mut drafts, mut attention) = (Vec::new(), Vec::new());
        let today = chrono::Utc::now().date_naive();
        let mut months: Vec<(String, String, usize)> = (0..12)
            .rev()
            .map(|i| {
                let d = today.with_day(1).unwrap().checked_sub_months(chrono::Months::new(i)).unwrap();
                (d.format("%Y-%m").to_string(), d.format("%B %Y").to_string(), 0)
            })
            .collect();
        let row = |d: &Doc| json!({"slug": d.slug, "title": d.str("title").unwrap_or(&d.slug), "status": d.str("status").unwrap_or("draft"), "words": crate::site::count_words(&d.blocks), "ago": ago(d.modified_at, &user.editor_language)});
        for p in posts {
            let status = p.str("status").unwrap_or("draft");
            counts[status] = json!(counts[status].as_i64().unwrap_or(0) + 1);
            if p.parse_error.is_some() {
                attention.push((p, "the file is broken and cannot be read"));
            }
            if status == "draft" {
                drafts.push(row(p));
            }
            if status != "published" {
                continue;
            }
            words += crate::site::count_words(&p.blocks);
            let at = p.str("published_at").unwrap_or("");
            if let Some(m) = months.iter_mut().find(|m| at.starts_with(&m.0)) {
                m.2 += 1;
            }
            if latest.is_none_or(|l| at > l.str("published_at").unwrap_or("")) {
                latest = Some(p);
            }
            if p.str("summary").is_none() {
                attention.push((p, "no summary"));
            }
        }
        let mut recent: Vec<&Doc> = posts.iter().collect();
        recent.sort_by_key(|d| -d.modified_at);
        let peak = months.iter().map(|m| m.2).max().unwrap_or(0).max(1);
        let published = counts["published"].as_u64().unwrap_or(0).max(1) as usize;
        let mut data = Map::new();
        data.insert("is_start".into(), json!(true));
        data.insert("counts".into(), counts);
        data.insert("words_fmt".into(), json!(group_thousands(words)));
        data.insert("per_post".into(), json!(group_thousands(words / published)));
        data.insert("latest".into(), latest.map(|l| {
            let at = l.str("published_at").and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d| d.timestamp()).unwrap_or(l.modified_at);
            json!({"slug": l.slug, "title": l.str("title"), "ago": ago(at, &user.editor_language)})
        }).unwrap_or(Value::Null));
        data.insert("year_total".into(), json!(months.iter().map(|m| m.2).sum::<usize>()));
        data.insert("months".into(), json!(months.iter().map(|m| json!({"label": m.1, "count": m.2, "height": (m.2 * 100 / peak).max(4)})).collect::<Vec<_>>()));
        data.insert("drafts".into(), json!(drafts.into_iter().take(6).collect::<Vec<_>>()));
        data.insert("recent".into(), json!(recent.into_iter().take(6).map(row).collect::<Vec<_>>()));
        data.insert("attention_total".into(), json!(attention.len()));
        data.insert("attention".into(), json!(attention.into_iter().take(6).map(|(d, why)| json!({"slug": d.slug, "title": d.str("title").unwrap_or(&d.slug), "problem": why})).collect::<Vec<_>>()));
        data.insert("has_projects".into(), json!(self.collections.get("projects").is_some() && self.collections.allows("projects", "create", Some(user.role), None)));
        self.page(200, "dashboard.html", user, "Start", None, data)
    }

    fn documents(&self, def: &Value, user: &Current) -> Response<Body> {
        let name = def["name"].as_str().unwrap_or("");
        let content = self.content();
        let mut docs: Vec<&Doc> = content.list(name).iter().collect();
        let sort = def["sort"].as_str().map(str::to_string).unwrap_or_else(|| {
            if Collections::has_field(def, "sort_key") { "sort_key".into() } else { "-published_at".into() }
        });
        let (desc, key) = sort.strip_prefix('-').map(|k| (true, k)).unwrap_or((false, sort.as_str()));
        docs.sort_by(|a, b| {
            let (x, y) = (a.fields.get(key), b.fields.get(key));
            let o = match (x.and_then(Value::as_f64), y.and_then(Value::as_f64)) {
                (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
                _ => x.map(|v| v.to_string()).cmp(&y.map(|v| v.to_string())),
            };
            if desc { o.reverse() } else { o }
        });
        let columns: Vec<&Value> = def["fields"].as_array().into_iter().flatten().filter(|f| f["list"].as_bool().unwrap_or(false) && f["name"] != "title").collect();
        // Translations, as small language codes after the title (only those the site has on).
        let names = Self::translatable_fields(def);
        let on = if names.is_empty() { Vec::new() } else { self.languages().1 };
        let rows: Vec<Value> = docs
            .iter()
            .map(|d| {
                let source = if on.is_empty() { String::new() } else { d.source_hash(&names) };
                let langs: Vec<Value> = on
                    .iter()
                    .filter_map(|l| d.translation(&l.code).map(|t| json!({"code": l.code, "name": l.native, "draft": t.str("status") != Some("published"), "outdated": t.str("source") != Some(source.as_str())})))
                    .collect();
                json!({"slug": d.slug, "title": d.str("title").unwrap_or(&d.slug), "data": d.fields, "parse_error": d.parse_error, "edited": ago(d.modified_at, &user.editor_language), "langs": langs})
            })
            .collect();
        let mut data = Map::new();
        data.insert("definition".into(), def.clone());
        data.insert("tabs".into(), json!(self.tabs(def)));
        data.insert("documents".into(), json!(rows));
        data.insert("columns".into(), json!(columns));
        data.insert("has_date".into(), json!(Collections::has_field(def, "published_at")));
        data.insert("can_create".into(), json!(self.collections.allows(name, "create", Some(user.role), None)));
        let current = def["parent"].as_str().unwrap_or(name).to_string();
        self.page(200, "documents.html", user, def["label"].as_str().unwrap_or(name), Some(&current), data)
    }

    fn missing(&self, user: &Current, title: &str, status: u16) -> Response<Body> {
        self.page(status, "missing.html", user, title, None, Map::new())
    }

    fn edit(&self, def: &Value, slug: &str, user: &Current, lang: Option<&str>, revision: bool) -> Response<Body> {
        let name = def["name"].as_str().unwrap_or("");
        let content = self.content();
        let Some(doc) = content.get(name, slug) else { return self.missing(user, "Not found", 404) };
        if let Some(code) = lang {
            return self.edit_translation(def, doc, code, user, revision);
        }
        let raw = std::fs::read_to_string(&doc.path).unwrap_or_default();
        let body = split_front_matter(&raw).1.trim_start_matches('\n').to_string();
        let fields = def["fields"].as_array().cloned().unwrap_or_default();
        let main: Vec<&Value> = fields.iter().filter(|f| f["name"] != "title" && !SEO.contains(&f["name"].as_str().unwrap_or(""))).collect();
        let seo: Vec<&Value> = fields.iter().filter(|f| SEO.contains(&f["name"].as_str().unwrap_or(""))).collect();
        let mut choices = Map::new();
        for f in &fields {
            if f["type"] == "relation" {
                let other = f["collection"].as_str().unwrap_or("");
                choices.insert(f["name"].as_str().unwrap_or("").into(), json!(content.list(other).iter().map(|d| json!({"slug": d.slug, "title": d.str("title").unwrap_or(&d.slug)})).collect::<Vec<_>>()));
            }
        }
        let singleton = def["singleton"].as_bool().unwrap_or(false);
        let mut data = Map::new();
        data.insert("definition".into(), def.clone());
        data.insert("tabs".into(), json!(self.tabs(def)));
        data.insert("slug".into(), json!(slug));
        data.insert("fields".into(), Value::Object(doc.fields.clone()));
        data.insert("main".into(), json!(main));
        data.insert("seo".into(), json!(seo));
        data.insert("choices".into(), Value::Object(choices));
        data.insert("body".into(), json!(body));
        data.insert("has_body".into(), def["body"]["enabled"].clone());
        data.insert("has_status".into(), json!(Collections::has_field(def, "status")));
        data.insert("parse_error".into(), json!(doc.parse_error));
        data.insert("words".into(), json!(crate::site::count_words(&doc.blocks)));
        data.insert("edited".into(), json!(ago(doc.modified_at, &user.editor_language)));
        data.insert("view_url".into(), json!(view_path(name, slug)));
        if name == "social" {
            data.insert("popup_url".into(), json!(format!("{}/social?from=qr", self.paths.url.trim_end_matches('/'))));
        }
        data.insert("share_image_url".into(), json!((name == "posts").then(|| format!("/og/{slug}.png"))));
        data.insert("can_delete".into(), json!(!singleton && self.collections.allows(name, "delete", Some(user.role), None)));
        data.insert("read_only".into(), json!(!self.collections.allows(name, "update", Some(user.role), None)));
        data.insert("language_tabs".into(), json!(self.language_tabs(def, doc, None)));
        data.insert("language_catalog".into(), json!(crate::i18n::CATALOG));
        data.insert("boot".into(), json!({
            "csrf": user.csrf, "collection": name, "slug": slug, "singleton": singleton, "hash": doc.hash,
            "mediaUrl": format!("/api/v1/{name}/{slug}/media"), "viewUrl": view_path(name, slug),
            "previewUrl": "/admin/preview",
        }));
        let can_revise = !singleton && self.collections.allows(name, "update", Some(user.role), None);
        if let Some(r) = self.revision_view(&mut data, &user.editor_language, doc, None, revision && can_revise, can_revise, &format!("/admin/{name}/{slug}")) {
            return r;
        }
        let current = def["parent"].as_str().unwrap_or(name).to_string();
        self.page(200, "edit.html", user, doc.str("title").unwrap_or(def["label"].as_str().unwrap_or(name)), Some(&current), data)
    }

    /// The editor for one translation, or the offer to start one.
    fn edit_translation(&self, def: &Value, doc: &Doc, code: &str, user: &Current, revision: bool) -> Response<Body> {
        let name = def["name"].as_str().unwrap_or("");
        let names = Self::translatable_fields(def);
        let Some(lang) = self.site_language(code).filter(|_| !names.is_empty()) else { return self.missing(user, "Not found", 404) };
        let title = doc.str("title").unwrap_or(&doc.slug).to_string();
        let mut data = Map::new();
        data.insert("definition".into(), def.clone());
        data.insert("tabs".into(), json!(self.tabs(def)));
        data.insert("slug".into(), json!(doc.slug));
        data.insert("language".into(), json!(lang));
        data.insert("language_tabs".into(), json!(self.language_tabs(def, doc, Some(&lang.code))));
        let Some(tr) = doc.translation(&lang.code) else {
            data.insert("original_title".into(), json!(title));
            data.insert("csrf".into(), json!(user.csrf));
            return self.page(200, "translate.html", user, &format!("{title} ({})", lang.native), Some(def["parent"].as_str().unwrap_or(name)), data);
        };
        let raw = std::fs::read_to_string(&tr.path).unwrap_or_default();
        let body = split_front_matter(&raw).1.trim_start_matches('\n').to_string();
        let fields = def["fields"].as_array().cloned().unwrap_or_default();
        let pick = |seo: bool| -> Vec<Value> {
            fields
                .iter()
                .filter(|f| {
                    let n = f["name"].as_str().unwrap_or("");
                    n != "title" && SEO.contains(&n) == seo && (names.iter().any(|x| x == n) || (!seo && n == "status"))
                })
                .cloned()
                .collect()
        };
        let source = doc.source_hash(&names);
        let view = view_path(name, &doc.slug).map(|v| format!("{}/{}", v.trim_end_matches('/'), lang.url));
        data.insert("fields".into(), Value::Object(tr.fields.clone()));
        data.insert("main".into(), json!(pick(false)));
        data.insert("seo".into(), json!(pick(true)));
        data.insert("choices".into(), json!({}));
        data.insert("body".into(), json!(body));
        data.insert("has_body".into(), def["body"]["enabled"].clone());
        data.insert("has_status".into(), json!(true));
        data.insert("parse_error".into(), json!(tr.parse_error));
        data.insert("words".into(), json!(crate::site::count_words(&tr.blocks)));
        data.insert("edited".into(), json!(ago(tr.modified_at, &user.editor_language)));
        data.insert("view_url".into(), json!(view));
        data.insert("can_delete".into(), json!(self.collections.allows(name, "update", Some(user.role), None)));
        data.insert("outdated".into(), json!(tr.str("source") != Some(source.as_str())));
        data.insert("original_title".into(), json!(title));
        data.insert("language_catalog".into(), json!(crate::i18n::CATALOG));
        // The original beside the translation, set like the editor's text.
        let (main_lang, _) = self.languages();
        data.insert("original".into(), json!({
            "lang": main_lang.native, "code": main_lang.code, "flag": main_lang.flag,
            "title": title, "summary": doc.str("summary"),
            "html": crate::html::render_blocks(&doc.blocks, &crate::html::extract_headings(&doc.blocks)),
        }));
        data.insert("boot".into(), json!({
            "csrf": user.csrf, "collection": name, "slug": doc.slug, "singleton": false, "hash": tr.hash,
            "lang": lang.code, "langName": lang.native, "originalUrl": format!("/admin/{name}/{}", doc.slug),
            "original": {
                "fields": names.iter().filter_map(|n| doc.fields.get(n).map(|v| (n.clone(), v.clone()))).collect::<Map<String, Value>>(),
                "body": split_front_matter(&std::fs::read_to_string(&doc.path).unwrap_or_default()).1.trim_start_matches('\n'),
            },
            "mediaUrl": format!("/api/v1/{name}/{}/media", doc.slug), "viewUrl": view,
            "previewUrl": "/admin/preview",
        }));
        let can_revise = self.collections.allows(name, "update", Some(user.role), None);
        if let Some(r) = self.revision_view(&mut data, &user.editor_language, tr, Some(&lang), revision && can_revise, can_revise, &format!("/admin/{name}/{}?lang={}", doc.slug, lang.code)) {
            return r;
        }
        let current = def["parent"].as_str().unwrap_or(name).to_string();
        self.page(200, "edit.html", user, &format!("{} ({})", tr.str("title").unwrap_or(&title), lang.native), Some(&current), data)
    }

    /// Revising: the editor works on a copy (`revision.md`, `revision.sv.md`) while the
    /// published version stays as it is, shown on the left. Nothing changes on the site
    /// until the revision is applied. Without `on`, only says whether a revision exists.
    fn revision_view(&self, data: &mut Map<String, Value>, editor_language: &str, live: &Doc, lang: Option<&Language>, on: bool, can: bool, back: &str) -> Option<Response<Body>> {
        let path = revision_path(&live.path);
        data.insert("can_revise".into(), json!(can));
        data.insert("has_revision".into(), json!(can && path.exists()));
        if let Some(boot) = data.get_mut("boot") {
            boot["hasRevision"] = json!(can && path.exists());
        }
        if !on {
            return None;
        }
        let Ok(rev) = crate::content::load_doc(&path, &live.collection, &live.slug) else { return Some(redirect(back, &[])) };
        let raw = std::fs::read_to_string(&path).unwrap_or_default();
        data.insert("fields".into(), Value::Object(rev.fields.clone()));
        data.insert("body".into(), json!(split_front_matter(&raw).1.trim_start_matches('\n')));
        data.insert("words".into(), json!(crate::site::count_words(&rev.blocks)));
        data.insert("edited".into(), json!(ago(rev.modified_at, editor_language)));
        data.insert("parse_error".into(), json!(rev.parse_error));
        data.insert("revision".into(), json!(true));
        data.insert("outdated".into(), json!(false));
        let (main, _) = self.languages();
        let l = lang.cloned().unwrap_or(main);
        data.insert("original".into(), json!({
            "lang": l.native, "code": l.code, "flag": l.flag, "label": "published",
            "title": live.str("title"), "summary": live.str("summary"),
            "html": crate::html::render_blocks(&live.blocks, &crate::html::extract_headings(&live.blocks)),
        }));
        if let Some(boot) = data.get_mut("boot") {
            boot["hash"] = json!(rev.hash);
            boot["revision"] = json!(true);
            boot["liveUrl"] = json!(back);
        }
        None
    }

    /// Write a document: front matter in the house style, then the body.
    fn write(&self, path: &Path, fields: &Map<String, Value>, order: &[String], body: &str) -> std::io::Result<()> {
        let mut out = format!("---\n{}---\n", crate::yaml_out::dump(fields, order));
        let body = body.replace("\r\n", "\n");
        let body = body.trim_matches('\n');
        if !body.is_empty() {
            out.push('\n');
            out.push_str(body);
            out.push('\n');
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension(format!("md.{:08x}.tmp", rand::random::<u32>()));
        std::fs::write(&tmp, out)?;
        std::fs::rename(&tmp, path)
    }

    fn saved(&self, status: u16, collection: &str, slug: &str) -> Response<Body> {
        let content = self.content();
        let Some(d) = content.get(collection, slug) else { return api_error(500, "server_error", "Saved, but it could not be read back.") };
        api(status, json!({"data": {
            "id": format!("{collection}/{slug}"), "collection": collection, "slug": slug, "hash": d.hash,
            "status": d.str("status"), "updated_at": d.modified_at, "words": crate::site::count_words(&d.blocks),
            "fields": d.fields, "view_url": view_path(collection, slug),
        }}))
    }

    /// The site's main language and the others it publishes in (empty: translation is off).
    fn languages(&self) -> (Language, Vec<Language>) {
        let cfg = crate::site::SiteCfg::from_content(&self.content(), "");
        (cfg.default_lang, cfg.languages)
    }

    /// The fields a translation carries for a collection that opted in with
    /// `"translatable": true`: its text fields and SEO text, minus any marked `"shared"`.
    /// Everything else (dates, tags, cover...) comes from the original.
    fn translatable_fields(def: &Value) -> Vec<String> {
        if !def["translatable"].as_bool().unwrap_or(false) {
            return Vec::new();
        }
        def["fields"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|f| f["type"] == "text" && !f["shared"].as_bool().unwrap_or(false) && f["name"] != "canonical")
            .filter_map(|f| f["name"].as_str().map(String::from))
            .collect()
    }

    /// A language the site has switched on, by its code in any case.
    fn site_language(&self, code: &str) -> Option<Language> {
        self.languages().1.into_iter().find(|l| l.code.eq_ignore_ascii_case(code))
    }

    /// Tabs above the editor, one per language, when the collection and the site both translate.
    fn language_tabs(&self, def: &Value, doc: &Doc, current: Option<&str>) -> Vec<Value> {
        let (main, others) = self.languages();
        let names = Self::translatable_fields(def);
        if names.is_empty() || others.is_empty() {
            return Vec::new();
        }
        let c = def["name"].as_str().unwrap_or("");
        let base = format!("/admin/{c}/{}", doc.slug);
        let source = doc.source_hash(&names);
        let mut tabs = vec![json!({"code": main.code, "label": main.native, "flag": main.flag, "href": base, "current": current.is_none(), "state": "original"})];
        for l in others {
            let t = doc.translation(&l.code);
            let state = match t {
                None => "missing",
                Some(t) if t.str("status") == Some("published") => "published",
                Some(_) => "draft",
            };
            let outdated = t.is_some_and(|t| t.str("source") != Some(source.as_str()));
            tabs.push(json!({
                "code": l.code, "label": l.native, "flag": l.flag, "href": format!("{base}?lang={}", l.code),
                "current": current.is_some_and(|x| x.eq_ignore_ascii_case(&l.code)), "state": state, "outdated": outdated,
            }));
        }
        tabs
    }

    fn with_defaults(def: &Value, mut fields: Map<String, Value>) -> Map<String, Value> {
        for f in def["fields"].as_array().into_iter().flatten() {
            let n = f["name"].as_str().unwrap_or("");
            if !fields.contains_key(n) && !f["default"].is_null() {
                fields.insert(n.into(), f["default"].clone());
            }
        }
        fields
    }
}

fn group_thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

use chrono::Datelike;

// ---- handlers -----------------------------------------------------------------------

type A = State<Arc<Admin>>;
type Q = Query<HashMap<String, String>>;

fn sign_in_redirect(uri: &axum::http::Uri) -> Response<Body> {
    let back = uri.path_and_query().map(|p| p.as_str()).unwrap_or("/admin");
    redirect(&format!("/admin/login?back={}", urlencode(back)), &[])
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

async fn start(State(a): A, req: Request) -> Response<Body> {
    match a.user(req.headers()) {
        Some(u) => a.dashboard(&u),
        None if !a.accounts.has_any_user() => redirect("/admin/setup", &[]),
        None => sign_in_redirect(req.uri()),
    }
}

async fn login_page(State(a): A, q: Q, h: HeaderMap) -> Response<Body> {
    if !a.accounts.has_any_user() {
        return redirect("/admin/setup", &[]);
    }
    if a.user(&h).is_some() {
        return redirect(safe_back(q.get("back").map(String::as_str).unwrap_or("/admin")), &[]);
    }
    html(200, a.render("login.html", context! { title => "Sign in", v => &a.version, back => q.get("back"), email => "" }))
}

async fn login(State(a): A, ConnectInfo(peer): ConnectInfo<SocketAddr>, h: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response<Body> {
    let email = f.get("email").cloned().unwrap_or_default();
    let back = safe_back(f.get("back").map(String::as_str).unwrap_or("/admin")).to_string();
    let ip = client_ip(&h, peer);
    let fail = |msg: &str, status: u16| html(status, a.render("login.html", context! { title => "Sign in", v => &a.version, back => &back, email => &email, error => msg }));
    if !same_origin(&h) {
        return fail("That request came from another site.", 403);
    }
    if a.accounts.is_locked_out(&ip, &email) {
        return fail("Too many attempts. Wait a quarter of an hour, then try again.", 429);
    }
    let password = f.get("password").cloned().unwrap_or_default();
    let a2 = a.clone();
    let (e2, ip2) = (email.clone(), ip.clone());
    // Password hashing is deliberately slow: keep it off the threads that serve pages.
    let token = tokio::task::spawn_blocking(move || a2.accounts.sign_in(&e2, &password, &ip2)).await.ok().flatten();
    match token {
        Some(t) => redirect(&back, &[Accounts::cookie(&t, secure(&h)), Accounts::hint_cookie(true, secure(&h))]),
        None => fail("That email and password do not match.", 401),
    }
}

async fn setup_page(State(a): A) -> Response<Body> {
    if a.accounts.has_any_user() {
        return redirect("/admin/login", &[]);
    }
    html(200, a.render("login.html", context! { title => "Set up", v => &a.version, setup => true, email => "" }))
}

async fn setup(State(a): A, ConnectInfo(peer): ConnectInfo<SocketAddr>, h: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response<Body> {
    if a.accounts.has_any_user() || !same_origin(&h) {
        return redirect("/admin/login", &[]);
    }
    let email = f.get("email").cloned().unwrap_or_default();
    let password = f.get("password").cloned().unwrap_or_default();
    if email.trim().is_empty() || password.chars().count() < 10 {
        return html(422, a.render("login.html", context! { title => "Set up", v => &a.version, setup => true, email => &email, error => "A username or email, and a password of at least 10 characters." }));
    }
    let a2 = a.clone();
    let ip = client_ip(&h, peer);
    let token = tokio::task::spawn_blocking(move || {
        a2.accounts.save_user(&email, crate::accounts::hash_password(&password), Role::Admin);
        a2.accounts.sign_in(&email, &password, &ip)
    })
    .await
    .ok()
    .flatten()
    .unwrap_or_default();
    redirect("/admin", &[Accounts::cookie(&token, secure(&h)), Accounts::hint_cookie(true, secure(&h))])
}

async fn logout(State(a): A, h: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response<Body> {
    if let Some(u) = a.user(&h) {
        if same(f.get("csrf").map(String::as_str).unwrap_or(""), &u.csrf) {
            a.accounts.sign_out(&cookie_value(&h, COOKIE));
        }
    }
    redirect("/admin/login", &[Accounts::cookie("", secure(&h)), Accounts::hint_cookie(false, secure(&h))])
}

async fn account_page(State(a): A, req: Request) -> Response<Body> {
    let Some(u) = a.user(req.headers()) else { return sign_in_redirect(req.uri()) };
    a.page(200, "account.html", &u, "Account", None, Map::new())
}

async fn account(State(a): A, h: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response<Body> {
    let Some(u) = a.user(&h) else { return redirect("/admin/login", &[]) };
    let mut data = Map::new();
    let get = |k: &str| f.get(k).cloned().unwrap_or_default();
    let error = if !same(&get("csrf"), &u.csrf) || !same_origin(&h) {
        Some("The form was stale. Reload the page and try again.")
    } else if let Some(code) = f.get("editor_language") {
        if a.accounts.set_editor_language(u.id, code) {
            return redirect("/admin/account", &[]);
        }
        Some("Unsupported editor language.")
    } else if get("password").chars().count() < 10 {
        Some("The new password needs at least 10 characters.")
    } else if get("password") != get("repeat") {
        Some("The two new passwords are not the same.")
    } else {
        let a2 = a.clone();
        let (cur, new, tok) = (get("current"), get("password"), cookie_value(&h, COOKIE));
        let ok = tokio::task::spawn_blocking(move || a2.accounts.change_password(u.id, &cur, &new, &tok)).await.unwrap_or(false);
        (!ok).then_some("The current password is not right.")
    };
    match error {
        Some(e) => data.insert("error".into(), json!(e)),
        None => data.insert("saved".into(), json!(true)),
    };
    a.page(if error.is_some() { 422 } else { 200 }, "account.html", &u, "Account", None, data)
}

async fn collection_page(State(a): A, UrlPath(c): UrlPath<String>, q: Q, req: Request) -> Response<Body> {
    let Some(u) = a.user(req.headers()) else { return sign_in_redirect(req.uri()) };
    let Some(def) = a.collections.get(&c).cloned() else { return a.missing(&u, "Not found", 404) };
    if def["singleton"].as_bool().unwrap_or(false) {
        if a.content().get(&c, &c).is_none() && a.collections.allows(&c, "update", Some(u.role), None) {
            let mut fields = Map::new();
            fields.insert("title".into(), def["label"].clone());
            let fields = Admin::with_defaults(&def, fields);
            let _ = a.write(&a.doc_path(&c, &c), &fields, &[], "");
            let _ = a.republish().await;
        }
        let mut def = def;
        if c == "site" {
            if let Some(copy) = q.get("copy").filter(|v| matches!(v.as_str(), "posts" | "projects")) {
                def["copy_page"] = json!(copy);
            }
        }
        return a.edit(&def, &c, &u, None, false);
    }
    a.documents(&def, &u)
}

async fn document_page(State(a): A, UrlPath((c, slug)): UrlPath<(String, String)>, q: Q, req: Request) -> Response<Body> {
    let Some(u) = a.user(req.headers()) else { return sign_in_redirect(req.uri()) };
    let Some(def) = a.collections.get(&c).cloned() else { return a.missing(&u, "Not found", 404) };
    if slug == "new" {
        return new_page(&a, &def, &u, "", "", None);
    }
    a.edit(&def, &slug, &u, q.get("lang").map(String::as_str).filter(|l| !l.is_empty()), q.get("revision").is_some_and(|v| v == "1"))
}

/// Start a translation: a copy of the original's text to write over, as a draft.
async fn create_translation(State(a): A, UrlPath((c, slug)): UrlPath<(String, String)>, h: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response<Body> {
    let Some(u) = a.user(&h) else { return redirect("/admin/login", &[]) };
    if !same(f.get("csrf").map(String::as_str).unwrap_or(""), &u.csrf) || !same_origin(&h) {
        return html(403, "Stale page. Go back, reload it and try again.".into());
    }
    let Some(def) = a.collections.get(&c).cloned() else { return a.missing(&u, "Not found", 404) };
    if !a.collections.allows(&c, "update", Some(u.role), None) {
        return a.missing(&u, "Not allowed", 403);
    }
    let names = Admin::translatable_fields(&def);
    let Some(lang) = a.site_language(f.get("lang").map(String::as_str).unwrap_or("")).filter(|_| !names.is_empty()) else { return a.missing(&u, "Not found", 404) };
    let content = a.content();
    let Some(doc) = content.get(&c, &slug) else { return a.missing(&u, "Not found", 404) };
    let back = format!("/admin/{c}/{slug}?lang={}", lang.code);
    if doc.translation(&lang.code).is_some() {
        return redirect(&back, &[]);
    }
    let blank = f.get("start").map(String::as_str) == Some("blank");
    let mut fields = Map::new();
    if !blank {
        for n in &names {
            if let Some(v) = doc.fields.get(n) {
                fields.insert(n.clone(), v.clone());
            }
        }
    }
    if blank {
        fields.insert("title".into(), json!(""));
    }
    fields.insert("status".into(), json!("draft"));
    fields.insert("source".into(), json!(doc.source_hash(&names)));
    let raw = std::fs::read_to_string(&doc.path).unwrap_or_default();
    let body = if blank { String::new() } else { split_front_matter(&raw).1.to_string() };
    let path = doc.path.with_file_name(crate::i18n::file_name(&lang.code));
    let mut order: Vec<String> = names.clone();
    order.insert(0, "status".into());
    if let Err(e) = a.write(&path, &fields, &order, &body) {
        return html(500, format!("The translation could not be saved: {e}"));
    }
    let _ = a.republish().await;
    redirect(&back, &[])
}

async fn new_form(State(a): A, UrlPath(c): UrlPath<String>, req: Request) -> Response<Body> {
    let Some(u) = a.user(req.headers()) else { return sign_in_redirect(req.uri()) };
    let Some(def) = a.collections.get(&c).cloned() else { return a.missing(&u, "Not found", 404) };
    new_page(&a, &def, &u, "", "", None)
}

fn new_page(a: &Admin, def: &Value, u: &Current, title: &str, slug: &str, error: Option<&str>) -> Response<Body> {
    let name = def["name"].as_str().unwrap_or("");
    if def["singleton"].as_bool().unwrap_or(false) || !a.collections.allows(name, "create", Some(u.role), None) {
        return a.missing(u, "Not allowed", 403);
    }
    let mut data = Map::new();
    data.insert("definition".into(), def.clone());
    data.insert("tabs".into(), json!(a.tabs(def)));
    data.insert("document_title".into(), json!(title));
    data.insert("slug".into(), json!(slug));
    data.insert("error".into(), json!(error));
    let current = def["parent"].as_str().unwrap_or(name).to_string();
    a.page(if error.is_some() { 422 } else { 200 }, "new.html", u, &format!("New in {}", def["label"].as_str().unwrap_or(name)), Some(&current), data)
}

async fn create_from_form(State(a): A, UrlPath(c): UrlPath<String>, h: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response<Body> {
    let Some(u) = a.user(&h) else { return redirect("/admin/login", &[]) };
    let Some(def) = a.collections.get(&c).cloned() else { return a.missing(&u, "Not found", 404) };
    let title = f.get("title").map(|s| s.trim().to_string()).unwrap_or_default();
    let mut slug = f.get("slug").map(|s| s.trim().to_string()).unwrap_or_default();
    if slug.is_empty() {
        slug = slugify(&title);
    }
    if !same(f.get("csrf").map(String::as_str).unwrap_or(""), &u.csrf) || !same_origin(&h) {
        return new_page(&a, &def, &u, &title, &slug, Some("The form was stale. Reload the page and try again."));
    }
    if title.is_empty() {
        return new_page(&a, &def, &u, &title, &slug, Some("It needs a title. You can change it later."));
    }
    if !valid_slug(&slug) {
        return new_page(&a, &def, &u, &title, &slug, Some("The address may only hold lowercase letters, digits and hyphens."));
    }
    if c == "pages" && crate::pages::reserved(&slug) {
        return new_page(&a, &def, &u, &title, &slug, Some("That address belongs to another part of the site. Pick another."));
    }
    let path = a.doc_path(&c, &slug);
    if path.exists() {
        return new_page(&a, &def, &u, &title, &slug, Some("There is already a document at that address. Pick another."));
    }
    let mut fields = Map::new();
    fields.insert("title".into(), json!(title));
    let fields = Admin::with_defaults(&def, fields);
    if let Err(e) = a.write(&path, &fields, &[], "") {
        return new_page(&a, &def, &u, &title, &slug, Some(&format!("It could not be saved: {e}")));
    }
    let _ = a.republish().await;
    redirect(&format!("/admin/{c}/{slug}"), &[])
}

async fn publish_status(State(a): A, h: HeaderMap) -> Response<Body> {
    if a.user(&h).is_none() {
        return api_error(401, "unauthenticated", "Sign in first.");
    }
    api(200, json!(*a.publish.lock().unwrap()))
}

async fn publish_now(State(a): A, h: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response<Body> {
    let Some(u) = a.user(&h) else { return redirect("/admin/login", &[]) };
    if same(f.get("csrf").map(String::as_str).unwrap_or(""), &u.csrf) {
        let _ = a.republish().await;
    }
    let back = h.get(header::REFERER).and_then(|v| v.to_str().ok()).and_then(|r| r.find("/admin").map(|i| r[i..].to_string())).unwrap_or("/admin".into());
    redirect(&back, &[])
}

/// For the circle on the public site: who is signed in, and where this page is edited.
async fn session(State(a): A, h: HeaderMap, q: Q) -> Response<Body> {
    let Some(u) = a.user(&h) else { return api_error(401, "unauthenticated", "Not signed in.") };
    let doc = q.get("doc").cloned().unwrap_or_default();
    // A translated page names its language after an @: posts/my-post@sv.
    let (doc, lang) = match doc.split_once('@') {
        Some((d, l)) => (d.to_string(), Some(l.to_string())),
        None => (doc, None),
    };
    let content = a.content();
    let (edit, status, title) = match doc.split_once('/') {
        Some((c, s)) => match content.get(c, s) {
            Some(d) => match lang.as_deref().and_then(|l| d.translation(l)) {
                Some(t) => (Some(format!("/admin/{c}/{s}?lang={}", t.lang.as_deref().unwrap_or(""))), t.str("status").map(str::to_string), t.str("title").map(str::to_string)),
                None => (Some(if c == s { format!("/admin/{c}") } else { format!("/admin/{c}/{s}") }), d.str("status").map(str::to_string), d.str("title").map(str::to_string)),
            },
            None => (None, None, None),
        },
        // A page that lists a whole collection (the blog index): its list in the admin.
        None if a.collections.get(&doc).is_some() => (Some(format!("/admin/{doc}")), None, None),
        None => (None, None, None),
    };
    let label = doc.split_once('/').map(|(c, _)| c).unwrap_or(&doc).to_string();
    let label = a.collections.get(&label).and_then(|d| d["label"].as_str()).map(str::to_string);
    api(200, json!({"data": {"email": u.email, "edit": edit, "status": status, "title": title, "label": label, "is_list": !doc.contains('/'), "new": "/admin/posts/new", "admin": "/admin"}}))
}

/// A page as the site would show it, from what is in the editor right now (unsaved).
async fn preview(State(a): A, h: HeaderMap, body: axum::body::Bytes) -> Response<Body> {
    let Some(u) = a.user(&h) else { return api_error(401, "unauthenticated", "Sign in first.") };
    if !same(h.get("x-csrf-token").and_then(|v| v.to_str().ok()).unwrap_or(""), &u.csrf) {
        return api_error(403, "csrf", "Stale page. Reload it.");
    }
    let Ok(input) = serde_json::from_slice::<Value>(&body) else { return api_error(400, "validation_failed", "A JSON body is required.") };
    let c = input["collection"].as_str().unwrap_or("").to_string();
    let slug = input["slug"].as_str().unwrap_or("").to_string();
    let Some(mut route) = view_path(&c, &slug) else { return api_error(404, "not_found", "That has no page on the site.") };
    // A translation previews at its own address, inside its original; "original" shows
    // the saved original next to a translation being written.
    let lang = input["lang"].as_str().and_then(|code| a.site_language(code));
    let original = input["original"].as_bool() == Some(true);
    if let (Some(l), false) = (&lang, original) {
        route = format!("{}/{}", route.trim_end_matches('/'), l.url);
    }
    let mut fields = input["fields"].as_object().cloned().unwrap_or_default();
    // Drafts are left out of the site; for a preview, pretend it is out already.
    if fields.get("status").is_some_and(|s| s != "published") {
        fields.insert("status".into(), json!("published"));
        fields.entry("published_at").or_insert(json!(chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()));
    }
    let text = format!("---\n{}---\n\n{}\n", crate::yaml_out::dump(&fields, &[]), input["body"].as_str().unwrap_or(""));
    let a2 = a.clone();
    let made = tokio::task::spawn_blocking(move || -> anyhow::Result<Option<Vec<u8>>> {
        let mut content = (*a2.content()).clone();
        let path = a2.doc_path(&c, &slug);
        let list = content.collections.entry(c.clone()).or_default();
        if original {
            // As saved; a draft is shown as if it were out.
            if let Some(d) = list.iter_mut().find(|d| d.slug == slug) {
                d.fields.insert("status".into(), json!("published"));
            }
        } else if let Some(l) = &lang {
            let Some(d) = list.iter_mut().find(|d| d.slug == slug) else { return Ok(None) };
            d.fields.insert("status".into(), json!("published"));
            let mut tr = crate::content::doc_from_text(&text, &path.with_file_name(crate::i18n::file_name(&l.code)), &c, &slug);
            tr.lang = Some(l.code.clone());
            d.translations.retain(|t| t.lang.as_deref() != Some(l.code.as_str()));
            d.translations.push(tr);
        } else {
            let mut doc = crate::content::doc_from_text(&text, &path, &c, &slug);
            match list.iter_mut().find(|d| d.slug == slug) {
                Some(d) => {
                    doc.translations = std::mem::take(&mut d.translations);
                    *d = doc;
                }
                None => list.push(doc),
            }
        }
        let built = crate::site::build_from(&a2.paths, &content, Vec::new())?;
        let key = route.trim_end_matches('/');
        let page = built.files.get(if key.is_empty() { "/index" } else { key }).or_else(|| built.files.get(&format!("{key}/index")));
        Ok(page.map(|p| p.as_ref().clone()))
    })
    .await;
    match made {
        Ok(Ok(Some(page))) => Response::builder()
            .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from(page))
            .unwrap(),
        Ok(Err(e)) => api_error(500, "build_failed", format!("{e:#}")),
        _ => api_error(404, "not_found", "The preview has no page for this."),
    }
}

// ---- the JSON API -------------------------------------------------------------------

/// Signed in, with the page's CSRF token, from this site: or the reason why not.
fn api_user(a: &Admin, h: &HeaderMap, writes: bool) -> Result<Current, Response<Body>> {
    let u = a.user(h).ok_or_else(|| api_error(401, "unauthenticated", "Sign in first."))?;
    if writes && (!same(h.get("x-csrf-token").and_then(|v| v.to_str().ok()).unwrap_or(""), &u.csrf) || !same_origin(h)) {
        return Err(api_error(403, "csrf", "This page is stale. Reload it and try again."));
    }
    Ok(u)
}

async fn api_create(State(a): A, UrlPath(c): UrlPath<String>, h: HeaderMap, body: axum::body::Bytes) -> Response<Body> {
    let u = match api_user(&a, &h, true) { Ok(u) => u, Err(r) => return r };
    let Some(def) = a.collections.get(&c).cloned() else { return api_error(400, "validation_failed", format!("Unknown collection '{c}'.")) };
    if !a.collections.allows(&c, "create", Some(u.role), None) {
        return api_error(403, "unauthorized", "You may not create documents here.");
    }
    let Ok(input) = serde_json::from_slice::<Value>(&body) else { return api_error(400, "validation_failed", "A JSON body is required.") };
    let slug = input["slug"].as_str().unwrap_or("").to_string();
    if !valid_slug(&slug) {
        return api_error(422, "validation_failed", "The slug may only hold lowercase letters, digits, hyphens and underscores.");
    }
    if c == "pages" && crate::pages::reserved(&slug) {
        return api_error(422, "validation_failed", "That address belongs to another part of the site.");
    }
    let submitted = Admin::with_defaults(&def, input["fields"].as_object().cloned().unwrap_or_default());
    let (fields, errors) = clean(&def, &submitted);
    let errors: BTreeMap<_, _> = errors.into_iter().filter(|(k, _)| submitted.contains_key(k)).collect();
    if !errors.is_empty() {
        return api(422, json!({"error": "validation_failed", "message": errors.values().cloned().collect::<Vec<_>>().join(" "), "fields": errors}));
    }
    let path = a.doc_path(&c, &slug);
    if path.exists() {
        return api_error(409, "conflict", "A document with that slug already exists.");
    }
    if let Err(e) = a.write(&path, &fields, &[], input["body"].as_str().unwrap_or("")) {
        return api_error(500, "server_error", e.to_string());
    }
    let _ = a.republish().await;
    a.saved(201, &c, &slug)
}

async fn api_document(State(a): A, UrlPath((c, slug)): UrlPath<(String, String)>, method: Method, q: Q, h: HeaderMap, body: axum::body::Bytes) -> Response<Body> {
    let u = match api_user(&a, &h, method != Method::GET) { Ok(u) => u, Err(r) => return r };
    let Some(def) = a.collections.get(&c).cloned() else { return api_error(400, "validation_failed", format!("Unknown collection '{c}'.")) };
    let Some(doc) = a.content().get(&c, &slug).cloned() else { return api_error(404, "not_found", format!("No document at {c}/{slug}.")) };
    let lang = q.get("lang").filter(|l| !l.is_empty());
    if q.get("revision").is_some_and(|v| v == "1") {
        return api_revision(&a, &def, &doc, lang.map(String::as_str), method, &u, &body);
    }
    if let Some(code) = lang {
        return api_translation(&a, &def, &doc, code, method, &u, &body).await;
    }
    match method {
        Method::GET => {
            let raw = std::fs::read_to_string(&doc.path).unwrap_or_default();
            api(200, json!({"data": {"collection": c, "slug": slug, "hash": doc.hash, "fields": doc.fields, "body": split_front_matter(&raw).1.trim_start_matches('\n')}}))
        }
        Method::PUT => {
            if !a.collections.allows(&c, "update", Some(u.role), None) {
                return api_error(403, "unauthorized", "You may not edit documents here.");
            }
            let Ok(input) = serde_json::from_slice::<Value>(&body) else { return api_error(400, "validation_failed", "A JSON body with base_hash is required.") };
            let Some(base) = input["base_hash"].as_str() else { return api_error(400, "validation_failed", "A JSON body with base_hash is required.") };
            let (mut fields, errors) = clean(&def, input["fields"].as_object().unwrap_or(&Map::new()));
            if c == "site" {
                let code = fields.get("locale").and_then(Value::as_str).unwrap_or("en");
                if !crate::i18n::INTERFACE_CODES.contains(&code) && doc.str("locale") != Some(code) {
                    return api_error(422, "validation_failed", "Unsupported site language.");
                }
            }
            if !errors.is_empty() {
                return api(422, json!({"error": "validation_failed", "message": errors.values().cloned().collect::<Vec<_>>().join(" "), "fields": errors}));
            }
            let raw = std::fs::read_to_string(&doc.path).unwrap_or_default();
            let current = blake3::hash(raw.as_bytes()).to_hex().to_string();
            if base != current {
                return api(409, json!({"error": "stale_base", "message": "The document changed after it was loaded.", "current_hash": current}));
            }
            // Keys the collection does not know (added by hand) are kept, in their place.
            let (yaml, _) = split_front_matter(&raw);
            let known: Vec<&str> = def["fields"].as_array().into_iter().flatten().filter_map(|f| f["name"].as_str()).collect();
            if let Ok(existing) = crate::content::parse_yaml(yaml) {
                for (k, v) in existing {
                    if !known.contains(&k.as_str()) {
                        fields.insert(k, v);
                    }
                }
            }
            let body = if def["body"]["enabled"].as_bool().unwrap_or(false) { input["body"].as_str().unwrap_or("") } else { "" };
            if let Err(e) = a.write(&doc.path, &fields, &crate::yaml_out::key_order(yaml), body) {
                return api_error(500, "server_error", e.to_string());
            }
            if let Err(e) = a.republish().await {
                eprintln!("republish failed: {e}");
            }
            if c == "social" {
                // New rules: look at the instance now rather than in ten minutes.
                crate::social_sync::KICK.notify_one();
            }
            a.saved(200, &c, &slug)
        }
        Method::DELETE => {
            if !a.collections.allows(&c, "delete", Some(u.role), None) || c == slug {
                return api_error(403, "unauthorized", "You may not delete documents here.");
            }
            let _ = std::fs::create_dir_all(&a.trash);
            let dest = a.trash.join(format!("{}-{c}-{slug}", chrono::Utc::now().format("%Y%m%d-%H%M%S")));
            if let Err(e) = std::fs::rename(doc.path.parent().unwrap(), &dest) {
                return api_error(500, "server_error", e.to_string());
            }
            let _ = a.republish().await;
            api(200, json!({"data": {"deleted": format!("{c}/{slug}")}}))
        }
        _ => api_error(405, "method_not_allowed", "That method is not supported here."),
    }
}

/// One translation of a document: read, save (PUT) or move to the trash (DELETE).
async fn api_translation(a: &Arc<Admin>, def: &Value, doc: &Doc, code: &str, method: Method, u: &Current, body: &[u8]) -> Response<Body> {
    let c = def["name"].as_str().unwrap_or("").to_string();
    let names = Admin::translatable_fields(def);
    let Some(lang) = a.site_language(code).filter(|_| !names.is_empty()) else { return api_error(404, "not_found", format!("This site is not published in '{code}'.")) };
    let Some(tr) = doc.translation(&lang.code).cloned() else { return api_error(404, "not_found", format!("No {} translation yet.", lang.name)) };
    let source = doc.source_hash(&names);
    let reply = |a: &Admin, status: u16| -> Response<Body> {
        let content = a.content();
        let Some(t) = content.get(&c, &doc.slug).and_then(|d| d.translation(&lang.code)) else { return api_error(500, "server_error", "Saved, but it could not be read back.") };
        let view = view_path(&c, &doc.slug).map(|v| format!("{}/{}", v.trim_end_matches('/'), lang.url));
        api(status, json!({"data": {
            "id": format!("{c}/{}", doc.slug), "collection": c, "slug": doc.slug, "lang": lang.code, "hash": t.hash,
            "status": t.str("status"), "updated_at": t.modified_at, "words": crate::site::count_words(&t.blocks),
            "fields": t.fields, "view_url": view, "outdated": t.str("source") != Some(source.as_str()),
        }}))
    };
    match method {
        Method::GET => {
            let raw = std::fs::read_to_string(&tr.path).unwrap_or_default();
            api(200, json!({"data": {"collection": c, "slug": doc.slug, "lang": lang.code, "hash": tr.hash, "fields": tr.fields,
                "body": split_front_matter(&raw).1.trim_start_matches('\n'), "outdated": tr.str("source") != Some(source.as_str())}}))
        }
        Method::PUT => {
            if !a.collections.allows(&c, "update", Some(u.role), None) {
                return api_error(403, "unauthorized", "You may not edit documents here.");
            }
            let Ok(input) = serde_json::from_slice::<Value>(body) else { return api_error(400, "validation_failed", "A JSON body with base_hash is required.") };
            let Some(base) = input["base_hash"].as_str() else { return api_error(400, "validation_failed", "A JSON body with base_hash is required.") };
            // Only what a translation may hold: its text fields and its own status.
            let mut sub = def.clone();
            if let Some(fs) = sub["fields"].as_array_mut() {
                fs.retain(|f| f["name"] == "status" || names.iter().any(|n| f["name"] == n.as_str()));
            }
            let (mut fields, errors) = clean(&sub, input["fields"].as_object().unwrap_or(&Map::new()));
            if !errors.is_empty() {
                return api(422, json!({"error": "validation_failed", "message": errors.values().cloned().collect::<Vec<_>>().join(" "), "fields": errors}));
            }
            let raw = std::fs::read_to_string(&tr.path).unwrap_or_default();
            let current = blake3::hash(raw.as_bytes()).to_hex().to_string();
            if base != current {
                return api(409, json!({"error": "stale_base", "message": "The translation changed after it was loaded.", "current_hash": current}));
            }
            // "Up to date" is only ever said on purpose; an ordinary save keeps what was there.
            let keep = if input["sync"].as_bool() == Some(true) { Some(json!(source)) } else { tr.fields.get("source").cloned() };
            if let Some(v) = keep {
                fields.insert("source".into(), v);
            }
            let (yaml, _) = split_front_matter(&raw);
            let body = input["body"].as_str().unwrap_or("");
            if let Err(e) = a.write(&tr.path, &fields, &crate::yaml_out::key_order(yaml), body) {
                return api_error(500, "server_error", e.to_string());
            }
            if let Err(e) = a.republish().await {
                eprintln!("republish failed: {e}");
            }
            reply(a, 200)
        }
        Method::DELETE => {
            if !a.collections.allows(&c, "update", Some(u.role), None) {
                return api_error(403, "unauthorized", "You may not delete translations here.");
            }
            let _ = std::fs::create_dir_all(&a.trash);
            let dest = a.trash.join(format!("{}-{c}-{}-{}.md", chrono::Utc::now().format("%Y%m%d-%H%M%S"), doc.slug, lang.code));
            if let Err(e) = std::fs::rename(&tr.path, &dest) {
                return api_error(500, "server_error", e.to_string());
            }
            let _ = a.republish().await;
            api(200, json!({"data": {"deleted": format!("{c}/{}@{}", doc.slug, lang.code)}}))
        }
        _ => api_error(405, "method_not_allowed", "That method is not supported here."),
    }
}

/// The revision of a document or of one translation: read or save it. Saving a
/// revision never touches the published file and does not republish the site.
fn api_revision(a: &Arc<Admin>, def: &Value, doc: &Doc, lang: Option<&str>, method: Method, u: &Current, body: &[u8]) -> Response<Body> {
    let c = def["name"].as_str().unwrap_or("").to_string();
    let (live, allowed): (Doc, Option<Vec<String>>) = match lang {
        None => (doc.clone(), None),
        Some(code) => {
            let names = Admin::translatable_fields(def);
            let Some(l) = a.site_language(code).filter(|_| !names.is_empty()) else { return api_error(404, "not_found", format!("This site is not published in '{code}'.")) };
            let Some(tr) = doc.translation(&l.code) else { return api_error(404, "not_found", format!("No {} translation yet.", l.name)) };
            (tr.clone(), Some(names))
        }
    };
    let path = revision_path(&live.path);
    let Ok(raw) = std::fs::read_to_string(&path) else { return api_error(404, "not_found", "There is no revision of this document.") };
    match method {
        Method::GET => {
            let rev = crate::content::doc_from_text(&raw, &path, &c, &doc.slug);
            api(200, json!({"data": {"collection": c, "slug": doc.slug, "revision": true, "hash": rev.hash, "fields": rev.fields, "body": split_front_matter(&raw).1.trim_start_matches('\n')}}))
        }
        Method::PUT => {
            if !a.collections.allows(&c, "update", Some(u.role), None) {
                return api_error(403, "unauthorized", "You may not edit documents here.");
            }
            let Ok(input) = serde_json::from_slice::<Value>(body) else { return api_error(400, "validation_failed", "A JSON body with base_hash is required.") };
            let Some(base) = input["base_hash"].as_str() else { return api_error(400, "validation_failed", "A JSON body with base_hash is required.") };
            let mut sub = def.clone();
            if let (Some(names), Some(fs)) = (&allowed, sub["fields"].as_array_mut()) {
                fs.retain(|f| f["name"] == "status" || names.iter().any(|n| f["name"] == n.as_str()));
            }
            let (mut fields, errors) = clean(&sub, input["fields"].as_object().unwrap_or(&Map::new()));
            if !errors.is_empty() {
                return api(422, json!({"error": "validation_failed", "message": errors.values().cloned().collect::<Vec<_>>().join(" "), "fields": errors}));
            }
            let current = blake3::hash(raw.as_bytes()).to_hex().to_string();
            if base != current {
                return api(409, json!({"error": "stale_base", "message": "The revision changed after it was loaded.", "current_hash": current}));
            }
            // Keys the form does not show (a translation's source, keys added by hand) are kept.
            let (yaml, _) = split_front_matter(&raw);
            if let Ok(existing) = crate::content::parse_yaml(yaml) {
                for (k, v) in existing {
                    if !sub["fields"].as_array().into_iter().flatten().any(|f| f["name"] == k.as_str()) {
                        fields.insert(k, v);
                    }
                }
            }
            let text = if allowed.is_some() || def["body"]["enabled"].as_bool().unwrap_or(false) { input["body"].as_str().unwrap_or("") } else { "" };
            if let Err(e) = a.write(&path, &fields, &crate::yaml_out::key_order(yaml), text) {
                return api_error(500, "server_error", e.to_string());
            }
            let Ok(rev) = crate::content::load_doc(&path, &c, &doc.slug) else { return api_error(500, "server_error", "Saved, but it could not be read back.") };
            api(200, json!({"data": {
                "id": format!("{c}/{}", doc.slug), "collection": c, "slug": doc.slug, "revision": true, "hash": rev.hash,
                "status": rev.str("status"), "updated_at": rev.modified_at, "words": crate::site::count_words(&rev.blocks),
                "fields": rev.fields, "outdated": false,
            }}))
        }
        _ => api_error(405, "method_not_allowed", "Apply or discard a revision from its page."),
    }
}

/// Start, apply or discard a revision (form posts from the editor's top bar).
async fn revise(State(a): A, UrlPath((c, slug, action)): UrlPath<(String, String, String)>, h: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response<Body> {
    let Some(u) = a.user(&h) else { return redirect("/admin/login", &[]) };
    if !same(f.get("csrf").map(String::as_str).unwrap_or(""), &u.csrf) || !same_origin(&h) {
        return html(403, "Stale page. Go back, reload it and try again.".into());
    }
    let Some(def) = a.collections.get(&c).cloned() else { return a.missing(&u, "Not found", 404) };
    if def["singleton"].as_bool().unwrap_or(false) || !a.collections.allows(&c, "update", Some(u.role), None) {
        return a.missing(&u, "Not allowed", 403);
    }
    let content = a.content();
    let Some(doc) = content.get(&c, &slug) else { return a.missing(&u, "Not found", 404) };
    let code = f.get("lang").map(String::as_str).filter(|l| !l.is_empty());
    let (live, query) = match code {
        None => (doc, String::new()),
        Some(code) => {
            let Some(l) = a.site_language(code) else { return a.missing(&u, "Not found", 404) };
            let Some(tr) = doc.translation(&l.code) else { return a.missing(&u, "Not found", 404) };
            (tr, format!("lang={}", l.code))
        }
    };
    let rev = revision_path(&live.path);
    let page = |revision: bool| {
        let mut q: Vec<String> = Vec::new();
        if !query.is_empty() { q.push(query.clone()); }
        if revision { q.push("revision=1".into()); }
        if q.is_empty() { format!("/admin/{c}/{slug}") } else { format!("/admin/{c}/{slug}?{}", q.join("&")) }
    };
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    let tag = code.map(|l| format!("-{l}")).unwrap_or_default();
    match action.as_str() {
        "start" => {
            if !rev.exists() {
                if let Err(e) = std::fs::copy(&live.path, &rev) {
                    return html(500, format!("The revision could not be started: {e}"));
                }
            }
            redirect(&page(true), &[])
        }
        "apply" => {
            if !rev.exists() {
                return redirect(&page(false), &[]);
            }
            // The version being replaced goes to the trash, never away.
            let _ = std::fs::create_dir_all(&a.trash);
            let old = a.trash.join(format!("{stamp}-{c}-{slug}{tag}-before-revision.md"));
            if let Err(e) = std::fs::copy(&live.path, &old) {
                return html(500, format!("The published version could not be kept: {e}"));
            }
            if let Err(e) = std::fs::rename(&rev, &live.path) {
                return html(500, format!("The revision could not be applied: {e}"));
            }
            let _ = a.republish().await;
            redirect(&page(false), &[])
        }
        "discard" => {
            if rev.exists() {
                let _ = std::fs::create_dir_all(&a.trash);
                let _ = std::fs::rename(&rev, a.trash.join(format!("{stamp}-{c}-{slug}{tag}-revision.md")));
            }
            redirect(&page(false), &[])
        }
        _ => a.missing(&u, "Not found", 404),
    }
}

async fn api_media(State(a): A, UrlPath((c, slug)): UrlPath<(String, String)>, method: Method, h: HeaderMap, multipart: Result<Multipart, axum::extract::multipart::MultipartRejection>) -> Response<Body> {
    let u = match api_user(&a, &h, method != Method::GET) { Ok(u) => u, Err(r) => return r };
    let Some(doc) = a.content().get(&c, &slug).cloned() else { return api_error(404, "not_found", format!("No document at {c}/{slug}.")) };
    let dir = doc.path.parent().unwrap().to_path_buf();
    let base = format!("/media/{c}/{slug}/");
    if method == Method::GET {
        let mut files: Vec<(u64, Value)> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let ext = name.rsplit_once('.')?.1.to_lowercase();
                if !MEDIA_TYPES.contains(&ext.as_str()) {
                    return None;
                }
                let (w, hh) = image::image_dimensions(e.path()).map(|(w, h)| (Some(w), Some(h))).unwrap_or((None, None));
                let m = e.metadata().ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
                Some((m, json!({"name": name, "width": w, "height": hh, "url": format!("{base}{name}")})))
            })
            .collect();
        files.sort_by_key(|f| std::cmp::Reverse(f.0));
        return api(200, json!({"data": files.into_iter().map(|f| f.1).collect::<Vec<_>>()}));
    }
    if !a.collections.allows(&c, "update", Some(u.role), None) {
        return api_error(403, "unauthorized", "You may not upload files here.");
    }
    let Ok(mut mp) = multipart else { return api_error(400, "validation_failed", "Send the file as multipart form data.") };
    let mut stored = None;
    while let Ok(Some(field)) = mp.next_field().await {
        if field.name() != Some("file") {
            continue;
        }
        let original = field.file_name().unwrap_or("file").to_string();
        let Ok(bytes) = field.bytes().await else { return api_error(422, "validation_failed", "The upload did not arrive in one piece. It may be over the 25 MB limit.") };
        if bytes.len() > MAX_UPLOAD {
            return api_error(422, "validation_failed", "That file is over the 25 MB limit.");
        }
        let (stem, ext) = original.rsplit_once('.').map(|(s, e)| (s.to_string(), e.to_lowercase())).unwrap_or((original.clone(), String::new()));
        if !MEDIA_TYPES.contains(&ext.as_str()) {
            return api_error(422, "validation_failed", "Only images (jpg, png, webp, avif, gif) and PDFs can be uploaded.");
        }
        let (mut w, mut hgt) = (None, None);
        if ext != "pdf" {
            match image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format().ok().and_then(|r| r.into_dimensions().ok()) {
                Some((x, y)) => (w, hgt) = (Some(x), Some(y)),
                None if ext == "avif" => {}
                None => return api_error(422, "validation_failed", "That does not look like an image."),
            }
        }
        let stem = match slugify(&stem) { s if s.is_empty() => "file".to_string(), s => s };
        let mut name = format!("{stem}.{ext}");
        let mut n = 2;
        while dir.join(&name).exists() {
            name = format!("{stem}-{n}.{ext}");
            n += 1;
        }
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join(&name), &bytes)) {
            return api_error(500, "server_error", format!("The file could not be saved: {e}"));
        }
        stored = Some(json!({"name": name, "width": w, "height": hgt, "url": format!("{base}{name}")}));
        break;
    }
    let Some(stored) = stored else { return api_error(422, "validation_failed", "No file arrived.") };
    let _ = a.republish().await;
    api(201, json!({"data": stored}))
}

/// Older posts name their cover by a path the old frontend served (/img/blog/<file>).
/// The editor previews those from the hero folder through here.
async fn cover_file(State(a): A, UrlPath(name): UrlPath<String>) -> Response<Body> {
    let ok = !name.contains(['/', '\\']) && !name.starts_with('.');
    let file = a.paths.hero_dir.as_ref().filter(|_| ok).map(|d| d.join(&name));
    match file.and_then(|f| std::fs::read(f).ok()) {
        Some(bytes) => {
            let kind = match name.rsplit('.').next().unwrap_or("") {
                "png" => "image/png",
                "jpg" | "jpeg" => "image/jpeg",
                "avif" => "image/avif",
                "gif" => "image/gif",
                "svg" => "image/svg+xml",
                _ => "image/webp",
            };
            Response::builder().header("content-type", kind).header("cache-control", "private, max-age=300").body(Body::from(bytes)).unwrap()
        }
        None => Response::builder().status(404).body(Body::empty()).unwrap(),
    }
}

/// The admin's own stylesheet, fonts and scripts.
async fn asset(State(a): A, req: Request) -> Response<Body> {
    let path = req.uri().path().to_string();
    // LAGOM_DEV=1: straight from disk, so a rebuilt script or stylesheet shows on reload.
    if std::env::var_os("LAGOM_DEV").is_some() {
        let rel = path.trim_start_matches("/admin/");
        if !rel.contains("..") {
            if let Ok(bytes) = std::fs::read(std::path::Path::new("admin/public").join(rel)) {
                let mut one = BTreeMap::new();
                one.insert(path.clone(), Arc::new(bytes));
                if let Some(e) = crate::serve::prepare(&one).remove(&path) {
                    return crate::serve::respond(&e, StatusCode::OK, &HeaderMap::new());
                }
            }
        }
    }
    match a.files.get(&path) {
        Some(e) => crate::serve::respond(e, StatusCode::OK, req.headers()),
        None => Response::builder().status(404).body(Body::from("not found")).unwrap(),
    }
}

pub fn router(a: Arc<Admin>) -> Router {
    Router::new()
        .route("/admin", get(start))
        .route("/admin/", get(start))
        .route("/admin/login", get(login_page).post(login))
        .route("/admin/setup", get(setup_page).post(setup))
        .route("/admin/logout", post(logout))
        .route("/admin/account", get(account_page).post(account))
        .route("/admin/publish", get(publish_status).post(publish_now))
        .route("/admin/session", get(session))
        .route("/admin/preview", post(preview))
        .route("/admin/admin.css", get(asset))
        .route("/admin/lagomcms.webp", get(asset))
        .route("/admin/orb.js", get(asset))
        .route("/admin/fonts/{*f}", get(asset))
        .route("/admin/build/{*f}", get(asset))
        .route("/admin/cover/{name}", get(cover_file))
        .route("/admin/{c}", get(collection_page))
        .route("/admin/{c}/new", get(new_form).post(create_from_form))
        .route("/admin/{c}/{slug}", get(document_page))
        .route("/admin/{c}/{slug}/translate", post(create_translation))
        .route("/admin/{c}/{slug}/revise/{action}", post(revise))
        .route("/api/v1/{c}", post(api_create))
        .route("/api/v1/{c}/{slug}", get(api_document).put(api_document).delete(api_document))
        .route("/api/v1/{c}/{slug}/media", get(api_media).post(api_media).layer(DefaultBodyLimit::max(MAX_UPLOAD + 1024 * 1024)))
        .with_state(a)
}
