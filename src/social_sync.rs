//! Keeping the /social archive (`var/social.json`) up to date from the fediverse instance.
//!
//! The site never asks the instance anything while serving a page: it answers from this
//! file. The sync is what fills it, every ten minutes and right after the Social settings
//! are saved. If the instance is down, what is being served stays served.
//!
//! The rules are content (`content/social/index.md`):
//!
//! * per account: hide replies, hide boosts, media only (the instance filters these itself),
//!   and "keep @-openers with media";
//! * public only, and hide posts that open by naming somebody (applied here).
//!
//! Each account is only asked for what is newer than the newest post held, which is
//! usually one request that comes back empty. When the rules change, the archive is
//! rebuilt from each account's first post.

use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value, json};

const BATCH: usize = 40;
const MAX_BATCHES: usize = 60;
const PACE: Duration = Duration::from_millis(350);
pub const EVERY: Duration = Duration::from_secs(600);

/// Wakes the sync loop early, e.g. after the Social settings were saved.
pub static KICK: tokio::sync::Notify = tokio::sync::Notify::const_new();

#[derive(Debug, Clone, serde::Serialize)]
struct Account {
    acct: String,
    hide_replies: bool,
    hide_boosts: bool,
    media_only: bool,
    media_mentions: bool,
}

pub(crate) struct Rules {
    instance: String,
    accounts: Vec<Account>,
    public_only: bool,
    hide_mention_openers: bool,
}

impl Rules {
    pub(crate) fn from(f: Option<&Map<String, Value>>) -> Rules {
        let flag = |v: &Value, k: &str| v.get(k).and_then(Value::as_bool) == Some(true);
        let accounts = f
            .and_then(|f| f.get("accounts"))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|row| {
                        let acct = row.get("acct")?.as_str()?.trim().trim_start_matches('@').to_string();
                        (!acct.is_empty()).then(|| Account {
                            acct,
                            hide_replies: flag(row, "hide_replies"),
                            hide_boosts: flag(row, "hide_boosts"),
                            media_only: flag(row, "media_only"),
                            media_mentions: flag(row, "media_mentions"),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let top = |k: &str| f.and_then(|f| f.get(k)).and_then(Value::as_bool) == Some(true);
        Rules {
            instance: f.and_then(|f| f.get("instance")).and_then(Value::as_str).unwrap_or("").trim_end_matches('/').to_string(),
            accounts,
            public_only: f.and_then(|m| m.get("public_only")).and_then(Value::as_bool).unwrap_or(true),
            hide_mention_openers: top("hide_mention_openers"),
        }
    }

    /// Everything that decides which posts are in the archive. Page size is not part of it.
    pub(crate) fn fingerprint(&self) -> String {
        let mut v = json!([self.instance, self.accounts, self.public_only, self.hide_mention_openers]);
        // Refresh old snapshots that could contain unchecked visibility or empty boosts.
        if !self.public_only || self.accounts.iter().any(|a| !a.hide_boosts) {
            v = json!([v, "checked-visibility-and-boosts"]);
        }
        format!("lagom3:{}", blake3::hash(v.to_string().as_bytes()).to_hex())
    }

    fn visible(&self, status: &Value, account: &Account) -> bool {
        let allowed = |s: &Value| match s["visibility"].as_str() {
            Some("public") => true,
            Some("unlisted") => !self.public_only,
            _ => false,
        };
        let original = status.get("reblog").filter(|p| !p.is_null());
        let post = original.unwrap_or(status);
        if !allowed(status) || !allowed(post) || (account.hide_boosts && original.is_some())
            || (account.hide_replies && !post["in_reply_to_id"].is_null())
            || (account.media_only && !post["media_attachments"].as_array().is_some_and(|m| !m.is_empty())) {
            return false;
        }
        // A post that opens by naming somebody is half of a conversation. The instance
        // marks a mention with an h-card span. Kept when the account allows it and the
        // post carries pictures: then the mention just says who was there.
        if self.hide_mention_openers {
            let body = post.get("content").and_then(Value::as_str).unwrap_or("");
            let body = body.trim_start();
            let body = body.strip_prefix("<p>").unwrap_or(body).trim_start();
            let has_media = post.get("media_attachments").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
            let mention = body.starts_with("<span class=\"h-card\">") || body.starts_with('@') || (body.starts_with("<a ") && body.split('>').next().is_some_and(|a| a.contains("mention")));
            if mention && !(account.media_mentions && has_media) {
                return false;
            }
        }
        true
    }

    fn statuses_url(&self, id: &str, a: &Account, extra: &[(&str, &str)]) -> String {
        let mut q = vec![format!("limit={BATCH}")];
        q.extend(extra.iter().map(|(k, v)| format!("{k}={}", urlencode(v))));
        if a.hide_replies {
            q.push("exclude_replies=true".into());
        }
        if a.hide_boosts {
            q.push("exclude_reblogs=true".into());
        }
        if a.media_only {
            q.push("only_media=true".into());
        }
        format!("{}/api/v1/accounts/{}/statuses?{}", self.instance, urlencode(id), q.join("&"))
    }
}

fn urlencode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn fetch(url: &str) -> Result<Value, String> {
    let host = url.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or(url).to_string();
    let mut res = ureq::get(url)
        .header("Accept", "application/json")
        .header("User-Agent", "lagomcms-social/3")
        .config()
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .call()
        .map_err(|e| format!("{host}: {e}"))?;
    let body = res.body_mut().with_config().limit(20 * 1024 * 1024).read_to_string().map_err(|e| format!("{host}: {e}"))?;
    serde_json::from_str(&body).map_err(|_| format!("{host} did not answer with JSON"))
}

/// Only what the site draws; empty values left out, as the site expects.
fn shape(status: &Value) -> Value {
    let s = status.get("reblog").filter(|s| !s.is_null()).unwrap_or(status);
    let filled = |v: Option<&Value>| v.filter(|v| !v.is_null() && v.as_str() != Some("")).cloned();
    let mut post = Map::new();
    let put = |m: &mut Map<String, Value>, k: &str, v: Option<Value>| {
        if let Some(v) = v {
            m.insert(k.into(), v);
        }
    };
    put(&mut post, "id", filled(status.get("id")));
    put(&mut post, "url", filled(s.get("url")).or_else(|| filled(s.get("uri"))));
    put(&mut post, "created_at", filled(status.get("created_at")));
    put(&mut post, "content", filled(s.get("content")));
    put(&mut post, "spoiler_text", filled(s.get("spoiler_text")));
    post.insert("sensitive".into(), Value::Bool(s.get("sensitive").and_then(Value::as_bool) == Some(true)));
    if !status["reblog"].is_null() {
        let author = s["account"]["acct"].as_str().unwrap_or("");
        let html = s["content"].as_str().unwrap_or("");
        post.insert("content".into(), format!("<p>↻ @{}</p>{}", crate::social::esc(author), ammonia::clean(html)).into());
    }
    let a = status.get("account");
    let mut account = Map::new();
    for k in ["acct", "display_name", "avatar"] {
        put(&mut account, k, filled(a.and_then(|a| a.get(k))));
    }
    post.insert("account".into(), account.into());
    let media: Vec<Value> = s
        .get("media_attachments")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|m| {
                    let mut o = Map::new();
                    put(&mut o, "type", filled(m.get("type")));
                    put(&mut o, "url", filled(m.get("url")));
                    put(&mut o, "preview_url", filled(m.get("preview_url")).or_else(|| filled(m.get("url"))));
                    put(&mut o, "description", filled(m.get("description")));
                    let meta = m.get("meta");
                    let dim = |k: &str| filled(meta.and_then(|x| x.get("small")).and_then(|x| x.get(k))).or_else(|| filled(meta.and_then(|x| x.get("original")).and_then(|x| x.get(k))));
                    put(&mut o, "width", dim("width"));
                    put(&mut o, "height", dim("height"));
                    Value::Object(o)
                })
                .collect()
        })
        .unwrap_or_default();
    if !media.is_empty() {
        post.insert("media".into(), media.into());
    }
    Value::Object(post)
}

pub struct Outcome {
    /// Posts were added or removed: the site should be republished.
    pub changed: bool,
    pub message: String,
}

/// Bring the archive at `path` up to date under the rules in `fields`. Blocking: run it
/// off the async threads. Never throws the archive away on failure.
pub fn sync(path: &Path, fields: Option<&Map<String, Value>>) -> Outcome {
    let rules = Rules::from(fields);
    let store: Option<Value> = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok());
    if rules.instance.is_empty() || rules.accounts.is_empty() {
        return Outcome { changed: false, message: "No instance or accounts set.".into() };
    }
    let fingerprint = rules.fingerprint();
    // Legacy archives have no verifiable rules. Rebuild before syndicating them.
    let rebuild = store.as_ref().and_then(|s| s["rules"].as_str()) != Some(fingerprint.as_str());
    let mut posts: Vec<Value> = if rebuild { Vec::new() } else { store.as_ref().and_then(|s| s["posts"].as_array().cloned()).unwrap_or_default() };
    let mut ids: Map<String, Value> = if rebuild { Map::new() } else { store.as_ref().and_then(|s| s["account_ids"].as_object().cloned()).unwrap_or_default() };

    let mut run = || -> Result<usize, String> {
        let mut added = 0;
        for a in &rules.accounts {
            let id = match ids.get(&a.acct).and_then(Value::as_str) {
                Some(id) => id.to_string(),
                None => {
                    let found = fetch(&format!("{}/api/v1/accounts/lookup?acct={}", rules.instance, urlencode(&a.acct)))?;
                    let id = found.get("id").and_then(Value::as_str).ok_or(format!("the instance does not know {}", a.acct))?.to_string();
                    ids.insert(a.acct.clone(), id.clone().into());
                    id
                }
            };
            let mut fresh = Vec::new();
            if rebuild {
                let mut older: Option<String> = None;
                for _ in 0..MAX_BATCHES {
                    let extra: Vec<(&str, &str)> = older.as_deref().map(|o| vec![("max_id", o)]).unwrap_or_default();
                    let batch = fetch(&rules.statuses_url(&id, a, &extra))?;
                    let batch = batch.as_array().cloned().unwrap_or_default();
                    if batch.is_empty() {
                        break;
                    }
                    for s in &batch {
                        if rules.visible(s, a) {
                            fresh.push(shape(s));
                        }
                        older = s.get("id").and_then(Value::as_str).map(String::from);
                    }
                    std::thread::sleep(PACE);
                }
            } else {
                let newest = posts.iter().find(|p| p["account"]["acct"].as_str() == Some(&a.acct)).and_then(|p| p["id"].as_str()).map(String::from);
                let extra: Vec<(&str, &str)> = newest.as_deref().map(|n| vec![("since_id", n)]).unwrap_or_default();
                for s in fetch(&rules.statuses_url(&id, a, &extra))?.as_array().cloned().unwrap_or_default() {
                    if rules.visible(&s, a) {
                        fresh.push(shape(&s));
                    }
                }
            }
            let held: std::collections::HashSet<String> = posts.iter().filter_map(|p| p["id"].as_str().map(String::from)).collect();
            for p in fresh {
                if p["id"].as_str().is_some_and(|i| !held.contains(i)) {
                    posts.push(p);
                    added += 1;
                }
            }
        }
        Ok(added)
    };

    let now = chrono::Utc::now().timestamp();
    match run() {
        Ok(added) => {
            // Newest first; ISO dates sort as text.
            posts.sort_by(|a, b| b["created_at"].as_str().unwrap_or("").cmp(a["created_at"].as_str().unwrap_or("")));
            let total = posts.len();
            save(path, &json!({"posts": posts, "rules": fingerprint, "account_ids": ids, "checked_at": now}));
            Outcome {
                changed: rebuild || added > 0,
                message: if rebuild { format!("Rebuilt the archive: {total} posts.") } else if added > 0 { format!("Added {added} new posts.") } else { "Nothing new.".into() },
            }
        }
        Err(e) => {
            if let Some(mut s) = store {
                s["checked_at"] = now.into();
                save(path, &s);
            }
            Outcome { changed: false, message: format!("Sync failed, the archive is unchanged: {e}") }
        }
    }
}

/// Beside the real file, then renamed over it: a reader never sees half an archive.
fn save(path: &Path, v: &Value) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_and_account_exceptions() {
        let data = json!({"accounts":[{"acct":"one","media_mentions":true,"hide_replies":true},
            {"acct":"two","hide_boosts":true,"media_only":true}],"hide_mention_openers":true});
        let mut rules = Rules::from(data.as_object());
        let a = &rules.accounts[0];
        let b = &rules.accounts[1];
        let post = json!({"visibility":"public","content":"<p>@friend hi</p>","media_attachments":[{}]});
        assert!(rules.visible(&post, a));
        assert!(!rules.visible(&post, b));
        assert!(!rules.visible(&json!({"visibility":"public","in_reply_to_id":"2"}), a));
        assert!(!rules.visible(&json!({"visibility":"public"}), b));
        assert!(!rules.visible(&json!({"visibility":"unlisted"}), a));
        rules.public_only = false;
        assert!(rules.visible(&json!({"visibility":"unlisted"}), a));
        for v in ["private", "direct", "unknown"] {
            assert!(!rules.visible(&json!({"visibility":v}), a));
            assert!(!rules.visible(&json!({"visibility":"public","reblog":{"visibility":v}}), a));
        }
        let boost = json!({"visibility":"public","id":"42","reblog":{"visibility":"public",
            "content":"Original","media_attachments":[{}],"url":"https://example.org/1"}});
        assert!(rules.visible(&boost, a));
        assert!(!rules.visible(&boost, b));
        assert_eq!(shape(&boost)["url"], "https://example.org/1");
        assert_eq!(shape(&boost)["id"], "42");
    }
}
