import { tr } from './locale.js';
/**
 * The admin's JavaScript, entry point.
 *
 * Most of the admin is plain server-rendered HTML and needs none of this. What
 * lives here are the small conveniences every page shares: the theme switch, the
 * collapsible sidebar, the quick switcher, text boxes that grow as you type.
 *
 * The editor itself is a much bigger piece and is only loaded on pages that have
 * a document to edit.
 */

const root = document.documentElement;

/** localStorage throws in some private modes. Nothing here is worth crashing over. */
function remember(key, value) {
    try {
        if (value === undefined) return localStorage.getItem(key);
        localStorage.setItem(key, value);
    } catch {
        /* not remembered, and that is fine */
    }
    return null;
}

// ---- Light and dark ---------------------------------------------------------

document.querySelector('[data-theme-toggle]')?.addEventListener('click', () => {
    const isDark = root.dataset.theme
        ? root.dataset.theme === 'dark'
        : matchMedia('(prefers-color-scheme: dark)').matches;
    root.dataset.theme = isDark ? 'light' : 'dark';
    remember('blog-theme', root.dataset.theme);
});

// ---- Sidebar ----------------------------------------------------------------

const app = document.querySelector('[data-app]');
// On a phone the sidebar is a drawer over the page, so it starts out of the way.
const isNarrow = matchMedia('(width < 48rem)').matches;
if (app && (isNarrow || remember('lagom-sidebar') === 'closed')) {
    app.classList.add('app--focus');
}
document.addEventListener('click', (event) => {
    if (!event.target.closest('[data-toggle-sidebar]')) return;
    const closed = app.classList.toggle('app--focus');
    remember('lagom-sidebar', closed ? 'closed' : 'open');
});

// ---- "Site is up to date": the website's publishing status ------------------------

// Saving something visitors can see rebuilds the website in the background, which
// takes a few seconds. This keeps the line at the bottom of the sidebar honest
// about it: it asks the server how the build is going, once a second while one is
// running and not at all otherwise.
const publish = document.querySelector('[data-site-status]');
if (publish) {
    const text = publish.querySelector('[data-site-status-text]');
    const again = publish.querySelector('[data-site-status-again]');
    let timer = null;
    let lastFinished = Number(publish.dataset.finished);

    const ago = (seconds) => {
        if (seconds < 60) return 'just now';
        if (seconds < 3600) return `${Math.floor(seconds / 60)} min ago`;
        if (seconds < 86400) return `${Math.floor(seconds / 3600)} h ago`;
        return `${Math.floor(seconds / 86400)} d ago`;
    };

    const draw = (status) => {
        publish.dataset.state = status.state;
        publish.title = '';
        if (status.state === 'building') text.textContent = tr('Publishing…');
        if (status.state === 'never') text.textContent = tr('Site not published yet');
        if (status.state === 'published') {
            text.textContent = tr('Site is up to date');
            publish.title = `Published ${ago(Date.now() / 1000 - status.finished)}, in ${status.seconds} s`;
        }
        if (status.state === 'failed') {
            text.textContent = tr('Publishing failed');
            // The live site is untouched by a failed build; the reason is in the tooltip.
            publish.title = `${status.message ?? ''} The site still shows the last version that worked.`.trim();
        }
        again.hidden = status.state === 'building' || status.state === 'published';
        again.querySelector('button').textContent = status.state === 'never' ? tr('publish') : tr('try again');
    };

    const check = async () => {
        clearTimeout(timer);
        try {
            const status = await (await fetch('/admin/publish', { headers: { accept: 'application/json' } })).json();
            draw(status);
            if (status.state === 'building') timer = setTimeout(check, 1000);
            // A build has finished since we last looked: anything on this page that shows
            // a piece of the website (the share image) is now out of date.
            if (status.state === 'published' && status.finished !== lastFinished) {
                lastFinished = status.finished;
                document.dispatchEvent(new CustomEvent('lagom:published', { detail: status }));
            }
        } catch {
            /* signed out, or the server is restarting: the line just stops updating */
        }
    };

    draw({
        state: publish.dataset.state,
        finished: Number(publish.dataset.finished),
        message: publish.dataset.message,
        seconds: publish.dataset.seconds,
    });
    if (publish.dataset.state === 'building') check();
    // A save may or may not have started a build (drafts do not); the server knows.
    document.addEventListener('lagom:saved', check);
}

// ---- The filter box above a list of documents ---------------------------------

const filter = document.querySelector('[data-filter]');
if (filter) {
    const rows = [...document.querySelectorAll('[data-filter-table] tbody tr')];
    const none = document.querySelector('[data-filter-none]');

    filter.addEventListener('input', () => {
        // Every word typed has to appear somewhere in the row.
        const words = filter.value.toLowerCase().split(/\s+/).filter(Boolean);
        let shown = 0;
        for (const row of rows) {
            const text = row.textContent.toLowerCase();
            row.hidden = !words.every((word) => text.includes(word));
            if (!row.hidden) shown++;
        }
        none.hidden = shown > 0;
    });

    // Enter opens the first match, so "type three letters, Enter" gets you to a post.
    filter.addEventListener('keydown', (event) => {
        if (event.key === 'Enter') {
            rows.find((row) => !row.hidden)?.querySelector('a')?.click();
        }
    });
}

// ---- Panels that remember whether you left them open --------------------------

for (const panel of document.querySelectorAll('details[data-remember]')) {
    const key = 'lagom-panel-' + panel.dataset.remember;
    const saved = remember(key);
    if (saved !== null) panel.open = saved === 'open';
    panel.addEventListener('toggle', () => remember(key, panel.open ? 'open' : 'closed'));
}

// ---- The share image: nothing to show until the site has been published with this post in it ----

for (const figure of document.querySelectorAll('[data-share-image]')) {
    const image = figure.querySelector('img');
    const hide = () => { figure.hidden = true; };
    image.addEventListener('error', hide);
    image.addEventListener('load', () => { figure.hidden = false; });
    if (image.complete && image.naturalWidth === 0) hide();
    // The website redraws the picture when it is built, at the same address. Asking for it
    // under a new "v" gets the new one past the browser's copy of the old one.
    document.addEventListener('lagom:published', (event) => {
        const url = new URL(image.src);
        url.searchParams.set('v', event.detail.finished);
        image.src = url.href;
    });
}

// ---- "3 more": properties that are hidden while empty ----------------------------

for (const button of document.querySelectorAll('[data-show-quiet]')) {
    const panel = button.closest('.props');
    const count = panel.querySelectorAll('.prop--quiet').length;
    if (count > 0) {
        button.hidden = false;
        button.textContent = `+ ${count} more`;
        button.addEventListener('click', () => {
            panel.classList.add('props--all');
            button.remove();
        });
    }
}

// ---- Text boxes that grow with their text -------------------------------------

// Sidebar and preview transitions can briefly leave a field one character wide.
// Refit on width changes only, so changing the height never feeds back into itself.
const measuredWidths = new WeakMap();
function fitText(box) {
    if (!box.clientWidth) return;
    box.style.height = 'auto';
    box.style.height = box.scrollHeight + 'px';
}
const textSizes = new ResizeObserver((entries) => {
    for (const { target, contentRect: { width } } of entries) {
        if (measuredWidths.get(target) === width) continue;
        measuredWidths.set(target, width);
        if (width > 0) fitText(target);
    }
});

export function autogrow(textarea) {
    textarea.addEventListener('input', () => fitText(textarea));
    textSizes.observe(textarea);
    fitText(textarea);
}
document.querySelectorAll('textarea[data-autogrow]').forEach(autogrow);

// ---- "New document": suggest an address from the title --------------------------

const slugSource = document.querySelector('[data-slug-source]');
const slugTarget = document.querySelector('[data-slug-target]');
if (slugSource && slugTarget) {
    slugSource.addEventListener('input', () => {
        slugTarget.placeholder = slugSource.value
            .normalize('NFKD').replace(/[̀-ͯ]/g, '')
            .toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '')
            .slice(0, 80) || 'made from the title';
    });
    // Enter in the title creates the document rather than adding a line break.
    slugSource.addEventListener('keydown', (event) => {
        if (event.key === 'Enter') {
            event.preventDefault();
            slugSource.form.requestSubmit();
        }
    });
}

// ---- Quick switcher (Ctrl+O, as in Obsidian) ----------------------------------------------------

const switcher = document.getElementById('quick-open');
if (switcher) {
    const outline = JSON.parse(document.getElementById('lagom-outline').textContent);
    const input = switcher.querySelector('[data-switcher-input]');
    const results = switcher.querySelector('[data-switcher-results]');
    let matches = [];
    let chosen = 0;

    // Commands anyone can run from anywhere in the admin. Pages add their own to window.lagomCommands.
    const commands = window.lagomCommands ?? (window.lagomCommands = []);
    const click = (selector) => () => document.querySelector(selector)?.click();
    commands.push(
        { label: tr('New post'), hint: 'N on the site', run: () => { location.href = '/admin/posts/new'; } },
        { label: tr('New project'), run: () => { location.href = '/admin/projects/new'; } },
        { label: tr('Start page'), run: () => { location.href = '/admin'; } },
        { label: tr('Open the site'), hint: '↗', run: () => window.open('/', '_blank', 'noopener') },
        { label: tr('Switch light / dark'), run: click('[data-theme-toggle]') },
        { label: tr('Show or hide the sidebar'), run: click('[data-toggle-sidebar]') },
        { label: tr('Publish the site again'), run: () => document.querySelector('[data-site-status-again]')?.requestSubmit() },
        { label: tr('Your account'), run: () => { location.href = '/admin/account'; } },
    );

    // Fuzzy enough: every typed character in order, words in any order.
    const fits = (text, words) => words.every((word) => text.includes(word));

    const draw = () => {
        const raw = input.value;
        const asCommands = raw.startsWith('>');
        const words = raw.replace(/^>/, '').toLowerCase().split(/\s+/).filter(Boolean);
        if (asCommands) {
            matches = commands
                .filter((c) => !c.when || c.when())
                .filter((c) => fits(c.label.toLowerCase(), words))
                .slice(0, 14)
                .map((c) => ({ title: c.label, where: c.hint ?? '', run: c.run }));
        } else {
            // Every word typed has to appear somewhere in the title or its collection.
            matches = outline
                .filter((doc) => fits((doc.title + ' ' + doc.where).toLowerCase(), words))
                .slice(0, 12);
        }
        chosen = Math.min(chosen, Math.max(0, matches.length - 1));

        results.replaceChildren(...matches.map((doc, i) => {
            const item = document.createElement('li');
            const link = document.createElement('a');
            link.href = doc.url ?? '#';
            link.textContent = doc.title;
            if (doc.run) link.addEventListener('click', (event) => { event.preventDefault(); switcher.close(); doc.run(); });
            const where = document.createElement('small');
            where.textContent = doc.status && doc.status !== 'published' ? `${doc.where} · ${doc.status}` : doc.where;
            link.append(where);
            if (i === chosen) link.setAttribute('aria-selected', 'true');
            item.append(link);
            return item;
        }));
        if (matches.length === 0) {
            const none = document.createElement('li');
            none.className = 'switcher__none';
            none.textContent = asCommands ? tr('No command by that name.') : tr('Nothing found. Type > for commands.');
            results.replaceChildren(none);
        }
    };

    const open = (commandsFirst = false) => {
        input.value = commandsFirst === true ? '>' : '';
        chosen = 0;
        draw();
        switcher.showModal();
    };

    input.addEventListener('input', () => { chosen = 0; draw(); });
    input.addEventListener('keydown', (event) => {
        if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            event.preventDefault();
            chosen = (chosen + (event.key === 'ArrowDown' ? 1 : -1) + matches.length) % Math.max(1, matches.length);
            draw();
        } else if (event.key === 'Enter' && matches[chosen]) {
            event.preventDefault();
            const hit = matches[chosen];
            if (hit.run) { switcher.close(); hit.run(); } else location.href = hit.url;
        }
    });
    // A click on the dimmed area around the box closes it.
    switcher.addEventListener('click', (event) => {
        if (event.target === switcher) switcher.close();
    });

    document.querySelector('[data-quick-open]')?.addEventListener('click', () => open());
    document.addEventListener('lagom:palette', () => open(true));
    document.addEventListener('keydown', (event) => {
        if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'o' && !event.shiftKey) {
            event.preventDefault();
            open();
        }
        // Ctrl+K outside the editor (inside it, the editor decides: link or palette).
        if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k' && !event.target.closest?.('.cm-editor')) {
            event.preventDefault();
            open(true);
        }
    });
}

// ---- The editor -------------------------------------------------------------------

// ---- Account: the editing circle on the site ---------------------------------------------------

const orbPref = document.querySelector('[data-orb-pref]');
if (orbPref) {
    orbPref.checked = localStorage.getItem('lagom-orb-hidden') !== '1';
    orbPref.addEventListener('change', () => {
        if (orbPref.checked) localStorage.removeItem('lagom-orb-hidden');
        else localStorage.setItem('lagom-orb-hidden', '1');
    });
}

if (document.getElementById('lagom-document')) {
    import('./document.js');
}
