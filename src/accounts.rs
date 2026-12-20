//! Accounts and sessions, without a database.
//!
//! One process owns them, so they live in memory and are written to var/accounts.json
//! (temporary file, then rename) whenever they change. Session tokens are never stored,
//! only their SHA-256, so a copy of the file cannot be used to sign in. Failed sign-ins
//! are counted in memory: they only matter for fifteen minutes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const COOKIE: &str = "lagom_sid";
/// Not a secret: only tells the public site to fetch the editing circle. Proof is the session.
pub const HINT_COOKIE: &str = "lagom_hint";
const SESSION_LIFETIME: u64 = 30 * 24 * 3600;
const MAX_FAILURES_PER_EMAIL: usize = 5;
const MAX_FAILURES_PER_ADDRESS: usize = 20;
const FAILURE_WINDOW: u64 = 15 * 60;
/// Checked when the email is unknown, so a wrong address takes as long as a wrong password.
static DUMMY_HASH: once_cell::sync::Lazy<String> = once_cell::sync::Lazy::new(|| hash_password("not anyone's password"));

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Editor,
    Admin,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: u64,
    pub email: String,
    pub password_hash: String,
    #[serde(default)]
    pub editor_language: Option<String>,
    pub role: Role,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Session {
    token_hash: String,
    user_id: u64,
    csrf: String,
    expires_at: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Store {
    users: Vec<User>,
    sessions: Vec<Session>,
}

/// Who is signed in on a request.
#[derive(Debug, Clone, Serialize)]
pub struct Current {
    pub id: u64,
    pub email: String,
    pub role: Role,
    pub csrf: String,
    pub editor_language: String,
}

pub struct Accounts {
    path: PathBuf,
    store: Mutex<Store>,
    failures: Mutex<Vec<(String, String, u64)>>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::fill(&mut buf[..]);
    hex::encode(buf)
}

fn sha256(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

pub fn hash_password(password: &str) -> String {
    let mut salt = [0u8; 16];
    rand::fill(&mut salt);
    let salt = SaltString::encode_b64(&salt).expect("salt");
    Argon2::default().hash_password(password.as_bytes(), &salt).expect("argon2").to_string()
}

/// argon2id for our own hashes; bcrypt for ones brought over from LagomCMS 2.
fn verify(password: &str, hash: &str) -> bool {
    if hash.starts_with("$2") {
        return bcrypt::verify(password, hash).unwrap_or(false);
    }
    PasswordHash::new(hash).map(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok()).unwrap_or(false)
}

impl Accounts {
    pub fn open(path: PathBuf) -> Self {
        let store = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Accounts { path, store: Mutex::new(store), failures: Mutex::new(Vec::new()) }
    }

    fn save(&self, store: &Store) {
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = self.path.with_extension(format!("{}.tmp", random_hex(4)));
        if std::fs::write(&tmp, serde_json::to_vec_pretty(store).unwrap()).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
            }
            let _ = std::fs::rename(&tmp, &self.path);
        }
    }

    pub fn has_any_user(&self) -> bool {
        !self.store.lock().unwrap().users.is_empty()
    }

    /// Add or update a user. The hash is made here; a plain password is never kept.
    pub fn save_user(&self, email: &str, password_hash: String, role: Role) {
        let mut s = self.store.lock().unwrap();
        let email = email.trim().to_lowercase();
        if let Some(u) = s.users.iter_mut().find(|u| u.email == email) {
            u.password_hash = password_hash;
            u.role = role;
        } else {
            let id = s.users.iter().map(|u| u.id).max().unwrap_or(0) + 1;
            s.users.push(User { id, email, password_hash, role, editor_language: None });
        }
        self.save(&s);
    }

    pub fn is_locked_out(&self, ip: &str, email: &str) -> bool {
        let since = now().saturating_sub(FAILURE_WINDOW);
        let email = email.trim().to_lowercase();
        let f = self.failures.lock().unwrap();
        f.iter().filter(|(_, e, at)| *e == email && *at > since).count() >= MAX_FAILURES_PER_EMAIL
            || f.iter().filter(|(i, _, at)| i == ip && *at > since).count() >= MAX_FAILURES_PER_ADDRESS
    }

    /// Check an email and password. On success, a new session's cookie value.
    pub fn sign_in(&self, email: &str, password: &str, ip: &str) -> Option<String> {
        let email = email.trim().to_lowercase();
        let user = self.store.lock().unwrap().users.iter().find(|u| u.email == email).cloned();
        let ok = verify(password, user.as_ref().map(|u| u.password_hash.as_str()).unwrap_or(DUMMY_HASH.as_str())) && user.is_some();
        let t = now();
        if !ok {
            self.failures.lock().unwrap().push((ip.to_string(), email, t));
            return None;
        }
        let user = user.unwrap();
        self.failures.lock().unwrap().retain(|(_, e, at)| *e != email && *at > t.saturating_sub(FAILURE_WINDOW));
        let token = random_hex(32);
        let mut s = self.store.lock().unwrap();
        s.sessions.retain(|x| x.expires_at > t);
        // A hash brought over from LagomCMS 2 is upgraded to argon2id now that we know the password.
        if user.password_hash.starts_with("$2") {
            if let Some(u) = s.users.iter_mut().find(|u| u.id == user.id) {
                u.password_hash = hash_password(password);
            }
        }
        s.sessions.push(Session { token_hash: sha256(&token), user_id: user.id, csrf: random_hex(32), expires_at: t + SESSION_LIFETIME });
        self.save(&s);
        Some(token)
    }

    pub fn current(&self, token: &str) -> Option<Current> {
        if token.is_empty() {
            return None;
        }
        let h = sha256(token);
        let t = now();
        let s = self.store.lock().unwrap();
        let session = s.sessions.iter().find(|x| x.token_hash == h && x.expires_at > t)?;
        let u = s.users.iter().find(|u| u.id == session.user_id)?;
        Some(Current { id: u.id, email: u.email.clone(), role: u.role, csrf: session.csrf.clone(), editor_language: u.editor_language.clone().unwrap_or_else(|| "en".into()) })
    }

    pub fn set_editor_language(&self, user_id: u64, code: &str) -> bool {
        if !crate::i18n::INTERFACE_CODES.contains(&code) {
            return false;
        }
        let mut store = self.store.lock().unwrap();
        let Some(user) = store.users.iter_mut().find(|u| u.id == user_id) else { return false };
        user.editor_language = Some(code.into());
        self.save(&store);
        true
    }

    pub fn sign_out(&self, token: &str) {
        let h = sha256(token);
        let mut s = self.store.lock().unwrap();
        s.sessions.retain(|x| x.token_hash != h);
        self.save(&s);
    }

    /// Change a password. Every other session of that user ends.
    pub fn change_password(&self, user_id: u64, current: &str, new: &str, keep_token: &str) -> bool {
        let mut s = self.store.lock().unwrap();
        let Some(u) = s.users.iter_mut().find(|u| u.id == user_id) else { return false };
        if !verify(current, &u.password_hash) {
            return false;
        }
        u.password_hash = hash_password(new);
        let keep = sha256(keep_token);
        s.sessions.retain(|x| x.user_id != user_id || x.token_hash == keep);
        self.save(&s);
        true
    }

    pub fn cookie(token: &str, secure: bool) -> String {
        let max_age = if token.is_empty() { 0 } else { SESSION_LIFETIME };
        format!("{COOKIE}={token}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Lax{}", if secure { "; Secure" } else { "" })
    }

    pub fn hint_cookie(on: bool, secure: bool) -> String {
        let max_age = if on { SESSION_LIFETIME } else { 0 };
        format!("{HINT_COOKIE}=1; Path=/; Max-Age={max_age}; SameSite=Lax{}", if secure { "; Secure" } else { "" })
    }

    /// Bring users over from LagomCMS 2's accounts.sqlite, via the sqlite3 tool's JSON output.
    pub fn import_rows(&self, rows: &[HashMap<String, serde_json::Value>]) -> usize {
        let mut n = 0;
        for r in rows {
            let (Some(email), Some(hash), Some(role)) =
                (r.get("email").and_then(|v| v.as_str()), r.get("password_hash").and_then(|v| v.as_str()), r.get("role").and_then(|v| v.as_str()))
            else {
                continue;
            };
            let role = if role == "admin" { Role::Admin } else { Role::Editor };
            self.save_user(email, hash.to_string(), role);
            n += 1;
        }
        n
    }
}

/// Compare two strings without leaking where they first differ.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_preferences_are_independent_and_survive_reopening_legacy_accounts() {
        let path = std::env::temp_dir().join(format!("lagom-test-{}.json", random_hex(12)));
        std::fs::write(&path, r#"{"users":[{"id":1,"email":"a","role":"admin","password_hash":"unused"},{"id":2,"email":"b","role":"editor","password_hash":"unused"}],"sessions":[]}"#).unwrap();
        let db = Accounts::open(path.clone());
        assert!(!db.set_editor_language(2, "pt-BR"));
        assert!(!db.set_editor_language(3, "sv"));
        assert!(db.set_editor_language(1, "pt-PT"));
        let reopened = Accounts::open(path.clone());
        let store = reopened.store.lock().unwrap();
        assert_eq!(store.users[0].editor_language.as_deref(), Some("pt-PT"));
        assert_eq!(store.users[1].editor_language, None);
        std::fs::remove_file(path).unwrap();
    }
}
