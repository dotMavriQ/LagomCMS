/**
 * The editing circle: bottom left of the public site, for whoever is signed in.
 *
 * The site loads this only when the lagom_hint cookie is there, so visitors never
 * fetch it. The hint proves nothing: the session check below does, and a stale hint
 * is cleared on the spot.
 *
 *   E          edit this page
 *   N          new post
 *   Alt+.      hide or show the circle (remembered on this device)
 *   Esc        close the menu
 */

const HIDDEN_KEY = 'lagom-orb-hidden';
const doc = document.querySelector('meta[name="lagom:doc"]')?.content ?? '';

const session = await fetch(`/admin/session?doc=${encodeURIComponent(doc)}`, { credentials: 'same-origin' })
    .then((r) => (r.ok ? r.json() : null))
    .catch(() => null);

if (!session) {
    // Signed out (or the session expired): forget the hint so the next page skips all this.
    document.cookie = 'lagom_hint=; Path=/; Max-Age=0; SameSite=Lax';
} else {
    mount(session.data);
}

function mount(me) {
    const host = document.createElement('div');
    host.id = 'lagom-orb';
    const root = host.attachShadow({ mode: 'open' });
    const editLabel = me.edit
        ? (me.is_list ? `Open ${me.label ?? 'this list'}` : `Edit this ${doc.startsWith('posts/') ? 'post' : 'page'}`)
        : null;
    const draft = me.status && me.status !== 'published' ? `<span class="pill">${me.status}</span>` : '';

    root.innerHTML = `
<style>
:host { all: initial; }
* { box-sizing: border-box; }
.wrap {
    position: fixed; left: max(1rem, env(safe-area-inset-left)); bottom: max(1rem, env(safe-area-inset-bottom));
    z-index: 2147483000; font: 500 14px/1.3 var(--font-mono, ui-monospace, monospace); color: var(--fg, #d4be98);
}
.orb {
    width: 48px; height: 48px; border-radius: 50%; border: 1px solid var(--border-strong, #7c6f64);
    background: var(--surface, #1d2021); color: var(--accent, #d8a657); cursor: pointer;
    display: grid; place-items: center; padding: 0;
    box-shadow: 0 6px 24px rgb(0 0 0 / .28), 0 1px 0 rgb(255 255 255 / .04) inset;
    transition: transform .18s cubic-bezier(.2,.8,.2,1), box-shadow .18s, opacity .18s;
    opacity: .72;
}
.orb:hover, .orb:focus-visible, .wrap.open .orb { opacity: 1; transform: scale(1.06); }
.orb:focus-visible, a:focus-visible, button:focus-visible { outline: 2px solid var(--accent, #d8a657); outline-offset: 3px; }
.orb svg { width: 20px; height: 20px; }
.dot { position: absolute; top: 2px; right: 2px; width: 10px; height: 10px; border-radius: 50%; background: var(--yellow, #d8a657); border: 2px solid var(--surface, #1d2021); }
.menu {
    position: absolute; left: 0; bottom: 60px; min-width: 15rem; padding: .35rem;
    background: var(--surface, #1d2021); border: 1px solid var(--border, #504945); border-radius: 12px;
    box-shadow: 0 16px 48px rgb(0 0 0 / .35);
    transform-origin: bottom left; transform: scale(.96) translateY(4px); opacity: 0; visibility: hidden;
    transition: transform .14s ease, opacity .14s ease, visibility 0s linear .14s;
}
.wrap.open .menu { transform: none; opacity: 1; visibility: visible; transition-delay: 0s; }
.who { padding: .45rem .6rem .5rem; font-size: 12px; color: var(--comment, #9a8d81); border-bottom: 1px solid var(--border, #504945); margin-bottom: .3rem; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
a, button.item {
    display: flex; align-items: center; gap: .6rem; width: 100%; padding: .5rem .6rem; border-radius: 8px;
    color: inherit; text-decoration: none; background: none; border: 0; font: inherit; text-align: left; cursor: pointer;
}
a:hover, button.item:hover, a:focus-visible, button.item:focus-visible { background: color-mix(in oklab, var(--accent, #d8a657) 16%, transparent); }
kbd { margin-left: auto; font: inherit; font-size: 11px; color: var(--comment, #9a8d81); border: 1px solid var(--border, #504945); border-radius: 4px; padding: 0 .3rem; }
.pill { font-size: 11px; padding: 0 .4rem; border-radius: 99px; background: color-mix(in oklab, var(--yellow, #d8a657) 22%, transparent); color: var(--yellow, #d8a657); }
hr { border: 0; border-top: 1px solid var(--border, #504945); margin: .3rem 0; }
.toast {
    position: fixed; left: 50%; bottom: 1.25rem; transform: translateX(-50%); padding: .55rem .9rem; border-radius: 99px;
    background: var(--surface, #1d2021); border: 1px solid var(--border, #504945); box-shadow: 0 8px 28px rgb(0 0 0 / .3);
    font: 500 13px/1.3 var(--font-mono, ui-monospace, monospace); color: var(--fg, #d4be98);
    animation: toast 3.2s ease forwards;
}
@keyframes toast { 0% { opacity: 0; translate: 0 6px; } 8%, 85% { opacity: 1; translate: 0 0; } 100% { opacity: 0; } }
.hidden .orb, .hidden .menu { display: none; }
@media (prefers-reduced-motion: reduce) { .orb, .menu { transition: none; } .toast { animation-duration: .01s; animation-delay: 3s; } }
@media print { .wrap { display: none; } }
</style>
<div class="wrap">
  <div class="menu" id="m" role="menu" aria-label="Editing">
    <div class="who" role="none">Signed in as ${escape(me.email)}</div>
    ${editLabel ? `<a role="menuitem" href="${me.edit}" data-k="e">${pen()} ${editLabel} ${draft}<kbd>E</kbd></a>` : ''}
    <a role="menuitem" href="${me.new}">${plus()} New post<kbd>N</kbd></a>
    <a role="menuitem" href="${me.admin}">${grid()} Dashboard</a>
    <hr role="none">
    <button class="item" role="menuitem" type="button" data-hide>${eyeOff()} Hide this circle<kbd>Alt+.</kbd></button>
  </div>
  <button class="orb" type="button" aria-haspopup="menu" aria-expanded="false" aria-controls="m" title="Editing (E to edit this page)">
    ${pen()}<span class="sr" hidden>Editing menu</span>${draft ? '<span class="dot" aria-hidden="true"></span>' : ''}
  </button>
</div>`;

    const wrap = root.querySelector('.wrap');
    // The site's colours are light-dark() pairs: follow whichever scheme the page is in, also after its theme toggle.
    const followScheme = () => { wrap.style.colorScheme = getComputedStyle(document.documentElement).colorScheme || 'light dark'; };
    followScheme();
    new MutationObserver(followScheme).observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme', 'class', 'style'] });
    matchMedia('(prefers-color-scheme: dark)').addEventListener('change', followScheme);
    const orb = root.querySelector('.orb');
    const items = () => [...root.querySelectorAll('[role="menuitem"]')];

    const setOpen = (open, focusFirst = false) => {
        wrap.classList.toggle('open', open);
        orb.setAttribute('aria-expanded', String(open));
        if (open && focusFirst) items()[0]?.focus();
    };
    const setHidden = (hidden, announce = true) => {
        wrap.classList.toggle('hidden', hidden);
        setOpen(false);
        try { hidden ? localStorage.setItem(HIDDEN_KEY, '1') : localStorage.removeItem(HIDDEN_KEY); } catch { /* private mode */ }
        if (announce) toast(hidden ? 'Circle hidden. Alt+. brings it back.' : 'Circle is back.');
    };
    const toast = (text) => {
        root.querySelector('.toast')?.remove();
        const t = document.createElement('div');
        t.className = 'toast';
        t.setAttribute('role', 'status');
        t.textContent = text;
        root.append(t);
        setTimeout(() => t.remove(), 3300);
    };

    orb.addEventListener('click', () => setOpen(!wrap.classList.contains('open'), true));
    root.querySelector('[data-hide]').addEventListener('click', () => setHidden(true));
    root.addEventListener('keydown', (event) => {
        const list = items();
        const i = list.indexOf(root.activeElement);
        if (event.key === 'Escape') { setOpen(false); orb.focus(); }
        if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            event.preventDefault();
            list[(i + (event.key === 'ArrowDown' ? 1 : -1) + list.length) % list.length]?.focus();
        }
    });
    document.addEventListener('click', (event) => { if (!event.composedPath().includes(host)) setOpen(false); });

    // Single keys only when you are not typing somewhere.
    document.addEventListener('keydown', (event) => {
        const t = event.composedPath()[0];
        const typing = t instanceof HTMLElement && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName));
        if (event.altKey && (event.key === '.' || event.code === 'Period')) {
            event.preventDefault();
            setHidden(!wrap.classList.contains('hidden'));
            return;
        }
        if (typing || event.ctrlKey || event.metaKey || event.altKey) return;
        if (event.key === 'e' && me.edit) location.href = me.edit;
        if (event.key === 'n') location.href = me.new;
    });

    let hidden = false;
    try { hidden = localStorage.getItem(HIDDEN_KEY) === '1'; } catch { /* private mode */ }
    if (hidden) wrap.classList.add('hidden');
    document.body.append(host);
}

function escape(s) {
    return String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);
}
function svg(d) {
    return `<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${d}</svg>`;
}
function pen() { return svg('<path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z"/>'); }
function plus() { return svg('<path d="M12 5v14M5 12h14"/>'); }
function grid() { return svg('<rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/><rect x="14" y="14" width="7" height="7" rx="1"/>'); }
function eyeOff() { return svg('<path d="M10.7 5.1A10.4 10.4 0 0 1 12 5c6.5 0 10 7 10 7a17.6 17.6 0 0 1-3.2 4.2M6.6 6.6C3.9 8.4 2 12 2 12s3.5 7 10 7a9.7 9.7 0 0 0 5.4-1.6M9.9 9.9a3 3 0 1 0 4.2 4.2M2 2l20 20"/>'); }
