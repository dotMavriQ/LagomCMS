import { tr } from './locale.js';
/**
 * Around the editor: the things that make it a place to write rather than a form.
 *
 *   preview    the page exactly as the site will show it, rendered by the site's own
 *              templates from what is in the editor (saved or not)        Ctrl+.
 *   focus      everything but the text fades away                          Ctrl+Shift+F
 *   outline    the headings, to jump between                               Ctrl+Shift+L
 *   drafts     every change is kept in this browser until it is saved; after a crash
 *              or a closed tab, the next visit offers it back
 *   shortcuts  the list of keys                                            ?  or Ctrl+/
 *   commands   for the palette (Ctrl+K, or > in the quick switcher)
 */

export function init({ editor, save, readDocument, boot, isDirty, currentHash = () => boot.hash }) {
    const commands = window.lagomCommands ?? (window.lagomCommands = []);
    const toast = makeToaster();
    const workspace = document.querySelector('[data-workspace]');

    // ---- preview ------------------------------------------------------------------------
    const pane = document.querySelector('[data-preview]');
    const frame = document.querySelector('[data-preview-frame]');
    const previewButton = document.querySelector('[data-preview-toggle]');
    let previewTimer = null;
    let previewSeq = 0;
    // On a translation the pane can show the original instead, to translate from.
    let previewMode = 'translation';
    const modeButtons = [...document.querySelectorAll('[data-preview-mode]')];
    function setMode(mode) {
        previewMode = mode;
        for (const b of modeButtons) b.setAttribute('aria-pressed', String(b.dataset.previewMode === mode));
        renderPreview();
    }
    for (const b of modeButtons) b.addEventListener('click', () => setMode(b.dataset.previewMode));

    async function renderPreview() {
        if (!pane || pane.hidden) return;
        const seq = ++previewSeq;
        const doc = readDocument();
        const original = previewMode === 'original';
        try {
            const response = await fetch(boot.previewUrl, {
                method: 'POST',
                credentials: 'same-origin',
                headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': boot.csrf },
                body: JSON.stringify({ collection: boot.collection, slug: boot.slug, lang: boot.lang, original, ...doc }),
            });
            if (seq !== previewSeq) return;
            const html = await response.text();
            if (!response.ok) {
                frame.srcdoc = `<p style="font:14px monospace;padding:1rem">${JSON.parse(html).message ?? 'No preview.'}</p>`;
                return;
            }
            // Keep the reader's place: swap the document, then scroll back to where it was.
            const y = frame.contentWindow?.scrollY ?? 0;
            const marked = html.replace('<head>', '<head><base href="/" target="_blank"><style>#lagom-orb{display:none}</style>');
            frame.srcdoc = marked;
            frame.addEventListener('load', () => frame.contentWindow?.scrollTo(0, y), { once: true });
        } catch {
            /* offline: leave the last preview up */
        }
    }

    function setPreview(on) {
        if (!pane) return;
        pane.hidden = !on;
        workspace?.classList.toggle('workspace--split', on);
        previewButton?.setAttribute('aria-pressed', String(on));
        localStorage.setItem('lagom-preview', on ? '1' : '');
        if (on) renderPreview();
    }

    previewButton?.addEventListener('click', () => setPreview(pane.hidden));
    document.querySelector('[data-show-original]')?.addEventListener('click', () => {
        if (pane.hidden) setPreview(true);
        setMode('original');
    });
    document.addEventListener('lagom:changed', () => {
        // The original does not change as you type here.
        if (previewMode === 'original') return;
        clearTimeout(previewTimer);
        previewTimer = setTimeout(renderPreview, 450);
    });
    if (pane && localStorage.getItem('lagom-preview') === '1' && innerWidth > 1100) setPreview(true);

    // ---- the original, beside a translation ---------------------------------------------------
    // Left of the editor: the text being translated. It follows the cursor: move into the third
    // section of the translation and the original scrolls to its third section.
    const originalPane = document.querySelector('[data-original]');
    if (originalPane) {
        workspace?.classList.add('workspace--original');
        const heads = [...originalPane.querySelectorAll('.original__prose :is(h1, h2, h3, h4, h5, h6)')];
        let lastSection = -1;
        const follow = () => {
            if (!editor?.view) return;
            const head = editor.view.state.selection.main.head;
            const section = editor.headings().filter((h) => h.pos <= head).length;
            if (section === lastSection) return;
            lastSection = section;
            const target = section === 0 ? null : heads[Math.min(section, heads.length) - 1];
            // The pane is sticky, so it is its headings' offsetParent.
            const top = target ? target.offsetTop - 16 : 0;
            originalPane.scrollTo({ top, behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' });
        };
        if (editor?.view) {
            for (const type of ['keyup', 'mouseup', 'focus']) editor.view.dom.addEventListener(type, follow);
        }
    }

    // ---- focus mode -----------------------------------------------------------------------
    const focusButton = document.querySelector('[data-focus-toggle]');
    function setFocus(on) {
        document.body.classList.toggle('focus-mode', on);
        focusButton?.setAttribute('aria-pressed', String(on));
        if (on) toast('Focus mode. Esc or Ctrl+Shift+F to leave.');
        editor?.focus();
    }
    focusButton?.addEventListener('click', () => setFocus(!document.body.classList.contains('focus-mode')));

    // ---- outline --------------------------------------------------------------------------
    const outline = document.createElement('nav');
    outline.className = 'outline';
    outline.hidden = true;
    outline.setAttribute('aria-label', 'Outline');
    document.body.append(outline);
    function drawOutline() {
        if (outline.hidden || !editor) return;
        const heads = editor.headings();
        outline.replaceChildren(...(heads.length ? heads.map((h) => {
            const b = document.createElement('button');
            b.type = 'button';
            b.textContent = h.text || '(empty heading)';
            b.style.paddingLeft = `${(h.level - 1) * 0.75 + 0.5}rem`;
            b.addEventListener('click', () => editor.jumpTo(h.pos));
            return b;
        }) : [Object.assign(document.createElement('p'), { textContent: 'No headings yet. Start a line with ## to add one.' })]));
    }
    function toggleOutline() {
        outline.hidden = !outline.hidden;
        drawOutline();
    }
    document.addEventListener('lagom:changed', drawOutline);

    // ---- drafts kept in the browser -------------------------------------------------------------
    const draftKey = `lagom-draft:${boot.collection}/${boot.slug}${boot.lang ? `@${boot.lang}` : ''}${boot.revision ? '~revision' : ''}`;
    let draftTimer = null;
    document.addEventListener('lagom:changed', () => {
        clearTimeout(draftTimer);
        draftTimer = setTimeout(() => {
            try {
                if (isDirty()) localStorage.setItem(draftKey, JSON.stringify({ at: Date.now(), base: currentHash(), ...readDocument() }));
            } catch { /* storage full: nothing to do */ }
        }, 600);
    });
    document.addEventListener('lagom:saved', (event) => {
        clearTimeout(draftTimer);
        localStorage.removeItem(draftKey);
        const d = event.detail ?? {};
        if (d.view_url && d.status !== 'draft' && !d.quiet) toast('Saved and live.', { href: d.view_url, label: tr('View on the site ↗') });
        else if (!d.quiet) toast('Saved.');
    });
    try {
        const stored = JSON.parse(localStorage.getItem(draftKey) ?? 'null');
        const now = readDocument();
        if (stored && editor && stored.body !== now.body) {
            const when = new Date(stored.at).toLocaleString();
            const banner = document.createElement('div');
            banner.className = 'notice recover';
            banner.setAttribute('role', 'alert');
            banner.innerHTML = `<span>There are unsaved changes from ${when} in this browser${stored.base !== boot.hash ? ', made to an older version of this page' : ''}.</span>`;
            const restore = Object.assign(document.createElement('button'), { type: 'button', className: 'button button--primary', textContent: 'Bring them back' });
            const drop = Object.assign(document.createElement('button'), { type: 'button', className: 'button', textContent: 'Throw away' });
            restore.addEventListener('click', () => { editor.setText(stored.body); banner.remove(); toast('Restored. Save to keep them.'); });
            drop.addEventListener('click', () => { localStorage.removeItem(draftKey); banner.remove(); });
            banner.append(restore, drop);
            document.getElementById('document')?.prepend(banner);
        }
    } catch { /* a broken stored draft is no draft */ }

    // ---- shortcuts -------------------------------------------------------------------------------
    const sheet = document.createElement('dialog');
    sheet.className = 'dialog shortcuts';
    sheet.setAttribute('aria-label', tr('Keyboard shortcuts'));
    const rows = [
        ['Writing', [['/', 'Insert a block: heading, image, video, code, table, callout…'], ['Ctrl+Enter', 'Insert a block on a new line'], ['Ctrl+B / Ctrl+I', 'Bold / italic'], ['Ctrl+E', 'Inline code'], ['Select text', 'A toolbar: bold, italic, strike, code, keys, link, heading, quote'], ['Ctrl+K', 'Link the selection (paste a URL over words works too)'], ['H in the selection bar', 'Heading 2 → 3 → plain'], ['Ctrl+Alt+F', 'Footnote'], ['```', 'Code block, then pick the language']]],
        ['Pasting', [['Image', 'Uploads it and inserts a figure (drag and drop works too)'], ['YouTube or Vimeo link', 'On an empty line: a video player'], ['Link over selected words', 'Makes them a link']]],
        ['The page', [['Ctrl+S', 'Save'], ['Ctrl+.', 'Preview as the site shows it'], ['Ctrl+Shift+F', 'Focus mode'], ['Ctrl+Shift+L', 'Outline'], ['Ctrl+K (nothing selected)', 'Commands'], ['Ctrl+O', 'Open any document'], ['? or Ctrl+/', 'This list']]],
    ];
    sheet.innerHTML = `<div class="dialog__form"><h2 class="dialog__title">${tr('Keyboard shortcuts')}</h2>${rows.map(([title, keys]) => `<h3>${tr(title)}</h3><dl>${keys.map(([k, v]) => `<dt>${tr(k).split(' / ').map((x) => `<kbd>${x}</kbd>`).join(' / ')}</dt><dd>${tr(v)}</dd>`).join('')}</dl>`).join('')}<div class="dialog__actions"><button class="button" type="button" data-close>${tr('Close')}</button></div></div>`;
    sheet.querySelector('[data-close]').addEventListener('click', () => sheet.close());
    sheet.addEventListener('click', (e) => { if (e.target === sheet) sheet.close(); });
    document.body.append(sheet);
    const showShortcuts = () => sheet.showModal();
    document.querySelector('[data-shortcuts]')?.addEventListener('click', showShortcuts);

    // ---- keys ------------------------------------------------------------------------------------
    document.addEventListener('keydown', (event) => {
        const mod = event.ctrlKey || event.metaKey;
        const key = event.key.toLowerCase();
        const typing = /^(INPUT|TEXTAREA|SELECT)$/.test(event.target.tagName) || event.target.isContentEditable;
        if (mod && !event.shiftKey && key === '.') { event.preventDefault(); setPreview(pane?.hidden ?? false); }
        else if (mod && event.shiftKey && key === 'f') { event.preventDefault(); setFocus(!document.body.classList.contains('focus-mode')); }
        else if (mod && event.shiftKey && key === 'l') { event.preventDefault(); toggleOutline(); }
        else if (mod && key === '/') { event.preventDefault(); showShortcuts(); }
        else if (!typing && !mod && event.key === '?') { event.preventDefault(); showShortcuts(); }
        else if (event.key === 'Escape' && document.body.classList.contains('focus-mode') && !document.querySelector('dialog[open]')) setFocus(false);
    });

    // ---- commands for the palette ------------------------------------------------------------------
    commands.push(
        { label: tr('Save'), hint: 'Ctrl+S', run: () => save() },
        { label: tr('Preview as the site shows it'), hint: 'Ctrl+.', run: () => setPreview(pane?.hidden ?? false), when: () => !!pane },
        { label: tr('Focus mode'), hint: 'Ctrl+Shift+F', run: () => setFocus(!document.body.classList.contains('focus-mode')) },
        { label: tr('Outline'), hint: 'Ctrl+Shift+L', run: toggleOutline, when: () => !!editor },
        { label: tr('Insert a block…'), hint: 'Ctrl+Enter', run: () => editor?.insertBlock?.(), when: () => !!editor },
        { label: tr('Keyboard shortcuts'), hint: '?', run: showShortcuts },
    );
    // A translation's page only exists once it is published.
    const viewable = () => !boot.lang || !document.querySelector('[data-view-translation]')?.hidden;
    if (boot.viewUrl) commands.push({ label: tr('View on the site'), hint: '↗', run: () => window.open(boot.viewUrl, '_blank', 'noopener'), when: viewable });
    const publish = document.querySelector('[data-publish]');
    if (publish) commands.push({ label: tr('Publish / unpublish'), run: () => publish.click(), when: () => !publish.hidden });
    const del = document.querySelector('[data-delete]');
    if (del && !boot.lang) commands.push({ label: tr('Move to the trash'), run: () => del.click() });

}

function makeToaster() {
    const region = document.createElement('div');
    region.className = 'toasts';
    region.setAttribute('role', 'status');
    region.setAttribute('aria-live', 'polite');
    document.body.append(region);
    return (text, link) => {
        const t = document.createElement('div');
        t.className = 'toast';
        t.textContent = text;
        if (link) {
            const a = Object.assign(document.createElement('a'), { href: link.href, target: '_blank', rel: 'noopener', textContent: link.label });
            t.append(' ', a);
        }
        region.append(t);
        setTimeout(() => t.classList.add('toast--out'), link ? 6000 : 2600);
        setTimeout(() => t.remove(), link ? 6400 : 3000);
    };
}
