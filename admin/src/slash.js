import { tr } from './locale.js';
/**
 * The slash menu: type "/" at the start of a line to insert something.
 *
 * It is CodeMirror's autocomplete with our own list in it. Each entry either
 * drops some Markdown in place (a heading, a table, a callout) or, for the custom
 * blocks, opens that block's form first and inserts the result.
 */

import { autocompletion, startCompletion } from '@codemirror/autocomplete';

import { BLOCKS, editBlock, fenceText } from './blocks.js';
import { insertFootnote } from './footnotes.js';
import { fenceLanguageSource } from './qol.js';

/**
 * Replace the typed "/word" with `text`, and put the cursor where `cursor` says:
 * a number is an offset into the text, and a [from, to] pair selects that part so
 * the placeholder can be typed over straight away.
 */
function insert(text, cursor = text.length) {
    return (view, _completion, from, to) => {
        const [anchor, head] = Array.isArray(cursor) ? cursor : [cursor, cursor];
        view.dispatch({
            changes: { from, to, insert: text },
            selection: { anchor: from + anchor, head: from + head },
            scrollIntoView: true,
        });
    };
}

/** Open the form for a custom block, then insert whatever comes back. */
function insertBlock(type) {
    return async (view, _completion, from, to) => {
        // Clear the "/word" first so it is not left behind if the form is cancelled.
        view.dispatch({ changes: { from, to, insert: '' } });
        const data = await editBlock(type, {});
        if (data) {
            // The cursor goes on the line after the block. Left inside it, the block
            // would show its raw JSON instead of the picture you just chose.
            const text = fenceText(type, data) + '\n';
            view.dispatch({
                changes: { from, insert: text },
                selection: { anchor: from + text.length },
                scrollIntoView: true,
            });
        }
        view.focus();
    };
}

const today = () => new Date().toISOString().slice(0, 10);

/** Set by the editor: opens a file picker and inserts the uploaded images. */
let pickImages = null;
export function setImagePicker(fn) {
    pickImages = fn;
}

/** Insert ``` and open the language list straight away. */
function codeBlock(view, _completion, from, to) {
    view.dispatch({ changes: { from, to, insert: '```' }, selection: { anchor: from + 3 } });
    setTimeout(() => startCompletion(view), 0);
}

const TEXT = { name: tr('Text'), rank: 0 };
const MEDIA = { name: tr('Media'), rank: 1 };
const BLOCKS_SECTION = { name: tr('Blocks'), rank: 2 };
const CALLOUTS = { name: tr('Callouts'), rank: 3 };
const INLINE = { name: tr('Inline'), rank: 4 };

// `also` are other words people reach for: typing any of them finds the item.
const ITEMS = [
    { label: tr('Heading 2'), detail: '##', section: TEXT, also: 'h2 title section', apply: insert('## ') },
    { label: tr('Heading 3'), detail: '###', section: TEXT, also: 'h3 subheading', apply: insert('### ') },
    { label: tr('Heading 4'), detail: '####', section: TEXT, also: 'h4', apply: insert('#### ') },
    { label: tr('Bullet list'), detail: '-', section: TEXT, also: 'ul unordered points', apply: insert('- ') },
    { label: tr('Numbered list'), detail: '1.', section: TEXT, also: 'ol ordered steps', apply: insert('1. ') },
    { label: tr('Checklist'), detail: '- [ ]', section: TEXT, also: 'todo task checkbox', apply: insert('- [ ] ') },
    { label: tr('Quote'), detail: '>', section: TEXT, also: 'blockquote citation', apply: insert('> ') },
    { label: tr('Image'), detail: 'upload', section: MEDIA, also: 'picture photo upload png jpg', apply: (view, _c, from, to) => { view.dispatch({ changes: { from, to, insert: '' } }); pickImages?.(view, false); } },
    { label: tr('Gallery upload'), detail: 'several', section: MEDIA, also: 'images photos grid', apply: (view, _c, from, to) => { view.dispatch({ changes: { from, to, insert: '' } }); pickImages?.(view, true); } },
    ...Object.entries(BLOCKS).map(([type, block]) => ({
        label: block.label, detail: block.hint, section: MEDIA,
        also: type === 'embed' ? 'video youtube vimeo player link card' : type === 'figure' ? 'image caption' : 'images',
        apply: insertBlock(type),
    })),
    { label: tr('Code block'), detail: '```', section: BLOCKS_SECTION, also: 'snippet program syntax', apply: codeBlock },
    {
        label: tr('Table'), detail: '| |', section: BLOCKS_SECTION, also: 'grid columns rows',
        apply: insert('| Column | Column |\n| ------ | ------ |\n|        |        |\n', [2, 8]),
    },
    { label: tr('Divider'), detail: '---', section: BLOCKS_SECTION, also: 'hr rule separator line', apply: insert('---\n') },
    { label: tr('Footnote'), detail: 'Ctrl+Alt+F', section: BLOCKS_SECTION, also: 'reference note citation', apply: (view, _completion, from, to) => insertFootnote(view, to, from) },
    { label: tr('Note'), detail: '> [!note]', section: CALLOUTS, also: 'callout info aside', apply: insert('> [!note] Title\n> Text', [10, 15]) },
    { label: tr('Tip'), detail: '> [!tip]', section: CALLOUTS, also: 'callout hint', apply: insert('> [!tip] Title\n> Text', [9, 14]) },
    { label: tr('Warning'), detail: '> [!warning]', section: CALLOUTS, also: 'callout caution danger', apply: insert('> [!warning] Title\n> Text', [13, 18]) },
    { label: tr('Pull quote'), detail: '> [!quote]', section: CALLOUTS, also: 'callout quote', apply: insert('> [!quote] Who said it\n> What they said', [11, 22]) },
    { label: tr('Keyboard keys'), detail: '++Ctrl+C++', section: INLINE, also: 'kbd shortcut keycap hotkey', apply: insert('++Ctrl+C++', [2, 8]) },
    { label: tr('Link'), detail: '[text](url)', section: INLINE, also: 'url href', apply: insert('[text](https://)', [1, 5]) },
    { label: tr('Today’s date'), detail: today(), section: INLINE, also: 'date now', apply: (view, c, from, to) => insert(today())(view, c, from, to) },
];

function slashSource(context) {
    // Only when the slash is the first thing on the line. A slash in the middle of
    // a sentence ("and/or") must never pop a menu open.
    const typed = context.matchBefore(/^\s*\/[\p{L}\p{M}\d_ ]*$/u);
    if (!typed) return null;

    const slash = typed.from + typed.text.indexOf('/');
    const query = typed.text.slice(typed.text.indexOf('/') + 1).trim().toLowerCase();
    // Our own matching, so each item shows once whichever of its words matched:
    // the start of a word scores higher than somewhere inside one.
    const score = (item) => {
        if (!query) return 1;
        const words = [item.label.toLowerCase(), ...item.label.toLowerCase().split(/\s+/), ...(item.also ?? '').split(' ')];
        if (words.some((w) => w.startsWith(query))) return 2;
        return words.some((w) => w.includes(query)) ? 1 : 0;
    };
    const options = ITEMS.map((item, i) => ({ item, i, s: score(item) }))
        .filter((x) => x.s > 0)
        .sort((a, b) => b.s - a.s || a.i - b.i)
        .map(({ item }, k) => ({
            label: item.label,
            detail: item.detail,
            apply: item.apply,
            // Better matches first, then our own order rather than alphabetical.
            boost: 99 - k,
            section: query ? undefined : item.section,
        }));
    if (options.length === 0) return null;
    return { from: slash, to: context.pos, options, filter: false };
}

export const slashMenu = autocompletion({
    override: [slashSource, fenceLanguageSource],
    icons: false,
    defaultKeymap: true,
});
