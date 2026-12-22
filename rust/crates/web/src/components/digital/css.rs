//! The Digital page's own layout rules (web/src/components/digital/css.ts): rendered as a <style> block while the page is open.
pub const DIGITAL_CSS: &str = r#"
.dg-bar { position: sticky; top: 0; z-index: 13; background: #fff; margin: -8px -28px -10px; padding: 8px 28px; border-bottom: 1px solid var(--line); }
.dg-row { display: flex; gap: 8px; align-items: center; }
.dg-bar .inp { width: auto; }
.dg-halt { background: #B0001A; border-color: #B0001A; color: #fff; font-weight: 600; }
.dg-halt:hover { background: #8E0015; color: #fff; }
.dg-cols { display: flex; gap: 16px; flex-wrap: wrap; align-items: flex-start; }
.dg-main { flex: 1000 1 720px; min-width: 0; display: flex; flex-direction: column; gap: 0; }
.dg-side { flex: 1 1 320px; min-width: 280px; display: flex; flex-direction: column; gap: 16px; }
.dg-strip { position: sticky; top: var(--dg-bar, 51px); z-index: 12; background: #fff; padding: 8px 0 10px; }
.dg-strip-in { height: 66px; box-sizing: border-box; border: 1px solid var(--line); border-radius: 12px; padding: 0 14px; display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: center; gap: 14px; overflow: hidden; }
.dg-strip-btns { display: flex; gap: 8px; align-items: center; }
.dg-ell { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; }
.dg-steps { display: flex; gap: 10px; align-items: center; font-size: 11px; color: var(--muted); white-space: nowrap; }
.dg-steps span { display: inline-flex; gap: 4px; align-items: center; }
.dg-steps i { width: 9px; height: 9px; border-radius: 50%; border: 1.5px solid #B5B5BC; display: inline-block; }
.dg-steps .done i { background: #1E6B34; border-color: #1E6B34; } .dg-steps .done { color: #1E6B34; }
.dg-steps .cur i { border-color: var(--blue); background: #D6E8FB; } .dg-steps .cur { color: var(--ink); font-weight: 600; }
.dg-list table { table-layout: fixed; }
.dg-list td { padding: 6px 8px; overflow: hidden; text-overflow: ellipsis; } .dg-list th { padding: 6px 8px; }
.dg-list tr, .dg-card { scroll-margin: 150px 0 60px; }
.dg-list tr:focus-visible { outline-offset: -2px; }
.dg-list td:last-child { position: relative; overflow: visible; }
.dg-chips { display: flex; flex-wrap: wrap; gap: 4px; min-width: 0; }
.dg-chips .chip { min-width: 0; flex: 0 1 auto; display: block; line-height: 22px; overflow: hidden; text-overflow: ellipsis; padding: 0 7px; font-size: 11.5px; }
.dg-armed { position: absolute; right: 6px; top: 50%; transform: translateY(-50%); z-index: 2; height: 24px; background: #9A3D00; color: #fff; font-weight: 600; box-shadow: 0 2px 8px rgba(0,0,0,.2); }
.dg-pop { position: absolute; right: 0; top: 98px; z-index: 30; width: 320px; background: #fff; border: 1px solid var(--line); border-radius: 12px; box-shadow: 0 10px 30px rgba(0,0,0,.16); padding: 14px 16px; display: flex; flex-direction: column; gap: 10px; font-size: 13px; }
.dg-callers { height: 36px; display: flex; align-items: center; gap: 8px; padding: 0 14px; border-top: 1px solid var(--line2); border-bottom: 1px solid var(--line2); overflow-x: auto; overflow-y: hidden; scrollbar-width: none; }
.dg-callers > * { flex: 0 0 auto; }
.dg-callers.some { background: #FFF2F2; }
.dg-caller { background: #FAD4D4; border: 0; font: inherit; font-size: 12px; }
button.dg-caller { cursor: pointer; }
.dg-card { border-bottom: 1px solid var(--line2); padding: 7px 10px; display: grid; grid-template-columns: minmax(0, 1fr) auto; column-gap: 8px; align-items: center; position: relative; }
.dg-chips .dg-odds { flex: none; font-weight: 600; }
.dg-card .dg-chips { margin-top: 3px; }
@media (max-width: 820px) {
  .app > .page { padding-bottom: 136px; }
  .app.with-call > .page { padding-bottom: calc(62dvh + 150px); }
  .side.open { padding-bottom: 132px; }
  .dg-bar { position: fixed; top: auto; bottom: 0; left: 0; right: 0; margin: 0; padding: 7px 10px calc(8px + env(safe-area-inset-bottom)); border-bottom: 0; border-top: 1px solid var(--line); z-index: 22; box-shadow: 0 -4px 16px rgba(0,0,0,.07); }
  .dg-strip { top: 52px; padding: 6px 0 8px; margin-top: -8px; }
  .dg-strip-in { height: 118px; padding: 8px 12px; grid-template-columns: minmax(0, 1fr); grid-template-rows: minmax(0, 1fr) 40px; gap: 6px; }
  .dg-strip-btns .btn { flex: 1; justify-content: center; }
  .dg-steps { gap: 6px; }
  .dg-pop { position: fixed; left: 12px; right: 12px; top: 120px; width: auto; max-height: calc(100vh - 270px); overflow-y: auto; }
  .dg-callers { height: 44px; }
  .page button.dg-caller { min-height: 34px; }
  .dg-list tr, .dg-card { scroll-margin: 220px 0 150px; }
  .dg-side { min-width: 0; }
}
"#;
