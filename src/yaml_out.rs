//! Front matter out: YAML written the way LagomCMS 2 (Symfony's dumper, inline level 2,
//! indent 2, multi-line literal blocks) writes it, so a file saved by either version
//! diffs cleanly against the other.

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{Map, Value};

static TIMESTAMP: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^[0-9]{4}-[0-9]{1,2}-[0-9]{1,2}(?:(?:[Tt]|[ \t]+)[0-9]{1,2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]*)?(?:[ \t]*(?:Z|[-+][0-9]{1,2}(?::[0-9]{2})?))?)?$").unwrap()
});
static NEEDS_SINGLE: Lazy<Regex> = Lazy::new(|| Regex::new(r#"[\s'":{}\[\],&*#?]|\A[-?|<>=!%@`\p{Zs}]"#).unwrap());
static DIGITS: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[0-9]+[_0-9]*$").unwrap());
static HEX: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^0x[0-9a-f_]+$").unwrap());
static NUMERIC: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[+-]?(?:[0-9]+\.?[0-9]*|\.[0-9]+)(?:[eE][+-]?[0-9]+)?$").unwrap());

fn needs_double(s: &str) -> bool {
    s.chars().any(|c| (c as u32) < 0x20 || c == '\x7f' || c == '\u{85}' || c == '\u{a0}' || c == '\u{2028}' || c == '\u{2029}')
}

fn double_quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\0' => out.push_str("\\0"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '\x1b' => out.push_str("\\e"),
            '\u{85}' => out.push_str("\\N"),
            '\u{a0}' => out.push_str("\\_"),
            '\u{2028}' => out.push_str("\\L"),
            '\u{2029}' => out.push_str("\\P"),
            c if (c as u32) < 0x20 || c == '\x7f' => out.push_str(&format!("\\x{:02X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// One scalar, inline.
pub fn scalar(s: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    if needs_double(s) {
        return double_quoted(s);
    }
    let lower = s.to_lowercase();
    let reserved = ["null", "~", "true", "false", "y", "n", "yes", "no", "on", "off"].contains(&lower.as_str());
    if reserved || NEEDS_SINGLE.is_match(s) {
        let single = format!("'{}'", s.replace('\'', "''"));
        // Symfony's rule: with an apostrophe inside, double quotes win if they come out shorter.
        if s.contains('\'') {
            let double = double_quoted(s);
            if double.len() < single.len() {
                return double;
            }
        }
        return single;
    }
    if DIGITS.is_match(s) || HEX.is_match(s) || TIMESTAMP.is_match(s) || NUMERIC.is_match(s) {
        return format!("'{}'", s.replace('\'', "''"));
    }
    s.to_string()
}

fn number(n: &serde_json::Number) -> String {
    if let Some(i) = n.as_i64() {
        return i.to_string();
    }
    let f = n.as_f64().unwrap_or(0.0);
    if f.fract() == 0.0 && f.abs() < 1e15 { format!("{f:.1}") } else { f.to_string() }
}

/// A value written on one line: `[a, b]`, `{ k: v }`.
fn inline(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => number(n),
        Value::String(s) => scalar(s),
        Value::Array(a) if a.is_empty() => "{  }".into(),
        Value::Array(a) => format!("[{}]", a.iter().map(inline).collect::<Vec<_>>().join(", ")),
        Value::Object(o) if o.is_empty() => "{  }".into(),
        Value::Object(o) => format!("{{ {} }}", o.iter().map(|(k, v)| format!("{}: {}", scalar(k), inline(v))).collect::<Vec<_>>().join(", ")),
    }
}

fn block(v: &Value, level: i32, indent: usize, out: &mut String) {
    let pad = " ".repeat(indent);
    let entries: Vec<(Option<&str>, &Value)> = match v {
        Value::Array(a) => a.iter().map(|x| (None, x)).collect(),
        Value::Object(o) => o.iter().map(|(k, x)| (Some(k.as_str()), x)).collect(),
        _ => unreachable!(),
    };
    for (key, value) in entries {
        let head = match key {
            None => format!("{pad}-"),
            Some(k) => format!("{pad}{}:", scalar(k)),
        };
        // Multi-line text as a literal block: `|` keeps the last newline, `|-` drops it.
        if let Value::String(s) = value {
            if s.contains('\n') && !s.contains("\r\n") {
                let indicator = if s.starts_with(' ') || s.starts_with('\n') { "2" } else { "" };
                let chomp = if s.ends_with('\n') { "" } else { "-" };
                out.push_str(&format!("{head} |{indicator}{chomp}\n"));
                let body = s.strip_suffix('\n').unwrap_or(s);
                for line in body.split('\n') {
                    if line.is_empty() {
                        out.push('\n');
                    } else {
                        out.push_str(&format!("{pad}  {line}\n"));
                    }
                }
                continue;
            }
        }
        let nested = matches!(value, Value::Array(a) if !a.is_empty()) || matches!(value, Value::Object(o) if !o.is_empty());
        if level - 1 <= 0 || !nested {
            out.push_str(&format!("{head} {}\n", inline(value)));
        } else {
            out.push_str(&head);
            out.push('\n');
            block(value, level - 1, indent + 2, out);
        }
    }
}

/// The front matter for `fields`, keys in `order` first (the file's own order), then the rest.
pub fn dump(fields: &Map<String, Value>, order: &[String]) -> String {
    let mut sorted = Map::new();
    for k in order {
        if let Some(v) = fields.get(k) {
            sorted.insert(k.clone(), v.clone());
        }
    }
    for (k, v) in fields {
        if !sorted.contains_key(k) {
            sorted.insert(k.clone(), v.clone());
        }
    }
    let mut out = String::new();
    if !sorted.is_empty() {
        block(&Value::Object(sorted), 2, 0, &mut out);
    }
    out
}

/// The top-level keys of some YAML, in the order they appear.
pub fn key_order(yaml: &str) -> Vec<String> {
    static KEY: Lazy<Regex> = Lazy::new(|| Regex::new(r#"(?m)^(?:'([^']+)'|"([^"]+)"|([^\s#'"-][^:\n]*?)):(?:\s|$)"#).unwrap());
    KEY.captures_iter(yaml).filter_map(|c| c.get(1).or(c.get(2)).or(c.get(3)).map(|m| m.as_str().to_string())).collect()
}
