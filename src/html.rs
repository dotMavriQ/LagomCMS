//! Blocks to HTML: a port of the site's lib/blocks.ts, producing the markup its
//! stylesheet expects (footnotes, callouts, figures, galleries, embeds, keycaps).

use std::collections::HashMap;

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;

use crate::highlight::{code_to_html, esc};

#[derive(Debug, Clone, serde::Serialize)]
pub struct Heading {
    pub depth: u64,
    pub slug: String,
    pub text: String,
}

struct Ctx<'h> {
    footnote_refs: HashMap<String, usize>,
    /// How often each footnote has been cited so far: the 2nd citation gets `fnref-x-2`.
    footnote_uses: HashMap<String, usize>,
    ref_order: Vec<String>,
    footnote_defs: Vec<(String, String)>,
    headings: &'h [Heading],
    heading_index: usize,
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}
fn arr<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

/// ++Ctrl+C++ => <kbd class="keys"><kbd>Ctrl</kbd>+<kbd>C</kbd></kbd>. Runs on escaped text,
/// never inside inline code.
fn keys_to_html(escaped: &str) -> String {
    // (?<![\w+])\+\+([^\s+](?:[^+\n]|\+(?!\+))*?)\+\+(?![\w+]) without look-around:
    static KEYS: Lazy<Regex> = Lazy::new(|| Regex::new(r"\+\+([^\s+](?:[^+\n]|\+[^+])*?)\+\+").unwrap());
    if !escaped.contains("++") {
        return escaped.to_string();
    }
    let bytes = escaped.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'+';
    let mut out = String::with_capacity(escaped.len());
    let mut last = 0;
    let mut pos = 0;
    while let Some(m) = KEYS.captures_at(escaped, pos) {
        let whole = m.get(0).unwrap();
        let before_ok = whole.start() == 0 || !word(bytes[whole.start() - 1]);
        let after_ok = whole.end() >= bytes.len() || !word(bytes[whole.end()]);
        if !(before_ok && after_ok) {
            pos = whole.start() + 1;
            continue;
        }
        out.push_str(&escaped[last..whole.start()]);
        let caps: Vec<String> = m[1]
            .split('+')
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(|k| format!("<kbd>{}</kbd>", if k == "Plus" { "+" } else { k }))
            .collect();
        out.push_str(&format!("<kbd class=\"keys\">{}</kbd>", caps.join("<span class=\"keys__plus\">+</span>")));
        last = whole.end();
        pos = whole.end();
    }
    out.push_str(&escaped[last..]);
    out
}

fn spans_to_html(spans: &[Value], ctx: &mut Ctx) -> String {
    let mut out = String::new();
    for sp in spans {
        if s(sp, "type") == Some("footnote_reference") {
            let label = s(sp, "label").unwrap_or("").to_string();
            let n = match ctx.footnote_refs.get(&label) {
                Some(&n) => n,
                None => {
                    let n = ctx.footnote_refs.len() + 1;
                    ctx.footnote_refs.insert(label.clone(), n);
                    ctx.ref_order.push(label.clone());
                    n
                }
            };
            let uses = ctx.footnote_uses.entry(label.clone()).or_insert(0);
            *uses += 1;
            let l = esc(&label);
            let id = if *uses == 1 { format!("user-content-fnref-{l}") } else { format!("user-content-fnref-{l}-{uses}") };
            out.push_str(&format!(
                "<sup><a href=\"#user-content-fn-{l}\" id=\"{id}\" data-footnote-ref aria-describedby=\"footnote-label\">{n}</a></sup>"
            ));
            continue;
        }
        let marks: Vec<&str> = arr(sp, "marks").iter().filter_map(Value::as_str).collect();
        let mut text = esc(s(sp, "text").unwrap_or(""));
        if !marks.contains(&"code") {
            text = keys_to_html(&text);
        }
        for m in &marks {
            text = match *m {
                "strong" => format!("<strong>{text}</strong>"),
                "em" => format!("<em>{text}</em>"),
                "code" => format!("<code>{text}</code>"),
                "link" => {
                    let href = s(sp, "href").unwrap_or("#");
                    let ext = href.starts_with("http://") || href.starts_with("https://");
                    let rel = if s(sp, "title") == Some("me") { "me noopener" } else { "noopener" };
                    let tail = if ext { format!(" target=\"_blank\" rel=\"{rel}\"") } else { String::new() };
                    format!("<a href=\"{}\"{tail}>{text}</a>", esc(href))
                }
                _ => text,
            };
        }
        out.push_str(&text);
    }
    out
}

fn blocks_to_html(bs: &[Value], ctx: &mut Ctx) -> String {
    bs.iter().map(|b| block_to_html(b, ctx)).collect()
}

fn img_tag(i: &Value) -> String {
    let size = match (i.get("width").and_then(Value::as_u64), i.get("height").and_then(Value::as_u64)) {
        (Some(w), Some(h)) if w > 0 && h > 0 => format!(" width=\"{w}\" height=\"{h}\""),
        _ => String::new(),
    };
    format!(
        "<img src=\"{}\" alt=\"{}\"{size} loading=\"lazy\" decoding=\"async\" />",
        esc(s(i, "src").unwrap_or("")),
        esc(s(i, "alt").unwrap_or(""))
    )
}

fn player_url(url: &str) -> Option<String> {
    static YT: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r"^https?://(?:www\.|m\.)?(?:youtube\.com/watch\?(?:.*&)?v=|youtu\.be/|youtube\.com/shorts/)([\w-]{11})").unwrap()
    });
    static VM: Lazy<Regex> = Lazy::new(|| Regex::new(r"^https?://(?:www\.)?vimeo\.com/(\d+)").unwrap());
    if let Some(c) = YT.captures(url) {
        return Some(format!("https://www.youtube-nocookie.com/embed/{}", &c[1]));
    }
    VM.captures(url).map(|c| format!("https://player.vimeo.com/video/{}?dnt=1", &c[1]))
}

fn block_to_html(b: &Value, ctx: &mut Ctx) -> String {
    match s(b, "type").unwrap_or("") {
        "paragraph" => format!("<p>{}</p>", spans_to_html(arr(b, "spans"), ctx)),
        "heading" => {
            let level = b.get("level").and_then(Value::as_u64).unwrap_or(2);
            let text = spans_to_html(arr(b, "spans"), ctx);
            let id = ctx.headings.get(ctx.heading_index).map(|h| h.slug.clone()).unwrap_or_default();
            ctx.heading_index += 1;
            format!("<h{level} id=\"{id}\">{text}</h{level}>")
        }
        "blockquote" => format!("<blockquote>{}</blockquote>", blocks_to_html(arr(b, "blocks"), ctx)),
        "list" => {
            let ordered = b.get("ordered").and_then(Value::as_bool).unwrap_or(false);
            let tag = if ordered { "ol" } else { "ul" };
            let start = b.get("start").and_then(Value::as_u64).unwrap_or(1);
            let start_attr = if ordered && start != 1 && start != 0 { format!(" start=\"{start}\"") } else { String::new() };
            let items: String = arr(b, "items").iter().map(|it| format!("<li>{}</li>", blocks_to_html(arr(it, "blocks"), ctx))).collect();
            format!("<{tag}{start_attr}>{items}</{tag}>")
        }
        "code" => code_to_html(s(b, "text").unwrap_or(""), s(b, "language")),
        "table" => {
            let rows: String = arr(b, "rows")
                .iter()
                .map(|row| {
                    let tag = if row.get("header").and_then(Value::as_bool).unwrap_or(false) { "th" } else { "td" };
                    let cells: String =
                        arr(row, "cells").iter().map(|c| format!("<{tag}>{}</{tag}>", spans_to_html(arr(c, "spans"), ctx))).collect();
                    format!("<tr>{cells}</tr>")
                })
                .collect();
            format!("<table>{rows}</table>")
        }
        "image" => {
            let fig = format!(
                "<img src=\"{}\" alt=\"{}\" loading=\"lazy\" decoding=\"async\" />",
                esc(s(b, "src").unwrap_or("")),
                esc(s(b, "alt").unwrap_or(""))
            );
            match s(b, "caption") {
                Some(c) if !c.is_empty() => format!("<figure>{fig}<figcaption>{}</figcaption></figure>", esc(c)),
                _ => fig,
            }
        }
        "callout" => {
            let tone = s(b, "tone").filter(|t| ["note", "tip", "warning", "info", "quote"].contains(t)).unwrap_or("note");
            let title = match s(b, "title") {
                Some(t) if !t.is_empty() => format!("<p class=\"callout__title\">{}</p>", esc(t)),
                _ => String::new(),
            };
            format!("<aside class=\"callout callout--{tone}\">{title}{}</aside>", blocks_to_html(arr(b, "blocks"), ctx))
        }
        "figure" => {
            if s(b, "src").unwrap_or("").is_empty() {
                return String::new();
            }
            let size = match s(b, "size") {
                Some(z @ ("wide" | "small")) => format!(" figure--{z}"),
                _ => String::new(),
            };
            let image = match s(b, "link") {
                Some(l) if !l.is_empty() => format!("<a href=\"{}\">{}</a>", esc(l), img_tag(b)),
                _ => img_tag(b),
            };
            let caption = s(b, "caption").filter(|c| !c.is_empty()).map(|c| format!("<figcaption>{}</figcaption>", esc(c))).unwrap_or_default();
            format!("<figure class=\"figure{size}\">{image}{caption}</figure>")
        }
        "gallery" => {
            let images: Vec<&Value> = arr(b, "images").iter().filter(|i| !s(i, "src").unwrap_or("").is_empty()).collect();
            if images.is_empty() {
                return String::new();
            }
            let items: String = images.iter().map(|i| format!("<a href=\"{}\">{}</a>", esc(s(i, "src").unwrap_or("")), img_tag(i))).collect();
            let caption = s(b, "caption").filter(|c| !c.is_empty()).map(|c| format!("<figcaption>{}</figcaption>", esc(c))).unwrap_or_default();
            format!("<figure class=\"gallery\"><div class=\"gallery__grid\">{items}</div>{caption}</figure>")
        }
        "embed" => {
            let url = s(b, "url").unwrap_or("");
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return String::new();
            }
            let cap = s(b, "caption").filter(|c| !c.is_empty());
            let caption = cap.map(|c| format!("<figcaption>{}</figcaption>", esc(c))).unwrap_or_default();
            if let Some(player) = player_url(url) {
                return format!(
                    "<figure class=\"embed\"><div class=\"embed__frame\"><iframe src=\"{}\" title=\"{}\" loading=\"lazy\" allowfullscreen referrerpolicy=\"strict-origin-when-cross-origin\"></iframe></div>{caption}</figure>",
                    esc(&player),
                    esc(cap.unwrap_or("Embedded video"))
                );
            }
            static WWW: Lazy<Regex> = Lazy::new(|| Regex::new(r"^https?://(www\.)?").unwrap());
            format!(
                "<figure class=\"embed embed--link\"><a href=\"{}\" target=\"_blank\" rel=\"noopener\">{}</a>{caption}</figure>",
                esc(url),
                esc(&WWW.replace(url, ""))
            )
        }
        "html" => s(b, "html").unwrap_or("").to_string(),
        "thematic_break" => "<hr />".to_string(),
        "footnote_definition" => {
            let html = blocks_to_html(arr(b, "blocks"), ctx);
            ctx.footnote_defs.push((s(b, "label").unwrap_or("").to_string(), html));
            String::new()
        }
        _ => String::new(),
    }
}

/// A document's blocks as HTML, with a footnotes section when it has any.
/// `headings` must be `extract_headings` over the same blocks.
pub fn render_blocks(blocks: &[Value], headings: &[Heading]) -> String {
    let mut ctx = Ctx { footnote_refs: HashMap::new(), footnote_uses: HashMap::new(), ref_order: vec![], footnote_defs: vec![], headings, heading_index: 0 };
    let body = blocks_to_html(blocks, &mut ctx);
    if ctx.footnote_refs.is_empty() {
        return body;
    }
    let defs: HashMap<&str, &str> = ctx.footnote_defs.iter().map(|(l, h)| (l.as_str(), h.as_str())).collect();
    let mut items = String::new();
    for label in &ctx.ref_order {
        let n = ctx.footnote_refs[label];
        let html = defs.get(label.as_str()).copied().unwrap_or("");
        let l = esc(label);
        // One way back per citation, as GitHub does: ↩ ↩² ↩³.
        let mut backref = format!(
            " <a href=\"#user-content-fnref-{l}\" data-footnote-backref class=\"data-footnote-backref\" aria-label=\"Back to reference {n}\">↩</a>"
        );
        for k in 2..=ctx.footnote_uses.get(label).copied().unwrap_or(1) {
            backref.push_str(&format!(
                " <a href=\"#user-content-fnref-{l}-{k}\" data-footnote-backref class=\"data-footnote-backref\" aria-label=\"Back to reference {n}-{k}\">↩<sup>{k}</sup></a>"
            ));
        }
        if let Some(stripped) = html.strip_suffix("</p>") {
            items.push_str(&format!("<li id=\"user-content-fn-{l}\">{stripped}{backref}</p></li>"));
        } else {
            items.push_str(&format!("<li id=\"user-content-fn-{l}\">{html}{backref}</li>"));
        }
    }
    format!("{body}<section class=\"footnotes\" data-footnotes><h2 id=\"footnote-label\" class=\"sr-only\">Footnotes</h2><ol>{items}</ol></section>")
}

/// GitHub/rehype-slug style ids, de-duplicated within the document.
fn slugify(text: &str, seen: &mut HashMap<String, usize>) -> String {
    let base: String = text
        .to_lowercase()
        .trim()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace() || *c == '-')
        .collect();
    static WS: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+").unwrap());
    let base = WS.replace_all(&base, "-").into_owned();
    let n = seen.entry(base.clone()).or_insert(0);
    let out = if *n == 0 { base.clone() } else { format!("{base}-{n}") };
    *n += 1;
    out
}

pub fn extract_headings(blocks: &[Value]) -> Vec<Heading> {
    let mut seen = HashMap::new();
    let mut out = Vec::new();
    fn walk(bs: &[Value], seen: &mut HashMap<String, usize>, out: &mut Vec<Heading>) {
        for b in bs {
            match s(b, "type") {
                Some("heading") => {
                    let text: String = arr(b, "spans").iter().filter_map(|sp| s(sp, "text")).collect();
                    out.push(Heading { depth: b.get("level").and_then(Value::as_u64).unwrap_or(2), slug: slugify(&text, seen), text });
                }
                Some("blockquote" | "callout") => walk(arr(b, "blocks"), seen, out),
                Some("list") => {
                    for it in arr(b, "items") {
                        walk(arr(it, "blocks"), seen, out);
                    }
                }
                _ => {}
            }
        }
    }
    walk(blocks, &mut seen, &mut out);
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_footnote_cited_twice_gets_two_ids_and_two_ways_back() {
        let blocks = crate::blocks::parse("One.[^a] Two.[^b] Again.[^a]\n\n[^a]: Note A.\n\n[^b]: Note B.\n");
        let html = super::render_blocks(&blocks, &[]);
        let ids: Vec<&str> = html.split(" id=\"").skip(1).map(|s| &s[..s.find('"').unwrap()]).collect();
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(ids.len(), unique.len(), "duplicate ids in {html}");
        // Labels are numbered in order of first citation: [^a] is 1, [^b] is 2.
        assert!(html.contains("id=\"user-content-fnref-1\"") && html.contains("id=\"user-content-fnref-1-2\""));
        assert!(html.contains("href=\"#user-content-fnref-1-2\"") && !html.contains("fnref-2-2"));
    }
}
