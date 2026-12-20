//! Languages a site can publish in.
//!
//! A site has one main language (`locale` in the site settings) and, optionally, more
//! (`languages`). A fresh install has none extra, and then nothing about translation shows
//! anywhere: not in the admin, not on the site. Ticking a language in the settings is all
//! it takes to turn it on.
//!
//! A translation is a file next to the original, named by its code:
//!
//! ```text
//! content/posts/my-post/index.md       the original
//! content/posts/my-post/index.sv.md    Swedish
//! content/posts/my-post/index.pt-PT.md European Portuguese
//! ```
//!
//! It holds only what differs (title, summary, text, SEO fields), its own `status`, and
//! `source`: a fingerprint of the original when it was last translated, so the admin can
//! tell when the original has changed since.

use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Lang {
    /// BCP 47, as written in file names and `<html lang>`: en, sv, pt-PT.
    pub code: &'static str,
    /// In English, for the admin.
    pub name: &'static str,
    /// In the language itself, for readers.
    pub native: &'static str,
    pub flag: &'static str,
    /// For og:locale.
    pub og: &'static str,
}

/// The languages the settings offer. Others still work if written into the settings by
/// hand; they just show their code instead of a name.
pub const CATALOG: &[Lang] = &[
    Lang { code: "en", og: "en_GB", name: "English", native: "English", flag: "🇬🇧" },
    Lang { code: "sv", og: "sv_SE", name: "Swedish", native: "Svenska", flag: "🇸🇪" },
    Lang { code: "pt-PT", og: "pt_PT", name: "Portuguese (Portugal)", native: "Português", flag: "🇵🇹" },
    Lang { code: "pt-BR", og: "pt_BR", name: "Portuguese (Brazil)", native: "Português (Brasil)", flag: "🇧🇷" },
    Lang { code: "es", og: "es_ES", name: "Spanish", native: "Español", flag: "🇪🇸" },
    Lang { code: "fr", og: "fr_FR", name: "French", native: "Français", flag: "🇫🇷" },
    Lang { code: "de", og: "de_DE", name: "German", native: "Deutsch", flag: "🇩🇪" },
    Lang { code: "it", og: "it_IT", name: "Italian", native: "Italiano", flag: "🇮🇹" },
    Lang { code: "nl", og: "nl_NL", name: "Dutch", native: "Nederlands", flag: "🇳🇱" },
    Lang { code: "da", og: "da_DK", name: "Danish", native: "Dansk", flag: "🇩🇰" },
    Lang { code: "nb", og: "nb_NO", name: "Norwegian", native: "Norsk", flag: "🇳🇴" },
    Lang { code: "fi", og: "fi_FI", name: "Finnish", native: "Suomi", flag: "🇫🇮" },
    Lang { code: "pl", og: "pl_PL", name: "Polish", native: "Polski", flag: "🇵🇱" },
    Lang { code: "uk", og: "uk_UA", name: "Ukrainian", native: "Українська", flag: "🇺🇦" },
];

/// A language as the site and admin use it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Language {
    pub code: String,
    pub name: String,
    pub native: String,
    pub flag: String,
    /// In web addresses: lowercase (`/blog/my-post/pt-pt`).
    pub url: String,
    pub og: String,
}

pub fn language(code: &str) -> Language {
    match CATALOG.iter().find(|l| l.code.eq_ignore_ascii_case(code)) {
        Some(l) => Language { code: l.code.into(), name: l.name.into(), native: l.native.into(), flag: l.flag.into(), url: l.code.to_lowercase(), og: l.og.into() },
        None => Language { code: code.into(), name: code.into(), native: code.into(), flag: String::new(), url: code.to_lowercase(), og: code.replace('-', "_") },
    }
}

/// Codes are letters, digits and hyphens, at most 12 long: safe in a file name and a URL.
pub fn valid_code(code: &str) -> bool {
    !code.is_empty() && code.len() <= 12 && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !code.starts_with('-')
}

/// The file a translation lives in, next to the original's `index.md`.
pub fn file_name(code: &str) -> String {
    format!("index.{code}.md")
}

/// The code in `index.<code>.md`, if that is what the name is.
pub fn code_from_file(name: &str) -> Option<&str> {
    let code = name.strip_prefix("index.")?.strip_suffix(".md")?;
    valid_code(code).then_some(code)
}

/// The theme's own words in one language: `strings/<code>.json` laid over the language
/// without its region (pt-PT → pt), laid over English. A theme without the file, or a
/// missing key, falls back to English, so a half-translated theme still works.
pub fn strings(theme: &std::path::Path, code: &str) -> serde_json::Value {
    let read = |c: &str| -> Option<serde_json::Map<String, serde_json::Value>> {
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(theme.join("strings").join(format!("{c}.json"))).ok()?).ok()?.as_object().cloned()
    };
    let mut out = read("en").unwrap_or_default();
    let base = code.split('-').next().unwrap_or(code);
    for c in [base, code] {
        if c != "en" {
            if let Some(m) = read(c) {
                out.extend(m);
            }
        }
    }
    serde_json::Value::Object(out)
}

/// Interface support is intentionally narrower than the post language catalog.
pub const INTERFACE_CODES: [&str; 3] = ["en", "sv", "pt-PT"];

pub fn interface_languages() -> Vec<Language> {
    INTERFACE_CODES.iter().map(|code| language(code)).collect()
}

pub fn editor_strings(code: &str) -> &'static serde_json::Value {
    use serde_json::Value;
    use std::sync::LazyLock;
    static SV: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(include_str!("editor-sv.json")).unwrap());
    static PT: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(include_str!("editor-pt.json")).unwrap());
    match code {
        "sv" => &SV,
        "pt-PT" => &PT,
        _ => &Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_and_site_languages_are_a_subset_of_post_languages() {
        for code in INTERFACE_CODES {
            assert!(CATALOG.iter().any(|lang| lang.code == code));
        }
        assert!(CATALOG.len() > INTERFACE_CODES.len());
        assert_eq!(editor_strings("sv")["Settings"], "Inställningar");
        assert_eq!(editor_strings("pt-PT")["Settings"], "Definições");
        assert!(editor_strings("de").is_null());
    }

    #[test]
    fn every_editor_label_is_available_in_both_catalogs() {
        for (a, b) in [("sv", "pt-PT"), ("pt-PT", "sv")] {
            for label in editor_strings(a).as_object().unwrap().keys() {
                assert!(!editor_strings(b)[label].is_null(), "{b}: {label}");
            }
        }
    }
}
