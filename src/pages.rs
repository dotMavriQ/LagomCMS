//! The site's standalone pages: home, about, cv, portfolio, contact, social and 404.
//! Each one shapes its content into plain data here; the theme's template draws it.

use std::path::Path;

use anyhow::Result;
use base64::Engine;
use chrono::{TimeZone, Utc};
use minijinja::{Environment, Value as JV, context};
use serde_json::{Map, Value, json};

use crate::content::{Content, Doc};
use crate::images::Images;
use crate::site::{Paths, Post, SiteCfg};
use crate::social;

pub struct Ctx<'a> {
    pub search: std::cell::RefCell<Vec<Value>>,
    pub cfg: &'a SiteCfg,
    pub content: &'a Content,
    pub paths: &'a Paths,
    pub env: &'a Environment<'a>,
    pub shared: &'a JV,
    pub images: &'a Images,
    #[allow(dead_code)]
    pub posts: &'a [Post],
}

type Out = Vec<(String, Vec<u8>)>;

fn arr<'a>(d: &'a Doc, k: &str) -> &'a [Value] {
    d.fields.get(k).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn strs(d: &Doc, k: &str) -> Vec<String> {
    arr(d, k).iter().filter_map(|v| v.as_str().map(String::from)).collect()
}

/// An email address is never written into the page: reversed base64, decoded by the site script.
fn scramble(email: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(email).chars().rev().collect()
}

fn is_email(s: &str) -> bool {
    let s = s.trim_start_matches("mailto:");
    let mut parts = s.split('@');
    matches!((parts.next(), parts.next(), parts.next()), (Some(a), Some(b), None) if !a.is_empty() && !b.is_empty() && !s.contains(['/', ' ']))
}

fn ld_json(v: &Value) -> String {
    v.to_string().replace("</", "<\\/")
}

impl Ctx<'_> {
    fn render(&self, tmpl: &str, page: Value, d: Value) -> Result<Vec<u8>> {
        if let Some(url) = page["canonical"].as_str().and_then(|s| s.strip_prefix(self.cfg.url.as_str())) {
            if page["noindex"] != true {
                self.search.borrow_mut().push(json!({
                    "url": url, "title": page["title"], "excerpt": page["description"]
                }));
            }
        }
        let html = self.env.get_template(tmpl)?.render(context! {
            page => JV::from(minijinja::value::Serde(&page)),
            d => JV::from(minijinja::value::Serde(&d)),
            ..self.shared.clone()
        })?;
        Ok(html.into_bytes())
    }

    #[allow(clippy::too_many_arguments)]
    fn page(&self, title: String, description: String, path: &str, og: &str, accent: &str, og_type: &str, ld: Vec<Value>) -> Value {
        json!({
            "title": title, "description": description,
            "canonical": format!("{}{}", self.cfg.url, if path == "/" { "/" } else { path }),
            "og_type": og_type, "og_image": format!("{}{og}", self.cfg.url), "accent": accent, "section": path,
            "json_ld": ld.iter().map(ld_json).collect::<Vec<_>>(),
        })
    }

    fn icon(&self, name: &str) -> String {
        if name == "fediverse" {
            return r#"<span class="icon icon--glyph" aria-hidden="true">⁂</span>"#.into();
        }
        static ICONS: once_cell::sync::OnceCell<Value> = once_cell::sync::OnceCell::new();
        let icons = ICONS.get_or_init(|| {
            serde_json::from_slice(&std::fs::read(self.paths.theme.join("icons/social.json")).unwrap_or_default()).unwrap_or(Value::Null)
        });
        let Some(i) = icons.get(name) else { return String::new() };
        let attrs: String = i["attrs"]
            .as_object()
            .map(|a| a.iter().map(|(k, v)| format!(r#" {k}="{}""#, v.as_str().unwrap_or(""))).collect())
            .unwrap_or_default();
        format!(r#"<svg class="icon"{attrs} aria-hidden="true" focusable="false">{}</svg>"#, i["inner"].as_str().unwrap_or(""))
    }

    fn raw_icon(&self, rel: &str) -> String {
        std::fs::read_to_string(self.paths.theme.join("icons").join(rel)).unwrap_or_default().trim().to_string()
    }

    /// A /media/<collection>/<slug>/<file> path back to the file on disk.
    fn media_path(&self, url: &str) -> Option<std::path::PathBuf> {
        let rest = url.strip_prefix("/media/")?;
        let mut it = rest.splitn(3, '/');
        let (c, slug, file) = (it.next()?, it.next()?, it.next()?);
        let p = if c == slug { self.paths.content.join(c).join(file) } else { self.paths.content.join(c).join(slug).join(file) };
        p.is_file().then_some(p)
    }

    /// The owner as schema.org Person, from the CV and the About portrait.
    fn person(&self) -> (Value, Option<String>) {
        let cfg = self.cfg;
        let cv = self.content.single("cv");
        let f = |k: &str| cv.and_then(|d| d.str(k)).unwrap_or("").to_string();
        let image = self.content.single("about").and_then(|d| d.str("portrait")).map(|p| format!("{}{p}", cfg.url));
        let mut p = Map::new();
        p.insert("@type".into(), "Person".into());
        p.insert("@id".into(), format!("{}/#person", cfg.url).into());
        p.insert("name".into(), f("title").into());
        if let Some(a) = &cfg.alternate_name {
            p.insert("alternateName".into(), a.clone().into());
        }
        p.insert("url".into(), cfg.url.clone().into());
        if let Some(i) = &image {
            p.insert("image".into(), i.clone().into());
        }
        if !f("role_title").is_empty() {
            p.insert("jobTitle".into(), f("role_title").into());
        }
        if !f("employer").is_empty() {
            p.insert("worksFor".into(), json!({"@type": "Organization", "name": f("employer")}));
        }
        if !cfg.geo_placename.is_empty() || !cfg.geo_region.is_empty() {
            p.insert(
                "homeLocation".into(),
                json!({"@type": "Place", "address": {"@type": "PostalAddress", "addressLocality": cfg.geo_placename, "addressCountry": cfg.geo_region}}),
            );
        }
        for (k, field) in [("knowsAbout", "knows_about"), ("knowsLanguage", "languages"), ("sameAs", "same_as")] {
            if let Some(v) = cv.map(|d| strs(d, field)).filter(|v| !v.is_empty()) {
                p.insert(k.into(), v.into());
            }
        }
        (Value::Object(p), image)
    }

    fn updated(&self, d: &Doc) -> chrono::DateTime<Utc> {
        Utc.timestamp_opt(d.modified_at, 0).single().unwrap_or_else(Utc::now)
    }

    /// A black-and-white photo behind the page, graded in CSS. Responsive WebP.
    fn backdrop(&self, name: &str, variant: &str, position: Option<&str>) -> String {
        let dir = self.paths.theme.join("backdrops");
        let src = ["jpg", "jpeg", "png", "webp"].iter().map(|e| dir.join(format!("{name}.{e}"))).find(|p| p.is_file());
        let photo = src
            .and_then(|p| self.images.source(&p))
            .and_then(|src| {
                let (set, largest) = self.images.srcset(&src, &[640, 1024, 1536, 2048, 2880], 62.0)?;
                Some(format!(
                    r#"<picture class="backdrop__picture"><img src="{largest}" srcset="{set}" alt="" sizes="100vw" loading="eager" fetchpriority="high" decoding="async" width="{}" height="{}" class="backdrop__photo"></picture>"#,
                    src.width, src.height
                ))
            })
            .unwrap_or_default();
        let style = position.map(|p| format!(r#" style="--photo-position: {p}""#)).unwrap_or_default();
        format!(
            r#"<div class="backdrop backdrop--{variant}" aria-hidden="true"{style}>{photo}<div class="backdrop__gain"></div><div class="backdrop__tint"></div><div class="backdrop__floor"></div><div class="backdrop__glow"></div><div class="backdrop__scrim"></div><div class="backdrop__grain"></div></div>"#
        )
    }
}

pub fn render_all(ctx: &Ctx, archive: Option<&social::Archive>) -> Result<Out> {
    let mut out = Vec::new();
    // A built-in page type only exists when the site has its content and the theme a template for it.
    let has = |collection: &str, template: &str| ctx.env.get_template(template).is_ok() && !ctx.content.list(collection).is_empty();
    out.push(("/index".into(), home(ctx)?));
    if has("about", "about.html") {
        out.push(("/about".into(), about(ctx)?));
    }
    if has("cv", "cv.html") {
        out.push(("/cv".into(), cv(ctx)?));
    }
    if has("projects", "portfolio.html") {
        out.push(("/portfolio".into(), portfolio(ctx)?));
    }
    if has("clients", "clients.html") {
        out.push(("/portfolio/clients".into(), clients(ctx)?));
    }
    if has("contact", "contact.html") {
        out.push(("/contact".into(), contact(ctx)?));
    }
    if has("social", "social.html") {
        out.push(("/social".into(), social_page(ctx, archive)?));
        out.extend(crate::social_feeds::render(ctx.cfg, archive));
    }
    if ctx.env.get_template("page.html").is_ok() {
        for d in ctx.content.list("pages").iter().filter(|d| d.str("status") == Some("published")) {
            let route = format!("/{}", d.slug);
            if reserved(&d.slug) || out.iter().any(|(r, _)| *r == route) {
                eprintln!("page {route}: that address is already in use, so the page is left out");
                continue;
            }
            out.push((route, simple_page(ctx, d)?));
        }
    }
    let made: Vec<String> = out.iter().map(|(route, _)| route.clone()).collect();
    out.push(("/llms.txt".into(), llms(ctx, &made)));
    let page = json!({"title": format!("404 // {}", ctx.cfg.short_name), "description": "That page doesn't exist.", "canonical": format!("{}/404", ctx.cfg.url),
        "og_type": "website", "og_image": format!("{}/img/og/index.png", ctx.cfg.url), "accent": "red", "noindex": true, "json_ld": []});
    out.push(("/404".into(), ctx.render("404.html", page, json!({}))?));
    Ok(out)
}

fn home(ctx: &Ctx) -> Result<Vec<u8>> {
    let cfg = ctx.cfg;
    let home = ctx.content.single("home");
    let f = |k: &str| home.and_then(|d| d.str(k)).unwrap_or("").to_string();
    let site_desc = ctx.content.single("site").and_then(|d| d.str("description")).unwrap_or("");
    let description = Some(f("description")).filter(|s| !s.is_empty()).unwrap_or_else(|| site_desc.to_string());
    let buttons: Vec<Value> = home
        .map(|d| arr(d, "links"))
        .unwrap_or(&[])
        .iter()
        .map(|l| {
            let url = s(l, "url");
            let icon = s(l, "icon");
            let email = is_email(&url);
            let external = url.starts_with("http://") || url.starts_with("https://");
            json!({
                "label": s(l, "label"),
                "href": if email { "/contact".to_string() } else { url.clone() },
                "target": if external { Some("_blank") } else { None },
                "rel": if external { Some(if icon == "github" || icon == "fediverse" { "me noopener" } else { "noopener" }) } else { None },
                "m": if email { Some(scramble(url.trim_start_matches("mailto:"))) } else { None },
                "icon": ctx.icon(&icon),
            })
        })
        .collect();
    let (person, image) = ctx.person();
    let mut person_ld = Map::new();
    person_ld.insert("@context".into(), "https://schema.org".into());
    person_ld.extend(person.as_object().cloned().unwrap_or_default());
    let ld = vec![
        json!({"@context": "https://schema.org", "@type": "WebSite", "@id": format!("{}/#website", cfg.url), "name": cfg.name, "url": cfg.url,
               "description": description, "inLanguage": cfg.locale, "author": {"@id": format!("{}/#person", cfg.url)}, "publisher": {"@id": format!("{}/#person", cfg.url)}}),
        Value::Object(person_ld),
    ];
    let title = Some(f("tab_title")).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("{} // welcome", cfg.name));
    let own = ctx.paths.static_dirs.iter().any(|d| d.join("og/index.png").is_file());
    let og = if own { "/img/og/index.png" } else { "/og/index.png" };
    let mut page = ctx.page(title, description, "/", og, "yellow", "website", ld);
    page["section"] = "/".into();
    let tagline = home.map(|d| strs(d, "tagline")).unwrap_or_default();
    let d = json!({
        "title": Some(f("title")).filter(|s| !s.is_empty()).unwrap_or_else(|| cfg.name.clone()),
        "tagline": tagline, "buttons": buttons,
        "person_name": person["name"], "person_image": image,
        "mark": home.and_then(|d| d.str("mark")),
        "backdrop": ctx.backdrop("home", "home", None),
        "body": home.filter(|d| !d.blocks.is_empty()).map(|d| crate::html::render_blocks(&d.blocks, &[])),
        "latest": ctx.posts.iter().take(5).map(|p| json!({
            "title": p.title, "url": p.url, "pub_iso": p.pub_iso, "pub_human": p.pub_human, "description": p.description,
        })).collect::<Vec<_>>(),
    });
    ctx.render("home.html", page, d)
}

fn about(ctx: &Ctx) -> Result<Vec<u8>> {
    let cfg = ctx.cfg;
    let a = ctx.content.single("about").unwrap();
    let (person, _) = ctx.person();
    let job = ctx.content.single("cv").and_then(|d| d.str("role_title")).unwrap_or("").to_string();
    let portrait = a.str("portrait").and_then(|src| {
        let (w, h) = image::image_dimensions(ctx.media_path(src)?).ok()?;
        Some(json!({"src": src, "width": w, "height": h}))
    });
    let portrait = portrait.unwrap_or_else(|| json!({"src": "/img/portrait.webp", "width": 565, "height": 754}));
    let sort_key = |d: &Doc| d.fields.get("sort_key").and_then(Value::as_f64).unwrap_or(0.0);
    let mut eras: Vec<&Doc> = ctx.content.list("about_eras").iter().collect();
    eras.sort_by(|x, y| sort_key(x).total_cmp(&sort_key(y)));
    let eras: Vec<Value> = eras
        .iter()
        .map(|e| {
            json!({"title": e.str("title"), "when": e.str("when"), "where": e.str("where"), "lead": e.str("lead"),
                   "now": e.fields.get("now").and_then(Value::as_bool).unwrap_or(false),
                   "html": crate::html::render_blocks(&e.blocks, &[]).replace('\'', "&#39;")})
        })
        .collect();
    let mut stack: Vec<&Doc> = ctx.content.list("stack").iter().collect();
    stack.sort_by(|x, y| sort_key(x).total_cmp(&sort_key(y)));
    let stack: Vec<Value> = stack.iter().map(|g| json!({"title": g.str("title"), "hue": g.str("hue"), "items": strs(g, "items")})).collect();
    const CLOUD: [(&str, &str, f32, f32, u32, i32); 9] = [
        ("bass", "purple", 32.6, 24.6, 44, -6),
        ("trek", "green", 72.6, 17.7, 30, 7),
        ("camera", "blue", 63.0, 47.2, 29, -9),
        ("gym", "red", 16.0, 56.5, 25, -14),
        ("book", "yellow", 41.8, 69.1, 29, 6),
        ("film", "red", 66.0, 86.2, 27, 8),
        ("mic", "aqua", 84.8, 65.9, 25, 10),
        ("cook", "yellow", 16.2, 84.2, 27, 6),
        ("branch", "green", 40.6, 98.3, 26, -4),
    ];
    let cloud: Vec<Value> = CLOUD
        .iter()
        .map(|(i, hue, x, y, size, rot)| json!({"hue": hue, "x": x, "y": y, "size": size, "rot": rot, "svg": ctx.raw_icon(&format!("{i}.svg"))}))
        .collect();
    let mut ld = json!({"@context": "https://schema.org", "@type": "ProfilePage", "url": format!("{}/about", cfg.url)});
    if let Some(cv) = ctx.content.single("cv") {
        ld["dateModified"] = crate::site::iso(&ctx.updated(cv)).into();
    }
    ld["mainEntity"] = person.clone();
    let description = a.str("description").map(String::from).unwrap_or_else(|| format!("{}, {job}.", person["name"].as_str().unwrap_or("")));
    let title = a.str("tab_title").map(String::from).unwrap_or_else(|| format!("about // {}", cfg.short_name));
    let page = ctx.page(title, description, "/about", "/img/og/about.png", "purple", "profile", vec![ld]);
    let d = json!({
        "title": a.str("title"), "job_title": job, "facts": strs(a, "facts"), "availability": a.str("availability"),
        "portrait": portrait, "portrait_alt": a.str("portrait_alt").unwrap_or(""),
        "stats": arr(a, "stats"), "eras": eras, "stack": stack, "cloud": cloud,
        "life": crate::html::render_blocks(&a.blocks, &[]), "next": arr(a, "next"),
    });
    ctx.render("about.html", page, d)
}

fn cv(ctx: &Ctx) -> Result<Vec<u8>> {
    let cfg = ctx.cfg;
    let cv = ctx.content.single("cv").unwrap();
    let f = |k: &str| cv.str(k).unwrap_or("").to_string();
    let num = |d: &Doc, k: &str| d.fields.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    let role = |d: &Doc| {
        json!({"title": d.str("title"), "org": d.str("org"), "dates": d.str("dates").unwrap_or(""), "bullets": strs(d, "bullets"), "kind": d.str("kind")})
    };
    let mut roles: Vec<&Doc> = ctx.content.list("cv_roles").iter().collect();
    roles.sort_by(|a, b| num(b, "sort_key").total_cmp(&num(a, "sort_key")));
    let pick = |kinds: &[&str]| -> Vec<Value> { roles.iter().filter(|r| kinds.contains(&r.str("kind").unwrap_or(""))).map(|r| role(r)).collect() };
    let mut skills: Vec<&Doc> = ctx.content.list("cv_skills").iter().collect();
    skills.sort_by(|a, b| num(a, "sort_key").total_cmp(&num(b, "sort_key")));
    let mut refs: Vec<&Doc> = ctx.content.list("cv_references").iter().collect();
    refs.sort_by(|a, b| num(a, "sort_key").total_cmp(&num(b, "sort_key")));
    static LANG: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| regex::Regex::new(r"^(.*?)\s*\(([^)]+)\)$").unwrap());
    let languages: Vec<Value> = strs(cv, "languages")
        .iter()
        .map(|l| match LANG.captures(l) {
            Some(c) => json!({"name": &c[1], "level": &c[2]}),
            None => json!({"name": l, "level": null}),
        })
        .collect();
    let updated = ctx.updated(cv);
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    use chrono::Datelike;
    let strip = |u: &str| u.trim_start_matches("https://").trim_start_matches("http://").to_string();
    let (person, _) = ctx.person();
    let ld = json!({"@context": "https://schema.org", "@type": "ProfilePage", "url": format!("{}/cv", cfg.url),
                    "dateModified": crate::site::iso(&updated), "mainEntity": person});
    let description = format!("CV: {}, {}, based in {}. Currently at {}.", f("title"), f("role_title"), f("location"), f("employer"));
    let page = ctx.page(format!("cv // {}", cfg.short_name), description, "/cv", "/img/og/cv.png", "green", "profile", vec![ld]);
    let d = json!({
        "title": f("title"), "role_title": f("role_title"), "location": f("location"),
        "email_m": Some(f("email")).filter(|e| !e.is_empty()).map(|e| scramble(&e)),
        "linkedin": f("linkedin"), "linkedin_text": strip(&f("linkedin")), "github": f("github"), "github_text": strip(&f("github")),
        "host": cfg.url.split("://").nth(1).unwrap_or(""),
        "updated": format!("{} {}", M[updated.month0() as usize], updated.year()),
        "summary": crate::html::render_blocks(&cv.blocks, &[]),
        "jobs": pick(&["job"]), "additional": pick(&["additional"]), "education": pick(&["education", "certificate"]),
        "skills": skills.iter().map(|d| json!({"title": d.str("title"), "items": strs(d, "skills")})).collect::<Vec<_>>(),
        "references": refs.iter().map(|d| json!({"name": d.str("title"), "org": d.str("org"), "role": d.str("role"), "url": d.str("url")})).collect::<Vec<_>>(),
        "languages": languages,
    });
    ctx.render("cv.html", page, d)
}

fn portfolio(ctx: &Ctx) -> Result<Vec<u8>> {
    let cfg = ctx.cfg;
    let site = ctx.content.single("site");
    let num = |d: &Doc| d.fields.get("sort_key").and_then(Value::as_f64).unwrap_or(0.0);
    let mut docs: Vec<&Doc> = ctx.content.list("projects").iter().filter(|d| d.str("status") == Some("published")).collect();
    docs.sort_by(|a, b| num(a).total_cmp(&num(b)));
    let link_kind = |url: &str, label: &str| -> &'static str {
        if url.contains("chromewebstore.google.com") {
            "chrome"
        } else if url.contains("addons.mozilla.org") {
            "firefox"
        } else if url.contains("packagist.org") {
            "packagist"
        } else if label.trim() == "TUI" {
            "tui"
        } else if url.contains("github.com") && !url.contains("github.io") {
            "github"
        } else {
            "live"
        }
    };
    let desc = |k: &str| match k {
        "github" => "on GitHub",
        "live" => "live site",
        "chrome" => "on the Chrome Web Store",
        "firefox" => "on Firefox Add-ons",
        "packagist" => "on Packagist",
        _ => "terminal version",
    };
    let projects: Vec<Value> = docs
        .iter()
        .map(|d| {
            let title = d.str("title").unwrap_or("").to_string();
            let labels = strs(d, "link_labels");
            let urls = strs(d, "link_urls");
            let links: Vec<Value> = labels
                .iter()
                .zip(urls.iter())
                .filter_map(|(l, u)| {
                    let label = l.trim_end_matches(['→', ' ']).trim().to_string();
                    if u.is_empty() || label.is_empty() {
                        return None;
                    }
                    let kind = link_kind(u, &label);
                    let a11y = format!("{title} {}", desc(kind));
                    Some(json!({"kind": kind, "url": u, "external": !u.starts_with('/'), "a11y": a11y, "icon": ctx.raw_icon(&format!("portfolio/{kind}.svg"))}))
                })
                .collect();
            let kind = d.str("kind").unwrap_or("compact-card");
            let category = d.str("category").unwrap_or("");
            let kind_label = match kind {
                "featured-card" => if category.is_empty() { "featured".into() } else { format!("featured · {category}") },
                "meta-card" => if category.is_empty() { "meta".into() } else { format!("meta · {category}") },
                _ => category.to_string(),
            };
            json!({"kind": kind, "title": title, "summary": d.str("summary").map(String::from).unwrap_or_else(|| crate::blocks::to_text(&d.blocks, Some(200))),
                   "tags": strs(d, "tags"), "links": links, "hue": d.str("hue").unwrap_or("blue"), "image_alt": d.str("image_alt").unwrap_or(&title),
                   "plate": d.str("image_path").unwrap_or(""), "kind_label": kind_label})
        })
        .collect();
    let by = |k: &str| projects.iter().filter(|p| p["kind"] == k).cloned().collect::<Vec<_>>();
    let who = cfg.alternate_name.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| cfg.author.clone());
    let ld = json!({"@context": "https://schema.org", "@type": "CollectionPage", "name": format!("Portfolio, {who}"),
        "mainEntity": {"@type": "ItemList", "itemListElement": projects.iter().enumerate().map(|(i, p)| json!({
            "@type": "SoftwareApplication", "position": i + 1, "name": p["title"], "description": p["summary"], "url": p["links"].get(0).map(|l| l["url"].clone())
        })).collect::<Vec<_>>()}});
    let description = site.and_then(|d| d.str("portfolio_description")).map(String::from).unwrap_or_else(|| format!("Things {} has built.", cfg.author));
    let page = ctx.page(format!("portfolio // {}", cfg.short_name), description, "/portfolio", "/img/og/portfolio.png", "blue", "website", vec![ld]);
    let d = json!({
        "tagline": site.and_then(|d| d.str("portfolio_tagline")), "intro": site.map(|d| strs(d, "portfolio_intro")).unwrap_or_default(),
        "featured": by("featured-card"), "primary": by("primary-card"), "compact": by("compact-card"), "meta": by("meta-card"),
        "clients": ctx.content.single("clients").map(|c| client_sites(c).1).filter(|n| *n > 0),
    });
    ctx.render("portfolio.html", page, d)
}

fn contact(ctx: &Ctx) -> Result<Vec<u8>> {
    let cfg = ctx.cfg;
    let c = ctx.content.single("contact").unwrap();
    static CAL: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"^https?://(?:www\.|app\.)?cal\.com/([A-Za-z0-9._-]+(?:/[A-Za-z0-9._-]+)?)/?(?:[?#].*)?$").unwrap()
    });
    let channels: Vec<Value> = arr(c, "channels")
        .iter()
        .map(|ch| {
            let url = s(ch, "url");
            let address = url.trim_start_matches("mailto:");
            json!({"label": s(ch, "label"), "href": url, "external": url.starts_with("http://") || url.starts_with("https://"),
                   "m": if is_email(address) { Some(scramble(address)) } else { None }, "icon": ctx.icon(&s(ch, "icon"))})
        })
        .collect();
    let cards: Vec<Value> = arr(c, "cards")
        .iter()
        .map(|card| {
            let url = s(card, "url");
            let booking = if s(card, "action") == "link" { None } else { CAL.captures(&url).map(|m| m[1].to_string()) };
            let mut v = card.clone();
            v["booking"] = booking.into();
            v["external"] = (url.starts_with("http://") || url.starts_with("https://")).into();
            v
        })
        .collect();
    let ld = json!({"@context": "https://schema.org", "@type": "ContactPage", "url": format!("{}/contact", cfg.url), "about": {"@id": format!("{}/#person", cfg.url)}});
    let title = c.str("tab_title").map(String::from).unwrap_or_else(|| format!("contact // {}", cfg.short_name));
    let page = ctx.page(title, c.str("description").unwrap_or("Ways to get in touch.").into(), "/contact", "/img/og/contact.png", "red", "website", vec![ld]);
    let d = json!({"title": c.str("title"), "tagline": c.str("tagline"), "intro": c.str("intro"), "channels": channels, "cards": cards});
    ctx.render("contact.html", page, d)
}

pub fn archive_path(paths: &Paths) -> std::path::PathBuf {
    std::env::var_os("LAGOM_SOCIAL_ARCHIVE").map(Into::into).unwrap_or_else(|| paths.cache.parent().unwrap_or(Path::new("var")).join("social.json"))
}

fn social_page(ctx: &Ctx, archive: Option<&social::Archive>) -> Result<Vec<u8>> {
    let cfg = ctx.cfg;
    let doc = ctx.content.single("social");
    let set = social::Settings::from_fields(doc.map(|d| &d.fields));
    let intro = doc.filter(|d| !d.blocks.is_empty()).map(|d| crate::html::render_blocks(&d.blocks, &[])).unwrap_or_default();
    let intro = if set.profile_url.is_empty() { intro } else {
        intro.replace(&format!(r#"href="{}/feed.atom""#, set.profile_url.trim_end_matches('/')), r#"href="/social/atom.xml""#)
    };
    const LANGS: [(&str, &str, &str); 6] = [
        ("sv", "🇸🇪", "Svenska"),
        ("en", "🇬🇧", "English"),
        ("pt", "🇵🇹", "Português"),
        ("de", "🇩🇪", "Deutsch"),
        ("fr", "🇫🇷", "Français"),
        ("es", "🇪🇸", "Español"),
    ];
    let languages: Vec<Value> = LANGS
        .iter()
        .filter(|(c, _, _)| intro.contains(&format!("data-lang=\"{c}\"")))
        .map(|(c, f, n)| json!({"code": c, "flag": f, "name": n}))
        .collect();

    let page1 = archive.as_ref().map(|a| a.page(1, set.per_page));
    let posts: Vec<Value> = page1.as_ref().and_then(|p| p["data"].as_array().cloned()).unwrap_or_default();
    let html: String = posts.iter().enumerate().map(|(i, p)| set.render_post(p, i == 0)).collect();
    let avatar = posts.iter().find(|p| p["account"]["acct"] == set.acct.as_str()).map(|p| set.sized(p["account"]["avatar"].as_str().unwrap_or(""), 160));
    let host = set.host_name();
    let description = doc
        .and_then(|d| d.str("description"))
        .map(String::from)
        .unwrap_or_else(|| format!("Posts from the fediverse{}.", if host.is_empty() { String::new() } else { format!(", by way of {host}") }));
    let mut page = ctx.page(format!("social // {}", cfg.name), description, "/social", "/img/og/social.png", "aqua", "website", vec![]);
    page["section"] = "/social".into();
    let d = json!({
        "host_url": set.host, "host": host, "acct": set.acct, "profile_url": set.profile_url, "media_host": set.media_host,
        "avatar": avatar, "lede": doc.and_then(|d| d.str("lede")), "intro": intro, "languages": languages,
        "has_feed": page1.is_some(), "posts_html": html, "shown": posts.len(),
        "total": page1.as_ref().map(|p| p["total"].clone()), "next": page1.as_ref().map(|p| p["next"].clone()),
        "backdrop": ctx.backdrop("social", "page", Some("50% 35%")),
    });
    ctx.render("social.html", page, d)
}

/// The client list grouped by sector, in the order each sector first appears, and the count.
fn client_sites(d: &Doc) -> (Vec<Value>, usize) {
    let mut sectors: Vec<(String, Vec<Value>)> = Vec::new();
    let mut count = 0;
    for row in arr(d, "sites") {
        let (name, domain) = (s(row, "name"), s(row, "domain"));
        if domain.is_empty() {
            continue;
        }
        let path = Some(s(row, "path")).filter(|p| !p.is_empty()).unwrap_or_else(|| "/".into());
        let site = json!({"name": if name.is_empty() { domain.clone() } else { name }, "domain": domain, "url": format!("https://{domain}{path}")});
        let sector = s(row, "sector");
        match sectors.iter_mut().find(|(n, _)| *n == sector) {
            Some((_, sites)) => sites.push(site),
            None => sectors.push((sector, vec![site])),
        }
        count += 1;
    }
    (sectors.into_iter().map(|(name, sites)| json!({"name": name, "sites": sites})).collect(), count)
}

/// /portfolio/clients: the client websites, by sector, and the ones that are gone.
fn clients(ctx: &Ctx) -> Result<Vec<u8>> {
    let cfg = ctx.cfg;
    let d = ctx.content.single("clients").unwrap();
    let f = |k: &str| d.str(k).unwrap_or("").to_string();
    let (sectors, count) = client_sites(d);
    let person = format!("{}/#person", cfg.url);
    let (who, _) = ctx.person();
    let names: Vec<String> = sectors.iter().filter_map(|s| s["name"].as_str().map(str::to_lowercase)).collect();
    let description = Some(f("description")).filter(|s| !s.is_empty()).unwrap_or_else(|| {
        format!("{count} client websites {} has worked on, grouped by sector: {}.", who["name"].as_str().unwrap_or(&cfg.author), names.join(", "))
    });
    let items: Vec<Value> = sectors
        .iter()
        .flat_map(|s| s["sites"].as_array().cloned().unwrap_or_default())
        .enumerate()
        .map(|(i, c)| json!({"@type": "ListItem", "position": i + 1, "item": {"@type": "WebSite", "name": c["name"], "url": c["url"], "contributor": {"@id": person}}}))
        .collect();
    let ld = json!({"@context": "https://schema.org", "@type": "CollectionPage", "name": format!("Client websites {} has worked on", who["name"].as_str().unwrap_or(&cfg.author)),
        "url": format!("{}/portfolio/clients", cfg.url), "isPartOf": format!("{}/portfolio", cfg.url), "author": {"@id": person}, "about": {"@id": person},
        "mainEntity": {"@type": "ItemList", "numberOfItems": count, "itemListElement": items}});
    let title = Some(f("tab_title")).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("client work // {}", cfg.short_name));
    let mut page = ctx.page(title, description, "/portfolio/clients", "/img/og/portfolio.png", "blue", "website", vec![ld]);
    page["section"] = "/portfolio".into();
    let former: Vec<Value> = arr(d, "former").iter().filter(|r| !s(r, "domain").is_empty()).map(|r| json!({"domain": s(r, "domain"), "status": s(r, "status")})).collect();
    let data = json!({"title": f("title"), "intro": f("intro"), "count": count, "sectors": sectors, "former": former,
        "gone_title": Some(f("gone_title")).filter(|s| !s.is_empty()).unwrap_or_else(|| "Not found, not forgotten".into()), "gone_intro": f("gone_intro")});
    ctx.render("clients.html", page, data)
}

/// /llms.txt (https://llmstxt.org): a plain Markdown brief for answer engines, from the same
/// documents as the pages, so it never drifts from them.
/// Addresses a page from the Pages collection may not take.
pub fn reserved(slug: &str) -> bool {
    ["admin", "blog", "social", "assets", "img", "og", "media", "index", "404", "rss", "atom", "sitemap", "llms", "search-pages"].contains(&slug)
}

/// A page from the Pages collection, at /<slug>.
fn simple_page(ctx: &Ctx, d: &Doc) -> Result<Vec<u8>> {
    let path = format!("/{}", d.slug);
    let title = d.str("title").unwrap_or(&d.slug).to_string();
    let description = d.str("seo_description").or(d.str("summary")).map(String::from).unwrap_or_else(|| crate::blocks::to_text(&d.blocks, Some(160)));
    let tab = d.str("seo_title").map(String::from).unwrap_or_else(|| format!("{title} // {}", ctx.cfg.short_name));
    let ld = vec![json!({"@context": "https://schema.org", "@type": "WebPage", "name": title, "url": format!("{}{path}", ctx.cfg.url), "inLanguage": ctx.cfg.locale})];
    let mut page = ctx.page(tab, description, &path, &format!("/og/pages/{}.png", d.slug), "blue", "website", ld);
    page["doc"] = format!("pages/{}", d.slug).into();
    let headings = crate::html::extract_headings(&d.blocks);
    let body = crate::html::render_blocks(&d.blocks, &headings);
    ctx.render("page.html", page, json!({"title": title, "body": body}))
}

fn llms(ctx: &Ctx, made: &[String]) -> Vec<u8> {
    let made = |route: &str| made.iter().any(|m| m == route);
    let cfg = ctx.cfg;
    let abs = |p: &str| format!("{}{p}", cfg.url);
    let one_line = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
    let cv = ctx.content.single("cv");
    let home = ctx.content.single("home");
    let cvf = |k: &str| cv.and_then(|d| d.str(k)).unwrap_or("").to_string();
    let (person, _) = ctx.person();
    let name = person["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(&cfg.author).to_string();
    let role = [cvf("role_title"), Some(cvf("employer")).filter(|e| !e.is_empty()).map(|e| format!("at {e}")).unwrap_or_default()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let lead = [role, cvf("location")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
    let home_desc = home.and_then(|d| d.str("description")).unwrap_or("").to_string();
    let quote = [lead, home_desc].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(". ");

    let mut out = vec![format!("# {name}{}", cfg.alternate_name.as_ref().filter(|a| !a.is_empty()).map(|a| format!(" ({a})")).unwrap_or_default()), String::new(), format!("> {quote}"), String::new()];
    if let Some(cv) = cv {
        static TAGS: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| regex::Regex::new(r"<[^>]+>").unwrap());
        static GAPS: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| regex::Regex::new(r"\n{2,}").unwrap());
        let html = crate::html::render_blocks(&cv.blocks, &[]).replace("</p>", "</p>\n").replace("</li>", "</li>\n");
        let text = TAGS.replace_all(&html, "").replace("&amp;", "&").replace("&#39;", "'").replace("&apos;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">");
        out.push(GAPS.replace_all(&text, "\n").trim().to_string());
        out.push(String::new());
    }
    let clients = ctx.content.single("clients").map(client_sites).filter(|(_, n)| *n > 0);
    out.push("## Pages".into());
    out.push(String::new());
    if made("/about") {
        out.push(format!("- [About]({}): background, career story, stack, life outside work", abs("/about")));
    }
    if made("/cv") {
        out.push(format!("- [CV]({}): roles, dates, skills, languages", abs("/cv")));
    }
    if made("/portfolio") {
        out.push(format!("- [Portfolio]({}): production work and open-source tools", abs("/portfolio")));
    }
    if clients.is_some() && made("/portfolio/clients") {
        out.push(format!("- [Client work]({}): client websites, grouped by sector", abs("/portfolio/clients")));
    }
    out.push(format!("- [Blog]({}): long-form writing ([RSS]({}))", abs("/blog"), abs("/rss.xml")));
    if made("/contact") {
        out.push(format!("- [Contact]({}): ways to get in touch", abs("/contact")));
    }
    out.push(String::new());

    let num = |d: &Doc| d.fields.get("sort_key").and_then(Value::as_f64).unwrap_or(0.0);
    let mut roles: Vec<&Doc> = ctx.content.list("cv_roles").iter().filter(|r| r.str("kind") == Some("job")).collect();
    roles.sort_by(|a, b| num(b).total_cmp(&num(a)));
    if !roles.is_empty() {
        out.push("## Experience".into());
        out.push(String::new());
        for r in roles {
            let (org, loc) = (r.str("org").unwrap_or(""), r.str("location").unwrap_or(""));
            let place = if !loc.is_empty() && !org.contains(loc) { format!(" ({loc})") } else { String::new() };
            out.push(format!("- {}: {}, {org}{place}", r.str("dates").unwrap_or(""), r.str("title").unwrap_or("")));
        }
        out.push(String::new());
    }

    let mut projects: Vec<&Doc> = ctx.content.list("projects").iter().filter(|d| d.str("status") == Some("published")).collect();
    projects.sort_by(|a, b| num(a).total_cmp(&num(b)));
    if !projects.is_empty() {
        out.push("## Projects".into());
        out.push(String::new());
    }
    let any_projects = !projects.is_empty();
    for p in projects {
        let title = p.str("title").unwrap_or("");
        let links: Vec<(String, String)> = strs(p, "link_labels").into_iter().zip(strs(p, "link_urls")).filter(|(_, u)| u.starts_with("http")).collect();
        let live = links.iter().find(|(l, u)| {
            let l = l.trim_end_matches(['→', ' ']).trim();
            !(u.contains("chromewebstore.google.com") || u.contains("addons.mozilla.org") || u.contains("packagist.org") || l == "TUI" || (u.contains("github.com") && !u.contains("github.io")))
        });
        let url = live.or(links.first()).map(|(_, u)| u.clone());
        let summary = p.str("summary").map(String::from).unwrap_or_else(|| crate::blocks::to_text(&p.blocks, Some(200)));
        out.push(match url {
            Some(u) => format!("- [{title}]({u}): {}", one_line(&summary)),
            None => format!("- {title}: {}", one_line(&summary)),
        });
    }
    if any_projects {
        out.push(String::new());
    }

    if let Some((sectors, count)) = &clients {
        out.push("## Client websites".into());
        out.push(String::new());
        out.push(format!("{count} websites {name} has built, rebuilt or maintained for clients and employers ({}):", abs("/portfolio/clients")));
        out.push(String::new());
        for s in sectors {
            let sites: Vec<String> = s["sites"].as_array().into_iter().flatten().map(|c| format!("{} ({})", c["name"].as_str().unwrap_or(""), c["domain"].as_str().unwrap_or(""))).collect();
            out.push(format!("- {}: {}", s["name"].as_str().unwrap_or(""), sites.join(", ")));
        }
        out.push(String::new());
    }

    out.push("## Posts".into());
    out.push(String::new());
    for p in ctx.posts {
        out.push(format!("- [{}]({}) ({}): {}", p.title, abs(&p.url), &p.pub_iso[..10], one_line(&p.description)));
    }
    out.push(String::new());

    let social = ctx.content.single("social").and_then(|d| d.str("profile_url")).unwrap_or("").to_string();
    let elsewhere: Vec<String> = home
        .map(|d| arr(d, "links"))
        .unwrap_or(&[])
        .iter()
        .map(|l| (s(l, "label"), if s(l, "icon") == "fediverse" && !social.is_empty() { social.clone() } else { s(l, "url") }))
        .filter(|(_, u)| u.starts_with("http://") || u.starts_with("https://"))
        .map(|(l, u)| format!("- {l}: {u}"))
        .collect();
    if !elsewhere.is_empty() {
        out.push("## Elsewhere".into());
        out.push(String::new());
        out.extend(elsewhere);
        out.push(String::new());
    }
    out.join("\n").into_bytes()
}
