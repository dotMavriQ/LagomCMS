//! Code highlighting with the same TextMate grammars and the site's own Gruvbox Material
//! themes, producing the markup Shiki produced (dual light/dark via CSS variables), so the
//! existing stylesheet keeps working. No Node involved.

use std::fmt::Write;

use giallo::{HighlightOptions, Registry, ThemeVariant};
use once_cell::sync::Lazy;

const LIGHT: &str = "gruvbox-material-light";
const DARK: &str = "gruvbox-material-dark";
const LIGHT_JSON: &str = include_str!("../themes/code/gruvbox-material-light.json");
const DARK_JSON: &str = include_str!("../themes/code/gruvbox-material-dark.json");

/// Languages the site highlights; anything else is shown as plain text (as before).
const LANGS: &[&str] = &[
    "c", "php", "js", "ts", "jsx", "tsx", "bash", "sh", "lua", "json", "yaml", "markdown", "html", "css", "sql", "python",
    "astro", "diff", "text", "plaintext",
];

struct Hl {
    registry: Registry,
    pre_style: String,
    /// Span style of plain text (each theme's foreground), as Shiki writes it.
    default_style: String,
}

static HL: Lazy<Hl> = Lazy::new(|| {
    let mut registry = Registry::builtin().expect("giallo builtin registry");
    registry.add_theme_from_bytes(LIGHT_JSON.as_bytes()).expect("light theme");
    registry.add_theme_from_bytes(DARK_JSON.as_bytes()).expect("dark theme");
    registry.link_grammars();
    let l: serde_json::Value = serde_json::from_str(LIGHT_JSON).unwrap();
    let d: serde_json::Value = serde_json::from_str(DARK_JSON).unwrap();
    let pre_style = format!(
        "--shiki-light:{};--shiki-dark:{};--shiki-light-bg:{};--shiki-dark-bg:{}",
        l["fg"].as_str().unwrap_or(""),
        d["fg"].as_str().unwrap_or(""),
        l["bg"].as_str().unwrap_or(""),
        d["bg"].as_str().unwrap_or("")
    );
    let default_style = format!(
        "--shiki-light:{};--shiki-dark:{}",
        l["fg"].as_str().unwrap_or("").to_uppercase(),
        d["fg"].as_str().unwrap_or("").to_uppercase()
    );
    Hl { registry, pre_style, default_style }
});

/// Warm the registry up front (grammar loading is the slow part, ~once per process).
pub fn init() {
    Lazy::force(&HL);
}

pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            _ => o.push(c),
        }
    }
    o
}

/// Text inside highlighted code is escaped the way Shiki's HTML serialiser does it.
fn esc_code(s: &str) -> String {
    s.replace('&', "&#x26;").replace('<', "&#x3C;")
}

pub fn code_to_html(code: &str, lang: Option<&str>) -> String {
    let hl = &*HL;
    let lang = match lang {
        Some(l) if LANGS.contains(&l) => l,
        _ => "text",
    };
    let mut out = String::with_capacity(code.len() * 4);
    write!(out, "<pre class=\"shiki shiki-themes {LIGHT} {DARK}\" style=\"{}\" tabindex=\"0\"><code>", hl.pre_style).unwrap();
    let plain = |out: &mut String| {
        for (i, line) in code.split('\n').enumerate() {
            if i > 0 {
                out.push('\n');
            }
            write!(out, "<span class=\"line\"><span>{}</span></span>", esc_code(line)).unwrap();
        }
    };
    if matches!(lang, "text" | "plaintext") {
        plain(&mut out);
        out.push_str("</code></pre>");
        return out;
    }
    let glang = match lang {
        "sh" => "bash",
        "js" => "javascript",
        "ts" => "typescript",
        l => l,
    };
    let opts = HighlightOptions::new(glang, ThemeVariant::Dual { light: LIGHT, dark: DARK }).fallback_to_plain(true);
    match hl.registry.highlight(code, &opts) {
        Ok(h) => {
            for (i, line) in h.tokens.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                out.push_str("<span class=\"line\">");
                for (style, text) in merge_line(line) {
                    write!(out, "<span style=\"{style}\">{}</span>", esc_code(&text)).unwrap();
                }
                out.push_str("</span>");
            }
        }
        Err(_) => plain(&mut out),
    }
    out.push_str("</code></pre>");
    out
}

fn style_of(tok: &giallo::HighlightedText) -> String {
    match &tok.style {
        ThemeVariant::Dual { light, dark } => {
            let mut s = format!("--shiki-light:{}", light.foreground.as_hex());
            font(&mut s, "light", light.font_style);
            write!(s, ";--shiki-dark:{}", dark.foreground.as_hex()).unwrap();
            font(&mut s, "dark", dark.font_style);
            s
        }
        ThemeVariant::Single(st) => format!("color:{}", st.foreground.as_hex()),
    }
}

/// Shiki's token clean-up: a whitespace-only token is carried into the token after it,
/// then neighbours with the same style become one span.
fn merge_line(line: &[giallo::HighlightedText]) -> Vec<(String, String)> {
    fn same(v: Vec<(String, String)>) -> Vec<(String, String)> {
        let mut merged: Vec<(String, String)> = Vec::new();
        for (st, tx) in v {
            match merged.last_mut() {
                Some((ps, pt)) if *ps == st => pt.push_str(&tx),
                _ => merged.push((st, tx)),
            }
        }
        merged
    }
    // giallo glues leading whitespace onto the next token; the TextMate tokenizer Shiki
    // uses gives it the surrounding (plain) style. Split it back off.
    let default = &HL.default_style;
    let mut split: Vec<(String, String)> = Vec::new();
    for t in line.iter().filter(|t| !t.text.is_empty()) {
        let st = style_of(t);
        let body = t.text.trim_start();
        let ws = &t.text[..t.text.len() - body.len()];
        if !ws.is_empty() && !body.is_empty() && st != *default {
            split.push((default.clone(), ws.to_string()));
            split.push((st, body.to_string()));
        } else {
            split.push((st, t.text.clone()));
        }
    }
    let toks = same(split);
    // A whitespace-only token is carried into the token after it.
    let mut carried: Vec<(String, String)> = Vec::new();
    let mut carry = String::new();
    let n = toks.len();
    for (i, (st, tx)) in toks.into_iter().enumerate() {
        if tx.chars().all(char::is_whitespace) && i + 1 < n {
            carry.push_str(&tx);
            continue;
        }
        carried.push((st, std::mem::take(&mut carry) + &tx));
    }
    same(carried)
}

fn font(s: &mut String, which: &str, fs: giallo::FontStyle) {
    use giallo::FontStyle as F;
    if fs.contains(F::ITALIC) {
        write!(s, ";--shiki-{which}-font-style:italic").unwrap();
    }
    if fs.contains(F::BOLD) {
        write!(s, ";--shiki-{which}-font-weight:bold").unwrap();
    }
    if fs.contains(F::UNDERLINE) {
        write!(s, ";--shiki-{which}-text-decoration:underline").unwrap();
    }
}
