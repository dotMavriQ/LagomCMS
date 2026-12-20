mod blocks;
mod brand;
mod content;
mod highlight;
mod html;
mod i18n;
mod images;
mod og;
mod pages;
mod serve;
mod site;
mod social;
mod social_feeds;
mod social_sync;
mod yaml_out;
mod accounts;
mod admin;
mod collections;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Result, bail};

/// Where everything is. With LAGOM_ROOT set, one data folder holds the site:
///
///   content/      the Markdown files
///   public/img/   the site's own static files, served under /img
///   assets/blog/  covers of older posts, named by file (hero_path /img/blog/<file>)
///   themes/       the site's own themes, if any (beside the shipped ones)
///   collections/  the site's own collection definitions, if any
///   var/          accounts, the social archive, the image cache, the trash
///
/// The program's own files (themes, admin, collections) are found from the working
/// directory, or LAGOM_APP. Without LAGOM_ROOT: local development, content in var/content,
/// and LAGOM_SITE may point at a folder with a site's own themes/ and collections/.
fn paths() -> site::Paths {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty()).map(PathBuf::from);
    let app = app_dir();
    let url = std::env::var("LAGOM_URL").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "http://localhost:4710".into());
    let gemini = std::env::var("LAGOM_GEMINI").ok().filter(|v| !v.is_empty());
    let theme = app.join("themes/default");
    let theme_fixed = env("LAGOM_THEME");
    if let Some(root) = env("LAGOM_ROOT") {
        return site::Paths {
            content: root.join("content"),
            theme,
            theme_fixed,
            app,
            site: Some(env("LAGOM_SITE").unwrap_or_else(|| root.clone())),
            hero_dir: Some(root.join("assets/blog")),
            static_dirs: vec![root.join("public/img")],
            cache: root.join("var/cache"),
            url,
            gemini,
        };
    }
    site::Paths {
        content: env("LAGOM_CONTENT").unwrap_or_else(|| app.join("var/content")),
        theme,
        theme_fixed,
        site: env("LAGOM_SITE"),
        hero_dir: env("LAGOM_HERO_DIR"),
        // Static files from a previous build of the site, if a reference copy is present.
        static_dirs: vec![app.join("reference/var/site/current/img")],
        cache: app.join("var/cache"),
        app,
        url,
        gemini,
    }
}

/// The program's own files: theme, admin, collections.
fn app_dir() -> PathBuf {
    std::env::var_os("LAGOM_APP").map(PathBuf::from).unwrap_or_else(|| std::env::current_dir().unwrap())
}

/// The folder for accounts, the social archive and the trash: beside the cache.
fn var_dir(p: &site::Paths) -> PathBuf {
    p.cache.parent().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("var"))
}

fn print_timings(b: &site::Built, total: std::time::Duration) {
    for (what, d) in &b.timings {
        eprintln!("  {what:<28} {:>8.2} ms", d.as_secs_f64() * 1000.0);
    }
    eprintln!("  {:<28} {:>8.2} ms  ({} files)", "total", total.as_secs_f64() * 1000.0, b.files.len());
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("dump-blocks") => {
            let content = content::Content::load(&PathBuf::from(&args[2]))?;
            let mut out = serde_json::Map::new();
            for (c, docs) in &content.collections {
                for d in docs {
                    out.insert(format!("{c}/{}", d.slug), d.blocks.clone().into());
                }
            }
            println!("{}", serde_json::Value::Object(out));
        }
        Some("yaml-roundtrip") => {
            // Every document's front matter, read and written back: how much comes out identical?
            let (mut same, mut total) = (0, 0);
            for entry in walkdir(&PathBuf::from(&args[2])) {
                let raw = std::fs::read_to_string(&entry)?;
                let (yaml, _) = content::split_front_matter(&raw);
                let fields = content::parse_yaml(yaml)?;
                let out = yaml_out::dump(&fields, &yaml_out::key_order(yaml));
                total += 1;
                if out.trim_end() == yaml.trim_end() {
                    same += 1;
                } else if args.get(3).map(String::as_str) == Some("-v") {
                    eprintln!("== {}", entry.display());
                    for (a, b) in yaml.lines().zip(out.lines()) {
                        if a != b {
                            eprintln!("  - {a}\n  + {b}");
                        }
                    }
                }
            }
            println!("{same}/{total} identical");
        }
        Some("render-posts") => {
            let content = content::Content::load(&PathBuf::from(&args[2]))?;
            highlight::init();
            let mut out = serde_json::Map::new();
            for d in content.list("posts") {
                let h = html::extract_headings(&d.blocks);
                out.insert(d.slug.clone(), html::render_blocks(&d.blocks, &h).into());
            }
            println!("{}", serde_json::Value::Object(out));
        }
        Some("build") => {
            let out = PathBuf::from(args.get(2).map(String::as_str).unwrap_or("dist"));
            let t = Instant::now();
            highlight::init();
            let ti = t.elapsed();
            let b = site::build(&paths())?;
            eprintln!("  {:<28} {:>8.2} ms", "highlighter start-up", ti.as_secs_f64() * 1000.0);
            print_timings(&b, t.elapsed());
            let tw = Instant::now();
            let tmp = out.with_extension("tmp");
            let _ = std::fs::remove_dir_all(&tmp);
            for (path, bytes) in &b.files {
                let rel = path.trim_start_matches('/');
                let mut p = tmp.join(rel);
                if p.extension().is_none() {
                    p.set_extension("html");
                }
                std::fs::create_dir_all(p.parent().unwrap())?;
                std::fs::write(&p, bytes.as_slice())?;
            }
            // Swap in one step: a reader never sees a half-written site.
            let old = out.with_extension("old");
            let _ = std::fs::remove_dir_all(&old);
            let _ = std::fs::rename(&out, &old);
            std::fs::rename(&tmp, &out)?;
            let _ = std::fs::remove_dir_all(&old);
            eprintln!("  {:<28} {:>8.2} ms", "write to disk", tw.elapsed().as_secs_f64() * 1000.0);
        }
        Some("serve") => {
            let port: u16 = args.get(2).and_then(|p| p.parse().ok()).unwrap_or(4710);
            let paths = paths();
            if !paths.content.exists() {
                let from = std::env::current_dir()?.join("reference/content");
                if std::env::var_os("LAGOM_ROOT").is_none() && from.is_dir() {
                    eprintln!("no {} yet: copying {}", paths.content.display(), from.display());
                    std::process::Command::new("cp").arg("-a").arg(&from).arg(&paths.content).status()?;
                } else {
                    // A fresh install: a start page, one page and one post to edit.
                    // /admin offers to create the first account.
                    eprintln!("no {} yet: starting a new site", paths.content.display());
                    std::fs::create_dir_all(&paths.content)?;
                    let starter = paths.app.join("starter");
                    if starter.is_dir() {
                        std::process::Command::new("cp").arg("-a").arg(format!("{}/.", starter.display())).arg(&paths.content).status()?;
                    }
                }
            }
            let t = Instant::now();
            highlight::init();
            let content = content::Content::load(&paths.content)?;
            let b = site::build_from(&paths, &content, Vec::new())?;
            print_timings(&b, t.elapsed());
            let tc = Instant::now();
            let map = serve::prepare(&b.files);
            eprintln!("  {:<28} {:>8.2} ms", "pre-compress (br + gzip)", tc.elapsed().as_secs_f64() * 1000.0);
            let store: serve::Store = Arc::new(tokio::sync::RwLock::new(map));
            let live = Arc::new(serve::Live {
                social: std::sync::RwLock::new((social::Settings::from_fields(content.single("social").map(|d| &d.fields)), b.social.map(Arc::new))),
                thumbs: paths.cache.join("thumbs"),
            });
            let archive_file = pages::archive_path(&paths);
            let content_dir = paths.content.clone();
            let admin = admin::Admin::new(paths, &app_dir(), store.clone(), content, live.clone());
            let app = admin::router(admin.clone()).merge(serve::router(store, live.clone()));
            let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
            rt.block_on(async move {
                // /social: look at the instance every ten minutes, or when the rules change.
                if std::env::var_os("LAGOM_NO_SYNC").is_none() {
                    tokio::spawn(async move {
                        loop {
                            let (file, dir) = (archive_file.clone(), content_dir.clone());
                            let outcome = tokio::task::spawn_blocking(move || {
                                let rules = content::Content::load(&dir).ok();
                                social_sync::sync(&file, rules.as_ref().and_then(|c| c.single("social")).map(|d| &d.fields))
                            })
                            .await;
                            if let Ok(o) = outcome {
                                eprintln!("social sync: {}", o.message);
                                if o.changed {
                                    let _ = admin.republish().await;
                                }
                            }
                            let _ = tokio::time::timeout(social_sync::EVERY, social_sync::KICK.notified()).await;
                        }
                    });
                }
                // 127.0.0.1 unless told otherwise (LAGOM_BIND=0.0.0.0 inside a container).
                let bind: std::net::IpAddr = std::env::var("LAGOM_BIND").ok().and_then(|b| b.parse().ok()).unwrap_or([127, 0, 0, 1].into());
                let listener = tokio::net::TcpListener::bind((bind, port)).await?;
                eprintln!("LagomCMS {} on http://{bind}:{port}  (admin: /admin)", site::VERSION);
                axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).await?;
                anyhow::Ok(())
            })?;
        }
        Some("social-sync") => {
            // Bring /social's archive up to date now. A running server picks it up at its next look.
            let p = paths();
            let content = content::Content::load(&p.content)?;
            let o = social_sync::sync(&pages::archive_path(&p), content.single("social").map(|d| &d.fields));
            println!("{}", o.message);
        }
        Some("add-user") => {
            // lagom add-user EMAIL [admin|editor], password on stdin.
            let mut password = String::new();
            std::io::stdin().read_line(&mut password)?;
            let password = password.trim_end_matches(['\n', '\r']);
            if password.chars().count() < 10 {
                bail!("the password needs at least 10 characters");
            }
            let role = if args.get(3).map(String::as_str) == Some("editor") { accounts::Role::Editor } else { accounts::Role::Admin };
            let accounts = accounts::Accounts::open(var_dir(&paths()).join("accounts.json"));
            accounts.save_user(&args[2], accounts::hash_password(password), role);
            println!("saved {}", args[2]);
        }
        Some("import-accounts") => {
            // Users from LagomCMS 2's accounts.sqlite. Their bcrypt hashes keep working and
            // become argon2id at the next sign-in. Sessions are not brought over.
            let out = std::process::Command::new("sqlite3").args(["-json", "-readonly", &args[2], "SELECT email, password_hash, role FROM users"]).output()?;
            let rows: Vec<std::collections::HashMap<String, serde_json::Value>> = serde_json::from_slice(&out.stdout).unwrap_or_default();
            let accounts = accounts::Accounts::open(var_dir(&paths()).join("accounts.json"));
            println!("imported {} account(s)", accounts.import_rows(&rows));
        }
        _ => bail!("usage: lagom <build [DIR] | serve [PORT] | dump-blocks CONTENT | render-posts CONTENT>"),
    }
    Ok(())
}

fn walkdir(root: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(root) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walkdir(&p));
            } else if p.file_name().is_some_and(|n| n == "index.md") {
                out.push(p);
            }
        }
    }
    out
}
