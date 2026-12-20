/**
 * The quality-of-life layer on top of the Markdown editor. Markdown stays the truth;
 * all of this is just faster ways to write it.
 *
 *   inserter      a "+" beside an empty line, as in Gutenberg and Notion: opens the / menu
 *   bubble        a small toolbar over selected text: bold, italic, strike, code, keys, link
 *   smartPaste    a URL pasted over a selection becomes a link; a YouTube or Vimeo address
 *                 pasted on an empty line becomes a video; a bare URL on an empty line can
 *                 become a link card
 *   fenceLanguage after ``` a list of languages to pick from
 */

import { startCompletion } from '@codemirror/autocomplete';
import { EditorSelection, StateField } from '@codemirror/state';
import { EditorView, ViewPlugin, showTooltip } from '@codemirror/view';

import { fenceText } from './blocks.js';

// ---- the "+" inserter ---------------------------------------------------------------------

/** Open the / menu on the current line, as if "/" had been typed there. */
export function openInserter(view) {
    const { state } = view;
    const line = state.doc.lineAt(state.selection.main.head);
    let at = line.from;
    if (line.text.trim() !== '') {
        // On a line with text: make a fresh line under it first.
        view.dispatch({ changes: { from: line.to, insert: '\n\n' } });
        at = line.to + 2;
    }
    view.dispatch({ changes: { from: at, to: at + (line.text.trim() === '' ? line.length : 0), insert: '/' }, selection: { anchor: at + 1 } });
    view.focus();
    startCompletion(view);
    return true;
}

const inserterPlugin = ViewPlugin.fromClass(class {
    constructor(view) {
        this.view = view;
        this.button = document.createElement('button');
        this.button.type = 'button';
        this.button.className = 'inserter';
        this.button.title = 'Add a block (or type /)';
        this.button.setAttribute('aria-label', 'Add a block');
        this.button.innerHTML = '<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg>';
        this.button.addEventListener('mousedown', (e) => e.preventDefault());
        this.button.addEventListener('click', () => openInserter(this.view));
        view.dom.append(this.button);
        this.place();
    }

    update(update) {
        if (update.selectionSet || update.docChanged || update.geometryChanged || update.focusChanged) this.place();
    }

    place() {
        const { view } = this;
        const sel = view.state.selection.main;
        const line = view.state.doc.lineAt(sel.head);
        const show = sel.empty && line.text.trim() === '' && view.hasFocus;
        this.button.hidden = !show;
        if (!show) return;
        view.requestMeasure({
            read: () => {
                const coords = view.coordsAtPos(line.from);
                const box = view.dom.getBoundingClientRect();
                return coords && { top: coords.top - box.top + (coords.bottom - coords.top) / 2 };
            },
            write: (m) => {
                if (m) this.button.style.top = `${m.top}px`;
            },
        });
    }

    destroy() {
        this.button.remove();
    }
});

export const inserter = [inserterPlugin];

// ---- the selection toolbar ----------------------------------------------------------------

function wrap(view, before, after = before) {
    view.dispatch(view.state.changeByRange((range) => {
        const text = view.state.sliceDoc(range.from, range.to);
        const has = view.state.sliceDoc(range.from - before.length, range.from) === before
            && view.state.sliceDoc(range.to, range.to + after.length) === after;
        if (has) {
            return {
                changes: [{ from: range.from - before.length, to: range.from }, { from: range.to, to: range.to + after.length }],
                range: EditorSelection.range(range.from - before.length, range.to - before.length),
            };
        }
        return {
            changes: { from: range.from, to: range.to, insert: before + text + after },
            range: EditorSelection.range(range.from + before.length, range.to + before.length),
        };
    }));
    view.focus();
    return true;
}

/** ++Ctrl+Shift+P++: the selection as keycaps. */
export function keycaps(view) {
    const range = view.state.selection.main;
    if (range.empty) {
        view.dispatch({ changes: { from: range.from, insert: '++Ctrl+C++' }, selection: { anchor: range.from + 2, head: range.from + 8 } });
        view.focus();
        return true;
    }
    return wrap(view, '++');
}

/** Link the selection: a URL on the clipboard is used straight away, otherwise ask. */
export async function linkSelection(view) {
    const range = view.state.selection.main;
    const text = view.state.sliceDoc(range.from, range.to);
    let url = '';
    try {
        const clip = (await navigator.clipboard.readText()).trim();
        if (/^https?:\/\/\S+$/.test(clip)) url = clip;
    } catch { /* no clipboard permission: fine, ask instead */ }
    if (!url) {
        view.dispatch({
            changes: { from: range.from, to: range.to, insert: `[${text}]()` },
            selection: { anchor: range.from + text.length + 3 },
        });
    } else {
        view.dispatch({ changes: { from: range.from, to: range.to, insert: `[${text}](${url})` }, selection: { anchor: range.from + text.length + url.length + 4 } });
    }
    view.focus();
    return true;
}

const TOOLS = [
    { label: 'B', title: 'Bold (Ctrl+B)', run: (v) => wrap(v, '**'), style: 'font-weight:700' },
    { label: 'I', title: 'Italic (Ctrl+I)', run: (v) => wrap(v, '*'), style: 'font-style:italic' },
    { label: 'S', title: 'Strikethrough', run: (v) => wrap(v, '~~'), style: 'text-decoration:line-through' },
    { label: '</>', title: 'Inline code (Ctrl+E)', run: (v) => wrap(v, '`') },
    { label: '⌘', title: 'Keyboard keys', run: keycaps },
    { label: '🔗', title: 'Link (Ctrl+K)', run: linkSelection },
    { label: 'H', title: 'Turn the line into a heading', run: headingCycle },
    { label: '❝', title: 'Quote', run: (v) => prefixLines(v, '> ') },
];

/** Plain → ## → ### → plain, for the line(s) the selection is on. */
function headingCycle(view) {
    const { state } = view;
    const line = state.doc.lineAt(state.selection.main.from);
    const m = /^(#{1,6}) /.exec(line.text);
    const next = !m ? '## ' : m[1].length === 2 ? '### ' : '';
    view.dispatch({ changes: { from: line.from, to: line.from + (m ? m[0].length : 0), insert: next } });
    view.focus();
    return true;
}

function prefixLines(view, prefix) {
    const { state } = view;
    const changes = [];
    const sel = state.selection.main;
    for (let n = state.doc.lineAt(sel.from).number; n <= state.doc.lineAt(sel.to).number; n++) {
        const line = state.doc.line(n);
        if (line.text.startsWith(prefix)) changes.push({ from: line.from, to: line.from + prefix.length });
        else changes.push({ from: line.from, insert: prefix });
    }
    view.dispatch({ changes });
    view.focus();
    return true;
}

function bubbleTooltip(state) {
    const sel = state.selection.main;
    if (sel.empty || state.selection.ranges.length > 1) return null;
    // Not across a code fence: formatting there means nothing.
    const text = state.sliceDoc(sel.from, sel.to);
    if (text.includes('```') || text.length > 2000) return null;
    return {
        pos: sel.from,
        end: sel.to,
        above: true,
        arrow: false,
        create(view) {
            const dom = document.createElement('div');
            dom.className = 'bubble';
            dom.setAttribute('role', 'toolbar');
            dom.setAttribute('aria-label', 'Format the selection');
            for (const tool of TOOLS) {
                const b = document.createElement('button');
                b.type = 'button';
                b.textContent = tool.label;
                b.title = tool.title;
                b.setAttribute('aria-label', tool.title);
                if (tool.style) b.style.cssText = tool.style;
                b.addEventListener('mousedown', (e) => e.preventDefault());
                b.addEventListener('click', () => tool.run(view));
                dom.append(b);
            }
            return { dom };
        },
    };
}

const bubbleField = StateField.define({
    create: (state) => bubbleTooltip(state),
    update(value, tr) {
        if (!tr.docChanged && !tr.selection) return value;
        return bubbleTooltip(tr.state);
    },
    provide: (f) => showTooltip.from(f),
});

export const bubble = [bubbleField];

// ---- smart paste --------------------------------------------------------------------------

const URL_ALONE = /^https?:\/\/[^\s<>"']+$/;
export const VIDEO = /^(https?:\/\/)?(www\.|m\.)?(youtube\.com\/(watch\?v=|shorts\/|live\/)|youtu\.be\/|vimeo\.com\/\d)/i;

export const smartPaste = EditorView.domEventHandlers({
    paste(event, view) {
        const text = event.clipboardData?.getData('text/plain')?.trim() ?? '';
        if (!URL_ALONE.test(text)) return false;
        const sel = view.state.selection.main;

        // A link pasted over words links them, as in every good editor.
        if (!sel.empty) {
            const words = view.state.sliceDoc(sel.from, sel.to);
            if (words.includes('\n') || URL_ALONE.test(words)) return false;
            event.preventDefault();
            view.dispatch({ changes: { from: sel.from, to: sel.to, insert: `[${words}](${text})` }, selection: { anchor: sel.from + words.length + text.length + 4 } });
            return true;
        }

        // A video address alone on a line becomes the player.
        const line = view.state.doc.lineAt(sel.head);
        if (line.text.trim() === '' && VIDEO.test(text)) {
            event.preventDefault();
            const block = fenceText('embed', { url: text }) + '\n';
            view.dispatch({ changes: { from: line.from, to: line.to, insert: block }, selection: { anchor: line.from + block.length } });
            return true;
        }
        return false;
    },
});

// ---- code fence languages -----------------------------------------------------------------

const LANGUAGES = [
    ['rust', 'Rust'], ['ts', 'TypeScript'], ['js', 'JavaScript'], ['php', 'PHP'], ['python', 'Python'],
    ['bash', 'Shell'], ['sh', 'Shell (sh)'], ['json', 'JSON'], ['yaml', 'YAML'], ['toml', 'TOML'],
    ['html', 'HTML'], ['css', 'CSS'], ['scss', 'SCSS'], ['sql', 'SQL'], ['lua', 'Lua'],
    ['go', 'Go'], ['c', 'C'], ['cpp', 'C++'], ['java', 'Java'], ['kotlin', 'Kotlin'],
    ['swift', 'Swift'], ['ruby', 'Ruby'], ['nix', 'Nix'], ['dockerfile', 'Dockerfile'], ['nginx', 'nginx'],
    ['diff', 'Diff'], ['md', 'Markdown'], ['ini', 'INI'], ['xml', 'XML'], ['text', 'Plain text'],
];

/** After ``` at the start of a line: which language? The closing fence comes for free. */
export function fenceLanguageSource(context) {
    const m = context.matchBefore(/^```[\w+-]*$/);
    if (!m || m.from !== context.state.doc.lineAt(context.pos).from) return null;
    const line = context.state.doc.lineAt(context.pos);
    // Already a block (an opening fence with content after it)? Then don't offer.
    if (line.to !== context.pos) return null;
    const closed = (() => {
        // Is there a matching closing fence further down before the next opening one?
        for (let n = line.number + 1; n <= Math.min(context.state.doc.lines, line.number + 400); n++) {
            const t = context.state.doc.line(n).text;
            if (t.startsWith('```')) return t.trim() === '```';
        }
        return false;
    })();
    return {
        from: m.from + 3,
        validFor: /^[\w+-]*$/,
        options: LANGUAGES.map(([id, name], i) => ({
            label: id,
            detail: name,
            boost: LANGUAGES.length - i,
            apply(view, _c, from, to) {
                const insert = closed ? id : `${id}\n\n\`\`\``;
                view.dispatch({ changes: { from, to, insert }, selection: { anchor: from + id.length + 1 } });
            },
        })),
    };
}
