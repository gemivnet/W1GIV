// Doppler tracking over rigctld: armed for a satellite's next pass, it waits for AOS, then every few seconds sets the
// rig's receive frequency to the Doppler-shifted downlink and, when the rig takes split, the transmit frequency to
// the pre-shifted uplink, until LOS. It never retunes while the rig is transmitting. One satellite at a time.
import * as satellite from 'satellite.js';
import type { Config } from '../config.js';
import type { Log } from '../db.js';
import { clock } from '../extras.js';
import { activeRigId, target, watcher } from './rigs/index.js';
import { first, parseAddress, RigctldError } from './rigs/rigctld.js';
import { allPasses, doppler, loadTle, loadTransmitters, look, observerFor, satInfo } from './sats.js';
import type { ScanLink } from './scanner.js';
import { Reply, type Ctx, type Feature } from './types.js';

class Bad extends Error {}

export interface Side { nominalHz: number; hz: number; mode: string | null; set: number | null }
export interface TrackState {
  norad: number; sat: string; rig: number; aos: string; los: string; maxEl: number;
  status: 'waiting' | 'tracking' | 'done' | 'stopped' | 'error'; error?: string; note?: string;
  az: number | null; el: number | null; down: Side | null; up: Side | null; split: boolean | null;
  offsetHz: number; intervalS: number; updates: number; lastAt: string | null;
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

type Link = () => Promise<ScanLink>;
const trackers = new WeakMap<Log, Tracker>();
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

export class Tracker {
  state: TrackState;
  private stopFlag = false;
  done: Promise<void> = Promise.resolve();

  constructor(private log: Log, private cfg: Config, private link: Link, init: Pick<TrackState, 'norad' | 'sat' | 'rig' | 'aos' | 'los' | 'maxEl' | 'offsetHz' | 'intervalS'>) {
    this.state = { ...init, status: 'waiting', az: null, el: null, down: null, up: null, split: null, updates: 0, lastAt: null };
  }

  start(): void { this.done = this.run(); }
  stop(): Promise<void> { this.stopFlag = true; return this.done; }

  /** Frequencies for now; null when the elements or the observer are gone. */
  compute(at: Date) {
    const t = loadTle(this.log).find((x) => x.norad === this.state.norad);
    const o = observerFor(this.cfg);
    if (!t || !o) return null;
    const l = look(satellite.twoline2satrec(t.line1, t.line2), o.obs, at);
    if (!l) return null;
    const info = satInfo(t, loadTransmitters(this.log).get(t.norad) ?? []);
    const p = info.primary;
    // A linear transponder: the offset moves within the passband (inverting moves the uplink the other way)
    const off = this.state.offsetHz;
    const dn = p?.downlink, upl = p?.uplink;
    const side = (s: typeof dn, dir: 'down' | 'up', shift: number): Side | null => s ? {
      nominalHz: Math.round(s.hz + shift), hz: Math.round(doppler(s.hz + shift, l.rangeRate, dir)),
      mode: rigMode(s.mode, info.kind === 'Linear' ? 'USB' : 'FM'), set: null,
    } : null;
    return { az: l.az, el: l.el, down: side(dn, 'down', off), up: side(upl, 'up', p?.invert ? -off : off) };
  }

  private async run(): Promise<void> {
    const s = this.state;
    let lastDown = 0, lastUp = 0, modeDone = false;
    try {
      while (!this.stopFlag) {
        const now = clock();
        if (now.getTime() > Date.parse(s.los) + 30_000) { s.status = 'done'; s.note = `Pass over at ${s.los.slice(11, 16)} UTC.`; return; }
        const f = this.compute(now);
        if (!f) throw new Bad('lost the orbital elements or the station grid');
        s.az = Math.round(f.az); s.el = Math.round(f.el * 10) / 10;
        s.down = f.down ? { ...f.down, set: s.down?.set ?? null } : null;
        s.up = f.up ? { ...f.up, set: s.up?.set ?? null } : null;
        if (now.getTime() < Date.parse(s.aos) - 15_000) { s.status = 'waiting'; await sleep(1000); continue; }
        s.status = 'tracking';
        const c = await this.link();
        // Never retune under the operator's transmission
        let ptt = false;
        try { ptt = first(await c.command('t')) === '1'; } catch { /* a rig without PTT read: carry on */ }
        if (!ptt) {
          if (s.down && Math.abs(s.down.hz - lastDown) >= minStep(s.down.mode ?? 'FM')) {
            await c.command(`F ${s.down.hz}`);
            if (!modeDone && s.down.mode) { await c.command(`M ${s.down.mode} 0`).catch(() => undefined); }
            lastDown = s.down.hz; s.down.set = s.down.hz;
          }
          if (s.up && s.split !== false && Math.abs(s.up.hz - lastUp) >= minStep(s.up.mode ?? 'FM')) {
            try {
              if (!modeDone) { await c.command('S 1 VFOB'); if (s.up.mode) await c.command(`X ${s.up.mode} 0`).catch(() => undefined); }
              await c.command(`I ${s.up.hz}`);
              s.split = true; lastUp = s.up.hz; s.up.set = s.up.hz;
            } catch (e) {
              if (!(e instanceof RigctldError) || e.code === undefined) throw e;
              s.split = false; s.note = 'The rig refused split, so only the downlink is tracked; set the uplink by hand.';
            }
          }
          modeDone = true;
          s.updates++; s.lastAt = now.toISOString();
        }
        await sleep(s.intervalS * 1000);
      }
      s.status = 'stopped';
    } catch (e) {
      s.status = 'error';
      s.error = (e as Error).message;
    }
  }
}

export function arm(cfg: Config, log: Log, b: Record<string, unknown>, link?: Link): TrackState {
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
  const now = clock().getTime();
  // The pass in progress, else the next one (a specific AOS when the page sends it)
  const passes = allPasses(log, o.obs, 48, now - 30 * 60_000).filter((p) => p.norad === norad && Date.parse(p.los) > now);
  const p = (b.aos ? passes.find((x) => Date.parse(x.aos) === Date.parse(String(b.aos))) : undefined) ?? passes[0];
  if (!p) throw new Bad('no pass of this satellite in the next two days');
  const prev = trackers.get(log);
  if (prev && ['waiting', 'tracking'].includes(prev.state.status)) void prev.stop();
  const info = satInfo(t, loadTransmitters(log).get(t.norad) ?? []);
  if (!info.primary?.downlink && !info.primary?.uplink) throw new Bad(`no frequencies known for ${info.sat}`);
  const intervalS = Math.min(10, Math.max(1, Number(b.intervalS ?? 2) || 2));
  const tr = new Tracker(log, cfg, link ?? (() => watcher(log, rig).link()), {
    norad, sat: info.sat, rig, aos: new Date(p.aos).toISOString(), los: new Date(p.los).toISOString(), maxEl: p.maxEl, offsetHz: 0, intervalS,
  });
  trackers.set(log, tr);
  tr.start();
  return tr.state;
}

export const currentTrack = (log: Log) => trackers.get(log);

const obj = async (c: Ctx) => { const b = await c.body(); return (b && typeof b === 'object' ? b : {}) as Record<string, unknown>; };
const wrap = (fn: (c: Ctx) => unknown) => async (c: Ctx) => {
  try { return await fn(c); } catch (e) { if (e instanceof Bad) return new Reply(422, { error: e.message }); throw e; }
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
