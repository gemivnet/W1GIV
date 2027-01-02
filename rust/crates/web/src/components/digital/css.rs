//! The Digital page's own layout rules (web/src/components/digital/css.ts): rendered as a <style> block while the page is open.
pub const DIGITAL_CSS: &str = r#"
.dg-bar { position: sticky; top: 0; z-index: 13; background: var(--ground); margin: calc(-1 * var(--page-y)) calc(-1 * var(--page-x)) -10px; padding: var(--page-y) var(--page-x); border-bottom: 1px solid var(--line); }
.dg-row { display: flex; gap: 8px; align-items: center; }
.dg-bar .ss-input { width: auto; }
.ss-btn.dg-halt { font-weight: 600; }
.dg-cols { display: flex; gap: 16px; flex-wrap: wrap; align-items: flex-start; }
.dg-main { flex: 1000 1 720px; min-width: 0; display: flex; flex-direction: column; gap: 0; }
.dg-side { flex: 1 1 320px; min-width: 280px; display: flex; flex-direction: column; gap: 16px; }
.dg-strip { position: sticky; top: var(--dg-bar, 51px); z-index: 12; background: var(--ground); padding: 8px 0 10px; }
.dg-strip-in { height: 66px; box-sizing: border-box; border-radius: var(--r-card); box-shadow: var(--shadow-card); padding: 0 14px; display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: center; gap: 14px; overflow: hidden; }
.dg-strip-btns { display: flex; gap: 8px; align-items: center; }
.dg-ell { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; }
.dg-steps { display: flex; gap: 10px; align-items: center; font-size: 11px; color: var(--muted); white-space: nowrap; }
.dg-steps span { display: inline-flex; gap: 4px; align-items: center; }
.dg-steps i { width: 9px; height: 9px; border-radius: 50%; border: 1.5px solid var(--line-strong); display: inline-block; }
.dg-steps .done i { background: var(--good-ink); border-color: var(--good-ink); } .dg-steps .done { color: var(--good-ink); }
.dg-steps .cur i { border-color: var(--accent-ink); background: var(--accent-soft); } .dg-steps .cur { color: var(--ink); font-weight: 600; }
.dg-list table { table-layout: fixed; }
/* the page scrolls itself to hold a row still (band_activity.rs): the browser must not do it too */
.dg-list { overflow-anchor: none; touch-action: pan-y pinch-zoom; }
/* one line a station, all the same height */
.dg-list tbody tr:not(.dg-head) { height: 36px; line-height: 20px; }
.dg-list td { padding: 0 8px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; } .dg-list th { padding: 6px 8px; }
.dg-list tr, .dg-card { scroll-margin: 150px 0 60px; }
.dg-list tr:focus-visible { outline-offset: -2px; }
/* one height with and without the chance chip: a row that grows moves the rows under a click */
.dg-list td > .ss-tag:not(.dg-armed) { height: 22px; }
.dg-list td:last-child { position: relative; overflow: visible; }
.dg-look { display: flex; align-items: center; justify-content: center; width: 26px; height: 26px; border-radius: var(--r-control, 6px); color: var(--muted); }
.dg-look:hover, .dg-look:focus-visible { color: var(--ink); background: color-mix(in srgb, var(--surface) 72%, transparent); }
.dg-chips { display: flex; flex-wrap: nowrap; gap: 4px; min-width: 0; overflow: hidden; }
.dg-chips .ss-tag { min-width: 0; flex: 0 1 auto; display: block; line-height: 22px; overflow: hidden; text-overflow: ellipsis; padding: 0 7px; font-size: 11.5px; }
.dg-armed { position: absolute; right: 6px; top: 50%; transform: translateY(-50%); z-index: 2; background: var(--warn-ink); color: var(--surface); font-weight: 600; box-shadow: var(--shadow-float); }
.ss-pop-box.dg-pop { left: auto; right: 0; top: 98px; width: 320px; min-width: 0; max-height: none; padding: 14px 16px; display: flex; flex-direction: column; gap: 10px; font-size: 13px; }
.dg-callers { height: 36px; display: flex; align-items: center; gap: 8px; padding: 0 14px; border-top: 1px solid var(--line); border-bottom: 1px solid var(--line); overflow-x: auto; overflow-y: hidden; scrollbar-width: none; }
.dg-callers > * { flex: 0 0 auto; }
.dg-callers.some { background: var(--bad-soft); }
.dg-caller { background: var(--row-you); color: var(--ink); border: 0; font: inherit; font-size: 12px; }
.dg-caller { position: relative; cursor: pointer; }
.dg-caller.gray { background: var(--sunken); color: var(--ink-2); }
.dg-caller[aria-disabled] { cursor: default; }
.dg-ago { display: inline-block; min-width: 68px; text-align: left; color: var(--muted); }
.dg-drop { position: absolute; inset: 0; display: grid; place-items: center; overflow: hidden; }
.dg-next { display: inline-flex; gap: 8px; align-items: center; font-size: 12.5px; padding-right: 8px; border-right: 1px solid var(--line); }
.dg-card { border-bottom: 1px solid var(--line); padding: 7px 10px; box-sizing: border-box; overflow: hidden; display: grid; grid-template-columns: minmax(0, 1fr) auto; column-gap: 8px; align-items: center; position: relative; }
.dg-chips .dg-odds { flex: none; font-weight: 600; }
.dg-card .dg-chips { margin-top: 3px; }
@media (max-width: 820px) {
  .app > .page { padding-bottom: 136px; }
  .app.with-call > .page { padding-bottom: calc(62dvh + 150px); }
  .side.open { padding-bottom: 132px; }
  .dg-bar { position: fixed; top: auto; bottom: 0; left: 0; right: 0; margin: 0; padding: 7px 10px calc(8px + env(safe-area-inset-bottom)); border-bottom: 0; border-top: 1px solid var(--line); z-index: 22; box-shadow: var(--shadow-float); }
  .dg-strip { top: 52px; padding: 6px 0 8px; margin-top: -8px; }
  .dg-strip-in { height: 118px; padding: 8px 12px; grid-template-columns: minmax(0, 1fr); grid-template-rows: minmax(0, 1fr) 40px; gap: 6px; }
  .dg-strip-btns .ss-btn { flex: 1; justify-content: center; }
  .dg-steps { gap: 6px; }
  .ss-pop-box.dg-pop { position: fixed; left: 12px; right: 12px; top: 120px; width: auto; max-height: calc(100vh - 270px); overflow-y: auto; }
  .dg-callers { height: 44px; }
  .page .dg-caller { min-height: 34px; }
  .dg-list tr, .dg-card { scroll-margin: 220px 0 150px; }
  .dg-side { min-width: 0; }
}
"#;
