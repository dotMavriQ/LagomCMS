//! The public site: content + theme in, a map of URL path -> bytes out.
//!
//! Everything a visitor gets is produced here, ahead of time. Nothing is rendered per
//! request; the server only hands out these bytes (already compressed).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use chrono::{DateTime, Datelike, TimeZone, Utc};
use minijinja::{Environment, Value as JV, context};
use rayon::prelude::*;
use serde::Serialize;
use serde_json::{Value, json};

use crate::content::{Content, Doc};
use crate::html::{self, Heading};
use crate::images::Images;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Where things are on disk.
#[derive(Debug, Clone)]
pub struct Paths {
    pub content: PathBuf,
    /// The theme in use. Resolved again at every build from the site's settings (`theme`),
    /// unless `theme_fixed` is set (LAGOM_THEME).
    pub theme: PathBuf,
    pub theme_fixed: Option<PathBuf>,
    /// The program's own files: themes/, collections/, admin/.
    pub app: PathBuf,
    /// The site's own files, if any: themes/ and collections/ beside or overriding the program's.
    pub site: Option<PathBuf>,
    /// The site's own artwork (hero illustrations), looked up by file name.
    pub hero_dir: Option<PathBuf>,
    /// Extra folders copied as-is to the site root (share images, uploads...).
    pub static_dirs: Vec<PathBuf>,
    /// Cache for derived images, so they are made once.
    pub cache: PathBuf,
    /// The site's public address.
    pub url: String,
    pub gemini: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Link {
    pub href: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SiteCfg {
    pub url: String,
    pub name: String,
    pub short_name: String,
    pub author: String,
    pub alternate_name: Option<String>,
    pub locale: String,
    /// The main language, then any others the site publishes in (see i18n.rs).
    pub default_lang: crate::i18n::Language,
    pub languages: Vec<crate::i18n::Language>,
    pub nav: Vec<Link>,
    pub blog_description: String,
    pub feed_title: String,
    pub feed_description: String,
    pub geo_region: String,
    pub geo_placename: String,
    /// Uploaded header logo and favicon (paths on the site), if any.
    pub logo: Option<String>,
    pub favicon: Option<String>,
    /// The theme's colour scheme ("lagom", "gruvbox"…) and mode: "auto" (the visitor's
    /// system, with a toggle), "light" or "dark".
    pub scheme: String,
    pub mode: String,
    #[serde(skip)]
    pub tag_colours: HashMap<String, String>,
    #[serde(skip)]
    pub same_as: Vec<String>,
}

impl SiteCfg {
    pub fn from_content(c: &Content, url: &str) -> Self {
        let site = c.single("site");
        let f = |k: &str| site.and_then(|d| d.str(k)).map(str::to_string);
        let name = f("title").unwrap_or_else(|| "My site".into());
        let nav = site
            .and_then(|d| d.fields.get("nav"))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|l| Some(Link { href: l.get("url")?.as_str()?.into(), label: l.get("label")?.as_str()?.into() }))
                    .collect()
            })
            .unwrap_or_default();
        let tag_colours = site
            .and_then(|d| d.fields.get("tag_colours"))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|r| Some((r.get("tag")?.as_str()?.to_string(), r.get("hue")?.as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        let same_as = c
            .single("cv")
            .and_then(|d| d.fields.get("same_as"))
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
            .unwrap_or_default();
        let locale = f("locale").unwrap_or_else(|| "en".into());
        let default_lang = crate::i18n::language(&locale);
        let languages = site
            .and_then(|d| d.fields.get("languages"))
            .and_then(Value::as_array)
            .map(|a| {
                let mut out: Vec<crate::i18n::Language> = Vec::new();
                for code in a.iter().filter_map(Value::as_str).filter(|c| crate::i18n::valid_code(c)) {
                    let l = crate::i18n::language(code);
                    if l.code != default_lang.code && !out.contains(&l) {
                        out.push(l);
                    }
                }
                out
            })
            .unwrap_or_default();
        SiteCfg {
            url: url.trim_end_matches('/').to_string(),
            default_lang,
            languages,
            short_name: f("short_name").unwrap_or_else(|| name.clone()),
            feed_title: f("feed_title").unwrap_or_else(|| name.clone()),
            name,
            author: f("author").unwrap_or_default(),
            alternate_name: f("alternate_name"),
            locale,
            nav,
            blog_description: f("blog_description").unwrap_or_default(),
            feed_description: f("feed_description").unwrap_or_default(),
            geo_region: f("geo_region").unwrap_or_default(),
            geo_placename: f("geo_placename").unwrap_or_default(),
            logo: f("logo").filter(|s| !s.is_empty()),
            favicon: f("favicon").filter(|s| !s.is_empty()),
            scheme: f("scheme").unwrap_or_default(),
            mode: f("mode").filter(|m| m == "light" || m == "dark").unwrap_or_else(|| "auto".into()),
            tag_colours,
            same_as,
        }
    }

    pub fn person(&self) -> Value {
        let mut p = serde_json::Map::new();
        p.insert("@type".into(), "Person".into());
        p.insert("@id".into(), format!("{}/#person", self.url).into());
        p.insert("name".into(), self.author.clone().into());
        if let Some(a) = &self.alternate_name {
            p.insert("alternateName".into(), a.clone().into());
        }
        p.insert("url".into(), self.url.clone().into());
        if !self.same_as.is_empty() {
            p.insert("sameAs".into(), self.same_as.clone().into());
        }
        Value::Object(p)
    }

    /// The owner's colour for a tag, or one derived from its letters (stable per tag).
    pub fn tag_hue(&self, tag: &str) -> &str {
        const HUES: [&str; 6] = ["aqua", "blue", "green", "yellow", "purple", "red"];
        if let Some(h) = self.tag_colours.get(tag) {
            if let Some(known) = HUES.iter().find(|x| **x == h.as_str()) {
                return known;
            }
        }
        // Same hash as the JS version: h = h*31 + UTF-16 code unit, as u32.
        let mut h: u32 = 0;
        for u in tag.encode_utf16() {
            h = h.wrapping_mul(31).wrapping_add(u as u32);
        }
        HUES[(h % 6) as usize]
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Tag {
    pub name: String,
    pub hue: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Hero {
    /// 2x the rendered width in each place it appears: post header 320px, featured row 200px, row 88px.
    pub src: String,
    pub featured: String,
    pub thumb: String,
    pub ar: String,
}

/// One language a post can be read in, for the switcher and the search-engine links.
#[derive(Debug, Clone, Serialize)]
pub struct Version {
    pub lang: crate::i18n::Language,
    pub url: String,
    pub current: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PostRef {
    pub id: String,
    pub title: String,
}

/// A published post, reshaped once for every page that shows it.
#[derive(Debug, Clone, Serialize)]
pub struct Post {
    pub id: String,
    /// Where it lives: /blog/<id>, or /blog/<id>/<code> for a translation.
    pub url: String,
    pub lang: crate::i18n::Language,
    pub translated: bool,
    /// Every published language of this post, this one included; empty when there is only one.
    pub versions: Vec<Version>,
    pub title: String,
    pub description: String,
    pub excerpt: String,
    pub pub_iso: String,
    pub pub_human: String,
    pub day_month: String,
    pub year: i32,
    pub year_start: bool,
    pub mod_iso: String,
    #[serde(skip)]
    pub body: String,
    #[serde(skip)]
    pub published: DateTime<Utc>,
    pub tags: Vec<Tag>,
    pub minutes: u64,
    pub words: usize,
    pub hero: Option<Hero>,
    pub toc: Vec<Heading>,
    pub html: String,
    pub series: Option<String>,
    pub series_html: String,
    #[serde(skip)]
    pub series_part: Option<(u32, u32, String, Vec<String>)>,
    pub prev: Option<PostRef>,
    pub next: Option<PostRef>,
    pub og_image: String,
    #[serde(skip)]
    pub headings: Vec<Heading>,
    #[serde(skip)]
    pub doc_hash: String,
}

pub fn iso(d: &DateTime<Utc>) -> String {
    d.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

pub fn human_date(d: &DateTime<Utc>) -> String {
    // As LagomCMS 2 printed them (en-GB): "Sept", not "Sep".
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sept", "Oct", "Nov", "Dec"];
    format!("{} {} {}", d.day(), M[d.month0() as usize], d.year())
}

fn parse_date(s: Option<&str>) -> Option<DateTime<Utc>> {
    let s = s?;
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .ok()
        .or_else(|| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok().map(|d| Utc.from_utc_datetime(&d.and_hms_opt(0, 0, 0).unwrap())))
}

/// Words a reader reads: spans of text blocks, not code or tables (LagomCMS 2's countWords).
pub fn count_words(blocks: &[Value]) -> usize {
    let mut n = 0;
    for b in blocks {
        if let Some(spans) = b.get("spans").and_then(Value::as_array) {
            for s in spans {
                n += s.get("text").and_then(Value::as_str).map(|t| t.split_ascii_whitespace().count()).unwrap_or(0);
            }
        }
        if let Some(inner) = b.get("blocks").and_then(Value::as_array) {
            n += count_words(inner);
        }
        if let Some(items) = b.get("items").and_then(Value::as_array) {
            for it in items {
                n += count_words(it.get("blocks").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]));
            }
        }
    }
    n
}

/// All text a post holds, for search and the JSON-LD word count (lib/posts.ts plainTextOf).
fn plain_text(blocks: &[Value]) -> String {
    fn walk(bs: &[Value], out: &mut Vec<String>) {
        for b in bs {
            let spans = |v: &Value, out: &mut Vec<String>| {
                if let Some(a) = v.as_array() {
                    for s in a {
                        if let Some(t) = s.get("text").and_then(Value::as_str) {
                            out.push(t.to_string());
                        }
                    }
                }
            };
            if let Some(s) = b.get("spans") {
                spans(s, out);
            }
            if let Some(inner) = b.get("blocks").and_then(Value::as_array) {
                walk(inner, out);
            }
            if let Some(items) = b.get("items").and_then(Value::as_array) {
                for it in items {
                    walk(it.get("blocks").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]), out);
                }
            }
            if let Some(rows) = b.get("rows").and_then(Value::as_array) {
                for r in rows {
                    for c in r.get("cells").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
                        if let Some(s) = c.get("spans") {
                            spans(s, out);
                        }
                    }
                }
            }
            if b.get("type").and_then(Value::as_str) == Some("code") {
                if let Some(t) = b.get("text").and_then(Value::as_str) {
                    out.push(t.to_string());
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(blocks, &mut out);
    out.join(" ")
}

/// The built site.
pub struct Built {
    pub social: Option<crate::social::Archive>,
    pub files: BTreeMap<String, Arc<Vec<u8>>>,
    pub timings: Vec<(String, std::time::Duration)>,
}

struct Assets {
    css: String,
    js: String,
    page_js: std::collections::HashMap<&'static str, String>,
    preload_fonts: Vec<String>,
}

fn hashed_name(prefix: &str, ext: &str, bytes: &[u8]) -> String {
    format!("/assets/{prefix}.{}.{ext}", &blake3::hash(bytes).to_hex()[..10])
}

/// Hero art: black ink on transparent, used as a CSS mask. Made at 2x each rendered width.
fn hero_image(paths: &Paths, hero_path: &str, images: &Images) -> Option<Hero> {
    let file = hero_file(paths, hero_path)?;
    let src = images.source(&file)?;
    Some(Hero {
        src: images.variant(&src, 640, 80.0)?,
        featured: images.variant(&src, 400, 80.0)?,
        thumb: images.variant(&src, 176, 80.0)?,
        ar: format!("{}/{}", src.width, src.height),
    })
}

/// The cover's file on disk. An upload sits with the post (/media/posts/<slug>/<file>);
/// older posts name a file in the hero folder (/img/blog/<file>).
pub fn hero_file(paths: &Paths, hero_path: &str) -> Option<PathBuf> {
    Some(match hero_path.strip_prefix("/media/") {
        Some(rest) => {
            let mut it = rest.splitn(3, '/');
            let (c, slug, name) = (it.next()?, it.next()?, it.next()?);
            if [c, slug, name].iter().any(|p| p.is_empty() || *p == "..") {
                return None;
            }
            if c == slug { paths.content.join(c).join(name) } else { paths.content.join(c).join(slug).join(name) }
        }
        None => paths.hero_dir.as_ref()?.join(hero_path.rsplit('/').next()?),
    })
}

fn read_dir_into(root: &Path, base: &Path, out: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
    if !root.exists() {
        return Ok(());
    }
    for e in std::fs::read_dir(root)? {
        let e = e?;
        let p = e.path();
        if e.file_type()?.is_dir() {
            read_dir_into(&p, base, out)?;
        } else {
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
            out.push((format!("/{rel}"), std::fs::read(&p)?));
        }
    }
    Ok(())
}

/// A theme folder and what its theme.json says about it.
#[derive(Debug, Clone, Serialize)]
pub struct ThemeInfo {
    pub name: String,
    pub label: String,
    #[serde(skip)]
    pub dir: PathBuf,
    /// Colour schemes the theme offers, e.g. ["lagom", "gruvbox"]. Empty: one look.
    pub schemes: Vec<String>,
}

impl Paths {
    /// Where themes live: the site's first, so a site can replace a shipped theme.
    pub fn theme_dirs(&self) -> Vec<PathBuf> {
        self.site.iter().map(|s| s.join("themes")).chain([self.app.join("themes")]).collect()
    }

    /// Where collection definitions live: the program's, then the site's (which win by name).
    pub fn collection_dirs(&self) -> Vec<PathBuf> {
        [self.app.join("collections")].into_iter().chain(self.site.iter().map(|s| s.join("collections"))).collect()
    }

    /// Every installed theme, by name.
    pub fn themes(&self) -> Vec<ThemeInfo> {
        let mut out: Vec<ThemeInfo> = Vec::new();
        for dir in self.theme_dirs() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            let mut found: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.join("templates").is_dir()).collect();
            found.sort();
            for d in found {
                let name = d.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
                if out.iter().any(|t| t.name == name) {
                    continue;
                }
                let meta: serde_json::Value = std::fs::read(d.join("theme.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
                let schemes = meta["schemes"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
                out.push(ThemeInfo { label: meta["label"].as_str().unwrap_or(&name).to_string(), name, dir: d, schemes });
            }
        }
        out
    }

    /// The theme a site asked for, or the program's default.
    pub fn resolve_theme(&self, content: &Content) -> PathBuf {
        if let Some(fixed) = &self.theme_fixed {
            return fixed.clone();
        }
        let wanted = content.single("site").and_then(|d| d.str("theme")).filter(|t| !t.is_empty()).unwrap_or("default");
        let themes = self.themes();
        themes.iter().find(|t| t.name == wanted).or_else(|| themes.iter().find(|t| t.name == "default")).map(|t| t.dir.clone()).unwrap_or_else(|| self.theme.clone())
    }
}

pub fn build(paths: &Paths) -> Result<Built> {
    let mut timings = Vec::new();
    let t = std::time::Instant::now();
    let content = Content::load(&paths.content)?;
    timings.push(("load + parse content".into(), t.elapsed()));
    build_from(paths, &content, timings)
}

pub fn build_from(paths: &Paths, content: &Content, mut timings: Vec<(String, std::time::Duration)>) -> Result<Built> {
    let t = std::time::Instant::now();
    let resolved = Paths { theme: paths.resolve_theme(content), ..paths.clone() };
    let paths = &resolved;
    let cfg = SiteCfg::from_content(content, &paths.url);
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();

    // ---- assets: one stylesheet, one script, both content-hashed (cache forever)
    let theme = &paths.theme;
    let main_strings = crate::i18n::strings(theme, &cfg.default_lang.code);
    let mut css = String::new();
    for f in theme_stylesheets(theme) {
        let p = theme.join("assets/css").join(f);
        if let Ok(s) = std::fs::read_to_string(&p) {
            css.push_str(&s);
            css.push('\n');
        }
    }
    // Native cross-document view transitions: no client router needed.
    css.push_str("@view-transition{navigation:auto}\n");
    let css_url = hashed_name("site", "css", css.as_bytes());
    files.push((css_url.clone(), css.into_bytes()));

    // The site script listens for Astro's page-load event; fire it on load.
    let mut js = String::from("document.addEventListener('DOMContentLoaded',()=>document.dispatchEvent(new Event('astro:page-load')));\n");
    js.push_str(&std::fs::read_to_string(theme.join("assets/js/site.js")).unwrap_or_default());
    let js_url = hashed_name("site", "js", js.as_bytes());
    files.push((js_url.clone(), js.into_bytes()));

    // Page scripts, each loaded only by the page that needs it.
    let mut page_js = std::collections::HashMap::new();
    for name in ["blog", "cal", "social", "search"] {
        let mut bytes = std::fs::read(theme.join(format!("assets/js/{name}.js"))).unwrap_or_default();
        if name == "search" {
            let header = format!("const searchLabels = {};\n", main_strings["search"]);
            bytes.splice(..0, header.bytes());
        }
        let url = hashed_name(name, "js", &bytes);
        // A theme without this script: nothing to serve.
        if !bytes.is_empty() {
            files.push((url.clone(), bytes));
        }
        page_js.insert(name, url);
    }

    let mut preload_fonts = Vec::new();
    for e in std::fs::read_dir(theme.join("assets/fonts"))? {
        let e = e?;
        let n = e.file_name().to_string_lossy().into_owned();
        if n.contains("latin-opsz-normal") || n.contains("latin-wght-normal") {
            preload_fonts.push(format!("/assets/fonts/{n}"));
        }
        files.push((format!("/assets/fonts/{n}"), std::fs::read(e.path())?));
    }
    preload_fonts.sort_by(|a, b| b.cmp(a)); // serif first, like before
    let assets = Assets { css: css_url, js: js_url, page_js, preload_fonts };

    read_dir_into(&theme.join("public"), &theme.join("public"), &mut files)?;
    for d in &paths.static_dirs {
        read_dir_into(d, d.parent().unwrap_or(d), &mut files)?;
    }
    timings.push(("assets".into(), t.elapsed()));

    // ---- posts
    let t = std::time::Instant::now();
    let images = Images::new(paths.cache.clone());
    let published: Vec<&Doc> = content.list("posts").iter().filter(|d| d.str("status") == Some("published")).collect();
    let mut posts: Vec<Post> = published.par_iter().map(|d| make_post(d, &cfg, paths, &images)).collect();
    // Translations: only in languages the site has switched on, and only once published
    // themselves. Each is the original with its own text on top.
    let mut translated: Vec<Post> = published
        .iter()
        .flat_map(|d| {
            d.translations
                .iter()
                .filter(|t| t.str("status") == Some("published"))
                .filter(|t| cfg.languages.iter().any(|l| Some(l.code.as_str()) == t.lang.as_deref()))
                .map(move |t| d.merged(t))
        })
        .collect::<Vec<_>>()
        .par_iter()
        .map(|d| make_post(d, &cfg, paths, &images))
        .collect();
    posts.sort_by(|a, b| b.published.cmp(&a.published));
    let refs: Vec<PostRef> = posts.iter().map(|p| PostRef { id: p.id.clone(), title: p.title.clone() }).collect();
    let years: Vec<i32> = posts.iter().map(|p| p.year).collect();
    for (i, p) in posts.iter_mut().enumerate() {
        p.year_start = i == 1 || (i > 1 && years[i - 1] != p.year);
        p.prev = refs.get(i + 1).cloned();
        p.next = if i > 0 { refs.get(i - 1).cloned() } else { None };
    }
    // Each post learns its languages; a translation keeps its original's neighbours.
    for p in posts.iter_mut() {
        let mut versions = vec![(p.lang.clone(), p.url.clone())];
        versions.extend(translated.iter().filter(|t| t.id == p.id).map(|t| (t.lang.clone(), t.url.clone())));
        if versions.len() > 1 {
            p.versions = versions.iter().map(|(l, u)| Version { lang: l.clone(), url: u.clone(), current: *u == p.url }).collect();
            for t in translated.iter_mut().filter(|t| t.id == p.id) {
                t.versions = versions.iter().map(|(l, u)| Version { lang: l.clone(), url: u.clone(), current: *u == t.url }).collect();
                t.prev = p.prev.clone();
                t.next = p.next.clone();
                t.year = p.year;
            }
        }
    }
    // Series: a box above the text with every part, the current one unlinked.
    let series_box = |p: &Post, all: &[Post]| -> String {
        let (Some(series), Some((part, total, _, standfirst))) = (&p.series, &p.series_part) else { return String::new() };
        let mut parts: Vec<&Post> = all.iter().filter(|q| q.series.as_ref() == Some(series) && q.series_part.is_some()).collect();
        parts.sort_by_key(|q| q.series_part.as_ref().map(|s| s.0));
        let total = if *total > 0 { *total } else { parts.len() as u32 };
        let (series_name, kicker) = match p.lang.code.as_str() {
            "sv" => ("Serie", format!("Del {} av {}", roman(*part), roman(total))),
            "pt-PT" | "pt-BR" => ("Série", format!("Parte {} de {}", roman(*part), roman(total))),
            _ => ("Series", format!("Part {} of {}", roman(*part), roman(total))),
        };
        let mut h = format!("<aside class=\"series-intro\" aria-label=\"{series_name}: {kicker}\"><p class=\"series-kicker\">{kicker}</p><p class=\"series-label\">{series_name}</p><ol class=\"series-links\">");
        for q in parts {
            let label = q.series_part.as_ref().map(|s| s.2.clone()).filter(|l| !l.is_empty()).unwrap_or_else(|| q.title.clone());
            if q.id == p.id {
                h.push_str(&format!("<li><span aria-current=\"page\">{}</span></li>", attr_esc(&p.title)));
            } else {
                h.push_str(&format!("<li><a href=\"/blog/{}\">{}</a></li>", q.id, attr_esc(&label)));
            }
        }
        h.push_str("</ol>");
        for para in standfirst {
            h.push_str(&format!("<p class=\"standfirst\">{}</p>", attr_esc(para)));
        }
        h.push_str("</aside>");
        h
    };
    let boxes: Vec<String> = posts.iter().map(|p| series_box(p, &posts)).collect();
    for (p, b) in posts.iter_mut().zip(boxes) {
        p.series_html = b;
    }
    for t in translated.iter_mut() {
        if let Some(o) = posts.iter().find(|p| p.id == t.id) {
            if t.series_part.is_some() {
                t.series_html = series_box(t, &posts);
            } else {
                t.series_html = o.series_html.clone();
            }
        }
    }

    // Load each catalog once per build, including the default language.
    let mut catalogs = std::collections::HashMap::from([(cfg.default_lang.code.clone(), main_strings.clone())]);
    for p in posts.iter_mut().chain(translated.iter_mut()) {
        let t = catalogs.entry(p.lang.code.clone()).or_insert_with(|| crate::i18n::strings(theme, &p.lang.code));
        if let Some(m) = t["months"].as_array().filter(|m| m.len() == 12) {
            let month = m[p.published.month0() as usize].as_str().unwrap_or("");
            p.day_month = format!("{} {month}", p.published.day());
            p.pub_human = format!("{} {}", p.day_month, p.published.year());
        }
        if let Some(f) = t["footnotes"].as_str() {
            p.html = p.html.replace("<h2 id=\"footnote-label\" class=\"sr-only\">Footnotes</h2>", &format!("<h2 id=\"footnote-label\" class=\"sr-only\">{}</h2>", f.replace('<', "&lt;")));
        }
    }
    timings.push(("posts: data + hero art".into(), t.elapsed()));

    // ---- templates
    let t = std::time::Instant::now();
    let mut env = Environment::new();
    env.set_loader(minijinja::path_loader(theme.join("templates")));
    // Escape what HTML needs (& < > " '), not '/', which minijinja escapes by default.
    env.set_formatter(html_formatter);
    let ui = main_strings["ui"].clone();
    env.add_filter("ui", move |label: String| {
        ui[&label].as_str().map(str::to_owned).unwrap_or(label)
    });
    let theme_script = std::fs::read_to_string(theme.join("templates/theme.js"))
        .unwrap_or_default()
        .replace("{{ key }}", "\"blog-theme\"");
    let shake_qr = std::fs::read_to_string(theme.join("templates/shake_qr.html")).unwrap_or_default();
    let chat = chat_ctx(content);
    let year = Utc::now().year();
    let shared = context! {
        site => JV::from(minijinja::value::Serde(&cfg)),
        assets => context!{ search_js => &assets.page_js["search"], css => &assets.css, js => &assets.js, blog_js => &assets.page_js["blog"], cal_js => &assets.page_js["cal"], social_js => &assets.page_js["social"], preload_fonts => &assets.preload_fonts },
        theme_script => theme_script,
        shake_qr => shake_qr,
        chat => JV::from(minijinja::value::Serde(&chat)),
        year => year,
        version => VERSION,
        t => JV::from(minijinja::value::Serde(&main_strings)),
    };
    let tmpl = env.get_template("post.html").context("post.html")?;
    let rendered: Vec<(String, Vec<u8>)> = posts
        .par_iter()
        .chain(translated.par_iter())
        .map(|p| {
            let page = post_page(p, &cfg, paths);
            let t = &catalogs[&p.lang.code];
            let html = tmpl.render(context! { page => JV::from(minijinja::value::Serde(&page)), post => JV::from(minijinja::value::Serde(p)), t => JV::from(minijinja::value::Serde(&t)), ..shared.clone() })?;
            Ok((p.url.clone(), html.into_bytes()))
        })
        .collect::<Result<_>>()?;
    files.extend(rendered);
    timings.push(("render post pages".into(), t.elapsed()));

    let t = std::time::Instant::now();
    let mut tags: Vec<String> = posts.iter().flat_map(|p| p.tags.iter().map(|t| t.name.clone())).collect();
    tags.sort_unstable();
    tags.dedup();
    let blog_ld = json!({
        "@context": "https://schema.org", "@type": "Blog", "name": cfg.feed_title, "url": format!("{}/blog", cfg.url),
        "author": {"@id": format!("{}/#person", cfg.url)},
        "blogPost": posts.iter().map(|p| json!({"@type": "BlogPosting", "headline": p.title, "url": format!("{}/blog/{}", cfg.url, p.id), "datePublished": p.pub_iso})).collect::<Vec<_>>(),
    });
    let blog_page = json!({
        "title": format!("blog // {}", cfg.short_name),
        "description": if cfg.blog_description.is_empty() { format!("Writing by {}.", cfg.author) } else { cfg.blog_description.clone() },
        "canonical": format!("{}/blog", cfg.url), "og_type": "website", "og_image": format!("{}/img/og/blog.png", cfg.url),
        "accent": "aqua", "section": "/blog", "json_ld": [blog_ld.to_string().replace("</", "<\\/")],
    });
    let html = env.get_template("blog.html")?.render(context! {
        page => JV::from(minijinja::value::Serde(&blog_page)), posts => JV::from(minijinja::value::Serde(&posts)), tags => tags, ..shared.clone()
    })?;
    files.push(("/blog".into(), html.into_bytes()));
    timings.push(("blog index, feeds, sitemap".into(), t.elapsed()));

    let t = std::time::Instant::now();
    let ctx = crate::pages::Ctx {
        search: std::cell::RefCell::new(vec![json!({
            "url": "/blog", "title": blog_page["title"], "excerpt": blog_page["description"]
        })]),
        cfg: &cfg, content, paths, env: &env, shared: &shared, images: &images, posts: &posts };
    let social = crate::social::Archive::load(&crate::pages::archive_path(paths), content.single("social").map(|d| &d.fields));
    let pages = crate::pages::render_all(&ctx, social.as_ref())?;
    let rendered: std::collections::HashSet<String> = pages.iter().map(|(route, _)| route.clone()).collect();
    files.extend(pages);
    files.extend(feeds(&posts, &translated, &cfg, content, &rendered));
    files.push(("/search-pages.json".into(), serde_json::to_vec(&ctx.search.into_inner())?));
    timings.push(("other pages".into(), t.elapsed()));

    let t = std::time::Instant::now();
    files.extend(media_files(&paths.content)?);
    files.extend(images.files.into_inner().unwrap());
    crate::brand::defaults(&mut files, &cfg, crate::og::style_for(&paths.theme, &cfg.scheme).as_ref());
    timings.push(("media + images".into(), t.elapsed()));

    // ---- share images: a hand-made img/og/<slug>.png wins; otherwise the theme draws one.
    let t = std::time::Instant::now();
    if let Some(style) = crate::og::style_for(&paths.theme, &cfg.scheme) {
        let host = cfg.url.split("://").nth(1).unwrap_or(&cfg.url).trim_end_matches('/').to_string();
        let have: std::collections::HashSet<String> = files.iter().map(|(k, _)| k.clone()).collect();
        let cards: Vec<(String, Vec<u8>)> = published
            .par_iter()
            .filter_map(|d| {
                let url = format!("/og/{}.png", d.slug);
                if have.contains(&url) {
                    return None;
                }
                if let Some(own) = files.iter().find(|(k, _)| *k == format!("/img/og/{}.png", d.slug)) {
                    return Some((url, own.1.clone()));
                }
                let title = d.str("title").unwrap_or(&d.slug);
                let kicker = d.fields.get("tags").and_then(Value::as_array).and_then(|a| a.first()).and_then(Value::as_str).unwrap_or("blog");
                let art = d.str("hero_path").and_then(|h| hero_file(paths, h));
                let card = crate::og::Card { title, kicker, author: &cfg.author, host: &host, art: art.as_deref() };
                crate::og::card(&style, &paths.cache, &card).map(|png| (url, png))
            })
            .collect();
        files.extend(cards);
        // The start page and the pages, unless the site has its own image for them.
        let mut more: Vec<(String, String)> = Vec::new();
        if !have.contains("/img/og/index.png") {
            more.push(("/og/index.png".into(), cfg.name.clone()));
        }
        for d in content.list("pages").iter().filter(|d| d.str("status") == Some("published")) {
            more.push((format!("/og/pages/{}.png", d.slug), d.str("title").unwrap_or(&d.slug).to_string()));
        }
        let more: Vec<(String, Vec<u8>)> = more
            .par_iter()
            .filter_map(|(url, title)| {
                let card = crate::og::Card { title, kicker: "", author: &cfg.author, host: &host, art: None };
                crate::og::card(&style, &paths.cache, &card).map(|png| (url.clone(), png))
            })
            .collect();
        files.extend(more);
    }
    timings.push(("share images".into(), t.elapsed()));

    let files = files.into_iter().map(|(k, v)| (k, Arc::new(v))).collect();
    Ok(Built { files, timings, social })
}

fn chat_ctx(c: &Content) -> Option<Value> {
    let d = c.single("chat")?;
    if d.fields.get("enabled").and_then(Value::as_bool) != Some(true) || d.str("endpoint").is_none() {
        return None;
    }
    let g = |k: &str, def: &str| d.str(k).unwrap_or(def).to_string();
    Some(json!({
        "name": g("title", "Assistant"), "endpoint": g("endpoint", ""), "avatar": g("avatar", ""),
        "busy": g("busy_message", ""), "launcher": g("launcher", "ask"), "tagline": g("tagline", ""),
        "greeting": g("greeting", ""), "placeholder": g("placeholder", ""),
    }))
}

fn make_post(d: &Doc, cfg: &SiteCfg, paths: &Paths, images: &Images) -> Post {
    let (lang, url) = match &d.lang {
        Some(code) => {
            let l = crate::i18n::language(code);
            let url = format!("/blog/{}/{}", d.slug, l.url);
            (l, url)
        }
        // An original written in another language than the site's main one says so.
        None => match d.str("language").map(str::trim).filter(|c| !c.is_empty() && crate::i18n::valid_code(c) && !c.eq_ignore_ascii_case(&cfg.default_lang.code)) {
            Some(code) => (crate::i18n::language(code), format!("/blog/{}", d.slug)),
            None => (cfg.default_lang.clone(), format!("/blog/{}", d.slug)),
        },
    };
    let headings = html::extract_headings(&d.blocks);
    let html = html::render_blocks(&d.blocks, &headings);
    let mtime = Utc.timestamp_opt(d.modified_at, 0).single().unwrap_or_else(Utc::now);
    let published = parse_date(d.str("published_at")).unwrap_or(mtime);
    let updated = parse_date(d.str("revised_at")).unwrap_or(mtime);
    let modified = published.max(updated);
    let words = count_words(&d.blocks);
    let tags: Vec<Tag> = d
        .fields
        .get("tags")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(|t| Tag { name: t.into(), hue: cfg.tag_hue(t).into() }).collect())
        .unwrap_or_default();
    let hero = d.str("hero_path").and_then(|h| hero_image(paths, h, images));
    let summary = d.str("summary").filter(|s| !s.is_empty()).map(String::from);
    // The hand-written summary first, then the SEO description (lib/posts.ts).
    let seo = d.fields.get("seo").and_then(|v| v.get("description")).and_then(Value::as_str).filter(|s| !s.is_empty());
    let description = summary.clone().or(seo.map(String::from)).or(d.str("seo_description").map(String::from)).unwrap_or_default();
    let body = plain_text(&d.blocks);
    let title = d.str("title").unwrap_or(&d.slug).to_string();
    let og_image = format!("{}/og/{}.png", cfg.url, d.slug);
    Post {
        id: d.slug.clone(),
        url,
        translated: d.lang.is_some(),
        lang,
        versions: Vec::new(),
        excerpt: summary.unwrap_or_else(|| description.clone()),
        description,
        pub_iso: iso(&published),
        pub_human: human_date(&published),
        day_month: human_date(&published).rsplit_once(' ').map(|(a, _)| a.to_string()).unwrap_or_default(),
        year: published.year(),
        year_start: false,
        words: body.split_whitespace().count(),
        body,
        mod_iso: iso(&modified),
        published,
        tags,
        minutes: ((words as f64 / 220.0 + 0.5).floor() as u64).max(1),
        hero,
        toc: headings.iter().filter(|h| h.depth == 2 || h.depth == 3).cloned().collect(),
        html,
        series: d.str("series").map(String::from),
        series_html: String::new(),
        // (part, parts in all, this part's short label, the standfirst paragraphs)
        series_part: d.str("series").and_then(|_| {
            let n = |k: &str| d.fields.get(k).and_then(Value::as_u64).map(|v| v as u32);
            let standfirst = d.fields.get("standfirst").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
            Some((n("part")?, n("parts_total").unwrap_or(0), d.str("series_label").unwrap_or("").to_string(), standfirst))
        }),
        prev: None,
        next: None,
        og_image,
        headings,
        doc_hash: d.hash.clone(),
        title,
    }
}

fn post_page(p: &Post, cfg: &SiteCfg, paths: &Paths) -> Value {
    let url = format!("{}{}", cfg.url, p.url);
    let mut ld = serde_json::Map::new();
    ld.insert("@context".into(), "https://schema.org".into());
    ld.insert("@type".into(), "BlogPosting".into());
    ld.insert("headline".into(), p.title.clone().into());
    ld.insert("description".into(), p.description.clone().into());
    ld.insert("datePublished".into(), p.pub_iso.clone().into());
    ld.insert("dateModified".into(), p.mod_iso.clone().into());
    ld.insert("url".into(), url.clone().into());
    ld.insert("author".into(), cfg.person());
    ld.insert("publisher".into(), cfg.person());
    ld.insert("image".into(), p.og_image.clone().into());
    ld.insert("mainEntityOfPage".into(), json!({"@type": "WebPage", "@id": url}));
    ld.insert("wordCount".into(), p.words.into());
    if !p.tags.is_empty() {
        ld.insert("keywords".into(), p.tags.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ").into());
    }
    ld.insert("inLanguage".into(), p.lang.code.clone().into());
    if p.translated {
        ld.insert("translationOfWork".into(), json!({"@id": format!("{}/blog/{}", cfg.url, p.id)}));
    }
    // Search engines: every language of this post, and which one to show when none fits.
    let mut alternates: Vec<Value> = p.versions.iter().map(|v| json!({"lang": v.lang.code, "href": format!("{}{}", cfg.url, v.url)})).collect();
    if !alternates.is_empty() {
        alternates.push(json!({"lang": "x-default", "href": format!("{}/blog/{}", cfg.url, p.id)}));
    }
    let crumbs = json!({"@context": "https://schema.org", "@type": "BreadcrumbList", "itemListElement": [
        {"@type": "ListItem", "position": 1, "name": "Home", "item": format!("{}/", cfg.url)},
        {"@type": "ListItem", "position": 2, "name": "Blog", "item": format!("{}/blog", cfg.url)},
        {"@type": "ListItem", "position": 3, "name": p.title, "item": url},
    ]});
    // JSON inside <script>: "</" must not close the tag early.
    let ld_str = |v: &Value| v.to_string().replace("</", "<\\/");
    json!({
        "title": format!("{} // {}", p.title, cfg.short_name),
        "description": p.description,
        "canonical": url,
        "og_type": "article",
        "og_image": p.og_image,
        "accent": "aqua",
        "section": "/blog",
        "article": {"published": p.pub_iso, "modified": p.mod_iso, "tags": p.tags.iter().map(|t| &t.name).collect::<Vec<_>>()},
        "capsule": paths.gemini.as_ref().map(|g| format!("{g}/blog/{}.gmi", p.id)),
        "prev": p.prev.as_ref().map(|r| format!("/blog/{}", r.id)),
        "next": p.next.as_ref().map(|r| format!("/blog/{}", r.id)),
        "json_ld": [ld_str(&Value::Object(ld)), ld_str(&crumbs)],
        "lang": p.lang.code,
        "og_locale": p.lang.og,
        "og_locale_alternates": p.versions.iter().filter(|v| !v.current).map(|v| v.lang.og.clone()).collect::<Vec<_>>(),
        "alternates": alternates,
    })
}

fn xml_esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// RSS, Atom, sitemap and the search index: the same shapes LagomCMS 2 publishes.
fn feeds(posts: &[Post], translated: &[Post], cfg: &SiteCfg, content: &Content, rendered: &std::collections::HashSet<String>) -> Vec<(String, Vec<u8>)> {
    let email = content.single("site").and_then(|d| d.str("feed_email")).unwrap_or("");
    let link = |p: &Post| format!("{}/blog/{}", cfg.url, p.id);
    let mut rss = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><rss version="2.0"><channel><title>{}</title><description>{}</description><link>{}/</link>"#,
        xml_esc(&cfg.feed_title), xml_esc(&cfg.feed_description), cfg.url
    );
    for p in posts {
        let l = link(p);
        rss.push_str(&format!(
            r#"<item><title>{}</title><link>{l}</link><guid isPermaLink="true">{l}</guid><description>{}</description><pubDate>{}</pubDate>"#,
            xml_esc(&p.title), xml_esc(&p.description), p.published.format("%a, %d %b %Y %H:%M:%S GMT")
        ));
        for t in &p.tags {
            rss.push_str(&format!("<category>{}</category>", xml_esc(&t.name)));
        }
        rss.push_str(&format!("<author>{email} ({})</author></item>", cfg.author));
    }
    rss.push_str("</channel></rss>");

    let author = format!("<author><name>{}</name><uri>{}</uri><email>{email}</email></author>", cfg.author, cfg.url);
    let updated = posts.first().map(|p| p.pub_iso.clone()).unwrap_or_else(|| iso(&Utc::now()));
    let mut atom = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<feed xmlns=\"http://www.w3.org/2005/Atom\">\n  <title>{}</title>\n  <subtitle>{}</subtitle>\n  <link href=\"{u}/atom.xml\" rel=\"self\" type=\"application/atom+xml\" />\n  <link href=\"{u}\" rel=\"alternate\" type=\"text/html\" />\n  <id>{u}/</id>\n  <updated>{updated}</updated>\n  {author}",
        xml_esc(&cfg.feed_title), xml_esc(&cfg.feed_description), u = cfg.url
    );
    for p in posts {
        let l = link(p);
        let cats: String = p.tags.iter().map(|t| format!("<category term=\"{}\" />", xml_esc(&t.name))).collect();
        atom.push_str(&format!(
            "\n  <entry>\n    <title>{}</title>\n    <link href=\"{l}\" rel=\"alternate\" />\n    <id>{l}</id>\n    <published>{d}</published>\n    <updated>{d}</updated>\n    <summary>{}</summary>\n    {author}\n    {cats}\n  </entry>",
            xml_esc(&p.title), xml_esc(&p.description), d = p.pub_iso
        ));
    }
    atom.push_str("\n</feed>\n");

    // The pages this build made: the usual ones in their usual order, then any others.
    let usual = ["/", "/about", "/cv", "/portfolio", "/portfolio/clients", "/contact", "/blog", "/social"];
    let made = |p: &str| p == "/blog" || rendered.contains(if p == "/" { "/index" } else { p });
    let mut others: Vec<&String> = rendered.iter().filter(|r| !r.contains('.') && *r != "/index" && *r != "/404" && !usual.contains(&r.as_str())).collect();
    others.sort();
    let mut urls: Vec<String> = usual
        .iter()
        .copied()
        .filter(|p| made(p))
        .chain(others.iter().map(|s| s.as_str()))
        .map(|p| format!("<url><loc>{}{}</loc></url>", cfg.url, p))
        .collect();
    for p in posts.iter().chain(translated) {
        // A post in more than one language lists all of them, itself included.
        let langs: String = if p.versions.len() > 1 {
            let mut l: String = p.versions.iter().map(|v| format!("<xhtml:link rel=\"alternate\" hreflang=\"{}\" href=\"{}{}\"/>", v.lang.code, cfg.url, v.url)).collect();
            l.push_str(&format!("<xhtml:link rel=\"alternate\" hreflang=\"x-default\" href=\"{}/blog/{}\"/>", cfg.url, p.id));
            l
        } else {
            String::new()
        };
        urls.push(format!("<url><loc>{}{}</loc><lastmod>{}</lastmod>{langs}</url>", cfg.url, p.url, &p.mod_iso[..10]));
    }
    let sitemap = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\"{}>\n  {}\n</urlset>\n",
        if urls.iter().any(|u| u.contains("<xhtml:")) { " xmlns:xhtml=\"http://www.w3.org/1999/xhtml\"" } else { "" },
        urls.join("\n  ")
    );

    let index: Vec<Value> = posts
        .iter()
        .map(|p| json!({"slug": p.id, "title": p.title, "excerpt": p.excerpt, "date": p.pub_iso,
                        "tags": p.tags.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(","), "body": p.body}))
        .collect();

    vec![
        ("/rss.xml".into(), rss.into_bytes()),
        ("/atom.xml".into(), atom.into_bytes()),
        ("/sitemap.xml".into(), sitemap.into_bytes()),
        ("/search-index.json".into(), serde_json::to_vec(&index).unwrap()),
    ]
}

/// Uploaded files next to documents, at /media/<collection>/<slug>/<file> as LagomCMS 2 serves them.
/// A singleton's slug is its collection's name.
fn media_files(root: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    let mut out = Vec::new();
    for c in std::fs::read_dir(root)? {
        let c = c?;
        if !c.file_type()?.is_dir() {
            continue;
        }
        let cname = c.file_name().to_string_lossy().into_owned();
        for e in std::fs::read_dir(c.path())? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            if e.file_type()?.is_dir() {
                for f in std::fs::read_dir(e.path())? {
                    let f = f?;
                    let fname = f.file_name().to_string_lossy().into_owned();
                    if f.file_type()?.is_file() && !fname.ends_with(".md") {
                        out.push((format!("/media/{cname}/{name}/{fname}"), std::fs::read(f.path())?));
                    }
                }
            } else if !name.ends_with(".md") {
                out.push((format!("/media/{cname}/{cname}/{name}"), std::fs::read(e.path())?));
            }
        }
    }
    Ok(out)
}

/// Escape what HTML needs (& < > " '), not '/', which minijinja escapes by default.
pub fn html_formatter(out: &mut minijinja::Output, state: &mut minijinja::State, value: &JV) -> Result<(), minijinja::Error> {
    if value.is_safe() || value.is_undefined() || value.is_none() {
        return minijinja::escape_formatter(out, state, value);
    }
    if *state.auto_escape() == minijinja::AutoEscape::None {
        return minijinja::escape_formatter(out, state, value);
    }
    let s = value.to_string();
    let mut last = 0;
    for (i, b) in s.bytes().enumerate() {
        let r = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            b'\'' => "&#39;",
            _ => continue,
        };
        out.write_str(&s[last..i])?;
        out.write_str(r)?;
        last = i + 1;
    }
    out.write_str(&s[last..])?;
    Ok(())
}

fn roman(n: u32) -> String {
    let table = [(10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I")];
    let (mut n, mut out) = (n, String::new());
    for (v, r) in table {
        while n >= v {
            out.push_str(r);
            n -= v;
        }
    }
    out
}

/// Text for HTML, quotes included, the way the templates escape it.
fn attr_esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// A theme's stylesheets in order: theme.json's "css" list, or every file in assets/css by name.
fn theme_stylesheets(theme: &Path) -> Vec<String> {
    let meta: serde_json::Value = std::fs::read(theme.join("theme.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    if let Some(list) = meta["css"].as_array() {
        return list.iter().filter_map(|v| v.as_str().map(String::from)).collect();
    }
    let mut files: Vec<String> = std::fs::read_dir(theme.join("assets/css"))
        .map(|rd| rd.flatten().filter_map(|e| e.file_name().to_str().filter(|n| n.ends_with(".css")).map(String::from)).collect())
        .unwrap_or_default();
    files.sort();
    files
}
