// Noise: how loud the bands are with nobody on them, read off the radio's S-meter (hamlib STRENGTH, dB relative to S9).
//
// Two sources:
// - A scan the operator starts (and only then): steps the radio across 1.8 to 30 MHz in PKTUSB at 3 kHz, receive
//   only, with the preamp and attenuator off so every scan reads the same way, and puts everything back at the end.
//   Radios keep the preamp and attenuator per band (the IC-7100 does): a retune into another band can switch the
//   preamp back on, so both are checked after every retune and switched off again, and each band's own setting is
//   put back at the end (scan 9, 2026-12-12: 11 to 15 MHz read about 20 dB high with the 20 m preamp on).
// - A log while WSJT-X runs FT8 or FT4: no retuning. FT8 signals fill the passband for 12.6 s of each 15 s period,
//   so the meter reads the signals, not the noise; in the last second of the period nearly everyone has stopped and
//   it reads the noise (seen on the air, 2026-12-11: S9+15 under the signals, S9-11 to -14 in the gap). Once a
//   minute the server reads the meter a few times in that gap and keeps the lowest reading.
//
// Safety: the scan holds the rig's lease ("the noise scan"), so WSJT-X transmitting is held (heldReason) and stopped
// before the first retune (rigHooks.quiet); it never retunes while PTT is on or cannot be read; auto-tune ignores the
// dial coming back for a minute after the lease ends (wsjtx.ts). The log only reads, and skips any period we transmit in.
//
// Readings are the radio's own estimate: an S-meter is not a calibrated receiver, so dBm values are approximate
// (S9 taken as -73 dBm). Comparisons with itself (band to band, hour to hour, before and after a change) hold up best.
import { rustOwns } from '../owns.js';
import type { Log } from '../db.js';
import { clock } from '../extras.js';
import { listVariants } from './perf.js';
import { liveStation } from '../stations.js';
import { acquireRig, activeRigId, jobLink, PTT_FRESH_MS, readPtt, restoreVfo, RigBusy, rigHolder, rigHooks, snapshotVfo, target, unkeyConfirmed, type CommandLink, type VfoSnapshot } from './rigs/index.js';
import { first, parseAddress } from './rigs/rigctld.js';
import { Reply, type Ctx, type Feature } from './types.js';
import { hubs, type Hub } from './wsjtx.js';
import { rescue } from './tune.js';
import { audioIn, audioLive, audioUpTo, ingest, onAudio } from './noiseaudio.js';

export const OWNER = 'the noise scan';
export const S9_DBM = -73;
/** The receive filter for scans and the log: the same one FT8 runs in. */
export const SCAN_MODE = 'PKTUSB', SCAN_PASSBAND = 3000;

/** HF amateur bands (US), Hz. */
export const HAM: { band: string; from: number; to: number }[] = [
  { band: '160M', from: 1_800_000, to: 2_000_000 }, { band: '80M', from: 3_500_000, to: 4_000_000 },
  { band: '60M', from: 5_330_000, to: 5_406_500 }, { band: '40M', from: 7_000_000, to: 7_300_000 },
  { band: '30M', from: 10_100_000, to: 10_150_000 }, { band: '20M', from: 14_000_000, to: 14_350_000 },
  { band: '17M', from: 18_068_000, to: 18_168_000 }, { band: '15M', from: 21_000_000, to: 21_450_000 },
  { band: '12M', from: 24_890_000, to: 24_990_000 }, { band: '10M', from: 28_000_000, to: 29_700_000 },
];
export const hamBand = (hz: number) => HAM.find((b) => hz >= b.from && hz <= b.to)?.band ?? null;

/**
 * ITU-R P.372 man-made noise, median: Fam = c - d log10(f in MHz), dB above kT0b. Typical levels for a place, to
 * compare a reading with; a real site varies by 10 dB or more around them.
 */
export const P372 = [
  { key: 'city', label: 'City', c: 76.8, d: 27.7 },
  { key: 'residential', label: 'Residential', c: 72.5, d: 27.7 },
  { key: 'rural', label: 'Rural', c: 67.2, d: 27.7 },
  { key: 'quiet', label: 'Quiet rural', c: 53.6, d: 28.6 },
] as const;
/** The expected S-meter reading (dB relative to S9) for an environment's noise at `hz` in a `bw` Hz filter. */
export function refDb(env: (typeof P372)[number], hz: number, bw = SCAN_PASSBAND): number {
  const fa = env.c - env.d * Math.log10(hz / 1e6);
  return Math.round((-174 + 10 * Math.log10(bw) + fa - S9_DBM) * 10) / 10;
}

/** The frequencies a scan visits: every 10 kHz inside the bands, every 25 kHz between them, each band edge included. */
export function scanPlan(from = 1_800_000, to = 30_000_000, inBand = 10_000, between = 25_000): number[] {
  const out: number[] = [];
  let f = from;
  while (f <= to) {
    out.push(f);
    let next = f + (hamBand(f) ? inBand : between);
    const edge = HAM.find((b) => b.from > f && b.from < next);
    if (edge) next = edge.from;
    f = next;
  }
  return out;
}

/** Nearest-rank percentile of a list (p from 0 to 100); null for an empty list. */
export function pct(xs: number[], p: number): number | null {
  if (!xs.length) return null;
  const s = [...xs].sort((a, b) => a - b);
  return s[Math.min(s.length - 1, Math.max(0, Math.ceil((p / 100) * s.length) - 1))]!;
}

/**
 * A band's noise floor from a scan: the 25th percentile of its readings, so stations, carriers and broadcasters on
 * some of the steps do not lift it. The median is kept too: far above the floor means a busy band.
 */
export function bandFloors(points: { hz: number; db: number }[]) {
  return HAM.map((b) => {
    const xs = points.filter((p) => p.hz >= b.from && p.hz <= b.to).map((p) => p.db);
    const floor = pct(xs, 25);
    const mid = (b.from + b.to) / 2;
    return { band: b.band, from: b.from, to: b.to, n: xs.length, floor, median: pct(xs, 50), refs: Object.fromEntries(P372.map((e) => [e.key, refDb(e, mid)])) };
  }).filter((b) => b.n > 0);
}

/** The floor in steps of `width` Hz across the scan (25th percentile of each step), for the chart's floor line. */
export function segments(points: { hz: number; db: number }[], width = 500_000) {
  const by = new Map<number, number[]>();
  for (const p of points) { const k = Math.floor(p.hz / width); by.set(k, [...(by.get(k) ?? []), p.db]); }
  return [...by.entries()].sort((a, b) => a[0] - b[0]).map(([k, xs]) => ({ from: k * width, to: (k + 1) * width, floor: pct(xs, 25)! }));
}

// ── The scan ─────────────────────────────────────────────────────────────────────────────────────────────────────

export interface ScanState {
  id: number; rig: number; status: 'scanning' | 'done' | 'stopped' | 'error'; started: string; finished?: string;
  total: number; done: number; hz: number | null; db: number | null; error?: string;
  /** the radio is transmitting ('tx') or PTT cannot be read ('unknown'): the scan holds and does not retune */
  tx?: 'tx' | 'unknown' | false;
  /** what the radio was set to before, and how putting it back went */
  before?: { freq: number; mode?: string; passband?: number; preamp: number | null; att: number | null; tuner?: string | null; bands?: BandSetting[] };
  /** the tuner was switched to bypass for the scan (true), could not be (false), or its state could not be read (null) */
  bypassed?: boolean | null;
  restore?: { ok: boolean; warnings: string[] };
  /** settings that change readings, as they were during the scan */
  agc: string | null; nb: string | null;
  /** a full scan, or the quick check of the hot spots */
  kind?: 'full' | 'quick'; label?: string | null;
}

/** The meter settles in about 200 ms after a retune (the simulator sets a shorter one through the environment). */
const DWELL_MS = Number(process.env.W1GIV_NOISE_DWELL_MS) || 200, SECOND_READ_MS = Math.min(80, DWELL_MS);
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const scans = new WeakMap<Log, NoiseScan>();

async function strength(c: CommandLink): Promise<number | null> {
  try { const v = Number(first(await c.command('l STRENGTH'))); return Number.isFinite(v) ? v : null; } catch { return null; }
}
/** A command again after a short wait when the first try fails (one rigctld timeout must not end a scan). */
async function twice(c: CommandLink, cmd: string) {
  try { return await c.command(cmd); } catch { await sleep(300); return c.command(cmd); }
}
/** Wait until the radio is receiving, up to `ms`. False when it is still transmitting or PTT cannot be read. */
async function receiving(c: CommandLink, ms: number): Promise<boolean> {
  const end = Date.now() + ms;
  for (;;) {
    if ((await readPtt(c)) === '0') return true;
    if (Date.now() >= end) return false;
    await sleep(300);
  }
}
/** A preamp or attenuator found on after a retune (the radio's setting for that band), switched off for the scan. */
export interface BandSetting { hz: number; preamp: number; att: number }
/** What a scan saves while it runs, so the radio can be put back even if the scan or the server dies. */
interface Saved { rig: number; at: string; before: NonNullable<ScanState['before']>; scan?: number; last?: number; prev?: number }
/** `onAir`: the radio would not stop transmitting. */
interface PutBack { ok: boolean; warnings: string[]; onAir?: true }
/** Each band's preamp and attenuator (on that band), frequency and mode (unless `retune` is false), preamp, attenuator and tuner as they were. */
async function putBack(c: CommandLink, b: Saved['before'], snap?: VfoSnapshot, retune = true): Promise<PutBack> {
  const other: string[] = [];
  if (retune) {
    for (const x of b.bands ?? []) {
      try {
        await twice(c, `F ${x.hz}`);
        if (x.preamp) await twice(c, `L PREAMP ${x.preamp}`);
        if (x.att) await twice(c, `L ATT ${x.att}`);
      } catch { other.push(`the preamp or attenuator at ${(x.hz / 1e6).toFixed(3)} MHz could not be put back on`); }
    }
  }
  const r: PutBack = retune ? await restoreVfo(c, snap ?? { a: { freq: b.freq, mode: b.mode, passband: b.passband } }) : { ok: true, warnings: [] };
  if (other.length) { r.ok = false; r.warnings.push(...other); }
  if (b.preamp) await twice(c, `L PREAMP ${b.preamp}`).catch(() => { r.ok = false; r.warnings.push('the preamp could not be put back on'); });
  if (b.att) await twice(c, `L ATT ${b.att}`).catch(() => { r.ok = false; r.warnings.push('the attenuator could not be put back on'); });
  if (b.tuner === '1') {
    // the radio's tuner on again (out of bypass). That alone does not transmit; if the radio keys anyway, it is unkeyed
    await twice(c, 'U TUNER 1').catch(() => { r.ok = false; r.warnings.push('the tuner could not be switched back on: press TUNE once on the radio'); });
    await sleep(PTT_FRESH_MS); // sooner, the answer would be from before the tuner
    if ((await readPtt(c)) !== '0') {
      await c.command('T 0').catch(() => {}); await c.command('U TUNER 0').catch(() => {});
      if (!(await unkeyConfirmed(c))) { r.onAir = true; r.warnings.push('the radio may still be transmitting: switch it off'); }
      // not retried later (that would key again): the rest is back, so the record is done
      r.warnings.push('the radio keyed when the tuner was switched back on, so it was unkeyed and the tuner left in bypass: press TUNE once on the radio');
    }
  }
  return r;
}
/** Give up holding after this long: PTT unreadable for 30 s, or a transmission of 5 minutes. */
const UNKNOWN_MS = 30_000, TX_MS = 5 * 60_000;

/** A level or function the rig may not have: null when it cannot be read. */
async function soft(c: CommandLink, cmd: string): Promise<string | null> {
  try { const v = first(await c.command(cmd)); return v === '' ? null : v; } catch { return null; }
}

/** Audio for a window once the helper's blocks for it have arrived (a second or so later); dropped after 10 s. */
type Pending = { from: number; to: number; until: number; apply: (v: { db: number; clipped: boolean }) => void };
const pendings = new WeakMap<Log, Pending[]>();
export function afterAudio(log: Log, from: number, to: number, apply: Pending['apply']): void {
  let list = pendings.get(log);
  if (!list) { list = []; pendings.set(log, list); onAudio(log, () => settle(log)); }
  list.push({ from, to, until: to + 10_000, apply });
  settle(log);
}
function settle(log: Log): void {
  const list = pendings.get(log);
  if (!list) return;
  const up = audioUpTo(log), now = clock().getTime();
  for (let i = list.length - 1; i >= 0; i--) {
    const p = list[i]!;
    if (p.to <= up) { const v = audioIn(log, p.from, p.to); if (v) p.apply(v); list.splice(i, 1); } else if (now > p.until) list.splice(i, 1);
  }
}

export class NoiseScan {
  state: ScanState;
  private stopFlag = false;
  done: Promise<void> = Promise.resolve();

  constructor(private log: Log, private link: () => Promise<CommandLink>, private release: () => void, rig: number, private plan: number[], private dwellMs = DWELL_MS, private restoreWaitMs = 30_000, private kind: 'full' | 'quick' = 'full', private label: string | null = null) {
    this.state = { id: 0, rig, status: 'scanning', started: clock().toISOString(), total: plan.length, done: 0, hz: null, db: null, agc: null, nb: null, kind, label };
  }

  start(): void { this.done = this.run(); }
  stop(): Promise<void> { this.stopFlag = true; return this.done; }

  private async run(): Promise<void> {
    const s = this.state, db = this.log.db;
    let c: CommandLink | null = null, snap: VfoSnapshot | null = null;
    let preamp: string | null, att: string | null;
    let end: ScanState['status'] = 'done';
    try {
      c = await this.link();
      snap = await snapshotVfo(c);
      preamp = await soft(c, 'l PREAMP'); att = await soft(c, 'l ATT');
      s.agc = await soft(c, 'l AGC'); s.nb = await soft(c, 'u NB');
      const rf = await soft(c, 'l RF');
      const tuner = await soft(c, 'u TUNER');
      s.before = { freq: snap.a.freq, mode: snap.a.mode, passband: snap.a.passband, preamp: preamp === null ? null : Number(preamp), att: att === null ? null : Number(att), tuner };
      s.id = Number(db.prepare('INSERT INTO noise_scans (started, rig, status, total, mode, passband, agc, nb, preamp_before, att_before, tuner_before, kind, label) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)')
        .run(s.started, s.rig, 'scanning', s.total, SCAN_MODE, SCAN_PASSBAND, s.agc, s.nb, s.before.preamp, s.before.att, tuner, this.kind, this.label).lastInsertRowid);
      // kept until the radio is back as it was, so a scan or server that dies in the middle still puts it back (see restoreLeftover)
      const saved: Saved = { rig: s.rig, at: clock().toISOString(), before: s.before, scan: s.id };
      // the step being set and the one before (a retune that failed leaves the radio on the earlier one); `at` kept fresh
      let prev: number | undefined;
      const save = (last?: number) => { this.log.setState('noise.restore', JSON.stringify({ ...saved, at: clock().toISOString(), ...(last ? { last } : {}), ...(prev ? { prev } : {}) })); if (last) prev = last; };
      save();
      if (preamp !== null && Number(preamp) !== 0) await twice(c, 'L PREAMP 0').catch(() => {});
      if (att !== null && Number(att) !== 0) await twice(c, 'L ATT 0').catch(() => {});
      // the tuner in bypass: its match for the band it was last tuned on would mute every other band
      if (tuner === '1') await twice(c, 'U TUNER 0').catch(() => {});
      s.bypassed = tuner === null ? null : (await soft(c, 'u TUNER')) === '0';
      db.prepare('UPDATE noise_scans SET bypassed = ?, rf = ? WHERE id = ?').run(s.bypassed === null ? null : Number(s.bypassed), rf === null ? null : Number(rf), s.id);
      // a frequency read more than once (the quick check goes round its spots a few times) keeps its lowest reading
      const setAudio = db.prepare('UPDATE noise_points SET audio = CASE WHEN audio IS NULL OR ?1 < audio THEN ?1 ELSE audio END WHERE scan = ?2 AND hz = ?3');
      const add = db.prepare('INSERT INTO noise_points (scan, hz, db) VALUES (?, ?, ?) ON CONFLICT (scan, hz) DO UPDATE SET db = min(db, excluded.db)');
      // a level the radio answered at the start is checked after every retune (null: it has none, or cannot say)
      const read = async (name: string) => { const v = (await soft(c!, `l ${name}`)) ?? (await sleep(300), await soft(c!, `l ${name}`)); if (v === null) throw new Error(`the ${name === 'ATT' ? 'attenuator' : 'preamp'} could not be read after a retune`); return Number(v) || 0; };
      const bands: BandSetting[] = s.before.bands = [];
      let band: string | null | undefined, heldSince = 0;
      for (let i = 0; i < this.plan.length && !this.stopFlag;) {
        // never retune under a transmission: hold while PTT is on or unreadable, and give up after a while
        const ptt = await readPtt(c);
        if (ptt !== '0') {
          s.tx = ptt === null ? 'unknown' : 'tx';
          heldSince ||= Date.now();
          if (Date.now() - heldSince > (ptt === null ? UNKNOWN_MS : TX_MS)) throw new Error(ptt === null ? 'PTT could not be read for 30 s, and the scan never retunes without knowing the radio is receiving' : 'the radio transmitted for 5 minutes');
          await sleep(300);
          continue;
        }
        s.tx = false; heldSince = 0;
        const hz = this.plan[i]!;
        save(hz);
        await twice(c, `F ${hz}`);
        const tuned = clock().getTime();
        // the mode again on each band (and between bands): the operator may have changed it on the radio
        const b = hamBand(hz);
        if (b !== band || i % 40 === 0) { await twice(c, `M ${SCAN_MODE} ${SCAN_PASSBAND}`); band = b; }
        // the radio's own setting for the band it is now in: off for the reading, back on at the end
        const p = preamp === null ? 0 : await read('PREAMP'), at = att === null ? 0 : await read('ATT');
        if (p || at) {
          bands.push({ hz, preamp: p, att: at });
          save(hz);
          if (p) await twice(c, 'L PREAMP 0');
          if (at) await twice(c, 'L ATT 0');
        }
        s.hz = hz;
        await sleep(this.dwellMs);
        const a = await strength(c);
        await sleep(SECOND_READ_MS);
        const b2 = await strength(c);
        // keyed during the dwell: a reading under TX means nothing, so this step is done again
        if ((await readPtt(c)) !== '0') continue;
        const v = a === null ? b2 : b2 === null ? a : Math.min(a, b2);
        if (v !== null) {
          add.run(s.id, hz, v); s.db = v;
          // the receive audio over the same moments, after the radio has settled (filled in when the helper's blocks come)
          const id = s.id, to = clock().getTime();
          if (to - tuned > 170) afterAudio(this.log, tuned + 120, to, (a) => { setAudio.run(a.db, id, hz); });
        }
        s.done = ++i;
      }
      if (this.stopFlag) end = 'stopped';
    } catch (e) {
      end = 'error';
      s.error = (e as Error).message;
    } finally {
      let onAir = false;
      if (c && snap && s.before) {
        // never retuned under a transmission: if it does not stop, the saved settings put the radio back later
        if (await receiving(c, this.restoreWaitMs)) {
          const r: PutBack = await putBack(c, s.before, snap).catch((e: Error) => ({ ok: false, warnings: [e.message] }));
          onAir = !!r.onAir; s.restore = { ok: r.ok, warnings: r.warnings };
        }
        else s.restore = { ok: false, warnings: ['the radio was transmitting (or PTT could not be read), so it was not retuned: it is put back once it is receiving, if it is still where the scan left it'] };
        // a busy log must neither keep the radio nor stop the rescue
        if (s.restore.ok) try { this.log.setState('noise.restore', ''); } catch (e) { console.error('noise scan:', (e as Error).message); }
      }
      this.release();
      if (onAir) rescue(this.log, s.rig); // the lease goes straight on to it
      s.status = end;
      s.finished = clock().toISOString();
      if (s.id) try { db.prepare('UPDATE noise_scans SET status = ?, finished = ?, done = ?, error = ?, restore = ? WHERE id = ?')
        .run(end, s.finished, s.done, s.error ?? null, s.restore ? JSON.stringify(s.restore) : null, s.id); } catch (e) { console.error('noise scan:', (e as Error).message); }
    }
  }
}

class Bad extends Error {}

export function startScan(log: Log, link?: () => Promise<CommandLink>, plan = scanPlan(), dwellMs?: number, restoreWaitMs?: number, kind: 'full' | 'quick' = 'full', label: string | null = null): ScanState {
  const rig = activeRigId(log);
  if (!rig) throw new Bad('no active rig: set one on the Rigs page');
  const t = target(log, rig);
  if (!t) throw new Bad('no such rig');
  if (!link && (t.control !== 'rigctld' || !parseAddress(t.address))) throw new Bad('the active rig is not computer controlled (no rigctld address)');
  const prev = scans.get(log);
  if (prev?.state.status === 'scanning') throw new Bad('a noise scan is already running');
  if (log.getState('noise.restore')) throw new Bad('the radio is still to be put back after the last scan (tried every 30 s, once it is receiving)');
  const release = acquireRig(log, rig, OWNER);
  const own = link ? null : jobLink(log, rig);
  // WSJT-X off transmit first (and held while the lease is out): it must not send on a scanned frequency
  const sc = new NoiseScan(log, link ?? (async () => { await rigHooks.quiet(log, rig); return own!.link(); }), () => { own?.close(); release(); }, rig, plan, dwellMs, restoreWaitMs, kind, label);
  scans.set(log, sc);
  sc.start();
  return sc.state;
}

export const currentScan = (log: Log) => scans.get(log)?.state ?? null;

/**
 * A scan that could not put the radio back (it was transmitting, the link dropped, the server restarted) saved what
 * it changed: put it back, if that was in the last 30 minutes, the radio is receiving, and it is still on the last
 * frequency the scan set (anything else means the operator has moved it since). Tried every 30 s until done.
 */
export async function restoreLeftover(log: Log, link?: () => Promise<CommandLink>): Promise<string | null> {
  const raw = log.getState('noise.restore');
  if (!raw || scans.get(log)?.state.status === 'scanning') return null;
  let saved: Saved;
  try { saved = JSON.parse(raw) as Saved; } catch { log.setState('noise.restore', ''); return null; }
  if (clock().getTime() - Date.parse(saved.at) > 30 * 60_000) { log.setState('noise.restore', ''); return 'too long ago: the radio is left as it is'; }
  // the checks only read, without taking the rig: a pending record must not hold WSJT-X or auto-tune every 30 s
  if (rigHolder(log, saved.rig)) return null;
  const own = link ? null : jobLink(log, saved.rig);
  try {
    const c = await (link ?? own!.link)();
    if ((await readPtt(c)) !== '0') return null; // transmitting, or no answer: next time
    const f = Math.round(Number(first(await c.command('f'))));
    const near = (hz?: number) => hz !== undefined && Math.abs(f - hz) <= 100;
    const b = saved.before, stepped = saved.last !== undefined;
    // anywhere but where the scan left it (or, if it never retuned, where it started) means the operator has moved it
    if (stepped ? !near(saved.last) && !near(saved.prev) : !near(b.freq)) { log.setState('noise.restore', ''); return 'the radio was moved since the scan: left where it is'; }
    let release: () => void, onAir = false;
    try { release = acquireRig(log, saved.rig, OWNER); } catch { return null; }
    try {
      let r: PutBack;
      if (stepped) {
        if (!link) await rigHooks.quiet(log, saved.rig);
        r = await putBack(c, b);
      } else {
        // never retuned: only the preamp, attenuator and tuner were changed
        r = await putBack(c, b, undefined, false);
      }
      onAir = !!r.onAir;
      if (r.ok) {
        log.setState('noise.restore', '');
        if (saved.scan) log.db.prepare('UPDATE noise_scans SET restore = ? WHERE id = ?').run(JSON.stringify(r), saved.scan);
      }
      return r.ok ? 'put back' : null;
    } finally { release(); if (onAir) rescue(log, saved.rig); }
  } catch { return null; } finally { own?.close(); }
}

// ── The log while FT8 or FT4 runs ────────────────────────────────────────────────────────────────────────────────

/** A digital mode's period and the quiet end of it (ms into the period): after the signals, before the next ones. */
export function quietGap(mode: string): { period: number; from: number; to: number } | null {
  // FT8: 12.64 s of signal from 0.5 s, so done by 13.1 s for a station on time; FT4: 5.04 s from 0.5 s
  if (mode === 'FT8') return { period: 15_000, from: 13_850, to: 14_750 };
  if (mode === 'FT4') return { period: 7_500, from: 6_300, to: 7_250 };
  return null;
}

export interface Sample { at: number; station?: string; hz: number; band: string; mode: string; db: number; reads: number; preamp: number | null; att: number | null; from?: number; to?: number }

/**
 * One reading in the quiet end of the current period. Null (nothing read) when the radio is not where WSJT-X says, not
 * in PKTUSB at about 3 kHz, transmitting at any point, or a job has the dial. `wait` is how the gap is waited for.
 */
export async function sampleGap(c: CommandLink, dialHz: number, mode: string, now: () => number = () => clock().getTime(), wait = sleep): Promise<Sample | null> {
  const g = quietGap(mode);
  if (!g) return null;
  const t = now(), start = Math.floor(t / g.period) * g.period;
  // our own transmission ends near 13.1 s: a period we transmit in is skipped (PTT read just before the gap)
  if (t - start > g.from - 1000) return null;
  await wait(start + g.from - 1000 - t);
  if ((await readPtt(c)) !== '0') return null;
  const f = Math.round(Number(first(await c.command('f'))));
  if (!(Math.abs(f - dialHz) <= 100)) return null;
  const m = await c.command('m');
  const md = (m.values.Mode ?? m.lines[0] ?? '').trim(), pb = Number(m.values.Passband ?? m.lines[1]);
  if (md !== SCAN_MODE || !(pb >= SCAN_PASSBAND - 200)) return null;
  const preamp = await soft(c, 'l PREAMP'), att = await soft(c, 'l ATT');
  await wait(start + g.from - now());
  const xs: number[] = [];
  while (now() < start + g.to) {
    if ((await readPtt(c)) !== '0') return null;
    const v = await strength(c);
    if (v !== null) xs.push(v);
    await wait(250);
  }
  if (!xs.length) return null;
  const band = hamBand(dialHz);
  if (!band) return null;
  return { at: start, hz: dialHz, band, mode, db: Math.min(...xs), reads: xs.length, preamp: preamp === null ? null : Number(preamp), att: att === null ? null : Number(att), from: start + g.from, to: start + g.to };
}

export function recordSample(log: Log, s: Sample): void {
  log.db.prepare('INSERT OR REPLACE INTO noise_log (at, station, hz, band, mode, db, reads, preamp, att) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)').run(s.at, s.station ?? '', s.hz, s.band, s.mode, s.db, s.reads, s.preamp, s.att);
}

/** Once a minute while WSJT-X runs FT8 or FT4 on the active rig, and no job has the dial. */
export function logger(log: Log, hub: () => Pick<Hub, 'instances'> | undefined, station: () => string = () => ''): () => void {
  let stop = false, last = -Infinity, busy = false;
  const tick = async () => {
    if (stop || busy || clock().getTime() - last < 55_000) return;
    const inst = [...(hub()?.instances.values() ?? [])].find((i) => i.status && clock().getTime() - Date.parse(i.lastSeen) < 15_000);
    const st = inst?.status, rig = activeRigId(log);
    if (!st || !rig || !quietGap(st.mode) || st.transmitting || !st.dialHz || rigHolder(log, rig)) return;
    const t = target(log, rig);
    if (!t || t.control !== 'rigctld' || !parseAddress(t.address)) return;
    busy = true; last = clock().getTime();
    const j = jobLink(log, rig);
    try {
      const s = await sampleGap(await j.link(), st.dialHz, st.mode);
      if (s && !rigHolder(log, rig)) {
        recordSample(log, { ...s, station: station() });
        if (s.from && s.to) afterAudio(log, s.from, s.to, (a) => { log.db.prepare('UPDATE noise_log SET audio = ? WHERE at = ?').run(a.db, s.at); });
      }
    } catch { /* the radio is out of reach: next minute */ } finally { j.close(); busy = false; }
  };
  const iv = setInterval(() => { void tick(); }, 5_000);
  return () => { stop = true; clearInterval(iv); };
}

// ── Reading it back ──────────────────────────────────────────────────────────────────────────────────────────────

interface ScanRow { id: number; started: string; finished: string | null; rig: number; status: string; total: number; done: number; mode: string; passband: number; agc: string | null; nb: string | null; preamp_before: number | null; att_before: number | null; tuner_before: string | null; bypassed: number | null; rf: number | null; kind: string | null; label: string | null; error: string | null; restore: string | null }
const scanJson = (r: ScanRow) => ({
  id: r.id, started: r.started, finished: r.finished, status: r.status, total: r.total, done: r.done, mode: r.mode, passband: r.passband,
  agc: r.agc, nb: r.nb, preampBefore: r.preamp_before, attBefore: r.att_before, tunerBefore: r.tuner_before, bypassed: r.bypassed === null ? null : r.bypassed === 1, rf: r.rf, kind: r.kind ?? 'full', label: r.label, error: r.error, restore: r.restore ? JSON.parse(r.restore) as ScanState['restore'] : null,
});

export function listScans(log: Log) {
  return (log.db.prepare("SELECT * FROM noise_scans WHERE coalesce(kind, 'full') = 'full' ORDER BY id DESC LIMIT 50").all() as unknown as ScanRow[]).map(scanJson);
}

export function scanDetail(log: Log, id: number) {
  const r = log.db.prepare('SELECT * FROM noise_scans WHERE id = ?').get(id) as unknown as ScanRow | undefined;
  if (!r) return null;
  const points = log.db.prepare('SELECT hz, db, audio FROM noise_points WHERE scan = ? ORDER BY hz').all(id) as { hz: number; db: number; audio: number | null }[];
  const heard = points.filter((p) => p.audio !== null).map((p) => ({ hz: p.hz, db: p.audio! }));
  const af = new Map(bandFloors(heard).map((b) => [b.band, b.floor]));
  return {
    scan: scanJson(r), points, bands: bandFloors(points).map((b) => ({ ...b, audioFloor: af.get(b.band) ?? null })), segments: segments(points),
    audio: { n: heard.length, segments: segments(heard) },
  };
}

/** The antenna setup (Performance variant) in use at a time, by name. */
function setupAt(vs: ReturnType<typeof listVariants>, at: number, band: string, station: string): { id: number; name: string } | null {
  const v = vs.filter((x) => (!x.station || !station || x.station === station) && (!x.bands.length || x.bands.includes(band)) && Date.parse(x.effective) <= at && (!x.until || at < Date.parse(x.until))).sort((a, b) => Date.parse(b.effective) - Date.parse(a.effective))[0];
  return v ? { id: v.id, name: v.name } : null;
}

/**
 * The log, per band: the median of the readings over `days`, and per antenna setup (so before and after a change
 * shows); `band` adds that band's readings for a chart. Only readings with the preamp and attenuator off compare.
 */
export function logSummary(log: Log, days = 7, band?: string) {
  const since = clock().getTime() - days * 86_400_000;
  const rows = log.db.prepare('SELECT at, station, hz, band, mode, db, preamp, att, audio FROM noise_log WHERE at >= ? ORDER BY at').all(since) as { at: number; station: string; hz: number; band: string; mode: string; db: number; preamp: number | null; att: number | null; audio: number | null }[];
  const vs = listVariants(log);
  const plain = rows.filter((r) => !r.preamp && !r.att);
  const bands = HAM.map((h) => {
    const xs = plain.filter((r) => r.band === h.band);
    if (!xs.length) return null;
    const by = new Map<number, { id: number; name: string; dbs: number[]; from: number; to: number }>();
    for (const r of xs) {
      const v = setupAt(vs, r.at, r.band, r.station);
      if (!v) continue;
      const e = by.get(v.id) ?? { id: v.id, name: v.name, dbs: [], from: r.at, to: r.at };
      e.dbs.push(r.db); e.to = r.at; by.set(v.id, e);
    }
    const mid = xs[xs.length - 1]!.hz;
    return {
      band: h.band, n: xs.length, median: pct(xs.map((r) => r.db), 50), last: xs[xs.length - 1]!,
      audio: pct(xs.filter((r) => r.audio !== null).map((r) => r.audio!), 50) ?? null,
      refs: Object.fromEntries(P372.map((e) => [e.key, refDb(e, mid)])),
      setups: [...by.values()].map((e) => ({ id: e.id, name: e.name, n: e.dbs.length, median: pct(e.dbs, 50), from: new Date(e.from).toISOString(), to: new Date(e.to).toISOString() })),
    };
  }).filter((b): b is NonNullable<typeof b> => b !== null);
  const series = band ? rows.filter((r) => r.band === band.toUpperCase()).map((r) => ({ at: r.at, db: r.db, audio: r.audio, preamp: r.preamp, att: r.att, setup: setupAt(vs, r.at, r.band, r.station)?.name ?? null })) : undefined;
  return { days, count: rows.length, skipped: rows.length - plain.length, bands, ...(series ? { series } : {}) };
}

// ── The quick check: a few hot spots, for switching things off one at a time ───────────────────────────────────

/** A full scan's 8 to 16 MHz floor (median of its 500 kHz floors): the house noise showed there. */
function hum(log: Log, id: number): number | null {
  const pts = log.db.prepare('SELECT hz, db FROM noise_points WHERE scan = ? AND hz BETWEEN 8000000 AND 16000000').all(id) as { hz: number; db: number }[];
  return pts.length >= 20 ? pct(segments(pts).map((x) => x.floor), 50) : null;
}

/** The quiet and the loud reference: the finished full scans with the lowest and the highest hum (ids may be asked). */
export function references(log: Log, quiet?: number, loud?: number): { quiet: number; loud: number } | null {
  const full = (log.db.prepare("SELECT id FROM noise_scans WHERE coalesce(kind, 'full') = 'full' AND status = 'done' ORDER BY id").all() as { id: number }[])
    .map((r) => ({ id: r.id, hum: hum(log, r.id) })).filter((r): r is { id: number; hum: number } => r.hum !== null);
  if (full.length < 2) return null;
  const q = quiet ?? [...full].sort((a, b) => a.hum - b.hum)[0]!.id, l = loud ?? [...full].sort((a, b) => b.hum - a.hum)[0]!.id;
  return q === l ? null : { quiet: q, loud: l };
}

/**
 * Where the loud scan is furthest above the quiet one: the difference smoothed over each step and its neighbours (a
 * station on one step does not count), the `n` best at least 300 kHz apart, and only where the quiet scan heard nothing.
 */
export function hotSpots(log: Log, quiet: number, loud: number, n = 8): { hz: number; quiet: number; loud: number }[] {
  const q = new Map((log.db.prepare('SELECT hz, db FROM noise_points WHERE scan = ?').all(quiet) as { hz: number; db: number }[]).map((p) => [p.hz, p.db]));
  const both = (log.db.prepare('SELECT hz, db FROM noise_points WHERE scan = ? ORDER BY hz').all(loud) as { hz: number; db: number }[])
    .filter((p) => q.has(p.hz)).map((p) => ({ hz: p.hz, loud: p.db, quiet: q.get(p.hz)!, d: p.db - q.get(p.hz)! }));
  const smooth = both.map((p, i) => ({ ...p, s: pct(both.slice(Math.max(0, i - 2), i + 3).map((x) => x.d), 50)! }));
  const out: typeof smooth = [];
  for (const p of smooth.filter((x) => x.s >= 10 && x.quiet <= -40).sort((a, b) => b.s - a.s)) {
    if (out.length >= n) break;
    if (out.every((o) => Math.abs(o.hz - p.hz) >= 300_000)) out.push(p);
  }
  return out.sort((a, b) => a.hz - b.hz).map((p) => ({ hz: p.hz, quiet: p.quiet, loud: p.loud }));
}

/** An honest sweep is 1,367 steps: no upload needs more than this, and every point is a write. */
const MAX_IMPORT = 10_000;

/**
 * A full sweep made away from the server: the Mac script (station/tools/w1giv-noise-mac.py) reads the radio over its own USB
 * so the PC and router can be off too (the owner, 2026-12-15), and posts its readings once the network is back. The
 * same sweep sent twice (same start) is kept once.
 */
export function importScan(log: Log, b: unknown): { id: number; points: number; again: boolean } {
  const x = (b ?? {}) as Record<string, unknown>;
  const started = typeof x.started === 'string' && Number.isFinite(Date.parse(x.started)) ? new Date(x.started).toISOString() : null;
  const finished = typeof x.finished === 'string' && Number.isFinite(Date.parse(x.finished)) ? new Date(x.finished).toISOString() : null;
  if (!started || !finished) throw new Bad('started and finished: ISO times');
  const pts = Array.isArray(x.points) ? x.points : [];
  if (pts.length > MAX_IMPORT) throw new Bad(`points: at most ${MAX_IMPORT}`);
  const points = pts.map((p) => p as { hz?: unknown; db?: unknown }).filter((p) => Number.isInteger(p.hz) && (p.hz as number) >= 100_000 && (p.hz as number) <= 60_000_000 && typeof p.db === 'number' && Number.isFinite(p.db) && (p.db as number) >= -80 && (p.db as number) <= 80)
    .map((p) => ({ hz: p.hz as number, db: p.db as number }));
  if (points.length < 20 || points.length !== pts.length) throw new Bad('points: [{hz, db}], at least 20, every one in range');
  const label = typeof x.label === 'string' && x.label.trim() ? x.label.trim().slice(0, 80) : 'From the Mac';
  const num = (v: unknown) => (typeof v === 'number' && Number.isFinite(v) ? v : null);
  const old = log.db.prepare("SELECT id FROM noise_scans WHERE started = ? AND kind = 'full' AND rig IS NULL").get(started) as { id: number } | undefined;
  if (old) return { id: old.id, points: points.length, again: true };
  // all or nothing, and one write to disk instead of one a point
  log.db.exec('BEGIN IMMEDIATE');
  try {
    const id = Number(log.db.prepare("INSERT INTO noise_scans (started, finished, rig, status, total, done, mode, passband, agc, nb, preamp_before, att_before, tuner_before, bypassed, rf, kind, label) VALUES (?, ?, NULL, 'done', ?, ?, ?, ?, NULL, NULL, ?, ?, ?, ?, NULL, 'full', ?)")
      .run(started, finished, points.length, points.length, typeof x.mode === 'string' ? x.mode.slice(0, 12) : SCAN_MODE, num(x.passband) ?? SCAN_PASSBAND, num(x.preampBefore), num(x.attBefore), typeof x.tunerBefore === 'string' ? x.tunerBefore.slice(0, 4) : null, x.bypassed === true ? 1 : x.bypassed === false ? 0 : null, label).lastInsertRowid);
    const add = log.db.prepare('INSERT INTO noise_points (scan, hz, db) VALUES (?, ?, ?) ON CONFLICT (scan, hz) DO UPDATE SET db = min(db, excluded.db)');
    for (const p of points) add.run(id, p.hz, p.db);
    log.db.exec('COMMIT');
    return { id, points: points.length, again: false };
  } catch (e) {
    log.db.exec('ROLLBACK');
    throw e;
  }
}

const ROUNDS = 3;
/** Start a quick check: the hot spots, read ROUNDS times each (the lowest kept). */
export function startQuick(log: Log, label: string | null, quiet?: number, loud?: number, link?: () => Promise<CommandLink>, dwellMs?: number): ScanState {
  const ref = references(log, quiet, loud);
  if (!ref) throw new Bad('run a full scan with the noise and one without it first');
  const spots = hotSpots(log, ref.quiet, ref.loud);
  if (!spots.length) throw new Bad('those two scans do not differ anywhere: no spots to check');
  const plan = Array.from({ length: ROUNDS }, () => spots.map((x) => x.hz)).flat();
  return startScan(log, link, plan, dwellMs, undefined, 'quick', label?.trim().slice(0, 80) || null);
}

/** The quick checks, newest first: how far above the quiet reference each spot read, and the share of the house noise. */
export function quickView(log: Log, quiet?: number, loud?: number) {
  const ref = references(log, quiet, loud);
  const spots = ref ? hotSpots(log, ref.quiet, ref.loud) : [];
  const rows = log.db.prepare("SELECT * FROM noise_scans WHERE kind = 'quick' ORDER BY id DESC LIMIT 40").all() as unknown as ScanRow[];
  const checks = rows.map((r) => {
    const pts = new Map((log.db.prepare('SELECT hz, db FROM noise_points WHERE scan = ?').all(r.id) as { hz: number; db: number }[]).map((p) => [p.hz, p.db]));
    const per = spots.filter((x) => pts.has(x.hz)).map((x) => {
      const db = pts.get(x.hz)!;
      return { hz: x.hz, db, above: db - x.quiet, share: Math.max(0, Math.min(1, (db - x.quiet) / Math.max(1, x.loud - x.quiet))) };
    });
    return { ...scanJson(r), spots: per, above: pct(per.map((p) => p.above), 50) ?? null, share: pct(per.map((p) => p.share), 50) ?? null };
  });
  return { references: ref, spots, checks };
}

// ── Routes ───────────────────────────────────────────────────────────────────────────────────────────────────────

const wrap = (fn: (c: Ctx) => unknown) => async (c: Ctx) => {
  try { return await fn(c); } catch (e) { if (e instanceof Bad || e instanceof RigBusy) return new Reply(422, { error: e.message }); throw e; }
};

export const noise: Feature = {
  name: 'noise',
  schema: `
CREATE TABLE IF NOT EXISTS noise_scans (
  id INTEGER PRIMARY KEY, started TEXT NOT NULL, finished TEXT, rig INTEGER, status TEXT NOT NULL, total INTEGER NOT NULL DEFAULT 0,
  done INTEGER NOT NULL DEFAULT 0, mode TEXT NOT NULL, passband INTEGER NOT NULL, agc TEXT, nb TEXT, preamp_before REAL, att_before REAL,
  error TEXT, restore TEXT, tuner_before TEXT, bypassed INTEGER, rf REAL, kind TEXT NOT NULL DEFAULT 'full', label TEXT
);
CREATE TABLE IF NOT EXISTS noise_points (scan INTEGER NOT NULL, hz INTEGER NOT NULL, db REAL NOT NULL, audio REAL, PRIMARY KEY (scan, hz)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS noise_log (
  at INTEGER PRIMARY KEY, station TEXT NOT NULL DEFAULT '', hz INTEGER NOT NULL, band TEXT NOT NULL, mode TEXT NOT NULL, db REAL NOT NULL, reads INTEGER NOT NULL,
  preamp REAL, att REAL, audio REAL
);
CREATE INDEX IF NOT EXISTS noise_log_band ON noise_log(band, at);`,
  routes: [
    {
      method: 'GET', path: '/api/noise', handle: ({ log, url }) => ({
        scan: currentScan(log), scans: listScans(log), steps: scanPlan().length, quick: quickView(log), refs: P372.map((e) => ({ key: e.key, label: e.label })),
        log: logSummary(log, Math.min(90, Math.max(1, Number(url.searchParams.get('days')) || 7)), url.searchParams.get('band') || undefined),
      }),
    },
    {
      method: 'GET', path: /^\/api\/noise\/scans\/(?<id>\d+)$/, handle: ({ log, params }) => scanDetail(log, Number(params.id)) ?? new Reply(404, { error: 'no such scan' }),
    },
    {
      method: 'DELETE', path: /^\/api\/noise\/scans\/(?<id>\d+)$/, handle: wrap(({ log, params }) => {
        const id = Number(params.id);
        if (currentScan(log)?.id === id && currentScan(log)?.status === 'scanning') throw new Bad('stop the scan first');
        log.db.prepare('DELETE FROM noise_points WHERE scan = ?').run(id);
        log.db.prepare('DELETE FROM noise_scans WHERE id = ?').run(id);
        return { scans: listScans(log) };
      }),
    },
    { method: 'POST', path: '/api/noise/scan', handle: wrap(({ log }) => startScan(log)) },
    { method: 'POST', path: '/api/noise/import', handle: wrap(async ({ log, body }) => importScan(log, await body())) },
    {
      method: 'POST', path: '/api/noise/quick', handle: wrap(async ({ log, body }) => {
        const b = ((await body()) ?? {}) as { label?: unknown; quiet?: unknown; loud?: unknown };
        const num = (x: unknown) => (Number.isInteger(Number(x)) && Number(x) > 0 ? Number(x) : undefined);
        return startQuick(log, typeof b.label === 'string' ? b.label : null, num(b.quiet), num(b.loud));
      }),
    },
    {
      // from the PC helper: 50 ms audio levels of the radio's receive audio (src/features/noiseaudio.ts)
      method: 'POST', path: '/api/noise/audio', handle: async ({ log, body }) => {
        const b = await body();
        if (!b || typeof b !== 'object') return new Reply(400, { error: 'a JSON body' });
        const tx = [...(hubs.get(log)?.instances.values() ?? [])].some((i) => i.status?.transmitting);
        return { took: ingest(log, b as Record<string, unknown>, tx), pollMs: 1000 };
      },
    },
    { method: 'GET', path: '/api/noise/audio', handle: ({ log, url }) => audioLive(log, Math.min(30, Math.max(1, Number(url.searchParams.get('minutes')) || 10))) },
    {
      method: 'POST', path: '/api/noise/scan/stop', handle: wrap(async ({ log }) => {
        const s = scans.get(log);
        if (!s || s.state.status !== 'scanning') throw new Bad('no noise scan is running');
        await s.stop();
        return s.state;
      }),
    },
  ],
  start: (cfg, log) => {
    const theirs = rustOwns('radio');
    // nothing scans at start: a row still marked as scanning was cut short by a restart
    if (!theirs) log.db.prepare("UPDATE noise_scans SET status = 'stopped', error = 'the server restarted during the scan' WHERE status = 'scanning'").run();
    // a table from before the station column
    const cols = (t: string) => (log.db.prepare(`PRAGMA table_info(${t})`).all() as { name: string }[]).map((c) => c.name);
    if (!cols('noise_log').includes('station')) log.db.exec("ALTER TABLE noise_log ADD COLUMN station TEXT NOT NULL DEFAULT ''");
    // tables from before the tuner was bypassed for scans
    const sc = cols('noise_scans');
    if (!sc.includes('tuner_before')) log.db.exec('ALTER TABLE noise_scans ADD COLUMN tuner_before TEXT');
    if (!sc.includes('bypassed')) log.db.exec('ALTER TABLE noise_scans ADD COLUMN bypassed INTEGER');
    // and from before the audio readings
    if (!sc.includes('rf')) log.db.exec('ALTER TABLE noise_scans ADD COLUMN rf REAL');
    if (!sc.includes('kind')) log.db.exec("ALTER TABLE noise_scans ADD COLUMN kind TEXT NOT NULL DEFAULT 'full'");
    if (!sc.includes('label')) log.db.exec('ALTER TABLE noise_scans ADD COLUMN label TEXT');
    if (!cols('noise_points').includes('audio')) log.db.exec('ALTER TABLE noise_points ADD COLUMN audio REAL');
    if (!cols('noise_log').includes('audio')) log.db.exec('ALTER TABLE noise_log ADD COLUMN audio REAL');
    if (theirs) return () => {};
    const back = () => { void restoreLeftover(log).then((r) => { if (r) console.log(`noise scan left over: ${r}`); }); };
    const t = setTimeout(back, 15_000), iv = setInterval(back, 30_000);
    const stopLog = logger(log, () => hubs.get(log), () => liveStation(cfg.stations)?.id ?? '');
    return () => { clearTimeout(t); clearInterval(iv); stopLog(); void scans.get(log)?.stop(); };
  },
};
