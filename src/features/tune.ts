// Tune and SWR check: key a short, low-power carrier on the active radio and read its own meters (SWR, forward
// watts, ALC), at the current frequency or across a band (a sweep, a few seconds per point). Everything the radio
// had (frequency, mode, power) is put back afterwards, and the carrier is always unkeyed: in a finally block and by
// a watchdog timer, whatever fails in between. Refuses while the radio is already transmitting, and stops WSJT-X
// auto TX first so it does not start sending in the middle.
import { recordTune } from './perf.js';
import type { Log } from '../db.js';
import type { Config } from '../config.js';
import type { Feature } from './types.js';
import { Reply } from './types.js';
import { check60, is60m, RULE_60, spanOf } from '../rules60.js';
import { acquireRig, activeRigId, getRig, jobLink, readLive, readPtt, restoreVfo, snapshotVfo, type CommandLink } from './rigs/index.js';
import { bandMaxPower } from './rigs/power.js';
import { bandEdges, bandFromFreq } from '../qso.js';
import { bandOf, encode, hubFor } from './wsjtx.js';

export const TUNE_MODES = ['RTTY', 'FM', 'AM'] as const;
export interface TunePoint { freq: number; swr: number | null; fwd: number | null; alc: number | null }
export interface TuneResult { at: string; band: string; mode: string; watts: number; points: TunePoint[]; warnings: string[] }

const sleep = (ms: number): Promise<void> => new Promise((r) => setTimeout(r, ms));
const num = async (c: CommandLink, cmd: string): Promise<number | null> => {
  try { const v = Number((await c.command(cmd)).lines[0]); return Number.isFinite(v) ? v : null; } catch { return null; }
};

/**
 * Key at each frequency for `seconds` (the first 0.8 s is skipped while the power settles), reading the meters every
 * 300 ms; each point keeps its median SWR and forward power. `link` and `onWait` are for tests.
 */
export async function runTune(c: CommandLink, o: { freqs: number[] | null; mode: string; level: number; seconds: number; watts?: number; onStuck?: () => void }, onWait: (ms: number) => Promise<void> = sleep): Promise<{ points: TunePoint[]; warnings: string[] }> {
  const warnings: string[] = [];
  const ptt = await readPtt(c);
  if (ptt !== null && ptt !== '0') throw new TuneError('the radio is transmitting now; stop it first');
  const snap = await snapshotVfo(c);
  const lvl = await num(c, 'l RFPOWER');
  const points: TunePoint[] = [];
  // `keyed` is set BEFORE the key command: a timed-out reply may still have keyed the radio
  const targets = o.freqs ?? [snap.a.freq];
  // US 60 m: judged on the frequency the radio is really on (a single-point tune keys where it is). Checked before
  // anything changes or the watchdog starts.
  for (const f of targets) {
    if (!bandFromFreq(String(f / 1e6))) throw new TuneError(`${(f / 1e6).toFixed(4)} MHz is outside the amateur bands`);
    if (!is60m(f)) continue;
    const sp = spanOf(f, o.mode);
    const why = sp ? check60(sp[0], sp[1], o.mode, o.watts ?? Infinity) : `${o.mode} is not allowed on 60 m (${RULE_60}).`;
    if (why) throw new TuneError(why);
  }
  let keyed = false, everKeyed = false, stopped = false, stuck = false;
  const unkey = async (force = false) => {
    if (!keyed && !force) return;
    keyed = false;
    for (let i = 0; i < 3; i++) { try { await c.command('T 0'); stuck = false; return; } catch { /* retry */ } }
    stuck = true;
    warnings.push('could not unkey: check the radio');
    o.onStuck?.();
  };
  const dog = setTimeout(() => { stopped = true; void unkey(true); }, (o.freqs?.length ?? 1) * (o.seconds + 3) * 1000 + 5000);
  try {
    await c.command(`M ${o.mode} 0`);
    await c.command(`L RFPOWER ${o.level.toFixed(3)}`);
    for (const f of targets) {
      if (stopped) break;
      await c.command(`F ${f}`);
      keyed = everKeyed = true; await c.command('T 1');
      await onWait(800);
      const swrs: number[] = [], fwds: number[] = [], alcs: number[] = [];
      let high: number | null = null;
      const end = Date.now() + Math.max(400, o.seconds * 1000 - 800);
      do {
        const s = await num(c, 'l SWR'), w = await num(c, 'l RFPOWER_METER_WATTS'), a = await num(c, 'l ALC');
        // SWR means nothing without RF going out: only readings with at least 1 W forward count
        if (s !== null && s >= 1 && (w === null || w >= 1)) swrs.push(s);
        if (s !== null && s >= 3 && w !== null && w > 0.1) high = Math.max(high ?? 0, s);
        if (w !== null) fwds.push(w);
        if (a !== null) alcs.push(a);
        // a bad match: unkey now rather than hold the carrier into it
        if (s !== null && s >= 3 && w !== null && w >= 1) break;
        await onWait(300);
      } while (Date.now() < end && !stopped);
      await unkey();
      const med = (xs: number[]) => (xs.length ? [...xs].sort((a, b) => a - b)[xs.length >> 1]! : null);
      const fwd = med(fwds);
      const noRf = fwd !== null && fwd < 1;
      // a bad match makes the radio fold its power back below 1 W: that is an SWR problem, not a silent mode
      if (noRf && high !== null && fwd! > 0.1) { warnings.push(`The radio cut its power to ${fwd!.toFixed(1)} W, which it does into a bad match: SWR reads about ${high.toFixed(1)} at ${(f / 1e6).toFixed(3)} MHz.`); points.push({ freq: f, swr: Math.round(high * 100) / 100, fwd: Math.round(fwd! * 10) / 10, alc: med(alcs) }); break; }
      const swr = noRf ? null : med(swrs);
      points.push({ freq: f, swr: swr !== null ? Math.round(swr * 100) / 100 : null, fwd: fwd !== null ? Math.round(fwd * 10) / 10 : null, alc: med(alcs) });
      if (noRf && !warnings.some((w) => w.startsWith('No RF'))) warnings.push(`No RF out in ${o.mode}: no SWR reading. Try another tune mode.`);
      if (swr !== null && swr >= 3) { warnings.push(`SWR ${swr.toFixed(1)} at ${(f / 1e6).toFixed(3)} MHz: stopped the tune there.`); break; }
      if ((o.freqs?.length ?? 1) > 1) await onWait(400);
    }
  } finally {
    clearTimeout(dog);
    await unkey(true); // always, whatever the flag says
    if (!everKeyed && stuck) stuck = false;
    // never retune or raise the power on a carrier that may still be on
    const rx = !stuck && (await readPtt(c)) === '0';
    if (!rx) warnings.push('the radio may still be transmitting, so its frequency, mode and power were left as they are: check the radio');
    else {
      const back = await restoreVfo(c, snap).catch((e: Error) => ({ ok: false, warnings: [`frequency and mode could not be put back: ${e.message}`] }));
      warnings.push(...back.warnings);
      if (lvl !== null) await c.command(`L RFPOWER ${lvl.toFixed(3)}`).catch(() => warnings.push('power could not be put back'));
    }
  }
  return { points, warnings };
}

/**
 * The radio's own TUNE button (Hamlib's TUNE operation; on the IC-7100 it drives an external tuner such as an AH-4):
 * turns the tuner on, starts a tune, and follows PTT, SWR and power until the radio stops transmitting (20 s at most).
 * Refused outside the amateur bands, on 60 m (the tune carrier sits on the dial, not on a channel centre) and while
 * the radio is already transmitting.
 */
export async function pressTuner(c: CommandLink, onWait: (ms: number) => Promise<void> = sleep): Promise<{ swr: number | null; fwd: number | null; keyed: boolean; warnings: string[] }> {
  const live = await readLive(c);
  if (!bandFromFreq(String(live.freq / 1e6))) throw new TuneError(`${(live.freq / 1e6).toFixed(4)} MHz is outside the amateur bands`);
  if (is60m(live.freq)) throw new TuneError(`the tuner's carrier would sit on the dial, not a channel centre (${RULE_60}): tune on 60 m with the carrier above instead`);
  if (live.ptt !== null && live.ptt !== '0') throw new TuneError('the radio is transmitting now; stop it first');
  const warnings: string[] = [];
  try { await c.command('U TUNER 1'); } catch { /* some radios have no on/off: the TUNE press still works */ }
  await c.command('G TUNE');
  let keyed = false, swr: number | null = null, fwd: number | null = null;
  for (let i = 0; i < 66; i++) { // 300 ms steps: 20 s at most
    await onWait(300);
    const p = await readPtt(c);
    if (p !== null && p !== '0') {
      keyed = true;
      const s = await num(c, 'l SWR'), w = await num(c, 'l RFPOWER_METER_WATTS');
      if (w !== null) fwd = Math.max(fwd ?? 0, w);
      if (s !== null && s >= 1 && (w === null || w >= 1)) swr = s;
    } else if (keyed || i >= 10) break; // done, or it never keyed within 3 s
  }
  if (!keyed) warnings.push('the radio did not transmit: check that a tuner is connected and switched on');
  else if (await readPtt(c) !== '0') warnings.push('the radio is still transmitting after 20 s: check it');
  return { swr: swr !== null ? Math.round(swr * 100) / 100 : null, fwd: fwd !== null ? Math.round(fwd * 10) / 10 : null, keyed, warnings };
}

export class TuneError extends Error {}

/** Sweep points across a band's edges: `n` evenly spaced frequencies, rounded to 1 kHz. */
export function sweepFreqs(lo: number, hi: number, n: number): number[] {
  return Array.from({ length: n }, (_, i) => Math.round((lo + ((hi - lo) * i) / (n - 1)) / 1000) * 1000);
}

const BUSY = new WeakSet<Log>();
const bandMax = (model: string, max: number, hz: number): number => bandMaxPower(model, max, hz) ?? max;

/** Rigs whose carrier could not be switched off, until it is. */
export const stuckCarrier = new WeakMap<Log, string>();

/**
 * The link died with the carrier on. Keep trying on fresh connections, for as long as it takes, until the radio itself
 * says it is receiving; nothing else may use the rig meanwhile.
 */
export async function keepUnkeying(log: Log, rigId: number, done: () => void, tell: (text: string, level?: 'warn' | 'bad') => void, o: { everyMs?: number; link?: () => Promise<CommandLink> } = {}): Promise<void> {
  if (stuckCarrier.has(log)) return;
  stuckCarrier.set(log, new Date().toISOString());
  tell('The radio link dropped while a tune carrier was on, and the radio may still be transmitting. Switch it off at the radio. The site keeps trying to stop it.', 'bad');
  try {
    for (;;) {
      const j = o.link ? { link: o.link, close: () => {} } : jobLink(log, rigId);
      try {
        const c = await j.link();
        await c.command('T 0');
        if ((await readPtt(c)) === '0') break;
      } catch { /* still down */ } finally { j.close(); }
      await new Promise((r) => { const t = setTimeout(r, o.everyMs ?? 1000); t.unref?.(); });
    }
    tell('The radio answers again and the tune carrier is off. Check its frequency and power before transmitting.', 'warn');
  } finally { stuckCarrier.delete(log); done(); }
}

async function tune(cfg: Config, log: Log, b: Record<string, unknown>): Promise<TuneResult> {
  const id = activeRigId(log);
  const rig = id ? getRig(log, id) : undefined;
  if (!id || !rig) throw new TuneError('no active rig');
  const max = rig.maxPower;
  if (!max) throw new TuneError("set this rig's max power first, so watts can be turned into its power level");
  const watts = Number(b.watts ?? 10);
  if (!(watts >= 1 && watts <= Math.min(25, max))) throw new TuneError(`watts: 1 to ${Math.min(25, max)} (tuning needs little power)`);
  const seconds = Number(b.seconds ?? 3);
  if (!(seconds >= 1 && seconds <= 10)) throw new TuneError('seconds: 1 to 10');
  const mode = String(b.mode ?? 'RTTY').toUpperCase();
  if (!(TUNE_MODES as readonly string[]).includes(mode)) throw new TuneError(`mode: ${TUNE_MODES.join(', ')}`);
  let freqs: number[] | null = null;
  if (b.lo !== undefined || b.hi !== undefined) {
    const lo = Number(b.lo), hi = Number(b.hi), n = Number(b.points ?? 5);
    const bl = bandFromFreq(String(lo / 1e6));
    if (!(lo > 100_000 && hi > lo && bl && bl === bandFromFreq(String(hi / 1e6)))) throw new TuneError('lo and hi: two frequencies in one band');
    if (!(Number.isInteger(n) && n >= 2 && n <= 9)) throw new TuneError('points: 2 to 9');
    if (seconds > 4) throw new TuneError('a sweep keys up to 4 seconds a point');
    // keep the carrier (and its sidebands) off the band edges
    const e = bandEdges(bl);
    freqs = sweepFreqs(Math.max(lo, e ? e[0] * 1e6 + 3000 : lo), Math.min(hi, e ? e[1] * 1e6 - 3000 : hi), n);
  }
  // US 60 m rules and band edges are checked inside runTune, against the frequency the radio is really on
  if (BUSY.has(log)) throw new TuneError('a tune is already running');
  const held = hubFor(log, cfg).heldReason();
  if (held) throw new TuneError(`transmitting is held: ${held}`);
  const release = acquireRig(log, id, 'the tune carrier');
  BUSY.add(log);
  // stop WSJT-X auto TX so it does not key up in the middle (it keeps its decodes; enable TX again afterwards)
  const hub = hubFor(log, cfg);
  await Promise.all([...hub.instances.values()].filter((i) => i.status?.txEnabled).map((i) => hub.send(i, encode.haltTx(i.id, true)).catch(() => {})));
  const j = jobLink(log, id);
  let stuck = false;
  try {
    const c = await j.link();
    const r = await runTune(c, { freqs, mode, level: Math.round((watts / bandMax(rig.model, max, freqs?.[0] ?? (await readLive(c)).freq)) * 1000) / 1000, seconds, watts,
      onStuck: () => { stuck = true; void keepUnkeying(log, id, () => { release(); BUSY.delete(log); }, (t, l) => { for (const i of hub.instances.values()) hub.noteAnswer(i, t, l); }); } });
    const f0 = r.points[0]?.freq ?? 0;
    const out: TuneResult = { at: new Date().toISOString(), band: bandFromFreq(String(f0 / 1e6)) ?? '', mode, watts, ...r };
    if (out.band) { log.setState(`tune.${out.band}`, JSON.stringify(out)); recordTune(log, out); }
    return out;
  } finally { j.close(); if (!stuck) { release(); BUSY.delete(log); } } // a stuck carrier keeps the rig until it is off
}

async function tuner(cfg: Config, log: Log) {
  const id = activeRigId(log);
  const rig = id ? getRig(log, id) : undefined;
  if (!id || !rig) throw new TuneError('no active rig');
  if (BUSY.has(log)) throw new TuneError('a tune is already running');
  const held = hubFor(log, cfg).heldReason();
  if (held) throw new TuneError(`transmitting is held: ${held}`);
  const release = acquireRig(log, id, 'the tuner');
  BUSY.add(log);
  const hub = hubFor(log, cfg);
  await Promise.all([...hub.instances.values()].filter((i) => i.status?.txEnabled).map((i) => hub.send(i, encode.haltTx(i.id, true)).catch(() => {})));
  const j = jobLink(log, id);
  try { return { at: new Date().toISOString(), ...(await pressTuner(await j.link())) }; } finally { j.close(); release(); BUSY.delete(log); }
}

/**
 * Auto-tune: when WSJT-X moves to another band the tuner is still matched for the old one (80 m on a 40 m match put
 * out 0 W), so the radio's TUNE is pressed once the band has held for 3 s and nothing is transmitting. HF and 6 m
 * only (VHF/UHF go to their own antenna), never on 60 m (the tuner's carrier would sit off a channel centre) and
 * never in WSPR or FST4W, whose band hopping runs unattended. State tune.auto: '0' turns it off.
 */
export const AUTO_TUNE_BANDS = new Set(['160M', '80M', '40M', '30M', '20M', '17M', '15M', '12M', '10M', '6M']);
export const autoTuneWanted = (band: string, mode: string, on: boolean) => on && AUTO_TUNE_BANDS.has(band.toUpperCase()) && !/^(WSPR|FST4W)/i.test(mode);

export const tuneFeature: Feature = {
  name: 'tune',
  start: (cfg, log) => {
    const hub = hubFor(log, cfg);
    let timer: ReturnType<typeof setTimeout> | undefined;
    const listener = (inst: Parameters<typeof hub.bandListeners[number]>[0], band: string, mode: string) => {
      if (!autoTuneWanted(band, mode, log.getState('tune.auto') !== '0')) return;
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => {
        timer = undefined;
        const st = inst.status;
        if (!st || bandOf(st.dialHz) !== band || st.transmitting) return;
        tuner(cfg, log).then((r) => {
          if (!r.keyed) hub.noteAnswer(inst, `Auto-tune on ${band.toLowerCase()}: the radio did not transmit. Press Tune.`, 'warn');
          else hub.noteAnswer(inst, `Auto-tuned on ${band.toLowerCase()}${r.swr !== null ? `: SWR ${r.swr.toFixed(1)}` : ''}.`, r.swr !== null && r.swr >= 2 ? 'warn' : undefined);
        }).catch((e) => hub.noteAnswer(inst, `Auto-tune on ${band.toLowerCase()} failed: ${(e as Error).message}`, 'warn'));
      }, 3000);
    };
    hub.bandListeners.push(listener);
    const cancel = () => { if (timer) clearTimeout(timer); timer = undefined; };
    hub.haltListeners.push(cancel);
    return () => { cancel(); hub.haltListeners = hub.haltListeners.filter((f) => f !== cancel); hub.bandListeners = hub.bandListeners.filter((f) => f !== listener); };
  },
  routes: [
    {
      method: 'GET', path: '/api/tune/auto', handle: async (c) => ({ on: c.log.getState('tune.auto') !== '0' }),
    },
    {
      method: 'POST', path: '/api/tune/auto', handle: async (c) => {
        const b = (await c.body().catch(() => ({}))) as { on?: unknown };
        c.log.setState('tune.auto', b?.on === false ? '0' : '1');
        return { on: b?.on !== false };
      },
    },
    {
      // press the radio's TUNE button
      method: 'POST', path: '/api/tune/tuner', handle: async (c) => {
        try { return await tuner(c.cfg, c.log); } catch (e) {
          if (e instanceof TuneError || (e as Error).name === 'RigBusy' || /busy/.test((e as Error).message)) return new Reply(400, { error: (e as Error).message });
          return new Reply(502, { error: (e as Error).message });
        }
      },
    },
    {
      method: 'POST', path: '/api/tune', handle: async (c) => {
        let b: Record<string, unknown> = {};
        try { const x = await c.body(); if (x && typeof x === 'object') b = x as Record<string, unknown>; } catch { /* empty */ }
        try { return await tune(c.cfg, c.log, b); } catch (e) {
          if (e instanceof TuneError || (e as Error).name === 'RigBusy' || /busy/.test((e as Error).message)) return new Reply(400, { error: (e as Error).message });
          return new Reply(502, { error: (e as Error).message });
        }
      },
    },
    {
      // the last result per band
      method: 'GET', path: '/api/tune', handle: ({ log }) => Object.fromEntries((log.db.prepare("SELECT k, v FROM state WHERE k LIKE 'tune.%'").all() as { k: string; v: string }[]).map((r) => [r.k.slice(5), JSON.parse(r.v) as TuneResult])),
    },
  ],
};
