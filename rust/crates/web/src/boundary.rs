//! What is left when the app fails (web/src/components/Boundary.tsx): the reason, Halt TX and Reload.
//! A panic ends the WebAssembly program, so the panel and its buttons are plain JavaScript and need nothing from it.
//! Unlike React, where only the page's own part is replaced, the whole app is: nothing of it would still answer.
use wasm_bindgen::prelude::wasm_bindgen;

#[wasm_bindgen(inline_js = r#"
export function watch_failures() {
  // an exception thrown by the browser inside the app (not a panic) leaves it as broken as one
  window.addEventListener('error', (e) => {
    const stack = e.error && e.error.stack;
    if (stack && /\.wasm|wasm-function/.test(stack)) show_failure(String(e.error.message || e.error));
  });
}
export function show_failure(message) {
  if (document.getElementById('app-failed')) return;
  const el = (tag, cls, text, style) => { const e = document.createElement(tag); if (cls) e.className = cls; if (text) e.textContent = text; if (style) e.style.cssText = style; return e; };
  const panel = el('div', 'ss-panel', '', 'padding: 18px; display: flex; flex-direction: column; gap: 12px');
  panel.id = 'app-failed';
  panel.setAttribute('role', 'alert');
  const said = el('div', '', '', 'font-size: 13px');
  said.setAttribute('role', 'status');
  const halt = el('button', 'ss-btn ss-btn-danger', 'Halt TX');
  halt.onclick = () => {
    const failed = (why) => { said.textContent = `Halt TX did not go through (${why}). Stop it in WSJT-X or at the radio.`; };
    fetch('/api/wsjtx/halt', { method: 'POST', headers: { 'content-type': 'application/json', 'x-w1giv': '1' }, body: JSON.stringify({ id: '', autoOnly: false }) })
      .then(async (r) => { if (r.ok) said.textContent = 'Halt TX sent to WSJT-X.'; else failed((await r.json().catch(() => ({}))).error ?? `HTTP ${r.status}`); }, (e) => failed(e.message));
  };
  const reload = el('button', 'ss-btn', 'Reload');
  reload.onclick = () => location.reload();
  // plain links, each a whole new load of the app: the menu went with it
  const base = location.pathname.startsWith('/next') ? '/next/' : '/';
  const link = (to, text) => { const a = el('a', 'ss-btn', text); a.href = base + to; return a; };
  const row = el('div', '', '', 'display: flex; gap: 8px; flex-wrap: wrap');
  row.append(halt, reload, link('', 'Operate'), link('logbook', 'Logbook'), link('digital', 'Digital'), link('settings', 'Settings'));
  // back and forward load the page too
  window.addEventListener('popstate', () => location.reload());
  panel.append(el('h1', '', 'This page could not be shown', 'font-size: 20px'), el('div', 'ss-muted', message, 'font-size: 13px'), row, said);
  const main = el('main', 'page');
  main.append(panel);
  document.body.replaceChildren(main);
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = show_failure)]
    pub fn show(message: &str);
    #[wasm_bindgen(js_name = watch_failures)]
    pub fn watch();
}
