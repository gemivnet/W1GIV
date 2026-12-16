// Page-view counting for w1giv.com. SPDX-License-Identifier: AGPL-3.0-only
//
// Google Analytics 4 loads only on the live host, and never when the visitor turned it off with the switch in the
// footer (kept in this browser only) or the browser sends Global Privacy Control. It counts page views and what
// Analytics measures by itself on the stream (scrolling, file downloads, clicks on links to other sites); no events
// of our own, no ads features, no Google signals. The W1GIV program itself sends nothing anywhere.

export const GA_ID = 'G-6RL13DFHJJ';
export const HOST = 'w1giv.com';
export const KEY = 'w1giv-analytics';

/** True when the tag may load, from the facts the browser gives. */
export function allowed({ hostname, gpc, stored }) {
  return hostname === HOST && gpc !== true && stored !== 'off';
}

function stored() {
  try { return localStorage.getItem(KEY); } catch (_) { return null; }
}

let loaded = false;

function load() {
  if (loaded) return;
  loaded = true;
  const s = document.createElement('script');
  s.async = true;
  s.src = 'https://www.googletagmanager.com/gtag/js?id=' + GA_ID;
  document.head.appendChild(s);
  window.dataLayer = window.dataLayer || [];
  window.gtag = function () { window.dataLayer.push(arguments); };
  window.gtag('js', new Date());
  window.gtag('config', GA_ID, { allow_google_signals: false, allow_ad_personalization_signals: false });
}

function footer() {
  const box = document.getElementById('optout');
  if (!box) return;
  const state = document.getElementById('optout-state');
  const btn = document.getElementById('optout-btn');
  const gpc = navigator.globalPrivacyControl === true;
  const live = location.hostname === HOST;
  const paint = () => {
    const off = stored() === 'off';
    state.textContent = gpc ? 'off (your browser sends Global Privacy Control)'
      : off ? 'off in this browser' : live ? 'on' : 'off (not the live site)';
    btn.textContent = off ? 'Turn on' : 'Turn off';
    btn.hidden = gpc;
    window['ga-disable-' + GA_ID] = gpc || off;
  };
  btn.addEventListener('click', () => {
    try {
      if (stored() === 'off') localStorage.removeItem(KEY);
      else localStorage.setItem(KEY, 'off');
    } catch (_) { /* storage blocked: nothing to remember */ }
    if (allowed({ hostname: location.hostname, gpc: navigator.globalPrivacyControl, stored: stored() })) load();
    paint();
  });
  box.hidden = false;
  paint();
}

if (typeof window !== 'undefined' && typeof document !== 'undefined') {
  if (allowed({ hostname: location.hostname, gpc: navigator.globalPrivacyControl, stored: stored() })) load();
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', footer);
  else footer();
}
