// The build supplies only the active site's search labels.
const label = key => searchLabels?.[key] ?? key;
const dialog = document.createElement('dialog');
dialog.className = 'site-search';
dialog.setAttribute('aria-label', label('Search site'));
dialog.innerHTML = `
    <div><input type="search" autofocus>
    <button type="button">Esc</button></div>
    <div class="search-results"></div>
    <footer><span></span><p role="status"></p></footer>`;
document.body.append(dialog);
const input = dialog.querySelector('input');
input.placeholder = label('Search posts and pages');
input.setAttribute('aria-label', input.placeholder);
dialog.querySelector('button').setAttribute('aria-label', label('Close search'));
dialog.querySelector('footer span').textContent = label('↑↓ Browse　Enter Open　Esc Close');
const status = dialog.querySelector('p');
const list = dialog.querySelector('.search-results');
const normalize = text => text.toLowerCase().normalize('NFD').replace(/\p{M}/gu, '');
let index;

async function load(path) {
    const response = await fetch(path);
    if (!response.ok) throw new Error('Search unavailable');
    return response.json();
}

const icons = {
    page: 'M6 3h8l4 4v14H6z M14 3v5h4 M9 12h6 M9 16h4',
    portfolio: 'M3 7h18v13H3z M9 7V4h6v3 M3 12h18 M12 11v3',
    social: 'M3 4h18v13H9l-5 4v-4H3z M7 9h10 M7 13h6',
    post: 'M4 20l5-1L21 7l-4-4L5 15z M14 6l4 4 M4 21h16'
};

function entry(row) {
    const url = row.url || '/blog/' + encodeURIComponent(row.slug);
    const kind = row.slug ? 'post' : url.startsWith('/portfolio') ? 'portfolio'
        : url === '/social' ? 'social' : 'page';
    const title = row.slug ? row.title : row.title.split(' // ')[0];
    const tags = (row.tags || '').split(',').filter(Boolean).join(' · ');
    const body = (row.body || '').replace(/\s+/g, ' ');
    const fields = [title, tags, url, row.excerpt || '', body].map(normalize);
    return { title, tags, url, kind, body, fields, excerpt: row.excerpt, date: row.date };
}

function score(row, query, words) {
    let points = row.fields[0] === query ? 1000 : 0;
    for (const word of words) {
        const field = row.fields.findIndex(text => text.includes(word));
        if (field < 0) return 0;
        points += [20, 10, 6, 3, 1][field];
    }
    return points;
}

function element(tag, text) {
    const node = document.createElement(tag);
    if (text) node.textContent = text;
    return node;
}

// Keep original spelling and accents. Never interpolate content into HTML.
function highlight(node, text, words) {
    const folded = normalize(text);
    let cursor = 0;
    while (cursor < text.length) {
        let start = text.length, length = 0;
        for (const word of words) {
            const pos = folded.indexOf(word, cursor);
            if (pos >= 0 && pos < start) {
                start = pos;
                length = word.length;
            }
        }
        node.append(text.slice(cursor, start));
        if (!length) break;
        node.append(element('mark', text.slice(start, start + length)));
        cursor = start + length;
    }
}

function result(row, words) {
    const link = element('a');
    link.href = row.url;
    link.dataset.kind = row.kind;
    link.innerHTML = '<svg aria-hidden="true" viewBox="0 0 24 24"><path d="' + icons[row.kind] + '"/></svg>';
    const title = element('strong');
    highlight(title, row.title, words);
    const meta = element('small', row.url);
    link.append(title, meta);
    if (row.kind === 'post') {
        meta.textContent = new Date(row.date).toLocaleDateString(document.querySelector('.site-header').lang || document.documentElement.lang, {
            day: 'numeric', month: 'short', year: 'numeric', timeZone: 'UTC'
        });
        if (row.tags) {
            const tags = element('small');
            highlight(tags, row.tags, words);
            link.append(tags);
        }
    }
    const term = words.find(word => !row.fields.slice(0, 3).some(text => text.includes(word)));
    if (term) {
        const text = row.fields[3].includes(term) ? row.excerpt : row.body;
        const start = Math.max(0, normalize(text).indexOf(term) - 48);
        const snippet = element('span');
        highlight(snippet, (start ? '…' : '') + text.slice(start, start + 140).trim()
            + (text.length > start + 140 ? '…' : ''), words);
        link.append(snippet);
    }
    return link;
}

function render() {
    list.replaceChildren();
    if (!index) return;
    const query = normalize(input.value.trim());
    const words = query ? [...new Set(query.split(/\s+/))].sort((a,b) => b.length - a.length) : [];
    const matches = query ? index.map(row => ({ row, points: score(row, query, words) }))
        .filter(match => match.points).sort((a,b) => b.points - a.points).map(match => match.row)
        : index.filter(row => row.kind !== 'post');
    const count = matches.length;
    status.textContent = !query ? count + ' ' + label('pages') : !count ? label('No results. Try another word.')
        : count > 30 ? '30 ' + label('of') + ' ' + count + ' ' + label('results') : count + ' ' + label(count === 1 ? 'result' : 'results');
    const groups = new Map();
    for (const row of matches.slice(0, 30)) {
        const heading = !query ? label('Quick links') : row.kind === 'post' ? label('Blog posts') : label('Pages');
        if (!groups.has(heading)) {
            const section = element('section');
            section.append(element('h2', heading));
            groups.set(heading, section);
            list.append(section);
        }
        groups.get(heading).append(result(row, words));
    }
    list.scrollTop = 0;
}

dialog.querySelector('button').onclick = () => dialog.close();
input.oninput = render;
dialog.addEventListener('keydown', event => {
    if (event.key === 'Escape' && !event.isComposing) {
        event.preventDefault();
        dialog.close();
        return;
    }
    const links = [...list.querySelectorAll('a')];
    if (!links.length) return;
    if (event.key === 'Enter' && event.target === input && !event.isComposing) {
        links[0].click();
    } else if (['ArrowDown', 'ArrowUp'].includes(event.key)) {
        event.preventDefault();
        const i = links.indexOf(event.target);
        (links[i + (event.key === 'ArrowDown' ? 1 : -1)] || input).focus();
    }
});

export async function open() {
    if (dialog.open) return input.select();
    dialog.showModal();
    input.select();
    if (index) return;
    status.textContent = label('Loading search…');
    try {
        const groups = await Promise.all([load('/search-pages.json'), load('/search-index.json')]);
        index = groups.flat().map(entry);
        render();
    } catch {
        status.textContent = label('Search unavailable. Close and reopen to retry.');
    }
}
