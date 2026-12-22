// Scanner: steps a computer-controlled rig through memory groups or a frequency range over rigctld, stops on a
// signal (hamlib STRENGTH at or above the threshold), stays while it lasts plus a hang time, logs each hit, then
// moves on. Runs on the server, so a scan keeps going with no browser open. One scan at a time.
//
// Safety: the scan holds the rig's lease (no Doppler, memory job or manual set in between) on a connection of its
// own, reads PTT every step and never retunes while the rig transmits (or when PTT cannot be read), sends the mode
// with every retune (the operator may have changed it on the radio), and puts the frequency and mode back at the end.
import type { Log } from '../db.js';
import { clock } from '../extras.js';
import { acquireRig, activeRigId, covers, jobLink, readPtt, receiveWait, restoreVfo, RigBusy, rigCoverage, rigHooks, snapshotVfo, target, waitReceiving, type VfoSnapshot } from './rigs/index.js';
import { first, parseAddress, RigctldError, type RigctldClient } from './rigs/rigctld.js';
import { Reply, type Ctx, type Feature } from './types.js';

class Bad extends Error {}

export interface Channel { name: string; freq: number; mode: string; group: string }
export interface Level { db: number; at: string }
export interface ScanState {
  id: number; rig: number; source: 'memories' | 'range'; label: string; channels: Channel[];
  threshold: number; dwellMs: number; hangMs: number;
  status: 'scanning' | 'holding' | 'paused' | 'stopped' | 'error'; error?: string;
  index: number; current: Channel | null; level: number | null; since: string | null; peak: number | null;
  lockouts: number[]; levels: Record<number, Level>; steps: number; hits: number; startedAt: string;
  /** true while the rig is transmitting (or PTT cannot be read): the scan holds and does not retune */
  tx?: boolean; note?: string;
  /** how putting the rig back went when the scan ended */
  restore?: { ok: boolean; warnings: string[] };
  /** Channels left out or locked out because the radio cannot receive them: outside its coverage, or it refused the
   * frequency or the mode when the scan got there. */
  untunable?: { name: string; freq: number; why: 'coverage' | 'refused' }[];
}

export const MIN_DWELL_MS = 150;

/** hamlib mode for a memory's mode; null for digital voice modes an analog scan cannot hear. */
export function hamlibMode(m: string): string | null {
  const x = m.toUpperCase();
  if (['FM', 'NFM'].includes(x)) return 'FM';
  if (x === 'WFM') return 'WFM';
  if (['AM', 'USB', 'LSB', 'CW'].includes(x)) return x;
  return null;
}

/** Channels for a range scan; capped so a typo cannot ask for millions of steps. */
export function rangeChannels(fromHz: number, toHz: number, stepHz: number, mode: string): Channel[] {
  if (!(fromHz > 0 && toHz > fromHz && stepHz >= 100)) throw new Bad('a range needs from < to and a step of at least 100 Hz');
  const n = Math.floor((toHz - fromHz) / stepHz) + 1;
  if (n > 4000) throw new Bad(`${n} steps is too many for one scan (4000 at most); use a bigger step or a smaller range`);
  const m = hamlibMode(mode) ?? 'FM';
  return Array.from({ length: n }, (_, i) => { const f = fromHz + i * stepHz; return { name: (f / 1e6).toFixed(4), freq: f, mode: m, group: 'range' }; });
}

export function memoryChannels(log: Log, groups: string[]): Channel[] {
  const rows = log.db.prepare('SELECT name, CAST(freq_hz AS REAL) AS freq_hz, mode, grp FROM rigs_memories ORDER BY grp, rigs_memories.freq_hz').all() as { name: string; freq_hz: number; mode: string; grp: string }[];
  return rows.filter((r) => !groups.length || groups.includes(r.grp))
    .map((r) => ({ name: r.name, freq: r.freq_hz, mode: hamlibMode(r.mode) ?? '', group: r.grp }))
    .filter((c) => c.mode);
}

export function scanLists(log: Log) {
  const rows = log.db.prepare('SELECT grp, mode, COUNT(*) n, CAST(MIN(freq_hz) AS REAL) lo, CAST(MAX(freq_hz) AS REAL) hi FROM rigs_memories GROUP BY grp, mode ORDER BY grp').all() as { grp: string; mode: string; n: number; lo: number; hi: number }[];
  const by = new Map<string, { group: string; channels: number; skipped: number; lo: number; hi: number }>();
  for (const r of rows) {
    const g = by.get(r.grp) ?? { group: r.grp, channels: 0, skipped: 0, lo: r.lo, hi: r.hi };
    if (hamlibMode(r.mode)) g.channels += r.n; else g.skipped += r.n;
    g.lo = Math.min(g.lo, r.lo); g.hi = Math.max(g.hi, r.hi);
    by.set(r.grp, g);
  }
  return [...by.values()];
}

const scans = new WeakMap<Log, Scanner>();
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** The rigctld commands the scanner needs; a test passes a fake. */
export interface ScanLink { command: RigctldClient['command'] }

export class Scanner {
  state: ScanState;
  private stopFlag = false;
  private skipFlag = false;
  private lastAbove = 0;
  private sinceMs = 0;
  done: Promise<void> = Promise.resolve();

  constructor(private log: Log, private link: () => Promise<ScanLink>, private release: () => void, init: Omit<ScanState, 'status' | 'index' | 'current' | 'level' | 'since' | 'peak' | 'lockouts' | 'levels' | 'steps' | 'hits' | 'startedAt' | 'id'>) {
    this.state = { ...init, id: Date.now(), status: 'scanning', index: -1, current: null, level: null, since: null, peak: null, lockouts: [], levels: {}, steps: 0, hits: 0, startedAt: clock().toISOString() };
  }

  start(): void { this.done = this.run(); }
  stop(): Promise<void> { this.stopFlag = true; return this.done; }
  pause(): void { if (this.state.status === 'scanning' || this.state.status === 'holding') { this.endHit(); this.state.status = 'paused'; } }
  resume(): void { if (this.state.status === 'paused') this.state.status = 'scanning'; }
  skip(): void { this.skipFlag = true; }
  lockout(freq?: number): void {
    const f = freq ?? this.state.current?.freq;
    if (f !== undefined && !this.state.lockouts.includes(f)) this.state.lockouts.push(f);
    if (this.state.current?.freq === f) this.skipFlag = true;
  }
  clearLockouts(): void { this.state.lockouts = []; }

  private nextChannel(): Channel | null {
    const ch = this.state.channels;
    for (let k = 1; k <= ch.length; k++) {
      const i = (this.state.index + k) % ch.length;
      if (!this.state.lockouts.includes(ch[i]!.freq)) { this.state.index = i; return ch[i]!; }
    }
    return null;
  }

  private async strength(c: ScanLink): Promise<number> {
    const r = await c.command('l STRENGTH');
    const v = Number(first(r));
    if (!Number.isFinite(v)) throw new RigctldError('the rig gave no signal strength');
    return v;
  }

  /** Close the current hit (signal gone, skipped, paused or stopped) into the hit log. */
  private endHit(): void {
    const s = this.state;
    if (s.status !== 'holding' || !s.current) return;
    const secs = Math.max(1, Math.round((Math.max(this.lastAbove, this.sinceMs) - this.sinceMs) / 1000));
    this.log.db.prepare('INSERT INTO scanner_hits (at, rig, name, freq_hz, mode, seconds, peak_db) VALUES (?, ?, ?, ?, ?, ?, ?)')
      .run(new Date(this.sinceMs).toISOString(), s.rig, s.current.name, s.current.freq, s.current.mode, secs, s.peak);
    s.hits++;
    s.status = 'scanning'; s.since = null; s.peak = null;
  }

  private async run(): Promise<void> {
    const s = this.state;
    let c: ScanLink | null = null;
    let before: VfoSnapshot | null = null;
    let end: 'stopped' | 'error' = 'stopped', error: string | undefined;
    try {
      c = await this.link();
      before = await snapshotVfo(c); // frequency and mode, put back when the scan ends
      while (!this.stopFlag) {
        if (s.status === 'paused') { await sleep(250); continue; }
        // Never retune under a transmission: hold (and keep the hang going) while PTT is not '0' or unreadable
        const ptt = await readPtt(c);
        if (ptt !== '0') {
          s.tx = true;
          s.note = ptt === null ? 'PTT cannot be read, so the scan holds here (it never retunes without knowing the rig is receiving).' : 'Transmitting: the scan holds until PTT is released.';
          if (s.status === 'holding') this.lastAbove = Date.now();
          await sleep(300);
          continue;
        }
        if (s.tx) { s.tx = false; s.note = undefined; }
        if (s.status === 'holding') {
          await sleep(300);
          if ((await readPtt(c)) !== '0') { this.lastAbove = Date.now(); continue; } // keyed up meanwhile: hold, extend the hang
          const v = await this.strength(c);
          s.level = v; s.levels[s.current!.freq] = { db: v, at: clock().toISOString() };
          if (v >= s.threshold) { this.lastAbove = Date.now(); s.peak = Math.max(s.peak ?? v, v); }
          if (this.skipFlag || Date.now() - this.lastAbove > s.hangMs) { this.skipFlag = false; this.endHit(); }
          continue;
        }
        const ch = this.nextChannel();
        if (!ch) { end = 'error'; error = (s.untunable ?? []).filter((u) => u.why === 'refused').length >= s.channels.length ? 'the radio would not tune any of these channels' : 'every channel is locked out'; break; }
        s.current = ch;
        try {
          await c.command(`F ${ch.freq}`);
          await c.command(`M ${ch.mode} 0`); // every time: the mode may have been changed on the radio
        } catch (e) {
          // the radio answered but will not go there (outside its range, or no such mode): lock it out, keep scanning
          if (!(e instanceof RigctldError) || e.code === undefined) throw e;
          s.lockouts.push(ch.freq);
          (s.untunable ??= []).push({ name: ch.name, freq: ch.freq, why: 'refused' });
          continue;
        }
        await sleep(s.dwellMs);
        // Keyed up during the dwell: a reading under TX means nothing, so come back to this channel afterwards
        if ((await readPtt(c)) !== '0') { s.index = (s.index - 1 + s.channels.length) % s.channels.length; continue; }
        const v = await this.strength(c);
        s.steps++;
        s.level = v; s.levels[ch.freq] = { db: v, at: clock().toISOString() };
        if (v >= s.threshold && !this.skipFlag) {
          s.status = 'holding'; this.sinceMs = this.lastAbove = Date.now(); s.since = new Date(this.sinceMs).toISOString(); s.peak = v;
        }
        this.skipFlag = false;
      }
    } catch (e) {
      end = 'error';
      error = (e as Error).message;
    } finally {
      this.endHit();
      // never retune a radio that transmits, or that cannot say
      if (c && before) s.restore = await waitReceiving(c, receiveWait()) ? await restoreVfo(c, before) : { ok: false, warnings: ['the radio was transmitting (or PTT could not be read), so it was not put back: check the radio'] };
      this.release();
      if (error !== undefined) s.error = error;
      s.status = end;
    }
  }
}

export function startScan(log: Log, b: Record<string, unknown>, link?: () => Promise<ScanLink>): ScanState {
  const rig = b.rig !== undefined ? Number(b.rig) : activeRigId(log);
  if (!rig) throw new Bad('no rig: pick one, or set an active rig on the Rigs page');
  const t = target(log, rig);
  if (!t) throw new Bad('no such rig');
  if (!link) {
    if (t.control !== 'rigctld') throw new Bad('this rig is not computer controlled');
    if (!parseAddress(t.address)) throw new Bad('set the rigctld address (the shack Pi) for this rig first');
  }
  let channels: Channel[], label: string, source: ScanState['source'];
  const r = b.range as Record<string, unknown> | undefined;
  if (r) {
    channels = rangeChannels(Number(r.fromHz), Number(r.toHz), Number(r.stepHz), String(r.mode ?? 'FM'));
    label = `${(Number(r.fromHz) / 1e6).toFixed(3)} to ${(Number(r.toHz) / 1e6).toFixed(3)} MHz`;
    source = 'range';
  } else {
    const groups = (Array.isArray(b.groups) ? b.groups : []).map(String);
    channels = memoryChannels(log, groups);
    if (!channels.length) throw new Bad(groups.length ? 'those groups have no analog channels' : 'no memories to scan; add some on the Memories page');
    label = groups.length ? groups.map((g) => g || 'Ungrouped').join(', ') : 'All memories';
    source = 'memories';
  }
  // channels the radio does not receive (its coverage on the Rigs page) are left out before the scan starts
  const cov = rigCoverage(log, rig);
  const untunable = channels.filter((c) => !covers(cov, c.freq)).map((c) => ({ name: c.name, freq: c.freq, why: 'coverage' as const }));
  if (untunable.length) {
    channels = channels.filter((c) => covers(cov, c.freq));
    if (!channels.length) throw new Bad(`this radio does not receive any of those ${untunable.length} channels (its coverage on the Rigs page)`);
  }
  const clamp = (v: unknown, lo: number, hi: number, d: number) => { const n = Number(v); return Number.isFinite(n) ? Math.min(hi, Math.max(lo, n)) : d; };
  const prev = scans.get(log);
  if (prev && ['scanning', 'holding', 'paused'].includes(prev.state.status)) throw new Bad('a scan is already running; stop it first');
  const release = acquireRig(log, rig, 'the scanner');
  const own = link ? null : jobLink(log, rig);
  // WSJT-X off transmit first: it must not send its next period on a scanned channel
  const sc = new Scanner(log, link ?? (async () => { await rigHooks.quiet(log, rig); return own!.link(); }), () => { own?.close(); release(); }, {
    rig, source, label, channels, ...(untunable.length ? { untunable } : {}),
    threshold: clamp(b.threshold, -60, 60, -30), dwellMs: clamp(b.dwellMs, MIN_DWELL_MS, 5000, 250), hangMs: clamp(b.hangS, 0, 30, 2) * 1000,
  });
  scans.set(log, sc);
  sc.start();
  return sc.state;
}

export const currentScan = (log: Log) => scans.get(log);

/**
 * Whether a scan can run at all: a rig under rigctld control with an address. A range scan needs no memories, so
 * `channels` only says how many analog memories there are to scan.
 */
export function availability(log: Log): { available: boolean; rigs: number; channels: number; reason: string | null } {
  const rows = log.db.prepare("SELECT rigctld FROM rigs_rigs WHERE control = 'rigctld'").all() as { rigctld: string | null }[];
  const rigs = rows.filter((r) => parseAddress(r.rigctld ?? '')).length;
  const channels = memoryChannels(log, []).length;
  const reason = !rigs ? 'No rig has a rigctld address yet.' : null;
  return { available: !reason, rigs, channels, reason };
}

export function hits(log: Log, limit = 100) {
  return (log.db.prepare('SELECT * FROM scanner_hits ORDER BY at DESC LIMIT ?').all(limit) as { id: number; at: string; rig: number; name: string; freq_hz: number; mode: string; seconds: number; peak_db: number | null }[])
    .map((h) => ({ id: h.id, at: h.at, rig: h.rig, name: h.name, freq: h.freq_hz, mode: h.mode, seconds: h.seconds, peak: h.peak_db }));
}

const obj = async (c: Ctx) => { const b = await c.body(); return (b && typeof b === 'object' ? b : {}) as Record<string, unknown>; };
const wrap = (fn: (c: Ctx) => unknown) => async (c: Ctx) => {
  try { return await fn(c); } catch (e) { if (e instanceof Bad || e instanceof RigBusy) return new Reply(422, { error: e.message }); throw e; }
};
const act = (fn: (s: Scanner, b: Record<string, unknown>) => unknown) => wrap(async (c) => {
  const s = scans.get(c.log);
  if (!s) throw new Bad('no scan running');
  await fn(s, await obj(c));
  return s.state;
});

export const scanner: Feature = {
  name: 'scanner',
  schema: `
CREATE TABLE IF NOT EXISTS scanner_hits (
  id INTEGER PRIMARY KEY, at TEXT NOT NULL, rig INTEGER, name TEXT NOT NULL, freq_hz INTEGER NOT NULL, mode TEXT NOT NULL,
  seconds INTEGER NOT NULL, peak_db REAL
);
CREATE INDEX IF NOT EXISTS scanner_hits_at ON scanner_hits(at);`,
  routes: [
    { method: 'GET', path: '/api/scanner', handle: ({ log }) => ({ scan: scans.get(log)?.state ?? null, lists: scanLists(log), hits: hits(log) }) },
    { method: 'GET', path: '/api/scanner/available', handle: ({ log }) => availability(log) },
    { method: 'POST', path: '/api/scanner/start', handle: wrap(async (c) => startScan(c.log, await obj(c))) },
    { method: 'POST', path: '/api/scanner/stop', handle: act((s) => s.stop()) },
    { method: 'POST', path: '/api/scanner/pause', handle: act((s) => s.pause()) },
    { method: 'POST', path: '/api/scanner/resume', handle: act((s) => s.resume()) },
    { method: 'POST', path: '/api/scanner/skip', handle: act((s) => s.skip()) },
    { method: 'POST', path: '/api/scanner/lockout', handle: act((s, b) => (b.clear === true ? s.clearLockouts() : s.lockout(b.freq === undefined ? undefined : Number(b.freq)))) },
    { method: 'DELETE', path: '/api/scanner/hits', handle: ({ log }) => { log.db.exec('DELETE FROM scanner_hits'); return { cleared: true }; } },
  ],
  start: (_cfg, log) => () => { void scans.get(log)?.stop(); },
};
