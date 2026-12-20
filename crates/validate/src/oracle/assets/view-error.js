// Evaluated in the view's frame: the text of an error Tableau shows in place of the view, or null.
//
// When a data source cannot be read, Tableau puts an alert over the sheet and the Embedding API
// reads its worksheets as empty, exactly as it reads a view without marks. The data capture asks
// this only for a sheet where a worksheet came back without rows, to tell the two apart. The
// selectors are those of `viewError` in evidence.js; keep them together.
() => {
  for (const alert of document.querySelectorAll('#auth-overlay [role="alert"], .tb-data-source-error-container')) {
    const r = alert.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) continue;
    const style = getComputedStyle(alert);
    if (style.visibility === 'hidden' || style.display === 'none') continue;
    const text = (alert.innerText || alert.textContent || '').replace(/\s+/g, ' ').trim();
    if (text) return text.slice(0, 400);
  }
  return null;
}
