// Which callsign the side panel shows (components/CallPanel.tsx), opened from any CallLink, the palette or a screen.
// No React here: tests import it.

export interface CallInfo {
  call: string;
  /** MHz, when the caller knows where the station is ("Work this station" fills it in). */
  freq?: number | string;
  /** FT8, SSB, CW... */
  mode?: string;
  /** Their grid as heard on the air, for the distance when the lookup has none. */
  grid?: string | null;
}
interface Open { info: CallInfo; from: HTMLElement | null }

let open: Open | null = null;
const subs = new Set<() => void>();
const tell = () => { for (const f of subs) f(); };

/** For useSyncExternalStore. */
export const callPanel = {
  subscribe: (f: () => void) => { subs.add(f); return () => { subs.delete(f); }; },
  get: () => open,
};

/**
 * The page moves when the panel opens or closes, so the second click of a double click could land on a row that was not
 * there for the first one, and on Digital a click on a row transmits. Clicks on the page are ignored for this long.
 * A Halt button always works.
 */
export const SETTLE_MS = 600;
let settling = 0;
export const isHalt = (el: { closest?: (s: string) => { textContent: string | null } | null } | null) => /\bhalt\b/i.test(el?.closest?.('button')?.textContent ?? '');
/** Window capture listener: true when this click must not reach the page. */
export function swallows(el: { closest?: (s: string) => unknown } | null, now = Date.now()): boolean {
  if (now >= settling) return false;
  if (!el?.closest?.('#main')) return false;
  return !isHalt(el as Parameters<typeof isHalt>[0]);
}
/** Call it whenever something that covered or moved the page goes away: the next moment's clicks were not meant for the page. */
export const settle = () => { settling = Date.now() + SETTLE_MS; };
/** The same for the keyboard: Enter or Space held down while a panel closes must not press whatever gets the focus. */
export function swallowsKey(e: { key: string; repeat: boolean; target: unknown }): boolean {
  if (e.key !== 'Enter' && e.key !== ' ') return false;
  const el = e.target as Parameters<typeof isHalt>[0] & { closest?: (s: string) => unknown } | null;
  if (!el?.closest?.('#main') || el.closest('input, textarea, select') || isHalt(el)) return false;
  return e.repeat || Date.now() < settling;
}

/** Open the panel on a call; `from` gets the keyboard focus back when it closes. */
export function openCall(info: CallInfo, from: HTMLElement | null = null): void {
  const call = info.call.trim().toUpperCase();
  if (!call) return;
  settle();
  open = { info: { ...info, call }, from: from ?? open?.from ?? null };
  tell();
}
export function closeCall(): void {
  if (!open) return;
  settle();
  open = null;
  tell();
}

interface LinkEvent { stopPropagation: () => void; preventDefault: () => void; metaKey?: boolean; ctrlKey?: boolean; shiftKey?: boolean; button?: number; currentTarget?: unknown }
/** A click on a call: it never reaches the row underneath; a plain one opens the panel, ctrl, shift or middle leave it a link to QRZ. */
export function callClick(e: LinkEvent, info: CallInfo): void {
  e.stopPropagation();
  if (e.metaKey || e.ctrlKey || e.shiftKey || (e.button ?? 0) !== 0) return;
  e.preventDefault();
  openCall(info, (e.currentTarget as HTMLElement | undefined) ?? null);
}

/** The log form on Operate, filled in: /?call=K9ZZA&freq=14.074&mode=FT8 (freq in MHz). */
export function workUrl(i: CallInfo): string {
  const q = new URLSearchParams({ call: i.call.trim().toUpperCase() });
  if (i.freq) q.set('freq', String(i.freq));
  if (i.mode) q.set('mode', i.mode.toUpperCase());
  if (i.grid) q.set('grid', i.grid);
  return `/?${q}`;
}
export const logbookUrl = (call: string) => `/logbook?q=${encodeURIComponent(call)}`;

/** Whether what was typed could be a callsign: letters and a digit, at least three characters. */
export const looksLikeCall = (s: string) => /^[A-Z0-9/]{3,15}$/i.test(s.trim()) && /\d/.test(s) && /[A-Z].*[A-Z]|[A-Z]\d|\d[A-Z]/i.test(s);

// ── what a call would be good for ──
const STATES = new Set('AL AK AZ AR CA CO CT DE FL GA HI ID IL IN IA KS KY LA ME MD MA MI MN MS MO MT NE NV NH NJ NM NY NC ND OH OK OR PA RI SC SD TN TX UT VT VA WA WV WI WY'.split(' '));
export interface AwardsLike {
  dxcc: { entities: { dxcc: string; country: string; confirmed: boolean; bands: string[] }[] };
  was: { states: { state: string; confirmed: boolean }[] };
}
export interface Need { text: string; tone: 'new' | 'unconfirmed' | 'none' }
const bandName = (b: string) => b.toLowerCase();

/** What a contact with this station would add to DXCC and WAS, from the log's award counts. Null: its country is unknown. */
export function needsFor(a: AwardsLike, s: { dxcc?: number; entity?: string; state?: string; band?: string }): Need[] | null {
  if (!s.dxcc && !s.entity) return null;
  if (s.band?.toUpperCase() === '60M') return [{ text: 'A 60m contact counts for no DXCC or state award', tone: 'none' }];
  const out: Need[] = [];
  const e = a.dxcc.entities.find((x) => (s.dxcc ? Number(x.dxcc) === s.dxcc : x.country.toUpperCase() === s.entity!.toUpperCase()));
  const name = s.entity ?? e?.country ?? 'This country';
  if (!e) out.push({ text: `New country: ${name}`, tone: 'new' });
  else {
    if (!e.confirmed) out.push({ text: `${name} worked, not confirmed yet`, tone: 'unconfirmed' });
    if (s.band && !e.bands.some((b) => b.toUpperCase() === s.band!.toUpperCase())) out.push({ text: `${name} is new on ${bandName(s.band)}`, tone: 'new' });
  }
  const st = s.state?.trim().toUpperCase();
  if (st && STATES.has(st) && [291, 6, 110].includes(s.dxcc ?? 0)) {
    const w = a.was.states.find((x) => x.state === st);
    if (!w) out.push({ text: `New state: ${st}`, tone: 'new' });
    else if (!w.confirmed) out.push({ text: `${st} worked, not confirmed yet`, tone: 'unconfirmed' });
  }
  return out.length ? out : [{ text: 'Nothing new for DXCC or WAS', tone: 'none' }];
}

// ── recent calls, this browser ──
const RECENT = 'w1giv-recent-calls';
export function recentCalls(): string[] {
  try { const l = JSON.parse(localStorage.getItem(RECENT) ?? '[]') as unknown; return Array.isArray(l) ? l.filter((x): x is string => typeof x === 'string') : []; } catch { return []; }
}
export function rememberCall(call: string): void {
  try { localStorage.setItem(RECENT, JSON.stringify([call, ...recentCalls().filter((c) => c !== call)].slice(0, 8))); } catch { /* storage off */ }
}
