import { tr } from './locale.js';
/**
 * Everything on the editor page that is not the text editor itself: reading the
 * properties form, saving, publishing, deleting, and keeping the "Saved" label honest.
 *
 * Saving sends the whole document (all fields plus the Markdown) to
 * PUT /api/v1/<collection>/<slug> along with the hash the page was loaded with.
 * If the file changed on disk in the meantime the server answers 409 and we ask
 * what to do, rather than quietly overwriting somebody's work.
 */

import { ApiError, getJson, sendJson, setCsrfToken, upload } from './api.js';
import { autogrow } from './app.js';
import { drawCard, editCard } from './cards.js';
import { createEditor } from './editor.js';

const boot = JSON.parse(document.getElementById('lagom-document').textContent);
setCsrfToken(boot.csrf);

const form = document.getElementById('document');
const saveState = document.querySelector('[data-save-state]');
const saveButton = document.querySelector('[data-save]');
const publishButton = document.querySelector('[data-publish]');
const wordCount = document.querySelector('[data-word-count]');

// A translation is saved through its original's address, with its language; a
// revision through the same address, marked as the revision.
const documentQuery = new URLSearchParams({ ...(boot.lang ? { lang: boot.lang } : {}), ...(boot.revision ? { revision: '1' } : {}) }).toString();
const documentUrl = (boot.singleton
    ? `/api/v1/${boot.collection}/${boot.collection}`
    : `/api/v1/${boot.collection}/${boot.slug}`) + (documentQuery ? `?${documentQuery}` : '');

/** The hash of the file as we last saw it. Every save is based on this. */
let hash = boot.hash;
/** What the server has. Compared against the form to tell whether anything changed. */
let savedSnapshot = '';
let saving = false;
let autosaveTimer = null;

// ---- Dates ----------------------------------------------------------------------
// Files store dates in UTC ("2026-10-02T09:00:00Z"). The date picker works in your
// local time. So: show local, and convert back to UTC only if you changed it. An
// untouched date is sent back exactly as it was, down to the last character.

const pad = (n) => String(n).padStart(2, '0');

function toLocalInput(iso) {
    const date = new Date(iso);
    if (Number.isNaN(date.getTime())) return '';
    return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`
        + `T${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

function toIso(localValue) {
    return new Date(localValue).toISOString().replace(/\.\d{3}Z$/, 'Z');
}

for (const input of form.querySelectorAll('[data-kind="datetime"]')) {
    input.value = input.dataset.iso ? toLocalInput(input.dataset.iso) : '';
    input.dataset.shown = input.value;
}

// ---- Lists (tags, bullet points) ----------------------------------------------------
// One box per entry, and always one empty box at the end to type the next into.

/** Each entry is named for screen readers after its field and position: "Tags 2", "Tags: Add…". */
function nameRows(list) {
    const label = list.closest('.prop')?.querySelector('.prop__label')?.firstChild?.textContent.trim() || '';
    const boxes = [...list.querySelectorAll('textarea')];
    boxes.forEach((box, i) => {
        box.setAttribute('aria-label', i === boxes.length - 1 && box.value.trim() === '' ? `${label}: ${tr('Add…')}` : `${label} ${i + 1}`);
    });
}

function keepSpareRow(list) {
    const boxes = [...list.querySelectorAll('textarea')];
    const last = boxes[boxes.length - 1];
    if (last.value.trim() !== '') {
        const item = document.createElement('li');
        const box = document.createElement('textarea');
        box.rows = 1;
        box.placeholder = 'Add…';
        item.append(box);
        list.append(item);
        autogrow(box);
    }
    // Emptied boxes in the middle are cleared away, but never the one being typed in.
    for (const box of boxes.slice(0, -1)) {
        if (box.value.trim() === '' && box !== document.activeElement) box.closest('li').remove();
    }
    nameRows(list);
}

for (const list of form.querySelectorAll('[data-kind="list"]')) {
    nameRows(list);
    list.addEventListener('input', () => keepSpareRow(list));
    list.addEventListener('focusout', () => keepSpareRow(list));
    list.addEventListener('keydown', (event) => {
        // Enter moves to the next entry instead of breaking the line.
        if (event.key === 'Enter' && !event.shiftKey) {
            event.preventDefault();
            keepSpareRow(list);
            const boxes = [...list.querySelectorAll('textarea')];
            boxes[boxes.indexOf(event.target) + 1]?.focus();
        }
    });
}

// ---- Image fields (logo, background photo) --------------------------------------------
// Upload stores the file with the document and puts its address in the field. The
// field is only really changed once you save; until then the page just shows it.

for (const asset of form.querySelectorAll('[data-kind="asset"]')) {
    const picker = asset.querySelector('input[type="file"]');
    const preview = asset.querySelector('.asset__preview');
    const fallback = asset.querySelector('.asset__default');
    const uploadButton = asset.querySelector('[data-asset-upload]');
    const clearButton = asset.querySelector('[data-asset-clear]');

    const set = (address) => {
        asset.dataset.value = address;
        // With no upload, show the image the site falls back to.
        preview.src = address || asset.dataset.builtin;
        preview.hidden = preview.getAttribute('src') === '';
        fallback.hidden = address !== '';
        clearButton.hidden = address === '';
        changed();
    };

    // The site's own image is fetched from the site. If the site has none for this field
    // (or cannot be reached right now), say so instead of showing a broken picture.
    const showNone = () => {
        if (asset.dataset.value !== '') return;
        preview.hidden = true;
        fallback.textContent = tr('none');
    };
    preview.addEventListener('error', showNone);
    preview.addEventListener('load', () => {
        if (asset.dataset.value === '') fallback.textContent = tr('default');
    });
    // The picture may have failed before this script was even running, in which case the
    // error event has already come and gone. A finished image with no width is a failed one.
    if (preview.getAttribute('src') && preview.complete && preview.naturalWidth === 0) showNone();

    const send = async (file) => {
        if (!file) return;
        uploadButton.disabled = true;
        asset.dataset.busy = '';
        try {
            set((await upload(boot.mediaUrl, file)).url);
            library.hidden = true;
        } catch (error) {
            show('error', error.message);
        }
        uploadButton.disabled = false;
        delete asset.dataset.busy;
        picker.value = '';
    };
    uploadButton.addEventListener('click', () => picker.click());
    clearButton.addEventListener('click', () => set(''));
    picker.addEventListener('change', () => send(picker.files[0]));

    // Drop an image straight onto the field.
    asset.addEventListener('dragover', (event) => {
        if (![...event.dataTransfer.items].some((item) => item.kind === 'file')) return;
        event.preventDefault();
        asset.dataset.drop = '';
    });
    asset.addEventListener('dragleave', (event) => {
        if (!asset.contains(event.relatedTarget)) delete asset.dataset.drop;
    });
    asset.addEventListener('drop', (event) => {
        event.preventDefault();
        delete asset.dataset.drop;
        send([...event.dataTransfer.files].find((file) => file.type.startsWith('image/')));
    });

    // Or pick one of the images already uploaded to this document.
    const chooseButton = document.createElement('button');
    chooseButton.type = 'button';
    chooseButton.className = 'button';
    chooseButton.textContent = tr('Choose…');
    chooseButton.setAttribute('aria-expanded', 'false');
    const library = document.createElement('div');
    library.className = 'asset__library';
    library.hidden = true;
    library.setAttribute('role', 'group');
    library.setAttribute('aria-label', 'Images in this document');
    uploadButton.after(chooseButton);
    asset.append(library);
    chooseButton.addEventListener('click', async () => {
        if (!library.hidden) {
            library.hidden = true;
            chooseButton.setAttribute('aria-expanded', 'false');
            return;
        }
        library.replaceChildren(Object.assign(document.createElement('p'), { className: 'asset__note', textContent: 'Loading…' }));
        library.hidden = false;
        chooseButton.setAttribute('aria-expanded', 'true');
        let files = [];
        try {
            files = (await getJson(boot.mediaUrl)).filter((file) => file.width);
        } catch (error) {
            library.firstChild.textContent = error.message;
            return;
        }
        if (!files.length) {
            library.firstChild.textContent = tr('No images here yet. Upload one, or drop it on this field.');
            return;
        }
        library.replaceChildren(...files.map((file) => {
            const pick = document.createElement('button');
            pick.type = 'button';
            pick.className = 'asset__pick';
            pick.title = file.name;
            pick.setAttribute('aria-label', `Use ${file.name}`);
            if (file.url === asset.dataset.value) pick.setAttribute('aria-current', 'true');
            const img = document.createElement('img');
            img.src = file.url;
            img.alt = '';
            img.loading = 'lazy';
            pick.append(img);
            pick.addEventListener('click', () => {
                set(file.url);
                library.hidden = true;
                chooseButton.setAttribute('aria-expanded', 'false');
                chooseButton.focus();
            });
            return pick;
        }));
        library.querySelector('button')?.focus();
    });
    library.addEventListener('keydown', (event) => {
        if (event.key !== 'Escape') return;
        event.stopPropagation();
        library.hidden = true;
        chooseButton.setAttribute('aria-expanded', 'false');
        chooseButton.focus();
    });
}

// ---- Lists of records: small tables (link buttons) and cards (contact cards) --------------
// Both are the same thing underneath: rows of named values. A table always keeps a spare empty
// row at the end to type into. Cards get an "Add card" tile instead, can be dragged, and are
// edited in a dialog (see cards.js).

const rowIsEmpty = (row) => [...row.querySelectorAll('input[type="text"], textarea')].every((box) => box.value.trim() === '');

function addRow(set) {
    const template = set.querySelector('template');
    set.insertBefore(template.content.cloneNode(true), template);
    const row = template.previousElementSibling;
    row.querySelectorAll('textarea[data-autogrow]').forEach(autogrow);
    return row;
}

function keepSpareTableRow(set) {
    if (set.dataset.layout === 'cards') return;
    const rows = [...set.querySelectorAll('.rowset__row')];
    if (rows.length === 0 || !rowIsEmpty(rows[rows.length - 1])) addRow(set);
}

for (const set of form.querySelectorAll('[data-kind="rows"]')) {
    keepSpareTableRow(set);
    set.addEventListener('input', () => keepSpareTableRow(set));
    // Only the real cards: the "Add card" tile shares the card look but has nothing to draw.
    set.querySelectorAll('.rowset__row.card').forEach(drawCard);

    set.addEventListener('click', async (event) => {
        if (event.target.closest('[data-row-add]')) {
            // A new card opens straight into its dialog. Backing out of that leaves no empty card behind.
            const card = addRow(set);
            if (!(await editCard(card))) card.remove();
            changed();
            return;
        }

        const row = event.target.closest('.rowset__row');
        if (!row) return;
        const isRow = (node) => node?.matches?.('.rowset__row');

        if (event.target.closest('[data-card-edit]')) {
            if (await editCard(row)) changed();
            return;
        }
        // The buttons inside a card's own dialog are handled by cards.js.
        if (event.target.closest('[data-card-dialog]')) return;

        if (event.target.closest('[data-row-remove]')) {
            row.remove();
        } else if (event.target.closest('[data-row-up]') && isRow(row.previousElementSibling)) {
            row.parentNode.insertBefore(row, row.previousElementSibling);
        } else if (event.target.closest('[data-row-down]') && isRow(row.nextElementSibling)) {
            row.parentNode.insertBefore(row.nextElementSibling, row);
        } else {
            return;
        }
        keepSpareTableRow(set);
        changed();
    });

    // Dragging, for cards. A card only becomes draggable while its grip is held, so that
    // selecting text inside a card with the mouse still works as it should.
    let dragged = null;
    set.addEventListener('pointerdown', (event) => {
        const grip = event.target.closest('.card__grip');
        if (grip) grip.closest('.rowset__row').draggable = true;
    });
    set.addEventListener('dragstart', (event) => {
        dragged = event.target.closest('.rowset__row');
        dragged?.classList.add('card--dragging');
        event.dataTransfer.effectAllowed = 'move';
    });
    set.addEventListener('dragover', (event) => {
        const over = event.target.closest('.rowset__row');
        if (!dragged || !over || over === dragged) return;
        event.preventDefault();
        // Drop before or after the card under the pointer, whichever half the pointer is in.
        const box = over.getBoundingClientRect();
        const sideBySide = box.width < set.getBoundingClientRect().width * 0.75;
        const after = sideBySide ? event.clientX > box.left + box.width / 2 : event.clientY > box.top + box.height / 2;
        set.insertBefore(dragged, after ? over.nextSibling : over);
    });
    set.addEventListener('dragend', () => {
        if (!dragged) return;
        dragged.classList.remove('card--dragging');
        dragged.draggable = false;
        dragged = null;
        changed();
    });
}

// The title is one line. Enter jumps into the text.
form.querySelector('.note__title')?.addEventListener('keydown', (event) => {
    if (event.key === 'Enter') {
        event.preventDefault();
        editor?.focus();
    }
});

// ---- The text editor ------------------------------------------------------------------

const editorHost = form.querySelector('[data-editor]');
const editor = editorHost
    ? createEditor(editorHost, {
        text: editorHost.querySelector('[data-body]').value,
        mediaUrl: boot.mediaUrl,
        onChange: () => changed(),
        onSave: () => save(),
        onCommand: () => document.dispatchEvent(new CustomEvent('lagom:palette')),
    })
    : null;

// ---- Reading the form ------------------------------------------------------------------

function readFields() {
    const fields = {};
    for (const control of form.querySelectorAll('[data-field]')) {
        const name = control.dataset.field;
        switch (control.dataset.kind) {
            case 'list':
                fields[name] = [...control.querySelectorAll('textarea')].map((box) => box.value.trim()).filter(Boolean);
                break;
            case 'languages':
                fields[name] = [...control.querySelectorAll('input:checked')].map((box) => box.value);
                break;
            case 'boolean':
                fields[name] = control.checked;
                break;
            case 'asset':
                fields[name] = control.dataset.value;
                break;
            case 'rows':
                // The spare empty row is skipped here, and the server drops any it is sent anyway.
                fields[name] = [...control.querySelectorAll('.rowset__row')].filter((row) => !rowIsEmpty(row)).map((row) => {
                    const record = {};
                    for (const cell of row.querySelectorAll('[data-column]')) {
                        record[cell.dataset.column] = cell.type === 'checkbox' ? cell.checked : cell.value;
                    }
                    return record;
                });
                break;
            case 'datetime':
                if (control.value === '') fields[name] = '';
                else fields[name] = control.value === control.dataset.shown ? control.dataset.iso : toIso(control.value);
                break;
            default:
                fields[name] = control.value;
        }
    }
    return fields;
}

function readDocument() {
    return { fields: readFields(), body: editor ? editor.getText() : '' };
}

// Existing posts keep their files. Only offer other languages as translation targets.
const locale = form.querySelector('#field-locale');
const targets = form.querySelectorAll('#field-languages input');
function syncLanguages() {
    for (const target of targets) {
        target.disabled = target.value === locale.value;
        target.closest('label').hidden = target.disabled;
    }
}
if (locale) {
    locale.addEventListener('change', syncLanguages);
    syncLanguages();
}

const summary = form.querySelector('[data-settings-summary]');
function updateSummary() {
    if (!summary || !savedSnapshot) return;
    const before = JSON.parse(savedSnapshot).fields;
    const now = readFields();
    const changes = [...form.querySelectorAll('.settings-group')].filter(section =>
        [...section.querySelectorAll('[data-field]')].some(({ dataset: { field } }) =>
            JSON.stringify(before[field]) !== JSON.stringify(now[field])));
    summary.textContent = changes.length
        ? tr('Save changes to') + ' ' + changes.map(section => section.querySelector('h2').textContent).join(', ')
        : tr('One save applies all changes.');
}

const isDirty = () => JSON.stringify(readDocument()) !== savedSnapshot;
const currentStatus = () => form.querySelector('[data-field="status"]')?.value;

// ---- Saving ------------------------------------------------------------------------------

function show(state, message) {
    saveState.dataset.state = state;
    saveState.textContent = message;
}

function drawPublishButton(savedStatus) {
    if (!publishButton) return;
    publishButton.hidden = false;
    publishButton.textContent = savedStatus === 'published' ? tr('Unpublish') : tr('Publish');
    publishButton.dataset.action = savedStatus === 'published' ? 'unpublish' : 'publish';
}

/** What the server last confirmed as the status. A published post is never autosaved. */
let savedStatus = currentStatus();

function changed() {
    updateSummary();
    document.dispatchEvent(new CustomEvent('lagom:changed'));
    if (wordCount && editor) {
        const words = editor.getText().split(/\s+/).filter(Boolean).length;
        wordCount.textContent = `${words} ${tr("words")} · ${Math.max(1, Math.round(words / 220))} ${tr("min read")}`;
    }
    if (!isDirty()) {
        show('saved', tr('Saved'));
        return;
    }
    show('dirty', tr('Unsaved changes'));

    // Drafts save themselves a moment after you stop typing. Nothing else does.
    // A published post, and any page without a draft state at all (Home, About,
    // Contact, Settings), is live: every save there goes straight to the site, so
    // that stays a deliberate Ctrl+S.
    clearTimeout(autosaveTimer);
    // A revision is never live, so it saves itself too.
    if (boot.revision || (savedStatus === 'draft' && currentStatus() === 'draft')) {
        autosaveTimer = setTimeout(() => save({ quiet: true }), 2000);
    }
}

async function save({ quiet = false, baseHash = hash, sync = false } = {}) {
    if (saving) return;
    clearTimeout(autosaveTimer);

    // A save you asked for puts the footnotes in order first. The quiet autosave of
    // a draft does not: it runs while you type, and text should not move under your hands.
    if (!quiet) editor?.tidy();

    const sent = readDocument();
    saving = true;
    show('saving', tr('Saving…'));

    try {
        const saved = await sendJson('PUT', documentUrl, { base_hash: baseHash, ...sent, ...(sync ? { sync: true } : {}) });
        // A translation brought up to date: the notice and the tab's dot go.
        if (boot.lang && saved.outdated === false) {
            document.querySelector('[data-outdated]')?.remove();
            document.querySelector('.langtabs__tab[aria-current] .langtabs__dot')?.remove();
            const sync = document.querySelector('[data-sync]');
            if (sync) sync.hidden = true;
        }
        // "View on the site" only makes sense for a translation that is out.
        const viewTranslation = document.querySelector('[data-view-translation]');
        if (viewTranslation) viewTranslation.hidden = saved.status !== 'published';
        hash = saved.hash;
        savedStatus = saved.status;
        savedSnapshot = JSON.stringify(sent);
        updateSummary();
        drawPublishButton(savedStatus);
        // The sidebar's "Publishing…" line listens for this (see app.js).
        document.dispatchEvent(new CustomEvent('lagom:saved', { detail: { ...saved, quiet } }));
        // You may well have typed more while the request was in the air.
        saving = false;
        changed();
    } catch (error) {
        saving = false;
        if (error instanceof ApiError && error.status === 409) {
            resolveConflict(error.data.current_hash);
        } else if (error instanceof ApiError && error.status === 401) {
            show('error', tr('Signed out. Sign in again in another tab, then save.'));
        } else {
            show('error', error.message);
            if (!quiet && error.data?.fields) {
                const first = Object.keys(error.data.fields)[0];
                form.querySelector(`[data-field="${first}"]`)?.focus();
            }
        }
    }
}

/**
 * The file changed on disk after this page loaded it. Could be another tab, could
 * be an edit in Obsidian. There is no merge here; you pick a side.
 */
function resolveConflict(currentHash) {
    show('error', tr('Changed elsewhere'));
    const keepMine = confirm(
        'This document was changed somewhere else after you opened it.\n\n'
        + 'OK: keep what is on this page and overwrite the other change.\n'
        + 'Cancel: leave it, so you can copy your text out and reload.',
    );
    if (keepMine && currentHash) {
        save({ baseHash: currentHash });
    }
}

saveButton.addEventListener('click', () => save());
// ---- a translation's own actions (top bar, right) -------------------------------------
// "Mark as up to date": saves it, and records that it matches the original as it is now.
function markUpToDate() {
    save({ sync: true });
}
// "Copy the original": the original's text and text fields replace this translation's,
// as an unsaved change, to translate again from the top.
function copyOriginal() {
    if (!boot.original) return;
    if (!confirm(`Replace the ${boot.langName} text with the original's?\n\nNothing is saved until you save, so you can still close the page to keep what was there.`)) return;
    for (const [name, value] of Object.entries(boot.original.fields)) {
        const box = form.querySelector(`[data-field="${name}"]`);
        if (!box) continue;
        if (box.dataset.kind === 'list') {
            const boxes = box.querySelectorAll('textarea');
            (Array.isArray(value) ? value : [value]).forEach((text, i) => { if (boxes[i]) boxes[i].value = text; });
        } else {
            box.value = Array.isArray(value) ? value.join('\n') : value;
        }
        box.dispatchEvent(new Event('input', { bubbles: true }));
    }
    editor?.setText(boot.original.body);
    changed();
}
document.querySelector('[data-sync]')?.addEventListener('click', markUpToDate);
document.querySelector('[data-copy-original]')?.addEventListener('click', copyOriginal);
if (boot.lang && !boot.revision) {
    const commands = window.lagomCommands ?? (window.lagomCommands = []);
    commands.push(
        { label: `Mark the ${boot.langName} translation as up to date`, hint: 'translation', run: markUpToDate, when: () => !document.querySelector('[data-sync]')?.hidden },
        { label: `Copy the original into ${boot.langName}`, hint: 'translation', run: copyOriginal },
        { label: `Delete the ${boot.langName} translation`, hint: 'translation', run: () => document.querySelector('[data-delete]')?.click() },
        { label: tr('Open the original'), hint: 'translation', run: () => { location.href = boot.originalUrl; } },
    );
}

// ---- revisions ----------------------------------------------------------------------
// The revise button copies what is open (the original or a translation) and opens the
// copy beside it. Applying saves the copy first, then puts it in the published file's
// place; the version it replaces goes to the trash.
const reviseForm = document.querySelector('[data-revise]');
const applyForm = document.querySelector('[data-revision-apply]');
const discardForm = document.querySelector('[data-revision-discard]');
let leaving = false;
applyForm?.addEventListener('submit', async (event) => {
    event.preventDefault();
    if (isDirty()) await save();
    if (isDirty()) return; // the save failed; its message is showing
    leaving = true;
    applyForm.submit();
});
discardForm?.addEventListener('submit', (event) => {
    if (!confirm('Throw this revision away? The published version stays as it is.\n\nThe revision goes to the trash, so it can still be recovered.')) {
        event.preventDefault();
        return;
    }
    leaving = true;
});
{
    const commands = window.lagomCommands ?? (window.lagomCommands = []);
    if (reviseForm) commands.push({ label: boot.hasRevision ? 'Continue the revision' : 'Revise: write a new version beside this one', hint: 'revision', run: () => (reviseForm.requestSubmit?.() ?? reviseForm.click()) });
    if (applyForm) commands.push({ label: tr('Apply the revision'), hint: 'revision', run: () => applyForm.requestSubmit() });
    if (discardForm) commands.push({ label: tr('Discard the revision'), hint: 'revision', run: () => discardForm.requestSubmit() });
    if (boot.revision) commands.push({ label: tr('Back to the published version'), hint: 'revision', run: () => { location.href = boot.liveUrl; } });
}

publishButton?.addEventListener('click', () => {
    const status = form.querySelector('[data-field="status"]');
    if (publishButton.dataset.action === 'publish') {
        status.value = 'published';
        // First time out: stamp it with now, unless a date was already chosen.
        const date = form.querySelector('[data-field="published_at"]');
        if (date && date.value === '') {
            date.value = toLocalInput(new Date().toISOString());
        }
    } else {
        status.value = 'draft';
    }
    save();
});

document.querySelector('[data-delete]')?.addEventListener('click', async () => {
    const question = boot.lang
        ? `Delete the ${boot.langName} translation?\n\nThe original stays as it is. The file is kept in var/trash/ on the server, so it can be brought back by hand.`
        : 'Move this document to the trash?\n\nIt is kept in var/trash/ on the server, so it can be brought back by hand.';
    if (!confirm(question)) return;
    try {
        await sendJson('DELETE', documentUrl, {});
        savedSnapshot = JSON.stringify(readDocument());
        location.href = boot.lang ? boot.originalUrl : `/admin/${boot.collection}`;
    } catch (error) {
        show('error', error.message);
    }
});

// Typing inside a card's dialog is not a change yet: it only counts once Done is pressed
// (Cancel throws it away), and the card code reports that itself.
const insideCardDialog = (event) => event.target.closest?.('[data-card-dialog]') !== null;
form.addEventListener('input', (event) => { if (!insideCardDialog(event)) changed(); });
form.addEventListener('change', (event) => { if (!insideCardDialog(event)) changed(); });

document.addEventListener('keydown', (event) => {
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 's') {
        event.preventDefault();
        save();
    }
});

// Closing the tab with unsaved work gets the browser's "are you sure?".
window.addEventListener('beforeunload', (event) => {
    if (isDirty() && !leaving) event.preventDefault();
});

savedSnapshot = JSON.stringify(readDocument());
drawPublishButton(savedStatus);
changed();

import('./workspace.js').then(({ init }) => init({ editor, save, readDocument, boot, isDirty, currentHash: () => hash }));
