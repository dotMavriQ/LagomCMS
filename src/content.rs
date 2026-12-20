//! Content on disk: `content/<collection>/<slug>/index.md`, YAML front matter plus a
//! Markdown body. Files are the source of truth; everything else is derived from them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result};
use rayon::prelude::*;
use serde_json::{Map, Value};

use crate::blocks;

/// One document, parsed.
#[derive(Debug, Clone)]
pub struct Doc {
    pub collection: String,
    pub slug: String,
    pub path: PathBuf,
    /// blake3 of the raw file: changes whenever the file does.
    pub hash: String,
    pub modified_at: i64,
    pub fields: Map<String, Value>,
    pub blocks: Vec<Value>,
    pub parse_error: Option<String>,
    /// Set on a translation: its language code (`sv`, `pt-PT`). None on an original.
    pub lang: Option<String>,
    /// An original's translations (`index.<code>.md` beside it), in code order.
    pub translations: Vec<Doc>,
}

impl Doc {
    pub fn str(&self, key: &str) -> Option<&str> {
        self.fields.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
    }

    pub fn translation(&self, code: &str) -> Option<&Doc> {
        self.translations.iter().find(|t| t.lang.as_deref().is_some_and(|l| l.eq_ignore_ascii_case(code)))
    }

    /// A translation as a reader sees it: the original's fields (date, tags, cover...)
    /// with the translation's own on top, and the translation's text.
    pub fn merged(&self, tr: &Doc) -> Doc {
        let mut fields = self.fields.clone();
        for (k, v) in &tr.fields {
            if k != "source" {
                fields.insert(k.clone(), v.clone());
            }
        }
        Doc {
            collection: self.collection.clone(),
            slug: self.slug.clone(),
            path: tr.path.clone(),
            hash: tr.hash.clone(),
            modified_at: tr.modified_at,
            fields,
            blocks: if tr.blocks.is_empty() { self.blocks.clone() } else { tr.blocks.clone() },
            parse_error: tr.parse_error.clone(),
            lang: tr.lang.clone(),
            translations: Vec::new(),
        }
    }

    /// A fingerprint of what gets translated: the named fields and the text. A
    /// translation stores this as `source`; when the original's no longer matches, the
    /// original has changed since and the translation may be out of date.
    pub fn source_hash(&self, names: &[String]) -> String {
        let fields: Vec<&Value> = names.iter().map(|n| self.fields.get(n).unwrap_or(&Value::Null)).collect();
        let text = serde_json::json!([fields, self.blocks]).to_string();
        blake3::hash(text.as_bytes()).to_hex()[..16].to_string()
    }
}

/// Every document of every collection, by collection, in slug order.
#[derive(Debug, Default, Clone)]
pub struct Content {
    pub root: PathBuf,
    pub collections: BTreeMap<String, Vec<Doc>>,
}

impl Content {
    pub fn load(root: &Path) -> Result<Self> {
        let mut files = Vec::new();
        let mut translations = Vec::new();
        for coll in std::fs::read_dir(root).with_context(|| format!("reading {}", root.display()))? {
            let coll = coll?;
            if !coll.file_type()?.is_dir() {
                continue;
            }
            let cname = coll.file_name().to_string_lossy().into_owned();
            if cname.starts_with('.') {
                continue;
            }
            // A singleton (site, home, cv...) is one file right in its folder.
            let single = coll.path().join("index.md");
            if single.is_file() {
                files.push((cname.clone(), cname.clone(), single));
            }
            for d in std::fs::read_dir(coll.path())? {
                let d = d?;
                let md = d.path().join("index.md");
                if d.file_type()?.is_dir() && md.is_file() {
                    let slug = d.file_name().to_string_lossy().into_owned();
                    // Translations sit beside the original as index.<code>.md.
                    for f in std::fs::read_dir(d.path())?.flatten() {
                        let name = f.file_name().to_string_lossy().into_owned();
                        if let Some(code) = crate::i18n::code_from_file(&name) {
                            translations.push((cname.clone(), slug.clone(), code.to_string(), f.path()));
                        }
                    }
                    files.push((cname.clone(), slug, md));
                }
            }
        }
        // Parsing is independent per file: spread it over every core.
        let docs: Vec<Doc> = files
            .par_iter()
            .map(|(c, s, p)| load_doc(p, c, s))
            .collect::<Result<_>>()?;
        let mut tdocs: Vec<Doc> = translations
            .par_iter()
            .map(|(c, s, code, p)| {
                let mut d = load_doc(p, c, s)?;
                d.lang = Some(code.clone());
                Ok(d)
            })
            .collect::<Result<_>>()?;
        tdocs.sort_by(|a, b| a.lang.cmp(&b.lang));
        let mut collections: BTreeMap<String, Vec<Doc>> = BTreeMap::new();
        for d in docs {
            collections.entry(d.collection.clone()).or_default().push(d);
        }
        for v in collections.values_mut() {
            v.sort_by(|a, b| a.slug.cmp(&b.slug));
        }
        for t in tdocs {
            if let Some(d) = collections.get_mut(&t.collection).and_then(|v| v.iter_mut().find(|d| d.slug == t.slug)) {
                d.translations.push(t);
            }
        }
        Ok(Content { root: root.to_path_buf(), collections })
    }

    pub fn list(&self, collection: &str) -> &[Doc] {
        self.collections.get(collection).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn get(&self, collection: &str, slug: &str) -> Option<&Doc> {
        self.list(collection).iter().find(|d| d.slug == slug)
    }

    /// A singleton collection (home, site, contact, ...): its one document.
    pub fn single(&self, collection: &str) -> Option<&Doc> {
        let l = self.list(collection);
        l.iter().find(|d| d.slug == "index" || d.slug == collection).or(l.first())
    }
}

pub fn load_doc(path: &Path, collection: &str, slug: &str) -> Result<Doc> {
    let raw = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut doc = doc_from_text(&raw, path, collection, slug);
    doc.modified_at = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    Ok(doc)
}

/// A document from its text, as if it were the file at `path` (the editor's preview).
pub fn doc_from_text(raw: &str, path: &Path, collection: &str, slug: &str) -> Doc {
    let (yaml, body) = split_front_matter(raw);
    let (fields, parse_error) = match parse_yaml(yaml) {
        Ok(f) => (f, None),
        Err(e) => (Map::new(), Some(format!("front matter: {e}"))),
    };
    Doc {
        collection: collection.to_string(),
        slug: slug.to_string(),
        path: path.to_path_buf(),
        hash: blake3::hash(raw.as_bytes()).to_hex().to_string(),
        modified_at: 0,
        fields,
        blocks: blocks::parse(body),
        parse_error,
        lang: None,
        translations: Vec::new(),
    }
}

/// `---` must be the very first line, so a horizontal rule further down is never taken
/// for front matter. Same rules as LagomCMS 2's FrontMatter::split.
pub fn split_front_matter(raw: &str) -> (&str, &str) {
    static RE_BODY: once_cell::sync::Lazy<regex::Regex> =
        once_cell::sync::Lazy::new(|| regex::Regex::new(r"(?s)\A---[ \t]*\r?\n(.*?)\r?\n---[ \t]*\r?\n").unwrap());
    static RE_ONLY: once_cell::sync::Lazy<regex::Regex> =
        once_cell::sync::Lazy::new(|| regex::Regex::new(r"(?s)\A---[ \t]*\r?\n(.*?)\r?\n---[ \t]*\z").unwrap());
    if let Some(c) = RE_BODY.captures(raw) {
        let whole = c.get(0).unwrap();
        return (c.get(1).unwrap().as_str(), &raw[whole.end()..]);
    }
    if let Some(c) = RE_ONLY.captures(raw) {
        return (c.get(1).unwrap().as_str(), "");
    }
    ("", raw)
}

pub fn parse_yaml(yaml: &str) -> Result<Map<String, Value>> {
    if yaml.trim().is_empty() {
        return Ok(Map::new());
    }
    // Dates stay text (LagomCMS 2 does the same): YAML would otherwise turn
    // 2026-12-01 into something that is not what the author typed.
    let v: serde_norway::Value = serde_norway::from_str(yaml)?;
    match serde_json::to_value(v)? {
        Value::Object(m) => Ok(m),
        _ => Ok(Map::new()),
    }
}
