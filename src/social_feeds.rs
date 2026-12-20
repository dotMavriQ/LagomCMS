//! Publish the latest social posts alongside the page, without polling the instance.
use crate::{
    site::SiteCfg,
    social::{Archive, esc},
};
use serde_json::Value;

fn link(v: &Value) -> Option<&str> {
    v.as_str()
        .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
}

fn body(p: &Value, url: &str) -> String {
    let warning = p["spoiler_text"].as_str().unwrap_or("").trim();
    if !warning.is_empty() || p["sensitive"] == true {
        let label = if warning.is_empty() {
            "Sensitive content"
        } else {
            warning
        };
        return format!(r#"<p>⚠ {} · <a href="{url}">↗</a></p>"#, esc(label));
    }
    let mut html = ammonia::clean(p["content"].as_str().unwrap_or(""));
    for m in p["media"].as_array().into_iter().flatten().take(4) {
        let Some(src) = link(&m["url"]) else { continue };
        let src = esc(src);
        let alt = esc(m["description"].as_str().unwrap_or(""));
        if m["type"] == "image" {
            html.push_str(&format!(
                r#"<p><a href="{src}"><img src="{src}" alt="{alt}"></a></p>"#
            ));
        } else {
            let tag = if m["type"] == "audio" {
                "audio"
            } else {
                "video"
            };
            html.push_str(&format!(r#"<p><{tag} controls preload="none" src="{src}"></{tag}> <a href="{src}">▶ {alt}</a></p>"#));
        }
    }
    html
}

pub fn render(cfg: &SiteCfg, archive: Option<&Archive>) -> Vec<(String, Vec<u8>)> {
    let base = format!("{}/social", esc(cfg.url.trim_end_matches('/')));
    let name = esc(&cfg.name);
    let mut rss = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><rss version="2.0" xmlns:atom="http://www.w3.org/2005/Atom"><channel><title>Social · {name}</title><link>{base}</link><description>Social · {name}</description><atom:link href="{base}/rss.xml" rel="self" type="application/rss+xml"/>"#
    );
    let mut entries = String::new();
    let mut updated = chrono::DateTime::UNIX_EPOCH;
    for p in archive.into_iter().flat_map(|a| &a.posts).take(50) {
        let Some(url) = link(&p["url"]) else { continue };
        let Ok(date) = chrono::DateTime::parse_from_rfc3339(p["created_at"].as_str().unwrap_or(""))
        else {
            continue;
        };
        updated = updated.max(date.to_utc());
        let url = esc(url);
        let id = p["id"]
            .as_str()
            .map(|id| format!("{base}#{}", esc(id)))
            .unwrap_or_else(|| url.clone());
        let author = esc(p["account"]["acct"].as_str().unwrap_or(""));
        let content = esc(&body(p, &url));
        let iso = date.to_rfc3339();
        let title = format!("@{author} · {}", date.format("%Y-%m-%d %H:%M"));
        rss.push_str(&format!(r#"<item><title>{title}</title><guid isPermaLink="false">{id}</guid><link>{url}</link><pubDate>{}</pubDate><description>{content}</description></item>"#, date.to_utc().to_rfc2822()));
        entries.push_str(&format!(r#"<entry><id>{id}</id><title>{title}</title><author><name>@{author}</name></author><link href="{url}"/><published>{iso}</published><updated>{iso}</updated><content type="html">{content}</content></entry>"#));
    }
    rss.push_str("</channel></rss>");
    let atom = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><feed xmlns="http://www.w3.org/2005/Atom"><title>Social · {name}</title><id>{base}</id><link href="{base}"/><link rel="self" href="{base}/atom.xml"/><updated>{}</updated><author><name>{name}</name></author>{entries}</feed>"#,
        updated.to_rfc3339()
    );
    [("atom",atom),("rss",rss)].into_iter().map(|(kind,mut xml)|{
        xml.retain(|c| matches!(c,'\t'|'\n'|'\r'|' '..='\u{d7ff}'|'\u{e000}'..='\u{fffd}'|'\u{10000}'..='\u{10ffff}'));
        (format!("/social/{kind}.xml"),xml.into_bytes())
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn safe_html_and_content_warnings() {
        let mut p = json!({"content":"<p>Text</p><script>bad()</script>",
            "media":[{"type":"image","url":"https://example.org/image","description":"A & B"},
                     {"type":"video","url":"javascript:bad()"}]});
        let html = body(&p, "https://example.org/post");
        assert!(html.contains("A &amp; B") && html.contains("Text"));
        assert!(!html.contains("bad()"));
        p["sensitive"] = true.into();
        assert!(!body(&p, "https://example.org/post").contains("image"));
        p["spoiler_text"] = "A warning".into();
        let html = body(&p, "https://example.org/post");
        assert!(html.contains("A warning") && !html.contains("Text"));
    }
}
