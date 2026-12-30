// Tune and SWR check: key a short, low-power carrier on the active radio and read its own meters (SWR, forward
// watts, ALC), at the current frequency or across a band (a sweep, a few seconds per point). Everything the radio
// had (frequency, mode, power) is put back afterwards, and the carrier is always unkeyed: in a finally block and by
// a watchdog timer, whatever fails in between. Refuses while the radio is already transmitting, and stops WSJT-X
// auto TX first so it does not start sending in the middle.
import { rustOwns } from '../owns.js';
import { recordTune } from './perf.js';
import { unreadableClass } from '../privileges.js';
import type { Log } from '../db.js';
import type { Config } from '../config.js';
import type { Feature } from './types.js';
import { Reply } from './types.js';
import { check60, is60m, RULE_60, spanOf } from '../rules60.js';
import { acquireRig, activeRigId, addressLink, getRig, jobLink, readLive, readPtt, receivingNow, restoreVfo, snapshotVfo, stopAllMorse, target, unkeyConfirmed, type CommandLink } from './rigs/index.js';
import { classAllows, ClassError, operatorClass } from './rigs/license.js';
import { bandMaxPower } from './rigs/power.js';
import { bandEdges, bandFromFreq } from '../qso.js';
import { bandOf, encode, hubFor, hubs } from './wsjtx.js';

export { classAllows };

/**
 * Where FM or AM may key up on the US bands, in kHz (47 CFR 97.305(c), Region 2). A plain carrier (what RTTY sends with
 * no data) is a test emission, legal on any authorized frequency for a short time (97.305(b), 97.3(c)(9)).
 */
const PHONE_KHZ: [number, number][] = [[1800, 2000], [3600, 4000], [7125, 7300], [14150, 14350], [18110, 18168], [21200, 21450], [24930, 24990], [28300, 29700], [50100, 54000], [144100, 148000], [222000, 225000], [420000, 450000], [902000, 928000], [1240000, 1300000]];
/** The mode to key at `hz`: the one asked for, or RTTY (a plain carrier) where FM or AM (8 kHz each side) would leave the phone segments. */
export function carrierMode(hz: number, mode: string): string {
  return mode === 'RTTY' || PHONE_KHZ.some(([lo, hi]) => hz / 1000 - 8 >= lo && hz / 1000 + 8 <= hi) ? mode : 'RTTY';
}
/** Hamlib's answers for a command the radio never carried out: invalid, not implemented, rejected, not available. */
const REFUSED = new Set([-1, -4, -9, -11]);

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
export async function runTune(c: CommandLink, o: { freqs: number[] | null; mode: string; level: number; seconds: number; watts?: number; licenseClass?: string; onStuck?: () => void; /** Halt was pressed since the tune was asked for. */ halted?: () => boolean }, onWait: (ms: number) => Promise<void> = sleep): Promise<{ points: TunePoint[]; warnings: string[] }> {
  const warnings: string[] = [];
  const ptt = await readPtt(c);
  if (ptt === null) throw new TuneError('could not tell whether the radio is transmitting, so nothing was keyed: try again');
  if (ptt !== '0') throw new TuneError('the radio is transmitting now; stop it first');
  const snap = await snapshotVfo(c);
  const lvl = await num(c, 'l RFPOWER');
  const points: TunePoint[] = [];
  // `keyed` is set BEFORE the key command: a timed-out reply may still have keyed the radio
  const all = o.freqs ?? [snap.a.freq];
  const targets = all.filter((f) => classAllows(o.licenseClass, f));
  if (!targets.length) throw new TuneError(`${(all[0]! / 1e6).toFixed(4)} MHz is outside a ${o.licenseClass} license's part of the band (47 CFR 97.301)`);
  if (targets.length < all.length) warnings.push(`Left out ${all.length - targets.length} of ${all.length} points: outside a ${o.licenseClass} license's part of the band.`);
  // US 60 m: judged on the frequency the radio is really on (a single-point tune keys where it is). Checked before
  // anything changes or the watchdog starts.
  for (const f of targets) {
    if (!bandFromFreq(String(f / 1e6))) throw new TuneError(`${(f / 1e6).toFixed(4)} MHz is outside the amateur bands`);
    if (!is60m(f)) continue;
    const sp = spanOf(f, o.mode);
    const why = sp ? check60(sp[0], sp[1], o.mode, o.watts ?? Infinity) : `${o.mode} is not allowed on 60m (${RULE_60}).`;
    if (why) throw new TuneError(why);
  }
  let keyed = false, everKeyed = false, stopped = false, stuck = false, over: () => void = () => {};
  // One unkey at a time, and none once the rescue (onStuck) has the radio: rigctld answers everyone from one memory, so
  // two loops side by side would each take the other's T 0 for the radio's own word.
  let going: Promise<void> | null = null;
  const unkey = (force = false): Promise<void> => {
    if (going) return going;
    if (stuck || (!keyed && !force)) return Promise.resolve();
    keyed = false;
    going = (async () => {
      if (!everKeyed) { await c.command('T 0').catch(() => {}); return; }
      // the radio's own word, not the command's OK: a radio that did not follow is still on the air
      if (await unkeyConfirmed(c, onWait)) return;
      stuck = true;
      warnings.push('could not unkey: check the radio');
      o.onStuck?.();
    })().finally(() => { going = null; });
    return going;
  };
  const ended = new Promise<void>((r) => { over = r; });
  const abort = async () => { stopped = true; await unkey(true); await ended; };
  const mayGo = () => { if (stopped || o.halted?.()) throw new TuneError(HALTED); };
  /** Stopped: an error before anything was keyed, else the end of the sweep. */
  const halt = () => { if (!everKeyed) mayGo(); return stopped || !!o.halted?.(); };
  running.add(abort);
  const dog = setTimeout(() => { stopped = true; void unkey(true); }, (o.freqs?.length ?? 1) * (o.seconds + 3) * 1000 + 5000);
  try {
    let set = '';
    mayGo();
    await c.command(`L RFPOWER ${o.level.toFixed(3)}`);
    for (const f of targets) {
      if (halt()) break;
      await c.command(`F ${f}`);
      const m = carrierMode(f, o.mode);
      if (m !== o.mode && !warnings.some((w) => w.includes('phone segment'))) warnings.push(`${o.mode} is legal only in the phone segments, so a plain carrier (RTTY) was used outside them.`);
      if (m !== set) { await c.command(`M ${m} 0`); set = m; }
      if (halt()) break;
      // asked again as it is written: a Halt may have come while it waited
      try { await c.command('T 1', () => { mayGo(); keyed = everKeyed = true; }); } catch (e) {
        if (e instanceof TuneError && everKeyed) break; // a sweep stopped between two points keeps what it measured
        throw e;
      }
      keyed = everKeyed = true; // one unkey too many does no harm, one too few does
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
      const off = !stuck;
      const med = (xs: number[]) => (xs.length ? [...xs].sort((a, b) => a - b)[xs.length >> 1]! : null);
      const fwd = med(fwds);
      const noRf = fwd !== null && fwd < 1;
      // a bad match makes the radio fold its power back below 1 W: that is an SWR problem, not a silent mode
      if (noRf && high !== null && fwd! > 0.1) { warnings.push(`The radio cut its power to ${fwd!.toFixed(1)} W, which it does into a bad match: SWR reads about ${high.toFixed(1)} at ${(f / 1e6).toFixed(3)} MHz.`); points.push({ freq: f, swr: Math.round(high * 100) / 100, fwd: Math.round(fwd! * 10) / 10, alc: med(alcs) }); break; }
      const swr = noRf ? null : med(swrs);
      points.push({ freq: f, swr: swr !== null ? Math.round(swr * 100) / 100 : null, fwd: fwd !== null ? Math.round(fwd * 10) / 10 : null, alc: med(alcs) });
      if (!off) break; // never retune or key again on a carrier that may still be on
      if (noRf && !warnings.some((w) => w.startsWith('No RF'))) warnings.push(`No RF out in ${set}: no SWR reading. Try another tune mode.`);
      if (swr !== null && swr >= 3) { warnings.push(`SWR ${swr.toFixed(1)} at ${(f / 1e6).toFixed(3)} MHz: stopped the tune there.`); break; }
    }
  } finally {
    clearTimeout(dog);
    try {
    await unkey(true); // always, whatever the flag says
    // never retune or raise the power on a carrier that may still be on
    const rx = !stuck && (everKeyed ? (await readPtt(c)) === '0' : await receivingNow(c, onWait));
    if (!rx) warnings.push('the radio may still be transmitting, so its frequency, mode and power were left as they are: check the radio');
    else {
      const back = await restoreVfo(c, snap).catch((e: Error) => ({ ok: false, warnings: [`frequency and mode could not be put back: ${e.message}`] }));
      warnings.push(...back.warnings);
      if (lvl !== null) await c.command(`L RFPOWER ${lvl.toFixed(3)}`).catch(() => warnings.push('power could not be put back'));
    }
    } finally { running.delete(abort); over(); }
  }
  return { points, warnings };
}

/**
 * The radio's own TUNE button (Hamlib's TUNE operation; on the IC-7100 it drives an external tuner such as an AH-4):
 * turns the tuner on, starts a tune, and follows PTT, SWR and power until the radio stops transmitting (20 s at most).
 * Refused outside the amateur bands, on 60 m (the tune carrier sits on the dial, not on a channel centre) and while
 * the radio is already transmitting.
 */
export async function pressTuner(c: CommandLink, onWait: (ms: number) => Promise<void> = sleep, licenseClass?: string, onStuck?: () => void, halted: () => boolean = () => false, band?: string): Promise<{ swr: number | null; fwd: number | null; keyed: boolean; warnings: string[] }> {
  const live = await readLive(c);
  // WSJT-X (or whoever sent as it) said this band: the radio's own dial decides
  if (band && bandOf(live.freq) !== band.toUpperCase()) throw new TuneError(`the radio is on ${(live.freq / 1e6).toFixed(4)} MHz, not on ${band.toLowerCase()}`);
  if (!bandFromFreq(String(live.freq / 1e6))) throw new TuneError(`${(live.freq / 1e6).toFixed(4)} MHz is outside the amateur bands`);
  if (!classAllows(licenseClass, live.freq)) throw new TuneError(`${(live.freq / 1e6).toFixed(4)} MHz is outside a ${licenseClass} license's part of the band (47 CFR 97.301)`);
  if (is60m(live.freq)) throw new TuneError(`the tuner's carrier would sit on the dial, not a channel centre (${RULE_60}): tune on 60m with the carrier above instead`);
  if (live.ptt === null) throw new TuneError('could not tell whether the radio is transmitting, so nothing was keyed: try again');
  if (live.ptt !== '0') throw new TuneError('the radio is transmitting now; stop it first');
  const warnings: string[] = [];
  /** Tuner and carrier off; says so (and hands the radio to `onStuck`) when the radio does not confirm it. */
  let going: Promise<void> | null = null, stopped = false, over: () => void = () => {};
  const off = (tuner = true): Promise<void> => going ??= (async () => {
    await c.command('T 0').catch(() => {}); // first: it must not wait for the tuner's answer
    if (tuner) { await c.command('U TUNER 0').catch(() => {}); warnings.push('the tuner was switched off: press TUNE once the radio is well again'); }
    if (await unkeyConfirmed(c, onWait)) return;
    warnings.push('the radio may still be transmitting: switch it off');
    onStuck?.();
  })();
  const ended = new Promise<void>((r) => { over = r; });
  const abort = async () => { stopped = true; await off(); await ended; };
  const mayGo = () => { if (stopped || halted()) throw new TuneError(HALTED); };
  running.add(abort);
  try {
  mayGo();
  try { await c.command('U TUNER 1'); } catch { /* some radios have no on/off: the TUNE press still works */ }
  let pressed = false;
  mayGo();
  try { await c.command('G TUNE', () => { mayGo(); pressed = true; }); } catch (e) {
    if (e instanceof TuneError && !pressed) throw e; // halted before it went out
    // refused outright: the radio did nothing and its tuner stays as it is. Anything else, or no answer, may have keyed.
    await off(!REFUSED.has((e as { code?: number }).code ?? 0));
    throw e;
  }
  let keyed = false, lost = 0, p: string | null = null, swr: number | null = null, fwd: number | null = null;
  for (let i = 0; i < 66 && !stopped; i++) { // 300 ms steps: 20 s at most
    await onWait(300);
    p = await readPtt(c);
    // one lost answer is no reason to stop a tune: three in a row are
    if (p === null) { if (++lost >= 3) break; continue; }
    lost = 0;
    if (p !== '0') {
      keyed = true;
      const s = await num(c, 'l SWR'), w = await num(c, 'l RFPOWER_METER_WATTS');
      if (w !== null) fwd = Math.max(fwd ?? 0, w);
      if (s !== null && s >= 1 && (w === null || w >= 1)) swr = s;
    } else if (keyed || i >= 10) break; // done, or it never keyed within 3 s
  }
  if (stopped) { warnings.push('the tune was stopped'); await off(); }
  else if (p === null) { warnings.push('PTT could not be read during the tune: check the radio'); await off(); }
  else if (p !== '0') await off(); // still going after 20 s
  else if (!keyed) warnings.push('the radio did not transmit: check that a tuner is connected and switched on');
  return { swr: swr !== null ? Math.round(swr * 100) / 100 : null, fwd: fwd !== null ? Math.round(fwd * 10) / 10 : null, keyed, warnings };
  } finally {
    if (going) await going; // a Halt's unkey under way: the radio is let go only after it, or it would cut the next tune
    running.delete(abort); over();
  }
}

export class TuneError extends Error {}
const HALTED = 'transmitting was stopped before the radio keyed';

/** Sweep points across a band's edges: `n` evenly spaced frequencies, rounded to 1 kHz. */
export function sweepFreqs(lo: number, hi: number, n: number): number[] {
  return Array.from({ length: n }, (_, i) => Math.round((lo + ((hi - lo) * i) / (n - 1)) / 1000) * 1000);
}

/** The operator's license class; undefined when none is known. Throws when one is set that cannot be read. */
function classOf(cfg: Config): string | undefined {
  const unread = unreadableClass();
  if (unread) throw new TuneError(unread);
  try {
    return operatorClass(cfg);
  } catch (e) {
    if (e instanceof ClassError) throw new TuneError(e.message);
    throw e;
  }
}

/** Why no tune may start on this rig now. A carrier being switched off on another radio is no reason. */
const busyNow = (log: Log, id: number): string | null => (stuckCarrier.get(log)?.has(id) ? 'the server is still switching off a tune carrier: wait until the radio answers, or switch it off' : tuning(log) ? 'a tune is already running' : null);
const mayStart = (log: Log, id: number) => { const why = closing(log) ? 'the server is stopping' : busyNow(log, id); if (why) throw new TuneError(why); };
const bandMax = (model: string, max: number, hz: number): number => bandMaxPower(model, max, hz) ?? max;

/** How often everything was told to stop: a tune asked for before that does not key any more. */
let stops = 0;
const closed = new WeakSet<Log>();
/** The server is stopping: nothing keys any more. */
export const closing = (log: Log): boolean => closed.has(log);
/** Is a tune, a sweep or the tuner at work (not only a carrier being switched off)? */
export const tuning = (log: Log): boolean => [...(going.get(log) ?? [])].some((id) => !stuckCarrier.get(log)?.has(id));
/** Tune carriers and TUNE presses on the air now. */
const running = new Set<() => Promise<void>>();

/** The server is stopping: every tune carrier comes off first (for at most `ms`). */
export async function stopTunes(ms = 4000, closing?: Log): Promise<void> {
  stops++;
  if (closing) closed.add(closing);
  if (!running.size) return;
  await Promise.race([Promise.allSettled([...running].map((f) => f())), new Promise((r) => setTimeout(r, ms))]);
}

/** Rigs whose carrier could not be switched off, until it is; no entry when there are none. */
export const stuckCarrier = new WeakMap<Log, Set<number>>();

/**
 * The link died with the carrier on. Keep trying on fresh connections, for as long as it takes, until the radio itself
 * says it is receiving; nothing else may use the rig meanwhile.
 */
export async function keepUnkeying(log: Log, rigId: number, done: () => void, tell: (text: string, level?: 'warn' | 'bad') => boolean | void, o: { everyMs?: number; link?: () => Promise<CommandLink>; /** After a restart: the radio may long be receiving, so it is asked before anything is sent. */ atStart?: boolean; what?: string } = {}): Promise<void> {
  const what = o.what ?? 'a tune carrier';
  const stuck = stuckCarrier.get(log) ?? new Set<number>();
  if (stuck.has(rigId)) return;
  stuckCarrier.set(log, stuck.add(rigId));
  let look = !!o.atStart, told = false, address = '';
  // `tell` answers false while nobody can see it (no WSJT-X linked yet after a restart): said again until somebody can
  const warn = () => { if (!told) told = tell(`The radio did not confirm that ${what} is off, and it may still be transmitting. Switch it off at the radio. The site keeps trying to stop it.`, 'bad') !== false; };
  if (!look) warn();
  try {
    for (;;) {
      // the rig was removed, or is no longer run through rigctld: there is nothing to reach. A log that cannot be read says neither.
      if (!o.link) try {
        const r = target(log, rigId);
        if (!r || r.control !== 'rigctld' || !r.address) return;
        address = r.address;
      } catch { /* the address of last time */ }
      const j = o.link ? { link: o.link, close: () => {} } : addressLink(address);
      try {
        const c = await j.link();
        // not at once: rigctld may still answer from the last run's own unkey
        if (look) { look = false; if (await receivingNow(c)) return; }
        warn();
        await c.command('T 0').catch((e) => { if ((e as { code?: number }).code === undefined) throw e; }); // refused, not lost: ask anyway
        if (await receivingNow(c)) break;
      } catch { look = false; warn(); } finally { j.close(); } // still down
      await new Promise((r) => { const t = setTimeout(r, o.everyMs ?? 1000); t.unref?.(); });
    }
    tell(`The radio answers again and ${what.replace(/^a /, 'the ')} is off. Check its frequency and power before transmitting.`, 'warn');
  } finally { stuck.delete(rigId); if (!stuck.size) stuckCarrier.delete(log); done(); }
}

/** Says it in the server's log once and on every linked WSJT-X; false while there is none to show it. */
export function teller(log: Log): (text: string, level?: 'warn' | 'bad') => boolean {
  let said = '';
  return (t, l) => {
    if (t !== said) console.error(said = t);
    const hub = hubs.get(log), all = [...(hub?.instances.values() ?? [])];
    for (const i of all) hub!.noteAnswer(i, t, l);
    return all.length > 0;
  };
}

/** A job has let go of a radio that would not stop transmitting: hold it and keep trying, as for a stuck tune carrier. */
export function rescue(log: Log, rigId: number): void {
  if (stuckCarrier.get(log)?.has(rigId)) return; // already at it
  let give = () => {};
  try { give = acquireRig(log, rigId, 'switching a tune carrier off'); } catch { /* someone has it: the carrier still has to come off */ }
  begin(log, rigId);
  marked(log, String(rigId));
  void keepUnkeying(log, rigId, () => { end(log, rigId); give(); }, teller(log), { what: 'its transmitter' });
}

/** Nothing here keys the radio before the operator has accepted the control operator warning. */
const mustAccept = (log: Log) => { if (!log.getState('operator.ack')) throw new TuneError('accept the operator warning first (Settings, Setup): nothing transmits before that'); };

/** Rigs with a tune, a tuner press or a rescue going: one that ends leaves the marks of the others. */
const going = new WeakMap<Log, Set<number>>();
const begin = (log: Log, id: number) => { const s = going.get(log) ?? new Set<number>(); going.set(log, s.add(id)); };
const end = (log: Log, id: number) => { const s = going.get(log); s?.delete(id); const other = [...(s ?? [])][0]; marked(log, other ? String(other) : ''); };
/** A job that keys the radio some other way (an SSTV picture): remembered over a restart until `keyingOver`. */
export const keying = (log: Log, id: number): void => { begin(log, id); marked(log, String(id)); };
export const keyingOver = end;
/** Remember (or forget) that a tune carrier is on. Never stands in the way of switching it off. */
const marked = (log: Log, v: string) => { try { log.setState('tune.keyed', v); } catch { /* the log is busy */ } };

async function tune(cfg: Config, log: Log, b: Record<string, unknown>): Promise<TuneResult> {
  mustAccept(log);
  const asked = stops, halted = () => stops !== asked;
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
  mayStart(log, id);
  const held = hubFor(log, cfg).heldReason(false);
  if (held) throw new TuneError(`transmitting is held: ${held}`);
  const release = acquireRig(log, id, 'the tune carrier');
  begin(log, id);
  // stop WSJT-X auto TX so it does not key up in the middle (it keeps its decodes; enable TX again afterwards)
  const hub = hubFor(log, cfg);
  await Promise.all([...hub.instances.values()].filter((i) => i.status?.txEnabled).map((i) => hub.send(i, encode.haltTx(i.id, true)).catch(() => {})));
  const j = jobLink(log, id);
  let stuck = false;
  try {
    const c = await j.link();
    marked(log, String(id)); // a server that dies now switches the carrier off when it starts again
    const r = await runTune(c, { freqs, mode, level: Math.round((watts / bandMax(rig.model, max, freqs?.[0] ?? (await readLive(c)).freq)) * 1000) / 1000, seconds, watts, licenseClass: classOf(cfg), halted,
      onStuck: () => { stuck = true; void keepUnkeying(log, id, () => { end(log, id); release(); }, teller(log)); } });
    const f0 = r.points[0]?.freq ?? 0;
    const out: TuneResult = { at: new Date().toISOString(), band: bandFromFreq(String(f0 / 1e6)) ?? '', mode, watts, ...r };
    // a busy log must not turn a finished tune into an error
    if (out.band) try { log.setState(`tune.${out.band}`, JSON.stringify(out)); recordTune(log, out); } catch (e) { out.warnings.push(`This reading was not saved: ${(e as Error).message}`); }
    return out;
  } finally { j.close(); if (!stuck) { end(log, id); release(); } } // a stuck carrier keeps the rig until it is off
}

async function tuner(cfg: Config, log: Log, band?: string) {
  mustAccept(log);
  const asked = stops, halted = () => stops !== asked;
  const id = activeRigId(log);
  const rig = id ? getRig(log, id) : undefined;
  if (!id || !rig) throw new TuneError('no active rig');
  mayStart(log, id);
  const held = hubFor(log, cfg).heldReason(false);
  if (held) throw new TuneError(`transmitting is held: ${held}`);
  const release = acquireRig(log, id, 'the tuner');
  begin(log, id);
  const hub = hubFor(log, cfg);
  await Promise.all([...hub.instances.values()].filter((i) => i.status?.txEnabled).map((i) => hub.send(i, encode.haltTx(i.id, true)).catch(() => {})));
  const j = jobLink(log, id);
  let stuck = false;
  try {
    const c = await j.link();
    marked(log, String(id)); // a server that dies now switches the carrier off when it starts again
    return { at: new Date().toISOString(), ...(await pressTuner(c, sleep, classOf(cfg), () => {
      stuck = true;
      void keepUnkeying(log, id, () => { end(log, id); release(); }, teller(log));
    }, halted, band)) };
  } finally { j.close(); if (!stuck) { end(log, id); release(); } } // a stuck carrier keeps the rig until it is off
}

/**
 * Auto-tune: when WSJT-X moves to another band the tuner is still matched for the old one (80 m on a 40 m match put
 * out 0 W), so the radio's TUNE is pressed once the band has held for 3 s and nothing is transmitting. HF and 6 m
 * only (VHF/UHF go to their own antenna), never on 60 m (the tuner's carrier would sit off a channel centre) and
 * never in WSPR or FST4W, whose band hopping runs unattended. State tune.auto: '0' turns it off.
 */
export const AUTO_TUNE_BANDS = new Set(['160M', '80M', '40M', '30M', '20M', '17M', '15M', '12M', '10M', '6M']);
/** In a part of the band that is only for voice (160 m and 6 m mix voice and digital). */
export const onPhone = (hz: number) => hz > 3_000_000 && hz < 30_000_000 && PHONE_KHZ.some(([lo, hi]) => hz / 1000 >= lo && hz / 1000 <= hi);
export const autoTuneWanted = (band: string, mode: string, on: boolean) => on && AUTO_TUNE_BANDS.has(band.toUpperCase()) && !/^(WSPR|FST4W)/i.test(mode);

export const tuneFeature: Feature = {
  name: 'tune',
  start: (cfg, log) => {
    const hub = hubFor(log, cfg);
    // the last run died in the middle of a tune: its carrier may still be on
    const left = Number(log.getState('tune.keyed') || 0);
    // nothing else gets the rig until it is off; not here when the Rust server has the radios
    let free = () => {};
    if (left && !rustOwns('radio')) { try { const give = acquireRig(log, left, 'switching a tune carrier off'); begin(log, left); free = () => { end(log, left); give(); }; } catch { /* someone has it: the carrier still has to come off */ } }
    if (left && !getRig(log, left)) free();
    if (left && !rustOwns('radio') && getRig(log, left)) void keepUnkeying(log, left, () => { end(log, left); free(); }, teller(log), { atStart: true });
    let timer: ReturnType<typeof setTimeout> | undefined;
    const listener = (inst: Parameters<typeof hub.bandListeners[number]>[0], band: string, mode: string) => {
      if (!autoTuneWanted(band, mode, log.getState('tune.auto') !== '0')) return;
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => {
        timer = undefined;
        const st = inst.status;
        if (!st || bandOf(st.dialHz) !== band || st.transmitting) return;
        // sent to a voice frequency (a spot, a memory): a carrier there lands on somebody's contact
        if (onPhone(st.dialHz)) { hub.noteAnswer(inst, `Not auto-tuned: ${(st.dialHz / 1e6).toFixed(3)} MHz is a voice frequency. Press Tune when it is clear.`); return; }
        if (hub.crowded()) return;
        tuner(cfg, log, band).then((r) => {
          const bad = r.warnings.find((w) => /may still be transmitting/.test(w)) ?? r.warnings.find((w) => /tuner was switched off/.test(w));
          if (bad) hub.noteAnswer(inst, `Auto-tune on ${band.toLowerCase()}: ${bad}.`, 'bad');
          else if (!r.keyed) hub.noteAnswer(inst, `Auto-tune on ${band.toLowerCase()}: the radio did not transmit. Press Tune.`, 'warn');
          else hub.noteAnswer(inst, `Auto-tuned on ${band.toLowerCase()}${r.swr !== null ? `: SWR ${r.swr.toFixed(1)}` : ''}.`, r.swr !== null && r.swr >= 2 ? 'warn' : undefined);
        }).catch((e) => hub.noteAnswer(inst, `Auto-tune on ${band.toLowerCase()} failed: ${(e as Error).message}`, 'warn'));
      }, 3000);
    };
    hub.bandListeners.push(listener);
    const cancel = () => { if (timer) clearTimeout(timer); timer = undefined; };
    // Halt ends CW too: the radio's keyer goes on by itself for as long as the text is
    const stopCw = (autoOnly: boolean) => {
      hub.haltEnds = null;
      if (autoOnly) return; // what is on the air may finish
      const calls = hub.calls;
      const tune = tuning(log), off = stopTunes(); // a tune, a sweep or the tuner
      const cw = stopAllMorse(log, { mayUnkey: () => hub.calls === calls });
      hub.haltEnds = Promise.all([cw, off]).then(([r]) => ({ ended: r.stopped > 0 || tune, bad: r.bad }));
      void cw.then(({ bad }) => { if (!bad) return; console.error(bad); for (const i of hub.instances.values()) hub.noteAnswer(i, bad, 'bad'); });
    };
    hub.haltListeners.push(cancel, stopCw);
    hub.mayBeKeyed = () => stuckCarrier.has(log) || running.size > 0;
    return () => { cancel(); hub.mayBeKeyed = null; hub.haltListeners = hub.haltListeners.filter((f) => f !== cancel && f !== stopCw); hub.bandListeners = hub.bandListeners.filter((f) => f !== listener); };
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
      method: 'GET', path: '/api/tune', handle: ({ log }) => Object.fromEntries((log.db.prepare("SELECT k, v FROM state WHERE k LIKE 'tune.%'").all() as { k: string; v: string }[]).flatMap((r) => {
        // tune.auto and tune.keyed are settings, not results
        try { const v = JSON.parse(r.v) as TuneResult | null; return v && typeof v === 'object' ? [[r.k.slice(5), v]] : []; } catch { return []; }
      })),
    },
  ],
};
