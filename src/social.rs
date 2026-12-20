//! The fediverse archive behind /social: posts kept in a JSON file by the sync job, paged
//! and filtered by hashtag. The same render is used for the page and for "load more".

use std::path::Path;

use chrono::DateTime;
use serde_json::{Value, json};

#[derive(Debug, Clone, Default)]
pub struct Settings {
    pub host: String,
    pub acct: String,
    pub profile_url: String,
    pub media_host: String,
    pub per_page: usize,
}

impl Settings {
    pub fn from_fields(f: Option<&serde_json::Map<String, Value>>) -> Self {
        let g = |k: &str| f.and_then(|f| f.get(k)).and_then(Value::as_str).unwrap_or("").to_string();
        let acct = f
            .and_then(|f| f.get("accounts"))
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(|a| a.get("acct"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim_start_matches('@')
            .to_string();
        Settings {
            host: g("instance").trim_end_matches('/').to_string(),
            acct,
            profile_url: g("profile_url"),
            media_host: g("media_host"),
            per_page: f.and_then(|f| f.get("posts_per_page")).and_then(Value::as_u64).unwrap_or(20).max(1) as usize,
        }
    }

    pub fn host_name(&self) -> String {
        self.host.split("://").nth(1).unwrap_or("").split('/').next().unwrap_or("").to_string()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Archive {
    pub posts: Vec<Value>,
}

impl Archive {
    pub fn load(path: &Path, fields: Option<&serde_json::Map<String, Value>>) -> Option<Self> {
        let v: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        // A saved rule change hides the old snapshot until the new sync succeeds.
        let rules = crate::social_sync::Rules::from(fields);
        if v["rules"].as_str()? != rules.fingerprint() {
            return None;
        }
        Some(Archive { posts: v.get("posts")?.as_array()?.clone() })
    }

    pub fn page(&self, n: usize, per: usize) -> Value {
        let total = self.posts.len();
        let pages = total.div_ceil(per).max(1);
        let n = n.max(1);
        let data: Vec<&Value> = self.posts.iter().skip((n - 1) * per).take(per).collect();
        json!({"data": data, "page": n, "pages": pages, "total": total, "next": if n < pages { Some(n + 1) } else { None }})
    }

    pub fn tagged(&self, tag: &str) -> Vec<&Value> {
        let want = norm(tag);
        self.posts
            .iter()
            .filter(|p| tags_of(p.get("content").and_then(Value::as_str).unwrap_or("")).contains(&want))
            .collect()
    }
}

fn norm(t: &str) -> String {
    t.to_lowercase()
}

static A_TAG: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| regex::Regex::new(r"(?i)<a\b[^>]*>").unwrap());
static IS_TAG: once_cell::sync::Lazy<regex::Regex> =
    once_cell::sync::Lazy::new(|| regex::Regex::new(r#"(?i)class="[^"]*\bhashtag\b|rel="[^"]*\btag\b"#).unwrap());
static DATA_TAG: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| regex::Regex::new(r#"(?i)data-tag="([^"]+)""#).unwrap());
static HREF_TAG: once_cell::sync::Lazy<regex::Regex> =
    once_cell::sync::Lazy::new(|| regex::Regex::new(r#"(?i)href="[^"]*/tags?/([^"/?#]+)"#).unwrap());

/// The hashtags a post carries, read from the instance's own hashtag links.
pub fn tags_of(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    for m in A_TAG.find_iter(html) {
        let a = m.as_str();
        if !IS_TAG.is_match(a) {
            continue;
        }
        let tag = DATA_TAG.captures(a).or_else(|| HREF_TAG.captures(a)).map(|c| c[1].to_string());
        if let Some(t) = tag {
            let t = norm(&percent_decode(&t));
            if !out.contains(&t) {
                out.push(t);
            }
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl Settings {
    /// Images on the configured media host go through the server's small-copy endpoint.
    pub fn sized(&self, url: &str, width: u32) -> String {
        let host = url.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or("");
        if !self.media_host.is_empty() && host == self.media_host {
            return format!("/api/v1/social/image?src={}&w={width}", url_encode(url));
        }
        url.to_string()
    }

    fn handle_of(&self, acct: &str) -> String {
        if acct.contains('@') || self.host.is_empty() { format!("@{acct}") } else { format!("@{acct}@{}", self.host_name()) }
    }

    pub fn render_post(&self, post: &Value, lead: bool) -> String {
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let account = post.get("account").cloned().unwrap_or(Value::Null);
        let acct = s(&account, "acct");
        let name = Some(s(&account, "display_name")).filter(|n| !n.is_empty()).unwrap_or_else(|| acct.clone());
        let created = s(post, "created_at");
        let human = DateTime::parse_from_rfc3339(&created).map(|d| crate::site::human_date(&d.to_utc())).unwrap_or_default();
        let date = format!(r#"<time datetime="{}">{human}</time>"#, esc(&created));
        let url = s(post, "url");
        let mut out = format!(
            r#"<article class="sp" data-acct="{a}"><header class="sp__head"><button type="button" class="sp__author" data-profile="{a}" aria-haspopup="dialog"><img class="sp__avatar" src="{av}" alt="" width="44" height="44" loading="lazy" decoding="async"><span class="sp__who"><span class="sp__name">{n}</span><span class="sp__handle">{h}</span></span></button>"#,
            a = esc(&acct),
            av = esc(&self.sized(&s(&account, "avatar"), 96)),
            n = esc(&name),
            h = esc(&self.handle_of(&acct)),
        );
        if url.is_empty() {
            out.push_str(&format!(r#"<span class="sp__date">{date}</span>"#));
        } else {
            out.push_str(&format!(
                r#"<a class="sp__date" href="{}" target="_blank" rel="noopener">{date}<span class="sr-only"> (open post on the fediverse, new tab)</span></a>"#,
                esc(&url)
            ));
        }
        out.push_str(&format!(r#"</header><div class="sp__body">{}</div>"#, s(post, "content")));
        let media: Vec<&Value> = post.get("media").and_then(Value::as_array).map(|m| m.iter().take(4).collect()).unwrap_or_default();
        if !media.is_empty() {
            out.push_str(&self.render_media(post, &media, lead));
        }
        out.push_str("</article>");
        out
    }

    fn render_media(&self, post: &Value, media: &[&Value], lead: bool) -> String {
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let cw = s(post, "spoiler_text").trim().to_string();
        let sensitive = post.get("sensitive").and_then(Value::as_bool).unwrap_or(false);
        let mut items = String::new();
        for (i, m) in media.iter().enumerate() {
            let alt = s(m, "description").trim().to_string();
            let kind = s(m, "type");
            if kind == "video" || kind == "gifv" {
                items.push_str(&format!(
                    r#"<div class="sp-media__item"><video src="{}" poster="{}" {} playsinline preload="none"{}></video></div>"#,
                    esc(&s(m, "url")),
                    esc(&self.sized(&s(m, "preview_url"), 960)),
                    if kind == "gifv" { "autoplay loop muted" } else { "controls" },
                    if alt.is_empty() { String::new() } else { format!(r#" aria-label="{}""#, esc(&alt)) }
                ));
                continue;
            }
            let label = format!("Open image {} of {}{}", i + 1, media.len(), if alt.is_empty() { String::new() } else { format!(": {alt}") });
            let wh = match (m.get("width").and_then(Value::as_u64), m.get("height").and_then(Value::as_u64)) {
                (Some(w), Some(h)) if w > 0 && h > 0 => format!(r#" width="{w}" height="{h}""#),
                _ => String::new(),
            };
            items.push_str(&format!(
                r#"<div class="sp-media__item"><button type="button" class="sp-media__open" data-full="{}" data-alt="{}" aria-label="{}"><img src="{}" alt="{}"{wh} {} decoding="async"></button></div>"#,
                esc(&s(m, "url")),
                esc(&alt),
                esc(&label),
                esc(&self.sized(&s(m, "preview_url"), 960)),
                esc(&alt),
                if lead && i == 0 { r#"loading="eager" fetchpriority="high""# } else { r#"loading="lazy""# },
            ));
        }
        let label = if cw.is_empty() { "sensitive content".to_string() } else { cw.clone() };
        let veil = if sensitive {
            format!(
                r#"<button type="button" class="sp-cw" aria-label="Show media: {l}"><span class="sp-cw__title">{l}</span><span class="sp-cw__hint">show media</span></button>"#,
                l = esc(&label)
            )
        } else {
            String::new()
        };
        format!(
            r#"<div class="sp-media" data-count="{}"{}{}>{items}{veil}</div>"#,
            media.len(),
            if sensitive { " data-cw" } else { "" },
            if cw.is_empty() { String::new() } else { format!(r#" data-cw-label="{}""#, esc(&cw)) }
        )
    }
}
