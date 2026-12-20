# LagomCMS

A small CMS for personal sites and blogs. One Rust binary builds the site from Markdown
into memory, serves it pre-compressed, and includes the admin you write it in. No
database: content is Markdown files with front matter, accounts are a small JSON file,
everything else is rebuilt from those.

**Status: beta.** It works and is in daily use; things will still move before 3.1.

LagomCMS 2 (PHP, SQLite and an Astro site) is in this repository's history up to the commit
before LagomCMS 3. It is no longer developed.

## Install with Docker

```sh
git clone https://github.com/dotMavriQ/LagomCMS && cd LagomCMS
docker build -f deploy/Dockerfile -t lagomcms .
cp deploy/.env.example deploy/.env           # set SITE_URL
docker compose -f deploy/compose.yml --env-file deploy/.env up -d
```

The site answers on `127.0.0.1:4702`; put your reverse proxy in front of it. With Traefik,
add `-f deploy/compose.traefik.yml` and set `SITE_DOMAIN` (it also redirects `www.`).

Open `/admin` and create the first account. A new site starts with a start page, an About
page and a first post, all yours to change. Everything the site keeps lives in the `data`
volume: back that up.

## Running it locally

```sh
cargo build --release
LAGOM_DEV=1 ./target/release/lagom serve 4710     # site on :4710, admin on :4710/admin
```

Content lives in `var/content`. `LAGOM_DEV=1` serves the admin's scripts and styles from
disk, so a rebuilt bundle shows on reload. In production, `LAGOM_ROOT` points at the data
folder (`/data` in the container): content, uploads, accounts and caches all live under it.

| Variable | |
|---|---|
| `LAGOM_URL` | the site's address, used in links, feeds and share images (default `http://localhost:4710`) |
| `LAGOM_ROOT` | the data folder; without it the program runs in development mode |
| `LAGOM_SITE` | development: a folder with the site's own `themes/` and `collections/` |
| `LAGOM_THEME` | a theme folder that overrides the one chosen in Settings |
| `LAGOM_GEMINI` | a `gemini://` address, if the site also has a Gemini capsule |

Accounts from the command line:

```sh
printf '%s\n' 'a long password' | ./target/release/lagom add-user you@example.com admin
./target/release/lagom import-accounts path/to/accounts.sqlite   # from LagomCMS 2
```

## Looks

**Settings → Appearance** picks the theme, its colour scheme and light or dark. The
built-in theme has two schemes: **Lagom** (paper white and ink, sans-serif) and
**Gruvbox** (warm cream and charcoal, serif). Light or dark can follow each visitor's
device, with a switch in the header, or be fixed for everyone. Under **Branding** you can
upload a header logo and a favicon; without one, the icon is the first letter of the site's
short name.

## Your own theme and content types

A site can bring its own themes and collections without touching the program: put them in
`themes/` and `collections/` in the data folder (or in `LAGOM_SITE` locally).

- A **theme** is a folder with `templates/` (minijinja: `base.html`, `home.html`,
  `blog.html`, `post.html`, `page.html`, `404.html`), `assets/css`, `assets/js`, `strings/`
  and optionally `public/` (copied to the site root) and `og/` (fonts and colours for share
  images). `theme.json` names it, lists its stylesheets in order and its colour schemes.
  Copy `themes/default` to start.
- A **collection** is a JSON file describing a content type: its fields, who may read and
  change it, and where it shows in the admin. One with the same name as a built-in
  collection replaces it.

A built-in page type (About, CV, Portfolio, Client work, Contact, Social) is only built when
the site has that collection with content and its theme has a template for it.

## Writing

Every save writes the file, rebuilds the site in memory and swaps it in (unchanged pages
keep their compressed copies), so the page is live when the save returns.

On the site, while signed in, a circle sits bottom left: edit this page (or press **E**),
new post (**N**), dashboard, hide it (**Alt+.** toggles it on any page; it can also be
turned back on under Account). Visitors never load it: the page fetches the script only
when the `lagom_hint` cookie set at sign-in is present, and a stale hint is cleared.

In the editor:

| | |
|---|---|
| `/` at the start of a line, the **+** beside an empty line, or **Ctrl+Enter** | insert a block: headings, lists, checklist, image upload, gallery, figure, video or embed, code block (then pick the language), table, divider, footnote, callouts, keyboard keys, link, today's date. Synonyms work: `/video`, `/kbd`, `/todo`, `/hr` |
| select text | toolbar: bold, italic, strike, code, keys, link, heading, quote |
| paste a URL over selected words | they become a link |
| paste a YouTube or Vimeo URL on an empty line | a video player |
| paste or drop images | uploaded and inserted as a figure, several as a gallery |
| **Ctrl+K** | with a selection: link it. Without: the command palette |
| **Ctrl+O** | open any document; type `>` for commands |
| **Ctrl+.** | preview: the page rendered by the site's own templates from the unsaved text |
| **Ctrl+Shift+F** | focus mode (Esc leaves) |
| **Ctrl+Shift+L** | outline of the headings |
| **Ctrl+S** | save |
| **?** or **Ctrl+/** | all shortcuts |

Unsaved changes are kept in the browser as you type; after a closed tab or a crash the
page offers them back.

Shortcuts avoid Firefox's own (Ctrl+Shift+P, O, K, X) and Ctrl+Alt combinations, which
are AltGr on many European layouts.

## The editor's scripts

`admin/src` is bundled with esbuild into `admin/public/build`, which is committed, so
running the binary needs no Node:

```sh
cd admin && npm install && npm run build
```

## Other commands

- `lagom build [DIR]` writes the site to a folder.
- `lagom yaml-roundtrip CONTENT [-v]` reads every document's front matter and writes it
  back, to check the writer against existing files.
- `lagom dump-blocks` / `render-posts`: parity checks against LagomCMS 2.

## Languages

* **Settings → Website → Language** sets the site language for the default theme and posts with no explicit language. Choose English, Swedish or European Portuguese. A previously configured custom locale remains available until you change it. Changing this setting does not translate saved text. Before switching, set the language of any original posts that should keep their old language.
* **Account → Editor language** sets the signed-in editor's language independently for each account. It defaults to English. The sign-in screen, some specialist tools and untranslated messages use English.
* **Settings → Publishing → Blog post translations** enables optional translations. The 14-language catalog includes the site language, which is excluded from active targets. Switching the site language back restores previous selections. Translation files stay on disk. Readers see a translation only after you publish it.

The site renders one default version and the published translations that actually exist. Theme strings live in each theme's `strings` folder. Missing post labels fall back to English. The admin uses `src/editor-sv.json` and `src/editor-pt.json`, with English source labels as keys. The `_js` section holds dynamic controls. Rebuild the binary after changing editor catalogs and rebuild the admin bundle after changing its JavaScript.

## Releasing

1. Set `version` in `Cargo.toml` to the new version and commit.
2. Run `deploy/release.sh`. It stops if anything is uncommitted or the version is already tagged, runs the tests, tags `v<version>` and builds the image `lagomcms:v<version>` (with Podman; set `ENGINE=docker` for Docker, `IMAGE` for another name).
3. Deploy that image with `TAG=v<version>` in the `.env` beside the Compose files.

The version in `Cargo.toml` is what the site reports in its generator tag, so it always matches the git tag and the image.

## Licence

[GNU Affero General Public License v3.0 or later](LICENSE).
