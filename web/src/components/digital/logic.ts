// What the Digital page decides from WSJT-X's data, kept free of React so it can be tested: which rows can be answered
// and how, who we are in a contact with, where that contact stands, and which chips a row shows.
import { opensQso, periodStart, NEEDED_LABEL, type WDecode, type WInstance, type WsjtxReply } from '../../api/wsjtx';
import type { CallAdvice, Hears, QsoStrip } from '../../api/digital';

/** A call without the brackets WSJT-X puts round a hashed one. */
export const bare = (s: string | null | undefined) => (s ?? '').replace(/[<>]/g, '').trim().toUpperCase();
const wordsOf = (msg: string) => msg.trim().toUpperCase().replace(/[<>]/g, '').split(/\s+/);

/** The CQ to send as free text: 13 characters is all it holds, so a longer call goes without its grid rather than with half of it. */
export function cqText(call: string | undefined, grid = ''): string {
  if (!call) return '';
  const full = `CQ ${call} ${grid.slice(0, 4)}`.trim();
  return full.length <= 13 ? full : `CQ ${call}`;
}

/**
 * A random (the operator, 2026-12-17: "dont allow a tailer of me to call me if I dont know their grid and also don't let
 * me tail people i dont know their grid"): no grid known for the station, so its call to us, its CQ and its RR73 or 73 to
 * someone else are not listed. The station being worked always is.
 */
export const unknownCaller = (d: WDecode, dxCall: string | undefined) => !!d.noGrid && bare(d.call) !== bare(dxCall)
  && (d.toMe || d.cq || /^(RR73|73)$/.test(wordsOf(d.message).at(-1) ?? ''));
/** Worked this call on this band already (in any mode), from where it is now: a new grid or a POTA activation is not.
 *  An unknown band ('') says nothing. */
export const workedHere = (d: WDecode) => !!d.call && d.band !== '' && !d.moved && (d.needed === null || d.needed === 'mode');
/**
 * What a row is worth, the owner's choice (2026-12-15: rows coloured by worth and sorted by it): to you; must (a new
 * DXCC, CQ zone or state, or a grid being looked for); worth (an unconfirmed one, or a good chance); plain; skip (worked
 * on this band, a CQ for others, a long shot); busy (a station in a contact with someone else: nothing to click).
 * The server's tier when there is one, else what the page knows itself.
 */
export type RowTier = 'you' | 'must' | 'worth' | 'plain' | 'skip' | 'busy';
export function rowTier(d: WDecode, action: RowAction | null, a: CallAdvice | undefined): RowTier {
  if (d.toMe) return 'you';
  if (workedHere(d) || d.notForMe) return 'skip';
  if (!action) return 'busy';
  return a?.tier ?? (d.needed === 'entity' ? 'must' : 'plain');
}
/** Sort order inside a period: what is for him first, then by worth. */
export const TIER_RANK: Record<RowTier, number> = { you: 0, must: 1, worth: 2, plain: 3, skip: 4, busy: 5 };
/** Row colours: to you light red, a tail-end light purple (the owner, 2026-12-15: not blue like a CQ), must blue, worth a
 *  try light green, skip grey; the others alternate by period. */
export const TAIL_COLOR = 'var(--row-tail)';
export function rowColor(t: RowTier, period: number, tail = false): string | undefined {
  if (t === 'you') return 'var(--row-you)';
  if (tail && t !== 'skip' && t !== 'busy') return TAIL_COLOR;
  if (t === 'must') return 'var(--row-must)';
  if (t === 'worth') return 'var(--row-worth)';
  if (t === 'skip') return 'var(--row-skip)';
  return period % 2 ? 'var(--row-alt)' : undefined;
}

/**
 * Who each station is working now: its latest report, R-report or grid to another call ("K1XYZ K9ABC -05"), unless it
 * called CQ again after that.
 */
export function workingMap(decodes: WDecode[], now: number): Map<string, { other: string; t: number }> {
  const out = new Map<string, { other: string; t: number }>();
  for (const { d, t } of decodes.map((d) => ({ d, t: periodStart(d.utc, now) })).sort((a, b) => a.t - b.t)) {
    const w = wordsOf(d.message);
    if (w[0] === 'CQ') { const from = d.call?.toUpperCase(); if (from) out.delete(from); continue; }
    if (w.length < 3) continue;
    const last = w[w.length - 1]!;
    if (last === 'RR73' || !(/^R?[+-]\d{2}$/.test(last) || /^[A-R]{2}\d{2}$/.test(last))) continue;
    out.set(w[1]!, { other: w[0]!, t });
  }
  return out;
}

export interface RowCtx {
  now: number; me: string; online: boolean;
  working: Map<string, { other: string; t: number }>;
  /** The newest decode number of each call. */
  latest: Map<string, number>;
  /** The station of a contact that has stalled: its R-report or RR73 can pick the contact back up. */
  stalled: string | null;
  /** When each call was last logged here (ms): a message from before that is finished business. */
  logged: Map<string, number>;
  /** When we last sent each call something (ms), and who our transmissions go to now. */
  sentTo: Map<string, number>; on: string | null;
}
/** When we last sent each call something, and who our transmissions go to now. */
function sentTo(inst: WInstance): { sentTo: Map<string, number>; on: string | null } {
  const sent = inst.sent ?? [], to = (m: string) => bare(wordsOf(m)[0] ?? ''), st = inst.status;
  const going = st?.txEnabled && st.dxCall && !/^CQ\b/.test(st.txMessage.trim().toUpperCase());
  // asked of WSJT-X since our last transmission began: its message still says the one before
  const asked = st?.txEnabled && inst.asked?.call && !(Date.parse(inst.asked.at) <= Date.parse(sent.at(-1)?.at ?? '')) ? bare(inst.asked.call) : null;
  return { sentTo: new Map(sent.map((s) => [to(s.message), Date.parse(s.at ?? '')])), on: asked ? asked : going ? bare(st.dxCall) : sent.length ? to(sent.at(-1)!.message) : null };
}
/**
 * Their R-report came after we went on to somebody else or to CQ: they still wait for our RR73 (2027-01-02). `at`: when
 * their period began, so one decoded late is not taken for a new one; the page is told of 8 transmissions, 2 min of FT4.
 */
const stillAsks = (call: string, last: string, at: number, now: number, s: { sentTo: Map<string, number>; on: string | null }): boolean =>
  /^R[+-]\d{2}$/.test(last) && now - at < 100_000 && s.on !== null && s.on !== call && (s.sentTo.get(call) ?? -Infinity) < at;
export function rowCtx(inst: WInstance, now: number, stalled: string | null): RowCtx {
  const latest = new Map<string, number>();
  for (const d of inst.decodes) if (d.call && d.isNew !== false) latest.set(bare(d.call), Math.max(d.seq, latest.get(bare(d.call)) ?? 0));
  return { ...sentTo(inst), now, me: bare(inst.status?.deCall), online: inst.online, working: workingMap(inst.decodes, now), latest, stalled, logged: new Map([...inst.logged].reverse().filter((l) => l.id).map((l) => [bare(l.call), Date.parse(l.at)])) };
}

/** The station a CQ caller has started working since ("→ working K1XYZ"), or null. */
export function workingNow(d: WDecode, c: RowCtx): string | null {
  if (!d.cq || !d.call) return null;
  const x = c.working.get(bare(d.call));
  return x && x.t > periodStart(d.utc, c.now) && x.other !== c.me ? x.other : null;
}

/**
 * answer: a CQ, or a call to us. tail: they just finished with someone else. rescue: their late message, when ours
 * stalled. queue: a CQ caller now working someone else: called once they are free.
 */
export type RowAction = 'answer' | 'tail' | 'rescue' | 'queue';
/** How old a message may be and still be answered: one WSJT-X sent again after a restart goes stale sooner. */
const MAX_AGE = 600_000, MAX_AGE_REPLAYED = 120_000;

/**
 * What a click on a row does, or null for nothing. A late R-report, RR73 or 73 to us answers nothing (it would key the
 * radio for nothing) unless our contact with that station has stalled.
 */
export function rowAction(d: WDecode, c: RowCtx): RowAction | null {
  if (!d.call || d.notForMe || d.wspr || !c.online) return null;
  if (c.now - periodStart(d.utc, c.now) > (d.isNew === false ? MAX_AGE_REPLAYED : MAX_AGE)) return null;
  if (d.cq) return workingNow(d, c) ? 'queue' : 'answer';
  const w = wordsOf(d.message), last = w[w.length - 1]!, call = bare(d.call);
  if (d.toMe) {
    const loggedAt = c.logged.get(call) ?? -Infinity;
    if (loggedAt >= Date.parse(d.at)) return null;
    // in the log, and they still ask: our last message did not reach them
    if (loggedAt > c.now - MAX_AGE && d.isNew !== false && c.latest.get(call) === d.seq && /^(R[+-]\d{2}|RR73|RRR)$/.test(last)) return 'rescue';
    if (opensQso(d.message)) return 'answer';
    if (c.stalled === call && d.isNew !== false && /^(R[+-]\d{2}|RR73|RRR)$/.test(last)) return 'rescue';
    return d.isNew !== false && c.latest.get(call) === d.seq && stillAsks(call, last, periodStart(d.utc, c.now), c.now, c) ? 'answer' : null;
  }
  // someone else's contact ending: the station that sent RR73 or 73 is free next, if that is the last we heard of it
  if (d.isNew !== false && w.length === 3 && /^(RR73|73)$/.test(last) && !workedHere(d) && c.latest.get(call) === d.seq
    && c.now - periodStart(d.utc, c.now) < 75_000) {
    const x = c.working.get(call);
    return x && x.t > periodStart(d.utc, c.now) ? null : 'tail';
  }
  return null;
}

/** The station we are in a contact with right now (calling it counts), so a click on another one would drop it. */
export function busyWith(inst: WInstance | undefined, qso: QsoStrip | null, now = Date.now()): string | null {
  const st = inst?.status;
  if (st && (st.txEnabled || st.transmitting) && st.dxCall && !/^CQ\b/.test(st.txMessage.trim().toUpperCase())) return bare(st.dxCall);
  // WSJT-X's Tx message is the last one sent, so after a CQ it still says CQ when the server has switched to a station
  // whose report just came in: Enable Tx on for them means the rest of that contact goes out next (2026-12-15)
  const dx = bare(st?.dxCall ?? ''), P = (inst?.periodS ?? 15) * 1000;
  if (st?.txEnabled && dx && inst!.decodes.some((d) => d.toMe && d.isNew !== false && bare(d.call ?? '') === dx
    && now - periodStart(d.utc, now) < 3 * P && /^R?[+-]\d{2}$/.test(wordsOf(d.message).at(-1) ?? ''))) return dx;
  // TX paused between our last call and their answer: the contact is still on
  if (qso && (qso.stage === 'answered' || qso.stage === 'reports' || qso.stage === 'rogers')) return bare(qso.call);
  return null;
}

/**
 * A contact we ended with RR73 that they may not have: until their next turn has gone by, or while they keep sending
 * their R-report (N6YYZ, 2026-12-10). `again` is that message, when they sent one.
 */
export function unfinished(inst: WInstance, now: number): { call: string; again: WDecode | null; movedOn: boolean } | null {
  const me = bare(inst.status?.deCall ?? ''), P = (inst.periodS ?? 15) * 1000, sent = inst.sent ?? [];
  let i = sent.length - 1;
  while (i >= 0 && !/ (RR73|RRR)$/.test(sent[i]!.message.trim().toUpperCase())) i--;
  const last = sent[i];
  if (!last || !me) return null;
  const call = bare(wordsOf(last.message)[0]!), slot = Math.floor(Date.parse(last.at ?? '') / P) * P;
  const movedOn = sent.slice(i + 1).some((x) => bare(wordsOf(x.message)[0]!) !== call);
  const heard = inst.decodes.filter((d) => d.isNew !== false && bare(d.call ?? '') === call && periodStart(d.utc, now) > slot);
  const d = heard.at(-1);
  if (d) return d.toMe && /^R[+-]\d{2}$/.test(wordsOf(d.message).at(-1) ?? '') && now - periodStart(d.utc, now) < 180_000 ? { call, again: d, movedOn } : null;
  return now < slot + 2 * P && !movedOn ? { call, again: null, movedOn } : null;
}

/**
 * New or unconfirmed for an award: by the server's reasons, the same the row's labels say, when it has them. A grid
 * confirmed on another band but not this one counts only for the last step, "Plus unconfirmed grids on this band".
 */
function needs(d: WDecode, f: Pick<Filters, 'looking'>, o: { inst: WInstance; awards: WsjtxReply['awards']; advice: { calls: Record<string, CallAdvice> } | null }): boolean {
  const a = d.call ? o.advice?.calls[d.call] : undefined;
  if (a) return a.why.some((w) => w.kind !== 'call' && w.kind !== 'entity-band' && !w.weak && (w.kind !== 'grid-band-confirm' || f.looking === 'gridconfirm'));
  return d.needed === 'entity' || awardChips(d, o.inst.who?.[d.call ?? '']?.state, o.awards).length > 0;
}
/** A new country, zone or state, however weak. */
const rare = (d: WDecode, o: { advice: { calls: Record<string, CallAdvice> } | null }) => { const a = d.call ? o.advice?.calls[d.call] : undefined; return a ? a.why.some((w) => w.big) : d.needed === 'entity'; };
/**
 * The band activity filters (2026-12-15, three in place of seven): callable only (CQs not worked, calls to him,
 * tail-ends and pick-ups); what he is looking for, each step including the one before; and hide long shots.
 */
export type Looking = 'any' | 'award' | 'grid' | 'gridband' | 'gridconfirm';
export interface Filters { cqOnly: boolean; looking: Looking; longShots: boolean; /** Hide other contacts' 73 and RR73 (tail-ending). */ hideTail: boolean }
/** Without a chance yet, a station copied weaker than this is a long shot: most of those did not answer him. */
export const LONG_SHOT_SNR = -17, LONG_SHOT_PCT = 25;
/** A filter that picks out something new is on. */
export const seeking = (f: Pick<Filters, 'looking'>) => f.looking !== 'any';
/** The same, as the server's advice takes it. */
export const suggestOnly = (f: Pick<Filters, 'looking'>) => f.looking === 'any' ? '' : f.looking === 'award' ? 'award' : `award,${f.looking}`;
/** Each step of Looking for includes the ones before it. */
const atLeast = (f: Pick<Filters, 'looking'>, l: Looking) => LOOKING.indexOf(f.looking) >= LOOKING.indexOf(l);
/** The grid a station would add, by what he is looking for. */
export function newGrid(a: CallAdvice | undefined, f: Pick<Filters, 'looking'>): string | null {
  const g = a?.grid;
  return g && (atLeast(f, 'grid') && g.have === 'no' || atLeast(f, 'gridband') && g.have === 'other-band') ? g.g : null;
}
export const FILTER_KEYS: Record<keyof Filters, string> = { cqOnly: 'digital.cqOnly', looking: 'digital.looking', longShots: 'digital.longShots', hideTail: 'digital.hideTail' };
const LOOKING: Looking[] = ['any', 'award', 'grid', 'gridband', 'gridconfirm'];
/**
 * Remembered in this browser, so leaving the page and coming back keeps them. The seven filters before 2026-12-15 are
 * read once into the three: the widest "new" box he had ticked, and long shots hidden unless his slider was at "any".
 */
export function storedFilters(get: (k: string) => string | null = (k) => localStorage.getItem(k)): Filters {
  const l = get(FILTER_KEYS.looking) as Looking | null, ls = get(FILTER_KEYS.longShots), old = get('digital.minSnr');
  const looking = l && LOOKING.includes(l) ? l : get('digital.gridBand') === '1' ? 'gridband' : get('digital.gridOnly') === '1' ? 'grid' : get('digital.needOnly') === '1' ? 'award' : 'any';
  return { cqOnly: get(FILTER_KEYS.cqOnly) === '1', looking, longShots: ls !== null ? ls === '1' : !(old !== null && Number(old) <= -25), hideTail: get(FILTER_KEYS.hideTail) === '1' };
}
/** A station unlikely to answer: a chance under 25%, or with none yet, copied weaker than -17. */
export function longShot(d: WDecode, a: CallAdvice | undefined): boolean {
  return a?.chance ? a.chance.pct < LONG_SHOT_PCT : d.snr < LONG_SHOT_SNR;
}
/** Whether the band activity filters let a row through. `action`: what a click on it does, when known. */
export function passes(d: WDecode, f: Filters, o: { inst: WInstance; awards: WsjtxReply['awards']; advice: { calls: Record<string, CallAdvice> } | null; action?: RowAction | null }): boolean {
  const a = d.call ? o.advice?.calls[d.call] : undefined;
  if (d.toMe) return true;
  // someone else's 73 or RR73 shows only once the station has sent its own grid on the air (the owner, 2026-12-15:
  // "i dont even want to see 73s unless i have a confirmed CQ grid"); the station being called still shows
  // with Hide tailing on (2026-12-15), none of them
  if (/^(RR73|73)$/.test(wordsOf(d.message).at(-1) ?? '') && (!a?.grid || f.hideTail) && !(d.call && bare(d.call) === bare(o.inst.status?.dxCall))) return false;
  return (
    (!f.longShots || !longShot(d, a) || !!d.wspr || rare(d, o) || (!!d.call && bare(d.call) === bare(o.inst.status?.dxCall)))
    && (!f.cqOnly || (d.cq && !workedHere(d) && !d.notForMe) || o.action === 'tail' || o.action === 'rescue')
    && (!seeking(f) || needs(d, f, o) || !!newGrid(a, f)));
}

type Kind = 'call' | 'report' | 'rreport' | 'rr73' | '73';
function kindOf(msg: string): Kind {
  const last = wordsOf(msg).at(-1) ?? '';
  return /^R[+-]\d{2}$/.test(last) ? 'rreport' : /^[+-]\d{2}$/.test(last) ? 'report' : last === 'RR73' || last === 'RRR' ? 'rr73' : last === '73' ? '73' : 'call';
}
/** Steps done once our message of this kind has gone out. */
const DONE: Record<Kind, number> = { call: 1, report: 2, rreport: 3, rr73: 4, '73': 5 };
const SENDING: Record<Kind, string> = { call: 'Calling', report: 'Sending your report', rreport: 'Sending your report back', rr73: 'Sending RR73', '73': 'Sending 73' };
const WAITING: Record<Kind, string> = { call: 'Waiting for their answer', report: 'Waiting for their R-report', rreport: 'Waiting for their RR73', rr73: 'Waiting for their 73', '73': 'All done' };
const THEN: Record<Kind, string> = { call: 'Then your report goes back', report: 'Then RR73', rreport: 'Then 73, and it is logged', rr73: 'WSJT-X logs it', '73': 'WSJT-X logs it' };

/** Where the contact stands from WSJT-X's own status, for when the server's advice has not said (or is not there). */
export function localQso(inst: WInstance, triesLimit: number, now: number, first = triesLimit): QsoStrip | null {
  const st = inst.status;
  if (!st || !inst.online) return null;
  const on = st.txEnabled || st.transmitting;
  const msg = st.txMessage.trim().toUpperCase();
  const base = { instance: inst.id, tries: 0, triesLimit, sinceMs: now, hears: null, rescue: null, canLog: false };
  if (on && /^CQ\b/.test(msg)) return { ...base, call: '', stage: 'cq', step: 0, now: st.transmitting ? 'Calling CQ' : 'Listening for answers to your CQ', next: 'The first station to answer gets a report by itself' };
  const call = bare(st.dxCall);
  if (!call) return null;
  const sentTo = (inst.sent ?? []).filter((x) => wordsOf(x.message)[0] === call);
  const lastSent = sentTo.at(-1);
  const theirs = [...inst.decodes].reverse().find((d) => d.toMe && d.isNew !== false && bare(d.call) === call && (!inst.band || d.band === inst.band));
  const at = (s?: string) => (s ? Date.parse(s) : NaN);
  const age = (s?: string) => { const a = now - at(s); return Number.isFinite(a) ? a : Infinity; };
  const heard = !!theirs && age(theirs.at) < 600_000;
  const tries = inst.tries && bare(inst.tries.call) === call ? inst.tries.n : 0;
  const pMs = (inst.periodS ?? 15) * 1000;
  if (on) {
    if (wordsOf(msg)[0] !== call) return null;
    const k = kindOf(msg), sent = lastSent?.message.trim().toUpperCase() === msg;
    const stage = k === 'call' ? 'calling' : k === 'report' ? 'answered' : k === 'rreport' ? 'reports' : 'rogers';
    return { ...base, triesLimit: k === 'call' ? first : triesLimit, call, tries, stage, step: sent && !st.transmitting ? DONE[k] : DONE[k] - 1,
      now: st.transmitting ? SENDING[k] : sent ? WAITING[k] : `${SENDING[k]} in the next period`, next: THEN[k] };
  }
  if (!lastSent || age(lastSent.at) > 600_000) return null;
  if (inst.logged.some((l) => bare(l.call) === call && age(l.at) < 600_000)) return null;
  const k = kindOf(lastSent.message);
  const quiet = Math.min(age(lastSent.at), theirs ? age(theirs.at) : Infinity);
  if (k === '73' || (theirs && kindOf(theirs.message) === '73')) return null;
  // they came back after our last transmission and nothing is set to answer them: that is the moment to pick it up
  // (a moment first, in case WSJT-X or the server answers by itself)
  const back = heard && at(theirs!.at) > at(lastSent.at) + 1000 && age(theirs!.at) > 1200 && k !== 'call';
  // they went to someone else: the notice says so, and there is no contact left to show
  if (k === 'call' && inst.notice && age(inst.notice.at) < 60_000 && inst.notice.text.startsWith(`${call} is working`)) return null;
  if (!back && quiet < 2.4 * pMs) return { ...base, call, tries, stage: k === 'call' ? 'calling' : 'reports', step: DONE[k], now: WAITING[k], next: inst.tries?.stopped ? 'TX is off. It comes back on by itself if they answer' : 'TX is off' };
  if (!heard) return null; // a call nobody answered: that is a failed try, not a stalled contact
  return { ...base, call, tries, stage: 'stalled', step: Math.max(DONE[k], DONE[kindOf(theirs!.message)]), now: back && age(theirs!.at) < 90_000 ? `${call} came back` : `${call} went quiet`, next: `Their last message: ${theirs!.message}`,
    rescue: { seq: theirs!.seq, message: theirs!.message } };
}

/** The strip to show: the server's when it is about the same contact, else what WSJT-X's status says now. */
export function pickQso(local: QsoStrip | null, advice: QsoStrip | null | undefined): QsoStrip | null {
  if (!local) return advice ?? null;
  if (!advice || bare(advice.call) !== bare(local.call) || (advice.stage === 'cq') !== (local.stage === 'cq')) return local;
  return advice;
}

/** Stations calling us that are still waiting: not the one we are working, not one logged since it called. */
export function waitingCallers(inst: WInstance, busy: string | null, maxMs = 600_000, now = Date.now()) {
  const s = sentTo(inst);
  return (inst.callers ?? []).filter((c) => bare(c.call) !== busy
    && (!/\s(R[+-]\d{2}|RR73|RRR|73)$/.test(c.message.trim()) || stillAsks(bare(c.call), wordsOf(c.message).at(-1) ?? '', periodStart(c.utc, now), now, s)) && now - Date.parse(c.at) < maxMs
    && !inst.logged.some((l) => bare(l.call) === bare(c.call) && l.at >= c.at));
}
/** The caller's newest message a click can answer: on this band only (a decode kept from another band is not it). */
export const callerDecode = (inst: WInstance, call: string, c: RowCtx): WDecode | undefined =>
  inst.band ? [...inst.decodes].reverse().find((x) => x.call === call && x.toMe && x.isNew !== false && x.band === inst.band && (!inst.bandSince || x.at >= inst.bandSince) && rowAction(x, c)) : undefined;

// ── chips ──
export interface RowChip { text: string; cls: string; title?: string; color?: string; bg?: string }

/** Evidence that a station itself can hear us. Receivers near it are no better than chance (measured), so they do not count. */
export const canHear = (h: Hears | null | undefined): boolean => h?.kind === 'them' || h?.kind === 'neighbor';

const WHY_SHORT: Record<CallAdvice['why'][number]['kind'], string> = { entity: 'New DXCC', 'entity-band': 'New DXCC on this band', 'entity-confirm': 'Unconfirmed DXCC', state: 'New state', 'state-confirm': 'Unconfirmed state', grid: 'New grid', 'grid-confirm': 'Unconfirmed grid', 'grid-band-confirm': 'Unconfirmed grid on this band', zone: 'New CQ zone', call: 'Never contacted' };

/**
 * Award flags from the page's own data: the DXCC entity or US state never worked ("New DXCC", "New state: OH", blue), or
 * worked but not yet confirmed on both LoTW and QRZ ("Unconfirmed DXCC", "Unconfirmed state: OH"): the server's
 * reasons, which name what is missing, take over within seconds. Confirmed ones show nothing.
 */
export function awardChips(d: WDecode, state: string | undefined, a: WsjtxReply['awards']): RowChip[] {
  if (!a || !d.call) return [];
  const out: RowChip[] = [];
  if (d.dxcc) {
    const k = String(d.dxcc);
    if (!a.dxcc.worked.includes(k)) out.push({ text: 'New DXCC', cls: 'ss-tag ss-info', title: 'A DXCC entity you have never worked' });
    else if (!a.dxcc.confirmed.includes(k)) out.push({ text: 'Unconfirmed DXCC', cls: 'ss-tag ss-warn', title: 'Worked, but not yet confirmed on both LoTW and QRZ' });
  }
  if (state) {
    if (!a.states.worked.includes(state)) out.push({ text: `New state: ${state}`, cls: 'ss-tag ss-info', title: `Worked All States: ${state} never worked` });
    else if (!a.states.confirmed.includes(state)) out.push({ text: `Unconfirmed state: ${state}`, cls: 'ss-tag ss-warn', title: `Worked All States: ${state} worked, not yet confirmed on both LoTW and QRZ` });
  }
  return out;
}

/** Which award a row names first, the owner's order: new DXCC, CQ zone, state, grid, then the rest as they come. */
const labelRank = (t: string) => { const i = [/^New DXCC(?! on )/, /^New CQ zone/, /^New state/, /^New grid/].findIndex((r) => r.test(t)); return i < 0 ? 4 : i; };

/** "CQ DX only", "CQ AS only": a CQ for others, said on the chip. */
const forOthers = (d: WDecode) => { const w = wordsOf(d.message); return w[0] === 'CQ' && w.length > 2 ? `CQ ${w[1]} only` : 'Not for you'; };

/**
 * The chips of a row, two at most (the owner's choice, 2026-12-15): one reason, and the chance of an answer; everything
 * else is in the tooltip. Only a station's newest row carries them, and a row nobody can click (a station in a contact
 * with someone else) carries none. The reason, first that applies: who a CQ caller is working now, a CQ for others,
 * already contacted, the top award (with "no LoTW" when they never upload, as a contact then confirms on LoTW
 * nothing), else nothing.
 */
export function rowChips(d: WDecode, o: { action: RowAction | null; working: string | null; state?: string; awards: WsjtxReply['awards']; advice?: CallAdvice; /** A grid being looked for. */ grid?: string | null; /** This is the station's newest row. */ newest?: boolean }): { chips: RowChip[]; title: string } {
  const a = o.advice, worked = workedHere(d) && !d.toMe, more: string[] = [];
  const awards = awardChips(d, o.state, o.awards);
  // the server's word when there is one, even when it is "nothing"
  const tagged: RowChip[] = a
    ? a.why.filter((w) => w.kind !== 'call').map((w) => ({ text: w.short ?? WHY_SHORT[w.kind], cls: w.big ? 'ss-tag ss-info' : w.weak || w.kind === 'entity-band' ? 'ss-tag' : 'ss-tag ss-warn', title: w.text, ...(w.weak ? { color: 'var(--muted)' } : {}) }))
    : [...(d.needed === 'entity' && !awards.some((x) => x.text === 'New DXCC') ? [{ text: NEEDED_LABEL.entity, cls: 'ss-tag ss-info' }] : []), ...awards];
  if (o.grid && !worked) {
    for (let i = tagged.length; i--;) if (tagged[i]!.text.startsWith('New grid')) tagged.splice(i, 1);
    tagged.push({ text: `New grid${a?.grid?.have === 'other-band' && d.band ? ` ${d.band.toLowerCase()}` : ''}: ${o.grid}`, cls: 'ss-tag ss-info', title: a?.grid?.have === 'other-band' ? `Grid ${o.grid}: contacted on other bands, not on this one` : `Grid ${o.grid}: never contacted` });
  }
  tagged.sort((x, y) => labelRank(x.text) - labelRank(y.text));
  // the tooltip: all there is to say
  const old = a?.lotw && Date.now() - Date.parse(a.lotw.last) > 365 * 86400_000;
  if (a?.lotw !== undefined) more.push(a.lotw === null ? 'Not on the list of LoTW users: a contact is unlikely to be confirmed there' : old ? `Last sent anything to LoTW on ${a.lotw.last}` : `Uses LoTW, last upload ${a.lotw.last}`);
  if (a?.hears) more.push(a.hears.text[0]!.toUpperCase() + a.hears.text.slice(1));
  if (a?.missed) more.push(`Your calls on this band in the last day that got no contact: ${a.missed}`);
  if (a?.worked) more.push(`Contacted ${a.worked.n} time${a.worked.n === 1 ? '' : 's'}, last ${a.worked.last.slice(0, 10)}${a.worked.bands.length ? ` (${a.worked.bands.join(', ').toLowerCase()})` : ''}`);
  else if (a && !worked) more.push('Never contacted');
  const reason: RowChip | null = o.working ? { text: `→ working ${o.working}`, cls: 'ss-tag', color: 'var(--info-ink)', bg: 'var(--info-soft)', title: `${d.call} is now in a QSO with ${o.working}` }
    : d.notForMe ? { text: forOthers(d), cls: 'ss-tag', color: 'var(--muted)', title: d.notForMe }
    : worked ? { text: 'Already contacted', cls: 'ss-tag', color: 'var(--muted)', title: `You have contacted ${d.call} on this band` }
    : tagged[0] ? { ...tagged[0], ...(a?.lotw === null && tagged[0].cls !== 'ss-tag' ? { text: `${tagged[0].text} · no LoTW` } : {}) } : null;
  const ch = a?.chance && !d.toMe && o.action && !worked && !d.notForMe ? a.chance : null;
  const heard = !!ch && a?.hears?.kind === 'them';
  const odds: RowChip | null = ch ? { text: `${ch.pct}%${heard ? ', heard you' : ''}`, cls: 'ss-tag dg-odds', color: ch.pct >= 50 ? 'var(--good-ink)' : ch.pct >= 25 ? 'var(--ink-2)' : 'var(--warn-ink)', title: ch.why } : null;
  const title = [odds, reason, ...tagged.slice(reason === tagged[0] ? 1 : 0)].filter((c): c is RowChip => !!c).map((c) => c.title ?? c.text).concat(more).join('\n');
  // nothing to click, or an older row of the same station: no chips (the tooltip stays)
  const shown = (o.action || d.toMe) && o.newest !== false ? [odds, reason].filter((c): c is RowChip => !!c) : [];
  return { chips: shown, title };
}

/** How a try went, with the station named: "DL1ZZB: answered someone else." */
export const tryText = (t: { call: string; text: string }) => (t.text.toUpperCase().includes(t.call.toUpperCase()) ? t.text : `${t.call}: ${t.text}`);

/** "for 2 min", "for over an hour": never a raw count of seconds. */
export const forAbout = (s: number) => (s < 90 ? 'for a minute' : s < 3600 ? `for ${Math.round(s / 60)} min` : s < 7200 ? 'for over an hour' : 'for hours');

/** The toast when Enable Tx comes on: what the server asked WSJT-X to send in the last minute, else nothing named. */
export function txEnabledText(asked: WInstance['asked'], now: number): string {
  const x = asked && now - Date.parse(asked.at) < 60_000 ? asked : null;
  return x?.cq ? 'TX enabled: calling CQ.' : x?.call ? `TX enabled for ${x.call}.` : 'TX enabled.';
}
