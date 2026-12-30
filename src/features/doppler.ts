// Doppler tracking over rigctld: armed for a satellite's next pass, it waits for AOS, then every few seconds sets the
// rig's receive frequency to the Doppler-shifted downlink and, when the rig takes split, the transmit frequency to
// the pre-shifted uplink, until LOS. Each retune aims half an interval ahead, so the error is centred on the interval.
// One satellite at a time.
//
// Safety: it never retunes while the rig transmits (the IC-7100 is not full duplex): PTT is read before every F and
// I, and anything but '0' (including no answer) skips the retune; PTT unreadable five cycles in a row stops tracking.
// It can be armed only within ARM_LEAD_MS of AOS, and holds the rig's lease from arm to the end, on a connection of
// its own. Nothing is sent to the rig while waiting. At AOS it records VFO A and B (frequency, mode) and split; at the
// end (LOS, stop or error) it puts all of that back, but only if the rig is still where the tracker left it: when the
// operator retuned by hand during the pass, it only turns split off and leaves the rig on his frequency.
import * as satellite from 'satellite.js';
import type { Config } from '../config.js';
import type { Log } from '../db.js';
import { clock } from '../extras.js';
import { acquireRig, activeRigId, jobLink, readPtt, receiveWait, restoreVfo, RigBusy, rigHooks, snapshotVfo, target, waitReceiving, type VfoSnapshot } from './rigs/index.js';
import { first, parseAddress, RigctldError } from './rigs/rigctld.js';
import * as sats from './sats.js';
import { allPasses, doppler, loadTle, loadTransmitters, look, observerFor, primaryTransmitter, satInfo, type SatInfo, type Transmitter } from './sats.js';
import type { ScanLink } from './scanner.js';
import { Reply, type Ctx, type Feature } from './types.js';

class Bad extends Error {}
/** Thrown inside the run when stop() was asked for, so no further command goes out. */
class Stopped extends Error {}

export interface Side { nominalHz: number; hz: number; mode: string | null; set: number | null }
export interface TrackState {
  norad: number; sat: string; rig: number; aos: string; los: string; maxEl: number;
  /** The transponder followed, by its description, when it is not the first one (AO-7 mode A or B). */
  link?: string;
  status: 'waiting' | 'tracking' | 'done' | 'stopped' | 'error'; error?: string; note?: string;
  az: number | null; el: number | null; down: Side | null; up: Side | null; split: boolean | null;
  offsetHz: number; intervalS: number; updates: number; lastAt: string | null;
  /** true while the rig transmits (or PTT cannot be read): retunes are held */
  tx?: boolean;
  /** how putting the rig back went at the end */
  restore?: { ok: boolean; warnings: string[] };
  /** Receive only, on this downlink instead of the satellite's own (SSTV from the ISS on 437.550 MHz): no uplink. */
  listen?: { hz: number; mode: string; by?: string };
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

/** Arming is refused earlier than this before AOS: the rig stays free for the operator until the pass is close. */
export const ARM_LEAD_MS = 15 * 60_000;

/** At the end the rig counts as untouched when VFO A is this close to the last frequency the tracker set. */
export const MOVED_HZ = 100;

/** The uplink CTCSS tone a transmitter description asks for ("... CTCSS 67.0 Hz"), in Hz, or null. */
export function uplinkTone(description: string | undefined): number | null {
  const m = /CTCSS\s*([\d.]+)\s*Hz/i.exec(description ?? '');
  const hz = m ? Number(m[1]) : NaN;
  return hz >= 60 && hz <= 260 ? hz : null;
}

type Link = () => Promise<ScanLink>;
const trackers = new WeakMap<Log, Tracker>();

/**
 * Where an Earth station may transmit, in MHz: the segments of 47 CFR 97.209(b) from 17 m to 6 cm that satellites use (the
 * rule also lists 7.0 to 7.1 and 14.0 to 14.25 MHz), and the amateur band around each.
 */
const UPLINKS = [[18.068, 18.168, 18.068, 18.168], [21, 21.45, 21, 21.45], [24.89, 24.99, 24.89, 24.99], [28, 29.7, 28, 29.7], [144, 146, 144, 148],
  [435, 438, 420, 450], [1260, 1270, 1240, 1300], [2400, 2450, 2390, 2450], [5650, 5670, 5650, 5925]] as const;
/** The most a satellite's speed shifts a frequency (8 km/s), and half the width of an FM signal: both must fit in the band. */
const MOST_SHIFT = 2.7e-5, HALF_WIDTH_HZ = 8_000;
/**
 * Whether the transmit VFO may be put there (the nominal frequency, as the satellite hears it). The list of
 * frequencies is a download anybody can propose changes to, and the operator only presses PTT.
 */
export const uplinkOk = (hz: number): boolean => UPLINKS.some(([lo, hi, from, to]) => { const m = hz * MOST_SHIFT + HALF_WIDTH_HZ; return hz >= lo * 1e6 && hz <= hi * 1e6 && hz - m >= from * 1e6 && hz + m <= to * 1e6; });

export class Tracker {
  state: TrackState;
  private stopFlag = false;
  done: Promise<void> = Promise.resolve();

  constructor(private log: Log, private cfg: Config, private link: Link, private release: () => void, init: Pick<TrackState, 'norad' | 'sat' | 'rig' | 'aos' | 'los' | 'maxEl' | 'offsetHz' | 'intervalS' | 'link'>) {
    this.state = { ...init, status: 'waiting', az: null, el: null, down: null, up: null, split: null, updates: 0, lastAt: null };
  }

  start(): void { this.done = this.run(); }
  stop(): Promise<void> { this.stopFlag = true; return this.done; }

  /** A sleep that ends early on stop. */
  private async nap(ms: number): Promise<void> {
    const until = Date.now() + ms;
    while (!this.stopFlag && Date.now() < until) await new Promise((r) => setTimeout(r, Math.min(100, until - Date.now())));
  }

  /** Elements and transmitters, parsed once per data refresh (not on every retune). */
  private cached: { version: number; rec: satellite.SatRec; info: SatInfo; txs: Transmitter[] } | null = null;
  private sat() {
    sats.noticeData(this.log);
    if (this.cached && this.cached.version === sats.dataVersion) return this.cached;
    const t = loadTle(this.log).find((x) => x.norad === this.state.norad);
    if (!t) return null;
    const txs = loadTransmitters(this.log).get(t.norad) ?? [];
    const rec = satellite.twoline2satrec(t.line1, t.line2);
    // the frequencies stay those of the pass as it was armed: a download in the middle of it must not move the transmitter
    this.cached = this.cached ? { ...this.cached, version: sats.dataVersion, rec } : { version: sats.dataVersion, rec, info: satInfo(t, txs), txs };
    return this.cached;
  }

  /** Move within the passband. Refused when it would take the uplink off the satellite segments: split stays right. */
  setOffset(hz: number): void {
    const was = this.state.offsetHz, up = this.compute(clock())?.up;
    this.state.offsetHz = hz;
    if (up && !this.compute(clock())?.up) { this.state.offsetHz = was; throw new Bad(`an offset of ${hz} Hz would move the uplink off the satellite band`); }
  }

  /** Frequencies for a moment; null when the elements or the observer are gone. */
  compute(at: Date) {
    const sat = this.sat();
    const o = observerFor(this.cfg);
    if (!sat || !o) return null;
    const l = look(sat.rec, o.obs, at);
    if (!l) return null;
    const { txs, info } = sat;
    const ls = this.state.listen;
    if (ls) return { az: l.az, el: l.el, down: { nominalHz: ls.hz, hz: Math.round(doppler(ls.hz, l.rangeRate, 'down')), mode: ls.mode, set: null } as Side, up: null, refusedHz: null, toneHz: null };
    const p = this.state.link ? info.also?.find((x) => x.description === this.state.link) ?? info.primary : info.primary;
    // A linear transponder: the offset moves within the passband (inverting moves the uplink the other way)
    const off = this.state.offsetHz;
    const dn = p?.downlink, upl = p?.uplink;
    const linear = info.kind === 'Linear';
    // An inverting linear transponder turns the sideband around: its uplink is LSB unless SatNOGS names an uplink
    // mode (satInfo fills a missing uplink mode with the downlink's, USB, which would be wrong here)
    const invUp = linear && p?.invert;
    const rawUpMode = invUp ? (p === info.primary ? primaryTransmitter(txs) : txs.find((x) => x.uplinkLow !== null && x.uplinkLow === p.uplink?.lowHz))?.uplinkMode ?? null : undefined;
    const side = (s: typeof dn, dir: 'down' | 'up', shift: number): Side | null => s ? {
      nominalHz: Math.round(s.hz + shift), hz: Math.round(doppler(s.hz + shift, l.rangeRate, dir)),
      mode: dir === 'up' && invUp ? rigMode(rawUpMode, 'LSB') : rigMode(s.mode, linear ? 'USB' : 'FM'), set: null,
    } : null;
    const up = side(upl, 'up', p?.invert ? -off : off);
    return { az: l.az, el: l.el, down: side(dn, 'down', off), up: up && uplinkOk(up.nominalHz) ? up : null, refusedHz: up && !uplinkOk(up.nominalHz) ? up.nominalHz : null, toneHz: upl ? uplinkTone(p?.description) : null };
  }

  private async run(): Promise<void> {
    const s = this.state;
    let lastDown = 0, lastUp = 0, modeDone = false, upDone = false, splitOn = false, pttFails = 0, toneOn: string | null = null;
    // the note from before a refused step of the uplink, back when that is over
    let before: string | undefined;
    const stepTaken = () => { if (s.note?.startsWith('The rig refused the last step')) { s.note = before; before = undefined; } };
    let c: ScanLink | null = null;
    let snap: VfoSnapshot | null = null;
    let end: 'done' | 'stopped' | 'error' = 'stopped', error: string | undefined;
    // Every command goes through here: once stop is asked for, nothing more is sent (the restore excepted)
    const cmd = (x: string) => { if (this.stopFlag) throw new Stopped(); return c!.command(x); };
    /** PTT right now: true only when the rig says it is receiving. */
    let pttBad: boolean;
    const receiving = async () => {
      if (this.stopFlag) throw new Stopped();
      const p = await readPtt(c!);
      if (p === null) pttBad = true;
      return p === '0';
    };
    try {
      c = await this.link();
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
        // What to put back is read at AOS, not at arm: the operator may have used the rig until now
        if (!snap) {
          // reading both VFOs switches between them: not under a transmission
          let ptt: string | null = null;
          try { ptt = first(await cmd('t')).trim(); } catch (e) {
            if (e instanceof Stopped) throw e;
            if (!(e instanceof RigctldError) || e.code === undefined) throw new Error(`could not read the rig before tracking, so nothing was changed: ${(e as Error).message}`, { cause: e });
          }
          if (ptt !== '0') {
            if (ptt === null && ++pttFails >= PTT_FAIL_LIMIT) throw new Error(`PTT could not be read ${PTT_FAIL_LIMIT} times in a row, so tracking did not start`);
            if (ptt !== null) pttFails = 0;
            s.tx = ptt !== null;
            await this.nap(1000); continue;
          }
          pttFails = 0;
          try { snap = await snapshotVfo(c, { vfo: true, b: true }); } catch (e) {
            throw new Error(`could not read the rig before tracking, so nothing was changed: ${(e as Error).message}`, { cause: e });
          }
        }
        s.status = 'tracking';
        const warn = f.refusedHz === null ? null : `The uplink ${(f.refusedHz / 1e6).toFixed(3)} MHz is outside the segments for satellites (97.209), so it is not set. Do not transmit: the radio would send on the wrong frequency.`;
        if (warn) s.note = warn; else if (s.note?.startsWith('The uplink ')) s.note = undefined;
        pttBad = false;
        let tx = !(await receiving());
        if (!tx && s.down && Math.abs(s.down.hz - lastDown) >= minStep(s.down.mode ?? 'FM')) {
          if (await receiving()) {
            await cmd(`F ${s.down.hz}`);
            if (!modeDone && s.down.mode) { await cmd(`M ${s.down.mode} 0`).catch((e) => { if (e instanceof Stopped) throw e; }); }
            lastDown = s.down.hz; s.down.set = s.down.hz;
          } else tx = true;
        }
        if (s.up && lastUp && Math.abs(s.up.hz - lastUp) < minStep(s.up.mode ?? 'FM')) stepTaken(); // the last one accepted is right again
        if (!tx && s.up && s.split !== false && Math.abs(s.up.hz - lastUp) >= minStep(s.up.mode ?? 'FM')) {
          try {
            if (!upDone) {
              await cmd('S 1 VFOB'); splitOn = true; if (s.up.mode) await cmd(`X ${s.up.mode} 0`).catch((e) => { if (e instanceof Stopped) throw e; });
              // FM repeaters such as SO-50 and the ISS open only on a CTCSS tone: set it on the transmit VFO
              if (f.toneHz && toneOn === null) {
                toneOn = '';
                try {
                  await cmd('V VFOB');
                  toneOn = first(await cmd('\\get_func TONE')).trim() || '0';
                  await cmd(`\\set_ctcss_tone ${Math.round(f.toneHz * 10)}`);
                  await cmd('\\set_func TONE 1');
                  s.note = `Uplink tone ${f.toneHz.toFixed(1)} Hz set on the transmit VFO.`;
                } catch (e) {
                  if (e instanceof Stopped || !(e instanceof RigctldError) || e.code === undefined) throw e;
                  s.note = `The rig did not take the ${f.toneHz.toFixed(1)} Hz uplink tone; set it by hand.`;
                } finally { await c!.command('V VFOA').catch(() => undefined); }
              }
              upDone = true;
            }
            if (await receiving()) {
              await cmd(`I ${s.up.hz}`);
              s.split = true; lastUp = s.up.hz; s.up.set = s.up.hz;
              stepTaken();
            } else tx = true;
          } catch (e) {
            if (!(e instanceof RigctldError) || e.code === undefined) throw e;
            if (lastUp) {
              // it took the uplink before: split stays on the last one, and the next step tries again
              if (!s.note?.startsWith('The rig refused the last step')) before = s.note;
              s.note = `The rig refused the last step of the uplink, so it is still on ${(lastUp / 1e6).toFixed(4)} MHz. It is tried again.`;
            } else if (splitOn) {
              // in split with the old frequency on the transmit VFO: out of it again
              s.split = false;
              const off = await c!.command('S 0 VFOA').then(() => true, () => false);
              s.note = off ? 'The rig refused the uplink frequency, so split is off again and only the downlink is tracked; set the uplink by hand.'
                : 'The rig refused the uplink frequency and stayed in split. Do not transmit: it would send on the old frequency of VFO B.';
            } else {
              s.split = false; s.note = 'The rig refused split, so only the downlink is tracked; set the uplink by hand.';
            }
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
      stepTaken();
      // never retune a radio that transmits, or that cannot say
      if (c && snap) s.restore = await waitReceiving(c, receiveWait()) ? await putBack(c, snap, lastDown, toneOn) : { ok: false, warnings: ['the radio was transmitting (or PTT could not be read), so it was not put back: check the radio'] };
      s.tx = false;
      this.release();
      if (error !== undefined) s.error = error;
      s.status = end;
    }
  }
}

/** The end of a run: tone off again, then the rig as found at AOS, unless the operator retuned it meanwhile. */
export async function putBack(c: ScanLink, snap: VfoSnapshot, lastDown: number, toneOn: string | null): Promise<{ ok: boolean; warnings: string[] }> {
  const soft = async (x: string) => { try { await c.command(x); } catch { /* the restore below reports what failed */ } };
  if (toneOn === '0') { await soft('V VFOB'); await soft('\\set_func TONE 0'); await soft('V VFOA'); }
  if (lastDown) {
    let now: number | null = null;
    try { await c.command('V VFOA'); now = Math.round(Number(first(await c.command('f')))); } catch { /* unreadable: treated as moved */ }
    if (now === null || !Number.isFinite(now) || Math.abs(now - lastDown) > MOVED_HZ) {
      await soft('S 0 VFOA');
      const where = now && Number.isFinite(now) ? ` (${(now / 1e6).toFixed(4)} MHz)` : '';
      return { ok: true, warnings: [`The rig was retuned by hand during the pass${where}, so it was left there with split off.`] };
    }
  }
  return restoreVfo(c, snap, { splitOff: true });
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
  if (Date.parse(p.aos) - now > ARM_LEAD_MS) {
    throw new Bad(`the ${p.sat} pass rises at ${p.aos.slice(11, 16)} UTC; Doppler tracking can be armed from 15 minutes before AOS, so the rig stays yours until then`);
  }
  const info = satInfo(t, loadTransmitters(log).get(t.norad) ?? []);
  // receive only on a frequency the page names (SSTV): an amateur satellite downlink on 2 m or 70 cm
  const listenHz = b.listenHz === undefined ? undefined : Number(b.listenHz);
  if (listenHz !== undefined && !(Number.isInteger(listenHz) && ((listenHz >= 144e6 && listenHz <= 148e6) || (listenHz >= 420e6 && listenHz <= 450e6)))) throw new Bad('listenHz: a downlink in Hz, on 2 m or 70 cm');
  const listenMode = listenHz === undefined ? undefined : rigMode(typeof b.listenMode === 'string' ? b.listenMode : 'FM');
  if (listenHz === undefined && !info.primary?.downlink && !info.primary?.uplink) throw new Bad(`no frequencies known for ${info.sat}`);
  const follow = typeof b.link === 'string' && b.link !== info.primary?.description ? b.link : undefined;
  if (follow && !info.also?.some((x) => x.description === follow)) throw new Bad(`${info.sat} has no transponder called ${follow}`);
  // Re-arming: the previous tracker finishes (and puts its rig back) before the new one starts
  const prev = trackers.get(log);
  if (prev && ['waiting', 'tracking'].includes(prev.state.status)) await prev.stop();
  else await prev?.done;
  const release = acquireRig(log, rig, 'the Doppler tracker');
  const own = link ? null : jobLink(log, rig);
  const intervalS = Math.min(10, Math.max(1, Number(b.intervalS ?? 2) || 2));
  // the first retune of the pass takes WSJT-X off transmit; after that its dial only follows the shift
  let quieted = false;
  const ownLink = async () => { if (!quieted) { await rigHooks.quiet(log, rig); quieted = true; } return own!.link(); };
  const tr = new Tracker(log, cfg, link ?? ownLink, () => { own?.close(); release(); }, {
    norad, sat: info.sat, rig, aos: new Date(p.aos).toISOString(), los: new Date(p.los).toISOString(), maxEl: p.maxEl, offsetHz: 0, intervalS, ...(follow ? { link: follow } : {}),
  });
  if (listenHz !== undefined) tr.state.listen = { hz: listenHz, mode: listenMode!, ...(typeof b.by === 'string' ? { by: b.by.slice(0, 20) } : {}) };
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
        if (b.offsetHz !== undefined) tr.setOffset(Math.max(-100_000, Math.min(100_000, Math.round(Number(b.offsetHz) || 0))));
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
