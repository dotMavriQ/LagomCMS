// Rendered with the current account, independent of the public site language.
const labels = JSON.parse(document.getElementById('editor-labels')?.textContent || 'null');
export const tr = label => labels?.[label] ?? label;
