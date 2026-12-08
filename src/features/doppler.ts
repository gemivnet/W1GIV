// Doppler tracking over rigctld: armed for a satellite's next pass, it waits for AOS, then every few seconds sets the
// rig's receive frequency to the Doppler-shifted downlink and, when the rig takes split, the transmit frequency to
// the pre-shifted uplink, until LOS. Each retune aims half an interval ahead, so the error is centred on the interval.
// One satellite at a time.
//
// Safety: it never retunes while the rig transmits (the IC-7100 is not full duplex): PTT is read before every F and
// I, and anything but '0' (including no answer) skips the retune; PTT unreadable five cycles in a row stops tracking.
// The tracker holds the rig's lease from arm to the end, on a connection of its own. At arm it records VFO A and B
// (frequency, mode) and split; at the end (LOS, stop or error) it sends `S 0 VFOA` and puts all of that back.
import * as satellite from 'satellite.js';
import type { Config } from '../config.js';
import type { Log } from '../db.js';
import { clock } from '../extras.js';
import { acquireRig, activeRigId, jobLink, readPtt, restoreVfo, RigBusy, snapshotVfo, target, type VfoSnapshot } from './rigs/index.js';
import { parseAddress, RigctldError } from './rigs/rigctld.js';
import { allPasses, doppler, loadTle, loadTransmitters, look, observerFor, primaryTransmitter, satInfo } from './sats.js';
import type { ScanLink } from './scanner.js';
import { Reply, type Ctx, type Feature } from './types.js';

class Bad extends Error {}
/** Thrown inside the run when stop() was asked for, so no further command goes out. */
class Stopped extends Error {}

export interface Side { nominalHz: number; hz: number; mode: string | null; set: number | null }
export interface TrackState {
  norad: number; sat: string; rig: number; aos: string; los: string; maxEl: number;
  status: 'waiting' | 'tracking' | 'done' | 'stopped' | 'error'; error?: string; note?: string;
  az: number | null; el: number | null; down: Side | null; up: Side | null; split: boolean | null;
  offsetHz: number; intervalS: number; updates: number; lastAt: string | null;
  /** true while the rig transmits (or PTT cannot be read): retunes are held */
  tx?: boolean;
  /** how putting the rig back went at the end */
  restore?: { ok: boolean; warnings: string[] };
}

/** Hamlib mode for a SatNOGS mode name. */
export function rigMode(m: string | null | undefined, fallback = 'FM'): string {
  const x = (m ?? '').toUpperCase();
  if (x.includes('FM')) return 'FM';
  if (x === 'USB' || x === 'LSB' || x === 'CW') return x;
  if (x.includes('SSB')) return 'USB';
  return fallback;
}

/** Retune only when the frequency moved by at least this much: FM channels are wide, a linear passband is not. */
export const minStep = (mode: string) => (mode === 'FM' ? 1000 : 20);

/** PTT unreadable this many cycles in a row ends tracking. */
export const PTT_FAIL_LIMIT = 5;

type Link = () => Promise<ScanLink>;
const trackers = new WeakMap<Log, Tracker>();

export class Tracker {
  state: TrackState;
  private stopFlag = false;
  done: Promise<void> = Promise.resolve();

  constructor(private log: Log, private cfg: Config, private link: Link, private release: () => void, init: Pick<TrackState, 'norad' | 'sat' | 'rig' | 'aos' | 'los' | 'maxEl' | 'offsetHz' | 'intervalS'>) {
    this.state = { ...init, status: 'waiting', az: null, el: null, down: null, up: null, split: null, updates: 0, lastAt: null };
  }

  start(): void { this.done = this.run(); }
  stop(): Promise<void> { this.stopFlag = true; return this.done; }

  /** A sleep that ends early on stop. */
  private async nap(ms: number): Promise<void> {
    const until = Date.now() + ms;
    while (!this.stopFlag && Date.now() < until) await new Promise((r) => setTimeout(r, Math.min(100, until - Date.now())));
  }

  /** Frequencies for a moment; null when the elements or the observer are gone. */
  compute(at: Date) {
    const t = loadTle(this.log).find((x) => x.norad === this.state.norad);
    const o = observerFor(this.cfg);
    if (!t || !o) return null;
    const l = look(satellite.twoline2satrec(t.line1, t.line2), o.obs, at);
    if (!l) return null;
    const txs = loadTransmitters(this.log).get(t.norad) ?? [];
    const info = satInfo(t, txs);
    const p = info.primary;
    // A linear transponder: the offset moves within the passband (inverting moves the uplink the other way)
    const off = this.state.offsetHz;
    const dn = p?.downlink, upl = p?.uplink;
    const linear = info.kind === 'Linear';
    // An inverting linear transponder turns the sideband around: its uplink is LSB unless SatNOGS names an uplink
    // mode (satInfo fills a missing uplink mode with the downlink's, USB, which would be wrong here)
    const invUp = linear && p?.invert;
    const rawUpMode = invUp ? primaryTransmitter(txs)?.uplinkMode ?? null : undefined;
    const side = (s: typeof dn, dir: 'down' | 'up', shift: number): Side | null => s ? {
      nominalHz: Math.round(s.hz + shift), hz: Math.round(doppler(s.hz + shift, l.rangeRate, dir)),
      mode: dir === 'up' && invUp ? rigMode(rawUpMode, 'LSB') : rigMode(s.mode, linear ? 'USB' : 'FM'), set: null,
    } : null;
    return { az: l.az, el: l.el, down: side(dn, 'down', off), up: side(upl, 'up', p?.invert ? -off : off) };
  }

  private async run(): Promise<void> {
    const s = this.state;
    let lastDown = 0, lastUp = 0, modeDone = false, pttFails = 0;
    let c: ScanLink | null = null;
    let snap: VfoSnapshot | null = null;
    let end: 'done' | 'stopped' | 'error' = 'stopped', error: string | undefined;
    // Every command goes through here: once stop is asked for, nothing more is sent (the restore excepted)
    const cmd = (x: string) => { if (this.stopFlag) throw new Stopped(); return c!.command(x); };
    /** PTT right now: true only when the rig says it is receiving. */
    let pttBad = false;
    const receiving = async () => {
      if (this.stopFlag) throw new Stopped();
      const p = await readPtt(c!);
      if (p === null) pttBad = true;
      return p === '0';
    };
    try {
      c = await this.link();
      try { snap = await snapshotVfo(c, { vfo: true, b: true }); } catch (e) {
        throw new Error(`could not read the rig before tracking, so nothing was changed: ${(e as Error).message}`);
      }
      while (!this.stopFlag) {
        const now = clock();
        if (now.getTime() > Date.parse(s.los) + 30_000) { end = 'done'; s.note = `Pass over at ${s.los.slice(11, 16)} UTC.`; break; }
        const here = this.compute(now);
        // Aim half an interval ahead: the frequency is right in the middle of the interval, not at its start
        const f = this.compute(new Date(now.getTime() + (s.intervalS * 1000) / 2));
        if (!f || !here) throw new Bad('lost the orbital elements or the station grid');
        s.az = Math.round(here.az); s.el = Math.round(here.el * 10) / 10;
        s.down = f.down ? { ...f.down, set: s.down?.set ?? null } : null;
        s.up = f.up ? { ...f.up, set: s.up?.set ?? null } : null;
        if (now.getTime() < Date.parse(s.aos) - 15_000) { s.status = 'waiting'; await this.nap(1000); continue; }
        s.status = 'tracking';
        pttBad = false;
        let tx = !(await receiving());
        if (!tx && s.down && Math.abs(s.down.hz - lastDown) >= minStep(s.down.mode ?? 'FM')) {
          if (await receiving()) {
            await cmd(`F ${s.down.hz}`);
            if (!modeDone && s.down.mode) { await cmd(`M ${s.down.mode} 0`).catch((e) => { if (e instanceof Stopped) throw e; }); }
            lastDown = s.down.hz; s.down.set = s.down.hz;
          } else tx = true;
        }
        if (!tx && s.up && s.split !== false && Math.abs(s.up.hz - lastUp) >= minStep(s.up.mode ?? 'FM')) {
          try {
            if (!modeDone) { await cmd('S 1 VFOB'); if (s.up.mode) await cmd(`X ${s.up.mode} 0`).catch((e) => { if (e instanceof Stopped) throw e; }); }
            if (await receiving()) {
              await cmd(`I ${s.up.hz}`);
              s.split = true; lastUp = s.up.hz; s.up.set = s.up.hz;
            } else tx = true;
          } catch (e) {
            if (!(e instanceof RigctldError) || e.code === undefined) throw e;
            s.split = false; s.note = 'The rig refused split, so only the downlink is tracked; set the uplink by hand.';
          }
        }
        s.tx = tx;
        if (pttBad) {
          pttFails++;
          if (pttFails >= PTT_FAIL_LIMIT) throw new Error(`PTT could not be read ${PTT_FAIL_LIMIT} times in a row, so tracking stopped (it never retunes without knowing the rig is receiving)`);
        } else pttFails = 0;
        if (!tx) {
          modeDone = true;
          s.updates++; s.lastAt = now.toISOString();
        }
        await this.nap(s.intervalS * 1000);
      }
    } catch (e) {
      if (!(e instanceof Stopped)) { end = 'error'; error = (e as Error).message; }
    } finally {
      if (c && snap) s.restore = await restoreVfo(c, snap, { splitOff: true });
      this.release();
      if (error !== undefined) s.error = error;
      s.status = end;
    }
  }
}

export async function arm(cfg: Config, log: Log, b: Record<string, unknown>, link?: Link): Promise<TrackState> {
  const norad = Number(b.norad);
  const t = loadTle(log).find((x) => x.norad === norad);
  if (!t) throw new Bad(`no orbital elements for NORAD ${b.norad}`);
  const rig = b.rig !== undefined ? Number(b.rig) : activeRigId(log);
  if (!rig) throw new Bad('no rig: set an active rig on the Rigs page');
  const tg = target(log, rig);
  if (!tg) throw new Bad('no such rig');
  if (!link) {
    if (tg.control !== 'rigctld') throw new Bad('this rig is not computer controlled');
    if (!parseAddress(tg.address)) throw new Bad('set the rigctld address (the shack Pi) for this rig first');
  }
  const o = observerFor(cfg);
  if (!o) throw new Bad('no live station grid to compute passes from');
  if (o.grid.trim().length < 6) throw new Bad(`the station grid ${o.grid} has only ${o.grid.trim().length} characters: a 4-character grid is up to 2 kHz off on 70 cm; set the 6-character grid in Station Profiles`);
  const now = clock().getTime();
  // The pass in progress, else the next one (a specific AOS when the page sends it)
  const passes = allPasses(log, o.obs, 48, now - 30 * 60_000).filter((p) => p.norad === norad && Date.parse(p.los) > now);
  const p = (b.aos ? passes.find((x) => Date.parse(x.aos) === Date.parse(String(b.aos))) : undefined) ?? passes[0];
  if (!p) throw new Bad('no pass of this satellite in the next two days');
  const info = satInfo(t, loadTransmitters(log).get(t.norad) ?? []);
  if (!info.primary?.downlink && !info.primary?.uplink) throw new Bad(`no frequencies known for ${info.sat}`);
  // Re-arming: the previous tracker finishes (and puts its rig back) before the new one starts
  const prev = trackers.get(log);
  if (prev && ['waiting', 'tracking'].includes(prev.state.status)) await prev.stop();
  else await prev?.done;
  const release = acquireRig(log, rig, 'the Doppler tracker');
  const own = link ? null : jobLink(log, rig);
  const intervalS = Math.min(10, Math.max(1, Number(b.intervalS ?? 2) || 2));
  const tr = new Tracker(log, cfg, link ?? own!.link, () => { own?.close(); release(); }, {
    norad, sat: info.sat, rig, aos: new Date(p.aos).toISOString(), los: new Date(p.los).toISOString(), maxEl: p.maxEl, offsetHz: 0, intervalS,
  });
  trackers.set(log, tr);
  tr.start();
  return tr.state;
}

export const currentTrack = (log: Log) => trackers.get(log);

const obj = async (c: Ctx) => { const b = await c.body(); return (b && typeof b === 'object' ? b : {}) as Record<string, unknown>; };
const wrap = (fn: (c: Ctx) => unknown) => async (c: Ctx) => {
  try { return await fn(c); } catch (e) { if (e instanceof Bad || e instanceof RigBusy) return new Reply(422, { error: e.message }); throw e; }
};

export const dopplerTrack: Feature = {
  name: 'doppler',
  routes: [
    { method: 'GET', path: '/api/sats/track', handle: ({ log }) => ({ track: trackers.get(log)?.state ?? null }) },
    { method: 'POST', path: '/api/sats/track', handle: wrap(async (c) => arm(c.cfg, c.log, await obj(c))) },
    {
      method: 'PUT', path: '/api/sats/track', handle: wrap(async (c) => {
        const tr = trackers.get(c.log);
        if (!tr) throw new Bad('nothing is armed');
        const b = await obj(c);
        if (b.offsetHz !== undefined) tr.state.offsetHz = Math.max(-100_000, Math.min(100_000, Math.round(Number(b.offsetHz) || 0)));
        return tr.state;
      }),
    },
    {
      method: 'POST', path: '/api/sats/track/stop', handle: wrap(async ({ log }) => {
        const tr = trackers.get(log);
        if (!tr) throw new Bad('nothing is armed');
        await tr.stop();
        return tr.state;
      }),
    },
  ],
  start: (_cfg, log) => () => { void trackers.get(log)?.stop(); },
};
