//! Markdown in, blocks out: a port of LagomCMS 2's Blocks.php.
//!
//! The API never serves a blob of HTML; it serves typed blocks whose text is a list of
//! "spans" (text plus marks). The JSON shape is a contract with every renderer (HTML,
//! Gemini, feeds), so it matches LagomCMS 2 exactly; `lagom check-blocks` verifies that
//! against the PHP implementation for a whole content folder.

use std::collections::HashMap;

use comrak::nodes::{AstNode, ListType, NodeValue};
use comrak::{Arena, Options, parse_document};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{Map, Value, json};

const FENCE_PREFIX: &str = "lagom:";

fn options() -> Options<'static> {
    let mut o = Options::default();
    o.extension.table = true;
    o.extension.strikethrough = true;
    o.extension.autolink = true;
    o.extension.tasklist = true;
    o.extension.footnotes = true;
    o.render.r#unsafe = true;
    o
}

struct Walker {
    /// Footnote name => number, in order of first reference.
    numbers: HashMap<String, usize>,
}

pub fn parse(markdown: &str) -> Vec<Value> {
    if markdown.is_empty() {
        return vec![];
    }
    let arena = Arena::new();
    let root = parse_document(&arena, markdown, &options());
    let mut w = Walker { numbers: HashMap::new() };

    let mut out = Vec::new();
    let mut definitions = Vec::new();
    for node in root.children() {
        if matches!(node.data().value, NodeValue::FootnoteDefinition(_)) {
            definitions.push(node);
            continue;
        }
        if let Some(b) = w.block(node) {
            out.push(b);
        }
    }
    // Definitions go last, numbered by first reference; unreferenced ones are dropped.
    let mut numbered: Vec<(usize, Value)> = Vec::new();
    for def in definitions {
        let name = match &def.data().value {
            NodeValue::FootnoteDefinition(d) => d.name.clone(),
            _ => continue,
        };
        if let Some(&n) = w.numbers.get(&name) {
            let blocks = w.blocks(def);
            numbered.push((n, json!({"type": "footnote_definition", "blocks": blocks, "label": n.to_string()})));
        }
    }
    numbered.sort_by_key(|(n, _)| *n);
    out.extend(numbered.into_iter().map(|(_, v)| v));
    out
}

impl Walker {
    fn blocks<'a>(&mut self, parent: &'a AstNode<'a>) -> Vec<Value> {
        parent.children().filter_map(|c| self.block(c)).collect()
    }

    fn block<'a>(&mut self, node: &'a AstNode<'a>) -> Option<Value> {
        let value = node.data().value.clone();
        Some(match value {
            NodeValue::Paragraph => json!({"type": "paragraph", "spans": self.spans(node)}),
            NodeValue::Heading(h) => json!({"type": "heading", "level": h.level, "spans": self.spans(node)}),
            NodeValue::CodeBlock(cb) => {
                if cb.fenced && cb.info.starts_with(FENCE_PREFIX) {
                    custom_block(&cb.info, &cb.literal)
                } else {
                    code_block(if cb.fenced { &cb.info } else { "" }, &cb.literal)
                }
            }
            NodeValue::BlockQuote => {
                let blocks = self.blocks(node);
                callout(&blocks).unwrap_or_else(|| json!({"type": "blockquote", "blocks": blocks}))
            }
            NodeValue::List(l) => {
                let ordered = l.list_type == ListType::Ordered;
                let mut b = Map::new();
                b.insert("type".into(), "list".into());
                b.insert("ordered".into(), ordered.into());
                if ordered {
                    b.insert("start".into(), l.start.into());
                }
                let items: Vec<Value> = node.children().map(|item| json!({"blocks": self.blocks(item)})).collect();
                b.insert("items".into(), items.into());
                Value::Object(b)
            }
            NodeValue::ThematicBreak(_) => json!({"type": "thematic_break"}),
            NodeValue::HtmlBlock(h) => json!({"type": "html", "html": format!("{}\n", h.literal.trim_end_matches('\n'))}),
            NodeValue::Table(_) => {
                let rows: Vec<Value> = node
                    .children()
                    .filter_map(|row| {
                        let header = match &row.data().value {
                            NodeValue::TableRow(r) => r.header,
                            _ => return None,
                        };
                        let cells: Vec<Value> = row
                            .children()
                            .filter(|c| matches!(c.data().value, NodeValue::TableCell))
                            .map(|c| json!({"spans": self.spans(c)}))
                            .collect();
                        Some(json!({"header": header, "cells": cells}))
                    })
                    .collect();
                json!({"type": "table", "rows": rows})
            }
            _ => return None,
        })
    }

    fn spans<'a>(&mut self, node: &'a AstNode<'a>) -> Vec<Value> {
        let mut spans = Vec::new();
        self.collect(node, &[], None, None, &mut spans);
        spans
    }

    /// Walk inline nodes carrying the marks met on the way down (outermost first).
    fn collect<'a>(&mut self, node: &'a AstNode<'a>, marks: &[&str], href: Option<&str>, title: Option<&str>, spans: &mut Vec<Value>) {
        let mut prev_text = false;
        for child in node.children() {
            let v = child.data().value.clone();
            if let NodeValue::Text(t) = &v {
                if prev_text {
                    if let Some(Value::Object(last)) = spans.last_mut() {
                        if let Some(Value::String(s)) = last.get_mut("text") {
                            s.push_str(t);
                        }
                    }
                } else {
                    spans.push(span(t, marks, href, title));
                }
                prev_text = true;
                continue;
            }
            prev_text = false;
            match v {
                NodeValue::Code(c) => spans.push(span(&c.literal, &with(marks, "code"), href, title)),
                NodeValue::SoftBreak => spans.push(json!({"text": " "})),
                NodeValue::LineBreak => spans.push(json!({"text": "\n"})),
                NodeValue::Emph(_) => self.collect(child, &with(marks, "em"), href, title, spans),
                NodeValue::Strong(_) => self.collect(child, &with(marks, "strong"), href, title, spans),
                NodeValue::Strikethrough(_) => self.collect(child, &with(marks, "strike"), href, title, spans),
                NodeValue::Link(l) => {
                    let t = if l.title.is_empty() { None } else { Some(l.title.as_str()) };
                    self.collect(child, &with(marks, "link"), Some(&l.url), t, spans);
                }
                NodeValue::Image(l) => spans.push(json!({"type": "image", "src": l.url, "alt": plain_text(child)})),
                NodeValue::HtmlInline(h) => spans.push(span(&h, &with(marks, "html"), None, None)),
                NodeValue::FootnoteReference(r) => {
                    let next = self.numbers.len() + 1;
                    let n = *self.numbers.entry(r.name.clone()).or_insert(next);
                    let mut s = Map::new();
                    s.insert("type".into(), "footnote_reference".into());
                    s.insert("label".into(), n.to_string().into());
                    if !marks.is_empty() {
                        s.insert("marks".into(), marks.iter().map(|m| Value::from(*m)).collect());
                    }
                    spans.push(Value::Object(s));
                }
                // Task-list checkboxes and the like have no place in the block tree.
                _ => {}
            }
        }
    }
}

fn with<'m>(marks: &[&'m str], m: &'m str) -> Vec<&'m str> {
    let mut v = marks.to_vec();
    v.push(m);
    v
}

fn span(text: &str, marks: &[&str], href: Option<&str>, title: Option<&str>) -> Value {
    let mut s = Map::new();
    s.insert("text".into(), text.into());
    if !marks.is_empty() {
        s.insert("marks".into(), marks.iter().map(|m| Value::from(*m)).collect());
    }
    if let Some(h) = href {
        s.insert("href".into(), h.into());
    }
    if let Some(t) = title {
        s.insert("title".into(), t.into());
    }
    Value::Object(s)
}

fn plain_text<'a>(node: &'a AstNode<'a>) -> String {
    let mut out = String::new();
    for c in node.children() {
        match &c.data().value {
            NodeValue::Text(t) => out.push_str(t),
            NodeValue::Code(code) => out.push_str(&code.literal),
            _ => out.push_str(&plain_text(c)),
        }
    }
    out
}

fn code_block(info: &str, text: &str) -> Value {
    let mut b = Map::new();
    b.insert("type".into(), "code".into());
    if !info.is_empty() {
        b.insert("language".into(), info.into());
    }
    let text = if text.ends_with('\n') { text.to_string() } else { format!("{text}\n") };
    b.insert("text".into(), text.into());
    Value::Object(b)
}

/// ```lagom:<type> with a JSON body. Bad JSON keeps the raw text: content is never
/// dropped over a syntax error, or the next save would delete it.
fn custom_block(info: &str, body: &str) -> Value {
    let ty: String = info[FENCE_PREFIX.len()..].split_whitespace().next().unwrap_or("").to_string();
    match serde_json::from_str::<Value>(body) {
        Ok(Value::Object(mut m)) => {
            m.insert("type".into(), ty.into());
            Value::Object(m)
        }
        Ok(_) => json!({"type": "parse_error", "block_type": ty, "raw": body, "error": "fence body must be a JSON object"}),
        Err(e) => json!({"type": "parse_error", "block_type": ty, "raw": body, "error": e.to_string()}),
    }
}

/// `> [!warning] Title` quotes become callouts. Same rules as Blocks.php::callout.
fn callout(blocks: &[Value]) -> Option<Value> {
    static MARKER: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?s)^\[!((?-u:\w)+)\][ \t]*(.*)$").unwrap());
    let first = blocks.first()?;
    if first.get("type")?.as_str()? != "paragraph" {
        return None;
    }
    let spans = first.get("spans")?.as_array()?;
    let opening = spans.first()?.get("text")?.as_str()?;
    let caps = MARKER.captures(opening)?;
    let tone = caps[1].to_lowercase();
    let mut spans = spans.clone();
    spans[0]["text"] = Value::from(caps[2].to_string());

    let mut title = String::new();
    let mut rest: Vec<Value> = Vec::new();
    for (i, s) in spans.iter().enumerate() {
        if i > 0 && s.get("text").and_then(Value::as_str) == Some(" ") && s.get("marks").is_none() {
            rest = spans[i + 1..].to_vec();
            break;
        }
        title.push_str(s.get("text").and_then(Value::as_str).unwrap_or(""));
    }
    let mut body: Vec<Value> = blocks[1..].to_vec();
    if !rest.is_empty() {
        body.insert(0, json!({"type": "paragraph", "spans": rest}));
    }
    let mut c = Map::new();
    c.insert("type".into(), "callout".into());
    c.insert("tone".into(), tone.into());
    if !title.trim().is_empty() {
        c.insert("title".into(), title.trim().into());
    }
    c.insert("blocks".into(), body.into());
    Some(Value::Object(c))
}

/// Plain text of a block list (excerpts, search), cut at a whole word with "..." when
/// over `limit` bytes. Byte counting matches LagomCMS 2 so excerpts do not change.
pub fn to_text(blocks: &[Value], limit: Option<usize>) -> String {
    let mut parts = String::new();
    collect_text(blocks, limit, &mut parts);
    static WS: Lazy<Regex> = Lazy::new(|| Regex::new(r"[ \t\n\x0B\x0C\r]+").unwrap());
    let text = WS.replace_all(&parts, " ").trim_matches(|c| " \t\n\x0B\x0C\r".contains(c)).to_string();
    match limit {
        Some(l) if text.len() > l => {
            let mut cut = l;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            let cut = &text[..cut];
            static TAIL: Lazy<Regex> = Lazy::new(|| Regex::new(r"[ \t\n\x0B\x0C\r]+[^ \t\n\x0B\x0C\r]*$").unwrap());
            format!("{}...", TAIL.replace(cut, ""))
        }
        _ => text,
    }
}

fn collect_text(blocks: &[Value], limit: Option<usize>, out: &mut String) {
    for b in blocks {
        if let Some(spans) = b.get("spans").and_then(Value::as_array) {
            for s in spans {
                if let Some(t) = s.get("text").and_then(Value::as_str) {
                    out.push_str(t);
                }
            }
            out.push(' ');
        } else if let Some(inner) = b.get("blocks").and_then(Value::as_array) {
            collect_text(inner, limit, out);
        } else if let Some(items) = b.get("items").and_then(Value::as_array) {
            for it in items {
                if let Some(inner) = it.get("blocks").and_then(Value::as_array) {
                    collect_text(inner, limit, out);
                }
            }
        }
        if limit.is_some_and(|l| out.len() > l) {
            return;
        }
    }
}
