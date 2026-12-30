// SSTV on the Digital page: pictures from the radio's receive audio, and cards sent by the station app, one at a time,
// each only when the operator presses Send.
//
//   GET    /api/sstv                    where things stand: on or off, the radio, the station app, the picture coming
//                                       in, the one going out, the ISS
//   POST   /api/sstv/on   { band? }     Switch to SSTV: WSJT-X stops transmitting and stays held, the radio goes to the
//                                       band's SSTV frequency (ARRL band plan) in USB data mode; what it had is kept
//   POST   /api/sstv/off                Back to FT8: the radio as it was, WSJT-X free again
//   GET    /api/sstv/live.png           the picture coming in, as far as it has come
//   GET    /api/sstv/images             received and sent pictures, newest first (?dir=rx|tx, ?before=id, ?limit)
//   GET    /api/sstv/images/:id.png
//   POST   /api/sstv/images/:id/qso     { qsoId } the QSO logged from it
//   GET    /api/sstv/photos             the operator's photos for cards; POST one (the file as the body, ?name=)
//   GET    /api/sstv/photos/:id         DELETE /api/sstv/photos/:id
//   POST   /api/sstv/send               { mode, width, height, rgb (base64), kind, to? } one picture, now
//   POST   /api/sstv/stop               stop the picture going out (Halt on the Digital page does the same)
//   POST   /api/sstv/iss  { hz? }       listen to the ISS's next pass: Doppler on 437.550 (or 145.800) MHz FM, receive only
//   POST   /api/sstv/iss/stop
//   station app (Authorization: Bearer <its token>):
//   POST   /api/sstv/agent              its state; the answer says whether to send audio, a picture to play, or a stop
//   POST   /api/sstv/agent/audio        receive audio, 12 kHz mono 16-bit, base64
//   GET    /api/sstv/agent/wav/:id      the picture to play, as WAV
//
// Safety: a picture goes out only from Send, only while SSTV is on, only where the license class may send image
// (47 CFR 97.305(c), src/privileges.ts), and only when the radio says it is receiving. Sending holds the rig ("the
// SSTV sender"), so nothing else retunes or keys meanwhile. The station app keys and unkeys the radio itself and stops
// when the server has not answered for 10 s; the server also unkeys over its own rigctld link on Stop, Halt, a station
// app gone quiet, or a picture running 20 s past its length.
import { statfsSync } from 'node:fs';
import { dirname } from 'node:path';
import type { Config } from '../../config.js';
import type { Log } from '../../db.js';
import { clock } from '../../extras.js';
import { checkImagePrivileges, licenseClass, unreadableClass } from '../../privileges.js';
import { bandFromFreq } from '../../qso.js';
import { liveStation } from '../../stations.js';
import { currentTrack, arm } from '../doppler.js';
import { acquireRig, activeRigId, jobLink, readLive, RigBusy, rigHolder, rigHooks, receivingNow, setRig, target, unkeyConfirmed, watcher } from '../rigs/index.js';
import { closing, keying, keyingOver, rescue, teller } from '../tune.js';
import { allPasses, observerFor } from '../sats.js';
import { agentOf } from '../station.js';
import { Reply, type Ctx, type Feature } from '../types.js';
import { haltHooks, hubFor } from '../wsjtx.js';
import { Decoder, RATE, type Picture } from './decode.js';
import { encode, fit, transmissionSeconds, wav } from './encode.js';
import { MODES, imageSeconds, modeById, type Mode } from './modes.js';
import { png } from './png.js';

/** SSTV calling frequencies of the ARRL band plan (arrl.org/band-plan, read 2026-12-19), kHz, USB. */
export const SSTV_KHZ: Record<string, number> = { '80M': 3845, '40M': 7171, '20M': 14230, '15M': 21340, '10M': 28680 };
/** The ISS, and its SSTV downlinks: ARISS events of 2026 used 437.550 MHz (Robot 36), earlier ones 145.800 (PD 120). */
export const ISS_NORAD = 25544;
export const ISS_HZ = [437_550_000, 145_800_000];
/** Audio from the station app counts as live this long. */
const LIVE_MS = 10_000;
/** A queued picture the station app has not taken by then is dropped. */
const PICKUP_MS = 15_000;
/** The station app keys only after this much silence at the start of the file (the radio switches to transmit). */
const LEAD_MS = 300;
const HOLD_TEXT = 'SSTV is on: WSJT-X will not transmit until Back to FT8';

class Bad extends Error {}

interface OnState { since: string; band: string; freq: number; back: { freq: number; mode: string } }
interface Agent { at: number; listening: boolean; canPlay: boolean; device: string; error: string; audioAt: number; /** the picture it says it is playing */ playing: number | null }
interface Send {
  id: number; mode: Mode; seconds: number; wav: Buffer; to: string | null; kind: string; freq: number; rig: number;
  state: 'queued' | 'playing' | 'done' | 'stopped' | 'error'; error?: string;
  queuedAt: number; startedAt?: number; endedAt?: number; lastPoll: number; cancel: string | null;
  release: () => void; imageId: number;
  /** The station app was given it: the radio may be on the air. */
  given?: boolean;
  /** Settles once the radio is back on receive and the rig is free. */
  ended?: Promise<void>;
}
interface Run {
  dec: Decoder; live: Picture | null; liveAt: string | null; liveFreq: number | null; liveId: number | null;
  agent: Agent; send: Send | null; timer: ReturnType<typeof setInterval> | null;
  /** Pictures stopped here: the station app is told to stop any of them it says it is still playing. */
  cancelled: Set<number>;
  /** How often Halt or Stop was pressed. */
  stops: number;
  /** The receive audio taken in the last minute: when, and how many samples. */
  taken: { at: number; samples: number }[];
}

const runs = new WeakMap<Log, Run>();
function runOf(log: Log): Run {
  let r = runs.get(log);
  if (!r) {
    const run: Run = { dec: null!, live: null, liveAt: null, liveFreq: null, liveId: null, agent: { at: -Infinity, listening: false, canPlay: false, device: '', error: '', audioAt: -Infinity, playing: null }, send: null, timer: null, cancelled: new Set(), stops: 0, taken: [] };
    run.dec = new Decoder({
      start: (p) => { run.live = p; run.liveAt = clock().toISOString(); run.liveFreq = rigFreq(log); run.liveId = null; },
      done: (p) => { run.liveId = saveReceived(log, run, p); },
      id: (p, call) => { if (run.live === p && run.liveId) log.db.prepare('UPDATE sstv_images SET call = ? WHERE id = ?').run(call, run.liveId); },
    });
    runs.set(log, r = run);
  }
  return r;
}

export const onState = (log: Log): OnState | null => { try { return JSON.parse(log.getState('sstv.on') || 'null') as OnState | null; } catch { return null; } };
const rigFreq = (log: Log): number | null => { const id = activeRigId(log); return id ? watcher(log, id).state.freq ?? null : null; };
const issTrack = (log: Log) => { const t = currentTrack(log)?.state; return t && t.listen?.by === 'sstv' ? t : null; };
/** Decoding runs while SSTV is on or the ISS is being listened to, and never during our own picture. */
export function listening(log: Log): boolean {
  const r = runOf(log), t = issTrack(log);
  if (r.send && (r.send.state === 'queued' || r.send.state === 'playing')) return false;
  return !!onState(log) || !!(t && (t.status === 'waiting' || t.status === 'tracking'));
}

// Pictures are kept for ever and arrive on their own, so they stop while there is still room for the log.
const MIN_FREE = 2 ** 30;
function lowDisk(log: Log): boolean {
  const file = log.db.location();
  if (!file) return false;
  try { const f = statfsSync(dirname(file)); return f.bavail * f.bsize < Number(process.env.W1GIV_SSTV_MIN_FREE_BYTES || MIN_FREE); } catch { return false; }
}

// One post holds what the app's 10 s tap held; over a minute, no more than 1.5 times real time (a backlog after a stall fits).
const MAX_POST = 15 * RATE, WINDOW_MS = 60_000, MAX_WINDOW = 90 * RATE;
function tooMuch(run: Run, samples: number): boolean {
  if (samples > MAX_POST) return true;
  const now = performance.now();
  while (run.taken.length && now - run.taken[0]!.at >= WINDOW_MS) run.taken.shift();
  if (run.taken.reduce((n, x) => n + x.samples, samples) > MAX_WINDOW) return true;
  run.taken.push({ at: now, samples });
  return false;
}

function saveReceived(log: Log, run: Run, p: Picture): number | null {
  if (lowDisk(log)) return null;
  const m = p.mode;
  const r = log.db.prepare(`INSERT INTO sstv_images (at, dir, mode, freq, call, width, height, lines, partial, shift, png)
    VALUES (?, 'rx', ?, ?, ?, ?, ?, ?, ?, ?, ?)`).run(run.liveAt ?? clock().toISOString(), m.id, run.liveFreq, p.call, m.width, m.height, p.lines, p.partial ? 1 : 0,
    Math.round(p.shift * 10) / 10, png(m.width, m.height, p.rgb, p.lines));
  return Number(r.lastInsertRowid);
}

// ── switching ───────────────────────────────────────────────────────────────────────────────────────────────────
function rigOrBad(log: Log): number {
  const id = activeRigId(log);
  if (!id) throw new Bad('no active radio: pick one on the Rigs page');
  const t = target(log, id);
  if (!t || t.control !== 'rigctld') throw new Bad('the active radio is not computer controlled');
  return id;
}

/** Why our call may not send image at `freq` in `mode`, or null. */
export function sendRefusal(freq: number, mode: string, env: NodeJS.ProcessEnv = process.env): string | null {
  const fm = /FM/.test(mode), lsb = /LSB/.test(mode);
  const [lo, hi] = fm ? [freq - 8000, freq + 8000] : lsb ? [freq - 2400, freq - 1000] : [freq + 1000, freq + 2400];
  return unreadableClass(env) ?? checkImagePrivileges(licenseClass(env), lo, hi);
}

export async function switchOn(cfg: Config, log: Log, b: Record<string, unknown>): Promise<OnState> {
  const id = rigOrBad(log);
  const w = watcher(log, id);
  await w.touch();
  const cur = w.state.freq;
  const prev = onState(log);
  const band = typeof b.band === 'string' && b.band ? b.band.toUpperCase() : cur ? bandFromFreq(String(cur / 1e6)) ?? '' : '';
  const khz = SSTV_KHZ[band];
  if (!khz) throw new Bad(`${band ? `No SSTV frequency on ${band.toLowerCase()}` : 'The radio is not on an amateur band'}: pick ${Object.keys(SSTV_KHZ).map((x) => x.toLowerCase()).join(', ')}.`);
  if (!prev && (!cur || w.state.status !== 'online')) throw new Bad('the radio does not answer, so nothing was changed');
  const run = runOf(log);
  if (run.send && (run.send.state === 'queued' || run.send.state === 'playing')) throw new Bad('a picture is going out: stop it first');
  const hub = hubFor(log, cfg);
  hub.jobTookRadio();
  hub.holds.set('sstv', HOLD_TEXT);
  const state: OnState = { since: prev?.since ?? clock().toISOString(), band, freq: khz * 1000, back: prev?.back ?? { freq: cur!, mode: w.state.mode ?? 'PKTUSB' } };
  try {
    await setRig(log, id, { freq: khz * 1000, mode: 'PKTUSB' });
  } catch (e) {
    if (!prev) hub.holds.delete('sstv');
    throw new Bad(`the radio could not be set to ${khz / 1000} MHz: ${(e as Error).message}`);
  }
  log.setState('sstv.on', JSON.stringify(state));
  run.dec.reset();
  log.event('sstv', true, `SSTV on, ${(khz / 1000).toFixed(3)} MHz`);
  return state;
}

export async function switchOff(cfg: Config, log: Log): Promise<{ freq: number; mode: string } | null> {
  const s = onState(log);
  if (!s) { hubFor(log, cfg).holds.delete('sstv'); return null; }
  const run = runOf(log);
  if (run.send && (run.send.state === 'queued' || run.send.state === 'playing')) await stopSend(log, 'Back to FT8 pressed');
  const id = rigOrBad(log);
  try {
    await setRig(log, id, { freq: s.back.freq, mode: s.back.mode });
  } catch (e) {
    throw new Bad(`the radio could not be put back to ${(s.back.freq / 1e6).toFixed(3)} MHz, so SSTV stays on: ${(e as Error).message}`);
  }
  log.setState('sstv.on', '');
  hubFor(log, cfg).holds.delete('sstv');
  run.dec.reset();
  log.event('sstv', true, `Back to FT8, ${(s.back.freq / 1e6).toFixed(3)} MHz`);
  return s.back;
}

// ── sending ─────────────────────────────────────────────────────────────────────────────────────────────────────
let nextSend = 1;

export async function startSend(cfg: Config, log: Log, b: Record<string, unknown>): Promise<Send> {
  const on = onState(log);
  if (!on) throw new Bad('Switch to SSTV first');
  if (!log.getState('operator.ack')) throw new Bad('accept the operator warning first (Settings, Setup): nothing transmits before that');
  if (closing(log)) throw new Bad('the server is stopping');
  const run = runOf(log);
  if (run.send && (run.send.state === 'queued' || run.send.state === 'playing')) throw new Bad('a picture is already going out');
  const m = modeById(String(b.mode ?? ''));
  if (!m) throw new Bad(`unknown mode ${String(b.mode)}`);
  if (!m.send) throw new Bad(`${m.name} is receive only here: over three minutes of full carrier`);
  const width = Number(b.width), height = Number(b.height);
  if (!(Number.isInteger(width) && Number.isInteger(height) && width >= 16 && height >= 16 && width <= 800 && height <= 616)) throw new Bad('width and height: the picture size, up to 800 x 616');
  const data = Buffer.from(String(b.rgb ?? ''), 'base64');
  if (data.length !== width * height * 3) throw new Bad(`rgb: ${width * height * 3} bytes of RGB expected, got ${data.length}`);
  const to = typeof b.to === 'string' && /^[A-Z0-9/]{3,12}$/i.test(b.to.trim()) ? b.to.trim().toUpperCase() : null;
  const kind = ['cq', 'reply', '73', 'photo'].includes(String(b.kind)) ? String(b.kind) : 'photo';
  const a = run.agent, stops = run.stops;
  if (clock().getTime() - a.at > LIVE_MS) throw new Bad('the station app is not connected, so nothing can be sent');
  if (!a.canPlay) throw new Bad('the station app is too old to send SSTV: it updates itself when the station is idle');
  if (a.playing !== null) throw new Bad('the station app is still finishing the last picture: try again in a moment');
  const held = hubFor(log, cfg).heldReason(false);
  if (held) throw new Bad(`transmitting is held: ${held}`);
  const id = rigOrBad(log);
  // the rig for the whole picture: nothing retunes or keys meanwhile, and WSJT-X is held (heldReason)
  let release: () => void;
  try { release = acquireRig(log, id, 'the SSTV sender'); } catch (e) { if (e instanceof RigBusy) throw new Bad(e.message); throw e; }
  try {
    await rigHooks.quiet(log, id);
    const j = jobLink(log, id);
    let live;
    try { live = await readLive(await j.link()); } finally { j.close(); }
    const ptt = live.ptt ?? null;
    if (ptt === null) throw new Bad('could not tell whether the radio is transmitting, so nothing was sent');
    if (ptt !== '0') throw new Bad('the radio is transmitting: wait until it stops');
    const why = sendRefusal(live.freq, live.mode ?? 'USB');
    if (why) throw new Bad(why);
    if (!/^(PKT)?USB$/.test(live.mode ?? '') && !/FM/.test(live.mode ?? '')) throw new Bad(`the radio is in ${live.mode ?? 'an unknown mode'}: SSTV goes out in USB (data), or FM on VHF`);
    if (run.stops !== stops || closing(log)) throw new Bad('transmitting was stopped before the picture went out');
    // the FSK ID: the call of the station profile in use now
    const call = liveStation(cfg.stations)?.callsign ?? '';
    const pic = fit({ width, height, data: new Uint8Array(data) }, m.width, m.height);
    const pcm = encode(m, pic, call, { leadMs: LEAD_MS });
    const seconds = Math.round((transmissionSeconds(m, call) + LEAD_MS / 1000) * 10) / 10;
    const r = log.db.prepare(`INSERT INTO sstv_images (at, dir, mode, freq, call, peer, width, height, lines, partial, kind, state, png)
      VALUES (?, 'tx', ?, ?, ?, ?, ?, ?, ?, 0, ?, 'queued', ?)`).run(clock().toISOString(), m.id, live.freq, call || null, to, m.width, m.height, m.height, kind, png(m.width, m.height, pic.data));
    const s: Send = {
      id: nextSend++, mode: m, seconds, wav: wav(pcm), to, kind, freq: live.freq, rig: id, state: 'queued', queuedAt: clock().getTime(), lastPoll: clock().getTime(),
      cancel: null, release, imageId: Number(r.lastInsertRowid),
    };
    run.send = s;
    run.dec.reset();
    log.event('sstv', true, `Sending ${m.name}${to ? ` to ${to}` : ''} on ${(live.freq / 1e6).toFixed(3)} MHz`);
    return s;
  } catch (e) { release(); throw e; }
}

/** Unkey over the server's own link to the radio: a second way off, whatever the station app is doing. False when the radio did not confirm it. */
async function unkey(log: Log, rig: number, twice: boolean): Promise<boolean> {
  const j = jobLink(log, rig);
  try {
    const c = await j.link();
    if (!await unkeyConfirmed(c)) return false;
    if (!twice) return true;
    // the app unkeys over the same rigctld about a second later, which the radio's word could be mistaken for
    await new Promise((r) => setTimeout(r, 1200));
    return await receivingNow(c);
  } catch { return false; } finally { j.close(); }
}

function finish(log: Log, s: Send, state: 'done' | 'stopped' | 'error', why?: string): Promise<void> {
  if (s.state === 'done' || s.state === 'stopped' || s.state === 'error') return s.ended ?? Promise.resolve();
  if (state !== 'done') runOf(log).cancelled.add(s.id);
  s.state = state; s.endedAt = clock().getTime();
  if (why) s.error = why;
  // first: a log that is busy must not stand in its way. Released only once the radio is known to be receiving again.
  // One the app never got has keyed nothing. After one that ran to its end the app has seen the radio receive: what
  // transmits then is the operator, at the microphone.
  const free = () => { s.release(); runOf(log).dec.reset(); };
  // An app that says it is not sure (`why`) is not taken at its word.
  const sure = state === 'done' && !why;
  s.ended = !s.given ? Promise.resolve().then(free) : unkey(log, s.rig, !sure).then((off) => {
    free(); keyingOver(log, s.rig);
    if (off) return;
    if (sure) {
      const text = 'The radio is transmitting after the picture ended. If that is not you, switch it off at the radio.';
      teller(log)(text, 'bad');
      noted(() => log.event('sstv', false, text));
      return;
    }
    rescue(log, s.rig);
    noted(() => log.event('sstv', false, 'The radio did not confirm it went back to receive after a picture'));
  });
  noted(() => log.db.prepare('UPDATE sstv_images SET state = ? WHERE id = ?').run(state === 'done' ? 'sent' : state, s.imageId));
  noted(() => log.event('sstv', state === 'done', state === 'done' ? `Sent ${s.mode.name}${s.to ? ` to ${s.to}` : ''}` : `${s.mode.name} picture ${state}: ${why ?? ''}`));
  return s.ended;
}
/** Written if the log takes it. */
const noted = (f: () => void): void => { try { f(); } catch (e) { console.error('sstv:', (e as Error).message); } };

export async function stopSend(log: Log, why: string): Promise<boolean> {
  runOf(log).stops++;
  const s = runOf(log).send;
  if (!s || !(s.state === 'queued' || s.state === 'playing')) return false;
  s.cancel = why;
  // Halt never waits for the station app: unkey now, and the app stops playing at its next poll
  await finish(log, s, 'stopped', why);
  return true;
}

/** Every second: a picture the app never took, an app gone quiet mid-picture, a picture far past its length. */
function watchdog(log: Log): void {
  const s = runOf(log).send, now = clock().getTime();
  if (!s) return;
  if (s.state === 'queued' && now - s.queuedAt > PICKUP_MS) void finish(log, s, 'error', 'the station app did not take the picture');
  else if (s.state === 'playing' && now - s.lastPoll > LIVE_MS) void finish(log, s, 'error', 'the station app stopped answering in the middle of the picture');
  else if (s.state === 'playing' && s.startedAt && now - s.startedAt > (s.seconds + 20) * 1000) void finish(log, s, 'error', 'the picture ran past its length');
}

// ── the station app ─────────────────────────────────────────────────────────────────────────────────────────────
interface AgentBody { listening?: boolean; canPlay?: boolean; device?: string; error?: string; playing?: { id?: number; state?: string; error?: string } }

export function agentPoll(log: Log, b: AgentBody) {
  const run = runOf(log), a = run.agent, now = clock().getTime();
  a.at = now; a.listening = !!b.listening; a.canPlay = b.canPlay === true;
  a.device = typeof b.device === 'string' ? b.device.slice(0, 80) : ''; a.error = typeof b.error === 'string' ? b.error.slice(0, 200) : '';
  const s = run.send, p = b.playing;
  a.playing = p && p.state === 'playing' && typeof p.id === 'number' ? p.id : null;
  if (s && p && p.id === s.id) {
    s.lastPoll = now;
    if (p.state === 'playing' && s.state === 'queued') { s.state = 'playing'; s.startedAt = now; noted(() => log.db.prepare("UPDATE sstv_images SET state = 'playing' WHERE id = ?").run(s.imageId)); }
    else if (p.state === 'done') void finish(log, s, 'done', typeof p.error === 'string' && p.error ? p.error.slice(0, 200) : undefined);
    else if (p.state === 'stopped' || p.state === 'error') void finish(log, s, p.state === 'error' ? 'error' : 'stopped', typeof p.error === 'string' ? p.error.slice(0, 200) : 'stopped by the station app');
  }
  const out: { listen: boolean; pollMs: number; job?: { id: number; seconds: number }; cancel?: number } = { listen: listening(log), pollMs: s && (s.state === 'queued' || s.state === 'playing') ? 1000 : listening(log) ? 1000 : 3000 };
  if (s && s.state === 'queued' && !s.cancel && a.playing === null) { if (!s.given) { s.given = true; keying(log, s.rig); } out.job = { id: s.id, seconds: s.seconds }; }
  if (a.playing !== null && run.cancelled.has(a.playing)) out.cancel = a.playing;
  return out;
}

export function agentAudio(log: Log, b: { rate?: unknown; pcm?: unknown }): number {
  const run = runOf(log);
  run.agent.audioAt = clock().getTime();
  if (Number(b.rate) !== RATE || typeof b.pcm !== 'string') return 0;
  if (!listening(log)) return 0;
  const bytes = Buffer.from(b.pcm, 'base64');
  const pcm = new Int16Array(bytes.length >> 1);
  for (let i = 0; i < pcm.length; i++) pcm[i] = bytes.readInt16LE(i * 2);
  if (tooMuch(run, pcm.length)) return 0;
  run.dec.push(pcm);
  return pcm.length;
}

// ── status ──────────────────────────────────────────────────────────────────────────────────────────────────────
export function status(cfg: Config, log: Log) {
  const run = runOf(log), on = onState(log), now = clock().getTime();
  const id = activeRigId(log), st = id ? watcher(log, id).state : null;
  const p = run.live, s = run.send, t = issTrack(log);
  const o = observerFor(cfg);
  let next: { aos: string; los: string; maxEl: number } | null = null;
  try {
    const ps = o ? allPasses(log, o.obs, 48, now - 15 * 60_000).filter((x) => x.norad === ISS_NORAD && Date.parse(x.los) > now) : [];
    if (ps[0]) next = { aos: new Date(ps[0].aos).toISOString(), los: new Date(ps[0].los).toISOString(), maxEl: Math.round(ps[0].maxEl) };
  } catch { next = null; }
  return {
    on,
    held: id ? rigHolder(log, id) ?? null : null,
    bands: Object.entries(SSTV_KHZ).map(([band, khz]) => ({ band, freq: khz * 1000, refused: sendRefusal(khz * 1000, 'PKTUSB') })),
    rig: st && st.status === 'online' && st.freq ? { freq: st.freq, mode: st.mode ?? null, band: bandFromFreq(String(st.freq / 1e6)) ?? null, refused: sendRefusal(st.freq, st.mode ?? 'USB') } : null,
    station: { online: now - run.agent.at < LIVE_MS, audio: now - run.agent.audioAt < LIVE_MS, listening: run.agent.listening, canPlay: run.agent.canPlay, device: run.agent.device || null, error: run.agent.error || null },
    listening: listening(log),
    live: p && !p.done ? { mode: p.mode.id, name: p.mode.name, width: p.mode.width, height: p.mode.height, lines: p.lines, at: run.liveAt, shift: Math.round(p.shift), seconds: imageSeconds(p.mode) } : null,
    last: run.liveId,
    send: s ? { id: s.id, mode: s.mode.id, name: s.mode.name, to: s.to, kind: s.kind, state: s.state, seconds: s.seconds, error: s.error ?? null, imageId: s.imageId,
      elapsedS: s.startedAt ? Math.round(((s.endedAt ?? now) - s.startedAt) / 100) / 10 : 0, endedAt: s.endedAt ? new Date(s.endedAt).toISOString() : null } : null,
    iss: { track: t, next, freqs: ISS_HZ },
    modes: MODES.map((m) => ({ id: m.id, name: m.name, width: m.width, height: m.height, seconds: Math.round(imageSeconds(m)), send: m.send })),
    license: licenseClass() ?? null,
    notice: lowDisk(log) ? 'Less than 1 GB is free on the disk with the log, so received pictures are not being saved.' : null,
  };
}

// ── routes ──────────────────────────────────────────────────────────────────────────────────────────────────────
const obj = async (c: Ctx) => { const b = await c.body(); return (b && typeof b === 'object' ? b : {}) as Record<string, unknown>; };
// every refusal here is something the page should say as it is (the radio, the rig layer, the tracker)
const wrap = (fn: (c: Ctx) => unknown) => async (c: Ctx) => {
  try { return await fn(c); } catch (e) { if (e instanceof Error) return new Reply(422, { error: e.message }); throw e; }
};
const agentOnly = (fn: (c: Ctx) => unknown) => async (c: Ctx) => agentOf(c.log, c.req.headers.authorization) ? fn(c) : new Reply(401, { error: 'pair the station app first' });
const sendBytes = (c: Ctx, type: string, buf: Buffer, cache = 'no-store') => { c.res.writeHead(200, { 'Content-Type': type, 'Content-Length': buf.length, 'Cache-Control': cache, 'X-Content-Type-Options': 'nosniff' }); c.res.end(buf); };
const PHOTO_TYPES = new Set(['image/jpeg', 'image/png', 'image/webp', 'image/gif']);

interface ImageRow { id: number; at: string; dir: string; mode: string; freq: number | null; call: string | null; peer: string | null; width: number; height: number; lines: number; partial: number; shift: number | null; kind: string | null; qso_id: number | null; state: string | null }
const imageJson = (r: ImageRow) => ({ id: r.id, at: r.at, dir: r.dir, mode: r.mode, name: modeById(r.mode)?.name ?? r.mode, freq: r.freq, call: r.call, to: r.peer, width: r.width, height: r.height, lines: r.lines, partial: !!r.partial, shift: r.shift, kind: r.kind, qsoId: r.qso_id, state: r.state });

export const sstv: Feature = {
  name: 'sstv',
  schema: `CREATE TABLE IF NOT EXISTS sstv_images (id INTEGER PRIMARY KEY, at TEXT NOT NULL, dir TEXT NOT NULL, mode TEXT NOT NULL, freq INTEGER, call TEXT, peer TEXT,
      width INTEGER NOT NULL, height INTEGER NOT NULL, lines INTEGER NOT NULL, partial INTEGER NOT NULL DEFAULT 0, shift REAL, kind TEXT, state TEXT, qso_id INTEGER, png BLOB NOT NULL);
    CREATE INDEX IF NOT EXISTS sstv_images_at ON sstv_images (at);
    CREATE TABLE IF NOT EXISTS sstv_photos (id INTEGER PRIMARY KEY, at TEXT NOT NULL, name TEXT NOT NULL, mime TEXT NOT NULL, data BLOB NOT NULL);`,
  routes: [
    { method: 'GET', path: '/api/sstv', handle: (c) => status(c.cfg, c.log) },
    { method: 'POST', path: '/api/sstv/on', handle: wrap(async (c) => ({ on: await switchOn(c.cfg, c.log, await obj(c)) })) },
    { method: 'POST', path: '/api/sstv/off', handle: wrap(async (c) => ({ back: await switchOff(c.cfg, c.log) })) },
    {
      method: 'GET', path: '/api/sstv/live.png', handle: (c) => {
        const p = runOf(c.log).live;
        if (!p || p.done || !p.lines) return new Reply(404, { error: 'no picture coming in' });
        return sendBytes(c, 'image/png', png(p.mode.width, p.mode.height, p.rgb, p.lines));
      },
    },
    {
      method: 'GET', path: '/api/sstv/images', handle: (c) => {
        const q = c.url.searchParams, dir = q.get('dir'), before = Number(q.get('before')) || 0, limit = Math.min(100, Math.max(1, Number(q.get('limit')) || 24));
        const rows = c.log.db.prepare(`SELECT id, at, dir, mode, freq, call, peer, width, height, lines, partial, shift, kind, qso_id, state FROM sstv_images
          WHERE (? IS NULL OR dir = ?) AND (? = 0 OR id < ?) ORDER BY id DESC LIMIT ?`).all(dir === 'rx' || dir === 'tx' ? dir : null, dir, before, before, limit) as unknown as ImageRow[];
        return { images: rows.map(imageJson) };
      },
    },
    {
      method: 'GET', path: /^\/api\/sstv\/images\/(?<id>\d+)\.png$/, handle: (c) => {
        const r = c.log.db.prepare('SELECT png FROM sstv_images WHERE id = ?').get(Number(c.params.id)) as { png: Uint8Array } | undefined;
        if (!r) return new Reply(404, { error: 'no such picture' });
        return sendBytes(c, 'image/png', Buffer.from(r.png), 'private, max-age=86400');
      },
    },
    {
      method: 'POST', path: /^\/api\/sstv\/images\/(?<id>\d+)\/qso$/, handle: wrap(async (c) => {
        const b = await obj(c), qso = Number(b.qsoId);
        if (!Number.isInteger(qso) || !c.log.qso(qso)) throw new Bad('qsoId: a QSO in the log');
        const r = c.log.db.prepare('UPDATE sstv_images SET qso_id = ? WHERE id = ?').run(qso, Number(c.params.id));
        if (!r.changes) return new Reply(404, { error: 'no such picture' });
        return { ok: true };
      }),
    },
    {
      method: 'GET', path: '/api/sstv/photos', handle: (c) => ({
        photos: (c.log.db.prepare('SELECT id, at, name, mime, length(data) AS bytes FROM sstv_photos ORDER BY id DESC').all() as unknown as { id: number; at: string; name: string; mime: string; bytes: number }[]),
      }),
    },
    {
      method: 'POST', path: '/api/sstv/photos', handle: wrap(async (c) => {
        const mime = String(c.req.headers['content-type'] ?? '').split(';')[0]!.trim().toLowerCase();
        if (!PHOTO_TYPES.has(mime)) throw new Bad('a JPEG, PNG, WebP or GIF picture');
        const data = await c.raw(8 * 1024 * 1024);
        if (data.length < 32) throw new Bad('the picture is empty');
        const name = (c.url.searchParams.get('name') ?? 'photo').replace(/[^\w .()-]/g, '').trim().slice(0, 80) || 'photo';
        const r = c.log.db.prepare('INSERT INTO sstv_photos (at, name, mime, data) VALUES (?, ?, ?, ?)').run(clock().toISOString(), name, mime, data);
        return { id: Number(r.lastInsertRowid), name };
      }),
    },
    {
      method: 'GET', path: /^\/api\/sstv\/photos\/(?<id>\d+)$/, handle: (c) => {
        const r = c.log.db.prepare('SELECT mime, data FROM sstv_photos WHERE id = ?').get(Number(c.params.id)) as { mime: string; data: Uint8Array } | undefined;
        if (!r) return new Reply(404, { error: 'no such photo' });
        return sendBytes(c, r.mime, Buffer.from(r.data), 'private, max-age=86400');
      },
    },
    {
      method: 'DELETE', path: /^\/api\/sstv\/photos\/(?<id>\d+)$/, handle: (c) => {
        const r = c.log.db.prepare('DELETE FROM sstv_photos WHERE id = ?').run(Number(c.params.id));
        return r.changes ? { ok: true } : new Reply(404, { error: 'no such photo' });
      },
    },
    {
      method: 'POST', path: '/api/sstv/send', handle: wrap(async (c) => {
        const s = await startSend(c.cfg, c.log, await obj(c));
        return { id: s.id, seconds: s.seconds, imageId: s.imageId };
      }),
    },
    { method: 'POST', path: '/api/sstv/stop', handle: async (c) => ({ stopped: await stopSend(c.log, 'Stop pressed') }) },
    {
      method: 'POST', path: '/api/sstv/iss', handle: wrap(async (c) => {
        const b = await obj(c), hz = b.hz === undefined ? ISS_HZ[0]! : Number(b.hz);
        if (!ISS_HZ.includes(hz)) throw new Bad(`hz: one of ${ISS_HZ.join(', ')}`);
        if (runOf(c.log).send && ['queued', 'playing'].includes(runOf(c.log).send!.state)) throw new Bad('a picture is going out: stop it first');
        const t = await arm(c.cfg, c.log, { norad: ISS_NORAD, listenHz: hz, listenMode: 'FM', by: 'sstv' });
        runOf(c.log).dec.reset();
        return { track: t };
      }),
    },
    {
      method: 'POST', path: '/api/sstv/iss/stop', handle: wrap(async (c) => {
        const t = currentTrack(c.log);
        if (!t || t.state.listen?.by !== 'sstv' || !['waiting', 'tracking'].includes(t.state.status)) throw new Bad('not listening to the ISS');
        await t.stop();
        return { track: t.state };
      }),
    },
    { method: 'POST', path: '/api/sstv/agent', handle: agentOnly(async (c) => agentPoll(c.log, (await obj(c)) as AgentBody)) },
    { method: 'POST', path: '/api/sstv/agent/audio', handle: agentOnly(async (c) => ({ took: agentAudio(c.log, await obj(c)) })) },
    {
      method: 'GET', path: /^\/api\/sstv\/agent\/wav\/(?<id>\d+)$/, handle: agentOnly((c) => {
        const s = runOf(c.log).send;
        if (!s || s.id !== Number(c.params.id) || s.state !== 'queued' || s.cancel) return new Reply(404, { error: 'no such picture waiting' });
        return sendBytes(c, 'audio/wav', s.wav);
      }),
    },
  ],
  start: (cfg, log) => {
    // SSTV stays on across a restart: WSJT-X stays held until Back to FT8
    if (onState(log)) hubFor(log, cfg).holds.set('sstv', HOLD_TEXT);
    const run = runOf(log);
    const halt = (l: Log, why: string) => (l === log ? stopSend(log, why).catch(() => {}) : undefined);
    haltHooks.push(halt);
    run.timer = setInterval(() => watchdog(log), 1000);
    run.timer.unref?.();
    return () => {
      if (run.timer) clearInterval(run.timer);
      const i = haltHooks.indexOf(halt); if (i >= 0) haltHooks.splice(i, 1);
      void stopSend(log, 'the server is stopping');
    };
  },
};
