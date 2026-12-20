//! What each collection holds and who may do what with it: collections/*.json.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::accounts::Role;

#[derive(Debug, Clone)]
pub struct Collections {
    pub defs: Vec<Value>,
}

fn seo_fields() -> Vec<Value> {
    vec![
        json!({"name": "seo_title", "type": "text", "label": "SEO title", "help": "Overrides the title in search results. Around 60 characters."}),
        json!({"name": "seo_description", "type": "text", "label": "SEO description", "help": "The sentence shown under the title in search results."}),
        json!({"name": "canonical", "type": "text", "label": "Canonical URL", "help": "Set when this page duplicates another. Usually left empty."}),
        json!({"name": "noindex", "type": "boolean", "label": "Hide from search", "help": "Ask search engines not to index this page"}),
    ]
}

/// Fill in every default once, so the rest of the code never has to.
fn complete(mut d: Value) -> Value {
    let o = d.as_object_mut().unwrap();
    let name = o["name"].as_str().unwrap_or("").to_string();
    for (k, v) in [
        ("label", json!(name)),
        ("group", json!("Content")),
        ("order", json!(100)),
        ("singleton", json!(false)),
        ("hidden", json!(false)),
        ("parent", Value::Null),
        ("notice", Value::Null),
    ] {
        o.entry(k).or_insert(v);
    }
    let label = o["label"].clone();
    o.entry("tab").or_insert(label);
    let body = o.entry("body").or_insert(json!({}));
    if body.get("enabled").is_none() {
        body["enabled"] = json!(false);
    }
    let body_on = o["body"]["enabled"].as_bool().unwrap_or(false);
    let singleton = o["singleton"].as_bool().unwrap_or(false);
    let wants_seo = o.get("seo").and_then(Value::as_bool).unwrap_or(body_on && !singleton);
    let fields = o.entry("fields").or_insert(json!([])).as_array_mut().unwrap();
    if wants_seo {
        for f in seo_fields() {
            if !fields.iter().any(|x| x["name"] == f["name"]) {
                fields.push(f);
            }
        }
    }
    for f in fields.iter_mut() {
        let fo = f.as_object_mut().unwrap();
        let n = fo["name"].as_str().unwrap_or("").replace('_', " ");
        let mut chars = n.chars();
        let label = chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default();
        fo.entry("label").or_insert(json!(label));
        for k in ["quiet", "required", "multiple", "list", "sortable", "filterable"] {
            fo.entry(k).or_insert(json!(false));
        }
    }
    d
}

impl Collections {
    /// Definitions from several folders; a later folder's definition replaces an earlier one
    /// of the same name (a site's own collections over the program's).
    pub fn load(dirs: &[std::path::PathBuf]) -> Self {
        let mut defs: Vec<Value> = Vec::new();
        for dir in dirs {
            let Ok(rd) = std::fs::read_dir(dir) else { continue };
            let mut files: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
            files.sort();
            for f in files {
                let Some(def) = std::fs::read(&f).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).map(complete) else { continue };
                defs.retain(|d| d["name"] != def["name"]);
                defs.push(def);
            }
        }
        defs.sort_by_key(|d| d["order"].as_i64().unwrap_or(100));
        Collections { defs }
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        self.defs.iter().find(|d| d["name"] == name)
    }

    /// A collection and its children (the CV: header, entries, skills, references).
    pub fn family(&self, name: &str) -> Vec<&Value> {
        let head = self.get(name).and_then(|d| d["parent"].as_str()).unwrap_or(name).to_string();
        self.defs.iter().filter(|d| d["name"] == head.as_str() || d["parent"] == head.as_str()).collect()
    }

    pub fn allows(&self, name: &str, action: &str, role: Option<Role>, status: Option<&str>) -> bool {
        let rule = self.get(name).and_then(|d| d["access"][action].as_str());
        if action == "read" {
            return rule == Some("public") || status == Some("published") || role.is_some();
        }
        match (rule, role) {
            (Some(r), Some(role)) => role >= if r == "admin" { Role::Admin } else { Role::Editor },
            _ => false,
        }
    }

    /// Select fields whose options depend on what is installed: `"choices": "themes"` lists
    /// the themes, `"choices": "schemes"` every colour scheme they offer.
    pub fn fill_choices(&mut self, themes: &[crate::site::ThemeInfo]) {
        let mut schemes: Vec<&str> = Vec::new();
        for s in themes.iter().flat_map(|t| &t.schemes) {
            if !schemes.contains(&s.as_str()) {
                schemes.push(s);
            }
        }
        let title = |s: &str| s.chars().take(1).flat_map(char::to_uppercase).chain(s.chars().skip(1)).collect::<String>();
        for f in self.defs.iter_mut().filter_map(|d| d["fields"].as_array_mut()).flatten() {
            let options: Vec<Value> = match f["choices"].as_str() {
                Some("themes") => themes.iter().map(|t| json!({"value": t.name, "label": t.label})).collect(),
                Some("schemes") => schemes.iter().map(|s| json!({"value": s, "label": title(s)})).collect(),
                _ => continue,
            };
            f["options"] = Value::Array(options);
        }
    }

    pub fn has_field(def: &Value, name: &str) -> bool {
        def["fields"].as_array().is_some_and(|f| f.iter().any(|x| x["name"] == name))
    }
}

/// Validate and tidy submitted fields against a definition (Fields::clean in LagomCMS 2).
pub fn clean(def: &Value, submitted: &serde_json::Map<String, Value>) -> (serde_json::Map<String, Value>, BTreeMap<String, String>) {
    let mut out = serde_json::Map::new();
    let mut errors = BTreeMap::new();
    for f in def["fields"].as_array().into_iter().flatten() {
        let name = f["name"].as_str().unwrap_or("");
        let label = f["label"].as_str().unwrap_or(name);
        let value = clean_value(f, submitted.get(name).unwrap_or(&Value::Null));
        let Some(value) = value else {
            if f["required"].as_bool().unwrap_or(false) {
                errors.insert(name.to_string(), format!("{label} is required."));
            }
            continue;
        };
        // An option is a plain value or {"value", "label"}.
        let option_value = |o: &Value| if o.is_object() { o["value"].clone() } else { o.clone() };
        if f["type"] == "select" && !f["options"].as_array().is_some_and(|o| o.iter().any(|o| option_value(o) == value)) {
            let opts: Vec<String> = f["options"].as_array().into_iter().flatten().filter_map(|o| option_value(o).as_str().map(String::from)).collect();
            errors.insert(name.to_string(), format!("{label} must be one of: {}.", opts.join(", ")));
            continue;
        }
        if f["type"] == "languages" {
            let codes: Vec<&str> = match &value {
                Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
                v => v.as_str().into_iter().collect(),
            };
            if let Some(bad) = codes.iter().find(|c| !crate::i18n::valid_code(c)) {
                errors.insert(name.to_string(), format!("{label}: '{bad}' is not a language code."));
                continue;
            }
        }
        if f["type"] == "datetime" {
            let s = value.as_str().unwrap_or("");
            let ok = chrono::DateTime::parse_from_rfc3339(s).is_ok()
                || chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").is_ok()
                || chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok();
            if !ok {
                errors.insert(name.to_string(), format!("{label} is not a date I can read."));
                continue;
            }
        }
        out.insert(name.to_string(), value);
    }
    (out, errors)
}

fn scalar_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn clean_value(f: &Value, v: &Value) -> Option<Value> {
    if f["type"] == "rows" {
        let mut rows = Vec::new();
        for sub in v.as_array().into_iter().flatten() {
            let Some(sub) = sub.as_object() else { continue };
            let mut row = serde_json::Map::new();
            let mut has_text = false;
            for col in f["columns"].as_array().into_iter().flatten() {
                let n = col["name"].as_str().unwrap_or("");
                let cell = sub.get(n).unwrap_or(&Value::Null);
                if col["type"] == "boolean" {
                    if matches!(cell, Value::Bool(true)) || cell == "true" || cell == "1" {
                        row.insert(n.into(), Value::Bool(true));
                    }
                    continue;
                }
                let mut text = scalar_text(cell).map(|s| s.trim().to_string()).unwrap_or_default();
                if let Some(opts) = col["options"].as_array() {
                    if !opts.iter().any(|o| o == text.as_str()) {
                        text.clear();
                    }
                }
                if !text.is_empty() {
                    row.insert(n.into(), Value::String(text));
                    has_text = true;
                }
            }
            if has_text {
                rows.push(Value::Object(row));
            }
        }
        return (!rows.is_empty()).then_some(Value::Array(rows));
    }
    if f["multiple"].as_bool().unwrap_or(false) {
        let items: Vec<Value> = v
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(scalar_text)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(Value::String)
            .collect();
        return (!items.is_empty()).then_some(Value::Array(items));
    }
    if f["type"] == "boolean" {
        return (matches!(v, Value::Bool(true)) || v == "true" || v == "1" || v == "on").then_some(Value::Bool(true));
    }
    let text = scalar_text(v)?;
    if text.trim().is_empty() {
        return None;
    }
    if f["type"] == "number" {
        let n: f64 = text.trim().parse().ok()?;
        return Some(if n.fract() == 0.0 && n.abs() < 9e15 { json!(n as i64) } else { json!(n) });
    }
    Some(Value::String(text.replace("\r\n", "\n")))
}
