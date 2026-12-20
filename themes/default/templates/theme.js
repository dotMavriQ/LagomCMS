(function () {
	const KEY = {{ key }};
	const root = document.documentElement;
	// The site owner fixed light or dark in Settings: nothing to choose.
	const fixed = root.dataset.mode === 'fixed';
	const dark = matchMedia('(prefers-color-scheme: dark)');
	const read = () => {
		try {
			return localStorage.getItem(KEY);
		} catch {
			return null;
		}
	};
	const saved = fixed ? null : read();
	let theme = fixed ? root.dataset.theme : saved === 'light' || saved === 'dark' ? saved : dark.matches ? 'dark' : 'light';

	const apply = () => {
		root.dataset.theme = theme;
		document.querySelectorAll('[data-theme-toggle]').forEach((b) => b.setAttribute('aria-pressed', String(theme === 'dark')));
		// The resolved page colour (the variable itself is a light-dark() pair).
		if (document.body) document.querySelector('meta[name="theme-color"]')?.setAttribute('content', getComputedStyle(document.body).backgroundColor);
	};
	apply();
	document.addEventListener('DOMContentLoaded', apply);
	document.addEventListener('pageshow', apply);
	if (fixed) return;

	dark.addEventListener('change', () => {
		if (read()) return; // an explicit choice wins over the system
		theme = dark.matches ? 'dark' : 'light';
		apply();
	});

	document.addEventListener('click', (event) => {
		if (!(event.target instanceof Element) || !event.target.closest('[data-theme-toggle]')) return;
		theme = theme === 'dark' ? 'light' : 'dark';
		try {
			localStorage.setItem(KEY, theme);
		} catch {
			/* storage unavailable: the choice just isn't remembered */
		}
		apply();
	});
})();
