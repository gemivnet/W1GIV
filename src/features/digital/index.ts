// Advice for the Digital page: who can hear us, who to call, how the last try went, the contact under way, which
// band. Read-only, but for logging a contact by hand: nothing here transmits. The page polls /api/digital/advice
// every 2 s, so what is slow is kept for a few seconds. The types match web/src/api/digital.ts.
import type { Config } from '../../config.js';
import type { Log } from '../../db.js';
import { liveStation } from '../../stations.js';
import { Reply, type Feature } from '../types.js';
import { bandOf, bare, hubFor, periodS, swrLimits, firstTries, triesLimit, wasDiscarded, type DecodeOut, type Instance } from '../wsjtx.js';
import { gridHave, lookedUp, type GridHave, whyFor, workedOf, workedOnBand, type Why, type Worked } from './awards.js';
import { bandsNow, quietSpots, review, sessionNow } from './bands.js';
import { callers, chanceOf, history, learn, record, SCHEMA as CHANCE_SCHEMA, type Chance } from './chance.js';
import { evidence, hearsFor, type Hears } from './hears.js';
import { lotwOf, refreshUsers, SCHEMA as LOTW_SCHEMA } from './lotw.js';
import { flush, lastGrid, read, SCHEMA as MESSAGES_SCHEMA, search } from './messages.js';
import { isBusy } from '../../dbsafe.js';
import { offload } from '../../offload.js';
import { activeRigId, watcher } from '../rigs/index.js';
import { suggestPower } from './power.js';
import { pickBest, score, tierOf, type Candidate, type Tier } from './rank.js';
import { decodeAt, logByHand, qsoStrip, Refused } from './strip.js';
import { latest, missedOn, odds, SCHEMA as TRIES_SCHEMA, settle } from './tries.js';

interface CallAdvice { grid?: GridHave; hears: Hears | null; why: Why[]; lotw?: { last: string } | null; worked: Worked | null; missed: number; score: number; tier: Tier; /** Of an answer, if called now; not for a station calling us. */ chance?: Chance }

/** Keep a slow answer for a while. */
const kept = new WeakMap<Log, Map<string, { at: number; v: unknown }>>();
function keep<T>(log: Log, key: string, ms: number, make: () => T): T {
  let m = kept.get(log);
  if (!m) kept.set(log, (m = new Map()));
  const c = m.get(key);
  if (c && Date.now() - c.at < ms && Date.now() >= c.at) return c.v as T;
  const v = make();
  if (m.size > 50) m.clear();
  m.set(key, { at: Date.now(), v });
  return v;
}
/** Forget what was kept (tests, and after a contact is logged). */
export const forget = (log: Log) => kept.delete(log);

/** New or unconfirmed for an award: what the page's filter of that name lets through. */
const forAward = (w: Why) => w.kind !== 'call' && w.kind !== 'entity-band' && w.kind !== 'grid-band-confirm' && !w.weak;
/** A grid confirmed on other bands, not this one: only the last step of Looking for wants it. */
const bandConfirm = (w: Why) => w.kind === 'grid-band-confirm' && !w.weak;
/**
 * What a suggestion must be, any of them: new or unconfirmed for an award, a grid never contacted, one not contacted
 * on this band, or one not confirmed on this band.
 */
export type Only = 'award' | 'grid' | 'gridband' | 'gridconfirm';
const GAVE_UP_MS = 20 * 60_000;
const callOf = (cfg: Config, inst?: Instance) => (inst?.status?.deCall || liveStation(cfg.stations)?.callsign || '').toUpperCase();

/** Judge the tries that have ended. */
function settleNow(cfg: Config, log: Log): void {
  const inst = hubFor(log, cfg).pick();
  const st = inst?.status;
  const cur = st && (st.txEnabled || st.transmitting) ? read(st.txMessage).to : null;
  const active = cur ?? (inst?.wait && !inst.wait.replied && Date.now() <= inst.wait.until ? inst.wait.dx : null);
  settle(log, { me: callOf(cfg, inst), swrStop: swrLimits(log).stop, notices: inst?.notices ?? [], active });
  learn(log, callOf(cfg, inst));
}

/** A decode that can still be answered: from the last cycle and a bit (a click later than that waits a slot). */
const answerable = (d: DecodeOut, inst: Instance, now: number) => now - decodeAt(d.utc, now) < 3.2 * periodS(inst.status!) * 1000;

export function advice(cfg: Config, log: Log, id?: string, only: Only[] = []) {
  const now = Date.now();
  const hub = hubFor(log, cfg);
  const inst = hub.pick(id);
  const me = callOf(cfg, inst);
  const st = inst?.status ?? null;
  const band = st ? bandOf(st.dialHz) : '';
  // every advice (the page asks every 2 s): This session is meant to be live (2026-12-15, "make it real time")
  keep(log, 'settle', 2000, () => { try { settleNow(cfg, log); } catch (e) { if (!isBusy(e)) throw e; } }); // busy: judged next time

  const ev = me && band ? evidence(log, me, band, now) : null;
  const here = inst && band ? inst.decodes.filter((d) => d.band === band && (!inst.bandSince || d.at >= inst.bandSince)) : [];
  // the newest decode of each call, and the grid it last gave
  const newest = new Map<string, DecodeOut>(), grids = new Map<string, string>(), copied = new Map<string, number>();
  for (const d of here) {
    if (!d.call) continue;
    const c = d.call.toUpperCase();
    if (d.grid) grids.set(c, d.grid);
    if (!d.lowConfidence) newest.set(c, d);
    copied.set(c, d.snr);
  }
  // grids for awards only as sent over the air (2026-12-15); where they are, for who hears us, may come from a callbook
  const gridOf = (c: string) => grids.get(c) ?? lastGrid(log, c, now);
  const hears = (c: string) => (ev ? hearsFor(ev, c, gridOf(c) ?? lookedUp(log, c).grid, copied.get(c) ?? null, now) : null);
  const missed = band ? keep(log, `missed|${band}`, 5000, () => missedOn(log, band, now)) : new Map<string, { n: number; until: number }>();

  const qso = inst ? qsoStrip({ log, inst, me, limit: triesLimit(log), first: firstTries(log), now, hears }) : null;

  const calls: Record<string, CallAdvice> = {};
  const list = new Set(here.flatMap((d) => (d.call ? [d.call.toUpperCase()] : [])));
  if (qso?.call) list.add(qso.call);
  list.delete(me);
  const callsUs = (c: string) => { const d = newest.get(c); return !!d && d.toMe && ['call', 'grid', 'report'].includes(read(d.message).what); };
  const past = band ? keep(log, `past|${band}`, 5000, () => history(log, band, now)) : null, pile = band ? callers(log, band, me, now) : null;
  for (const c of list) {
    const h = hears(c), why = whyFor(log, c, band, gridOf(c)), lotw = lotwOf(log, c), n = missed.get(c)?.n ?? 0;
    const us = !!inst && callsUs(c) && answerable(newest.get(c)!, inst, now);
    const rep = ev?.them.get(c) ?? ev?.answered.get(c);
    const ch = us || !past || !copied.has(c) ? undefined : chanceOf(log, { snr: copied.get(c)!, heard: !!rep, heardSnr: rep?.snr ?? null, recent: past.recent(c), missed: past.missed(c), others: pile!.get(c)?.size ?? 0, band: past.band(c) });
    // a station already worked on this band is only worth a call when it calls us
    const onBand = workedOnBand(log, c, band) && !newest.get(c)?.moved;
    // a grid unconfirmed on this band only weighs when the last step of Looking for asks for it
    const wide = only.includes('gridconfirm');
    const asked = wide ? why : why.filter((w) => w.kind !== 'grid-band-confirm');
    const pts = !us && onBand ? 0 : score({ hears: h, why: asked, missed: n, callsUs: us, chance: ch && ch.pct / 100 });
    const grid = gridHave(log, gridOf(c), band);
    // a grid being looked for (the page's Looking for menu) is a reason like any award
    const sought = !!grid && ((only.includes('grid') || only.includes('gridband') || wide) && grid.have === 'no' || (only.includes('gridband') || wide) && grid.have === 'other-band');
    const tier = tierOf({ why: sought ? [...asked, { kind: 'grid', text: '', big: true }] : asked, chance: ch && ch.pct / 100, missed: n, callsUs: us, workedOnBand: onBand });
    calls[c] = { hears: h, why, ...(grid ? { grid } : {}), ...(lotw !== undefined ? { lotw } : {}), worked: workedOf(log, c), missed: n, score: pts, tier, ...(ch ? { chance: ch } : {}) };
  }

  const best = inst && st && band ? bestNow() : null;
  return {
    at: new Date(now).toISOString(), instance: inst?.id ?? null, band, calls, best, qso,
    power: powerNow(),
    tries: latest(log),
    bands: keep(log, `bands|${me}`, 20_000, () => bandsNow(cfg, log, me)),
    quiet: inst && band ? quietSpots(inst, now) : [],
    session: keep(log, 'session', 2000, () => sessionNow(log)),
    odds: keep(log, 'odds', 30_000, () => ({ ...odds(log), record: record(log) })),
  };

  function powerNow() {
    const rid = activeRigId(log);
    if (!inst || !band || !rid || !['FT8', 'FT4'].includes(st!.mode.toUpperCase()) || hub.boost?.active) return null;
    const r = watcher(log, rid).state;
    if (r.status !== 'online' || !r.power || bandOf(r.freq ?? 0) !== band) return null;
    const target = qso?.call && qso.stage !== 'done' ? qso.call : best?.call ?? null, watts = Math.round(r.power);
    const noMore = inst.meter?.band?.toUpperCase() === band && (inst.meter.peakSwr ?? 0) >= swrLimits(log).warn;
    return keep(log, `power|${band}|${watts}|${target}|${noMore}`, 20_000, () => suggestPower(log, { me, band, watts, target, noMore, now }));
  }

  function bestNow() {
    // never while a contact is on: only a running CQ, or nothing, may be interrupted
    const cq = read(st!.txMessage).what === 'cq';
    if (((st!.txEnabled || st!.transmitting) && !cq) || hub.heldReason()) return null;
    if (qso && ['calling', 'answered', 'reports', 'rogers'].includes(qso.stage)) return null;
    if (Date.now() - Date.parse(inst!.lastSeen) > 60_000) return null;
    const cs: Candidate[] = [];
    for (const [c, d] of newest) {
      if (!calls[c] || !d.isNew || d.offAir || !answerable(d, inst!, now)) continue;
      const us = callsUs(c);
      if (!us && (!d.cq || (d as DecodeOut & { notForMe?: string }).notForMe)) continue; // working someone, or a CQ for others
      if (inst!.logged.some((l) => bare(l.call) === c && l.band.toUpperCase() === band)) continue;
      if (d.dupe || d.noGrid || (!us && workedOnBand(log, c, band) && !d.moved)) continue;
      const gone = missed.get(c);
      if (gone && now - gone.until < GAVE_UP_MS && !(us && decodeAt(d.utc, now) > gone.until)) continue;
      const a = calls[c];
      // "New or unconfirmed only" is ticked: nobody else is suggested either
      const wide = only.includes('gridconfirm');
      const newGrid = a.grid && ((only.includes('grid') || only.includes('gridband') || wide) && a.grid.have === 'no' || (only.includes('gridband') || wide) && a.grid.have === 'other-band');
      if (only.length && !us && !newGrid && !(only.includes('award') && a.why.some(forAward)) && !(wide && a.why.some(bandConfirm))) continue;
      const base = wide ? a.why : a.why.filter((w) => w.kind !== 'grid-band-confirm');
      const why: Why[] = newGrid && !base.some((w) => w.kind === 'grid') ? [...base.filter((w) => w.big), { kind: 'grid', text: `New grid${a.grid!.have === 'no' ? '' : ` ${band.toLowerCase()}`}: ${a.grid!.g}`, big: true }, ...base.filter((w) => !w.big)] : base;
      cs.push({ call: c, seq: d.seq, hears: a.hears, why, missed: a.missed, callsUs: us, chance: a.chance && a.chance.pct / 100 });
    }
    const b = pickBest(cs), ch = b && calls[b.call]?.chance;
    return b && ch ? { ...b, reason: `${b.reason} (about ${ch.pct}% chance)` } : b;
  }
}

/** Reads of months of messages: answered off the server's own thread (src/worker.ts). */
export const DIGITAL_JOBS = {
  review: (_: Config, log: Log, a: { me: string; days: number }) => review(log, a.me, a.days),
  search: (_: Config, log: Log, a: { q: string; limit: number; capMs: number }) => search(log, a.q, a.limit, Date.now(), a.capMs),
};

const FINAL_WORD = /^(RR73|RRR|73)$/;
const tried = new Map<string, number>();
/**
 * A contact they finished (their RR73, RRR or 73 to us, with reports exchanged both ways) that WSJT-X never logged,
 * because our 73 did not go out (2026-12-16, N7ILO: the owner chose "finish first, then next", with the server logging
 * such a contact itself as the safety net). Two periods and a few seconds after their final message, so WSJT-X's own
 * log comes first; once per contact; never one held for review, already logged, or one the operator discarded.
 */
export function logFinished(cfg: Config, log: Log, now = Date.now()): string[] {
  const hub = hubFor(log, cfg), inst = hub.pick(), done: string[] = [];
  let failed: Error | undefined;
  if (!inst?.status) return done;
  const grace = 2 * periodS(inst.status) * 1000 + 5_000;
  for (const [k, t] of tried) if (now - t > 3600_000) tried.delete(k);
  for (const a of inst.addressed.values()) {
    const last = a.message.trim().toUpperCase().split(/\s+/).at(-1) ?? '';
    if (!FINAL_WORD.test(last) || now - a.at < grace || now - a.at > 10 * 60_000) continue;
    const key = `${a.call}|${a.band}|${a.at}`;
    if (tried.has(key) || wasDiscarded(a.call, a.band, a.at - 30 * 60_000)) continue;
    tried.set(key, now);
    try {
      logByHand(cfg, log, hub, a.call, now);
      hub.noteAnswer(inst, `${a.call} sent ${last} but WSJT-X did not log the contact: logged it from the messages.`);
      done.push(a.call);
    } catch (e) { if (!(e instanceof Refused)) { tried.delete(key); failed ??= e as Error; } } // the log cannot be used now: again next time
  }
  if (failed) throw failed;
  return done;
}

export const digital: Feature = {
  name: 'digital',
  schema: MESSAGES_SCHEMA + TRIES_SCHEMA + CHANCE_SCHEMA + LOTW_SCHEMA,
  routes: [
    { method: 'GET', path: '/api/digital/advice', handle: ({ cfg, log, url }) => advice(cfg, log, url.searchParams.get('id') || undefined, (url.searchParams.get('need') ?? '').split(',').filter((x): x is Only => x === 'award' || x === 'grid' || x === 'gridband' || x === 'gridconfirm')) },
    {
      method: 'GET', path: '/api/digital/review', handle: ({ cfg, log, url }) => {
        const days = Math.min(30, Math.max(1, Number(url.searchParams.get('days')) || 1));
        const a = { me: callOf(cfg, hubFor(log, cfg).pick()), days };
        flush(log);
        return offload(cfg, log, 'digital', 'digital.review', a, () => DIGITAL_JOBS.review(cfg, log, a), 30_000);
      },
    },
    {
      method: 'GET', path: '/api/digital/messages', handle: async ({ cfg, log, url }) => {
        const limit = Math.min(1000, Math.max(1, Math.floor(Number(url.searchParams.get('limit')) || 100)));
        // a text search reads day by day: in its own thread it may take a few seconds; `searchedTo` is set when it
        // still did not get back to the oldest decode
        const a = { q: url.searchParams.get('q') ?? '', limit, capMs: log.db.location() ? 8000 : 400 };
        flush(log);
        const r = await offload(cfg, log, 'digital', 'digital.search', a, () => DIGITAL_JOBS.search(cfg, log, a), 2000);
        return { rows: r.rows.map((x) => ({ ...x, at: new Date(x.at).toISOString() })), complete: r.searchedTo === null, searchedTo: r.searchedTo === null ? null : new Date(r.searchedTo).toISOString() };
      },
    },
    {
      method: 'POST', path: '/api/digital/log', handle: async ({ cfg, log, body }) => {
        const b = await body().catch(() => null) as { call?: unknown } | null;
        try {
          const r = logByHand(cfg, log, hubFor(log, cfg), String(b?.call ?? ''));
          forget(log);
          return r;
        } catch (e) { if (e instanceof Refused) return new Reply(e.status, { error: e.message }); throw e; }
      },
    },
  ],
  start: (cfg, log) => {
    const quietly = (f: () => unknown) => { try { f(); } catch (e) { console.error('digital:', (e as Error).message); } };
    const fin = setInterval(() => quietly(() => logFinished(cfg, log)), 10_000); fin.unref();
    // tries are judged without a page open too (messages are kept forever)
    const t = setInterval(() => quietly(() => settleNow(cfg, log)), 60_000); t.unref();
    const users = () => { refreshUsers(log).catch(() => {}); };
    const u0 = setTimeout(users, 90_000); u0.unref();
    const u = setInterval(users, 24 * 3600_000); u.unref();
    return () => { for (const x of [t, u, u0, fin]) clearInterval(x); flush(log); };
  },
};
