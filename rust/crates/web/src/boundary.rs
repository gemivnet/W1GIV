//! What is left when the app fails (web/src/components/Boundary.tsx): the reason, Halt TX and Reload.
//! A panic ends the WebAssembly program, so the panel and its buttons are plain JavaScript and need nothing from it.
//! Unlike React, where only the page's own part is replaced, the whole app is: nothing of it would still answer.
use wasm_bindgen::prelude::wasm_bindgen;

#[wasm_bindgen(inline_js = r#"
export function show_failure(message) {
  const el = (tag, cls, text, style) => { const e = document.createElement(tag); if (cls) e.className = cls; if (text) e.textContent = text; if (style) e.style.cssText = style; return e; };
  const panel = el('div', 'ss-panel', '', 'padding: 18px; display: flex; flex-direction: column; gap: 12px');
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
  const row = el('div', '', '', 'display: flex; gap: 8px; flex-wrap: wrap');
  row.append(halt, reload);
  panel.append(el('h1', '', 'This page could not be shown', 'font-size: 20px'), el('div', 'ss-muted', message, 'font-size: 13px'), row, said);
  const main = el('main', 'page');
  main.append(panel);
  document.body.replaceChildren(main);
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = show_failure)]
    pub fn show(message: &str);
}
