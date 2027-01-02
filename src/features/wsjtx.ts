// WSJT-X (and JTDX, which speaks the same protocol) over its UDP reporting link. WSJT-X sends heartbeats, status,
// decodes and logged QSOs to the address in Settings > Reporting > UDP Server; this listens there (W1GIV_WSJTX_PORT,
// default 2237, "off" to disable), keeps the last decodes and status per instance, logs each QSO WSJT-X logs into
// the main log, and sends Reply (answer a CQ, as a double-click would), Halt Tx and Free Text back to the instance.
// Messages are Qt QDataStream, big-endian: magic 0xadbccbda, schema, type, id, then the type's fields
// (NetworkMessage.hpp in the WSJT-X source).
import { gridToLatLon, pathTo } from '../geo.js';
import { rustOwns } from '../owns.js';
import { answerSpot, cqSpot } from './digital/bands.js';
import { cqNext, newestCaller, type CqRun } from './cqrun.js';
import { BUSY_MS, ended, exchangeWith, queueNext, sendingTo, workingWith, type Queued } from './queuenext.js';
import { createSocket, type Socket } from 'node:dgram';
import type { Config } from '../config.js';
import type { Log } from '../db.js';
import { parseAdif } from '../adif.js';
import { clock } from '../extras.js';
import { bandFromFreq } from '../qso.js';
import { liveStation, newQsoProblems } from '../stations.js';
import { positionOf } from './profiles.js';
import { kickUploads } from '../kick.js';
import { activeRigId, DIAL_JOBS, getRig, jobLink, KEYING_JOBS, readPtt, readShift, RigBusy, rigFreedAt, rigHolder, rigHolders, rigHooks, setRig, setSimplex, watcher, type CommandLink } from './rigs/index.js';
import { check60, is60m, where60 } from '../rules60.js';
import { checkPrivileges, licenseClass, unreadableClass } from '../privileges.js';
import { VERSION } from '../version.js';
import { recordRx, recordTx } from './perf.js';
import { reportDecode, setReceiverSource } from './pskupload.js';
import { gridSent, recentGrid, recordMessage } from './digital/messages.js';
import { SQUARES } from '../squares.js';
import { isBusy, inTx } from '../dbsafe.js';
import { keepUnlogged, retryUnlogged, stopUnlogged, type Unlogged } from './unlogged.js';
import { audioStep, VOL_MIN, type AudioState } from './txaudio.js';
import { audioStoppedS } from './noiseaudio.js';
import { median, wattsText } from './rigs/power.js';
import { keepWide } from './rxwidth.js';
import { entityOf, neededFor, potaActive, splitCall, workedFromHere } from './spots.js';
import { resolveCall } from './dxcc.js';
import { lookupCached, lookupCall, type LookupResult } from './lookup.js';
import { awards } from '../extras.js';
import { Reply as HttpReply, type Ctx, type Feature } from './types.js';

export const MAGIC = 0xadbccbda;

export interface WConfigure { mode?: string; freqTolerance?: number; submode?: string; fastMode?: boolean; trPeriod?: number; rxDf?: number; dxCall?: string; dxGrid?: string; generate?: boolean }
export const T = { Heartbeat: 0, Status: 1, Decode: 2, Clear: 3, Reply: 4, QSOLogged: 5, Close: 6, Replay: 7, HaltTx: 8, FreeText: 9, WSPRDecode: 10, Location: 11, LoggedADIF: 12, Configure: 15 } as const;

/** Submodes WSJT-X knows per mode (Q65 and JT65 tone spacing, JT9 fast submodes). */
export const SUBMODES: Record<string, string[]> = { Q65: ['A', 'B', 'C', 'D', 'E'], JT65: ['A', 'B', 'C'], JT9: ['A', 'B', 'C', 'D', 'E', 'F', 'G', 'H'], JT4: ['A', 'B', 'C', 'D', 'E', 'F', 'G'] };
/** T/R periods (s) a mode can be switched to; the others have a fixed period. */
export const TR_PERIODS: Record<string, number[]> = { Q65: [15, 30, 60, 120, 300], FST4: [15, 30, 60, 120, 300, 900, 1800], FST4W: [120, 300, 900, 1800], MSK144: [5, 10, 15, 30] };

/** Their call to us with a grid (RR73 looks like one). */
const opensWithGrid = (m: string) => { const w = m.trim().toUpperCase().split(/\s+/).at(-1)!; return w !== 'RR73' && /^[A-R]{2}\d{2}$/.test(w); };
/** A checked Configure request from the page; anything left out stays as WSJT-X has it. */
export function configureFrom(b: Record<string, unknown>, st: WStatus | null): WConfigure {
  const out: WConfigure = { fastMode: st?.fastMode ?? false };
  const mode = b.mode === undefined ? undefined : String(b.mode).toUpperCase();
  if (mode !== undefined) {
    if (!(WSJTX_MODES as readonly string[]).includes(mode)) throw new Bad(`mode must be one of ${WSJTX_MODES.join(', ')}`);
    out.mode = mode;
  }
  const m = out.mode ?? st?.mode ?? '';
  if (b.submode !== undefined) {
    const sm = String(b.submode).toUpperCase();
    if (!(SUBMODES[m] ?? []).includes(sm)) throw new Bad(`${m} has no submode ${sm}`);
    out.submode = sm;
  }
  if (b.trPeriod !== undefined) {
    const p = Number(b.trPeriod);
    if (!(TR_PERIODS[m] ?? []).includes(p)) throw new Bad(`${m} T/R period must be one of ${(TR_PERIODS[m] ?? []).join(', ') || 'none (fixed)'}`);
    out.trPeriod = p;
  }
  if (b.rxDf !== undefined) {
    const df = Number(b.rxDf);
    if (!Number.isInteger(df) || df < 100 || df > 5000) throw new Bad('Rx offset must be 100 to 5000 Hz');
    out.rxDf = df;
  }
  if (b.freqTolerance !== undefined) {
    const t = Number(b.freqTolerance);
    if (![1, 2, 5, 10, 20, 50, 100, 200, 500, 1000].includes(t)) throw new Bad('frequency tolerance must be 1, 2, 5, 10, 20, 50, 100, 200, 500 or 1000 Hz');
    out.freqTolerance = t;
  }
  if (b.fastMode !== undefined) out.fastMode = b.fastMode === true;
  if (b.dxCall !== undefined) {
    const dc = String(b.dxCall).trim().toUpperCase();
    if (dc && !/^[A-Z0-9/]{3,13}$/.test(dc)) throw new Bad('not a callsign');
    out.dxCall = dc;
  }
  if (b.dxGrid !== undefined) {
    const g = String(b.dxGrid).trim();
    if (g && !/^[A-R]{2}\d{2}([A-X]{2})?$/i.test(g)) throw new Bad('grid must be 4 or 6 characters');
    out.dxGrid = g ? g.slice(0, 4).toUpperCase() + g.slice(4).toLowerCase() : '';
  }
  if (b.generate !== undefined) out.generate = b.generate === true;
  if (Object.keys(out).length === 1 && b.fastMode === undefined) throw new Bad('send something to change: mode, submode, trPeriod, rxDf, freqTolerance, fastMode, dxCall, dxGrid, generate');
  return out;
}

/** Modes WSJT-X switches to on a Configure message (its own names). */
export const WSJTX_MODES = ['FT8', 'FT4', 'WSPR', 'JT65', 'JT9', 'Q65', 'FST4', 'MSK144'] as const;

// ── QDataStream ─────────────────────────────────────────────────────────────────────────────────────────────

export class Reader {
  private o = 0;
  constructor(private b: Buffer) {}
  get left() { return this.b.length - this.o; }
  u8() { const v = this.b.readUInt8(this.o); this.o += 1; return v; }
  bool() { return this.u8() !== 0; }
  u32() { const v = this.b.readUInt32BE(this.o); this.o += 4; return v; }
  i32() { const v = this.b.readInt32BE(this.o); this.o += 4; return v; }
  u64() { const v = this.b.readBigUInt64BE(this.o); this.o += 8; return Number(v); }
  i64() { const v = this.b.readBigInt64BE(this.o); this.o += 8; return Number(v); }
  f64() { const v = this.b.readDoubleBE(this.o); this.o += 8; return v; }
  /** QByteArray holding UTF-8; 0xffffffff is null. */
  str() { const n = this.u32(); if (n === 0xffffffff) return ''; const v = this.b.toString('utf8', this.o, this.o + n); this.o += n; return v; }
  /** QTime: ms since midnight. */
  time() { return this.u32(); }
  /** QDateTime: Julian day, ms of day, time spec (2 = offset from UTC follows). Returns an ISO time. */
  dateTime() {
    const jd = this.i64(), ms = this.u32(), spec = this.u8();
    if (spec === 2) this.i32();
    // Julian Day Number 2440588 is 1970-01-01 (QDate counts whole days, no half-day offset)
    return new Date((jd - 2440588) * 86400_000 + ms).toISOString();
  }
  // optional trailing fields of older versions
  has(n: number) { return this.left >= n; }
}

export class Writer {
  private parts: Buffer[] = [];
  private push(n: number, f: (b: Buffer) => void) { const b = Buffer.alloc(n); f(b); this.parts.push(b); return this; }
  u8(v: number) { return this.push(1, (b) => b.writeUInt8(v)); }
  bool(v: boolean) { return this.u8(v ? 1 : 0); }
  u32(v: number) { return this.push(4, (b) => b.writeUInt32BE(v >>> 0)); }
  i32(v: number) { return this.push(4, (b) => b.writeInt32BE(v)); }
  f64(v: number) { return this.push(8, (b) => b.writeDoubleBE(v)); }
  str(s: string) { const d = Buffer.from(s, 'utf8'); this.u32(d.length); this.parts.push(d); return this; }
  done() { return Buffer.concat(this.parts); }
}

const header = (type: number, id: string) => new Writer().u32(MAGIC).u32(2).u32(type).str(id);

// ── Messages ────────────────────────────────────────────────────────────────────────────────────────────────

export interface WStatus {
  dialHz: number; mode: string; dxCall: string; report: string; txMode: string; txEnabled: boolean; transmitting: boolean;
  decoding: boolean; rxDf: number; txDf: number; deCall: string; deGrid: string; dxGrid: string; txWatchdog: boolean;
  subMode: string; fastMode: boolean; trPeriod: number | null; config: string; txMessage: string;
  /** Special operation (0 none, 1 NA VHF contest, 2 EU VHF, 3 Field Day, 4 RTTY Roundup, 5 WW Digi, 6 Fox, 7 Hound, 8 ARRL Digi) */
  specialOp?: number;
  /** Decoder frequency tolerance in Hz (Q65, JT65 and friends), null when not set */
  freqTolerance?: number | null;
}
export interface WDecode { isNew: boolean; timeMs: number; snr: number; dt: number; df: number; mode: string; message: string; lowConfidence: boolean; offAir: boolean }

export type Parsed =
  | { type: 'heartbeat'; id: string; maxSchema: number; version: string; revision: string }
  | { type: 'status'; id: string; status: WStatus }
  | { type: 'decode'; id: string; decode: WDecode }
  | { type: 'clear'; id: string }
  | { type: 'close'; id: string }
  | { type: 'adif'; id: string; adif: string }
  | { type: 'wspr'; id: string; wspr: { isNew: boolean; timeMs: number; snr: number; dt: number; freqHz: number; drift: number; call: string; grid: string; power: number; offAir: boolean } }
  | { type: 'other'; id: string; kind: number };

export function parse(buf: Buffer): Parsed | null {
  if (buf.length < 16 || buf.readUInt32BE(0) !== MAGIC) return null;
  const r = new Reader(buf);
  r.u32(); r.u32();
  const kind = r.u32();
  const id = r.str();
  try {
    switch (kind) {
      case T.Heartbeat: return { type: 'heartbeat', id, maxSchema: r.has(4) ? r.u32() : 2, version: r.has(4) ? r.str() : '', revision: r.has(4) ? r.str() : '' };
      case T.Status: {
        const s: WStatus = {
          dialHz: r.u64(), mode: r.str(), dxCall: r.str(), report: r.str(), txMode: r.str(), txEnabled: r.bool(), transmitting: r.bool(),
          decoding: r.bool(), rxDf: r.u32(), txDf: r.u32(), deCall: r.str(), deGrid: r.str(), dxGrid: r.str(),
          txWatchdog: r.has(1) ? r.bool() : false, subMode: r.has(4) ? r.str() : '', fastMode: r.has(1) ? r.bool() : false,
          trPeriod: null, config: '', txMessage: '',
        };
        if (r.has(1)) s.specialOp = r.u8();
        if (r.has(4)) { const t = r.u32(); s.freqTolerance = t === 0xffffffff ? null : t; }
        if (r.has(4)) { const p = r.u32(); s.trPeriod = p === 0xffffffff ? null : p; }
        if (r.has(4)) s.config = r.str();
        if (r.has(4)) s.txMessage = r.str();
        return { type: 'status', id, status: s };
      }
      case T.Decode:
        return { type: 'decode', id, decode: { isNew: r.bool(), timeMs: r.time(), snr: r.i32(), dt: r.f64(), df: r.u32(), mode: r.str(), message: r.str(), lowConfidence: r.has(1) ? r.bool() : false, offAir: r.has(1) ? r.bool() : false } };
      case T.Clear: return { type: 'clear', id };
      case T.Close: return { type: 'close', id };
      case T.LoggedADIF: return { type: 'adif', id, adif: r.str() };
      case T.WSPRDecode: return { type: 'wspr', id, wspr: { isNew: r.bool(), timeMs: r.time(), snr: r.i32(), dt: r.f64(), freqHz: r.u64(), drift: r.i32(), call: r.str(), grid: r.str(), power: r.i32(), offAir: r.has(1) ? r.bool() : false } };
      default: return { type: 'other', id, kind };
    }
  } catch {
    return null; // truncated
  }
}

export const encode = {
  reply: (id: string, d: WDecode, modifiers = 0) => {
    const w = header(T.Reply, id);
    w.u32(d.timeMs).i32(d.snr).f64(d.dt).u32(d.df).str(d.mode).str(d.message).bool(d.lowConfidence).u8(modifiers);
    return w.done();
  },
  haltTx: (id: string, autoOnly: boolean) => header(T.HaltTx, id).bool(autoOnly).done(),
  freeText: (id: string, text: string, send: boolean) => header(T.FreeText, id).str(text).bool(send).done(),
  replay: (id: string) => header(T.Replay, id).done(),
  /**
   * Configure: change any of WSJT-X's mode, frequency tolerance, submode, fast mode, T/R period, RX offset, DX call and
   * grid, and regenerate the standard messages. Empty strings and max quint32 mean "unchanged"; fast mode is a plain
   * bool, so the caller passes the current value when it means no change.
   */
  configure: (id: string, mode: string | WConfigure) => {
    const c: WConfigure = typeof mode === 'string' ? { mode } : mode;
    const U = 0xffffffff;
    return header(T.Configure, id).str(c.mode ?? '').u32(c.freqTolerance ?? U).str(c.submode ?? '').bool(c.fastMode ?? false)
      .u32(c.trPeriod ?? U).u32(c.rxDf ?? U).str(c.dxCall ?? '').str(c.dxGrid ?? '').bool(c.generate ?? false).done();
  },
  /** Clear band activity (0), Rx frequency (1) or both (2) in WSJT-X. */
  clear: (id: string, window: 0 | 1 | 2) => header(T.Clear, id).u8(window).done(),
  /** Set WSJT-X's grid (for this session), as portable operation would. */
  location: (id: string, grid: string) => header(T.Location, id).str(grid).done(),
  /** Switch to another named WSJT-X configuration (File > Configurations). */
  switchConfig: (id: string, name: string) => header(14, id).str(name).done(),
  // for tests and the simulator
  heartbeat: (id: string, version = '2.7.0') => header(T.Heartbeat, id).u32(3).str(version).str('').done(),
  decode: (id: string, d: WDecode) => header(T.Decode, id).bool(d.isNew).u32(d.timeMs).i32(d.snr).f64(d.dt).u32(d.df).str(d.mode).str(d.message).bool(d.lowConfidence).bool(d.offAir).done(),
  status: (id: string, s: WStatus) => {
    const w = header(T.Status, id);
    w.u32(Math.floor(s.dialHz / 2 ** 32)).u32(s.dialHz % 2 ** 32).str(s.mode).str(s.dxCall).str(s.report).str(s.txMode).bool(s.txEnabled).bool(s.transmitting)
      .bool(s.decoding).u32(s.rxDf).u32(s.txDf).str(s.deCall).str(s.deGrid).str(s.dxGrid).bool(s.txWatchdog).str(s.subMode).bool(s.fastMode)
      .u8(s.specialOp ?? 0).u32(s.freqTolerance ?? 0xffffffff).u32(s.trPeriod ?? 0xffffffff).str(s.config).str(s.txMessage);
    return w.done();
  },
  adif: (id: string, adif: string) => header(T.LoggedADIF, id).str(adif).done(),
};

// ── State ───────────────────────────────────────────────────────────────────────────────────────────────────

/** A decode with what the page needs: who is calling, their grid, and whether the log still needs them. */
export interface DecodeOut extends WDecode {
  seq: number; utc: string; at: string; band?: string; cq: boolean; call: string | null; grid: string | null; toMe: boolean; needed: string | null; dx?: boolean; dxcc?: number; wspr?: { freqHz: number; drift: number; dbm: number };
  /** Worked from this QTH on this band in a data mode, and not activating POTA: never shown, never answered by itself. */
  dupe?: true;
  /** Worked on this band, but from another grid, or activating POTA now: not counted as worked. */
  moved?: true;
  /** A call that could send its grid, sent none here, and none was heard from it in 3 hours: a call to us, a CQ or a
   *  tail-end from it is not shown, and nothing answers it by itself (the operator, 2026-12-17: "ignore randoms"). */
  noGrid?: true;
}

/** A grid heard from a station counts for a day (the operator, 2026-12-17). */
export const GRID_KNOWN_MS = 3 * 3600_000; // the operator, 2027-01-01: 3 hours, for the page and the log alike
/**
 * A call FT8 and FT4 can send with a grid: up to 3 characters of prefix, a digit, up to 3 letters, maybe /R or /P. A
 * special event call, a compound call (W1AW/3, K1ABC/M) or a hashed one cannot, so a missing grid says nothing.
 */
export function canSendGrid(call: string): boolean {
  const c = call.toUpperCase();
  return !/[<>]/.test(c) && /^(?=[A-Z0-9]{3,6}(\/[RP])?$)[A-Z0-9]{0,2}[A-Z0-9]\d[A-Z]{1,3}(\/[RP])?$/.test(c);
}
/** The last fresh decode from a call that addressed us on a band. */
export interface Caller { call: string; band: string; at: number; utc: string; snr: number; message: string }
export interface Notice { at: string; text: string; level?: 'warn' | 'bad' }
export interface Instance {
  id: string; address: string; port: number;
  version: string; lastSeen: string; status: WStatus | null;
  decodes: DecodeOut[]; logged: { at: string; call: string; band: string; mode: string; id: number | null; error?: string; pending?: number }[];
  /**
   * Transmissions of the current message to the current call (see watchTries). `stopped`: the server turned Enable
   * Tx off after the last allowed call; `off`/`manual`: Enable Tx went off and then on again (the operator's own try).
   */
  tries?: { key: string; n: number; stopped: boolean; off?: boolean; manual?: boolean; txEnd?: number };
  /** After the last allowed call: waiting for their answer, which the server then answers as a double-click would. */
  wait?: { dx: string; since: number; until: number; last: string; replied: boolean };
  /** When our last transmission to each station began, by "call|band": one that answers late is switched to. */
  tried?: Map<string, number>;
  /** The station we were calling went to work someone else ("dx|other"): noted once, Tx stopped (busyDx). */
  busyDx?: string;
  /** Transmissions in a row with the radio keyed but 0 W out. */
  deadTx?: number;
  /** How many times the server has stopped a transmission for a reason (SWR, 60 m, a retune). */
  stops?: number;
  /** The last thing the server did on its own (stopped calling, high SWR), and the ones before it. */
  notice?: Notice;
  notices: Notice[];
  /** Our own last transmissions, for the passband: period start (HHMMSS, as decodes carry it), message, Tx offset. */
  sent?: { utc: string; message: string; df: number; at: string }[];
  /** The dial and the mode the last of `sent` went out on. */
  sentOn?: { dialHz: number; mode: string };
  /** When the queued station was last let go to be called: its call may still be on its way. */
  releasedAt?: number;
  /** When WSJT-X's dial last moved to another band (the page starts its list afresh then). */
  bandSince?: string;
  /** The transmission in progress, collected for perf_tx. */
  txAcc?: { start: number; band: string; freq: number; mode: string; msg: string; watts: number | null; swr: number[]; fwd: number[]; alc: number[] };
  /** When WSJT-X last started a decode pass (ms), to spot a stalled audio stream. */
  lastDecodeAt?: number;
  /** Meter readings of the current (or last) transmission. */
  meter?: { at: string; swr: number | null; peakSwr: number | null; fwd: number | null; alc: number | null; band: string; setW?: number | null;
    /** this transmission's readings, for the drive level (judged on their median, never on one) */ samples?: { t: number; alc?: number; fwd?: number }[] };
  swrTimer?: NodeJS.Timeout;
  /** The period (HHMMSS) in which the server last answered a caller of our CQ. */
  answeredUtc?: string;
  /** A wait given up for `to`, heard first in the same period; `back`: when the station called was gone back to. */
  passed?: { wait: NonNullable<Instance['wait']>; utc: string; to: string; then: string; back?: number };
  /** Replies the server has sent by itself to one station since the operator last clicked. */
  autoReplies?: { dx: string; n: number };
  /** The CQ the site last sent as free text (shown for reference; any CQ this instance sends gets its first caller answered). */
  siteCq?: string;
  /** Calling CQ from the site, until it is stopped (cqrun.ts). */
  run?: CqRun;
  /** The station the server last sent WSJT-X a Reply for, and when (ms): until our first call to it starts, WSJT-X's Tx message is still the last one sent. */
  answered?: { call: string; at: number };
  /** What the server last asked WSJT-X to send: a CQ, or a call to a station. The DX Call box keeps the last station
   *  through a CQ, so it cannot say this ("TX enabled for" an old call, 2026-12-15). */
  asked?: { cq: boolean; call: string | null; at: number };
  /** A station to call once our contact is over and it is free (queuenext.ts), with what may not happen meanwhile. */
  queued?: Queued & { clickAt: number; stops: number };
  /** Our last transmission: when it began and ended, and what it was by then. */
  lastTx?: { start: number; end: number; message: string };
  /** When the server last turned Enable Tx off by itself (ms): its going off then was nobody's decision. */
  haltSent?: number;
  /** When the server last sent something that turns Enable Tx on, or had it pressed (ms). */
  keyedAt?: number;
  /** When a stop came with a press of Enable Tx still on its way to WSJT-X (ms): it is stopped when it lands. */
  latePress?: number;
  /** When Enable Tx last went on without the server having done it (ms): somebody at WSJT-X, as good as a click here. */
  handAt?: number;
  /** The port the last Status came from: two programs with one id take turns, and that is no hand on Enable Tx. */
  statusPort?: number;
  /** When WSJT-X last got hold of the radio: its start, or the radio coming back (ms). */
  dialSince?: number;
  /** The band WSJT-X was on when a job moved the dial (a scan): going back to it is no band change. */
  jobBand?: string;
  /** When transmitting was last stopped other than with Halt on the site (ms). */
  stoppedAt?: number;
  /** When Stop CQ left a contact to finish (ms): nobody new is answered after it. */
  noColdAt?: number;
  /** When the first fresh decode arrived (ms): before that the server cannot tell who called. */
  watchSince?: number;
  /** Who addressed us, by `CALL|BAND` (fresh decodes only, kept 15 minutes, independent of the decode list). */
  addressed: Map<string, Caller>;
  /** When each call was last decoded at all, by `CALL|BAND` (fresh decodes only). */
  seen: Map<string, number>;
  /** The radio's power as last read for the 60 m rules. */
  power60?: { rid: number | null; watts: number | null; at: number };
  power60Busy?: boolean;
  /** The radio's repeater shift as last read ('+', '-', 'None'), when, and whether a read is under way. */
  shift?: string | null; shiftAt?: number; shiftBusy?: boolean;
  last60?: number;
  /** When Enable Tx was last turned off for being outside the license class's privileges. */
  lastPriv?: number;
  /** Why this transmission was stopped as outside the rules, once said. */
  outside?: string;
}

/** SWR that earns a warning, and SWR that stops transmitting (state wsjtx.swr = "warn,stop"). */
export const swrLimits = (log: Log) => {
  const [w, s] = (log.getState('wsjtx.swr') ?? '2,3').split(',').map(Number);
  return { warn: w! >= 1.2 && w! <= 5 ? w! : 2, stop: s! >= 1.5 && s! <= 10 ? s! : 3 };
};

/** Q65 bandwidth of submode A by T/R period (s), in Hz; each later submode doubles it. */
const Q65_A_HZ: Record<number, number> = { 15: 433, 30: 217, 60: 108, 120: 49, 300: 19 };
/**
 * Width of a mode's signal above its Tx offset, in Hz (for the 60 m edges), by submode where it matters: JT65 B and
 * C double and quadruple A's 178 Hz, JT9 B to H double each step from 16 Hz, Q65 doubles from A by submode.
 */
export function signalHz(mode: string, subMode = '', trPeriod: number | null = null): number {
  const m = mode.toUpperCase(), sub = (subMode || 'A').toUpperCase();
  const step = Math.max(0, sub.charCodeAt(0) - 65);
  switch (m) {
    case 'FT8': return 50;
    case 'FT4': return 90;
    case 'WSPR': return 6;
    case 'JT65': return 178 * 2 ** Math.min(step, 2);
    case 'JT9': return 16 * 2 ** Math.min(step, 7);
    case 'Q65': return (Q65_A_HZ[trPeriod ?? 60] ?? 433) * 2 ** Math.min(step, 4);
    case 'FST4': return 100;
    case 'MSK144': return 2_400;
    default: return 2_800;
  }
}
/** The RF span of WSJT-X's signal: dial + Tx offset up to the mode's width; MSK144 fills the passband around 1500 Hz. */
export function txSpan(st: Pick<WStatus, 'dialHz' | 'txDf' | 'mode' | 'subMode' | 'trPeriod'>): [number, number] {
  if (st.mode.toUpperCase() === 'MSK144') return [st.dialHz + 300, st.dialHz + 2_700];
  const lo = st.dialHz + st.txDf;
  return [lo, lo + signalHz(st.mode, st.subMode, st.trPeriod)];
}
/** Seconds per T/R period by mode, when WSJT-X does not say. */
const PERIOD_S: Record<string, number> = { FT8: 15, FT4: 7.5, JT65: 60, JT9: 60, Q65: 60, FST4: 60, WSPR: 120, MSK144: 15 };
/** Modes whose period is fixed: WSJT-X sends the period as whole seconds, so FT4's 7.5 s would arrive as 7. */
const FIXED_PERIOD = new Set(['FT8', 'FT4', 'WSPR']);
export const periodS = (st: Pick<WStatus, 'mode' | 'trPeriod'>) => (FIXED_PERIOD.has(st.mode) ? PERIOD_S[st.mode]! : st.trPeriod && st.trPeriod > 0 ? st.trPeriod : PERIOD_S[st.mode] ?? 15);
const periodMs = (st: Pick<WStatus, 'mode' | 'trPeriod'>) => periodS(st) * 1000;
/**
 * The last moment a page click can still answer a decode in the next period: a reply that starts later than this
 * into our slot is too short to decode (FT8 about 4 s, FT4 about 2 s), and WSJT-X would hold it a whole cycle, by when
 * the station has moved on. The page counts down to the same moment (web/src/api/wsjtx.ts).
 */
export function answerDeadline(utc: string, periodSec: number, now: number): number {
  if (!/^\d{6}$/.test(utc)) return Infinity;
  const day = Math.floor(now / 86400_000) * 86400_000;
  let t = day + (Number(utc.slice(0, 2)) * 3600 + Number(utc.slice(2, 4)) * 60 + Number(utc.slice(4))) * 1000;
  if (t > now + 60_000) t -= 86400_000;
  const p = periodSec * 1000;
  if (p % 1000) t = Math.round(t / p) * p; // FT4: WSJT-X sends whole seconds, so 7.5 s arrives as 7
  // WSJT-X starts a late transmission until 75% of the slot (mainwindow.cpp, fTR < 0.75), skipping what was missed;
  // the other side still decodes it with a second or so lost. The operator's call: up to 1.5 s late on FT8
  // (FT4 0.75 s) is on time; after that the page says the answer goes out late.
  const late = p * 0.1;
  return t + p + late;
}
/** Past this share of our slot (5 s on FT8) an answer is too short to be decoded; past the second, WSJT-X will not start one. */
const TOO_LATE = 1 / 3, NO_START = 0.75;
/** A transmission that ends before this many seconds of its slot was stopped. Whole ones end 12.6 to 13.8 s into an FT8 slot; an FT4 signal is 5 s long. */
const wholeBy = (ps: number) => (ps < 10 ? 4.6 : 12);
/** Seconds into the slot an answer to this decode goes out in; negative while it is their turn. */
export function intoSlot(utc: string, periodSec: number, now: number): number {
  const p = periodSec * 1000, x = now - (answerDeadline(utc, periodSec, now) - p * 0.1);
  return ((((x + p) % (2 * p)) + 2 * p) % (2 * p) - p) / 1000;
}
/** How many times to call a station that does not answer before stopping auto TX; 0 = never stop (WSJT-X's watchdog only). */
export const triesLimit = (log: Log) => { const v = Number(log.getState('wsjtx.tries') ?? 1); return Number.isInteger(v) && v >= 0 && v <= 20 ? v : 1; };
/** The same for the first call, before they have answered (the Tries box); follows the other until it is set. */
export const firstTries = (log: Log) => { const s = log.getState('wsjtx.tries.first'), v = Number(s); return s && Number.isInteger(v) && v >= 0 && v <= 20 ? v : triesLimit(log); };

const GRID = /^[A-R]{2}\d{2}$/;
/** A call without the hash brackets WSJT-X puts round a non-standard one: "<PJ4/K1ABC>" -> "PJ4/K1ABC". */
export const bare = (x: string | undefined) => (x ?? '').replace(/[<>]/g, '').toUpperCase();
/** Caller and grid from a free-form FT8/FT4 message: "CQ DX K1ABC FN42", "W1XYZ K1ABC -12", "K1ABC W1XYZ RR73". */
export function parseMessage(msg: string, me: string): { cq: boolean; call: string | null; grid: string | null; toMe: boolean } {
  const w = msg.trim().toUpperCase().split(/\s+/);
  const cq = w[0] === 'CQ';
  const mine = me.toUpperCase();
  let toMe = !!me && bare(w[0]) === mine;
  let call: string | null = null, grid: string | null = null;
  const gridAt = (i: number) => {
    const g = w[i] === 'R' ? w[i + 1] : w[i]; // "K1ABC W9XYZ R FN42"
    return g && GRID.test(g) && g !== 'RR73' ? g : null;
  };
  if (cq) {
    // drop the directed-CQ word: "DX", "POTA", "NA", a single letter, or a 3-digit number ("CQ 290 K1ABC FN42")
    const rest = w.slice(1).filter((x) => !/^(\d{3}|[A-Z]{1,4})$/.test(x));
    call = rest[0] ?? null;
    grid = rest[1] && GRID.test(rest[1]) && rest[1] !== 'RR73' ? rest[1] : null;
  } else if (w.length >= 4 && w[1]!.endsWith(';')) {
    // Fox/Hound multi-stream: "K1ABC RR73; W9XYZ <KH1/KH7Z> -12": the fox is w[3], it calls w[0] and w[2]
    call = w[3]!;
    toMe = !!me && (bare(w[0]) === mine || bare(w[2]) === mine);
  } else if (w.length >= 2) {
    call = w[1]!;
    grid = gridAt(2);
  }
  // hashed calls come as <K1ABC>; anything without a digit ("<...>", a word) is not a call
  if (call) { call = call.replace(/[<>]/g, ''); if (!/\d/.test(call) || !/[A-Z]/.test(call) || call.length < 3) call = null; }
  return { cq, call, grid, toMe };
}
const CONTINENTS = new Set(['AF', 'AN', 'AS', 'EU', 'NA', 'OC', 'SA']);
/** Activators calling hunters (anyone may answer, and it is a park, summit or island QSO), or plain courtesy words. */
const OPEN_CQ = new Set(['POTA', 'SOTA', 'WWFF', 'IOTA', 'QRP', 'BOTA', 'LOTA']);
/** Contests: they expect a contest exchange WSJT-X's normal mode does not send. */
const CONTEST_CQ = new Set(['TEST', 'WW', 'RU', 'FD', 'SS', 'NAQP', 'WPX', 'ARRL', 'VHF', 'UHF', 'BU', 'FTRU', 'MGM', 'EME', 'DIG']);
/**
 * Whether a directed CQ ("CQ DX K1ABC FN42", "CQ AS ...", "CQ JA ...") is meant for us; null when it is, or a short
 * reason when it is not. A continent means stations on that continent; DX means stations outside the caller's DXCC
 * entity; contest words need a contest exchange; any other word is read as a prefix or country we must match.
 */
export function cqNotForMe(message: string, me: string, who: (call: string) => { dxcc: number; cont: string } | null): string | null {
  const w = message.trim().toUpperCase().split(/\s+/);
  if (w[0] !== 'CQ' || w.length < 3 || !/^[A-Z]{1,4}$/.test(w[1]!)) return null;
  const tok = w[1]!;
  const caller = w[2]!.replace(/[<>]/g, '');
  if (OPEN_CQ.has(tok)) return null;
  if (CONTEST_CQ.has(tok)) return `CQ ${tok}: a contest`;
  const mine = me ? who(me) : null;
  if (CONTINENTS.has(tok)) return !mine || mine.cont === tok ? null : `CQ ${tok}: only ${tok} stations`;
  if (tok === 'DX') { const them = who(caller); return !mine || !them || them.dxcc !== mine.dxcc ? null : 'CQ DX: same country as you'; }
  if (me.toUpperCase().startsWith(tok)) return null;
  if ((tok === 'US' || tok === 'USA') && mine?.dxcc === 291) return null;
  return `CQ ${tok}: calling ${tok} only`;
}

/** A message that opens a QSO with us: "W1XYZ K1ABC", "W1XYZ K1ABC FN42" or "W1XYZ K1ABC -12", not an R-report, RR73, RRR or 73. */
export function opensQso(msg: string): boolean {
  const w = msg.trim().toUpperCase().split(/\s+/);
  if (w[0] === 'CQ' || (w[1] ?? '').endsWith(';')) return false;
  if (w.length === 2) return true;
  const last = w.at(-1)!;
  return w.length === 3 && (GRID.test(last) && last !== 'RR73' || /^[+-]\d{2}$/.test(last));
}
const FINAL = /^(RR73|RRR|73)$/;
/** How long the CQ auto-answer waits for WSJT-X's own "Call 1st" answer before it replies (0 decides at once; tests). */
export const cqTiming = { waitMs: 400 };

/** "20M" from a dial frequency in Hz. */
export const bandOf = (hz: number) => (bandFromFreq(String(hz / 1e6)) ?? '').toUpperCase();

const MAX_DECODES = 400;
const MAX_INSTANCES = 8;
/** Instances one address may have, so one machine's junk cannot crowd out the real one. */
const MAX_PER_ADDRESS = 4;
const MAX_PACKET = 16_384;
const MAX_NOTICES = 20;
/** How long a call that addressed us counts as having called (the stale guard and the autolog hold). */
const CALLED_MS = 600_000;

/**
 * Who may talk to the link: W1GIV_WSJTX_ALLOW, a comma list of addresses or IPv4 CIDRs, "!" to exclude
 * ("10.1.2.0/24,!10.1.2.3"). Default: loopback and the private ranges. Anything else is dropped unread.
 */
export function allowed(address: string, spec = process.env.W1GIV_WSJTX_ALLOW || '127.0.0.0/8,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16'): boolean {
  const ip = address.replace(/^::ffff:/, '');
  const n = (a: string) => a.split('.').reduce((x, o) => x * 256 + Number(o), 0);
  if (!/^\d+\.\d+\.\d+\.\d+$/.test(ip)) return false;
  const match = (rule: string) => {
    const [base, bits] = rule.split('/');
    if (!bits) return base === ip;
    const span = 2 ** (32 - Number(bits)); // plain division: JS bit operators are signed 32-bit
    return Math.floor(n(ip) / span) === Math.floor(n(base!) / span);
  };
  const rules = spec.split(',').map((x) => x.trim()).filter(Boolean);
  if (rules.some((r) => r.startsWith('!') && match(r.slice(1)))) return false;
  return rules.some((r) => !r.startsWith('!') && match(r));
}
const STALE_MS = 60_000;
/** What the page is told when a Halt cannot be promised to have reached the real one. */
const FLOODED = 'some programs that say they are WSJT-X could not be sent the Halt (there are too many), and yours may be one of them. If the radio is transmitting, stop it at the radio';
const CROWDED = 'another computer also sends as WSJT-X';
/** An instance is forgotten this long after its last packet, and the hold its address has on the id after this long. */
const FORGET_MS = 600_000, PIN_MS = 3600_000;
/** How many senders a Halt still goes to. */
const MAX_HEARD = 256;
interface Sender { id: string; address: string; port: number; /** for how long it was heard (ms), whatever the clock did */ held: number; last: number }
/** Enable Tx going on this soon after the server asked for it is the server's doing. */
const PRESSED_MS = 15_000;
/** Named by itself in W1GIV_WSJTX_ALLOW, not only inside a range: the operator says that computer is his. */
function named(address: string, spec = process.env.W1GIV_WSJTX_ALLOW || ''): boolean {
  return spec.split(',').map((x) => x.trim().replace(/\/32$/, '')).includes(address.replace(/^::ffff:/, ''));
}
/** Longest decode text kept (WSJT-X's own are 37 characters, other programs' somewhat longer) and longest mode. */
const MAX_TEXT = 100, MAX_MODE = 16;
/** Fresh decodes written to the log in any 15 seconds: a full band is a few hundred. */
const MAX_KEPT = 1500;
/** QSOs taken from one LoggedADIF packet (WSJT-X sends one), and in a minute. */
const MAX_LOGGED = 10, MAX_LOGGED_MINUTE = 60;
/** One more in this window, or no: a flood must not fill the log, which is never pruned. */
const oneMore = (w: { at: number; n: number }, ms: number, max: number, now: number): boolean => {
  if (now - w.at >= ms || now < w.at) { w.at = now; w.n = 0; }
  return ++w.n <= max;
};
/** A Status that a WSJT-X set up for a station could have sent: anything else on the port starts no instance. */
const realStatus = (s: WStatus): boolean => /^[A-Z0-9/]{3,13}$/i.test(s.deCall) && /\d/.test(s.deCall) && /^[A-Z0-9 +-]{2,12}$/i.test(s.mode) && s.dialHz >= 0 && s.dialHz < 1e12;
const hhmm = (ms: number) => new Date(ms).toISOString().slice(11, 16);

export class Hub {
  instances = new Map<string, Instance>();
  private seq = 0;
  /** Set when this logged a QSO, so the next decode re-reads what is worked. */
  private logChanged = false;
  /** Each instance id stays with the address it was first heard from, until an hour of silence. */
  private pins = new Map<string, { address: string; at: number }>();
  /** Changes on every start, so the page knows to fetch everything again (decode numbers restart). */
  readonly boot = Math.random().toString(36).slice(2, 10);
  /** When any WSJT-X packet was last accepted (survives an instance being forgotten). */
  lastHeardAt: string | null = null;
  sock: Socket | null = null;
  listening: { port: number; error: string | null } = { port: 0, error: null };

  constructor(private log: Log, private cfg: Config) {
    for (const x of (log.getState('wsjtx.drive') ?? '').split(',')) {
      const [band, v] = x.split('='), level = Number(v);
      if (band && v && level >= VOL_MIN && level <= 1) this.driveLevels.set(band, level);
    }
  }

  /** The level each band was last left at, kept in state wsjtx.drive (`20M=0.41,40M=0.3`): one level does not fit all of them. */
  private driveLevels = new Map<string, number>();
  /** The band the level was last set for. */
  private driveBand: string | undefined;
  /** The dial is on another band than the level was set for: the level that band was left at, once. */
  private bandLevel(dialHz: number, volume: number, now: number): number | null {
    const band = bandOf(dialHz);
    if (!band || band === this.driveBand) return null;
    this.driveBand = band;
    const level = this.driveLevels.get(band);
    if (level === undefined || Math.abs(level - volume) < 0.005) return null;
    this.audio = { ...this.audio, changedAt: new Date(now).toISOString(), from: volume, reason: `${band.toLowerCase()}: the drive it had last time` };
    return level;
  }
  private keepLevel(band: string, level: number): void {
    if (!band || this.driveLevels.get(band) === level) return;
    this.driveLevels.set(band, level);
    this.log.setState('wsjtx.drive', [...this.driveLevels].sort(([a], [b]) => (a < b ? -1 : 1)).map(([b, v]) => `${b}=${v}`).join(','));
  }

  /** The active rig and the power it is set to, read now; tests replace this. */
  /** The desktop helper's playback level and the server's last change to it (txaudio.ts). */
  audio: AudioState = { volume: null, at: null, changedAt: null, from: null, reason: null };
  /**
   * The helper reports the level it has; the answer is the level it should set, or null. Changes only on a reading
   * taken with PTT on in the last 2.5 s, at most one step every 1.5 s, so each step is judged on fresh ALC.
   */
  /** When the site asked the PC to restart the radio link (rigctld, power-on, WSJT-X); the helper takes it once. */
  private restartRigAt: number | undefined;
  restartRig = { requestedAt: null as string | null, takenAt: null as string | null };
  requestRestartRig(): void { this.restartRigAt = clock().getTime(); this.restartRig = { requestedAt: new Date(this.restartRigAt).toISOString(), takenAt: null }; }
  /** When the site asked the station app to start WSJT-X (it quit, or hangs without sending); taken once. */
  private startWsjtxAt: number | undefined;
  startWsjtx = { requestedAt: null as string | null, takenAt: null as string | null };
  requestStartWsjtx(): void { this.startWsjtxAt = clock().getTime(); this.startWsjtx = { requestedAt: new Date(this.startWsjtxAt).toISOString(), takenAt: null }; }

  /** A WSJT-X restart for lost TX audio: when asked, whether the helper took it, and the CQ to resume after. */
  restartWsjtxAt: number | undefined;
  restartWsjtxSent = false;
  resumeCq: string | null = null;
  private resumeRun = false;
  private resumeBand = '';

  /** The PC helper is there: it does what UDP cannot (the Tx frequency, Hold Tx Freq, Enable Tx). */
  liveCall(): string | undefined { return liveStation(this.cfg.stations)?.callsign; }
  helperOn(): boolean { return !!this.audio.at && clock().getTime() - Date.parse(this.audio.at) < 15_000; }
  private holdAskedAt = -Infinity;

  /** `hold`: whether Hold Tx Freq is ticked in WSJT-X (null when the helper cannot tell). */
  audioReport(volume: number, hold: boolean | null = null): { volume: number | null; pollMs: number; enableTx?: true; restartRig?: true; restartWsjtx?: true; startWsjtx?: true; txDf?: number; tickHold?: true; txNext?: number } {
    const r0 = this.audioReportInner(volume);
    this.audio.hold = hold;
    const now = clock().getTime();
    let r: typeof r0 & { restartWsjtx?: true; txDf?: number; tickHold?: true; txNext?: number } = r0;
    r = this.cqSteps(r);
    const move = this.moveTx;
    if (move && now - move.at > 5_000) this.moveTx = null;
    else if (move && move.inst.status && !move.inst.status.transmitting) { this.moveTx = null; r = { ...r, txDf: move.df, pollMs: 100 }; } // back at once: Enable Tx may be next
    // without Hold Tx Freq a Reply takes our signal to the station's own frequency, where everybody calls it
    const ft = hold === false && now - this.holdAskedAt > 60_000 ? [...this.instances.values()].find((i) => now - Date.parse(i.lastSeen) < STALE_MS && i.status)?.status : undefined;
    if (ft && (ft.mode === 'FT8' || ft.mode === 'FT4') && !ft.specialOp && !ft.transmitting) { this.holdAskedAt = now; r = { ...r, tickHold: true, pollMs: 100 }; }
    if (this.restartWsjtxAt !== undefined && !this.restartWsjtxSent && now - this.restartWsjtxAt < 60_000) {
      this.restartWsjtxSent = true;
      r = { ...r, restartWsjtx: true };
    } else if (this.resumeCq && (this.restartWsjtxAt === undefined || now - this.restartWsjtxAt > 180_000)) {
      this.resumeCq = null; // too long ago: nobody is waiting for that CQ any more
    } else if (this.restartWsjtxSent && this.resumeCq && this.restartWsjtxAt !== undefined && now - this.restartWsjtxAt > 25_000) {
      // WSJT-X is back (a fresh status in the last 5 s): send the CQ again and have the helper press Enable Tx
      const live = [...this.instances.values()].find((i) => now - Date.parse(i.lastSeen) < 5_000 && i.status && i.status.dialHz > 0);
      if (live) {
        const text = this.resumeCq; this.resumeCq = null;
        // only into the situation it was calling in: the operator may have moved on meanwhile
        if (this.heldReason() || this.crowded(now) || live.status!.txEnabled || live.status!.transmitting || bandOf(live.status!.dialHz) !== this.resumeBand) return r;
        if (this.nobodyThere(now)) { this.note(live, 'WSJT-X restarted. The CQ was not resumed: nobody is at a W1GIV page.', 'warn'); return r; }
        live.asked = { cq: true, call: null, at: now };
        this.send(live, encode.freeText(live.id, text, true)).catch(() => {});
        this.markSiteCq(live, text);
        if (this.resumeRun) this.startRun(live, text);
        this.note(live, 'WSJT-X restarted: calling CQ again.');
        if (!live.status!.txEnabled) r = { ...r, enableTx: true };
      }
    }
    if (this.restartRigAt !== undefined) {
      const fresh = clock().getTime() - this.restartRigAt < 60_000;
      this.restartRigAt = undefined;
      if (fresh) { this.restartRig.takenAt = clock().toISOString(); return { ...r, restartRig: true }; }
    }
    if (this.startWsjtxAt !== undefined) {
      const fresh = clock().getTime() - this.startWsjtxAt < 60_000;
      this.startWsjtxAt = undefined;
      if (fresh) { this.startWsjtx.takenAt = clock().toISOString(); return { ...r, startWsjtx: true }; }
    }
    return r;
  }

  /** The station app ticks even or odd when asked. */
  appSlot = false;
  /** The CQ waiting for a transmission to end, and the even or odd tick of the one that went out. */
  private cqSlot: { at: number; stamp: string } | null = null;
  private cqWait: { inst: Instance; text: string; at: number; stamp: string; seen: string; enabled: boolean } | null = null;
  /** Stop CQ was pressed since the last Call CQ: one still moving its signal does not go out. */
  private cqOff = false;
  private cqSeen(i: Instance): string { return `${i.stops ?? 0}/${this.halts}/${this.repliedAt}/${i.status?.dialHz}/${i.status?.mode}`; }
  private cqStamp(): string { return `${this.halts}/${this.repliedAt}`; }
  /** The even (0) or odd (1) period that starts next; up to half a second into one still counts. */
  private comingSlot(st: WStatus): number { return Math.ceil((clock().getTime() - 500) / (periodS(st) * 1000)) % 2; }
  private cqSteps<T extends { pollMs: number; enableTx?: true; txNext?: number }>(r: T): T {
    const now = clock().getTime(), w = this.cqWait;
    this.cqWait = null;
    const st0 = w?.inst.status, ended = w?.inst.haltSent ?? -Infinity;
    if (w && w.seen !== this.cqSeen(w.inst)) {
      if (w.stamp === this.cqStamp()) this.note(w.inst, 'The CQ was not sent: transmitting was stopped or the radio was tuned somewhere else.', 'warn');
    } else if (w) {
      if (now - w.at > 2000 * (w.inst.status ? periodS(w.inst.status) : 15) + 5000) this.note(w.inst, 'The CQ was not sent: the transmission before it did not end.', 'warn');
      // the number of tries ran out as it ended: Enable Tx is about to go off, and must be seen off to be pressed again
      else if (st0?.transmitting || st0?.txEnabled && now - ended >= 0 && now - ended < 1500) this.cqWait = w;
      else if (this.heldReason()) this.note(w.inst, `The CQ was not sent: transmitting is held: ${this.heldReason()}`, 'warn');
      else this.callCq(w.inst, w.text, () => !w.inst.status?.transmitting, true).then((r) => { if (r) { this.startRun(w.inst, w.text); this.cqSlot = { at: clock().getTime(), stamp: this.cqStamp() }; } }).catch(() => {});
    }
    const q = this.cqSlot;
    if (q) {
      const st = [...this.instances.values()].find((i) => now - Date.parse(i.lastSeen) < STALE_MS && i.status)?.status;
      if (q.stamp !== this.cqStamp() || this.heldReason() || this.crowded(now) || now - q.at >= 10_000 || st?.transmitting) this.cqSlot = null;
      else if (st && (r.enableTx || st.txEnabled)) { r = { ...r, txNext: periodS(st) * 1000 }; this.cqSlot = null; }
    }
    return this.cqWait || this.cqSlot ? { ...r, pollMs: Math.min(r.pollMs, 100) } : r;
  }

  /** The page's Call CQ: it starts with the next period, never in the middle of one. */
  async pressCq(inst: Instance, text: string, still: () => boolean): Promise<{ enableTx?: 'helper' | 'click'; txDf?: number; ok?: true } | null> {
    const mid = () => this.helperOn() && !!inst.status?.transmitting;
    const wait = () => {
      if (inst.status?.txEnabled && inst.status.txMessage.trim() === text) this.startRun(inst, text);
      else { this.cqWait = { inst, text, at: clock().getTime(), stamp: this.cqStamp(), seen: this.cqSeen(inst), enabled: !!inst.status?.txEnabled }; this.note(inst, 'The CQ starts when this transmission ends.'); }
      return {};
    };
    this.cqOff = false;
    if (mid()) return wait();
    const r = await this.callCq(inst, text, () => still() && !this.cqOff && !mid(), true);
    // the move ran into our own transmission
    if (!r && still() && !this.cqOff && mid()) return wait();
    if (r) this.startRun(inst, text);
    if (r && this.helperOn()) this.cqSlot = { at: clock().getTime(), stamp: this.cqStamp() };
    return r;
  }

  /**
   * The helper's poll, held open while idle: pressing Enable Tx is wanted within a moment of the click, and a helper
   * asleep for 5 s cost one answer most of its slot (2026-12-10). Shorter than the helper's own 5 s timeout.
   */
  async audioPoll(volume: number, holdMs = 3500, hold: boolean | null = null): Promise<ReturnType<Hub['audioReport']>> {
    const now = () => Date.now(), end = now() + holdMs;
    let r = this.audioReport(volume, hold);
    const idle = () => r.volume === null && r.pollMs >= 5000 && !r.restartRig && !r.restartWsjtx && !r.startWsjtx && !r.enableTx && r.txNext === undefined && r.txDf === undefined;
    if (!idle() || ![...this.instances.values()].some((i) => i.status && clock().getTime() - Date.parse(i.lastSeen) < STALE_MS)) return r;
    while (idle() && now() < end) {
      await new Promise((f) => { setTimeout(f, 100); });
      const busy = [...this.instances.values()].some((i) => i.status?.txEnabled || i.status?.transmitting);
      if (busy || this.moveTx || this.cqSlot || this.cqWait || this.enableTxAt !== undefined || this.restartRigAt !== undefined || this.startWsjtxAt !== undefined) r = this.audioReport(volume, hold);
    }
    return idle() ? { ...r, pollMs: 100 } : r;
  }

  private audioReportInner(volume: number): { volume: number | null; pollMs: number; enableTx?: true } {
    const now = clock().getTime();
    this.audio.volume = volume; this.audio.at = new Date(now).toISOString();
    const live = [...this.instances.values()].find((i) => now - Date.parse(i.lastSeen) < STALE_MS && i.status);
    const tx = !!live?.status?.transmitting;
    // Call CQ from the site with Enable Tx off: WSJT-X's UDP messages cannot turn it on, so the PC helper ticks the
    // box (once, within 10 s of the click, and only while the CQ is still WSJT-X's free text and Tx is still off)
    const want = this.enableTxAt !== undefined && now - this.enableTxAt < 10_000;
    const enableTx = want && !!live?.status && !live.status.txEnabled && (!!live.siteCq || (this.enableFor?.inst === live && this.enableFor.call === bare(live.status.dxCall))) && !this.heldReason() && !this.crowded(now) ? true as const : undefined;
    if (enableTx && live) { live.keyedAt = now; live.latePress = undefined; }
    if (enableTx || (want && live?.status?.txEnabled)) { this.enableTxAt = undefined; this.enableFor = undefined; }
    const pollMs = tx || live?.status?.txEnabled || want ? 1000 : 5000;
    const out = (v: number | null) => enableTx ? { volume: v, pollMs, enableTx } : { volume: v, pollMs };
    const remembered = live?.status ? this.bandLevel(live.status.dialHz, volume, now) : null;
    if (remembered !== null) return out(remembered);
    const m = live?.meter;
    if (!tx || !m || now - Date.parse(m.at) > 2500) return out(null);
    if (this.audio.changedAt && now - Date.parse(this.audio.changedAt) < 1500) return out(null);
    // the meter reads 0 for the first second or two while power ramps up: judge only after 4 s of transmitting, on
    // the median of this transmission's readings
    const acc = live?.txAcc;
    const fwds = acc && now - acc.start >= 4000 ? [...acc.fwd].sort((x, y) => x - y) : [];
    const medFwd = fwds.length >= 3 ? fwds[fwds.length >> 1]! : null;
    if (medFwd !== null && medFwd < 1 && live && live.status) {
      const band = bandOf(live.status.dialHz);
      if (this.noPowerBand !== band) {
        this.noPowerBand = band;
        this.note(live, `0 W out on ${band.toLowerCase()} while transmitting. If the next one is 0 W too, WSJT-X is restarted (its audio to the radio stops now and then).`, 'warn');
      }
    } else if (medFwd !== null && medFwd >= 1) this.noPowerBand = undefined;
    // The drive follows the median of this transmission's readings from 4 s in, at least 3 of them: one ALC spike of 31% in a transmission whose median was 8%, with 17 W out of 29 W, turned the
    // drive down when it was short (2026-12-17)
    // and one change per transmission at most: a level moved every 2 s (27, 23, 25, 27, 23%) kept the ALC jumping all
    // through it (2026-12-17)
    if (acc && this.audio.changedAt && Date.parse(this.audio.changedAt) >= acc.start) return out(null);
    const since = (acc?.start ?? now) + 4000;
    const fresh = (m.samples ?? []).filter((x) => x.t >= since);
    const median = (xs: number[]) => { const o = [...xs].sort((x, y) => x - y); return o[o.length >> 1]!; };
    const alcs = fresh.flatMap((x) => (x.alc !== undefined ? [x.alc] : []));
    const fwdsNow = fresh.flatMap((x) => (x.fwd !== undefined ? [x.fwd] : []));
    if (alcs.length < 3) return out(null);
    const alc = median(alcs), fwd = fwdsNow.length ? median(fwdsNow) : null;
    const next = audioStep(volume, alc, fwd, m.setW ?? null);
    // 0 W says nothing about the level
    if (live?.status && fwd !== null && fwd >= 1 && volume >= VOL_MIN && volume <= 1) this.keepLevel(bandOf(live.status.dialHz), next ?? Math.round(volume * 100) / 100);
    if (next === null) return out(null);
    this.audio = { ...this.audio, changedAt: new Date(now).toISOString(), from: volume,
      reason: next < volume ? `ALC ${Math.round(alc * 100)}%: drive down` : `ALC ${Math.round(alc * 100)}%, ${fwd} W of ${m.setW} W: drive up` };
    return out(next);
  }

  /** The band on which 0 W out was last noted (once until power comes back). */
  private noPowerBand: string | undefined;
  /** When the site last asked for Enable Tx (Call CQ while it was off); the helper picks it up on its next poll. */
  private enableTxAt: number | undefined;
  /** The answer that needs it, when it is not for a CQ. */
  private enableFor: { inst: Instance; call: string } | undefined;
  private moveTx: { inst: Instance; df: number; at: number } | null = null;
  /** Nothing waiting to go out may go out: a held answer, the next CQ. */
  dropPlans(inst: Instance): void { inst.stops = (inst.stops ?? 0) + 1; inst.run = undefined; inst.wait = undefined; this.dropPress(inst); }
  /** Nor is Enable Tx pressed for it. */
  private dropPress(inst: Instance): void { this.enableTxAt = undefined; this.enableFor = undefined; this.moveTx = null; inst.siteCq = undefined; this.cqWait = null; this.cqSlot = null; }
  /** The server stopped transmitting for a reason (SWR, 60 m, the dial moved): nothing waiting to go out may go out. */
  stop(inst: Instance, autoOnly = false): Promise<void> {
    this.dropPlans(inst); inst.stoppedAt = inst.haltSent = clock().getTime();
    return this.send(inst, encode.haltTx(inst.id, autoOnly));
  }
  /**
   * What has happened since that a transmission may not follow: null (nothing), 'other' (another click or a Halt), or
   * why, in words. A dial of 0 is the radio not answering for a moment.
   */
  private disturbed(inst: Instance): () => string | null {
    const clicked = this.repliedAt, halted = this.stopAt(), halts = this.halts, stops = inst.stops, dial = inst.status?.dialHz ?? 0, mode = inst.status?.mode;
    return () => {
      const st = inst.status;
      if (this.repliedAt !== clicked || this.stopAt() !== halted || this.halts !== halts) return 'other';
      if (inst.stops !== stops) return 'transmitting was stopped';
      if (st && ((st.dialHz && dial && Math.abs(st.dialHz - dial) > 100) || st.mode !== mode)) return 'the radio was tuned somewhere else';
      return null;
    };
  }
  /**
   * Move WSJT-X's Tx frequency (its UDP has no message for that, so the PC helper sets the box) and wait a moment for
   * it: what follows goes out either way. False when something else happened meanwhile (a Halt, another click).
   */
  async moveTxTo(inst: Instance, df: number, waitMs = 1500): Promise<boolean> {
    const other = this.disturbed(inst);
    const ask = { inst, df, at: clock().getTime() };
    this.moveTx = ask;
    for (const end = Date.now() + waitMs; Date.now() < end && !other() && inst.status?.txDf !== df;) await new Promise((f) => { setTimeout(f, 50); });
    if (this.moveTx === ask) this.moveTx = null;
    return !other();
  }
  requestEnableTx(): void { this.enableFor = undefined; this.enableTxAt = clock().getTime(); }

  /** Told of every Halt: whatever was about to key by itself (auto-tune) drops it. */
  haltListeners: ((autoOnly: boolean) => void)[] = [];
  /** Whether the last Halt ended something the server itself had on the air (CW, a tune), and what went wrong. */
  haltEnds: Promise<{ ended: boolean; bad: string | null }> | null = null;
  /** Is there a carrier of the server's own that the radio has not confirmed is off? */
  mayBeKeyed: (() => boolean) | null = null;
  /** Raises the power for a report that has to be sent again (boost.ts). */
  boost: import('./boost.js').Boost | null = null;
  private haltedAt = -Infinity;
  /** When a job last took the radio (jobTookRadio): like a Halt for what the server does by itself, apart from Halt's resends. */
  private jobAt = -Infinity;
  private stopAt(): number { return Math.max(this.haltedAt, this.jobAt); }
  /**
   * Halt means halt: every WSJT-X stops, and nothing the server had planned (a reply, a resumed CQ, pressing Enable
   * Tx, an auto-tune) happens afterwards. UDP gets lost, so it is sent again until WSJT-X says transmit is off.
   */
  /** Enable Tx was pressed or a call sent a moment ago and does not show yet: it is stopped when it lands. */
  private pressUnderWay(i: Instance, now: number): void { if (!i.status?.txEnabled && now - (i.keyedAt ?? -Infinity) < LATE_PRESS_MS) i.latePress = now; }
  async haltAll(autoOnly: boolean): Promise<void> {
    const t = clock().getTime();
    this.settleTimes(t); this.haltedAt = t; this.halts++; this.forgetFuture(t);
    this.resumeCq = null; this.enableTxAt = undefined; this.enableFor = undefined; this.moveTx = null;
    this.boost?.halted();
    for (const f of this.haltListeners) try { f(autoOnly); } catch { /* a listener never stops the halt */ }
    const all = [...this.instances.values()];
    for (const i of all) { this.pressUnderWay(i, t); i.wait = undefined; i.siteCq = undefined; i.run = undefined; i.queued = undefined; i.haltSent = this.haltedAt; i.autoReplies = { dx: '', n: 0 }; }
    const on = (i: Instance) => !!i.status && (i.status.txEnabled || (!autoOnly && i.status.transmitting));
    const mine = this.halts, calls = this.calls;
    for (const ms of [400, 1200]) {
      const t = setTimeout(() => {
        if (this.halts !== mine || this.calls !== calls) return; // a newer halt, or the operator has called somebody since
        // those listed now: one that came back after a forged goodbye is another instance
        const still = [...this.instances.values()].filter(on);
        for (const i of still) this.send(i, encode.haltTx(i.id, autoOnly)).catch(() => {});
        this.haltElsewhere(autoOnly, still);
      }, ms);
      t.unref?.();
    }
    // the repeats are set before this: one WSJT-X that cannot be reached must not cost the others theirs
    const sent = all.map((i) => this.send(i, encode.haltTx(i.id, autoOnly)));
    this.haltElsewhere(autoOnly, all);
    const failed = (await Promise.allSettled(sent)).find((r) => r.status === 'rejected');
    if (failed) throw (failed as PromiseRejectedResult).reason;
  }
  /** The latest time a packet, a click, a Halt or a job has seen. */
  private clockAt = -Infinity;
  /**
   * The clock was set back: times from before it no longer say what came first, nor how long nobody has been at a page.
   * So every WSJT-X is halted (a picture under way ends by itself), and nothing goes out until somebody clicks again.
   */
  private settleClock(): void { if (this.settleTimes(clock().getTime())) void this.haltAll(false).catch(() => { /* its repeats are set */ }); }
  /** No time kept lies ahead of now. Whether the clock was set back. */
  private settleTimes(now: number): boolean {
    const back = now < this.clockAt - CLOCK_BACK_MS;
    this.clockAt = back ? now : Math.max(this.clockAt, now);
    if (!back) return false;
    const iso = new Date(now).toISOString(), ahead = (at: string) => Date.parse(at) > now;
    const past = (at: number | undefined) => (at === undefined ? undefined : Math.min(at, now)), known = (at: number | undefined) => (at !== undefined && at > now ? undefined : at);
    this.jobAt = Math.min(this.jobAt, now); this.overflowAt = Math.min(this.overflowAt, now);
    this.pageAt = Math.min(this.pageAt, now); // all is halted: only a click goes on, and that is somebody there
    if (this.holdAskedAt > now) this.holdAskedAt = -Infinity;
    if (this.audio.at && ahead(this.audio.at)) this.audio.at = iso;
    if (this.kept.at > now) this.kept = { at: -Infinity, n: 0 };
    if (this.taken.at > now) this.taken = { at: -Infinity, n: 0 };
    for (const h of this.heard) h.last = Math.min(h.last, now);
    for (const p of this.pins.values()) p.at = Math.min(p.at, now);
    for (const i of this.instances.values()) {
      this.note(i, 'The clock of the server was set back, so transmitting was stopped. Click to go on.', 'warn');
      if (ahead(i.lastSeen)) i.lastSeen = iso;
      i.stoppedAt = past(i.stoppedAt); i.noColdAt = past(i.noColdAt);
      i.lastDecodeAt = past(i.lastDecodeAt); i.dialSince = past(i.dialSince); i.watchSince = past(i.watchSince);
      for (const x of [...(i.sent ?? []), ...i.logged]) if (ahead(x.at)) x.at = iso;
      for (const x of [i.answered, i.asked]) if (x) x.at = Math.min(x.at, now);
      if (i.txAcc) i.txAcc.start = Math.min(i.txAcc.start, now);
      if (i.tries) i.tries.txEnd = past(i.tries.txEnd);
      if (i.lastTx && i.lastTx.end > now) i.lastTx = undefined;
      for (const [k, c] of i.addressed) if (c.at > now) i.addressed.delete(k);
      for (const [k, at] of i.seen) if (at > now) i.seen.delete(k);
      // asked again, not taken for fresh
      if ((i.keyedAt ?? -Infinity) > now && !i.status?.txEnabled) i.latePress = now;
      i.keyedAt = known(i.keyedAt); i.latePress = known(i.latePress); i.lastPriv = known(i.lastPriv); i.last60 = known(i.last60); i.shiftAt = known(i.shiftAt);
      if (i.power60 && i.power60.at > now) i.power60 = undefined;
    }
    return true;
  }
  /** A click or a call later than now came before a stop pressed now (a clock set back by less than that), so it does not count. */
  private forgetFuture(now: number): void {
    if (this.repliedAt > now) this.repliedAt = -Infinity;
    for (const i of this.instances.values()) {
      if (i.handAt !== undefined && i.handAt > now) i.handAt = undefined;
      for (const [k, at] of i.tried ?? []) if (at > now) i.tried!.delete(k);
    }
  }
  private orphaned = new WeakSet<Instance>();
  /** WSJT-X went silent in the middle of a transmission (it crashed): the radio is told to receive, once. */
  private orphanTries = new WeakMap<Instance, number>();
  async unkeyOrphan(link?: CommandLink): Promise<boolean> {
    const now = clock().getTime();
    for (const i of this.instances.values()) {
      const quiet = now - Date.parse(i.lastSeen);
      if (quiet < 40_000) { this.orphaned.delete(i); this.orphanTries.delete(i); continue; }
      if (!i.status?.transmitting || quiet > 600_000 || this.orphaned.has(i)) continue;
      const id = activeRigId(this.log);
      if (!id) continue;
      const j = link ? { link: async () => link, close: () => {} } : jobLink(this.log, id);
      try {
        const c = await j.link();
        // a picture or a tune of ours is on the air: theirs to end. Any other job (satellite tracking, a scan) never keys
        if (KEYING_JOBS.has(rigHolder(this.log, id) ?? '')) continue;
        const ptt = await readPtt(c);
        // done only once the radio itself says so: asked again in 5 s otherwise
        if (ptt === '0') { this.orphaned.add(i); return true; }
        if (ptt === null) continue;
        // a minute of it is enough: what still transmits then is keyed by hand
        const tries = (this.orphanTries.get(i) ?? 0) + 1;
        this.orphanTries.set(i, tries);
        if (tries > 12) { this.orphaned.add(i); return true; }
        await c.command('T 0');
        const text = 'WSJT-X stopped answering in the middle of a transmission: the radio was told to receive.';
        if (!i.notices.some((n) => n.text === text && now - Date.parse(n.at) < 600_000)) this.note(i, text, 'bad');
        return true;
      } catch { /* the radio is out of reach too: tried again in 5 s */ } finally { j.close(); }
    }
    return false;
  }

  /** When the operator last clicked something that transmits. */
  private repliedAt = -Infinity;
  /** Counts, not times (a clock can be set back): clicks that call someone now (not one that only queues), and Halts and jobs. */
  calls = 0;
  private halts = 0;
  clicked(inst: Instance, callsNow = true): void { this.settleClock(); this.repliedAt = clock().getTime(); if (callsNow) { this.calls++; inst.latePress = undefined; } inst.autoReplies = { dx: '', n: 0 }; }

  /** The active rig's repeater shift ('+', '-', 'None' or null). Tests replace it. */
  readShift = async (): Promise<{ rid: number | null; shift: string | null }> => {
    const rid = activeRigId(this.log);
    if (!rid) return { rid: null, shift: null };
    try { return { rid, shift: await readShift(await watcher(this.log, rid).link()) }; } catch { return { rid, shift: null }; }
  };
  /** Repeater shift off on the rig. Tests replace it. */
  clearShift = (rid: number): Promise<void> => setSimplex(this.log, rid);

  readPower = async (): Promise<{ rid: number | null; watts: number | null }> => {
    const rid = activeRigId(this.log);
    if (!rid) return { rid: null, watts: null };
    const st = await watcher(this.log, rid).touch().catch(() => null);
    return { rid, watts: st && st.status === 'online' && st.power !== undefined ? st.power : null };
  };

  /**
   * Who each call is (name "Pat", place "Dayton, OH"), for the band activity list and the logbook. What the lookup_cache
   * table holds is answered at once (the logbook waited 5 s for names it already had, 2026-12-11). The rest is looked up
   * in the background (a call costs QRZ one query a month), one at a time, a second after each real QRZ query; a miss is
   * remembered as empty so it is not asked again this run.
   */
  private who = new Map<string, Who | null>();
  private whoQueue: string[] = [];
  private whoBusy = 0;
  whoFor(call: string): Who | undefined {
    const v = this.who.get(call);
    if (v !== undefined) return v ?? undefined;
    if (process.env.W1GIV_WSJTX_WHO === 'off' || this.whoQueue.includes(call)) return undefined;
    const had = lookupCached(this.log, call);
    if (had) this.who.set(call, whoOf(had.result));
    if (!had || had.stale) { this.whoQueue.push(call); this.pumpWho(); }
    return (had && this.who.get(call)) ?? undefined;
  }
  private pumpWho(): void {
    while (this.whoBusy < 1 && this.whoQueue.length) {
      const call = this.whoQueue.shift()!;
      this.whoBusy++;
      let gap = 0;
      lookupCall(this.log, call).then((l) => {
        // only a query that really went to QRZ (or callook) earns the pause; a cache hit goes straight on
        gap = l.sources.some((x) => (x.source === 'qrz' || x.source === 'callook') && x.status !== 'skipped' && !x.cachedAt) ? 1000 : 0;
        this.who.set(call, whoOf(l));
      }, () => { if (!this.who.has(call)) this.who.set(call, null); gap = 1000; }).finally(() => { const t = setTimeout(() => { this.whoBusy--; this.pumpWho(); }, gap); t.unref?.(); });
    }
    if (this.who.size > 5000) this.who.clear();
  }

  /**
   * Answer a decode. WSJT-X selects the station for any Reply, but turns Enable Tx on only when the message starts
   * with CQ or QRZ or holds "73 " (replyToCQ in its source): a report sent to us only fills in the boxes, and nothing
   * keys (2026-12-10). So with Tx off, or on for someone else, their last CQ is answered first, which turns it
   * on, and then their message itself, which picks the right reply; both land long before anything is sent. A 73
   * matches with the space WSJT-X pads its line with. If Tx is still off after that, the PC helper presses the button.
   * With Hold Tx Freq ticked any Reply turns it on, and one to a 73 that ends our contact leaves WSJT-X ready to key on
   * some later message (3.0.2's processMessage returns before it clears the click), so that one is never sent.
   */
  /** Halts, jobs, clicks, stops by the server or by hand, the dial and the mode: the same text while none of them changed. */
  private untouched(inst: Instance): string {
    return JSON.stringify([this.halts, this.calls, inst.stops ?? 0, inst.stoppedAt ?? null, inst.haltSent ?? null, inst.status?.dialHz, inst.status?.mode]);
  }

  /** Nothing is being transmitted, was stopped or was picked since the wait was given up. */
  private mayGoBack(inst: Instance, o: NonNullable<Instance['passed']>): boolean {
    const st = inst.status;
    return !!st && !st.transmitting && o.then === this.untouched(inst) && [bare(o.wait.dx), o.to].includes(bare(st.dxCall));
  }

  async answer(inst: Instance, d: DecodeOut): Promise<void> {
    const st = inst.status, call = d.call ? bare(d.call) : '', cqLike = /^(CQ|CQDX|QRZ) /.test(d.message.trim().toUpperCase());
    const ready = !!st?.txEnabled && bare(st.dxCall) === call;
    const theirs73 = d.toMe && /\s73(\s|$)/.test(d.message.trim()); // it ends our own contact: nothing to send
    if (!call) return;
    // a Reply or Configure now would replace the rest of a contact with someone else (2026-12-15)
    const mid = exchangeWith(inst, clock().getTime());
    // nothing has gone out to the one answered a moment ago instead of the station we called
    const o = inst.passed, since = clock().getTime() - (o?.back ?? -Infinity), back = o && bare(o.wait.dx) === call && since >= 0 && since < 2000 ? o.to : null;
    if (mid && mid !== call && mid !== back) { this.note(inst, `Not sent to ${call}: it would have cut off your contact with ${mid}.`, 'warn'); return; }
    if (theirs73) {
      if (st && bare(st.dxCall) !== call) await this.send(inst, encode.configure(inst.id, { fastMode: st.fastMode, dxCall: d.call!, generate: true }));
      return;
    }
    this.answering(inst);
    inst.answered = { call, at: clock().getTime() };
    inst.asked = { cq: false, call, at: clock().getTime() };
    if (cqLike || ready) return this.send(inst, encode.reply(inst.id, d, 0));
    const pm = st ? periodMs(st) : 15_000, slot = (x: DecodeOut) => Math.floor(x.timeMs / pm) % 2;
    const cq = [...inst.decodes].reverse().find((x) => x.cq && !x.offAir && x.call && bare(x.call) === call && x.band === d.band && slot(x) === slot(d)
      && /^(CQ|QRZ) /.test(x.message.trim().toUpperCase()) && d.timeMs - x.timeMs >= 0 && d.timeMs - x.timeMs < 900_000);
    if (cq) await this.send(inst, encode.reply(inst.id, cq, 0));
    // WSJT-X takes a report, R-report or RR73 as part of our contact only from the station in its DX Call box; from any
    // other it starts over with a plain report (processMessage in its source; N6YYZ got one for an R-report, 2026-12-10).
    // Gone back to a station: WSJT-X may hold the other one already, though its Status has not said so.
    // The call goes in the box without "Generate Std Msgs": in 3.0 that button also queues a click on Tx1 for after the
    // current event, which can land after our Reply has picked the R-report, so a station tail-ending with a report got
    // our grid (2026-12-12). processMessage writes the messages for the new call itself.
    else if (st && d.toMe && (bare(st.dxCall) !== call || back) && !opensWithGrid(d.message)) await this.send(inst, encode.configure(inst.id, { fastMode: st.fastMode, dxCall: d.call! }));
    await this.send(inst, encode.reply(inst.id, d, 0));
    if (/\s(RR)?73$/.test(d.message.trim())) await this.send(inst, encode.reply(inst.id, { ...d, message: `${d.message.trim()} ` }, 0));
    // after our RR73 WSJT-X has its CQ picked until it takes the Reply: with Enable Tx pressed it would call CQ
    if (ended(inst.sent?.at(-1)?.message ?? '', call) && /\sR[+-]\d{2}$/i.test(d.message.trim())) return;
    const halts = this.halts;
    const t = setTimeout(() => {
      const now = inst.status;
      if (this.halts !== halts || !now || now.txEnabled || now.transmitting || bare(now.dxCall) !== call) return;
      this.enableFor = { inst, call };
      this.enableTxAt = clock().getTime();
    }, 300);
    t.unref?.();
  }

  /**
   * The operator clicked a station. Answered at once, on a clear spot; but a click too far into our slot would go out
   * too short to be decoded, so it waits until WSJT-X no longer starts one in this slot, and goes in the next. Until
   * then a Halt (here or in WSJT-X), another click, a stop by the server or a move of the dial drops it.
   */
  async answerClick(inst: Instance, d: DecodeOut, opts: { queue?: boolean } = {}): Promise<{ next: boolean; queued?: { with: string | null } }> {
    this.clicked(inst, false);
    if (!d.toMe) inst.run = undefined; // he went looking himself
    inst.queued = undefined; // the newest click wins
    const call = bare(d.call ?? ''), band = d.band ?? (inst.status?.dialHz ? bandOf(inst.status.dialHz) : '');
    const busy = call && band ? workingWith(inst, call, band, inst.status?.deCall ?? '', clock().getTime()) : null;
    // the page may not know yet that our contact goes on (its status is up to a second old): the server decides
    const mid = call ? exchangeWith(inst, clock().getTime()) : null, cut = mid && mid !== call ? mid : null;
    if (call && band && (opts.queue || busy || cut)) {
      this.queue(inst, d, call, band);
      this.note(inst, opts.queue || cut ? `${call} is next: called when ${cut ? `your contact with ${cut}` : 'this contact'} is over${busy ? ` and ${call} is free (working ${busy} now)` : ''}.` : `${call} is working ${busy}: called when they are free.`);
      return { next: false, queued: { with: busy } };
    }
    this.calls++; inst.latePress = undefined;
    return this.sendAnswer(inst, d);
  }
  private queue(inst: Instance, d: DecodeOut, call: string, band: string): void {
    inst.queued = { d, call, band, at: clock().getTime(), clickAt: this.repliedAt, stops: inst.stops ?? 0 };
  }
  /** Answer now, or in the next slot when it is too late in this one; a station seen busy by then is queued instead. */
  private async sendAnswer(inst: Instance, d: DecodeOut): Promise<{ next: boolean }> {
    const other = this.disturbed(inst), ps = inst.status ? periodS(inst.status) : 15, who = d.call ?? d.message.trim();
    const at = clock().getTime(), into = intoSlot(d.utc, ps, at), ft = /^FT[48]$/.test(inst.status?.mode ?? ''), next = into >= ps * (ft ? TOO_LATE : NO_START);
    const drop = (why: string) => { if (why !== 'other') this.note(inst, `Your answer to ${who} was dropped: ${why}.`, 'warn'); };
    const go = async () => {
      // the station may have gone to work someone else while this waited (2026-12-14): wait for them instead
      const call = bare(d.call ?? ''), band = d.band ?? (inst.status?.dialHz ? bandOf(inst.status.dialHz) : '');
      const busy = call && band ? workingWith(inst, call, band, inst.status?.deCall ?? '', clock().getTime()) : null;
      if (busy && !other()) {
        this.queue(inst, d, call, band);
        this.note(inst, `${call} is working ${busy}: not called yet. You call them when they are free.`, 'warn');
        return;
      }
      const mid = exchangeWith(inst, clock().getTime());
      if (mid && mid !== call && call && band && !other()) {
        this.queue(inst, d, call, band);
        this.note(inst, `${call} is next: called when your contact with ${mid} is over.`);
        return;
      }
      // already going out to them: another Reply would only restart it, shorter (AD5HA, 2026-12-16, 4.8 s lost)
      const on = inst.status;
      if (call && on?.transmitting && bare(on.txMessage.trim().split(/\s+/)[0] ?? '') === call) { this.note(inst, `Already sending to ${call}.`); return; }
      await this.clearSpot(inst, d, ps);
      const why = other();
      if (why) return drop(why);
      await this.answer(inst, d);
      // how late into our slot it went: the record for "it did not key" (an answer about 1 s late once waited a whole cycle)
      const s = intoSlot(d.utc, ps, clock().getTime());
      this.note(inst, `Answered ${who} ${next ? 'for the next slot' : s > 0 ? `${s.toFixed(1)} s into the slot` : `${(-s).toFixed(1)} s before the slot`}.`);
    };
    if (!next || into >= ps * NO_START) { await go(); return { next }; }
    this.note(inst, `Your answer to ${who} waits for the next slot: this one started ${into.toFixed(1)} s ago.`);
    const free = at + (ps * NO_START - into) * 1000 + 200, giveUp = Date.now() + ps * 2000;
    // a transmission, or Enable Tx, that ends well before its time was stopped by hand in WSJT-X
    const early = at + (wholeBy(ps) - into) * 1000;
    const busy = inst.busyDx; // the server turning Enable Tx off there is no Halt
    let was = { tx: !!inst.status?.transmitting, on: !!inst.status?.txEnabled };
    const wait = () => {
      const t = setTimeout(() => {
        const now = clock().getTime(), st = inst.status, why = other() ?? this.heldReason();
        if (why) return drop(why);
        const is = { tx: !!st?.transmitting, on: !!st?.txEnabled };
        if (now < early && ((was.tx && !is.tx) || (was.on && !is.on && inst.busyDx === busy))) return drop('transmitting was stopped');
        was = is;
        if (Date.now() > giveUp) return drop('the radio did not get free in time');
        if (now < free || is.tx || !st?.dialHz) wait(); else go().catch(() => {});
      }, 100);
      t.unref?.();
    };
    wait();
    return { next };
  }
  /**
   * Before an answer: our signal on a clear spot, not on the station's own frequency. A contact under way stays where
   * it is. Only with the helper there and Hold Tx Freq ticked, else the answer goes out as WSJT-X sends it; and only
   * when there is time: neither so late that the wait would make the answer too short, nor with Enable Tx on as a slot
   * starts, when a transmission would begin in the middle of it.
   */
  private async clearSpot(inst: Instance, d: DecodeOut, ps: number): Promise<void> {
    const st = inst.status, now = clock().getTime(), call = bare(d.call ?? '');
    if (!st || st.transmitting || !this.helperOn() || this.audio.hold !== true) return;
    const into = intoSlot(d.utc, ps, now), slot = (now / 1000) % ps;
    if (into < ps * TOO_LATE && into > ps * TOO_LATE - 1) return;
    if (st.txEnabled && (slot > ps - 2 || slot < 0.5)) return;
    if (inst.sent?.some((m) => now - Date.parse(m.at) < 180_000 && bare(m.message.split(/\s+/)[0]) === call)) return;
    const spot = answerSpot(inst, d, now);
    if (spot !== null) await this.moveTxTo(inst, spot, 800);
  }

  /** Say what the server did on its own: the latest for the page's banner, the last 20 for its history. */
  noteAnswer(inst: Instance, text: string, level?: 'warn' | 'bad'): void { this.note(inst, text, level); }
  /** Called when WSJT-X reports a new band (src/features/tune.ts presses the tuner). */
  bandListeners: ((inst: Instance, band: string, mode: string) => void)[] = [];

  /**
   * Transmit lock (the NanoVNA is on the coax, src/features/vna): while it holds, Enable Tx is turned off whenever
   * WSJT-X shows it on, the helper is never told to tick it, and the page cannot answer or call CQ. It lapses by
   * itself after `ms`, so a crash in the middle cannot leave the station unable to transmit.
   */
  private hold: { reason: string; until: number } | null = null;
  holdTx(reason: string, ms: number): void {
    this.hold = { reason, until: clock().getTime() + ms };
    for (const i of this.instances.values()) { this.pressUnderWay(i, clock().getTime()); this.dropPlans(i); i.stoppedAt = clock().getTime(); }
    for (const i of this.instances.values()) if (i.status?.txEnabled || i.status?.transmitting) this.send(i, encode.haltTx(i.id, false)).catch(() => {});
  }
  releaseTx(): void { this.hold = null; }
  /** Holds kept by other features until they let go (SSTV on the radio): WSJT-X may not transmit meanwhile. */
  readonly holds = new Map<string, string>();
  /**
   * A job (a scan, a memory write) takes the radio: like Halt for everything the server would do by itself, so no late
   * answer, caller or CQ goes out afterwards until the operator clicks again.
   */
  jobTookRadio(): void {
    const t = clock().getTime();
    this.settleClock(); this.jobAt = t; this.halts++; this.forgetFuture(t); this.resumeCq = null; this.enableTxAt = undefined; this.enableFor = undefined; this.moveTx = null;
    for (const i of this.instances.values()) { this.pressUnderWay(i, t); this.dropPlans(i); i.stoppedAt = t; i.wait = undefined; i.siteCq = undefined; i.run = undefined; i.queued = undefined; i.autoReplies = { dx: '', n: 0 }; }
  }
  /** Why transmitting is held now, or null. */
  heldReason(forWsjtx = true): string | null {
    if (this.hold && clock().getTime() < this.hold.until) return this.hold.reason;
    // a feature's hold (SSTV) keeps WSJT-X quiet; the tuner may still key (forWsjtx false)
    if (forWsjtx) for (const r of this.holds.values()) return r;
    // a job that moves the dial or keys a carrier has the radio: WSJT-X must not send into the middle of it
    const id = activeRigId(this.log), who = id ? rigHolder(this.log, id) : undefined;
    return who === 'the scanner' || who === 'the noise scan' || who === 'the tune carrier' || who === 'the tuner' || who === 'switching a tune carrier off' || who === 'a memory write' || who === 'a memory read' || who === 'the SSTV sender' ? `${who} is using the radio` : null;
  }

  private note(inst: Instance, text: string, level?: 'warn' | 'bad'): void {
    const n: Notice = { at: clock().toISOString(), text, ...(level ? { level } : {}) };
    inst.notice = n;
    inst.notices.unshift(n);
    inst.notices.splice(MAX_NOTICES);
  }

  /** The site's own CQ (free text): only while it runs does the server answer the first caller. */
  markSiteCq(inst: Instance, text: string | null): void { inst.siteCq = text ? text.trim().toUpperCase() : undefined; }

  /**
   * CQ from the site: on a clear spot, and with Enable Tx pressed by the helper, which does what UDP cannot. Null when
   * something else came first.
   */
  async callCq(inst: Instance, text: string, still = () => true, coming = false): Promise<{ enableTx?: 'helper' | 'click'; txDf?: number } | null> {
    // with a second computer sending as WSJT-X nothing is pressed: the page then says to click Enable Tx there
    const helper = this.helperOn() && !this.crowded(), spot = helper ? cqSpot(inst, clock().getTime(), coming && this.appSlot && inst.status ? this.comingSlot(inst.status) : undefined) : null;
    if (spot !== null && !await this.moveTxTo(inst, spot) || !still()) return null;
    const txDf = spot !== null && inst.status?.txDf === spot ? { txDf: spot } : {};
    inst.asked = { cq: true, call: null, at: clock().getTime() };
    await this.send(inst, encode.freeText(inst.id, text, true));
    // its first caller is answered by the server (WSJT-X does not sequence free text)
    this.markSiteCq(inst, text);
    if (inst.status?.txEnabled) return txDf;
    if (helper) this.requestEnableTx();
    return { enableTx: helper ? 'helper' : 'click', ...txDf };
  }
  private answering(inst: Instance): void { if (inst.run) { inst.run.askedAt = clock().getTime(); inst.run.asked = 'answer'; inst.run.gaveUp = undefined; inst.wait = undefined; } }
  startRun(inst: Instance, text: string): void {
    const now = clock().getTime(), st = inst.status;
    inst.run = st ? { text, dialHz: st.dialHz, mode: st.mode, since: now, askedAt: now, asked: 'cq' } : undefined;
  }
  /** Stop CQ: a CQ going out stops now, a contact under way is finished. */
  async stopCq(inst: Instance): Promise<{ contact: string | null }> {
    this.cqWait = null; this.cqSlot = null; this.cqOff = true;
    const st = inst.status, run = inst.run, on = !!st && (st.txEnabled || st.transmitting);
    const contact = run?.asked === 'answer' || (!!st?.transmitting && !st.txMessage.trim().toUpperCase().startsWith('CQ '));
    inst.run = undefined;
    this.resumeCq = null;
    if (contact) inst.noColdAt = clock().getTime();
    if (contact) return { contact: st && (on || inst.wait) ? bare(st.dxCall) || null : null };
    await this.haltAll(false);
    return { contact: null };
  }
  private endRun(inst: Instance, why: string, stopped = true): void { inst.run = undefined; if (stopped) inst.stoppedAt = clock().getTime(); this.dropPress(inst); this.note(inst, `CQ stopped: ${why}.`, 'warn'); }
  /**
   * Somebody stopped transmitting in WSJT-X: our signal ended well before its time with Enable Tx off, or Enable Tx
   * went off and neither the server did it nor WSJT-X by itself, which it does as our RR73 or 73 begins (with that
   * message already in its status). Like a Halt, nothing goes out on its own after it.
   */
  private handStop(inst: Instance, next: WStatus): void {
    const st = inst.status, run = inst.run, now = clock().getTime();
    if (!st || next.txEnabled || now - (inst.haltSent ?? -Infinity) < 5_000) return;
    let why = '';
    if (st.transmitting && !next.transmitting && /^FT[48]$/.test(next.mode)) {
      // counted from the slot it began in (a second early is the clocks): a status packet lost at its end is no Halt
      const ps = periodS(next), began = Date.parse(inst.sent?.at(-1)?.at ?? '') / 1000 + 1;
      if (now / 1000 - Math.floor(began / ps) * ps < wholeBy(ps)) why = 'transmit was stopped in WSJT-X';
    }
    if (!why && st.txEnabled) {
      const last = (m: string) => m.trim().toUpperCase().split(/\s+/).at(-1)!, to = bare(next.txMessage.trim().split(/\s+/)[0]);
      // after the next CQ was asked for, an old RR73 says nothing, unless they asked for it again since
      const again = [...inst.addressed.values()].some((c) => bare(c.call) === to && c.at > (inst.lastTx?.end ?? Infinity) && !FINAL.test(last(c.message)));
      if (!FINAL.test(last(next.txMessage)) || (run?.asked === 'cq' && !again)) why = next.txWatchdog ? 'nobody answered for as long as WSJT-X allows' : 'transmit was turned off in WSJT-X';
    }
    if (!why) return;
    inst.stoppedAt = now;
    if (run) this.endRun(inst, why); else this.dropPress(inst);
  }
  /** A transmission starts: what it is says what the run is doing, whoever asked for it. */
  private runSends(inst: Instance, st: WStatus): void {
    const run = inst.run, msg = st.txMessage.trim().toUpperCase();
    if (!run) return;
    run.asked = msg.startsWith('CQ ') ? 'cq' : 'answer';
    // whoever answers our CQ gets a report: a call with our grid is to a station the operator picked himself
    if (run.asked === 'answer' && opensWithGrid(msg)) this.endRun(inst, `you called ${bare(msg.split(/\s+/)[0])}`, false);
  }
  /**
   * When a page last said someone is at it: visible, and used in the last 10 minutes (web/src/app.tsx). Calling CQ
   * again is automatic control, lawful only with the control operator at the control point (47 CFR 97.109, 97.221),
   * so without that the run ends, and a CQ already enabled is halted. A page merely left open does not count.
   */
  pageAt = -Infinity;
  /** No page has reported for 150 s; a report from later than now means the clock was set back, and counts as none. */
  private nobodyThere(now: number): boolean { return now - this.pageAt > 150_000 || this.pageAt - now > 5_000; }
  /** Twice a second: the next CQ, when the contact is over. */
  cqTick(inst: Instance): void {
    const run = inst.run;
    if (!run || run.busy) return;
    const now = clock().getTime(), held = this.heldReason();
    // a CQ already on the air is stopped too; a contact under way is left to end
    const quit = () => {
      if (run.asked !== 'cq') return;
      if (inst.status?.txEnabled || inst.status?.transmitting) this.stop(inst).catch(() => {});
      else this.pressUnderWay(inst, now);
    };
    if (held) { quit(); return this.endRun(inst, held); }
    if (this.crowded(now)) { quit(); return this.endRun(inst, CROWDED); }
    if (this.nobodyThere(now)) {
      quit();
      return this.endRun(inst, 'nobody is at a W1GIV page (none open, or none used for 10 minutes)');
    }
    // logged a moment ago, or worked from where they are now: not answered by itself (the operator, 2026-12-17: "Ignore them")
    const recent = (call: string, band: string) => this.ignoredOf(inst, call, band) || inst.logged.some((l) => bare(l.call) === call && l.band.toUpperCase() === band && now - Date.parse(l.at) < CALLED_MS);
    const newer = newestCaller(inst, run, now, recent);
    if (newer && inst.answeredUtc !== newer.d.utc) {
      run.dropped = [...(run.dropped ?? []), newer.from];
      inst.answeredUtc = newer.d.utc;
      this.answer(inst, newer.d).catch(() => {});
      this.note(inst, `${newer.from} did not answer your 2 reports and ${newer.d.call} called you: switched to ${newer.d.call}.`);
      return;
    }
    const step = cqNext(inst, run, now, recent);
    if (step.do === 'wait') return;
    if (step.do === 'end') {
      // the CQ itself must not go on somewhere else, with nothing on the page to stop it
      quit();
      return this.endRun(inst, step.why);
    }
    if (!this.helperOn()) return this.endRun(inst, 'the PC helper is not running');
    run.askedAt = now; run.gaveUp = undefined;
    if (step.do === 'answer') {
      inst.answeredUtc = step.d.utc;
      this.answer(inst, step.d).catch(() => {});
      this.note(inst, `${step.d.call} called you: replying before the next CQ.`);
      return;
    }
    run.asked = 'cq'; run.busy = true; inst.wait = undefined;
    this.callCq(inst, run.text, () => inst.run === run && run.asked === 'cq' && !inst.status?.txEnabled).then((r) => { if (r) this.note(inst, 'Calling CQ again.'); }, () => {}).finally(() => { run.busy = false; });
  }

  /** Twice a second: the queued station, once our contact is over and it is free. */
  queueTick(inst: Instance): void {
    const q = inst.queued;
    if (!q) return;
    const now = clock().getTime(), held = this.heldReason();
    const end = (why: string | null) => { inst.queued = undefined; if (why) this.note(inst, `Your queued call to ${q.call} was dropped: ${why}.`, 'warn'); };
    // another click (or Call CQ) replaced it; a Halt here or in WSJT-X, a job or a stop by the server ends it
    if (this.repliedAt !== q.clickAt) return end(null);
    if (this.stopAt() > q.at || (inst.stoppedAt ?? -Infinity) > q.at || (inst.stops ?? 0) !== q.stops) return end('transmitting was stopped');
    if (held) return end(held);
    const step = queueNext(inst, q, inst.status?.deCall ?? '', now);
    if (step.do === 'wait') return;
    if (step.do === 'drop') return end(step.why);
    if (step.do === 'busy') {
      q.busySince ??= now;
      if (q.told !== step.with) { q.told = step.with; this.note(inst, `${q.call} is working ${step.with}: you call them when they are free (up to ${BUSY_MS / 60_000} minutes).`); }
      return;
    }
    inst.queued = undefined; inst.releasedAt = now;
    this.sendAnswer(inst, step.d).then(() => {}, () => {});
  }

  /** A fresh decode from `call` addressed to us on `band` at or after `since` (ms). */
  private calledSince(inst: Instance, call: string, band: string, since: number): boolean {
    return (inst.addressed.get(`${call}|${band}`)?.at ?? -1) >= since;
  }

  handle(buf: Buffer, from: { address: string; port: number }): void {
    // nothing can be sent to port 0
    if (buf.length > MAX_PACKET || !from.port || !allowed(from.address)) return;
    const m = parse(buf);
    if (!m || !m.id || m.id.length > 64) return;
    // no program sends such a decode: it is kept for ever, so it is not taken at all
    if (m.type === 'decode' && ([...m.decode.message].length > MAX_TEXT || [...m.decode.mode].length > MAX_MODE)) return;
    const now = clock().toISOString();
    this.settleClock();
    this.evict(Date.parse(now));
    this.remember(m.id, from, Date.parse(now));
    // An instance id stays with the address it was first heard from: a packet from elsewhere with the same id cannot
    // redirect Halt Tx or replies, nor feed it decodes
    const pin = this.pins.get(m.id);
    if (pin && pin.address !== from.address) return;
    let inst = this.instances.get(m.id);
    if (!inst) {
      const made: Instance = { id: m.id, address: from.address, port: from.port, version: '', lastSeen: now, status: null, decodes: [], logged: [], notices: [], addressed: new Map(), seen: new Map() };
      // a QSO is never thrown away, even when it is the first thing heard after a restart
      if (m.type === 'adif') { this.logAdif(made, m.adif); return; }
      // only a real Status makes a new one; after that (a silence, a sleep) any packet brings it back
      if (m.type === 'close' || (!pin && (m.type !== 'status' || !realStatus(m.status))) || !this.room(from.address, Date.parse(now))) return;
      inst = made;
      this.instances.set(m.id, inst);
      this.crowdNote(from.address, Date.parse(now));
      // A new instance (or this server just restarted): ask WSJT-X to send its band activity again, so the page is
      // not empty until the next period. Those come back with isNew false and count for nothing but the list.
      const i = inst; setTimeout(() => { this.send(i, encode.replay(i.id)).catch(() => {}); }, 500);
    }
    this.pins.set(m.id, { address: from.address, at: Date.parse(now) });
    this.lastHeardAt = now;
    inst.port = from.port;
    inst.lastSeen = now;
    switch (m.type) {
      case 'heartbeat': inst.version = m.version; break;
      case 'status': {
        if (m.status.decoding || !inst.lastDecodeAt) inst.lastDecodeAt = Date.now();
        // the site's CQ ends when Enable Tx goes off
        if (inst.status?.txEnabled && !m.status.txEnabled) inst.siteCq = undefined;
        const samePort = inst.statusPort === inst.port;
        inst.statusPort = inst.port;
        if (samePort && inst.status && !inst.status.txEnabled && m.status.txEnabled && Date.parse(now) - (inst.keyedAt ?? -Infinity) > PRESSED_MS) inst.handAt = Date.parse(now);
        if (inst.status?.transmitting && !m.status.transmitting) inst.lastTx = { start: Date.parse(inst.sent?.at(-1)?.at ?? now), end: Date.parse(now), message: inst.status.txMessage.trim() };
        this.handStop(inst, m.status);
        // the press handed over before a stop
        if (m.status.txEnabled && inst.latePress !== undefined) {
          const late = Date.parse(now) - inst.latePress < LATE_PRESS_MS;
          inst.latePress = undefined;
          if (late) { this.stop(inst).catch(() => {}); this.note(inst, 'Enable Tx came on after it was stopped, so it was turned off again.', 'warn'); }
        }
        if (m.status.transmitting && m.status.txMessage.trim() && (!inst.status?.transmitting || inst.status.txMessage !== m.status.txMessage)) this.runSends(inst, m.status);
        if (m.status.transmitting && !inst.status?.transmitting && m.status.txMessage.trim()) {
          const pm = periodMs(m.status), t = clock().getTime() % 86400_000;
          const start = Math.floor(t / pm) * pm;
          const utc = [Math.floor(start / 3600_000), Math.floor(start / 60_000) % 60, Math.floor(start / 1000) % 60].map((x) => String(x).padStart(2, '0')).join('');
          (inst.sent ??= []).push({ utc, message: m.status.txMessage.trim(), df: m.status.txDf, at: now });
          if (inst.sent.length > 8) inst.sent.shift();
          inst.sentOn = { dialHz: m.status.dialHz, mode: m.status.mode };
          const to = bare(m.status.txMessage.trim().split(/\s+/)[0]), tried = (inst.tried ??= new Map());
          if (tried.size > 300) tried.clear();
          tried.set(`${to}|${bandOf(m.status.dialHz)}`, Date.parse(now));
        } else if (m.status.transmitting && inst.status?.transmitting && m.status.txMessage.trim() && m.status.txMessage.trim() !== inst.status.txMessage.trim()) {
          // WSJT-X restarted the transmission under way with another message (a Reply, a Tx click): what went out is
          // the new one. Our record of the old one would be wrong (an RR73 that never went, 2026-12-15).
          const was = inst.status.txMessage.trim(), is = m.status.txMessage.trim(), s = inst.sent?.at(-1);
          if (s) s.message = is;
          if (inst.txAcc) inst.txAcc.msg = is;
          if ((inst.tried?.size ?? 0) > 300) inst.tried!.clear();
          (inst.tried ??= new Map()).set(`${bare(is.split(/\s+/)[0]!)}|${bandOf(m.status.dialHz)}`, Date.parse(now));
          this.note(inst, `WSJT-X changed the message going out from "${was}" to "${is}".`, 'warn');
        }
        if (m.status.dialHz && !inst.status?.dialHz) inst.dialSince = Date.parse(now);
        if (inst.status && bandOf(inst.status.dialHz) !== bandOf(m.status.dialHz)) {
          inst.bandSince = now;
          const was = bandOf(inst.status.dialHz), band = bandOf(m.status.dialHz), mode = m.status.mode;
          // a radio coming back (dial 0, then a band) is not a band change: nothing may key because it was switched on,
          // nor in the first minute, when WSJT-X can report the band it closed on before the radio's own (it did, and
          // the tuner keyed with somebody at the antenna for all it knew, 2026-12-11)
          // nor while a job (a scan) has the dial, or in the minute after it let go: the dial coming back is no band change
          // (nor when WSJT-X reports it back late: a change back to the band it was on when the job began never counts)
          const rid = activeRigId(this.log), freed = rid ? Date.parse(now) - rigFreedAt(this.log, rid) : Infinity;
          const job = !!rid && (DIAL_JOBS.has(rigHolder(this.log, rid) ?? '') || freed < 60_000);
          let back = false;
          // the band before the job, until the dial is back on it (or for 10 minutes after the job)
          if (job) { if (inst.jobBand === undefined) inst.jobBand = was; else if (band === inst.jobBand) inst.jobBand = undefined; }
          else if (inst.jobBand !== undefined) { back = band === inst.jobBand && freed < 600_000; inst.jobBand = undefined; }
          if (was && band && !job && !back && !this.crowded(Date.parse(now)) && Date.parse(now) - (inst.dialSince ?? Infinity) > 60_000) for (const f of this.bandListeners) try { f(inst, band, mode); } catch { /* a listener never breaks the link */ }
        }
        if ((m.status.txEnabled || m.status.transmitting) && this.heldReason()) this.send(inst, encode.haltTx(inst.id, false)).catch(() => {});
        if (!m.status.transmitting) inst.outside = undefined;
        this.watch60(inst, m.status); this.watchPrivileges(inst, m.status); this.watchShift(inst, m.status); this.watchStale(inst, m.status); this.watchTx(inst, m.status); this.watchTries(inst, m.status); this.watchSwr(inst, m.status);
        const before = inst.status;
        inst.status = m.status;
        try { this.boost?.onStatus(inst, before, m.status); } catch { /* it never breaks the link */ }
        break;
      }
      case 'clear': inst.decodes = []; break;
      case 'close': this.instances.delete(m.id); break;
      case 'decode': this.onDecode(inst, m.decode, now); break;
      case 'adif': this.logAdif(inst, m.adif); break;
      case 'wspr': {
        // a WSPR spot as a decode line: "K1ABC FN42 37" (dBm), offset from the dial in Hz, drift kept
        const w = m.wspr;
        const hh = Math.floor(w.timeMs / 3600_000), mm = Math.floor(w.timeMs / 60_000) % 60;
        const utc = `${String(hh).padStart(2, '0')}${String(mm).padStart(2, '0')}00`;
        const dialHz = inst.status?.dialHz ?? 0;
        const message = `${w.call} ${w.grid} ${w.power}`.trim();
        inst.decodes.push({ isNew: w.isNew, timeMs: w.timeMs, snr: w.snr, dt: w.dt, df: dialHz ? w.freqHz - dialHz : w.freqHz, mode: 'WSPR', message,
          lowConfidence: false, offAir: w.offAir, seq: ++this.seq, utc, at: now, cq: false, call: w.call || null, grid: w.grid || null, toMe: false, needed: null,
          wspr: { freqHz: w.freqHz, drift: w.drift, dbm: w.power } });
        if (inst.decodes.length > MAX_DECODES) inst.decodes.splice(0, inst.decodes.length - MAX_DECODES);
        break;
      }
    }
  }

  /**
   * Whether a station was worked from where it is now (the operator, 2026-12-17): the grid it sends, else the last one it
   * sent on this band or ever; a POTA activator (CQ POTA, or spotted on POTA) never counts as worked.
   */
  private qthOf(inst: Instance, call: string, band: string, grid: string | null, message: string, needed: string | null): { dupe?: true; moved?: true } {
    if (needed !== null && needed !== 'mode') return {}; // not worked on this band at all
    const c = bare(call);
    const theirs = inst.decodes.filter((x) => x.call && bare(x.call) === c && x.band === band);
    const pota = /^CQ POTA\b/i.test(message.trim()) || theirs.some((x) => /^CQ POTA\b/i.test(x.message.trim())) || potaActive(c);
    if (pota) return { moved: true };
    const g = grid ?? theirs.findLast((x) => x.grid)?.grid ?? recentGrid(this.log, c, GRID_KNOWN_MS, clock().getTime());
    if (workedFromHere(this.log, c, band, g, 'DATA')) return { dupe: true };
    return workedFromHere(this.log, c, band, g) ? {} : { moved: true };
  }

  /** A random: no grid in the message, none from it in the decodes kept or the last 3 hours, and a call that could send one. */
  private gridUnknown(inst: Instance, call: string, grid: string | null): boolean {
    if (grid || !canSendGrid(call)) return false;
    const c = bare(call);
    if (c === bare(inst.status?.dxCall)) return false; // the station being worked
    const now = clock().getTime();
    return !inst.decodes.some((x) => x.grid && x.call && bare(x.call) === c && now - Date.parse(x.at) <= GRID_KNOWN_MS) && !recentGrid(this.log, c, GRID_KNOWN_MS, clock().getTime());
  }

  /** The newest decode of a call on a band: a dupe (worked from where it is now) or a random. Never answered by itself. */
  ignoredOf(inst: Instance, call: string, band: string): boolean {
    const c = bare(call);
    const d = inst.decodes.findLast((x) => x.call && bare(x.call) === c && x.band === band);
    return !!(d?.dupe || d?.noGrid);
  }

  private onDecode(inst: Instance, d: WDecode, now: string): void {
    if (!Number.isFinite(d.dt)) d = { ...d, dt: 0 };
    const me = inst.status?.deCall ?? '';
    const p = parseMessage(d.message, me);
    const band = inst.status ? bandOf(inst.status.dialHz) : '';
    const needed = p.call && band ? neededFor(this.log, p.call, band, d.mode === '~' ? 'FT8' : d.mode === '+' ? 'FT4' : inst.status?.mode ?? 'FT8', p.grid, this.logChanged) : null;
    const hh = Math.floor(d.timeMs / 3600_000), mm = Math.floor(d.timeMs / 60_000) % 60, ss = Math.floor(d.timeMs / 1000) % 60;
    const utc = [hh, mm, ss].map((x) => String(x).padStart(2, '0')).join('');
    this.logChanged = false;
    // DX: the caller is outside the live station's own DXCC entity
    const home = liveStation(this.cfg.stations)?.dxcc;
    const ent = p.call ? entityOf(p.call) : null;
    const dx = !!(ent?.dxcc && home && ent.dxcc !== home);
    // A replayed decode (isNew false: band activity sent again after a restart) is old and maybe from another band:
    // it is listed, but it is no evidence of who called, starts nothing and is not collected again
    const fresh = d.isNew && !d.offAir;
    const nowMs = Date.parse(now);
    if (fresh && !d.lowConfidence) inst.watchSince ??= nowMs;
    // the period start: today's date with WSJT-X's time of day (yesterday's when that is ahead of the clock)
    const day = Math.floor(Date.now() / 86400_000) * 86400_000;
    // a time of day past the end of the day is junk: it counts as heard now
    const at = d.timeMs >= 86400_000 ? Date.now() : day + d.timeMs > Date.now() + 60_000 ? day - 86400_000 + d.timeMs : day + d.timeMs;
    const keep = fresh && !d.lowConfidence && !!band && oneMore(this.kept, 15_000, MAX_KEPT, nowMs);
    const md = d.mode === '~' ? 'FT8' : d.mode === '+' ? 'FT4' : d.mode === '`' ? 'FST4' : inst.status?.mode ?? d.mode;
    if (keep) try { recordMessage(this.log, { at, band, dial: inst.status!.dialHz, df: d.df, mode: md, snr: d.snr, message: d.message, call: p.call }); } catch { /* keeping it never breaks decoding */ }
    if (fresh && !d.lowConfidence && p.call && band) {
      if (keep) try { recordRx(this.log, { at, band, freq: (inst.status?.dialHz ?? 0) + d.df, mode: md, call: p.call, grid: p.grid ?? null, snr: d.snr, dt: d.dt }); } catch { /* collecting never breaks decoding */ }
      if (keep && inst.status?.dialHz) try { reportDecode(this.log, { call: p.call, grid: p.grid ?? null, hz: inst.status.dialHz + d.df, snr: d.snr, mode: md, at, band }); } catch { /* nor does reporting */ }
      inst.seen.set(`${p.call}|${band}`, nowMs);
      if (p.toMe && FINAL.test(d.message.trim().toUpperCase().split(/\s+/).at(-1)!)) this.got73(inst, p.call, band, nowMs);
      if (p.toMe) inst.addressed.set(`${p.call}|${band}`, { call: p.call, band, at: nowMs, utc, snr: d.snr, message: d.message.trim() });
      if (inst.seen.size > 3000) this.prune(inst, nowMs);
    }
    const notForMe = p.cq ? cqNotForMe(d.message, me, (c) => { const r = resolveCall(this.log, c); return r ? { dxcc: r.dxcc, cont: r.cont } : null; }) : null;
    const qth = p.call && band ? this.qthOf(inst, p.call, band, p.grid ?? null, d.message, needed) : {};
    const noGrid = p.call && this.gridUnknown(inst, p.call, p.grid ?? null) ? { noGrid: true as const } : {};
    inst.decodes.push({ ...d, seq: ++this.seq, utc, at: now, band, ...p, needed, dx, ...(ent?.dxcc ? { dxcc: ent.dxcc } : {}), ...(notForMe ? { notForMe } : {}), ...qth, ...noGrid });
    if (inst.decodes.length > MAX_DECODES) inst.decodes.splice(0, inst.decodes.length - MAX_DECODES);
    if (fresh && !d.lowConfidence && !p.toMe && inst.status) this.busyDx(inst, d.message, me, nowMs);
    if (!fresh || d.lowConfidence || !p.toMe || !p.call || !inst.status || bare(p.call) === bare(me)) return;
    const st = inst.status;
    // The station we called answers in the same period as somebody decoded a moment earlier who is being answered: it
    // goes first, unless a transmission has begun, anything was stopped, or he picked another station, band or mode since; a 73, theirs or ours, has ended that contact
    const o = inst.passed;
    if (o && o.back === undefined && o.wait.dx === p.call && o.utc === utc && !/(^|\s)73$/i.test(d.message.trim()) && !FINAL.test(o.wait.last.trim().toUpperCase().split(/\s+/).at(-1)!) && this.mayGoBack(inst, o) && !this.heldReason()) {
      o.back = nowMs;
      inst.wait = o.wait;
    }
    if (this.rr73Again(inst, d.message, bare(p.call), nowMs, utc)) return;
    // After our last allowed call: their answer turns Enable Tx back on through a Reply (a double-click on it), so
    // WSJT-X sends the next message of the exchange. Nothing is sent when both sides have already signed (73).
    const w = inst.wait;
    if (w && !w.replied && p.call === w.dx && nowMs <= w.until) {
      w.replied = true;
      const theirs = d.message.trim().toUpperCase().split(/\s+/).at(-1) ?? '';
      if (FINAL.test(w.last.split(/\s+/).at(-1) ?? '') && FINAL.test(theirs)) { this.note(inst, `${p.call} sent ${theirs}: the QSO is complete.`); return; }
      // it goes out once more at most (rr73Again); after that the page offers it
      if (FINAL.test(w.last.split(/\s+/).at(-1) ?? '')) { this.note(inst, `${p.call} sent ${theirs} again: they may still need your RR73. Nothing more goes out unless you pick them up.`); return; }
      // only while somebody clicked, here or in WSJT-X, or had the page open lately, or a CQ run (which needs that itself)
      // is on (97.109). A contact under way is finished for a few minutes after the last sign of somebody at a page
      // (one later than now means the clock was set back, and counts as none)
      const there = this.attended(inst, nowMs);
      if (!there) { this.note(inst, `${p.call} answered (${d.message.trim()}), but nobody is at a W1GIV page: not replied. Click to go on.`, 'warn'); return; }
      const auto = inst.autoReplies?.dx === p.call ? inst.autoReplies.n : 0;
      if (auto >= MAX_AUTO_REPLIES) { this.note(inst, `${p.call} keeps sending "${d.message.trim()}" and is not getting your answer: stopped. Click to try again.`, 'warn'); if (inst.run) inst.run.gaveUp = bare(p.call); return; }
      inst.autoReplies = { dx: p.call, n: auto + 1 };
      this.replySoon(inst, p.call, `${p.call} answered (${d.message.trim()}): replying.`);
      return;
    }
    if (this.lateAnswer(inst, d.message, p.call, band, nowMs, utc)) return;
    // Calling CQ (WSJT-X's own or the site's free text): the first station that opens a QSO with us in a period gets
    // a report, as WSJT-X's "Call 1st" would, so it goes CQ, report, RR73. Not a late R-report, RR73 or 73, nor a call
    // logged on this band in the last 10 minutes. The server waits a moment first: when "Call 1st" is on, WSJT-X has
    // answered by itself and its message no longer starts with CQ, so nothing is sent twice.
    const cqNow = (x: WStatus) => x.txEnabled && (x.txMessage.trim().toUpperCase().startsWith('CQ ') || inst.run?.asked === 'cq');
    if (cqNow(st) && inst.answeredUtc !== utc && opensQso(d.message) && !inst.run?.dropped?.includes(bare(p.call)) && !inst.decodes.at(-1)?.dupe && !inst.decodes.at(-1)?.noGrid
      && !inst.logged.some((l) => l.call.toUpperCase() === p.call && l.band.toUpperCase() === band && nowMs - Date.parse(l.at) < CALLED_MS)) {
      inst.answeredUtc = utc;
      const call = p.call, halts = this.halts, calls = this.calls;
      const go = () => {
        if (this.halts !== halts || this.calls !== calls || this.heldReason()) return;
        const s2 = inst.status;
        if (!s2 || !cqNow(s2)) return; // WSJT-X answered, or TX went off
        const mid = exchangeWith(inst, clock().getTime());
        if (mid && mid !== bare(call)) return; // the rest of another contact goes out first
        this.answering(inst);
        inst.asked = { cq: false, call: bare(call), at: clock().getTime() };
        this.send(inst, encode.reply(inst.id, d, 0)).catch(() => {});
        this.note(inst, `${call} answered your CQ: replying.`);
      };
      if (!cqTiming.waitMs) go(); else setTimeout(go, cqTiming.waitMs).unref?.();
    }
  }

  /** Somebody clicked, here or in WSJT-X, or had the page open lately, or a CQ run (which needs that itself) is on (97.109). */
  private attended(inst: Instance, nowMs: number): boolean {
    return !!inst.run || lately(this.repliedAt, nowMs, 2 * LATE_MS) || lately(inst.handAt ?? -Infinity, nowMs, 2 * LATE_MS) || lately(this.pageAt, nowMs, LATE_MS);
  }

  /** Answer the newest decode, once the power is up, unless a Halt, a click or a hold comes first. */
  private replySoon(inst: Instance, who: string, note: string): void {
    const halts = this.halts, mine = inst.decodes.at(-1)!, calls = this.calls;
    const go = () => {
      if (this.halts !== halts || this.calls !== calls || this.heldReason()) return; // a click since then goes first
      // gone back to a moment ago: this may have waited for the power since
      const b = inst.passed, since = clock().getTime() - (b?.back ?? -Infinity);
      if (b && since >= 0 && since < 2000 && bare(b.wait.dx) === bare(who) && !this.mayGoBack(inst, b)) return;
      this.answer(inst, mine).catch(() => {});
      this.note(inst, note);
    };
    // a Reply keys at once, so the power has to be up before it; a slow radio does not hold it up for long
    const up = this.boost?.raise(inst, true);
    if (up) void Promise.race([up, new Promise((r) => setTimeout(r, 700))]).then(go); else go();
  }

  /**
   * They send their R-report again after our RR73, so they did not copy it: it goes out once more by itself, and only
   * once (the operator, 2027-01-01). Only while that RR73 is the last thing we sent, Tx is off, and nothing was stopped,
   * answered, queued or retuned since; in a CQ run before the next CQ is asked for.
   */
  private rr73Again(inst: Instance, message: string, call: string, now: number, utc: string): boolean {
    const st = inst.status!, sent = inst.sent ?? [], theirs = message.trim().toUpperCase().split(/\s+/).at(-1)!;
    const rogers = (m: string) => ended(m, call) && !/\s73$/.test(m.trim());
    const last = sent.at(-1);
    if (!last || !rogers(last.message) || !/^R[+-]\d{2}$/.test(theirs)) return false;
    const mine = sent.filter((s) => bare(s.message.trim().split(/\s+/)[0]) === call);
    if (mine.length - 1 - mine.findLastIndex((s) => !rogers(s.message)) !== 1) return false;
    const at = Date.parse(last.at), P = periodMs(st), since = (t: number | undefined) => t !== undefined && t >= at;
    // their next two turns, not a late decode of the one our RR73 answered
    if (!(now - at > P && now - at <= 4 * P + 3_000)) return false;
    if (st.transmitting || st.txEnabled || bare(st.dxCall) !== call) return false;
    if (this.stopAt() >= at || since(inst.stoppedAt) || since(inst.noColdAt) || since(inst.answered?.at) || inst.queued) return false;
    if (!inst.sentOn || Math.abs(st.dialHz - inst.sentOn.dialHz) > 100 || st.mode !== inst.sentOn.mode) return false;
    // his click goes first, also while it still waits for its slot or for the signal to move
    if (this.repliedAt >= at || since(inst.releasedAt)) return false;
    if (inst.run && (inst.run.asked !== 'answer' || inst.run.dropped?.includes(call))) return false;
    if (inst.answeredUtc === utc || this.heldReason() || !this.attended(inst, now)) return false;
    const auto = inst.autoReplies?.dx === call ? inst.autoReplies.n : 0;
    if (auto >= MAX_AUTO_REPLIES) return false;
    inst.autoReplies = { dx: call, n: auto + 1 };
    inst.answeredUtc = utc;
    if (inst.wait?.dx === call) inst.wait.replied = true;
    this.answering(inst); // the run's next CQ waits for it
    this.replySoon(inst, call, `${call} sent ${theirs} again: sending RR73 once more.`);
    return true;
  }

  /**
   * The station we are calling, and that has not answered us, was decoded working someone else ("K1XYZ K9ABC -05": a
   * report, R-report or grid to another call): Enable Tx goes off (auto only) so we stop calling into their QSO, and
   * the page says who they are working. Their RR73, RRR or 73 to another call ends that QSO, so it stops nothing.
   */
  private busyDx(inst: Instance, message: string, me: string, nowMs: number): void {
    const st = inst.status!;
    const dx = bare(st.dxCall);
    if (!dx || !st.txEnabled) return;
    const w = message.trim().toUpperCase().split(/\s+/);
    if (w.length < 3 || w[0] === 'CQ' || bare(w[1]) !== dx || bare(w[0]) === bare(me)) return;
    const last = w.at(-1)!;
    // RR73 looks like a grid (it is one, in the Arctic Ocean) but ends a QSO
    if (last === 'RR73' || !(/^R?[+-]\d{2}$/.test(last) || /^[A-R]{2}\d{2}$/.test(last))) return;
    // only while we are calling them, not mid-QSO with them: our message is addressed to them, or they were just
    // answered and our first call has not started yet (WSJT-X's Tx message is the last one sent until then: a station
    // got called in the middle of its QSO, 2026-12-14, while it still held our 73 to the one before), and they have not sent us
    // anything on this band in the last 3 minutes
    const firstCall = inst.answered?.call === dx && inst.answered.at > (inst.lastTx?.start ?? -Infinity);
    if (bare(st.txMessage.trim().split(/\s+/)[0]) !== dx && !firstCall) return;
    const band = bandOf(st.dialHz);
    const theirs = inst.addressed.get(`${dx}|${band}`);
    if (theirs && nowMs - theirs.at < 180_000) return;
    const other = bare(w[0]);
    const key = `${dx}|${other}`;
    inst.haltSent = clock().getTime();
    this.send(inst, encode.haltTx(inst.id, true)).catch(() => {});
    // he asked for them: call them again once they are free (2026-12-14), from their newest CQ or call to us
    const d = [...inst.decodes].reverse().find((x) => x.band === band && !x.offAir && x.call && bare(x.call) === dx && (x.cq || x.toMe));
    const queued = !!d && (!inst.queued || inst.queued.call === dx);
    if (queued && !inst.queued) this.queue(inst, d!, dx, band);
    if (inst.busyDx === key) return;
    inst.busyDx = key;
    this.note(inst, queued ? `${dx} is working ${other}: stopped calling. You call them again when they are free.` : `${dx} is working ${other}: stopped calling. Answer ${dx} again when they are free.`, 'warn');
  }

  /**
   * A station called in the last few minutes answers after we gave up on it or went on to call another
   * (2026-12-10): switch to it, unless we are in the middle of a contact, or the operator has pressed Halt since
   * calling it. One that calls us out of the blue (the same day) is answered too when nothing is being sent and the
   * operator has called somebody in the last few minutes, so a site left alone goes quiet. A CQ has its own answer.
   */
  private lateAnswer(inst: Instance, message: string, from: string, band: string, now: number, utc: string): boolean {
    const st = inst.status!, call = bare(from), last = message.trim().toUpperCase().split(/\s+/).at(-1)!;
    // ended with our RR73 or 73: only rr73Again sends any of it again
    const ours = inst.sent?.findLast((s) => bare(s.message.trim().split(/\s+/)[0]) === call), over = !!ours && ended(ours.message, call);
    const at = over ? undefined : inst.tried?.get(`${call}|${band}`), stopped = Math.max(this.stopAt(), inst.stoppedAt ?? -Infinity), tried = at !== undefined && lately(at, now, LATE_MS) && stopped < at && ((inst.noColdAt ?? -Infinity) < at || call === bare(st.dxCall));
    // a cold call from a station worked from where it is now, or from a random without a known grid, is left alone
    // (the operator, 2026-12-17)
    const cold = opensQso(message) && !inst.decodes.at(-1)?.dupe && !inst.decodes.at(-1)?.noGrid && !st.txEnabled && !st.transmitting && ((!!inst.run && (inst.lastTx?.end ?? -Infinity) >= inst.run.askedAt) || (lately(this.repliedAt, now, LATE_MS) && Math.max(stopped, inst.noColdAt ?? -Infinity) < this.repliedAt));
    if (!(tried && (/^R?[+-]\d{2}$/.test(last) || last === 'RR73' || last === 'RRR' || opensWithGrid(message))) && !cold) return false;
    if ((!inst.run && !lately(this.repliedAt, now, 2 * LATE_MS)) || this.heldReason() || inst.answeredUtc === utc) return false;
    if (inst.queued && bare(inst.queued.call) !== call) return false; // the station he queued goes first
    // left for a newer caller: a new call of theirs is not gone back to, the answer to our report is (2027-01-02)
    if (opensQso(message) && inst.run?.dropped?.includes(call)) return false;
    if (inst.logged.some((l) => bare(l.call) === call && l.band.toUpperCase() === band && now - Date.parse(l.at) < CALLED_MS)) return false;
    const opening = (m: string) => { const w = m.trim().split(/\s+/); return !m.trim() || w[0] === 'CQ' || w.length === 2 || opensWithGrid(m); };
    const on = st.txEnabled || st.transmitting, cur = st.txMessage.trim().toUpperCase(), dx = bare(st.dxCall);
    // WSJT-X goes on by itself; a CQ has its own answer, except for the rest of a contact that came just after it began again
    const free = inst.run?.asked === 'cq';
    if (on && (free || cur.startsWith('CQ ') ? !(free && tried && !opensQso(message)) : dx === call)) return false;
    // mid-contact: past our first call to somebody, or they have just answered it
    const before = inst.sent?.at(-1);
    if (!free && on && !opening(cur)) return false;
    if (!free && before && now - Date.parse(before.at) < 3 * periodMs(st) && bare(before.message.split(/\s+/)[0]) !== call && !opening(before.message) && !FINAL.test(before.message.toUpperCase().split(/\s+/).at(-1)!)) return false;
    const theirs = dx && dx !== call ? inst.addressed.get(`${dx}|${band}`) : undefined;
    if (!free && theirs && now - theirs.at < 2 * periodMs(st) && !(before && ended(before.message, dx))) return false;
    const auto = inst.autoReplies?.dx === call ? inst.autoReplies.n : 0;
    if (auto >= MAX_AUTO_REPLIES) return false;
    if (inst.run?.dropped) inst.run.dropped = inst.run.dropped.filter((c) => c !== call);
    inst.autoReplies = { dx: call, n: auto + 1 };
    const w = inst.wait;
    inst.passed = w && !w.replied && w.dx !== call && now <= w.until ? { wait: w, utc, to: call, then: this.untouched(inst) } : undefined;
    inst.wait = undefined; inst.answeredUtc = utc;
    this.answer(inst, inst.decodes.at(-1)!).catch(() => {});
    const was = free || cur.startsWith('CQ ') ? 'CQ' : dx !== call ? dx : '';
    this.note(inst, `${from} ${tried ? 'answered your earlier call' : 'is calling you'} (${last}): ${on && was ? `switched from ${was}` : 'replying'}.`);
    return true;
  }

  private prune(inst: Instance, now: number): void {
    for (const [k, t] of inst.seen) if (now - t > 900_000) inst.seen.delete(k);
    for (const [k, c] of inst.addressed) if (now - c.at > 900_000) inst.addressed.delete(k);
  }

  /**
   * One call, then stop (the owner's rule; the exchange itself stays automatic). WSJT-X repeats a call every period
   * until its watchdog. Fail-safe: the moment our last allowed transmission of a message ends, Enable Tx is turned
   * off (auto only), so WSJT-X cannot key in the next slot. If their answer is decoded (in any pass, even one that
   * runs past the boundary), the server sends a Reply on that decode, which is a double-click: WSJT-X moves to the
   * next message and turns Enable Tx on again. No answer, nothing keys; there is no race with the period boundary.
   * Turning Enable Tx on again by hand is one more try, stopped the same way. Backstop: a repeat that starts anyway
   * with no answer and no new try is halted at once.
   */
  private watchTries(inst: Instance, next: WStatus): void {
    const prev = inst.status;
    const msg = next.txMessage.trim().toUpperCase();
    const words = msg.split(/\s+/);
    // the opening call ("K1ABC W1XYZ EM58", or the two calls alone) has its own number of tries
    // our RR73 or 73 goes out once a go, whatever the number of tries is (2027-01-01)
    const limit = FINAL.test(words.at(-1)!) ? 1 : words.length === 2 || (words.at(-1) !== 'RR73' && /^[A-R]{2}\d{2}$/.test(words.at(-1)!)) ? firstTries(this.log) : triesLimit(this.log);
    const dx = bare(next.dxCall);
    // "K1ABC W1XYZ EM58", or with a non-standard call in brackets: "<PJ4/K1ABC> W1XYZ -12"
    const calling = !!dx && words.length >= 2 && bare(words[0]) === dx;
    const key = calling ? `${dx}|${msg}` : '';
    if (inst.wait && inst.wait.dx !== dx) inst.wait = undefined; // another station picked
    // a click during our own transmission changes the message in the middle of it: that one counts as a call
    if (key !== inst.tries?.key) inst.tries = { key, n: next.transmitting && prev?.transmitting ? 1 : 0, stopped: false };
    const t = inst.tries;
    if (!calling || !limit) return;
    if (t.stopped) {
      if (!next.txEnabled) t.off = true;
      else if (t.off) { t.manual = true; t.off = false; }
    }
    if (next.transmitting && !prev?.transmitting) {
      if (t.stopped) {
        if (!t.manual && !this.calledSince(inst, dx, bandOf(next.dialHz), t.txEnd ?? 0)) {
          inst.haltSent = clock().getTime();
          this.send(inst, encode.haltTx(inst.id, false)).catch(() => {});
          this.note(inst, `WSJT-X started calling ${dx} again with no answer: halted.`, 'warn');
          return;
        }
        t.stopped = false; t.manual = false; t.off = false;
      }
      t.n++;
      return;
    }
    // An R-report is answered with RR73 or RRR, and a Reply to that sets WSJT-X's 73 without turning Enable Tx back on
    // (seen 2026-12-09: the 73 waited for a click). So Enable Tx stays on after it and WSJT-X sends 73 by itself; a
    // second R-report with no answer is stopped as usual.
    const rReport = /^R[+-]\d{2}$/.test(words.at(-1) ?? '');
    if (prev?.transmitting && !next.transmitting && t.n >= limit + (rReport ? 1 : 0) && !t.stopped) {
      const now = clock().getTime();
      t.stopped = true; t.txEnd = now; t.off = false; t.manual = false;
      if (!next.txEnabled) return; // already off: the operator stopped it, the server answers nothing for him
      inst.wait = { dx, since: now, until: now + 2 * periodMs(next) + 3_000, last: msg, replied: false };
      inst.haltSent = now;
      this.send(inst, encode.haltTx(inst.id, true)).catch(() => {});
      this.note(inst, FINAL.test(words.at(-1)!) ? `Sent ${words.at(-1)} to ${dx}: Enable Tx is off.` : `Called ${dx} ${t.n === 1 ? 'once' : `${t.n} times`}: Enable Tx is off until ${dx} answers.`);
    }
  }

  /**
   * US 60 m rules (src/rules60.ts) for WSJT-X, which keys the radio on its own. On 60 m: a signal (dial + Tx offset,
   * the mode's width) outside the segment or a channel turns Enable Tx off before it can key; a power the server
   * cannot read turns it off too (the 9.15 W ERP limit cannot be checked); a radio set over the limit while TX is
   * enabled is turned down to it; and a transmission that starts against the rules, or with the power unknown, is
   * halted at once. The SWR guard also halts on a forward reading over the limit.
   */
  private watch60(inst: Instance, next: WStatus): void {
    if (!is60m(next.dialHz)) return;
    const [lo, hi] = txSpan(next);
    const where = check60(lo, hi, 'PKTUSB', null);
    const pw = inst.power60 && Date.now() - inst.power60.at < 20_000 ? inst.power60 : null;
    if (!pw || Date.now() - pw.at > 5_000) this.probe60(inst);
    if (next.transmitting) {
      // started now, or found on 60 m only now (the dial could not be read before): the power must be known. Later in
      // the same transmission one lost reading is no reason to stop, a frequency outside or a power over the limit is.
      const was = inst.status, first = !was?.transmitting || !is60m(was.dialHz);
      const why = where ?? (pw?.watts != null ? check60(lo, hi, 'PKTUSB', pw.watts) : first ? 'the server cannot read the radio\'s power, so the 60 m power limit cannot be checked.' : null);
      if (why) this.stopOutside(inst, why);
      return;
    }
    this.idle60(inst, next, where, pw);
  }
  /** Halted on every status until it is off (a Halt can get lost); said once a transmission. */
  private stopOutside(inst: Instance, why: string): void {
    this.stop(inst, false).catch(() => {});
    if (inst.outside) return;
    inst.outside = why;
    this.note(inst, `Transmit stopped: ${why}`, 'bad');
  }
  /**
   * The control operator's license class (W1GIV_LICENSE_CLASS, src/privileges.ts): a data signal outside the class's
   * privileges turns Enable Tx off before WSJT-X keys, and a transmission outside them is halted at once, also when it
   * moves there. Unset or not a US license: nothing is checked. Set to something that is no class: nothing may go out.
   */
  private watchPrivileges(inst: Instance, next: WStatus): void {
    const cls = licenseClass(), unread = unreadableClass();
    if (!unread && (!cls || !next.dialHz)) return;
    const [lo, hi] = txSpan(next);
    const why = unread ?? checkPrivileges(cls!, lo, hi);
    if (!why) return;
    if (next.transmitting) return this.stopOutside(inst, why);
    if (!next.txEnabled || Date.now() - (inst.lastPriv ?? 0) < 20_000) return;
    inst.lastPriv = Date.now();
    this.stop(inst, true).catch(() => {});
    this.note(inst, `Enable Tx turned off: ${why} Change the license class in Settings if it is wrong.`, 'bad');
  }
  /**
   * A repeater shift (DUP+ or DUP-) left on the radio, from a repeater or a memory channel: FT8 would go out offset by
   * it (the IC-7100's [DUP] key has no mode limit, unlike TONE). While Enable Tx is on the shift is read at most every
   * 15 s; one found turns Enable Tx off (or halts a transmission that just started) and sets the radio to simplex.
   */
  private watchShift(inst: Instance, next: WStatus): void {
    if (!next.txEnabled && !next.transmitting) return;
    const set = (x: string | null | undefined) => x === '+' || x === '-';
    if (next.transmitting && !inst.status?.transmitting && set(inst.shift) && Date.now() - (inst.shiftAt ?? 0) < 30_000) {
      this.stop(inst, false).catch(() => {});
      this.note(inst, `Transmit stopped: the radio has a repeater shift (DUP${inst.shift}) set, which moves the transmit frequency.`, 'bad');
      return;
    }
    if (inst.shiftBusy || Date.now() - (inst.shiftAt ?? 0) < 15_000) return;
    inst.shiftBusy = true;
    this.readShift().catch(() => ({ rid: null, shift: null })).then(({ rid, shift }) => {
      inst.shiftBusy = false;
      inst.shiftAt = Date.now();
      inst.shift = shift;
      if (!rid || !set(shift)) return;
      const on = inst.status?.transmitting;
      this.stop(inst, !on).catch(() => {});
      this.note(inst, `${on ? 'Transmit stopped' : 'Enable Tx turned off'}: the radio had a repeater shift (DUP${shift}) set, which moves the transmit frequency. W1GIV is setting it to simplex: press Enable Tx again.`, 'bad');
      const clear = (n: number): void => {
        this.clearShift(rid).then(() => { inst.shift = 'None'; }, () => {
          if (n > 0) setTimeout(() => clear(n - 1), 3_000);
          else this.note(inst, 'The repeater shift could not be cleared: set DUP off on the radio.', 'bad');
        });
      };
      clear(5);
    });
  }
  /** 60 m while not transmitting: turn Enable Tx off, or the power down, before WSJT-X keys. */
  private idle60(inst: Instance, next: WStatus, where: string | null, pw: Instance['power60'] | null): void {
    if (next.transmitting || !next.txEnabled || Date.now() - (inst.last60 ?? 0) < 20_000) return;
    const [lo, hi] = txSpan(next);
    const off = (why: string) => {
      inst.last60 = Date.now();
      this.stop(inst, true).catch(() => {});
      this.note(inst, `Enable Tx turned off: ${why}`, 'bad');
    };
    if (where) return off(`${where} Move the Tx offset or the dial.`);
    if (!pw) return; // reading now; decided when it comes back
    if (pw.watts === null) return off('the server cannot read the radio\'s power on 60 m, so it cannot keep to the 9.15 W ERP limit. Check the radio link on Tune & SWR.');
    const over = check60(lo, hi, 'PKTUSB', pw.watts);
    if (!over) return;
    const lim = where60(lo, hi)!.maxW;
    if (!pw.rid) return off(over);
    inst.last60 = Date.now();
    inst.power60 = undefined;
    setRig(this.log, pw.rid, { power: lim }).catch(() => {});
    this.note(inst, `Power turned down to ${lim} W: the 60 m limit.`, 'warn');
  }
  private probe60(inst: Instance): void {
    if (inst.power60Busy) return;
    inst.power60Busy = true;
    this.readPower().catch(() => ({ rid: null, watts: null })).then((r) => {
      inst.power60Busy = false;
      inst.power60 = { ...r, at: Date.now() };
      const st = inst.status;
      if (st && is60m(st.dialHz)) { const [lo, hi] = txSpan(st); this.idle60(inst, st, check60(lo, hi, 'PKTUSB', null), inst.power60); }
    });
  }

  /**
   * Every transmission becomes a row in perf_tx (start, end, band, power set, and the medians of the forward watts,
   * SWR and ALC the SWR guard reads once a second): the transmit side of the antenna comparisons.
   */
  private watchTx(inst: Instance, next: WStatus): void {
    const was = inst.status?.transmitting ?? false;
    if (next.transmitting && !was) {
      const rid = activeRigId(this.log);
      const st = rid ? watcher(this.log, rid).state : null;
      inst.txAcc = { start: clock().getTime(), band: bandOf(next.dialHz), freq: next.dialHz + next.txDf, mode: next.mode, msg: next.txMessage.trim(),
        watts: st && st.status === 'online' && st.power !== undefined ? st.power : null, swr: [], fwd: [], alc: [] };
    } else if (!next.transmitting && was && inst.txAcc) {
      const a = inst.txAcc; inst.txAcc = undefined;
      const med = (xs: number[]) => { if (!xs.length) return null; const s = [...xs].sort((x, y) => x - y); return s[s.length >> 1]!; };
      try { recordTx(this.log, { start: a.start, end: Date.now(), band: a.band, freq: a.freq, mode: a.mode, msg: a.msg, watts: a.watts, fwd: med(a.fwd), swr: med(a.swr), swrPeak: a.swr.length ? Math.max(...a.swr) : null, alc: med(a.alc) }); } catch { /* never break the link */ }
      // Keyed but 0 W, twice running: WSJT-X has lost its audio stream to the radio (2026-12-10: the radio keyed with
      // a flat ALC and nothing out on 80 m and 2 m until WSJT-X was restarted). Stop calling, have the PC helper
      // restart WSJT-X, and resume a CQ that was running once it is back.
      const fwd = med(a.fwd);
      if (a.fwd.length >= 3 && fwd !== null && fwd < 1) inst.deadTx = (inst.deadTx ?? 0) + 1;
      else if (fwd !== null && fwd >= 1) inst.deadTx = 0;
      if ((inst.deadTx ?? 0) >= 2 && !(this.restartWsjtxAt && clock().getTime() - this.restartWsjtxAt < 300_000)) {
        inst.deadTx = 0;
        this.restartWsjtxAt = clock().getTime(); this.restartWsjtxSent = false;
        this.resumeCq = a.msg.toUpperCase().startsWith('CQ ') ? a.msg : null; this.resumeRun = !!inst.run;
        this.resumeBand = bandOf(next.dialHz);
        this.stop(inst, true).catch(() => {});
        this.note(inst, `0 W out on two transmissions in a row: WSJT-X's audio to the radio has stopped. Restarting WSJT-X${this.resumeCq ? ', then calling CQ again' : ''}.`, 'bad');
      }
    }
  }

  /**
   * Never answer a station that did not call: an R-report, RR73, RRR or 73 goes only to a station decoded calling us
   * on this band in the last 10 minutes; a plain report (a first call that skips the grid) also to a station decoded
   * on this band at all (its CQ). WSJT-X once sent a 73 to a call left in its DX box from a QSO on another band, then
   * auto-logged it. When the server has watched long enough to know (fresh decodes for two minutes), such a
   * transmission is halted the moment it starts.
   */
  private watchStale(inst: Instance, next: WStatus): void {
    if (!next.transmitting || inst.status?.transmitting) return;
    const words = next.txMessage.trim().toUpperCase().split(/\s+/);
    const dx = bare(next.dxCall);
    if (!dx || bare(words[0]) !== dx || words.length < 3) return;
    const last = words.at(-1)!;
    const report = /^[+-]\d{2}$/.test(last);
    if (!report && !/^(R[+-]\d{2}|RR73|RRR|73)$/.test(last)) return; // a first call ends in a grid (or nothing): fine
    const now = clock().getTime();
    if (!inst.watchSince || now - inst.watchSince < 120_000) return;
    const band = bandOf(next.dialHz);
    if (this.calledSince(inst, dx, band, now - CALLED_MS)) return;
    if (report && (inst.seen.get(`${dx}|${band}`) ?? -1) >= now - CALLED_MS) return;
    this.stop(inst, false).catch(() => {});
    this.note(inst, `WSJT-X started "${next.txMessage.trim()}" but ${dx} has not called you on ${band.toLowerCase()}: stopped. A leftover DX call; pick a station or call CQ again.`, 'warn');
  }

  /**
   * SWR guard. While WSJT-X transmits, keep the active rig's watcher polling (SWR, forward watts, ALC once a second)
   * and look at each reading with PTT on: SWR at or above `warn` leaves a notice; at or above `stop` on two readings
   * in a row (one can be a ramp-up glitch) the server sends Halt Tx at once and says why. On 60 m, forward power over
   * 1.1 times the limit on two readings in a row halts too. The worst reading of each transmission is kept.
   */
  private watchSwr(inst: Instance, next: WStatus): void {
    if (!next.transmitting) { if (inst.swrTimer) { clearInterval(inst.swrTimer); inst.swrTimer = undefined; } return; }
    if (inst.swrTimer) return;
    const rid = activeRigId(this.log);
    if (!rid) return;
    const lim = swrLimits(this.log);
    const meter: NonNullable<Instance['meter']> = { at: clock().toISOString(), swr: null, peakSwr: null, fwd: null, alc: null, band: bandOf(next.dialHz), samples: [] };
    inst.meter = meter;
    let high = 0, hot = 0;
    const tick = async () => {
      const st = await watcher(this.log, rid).touch().catch(() => null);
      if (!st || st.status !== 'online' || !st.ptt || !inst.status?.transmitting) return;
      meter.at = clock().toISOString();
      meter.samples?.push({ t: clock().getTime(), alc: st.alc, fwd: st.fwd });
      if (st.fwd !== undefined) {
        meter.fwd = st.fwd; inst.txAcc?.fwd.push(st.fwd);
        const s = inst.status;
        const max = is60m(s.dialHz) ? where60(...txSpan(s))?.maxW : undefined;
        if (max !== undefined && st.fwd > max * 1.1) hot++; else hot = 0;
        if (max !== undefined && hot >= 2) {
          clearInterval(inst.swrTimer); inst.swrTimer = undefined;
          this.stop(inst, false).catch(() => {});
          this.note(inst, `Transmit stopped: the radio reads ${st.fwd.toFixed(1)} W forward on 60 m, over the ${max} W limit. Check the power setting.`, 'bad');
          return;
        }
      }
      if (st.alc !== undefined) { meter.alc = st.alc; inst.txAcc?.alc.push(st.alc); }
      meter.setW = st.power ?? null;
      if (st.swr === undefined) return;
      inst.txAcc?.swr.push(st.swr);
      meter.swr = st.swr; meter.peakSwr = Math.max(meter.peakSwr ?? 0, st.swr);
      if (st.swr >= lim.stop) high++; else high = 0;
      if (high >= 2) {
        clearInterval(inst.swrTimer); inst.swrTimer = undefined;
        this.stop(inst, false).catch(() => {});
        this.note(inst, `SWR ${st.swr.toFixed(1)} on ${meter.band.toLowerCase()}: transmit stopped. Check the antenna and tuner before you transmit again.`, 'bad');
      } else if (st.swr >= lim.warn && !(inst.notice?.level === 'warn' && Date.now() - Date.parse(inst.notice.at) < 60_000)) {
        this.note(inst, `SWR ${st.swr.toFixed(1)} on ${meter.band.toLowerCase()}: high. The server stops TX at ${lim.stop}.`, 'warn');
      }
    };
    inst.swrTimer = setInterval(() => void tick(), 1000);
    inst.swrTimer.unref?.();
  }

  /** DXCC entities and US states worked, and confirmed on both LoTW and QRZ, for the live station's band activity flags; one minute old at most. */
  private awardsAt = 0;
  private awardsSent = 0;
  private awardSets: { dxcc: { worked: string[]; confirmed: string[] }; states: { worked: string[]; confirmed: string[] } } | null = null;
  awardsNow() {
    if (!this.awardSets || Date.now() - this.awardsAt > 60_000) {
      const id = liveStation(this.cfg.stations)?.id, a = awards(this.log, id), q = awards(this.log, id, 'qrz');
      const qd = new Set(q.dxcc.entities.filter((e) => e.confirmed).map((e) => e.dxcc)), qs = new Set(q.was.states.filter((x) => x.confirmed).map((x) => x.state));
      this.awardSets = {
        dxcc: { worked: a.dxcc.entities.map((e) => e.dxcc), confirmed: a.dxcc.entities.filter((e) => e.confirmed && qd.has(e.dxcc)).map((e) => e.dxcc) },
        states: { worked: a.was.states.map((x) => x.state), confirmed: a.was.states.filter((x) => x.confirmed && qs.has(x.state)).map((x) => x.state) },
      };
      this.awardsAt = Date.now();
    }
    return this.awardSets;
  }

  private kept = { at: -Infinity, n: 0 };
  private taken = { at: -Infinity, n: 0 };
  /**
   * Every sender heard in the last 10 minutes, whatever became of its instance: a Halt goes to all of them, so neither
   * a forged goodbye nor packets from other ports can draw it away from the real WSJT-X.
   */
  private heard: Sender[] = [];
  /** When a sender last had to make way: more pose as WSJT-X than a Halt can go to. */
  private overflowAt = -Infinity;
  private remember(id: string, from: { address: string; port: number }, now: number): void {
    const known = this.heard.find((h) => h.id === id && h.port === from.port && h.address === from.address);
    if (known && now - known.last <= FORGET_MS) { known.held += Math.max(0, now - known.last); known.last = now; return; }
    this.heard = this.heard.filter((h) => h !== known && now - h.last <= FORGET_MS);
    // full: the address with the most entries gives one up, the one heard over the shortest time, the newest of those. So
    // neither one heard for long nor one that starts in the middle of another address's flood is lost
    if (this.heard.length >= MAX_HEARD) {
      const n = new Map<string, number>();
      for (const h of this.heard) n.set(h.address, (n.get(h.address) ?? 0) + 1);
      const less = (b: Sender, a: Sender) => n.get(b.address)! - n.get(a.address)! || a.held - b.held;
      const least = this.heard.reduce((a, b) => (less(b, a) >= 0 ? b : a));
      this.heard.splice(this.heard.indexOf(least), 1);
      this.overflowAt = now;
    }
    this.heard.push({ id, address: from.address, port: from.port, held: 0, last: now });
  }
  /** The senders heard lately that are not where a listed instance is now, the one heard for longest first. */
  private elsewhere(now = clock().getTime()) {
    return this.heard.filter((h) => { const i = this.instances.get(h.id); return now - h.last <= FORGET_MS && !(i && i.port === h.port && i.address === h.address); }).sort((a, b) => b.held - a.held);
  }
  /** Halt Tx to them, but for those `send` has just seen to. Nothing is known of whether it arrives. */
  private haltElsewhere(autoOnly: boolean, seenTo: Instance[]): void {
    for (const h of this.elsewhere()) if (!seenTo.some((i) => i.id === h.id && i.address === h.address)) this.sendAlso(encode.haltTx(h.id, autoOnly), h);
  }
  private sendAlso(buf: Buffer, h: { address: string; port: number }): void {
    try { this.sock?.send(buf, h.port, h.address, () => {}); } catch { /* one address never costs the others theirs */ }
  }
  /** Whether a Halt went to a WSJT-X that is not listed any more. */
  heardLately(): boolean { return this.elsewhere().length > 0; }
  /** Whether more senders than a Halt can go to were heard lately. */
  flooded(): boolean { return clock().getTime() - this.overflowAt <= FORGET_MS; }

  /**
   * Two computers say they are WSJT-X now. Only one of them can have the station app and the radio, and the server
   * cannot tell which (a UDP sender proves nothing): nothing is pressed, tuned or reported by itself until one is left,
   * or until the operator has named each of them in W1GIV_WSJTX_ALLOW.
   */
  crowded(now = clock().getTime()): boolean {
    const from = new Set([...this.instances.values()].filter((i) => now - Date.parse(i.lastSeen) < STALE_MS).map((i) => i.address));
    return from.size > 1 && ![...from].every((a) => named(a));
  }

  private crowdNote(address: string, now: number): void {
    if (!this.crowded(now)) return;
    const text = `Another computer (${address}) now also sends as WSJT-X. While two do, W1GIV does not press Enable Tx, tune by itself, call CQ again or report to PSK Reporter. If both are yours, name both addresses in W1GIV_WSJTX_ALLOW; if not, name only yours.`;
    for (const i of this.instances.values()) this.note(i, text, 'warn');
  }

  /** Forget instances not heard from for 10 minutes. */
  private evict(now: number): void {
    for (const [id, i] of this.instances) if (now - Date.parse(i.lastSeen) > FORGET_MS) this.instances.delete(id);
    for (const [id, p] of this.pins) if (now - p.at > PIN_MS) this.pins.delete(id);
  }

  /** Whether another instance fits, from this address. A silent one makes way; one that is being heard never does. */
  private room(address: string, now: number): boolean {
    const fits = (list: Instance[], max: number) => {
      if (list.length < max) return true;
      const old = list.filter((i) => now - Date.parse(i.lastSeen) > STALE_MS).sort((a, b) => a.lastSeen.localeCompare(b.lastSeen))[0];
      return !!old && this.instances.delete(old.id);
    };
    const all = [...this.instances.values()];
    return fits(all.filter((i) => i.address === address), MAX_PER_ADDRESS) && fits([...this.instances.values()], MAX_INSTANCES);
  }

  /**
   * Put a QSO WSJT-X logged into the main log, with the active rig when WSJT-X did not say. `byHand`: the operator
   * logs it from the messages the server saved, so it is not held for a station the server never heard.
   */
  logAdif(inst: Instance, adif: string, byHand = false): { id: number | null; error?: string }[] {
    const at = clock().toISOString();
    const out: { id: number | null; error?: string }[] = [];
    // a packet holds one contact; each one more is a write of its own on the thread that hears WSJT-X
    for (const rec of parseAdif(adif).records.slice(0, MAX_LOGGED)) {
      if (!byHand) {
        if (!rec.CALL?.trim()) continue;
        if (!oneMore(this.taken, 60_000, MAX_LOGGED_MINUTE, Date.parse(at))) {
          this.note(inst, 'Too many contacts arrived from WSJT-X in one minute: the rest were not taken. Import its log file if they are yours.', 'bad');
          break;
        }
      }
      const call = rec.CALL ?? '?';
      // A 73 sent again (they missed the first) makes WSJT-X log the same contact a second time
      const again = byHand ? undefined : inst.logged.find((l) => l.id && l.call.toUpperCase() === call.toUpperCase() && l.band.toUpperCase() === (rec.BAND ?? '').toUpperCase() && l.mode.toUpperCase() === (rec.MODE ?? '').toUpperCase() && Date.parse(at) - Date.parse(l.at) < CALLED_MS);
      if (again) { this.note(inst, `${call} is already in the log from a few minutes ago, so it was not logged twice.`); out.push({ id: again.id }); continue; }
      const hold = byHand ? null : unheard(inst, rec);
      if (byHand) this.dropAwait(call, rec.BAND ?? '', clock().getTime(), 30 * 60_000);
      const want73 = !byHand && !hold && this.wants73(inst, call, rec.BAND ?? '');
      const wait73 = want73 ? { reason: `${call} has not sent 73 yet.`, kind: 'await73' as const } : null;
      let r: ReturnType<typeof logOrHold>;
      try {
        const rid = activeRigId(this.log);
        if (!rec.MY_RIG) {
          const rig = rid ? getRig(this.log, rid) : null;
          if (rig) rec.MY_RIG = rig.model || rig.name;
        }
        // TX_PWR is what actually went out to this station: the median of the radio's power meter over our own
        // transmissions between TIME_ON and TIME_OFF on this band (each transmission's own median, perf_tx). FT8 output
        // follows the audio drive, so it is usually 75 to 90% of the setting. No meter reading: the power the radio is
        // set to, when that reading is live (online, under two minutes old), as before.
        const measured = txPowerUsed(this.log, rec);
        if (measured !== null) rec.TX_PWR = wattsText(measured);
        else if (!rec.TX_PWR && rid) {
          const st = watcher(this.log, rid).state;
          if (st.status === 'online' && st.power !== undefined && Date.now() - Date.parse(st.at) < 120_000) rec.TX_PWR = wattsText(st.power);
        }
        stampMobile(this.cfg, this.log, rec);
        stampGrid(this.log, rec);
        if (want73 && !newQsoProblems(this.cfg, [rec]).length) {
          const older = this.awaiting(call, rec.BAND ?? '', clock().getTime(), CALLED_MS);
          r = logOrHold(this.cfg, this.log, rec, inst.id, wait73!.reason, 'await73');
          // the new one is in: only now the older copy goes
          for (const o of older) try { this.log.db.prepare('DELETE FROM wsjtx_pending WHERE id = ?').run(o.id); } catch { /* listed twice, not lost */ }
          this.note(inst, `${call} is not logged yet: waiting for their 73.`);
          out.push(r);
          continue; // not among the logged ones: the contact is still open
        }
        r = logOrHold(this.cfg, this.log, rec, inst.id, hold);
      } catch (e) { r = { id: null, error: this.keepQso(inst, { rec, instance: inst.id, hold: hold ?? wait73?.reason ?? null, ...(wait73 ? { kind: wait73.kind } : {}) }, e) }; }
      out.push(r);
      inst.logged.unshift({ at, call, band: rec.BAND ?? '', mode: rec.MODE ?? '', id: r.id, ...(r.error ? { error: r.error, pending: r.pending } : {}) });
      if (r.id) this.logChanged = true;
    }
    inst.logged.splice(20);
    return out;
  }

  /** The owner's rule (2026-12-10, N6YYZ): after our RR73 a contact is logged only once they have sent 73 back. */
  private wants73(inst: Instance, call: string, band: string): boolean {
    const c = bare(call), st = inst.status, to = (m: string) => bare(m.trim().split(/\s+/)[0]) === c;
    const mine = st && to(st.txMessage) ? st.txMessage : inst.sent?.filter((x) => to(x.message)).at(-1)?.message ?? '';
    if (!/\s(RR73|RRR)$/i.test(mine.trim())) return false;
    return !this.signedOff(inst, call, band);
  }
  /** Their latest message to us on this band was a final one (RR73, RRR or 73). */
  private signedOff(inst: Instance, call: string, band: string): boolean {
    const c = bare(call), theirs = [...inst.addressed.values()].find((x) => bare(x.call) === c && x.band === band.toUpperCase());
    return !!theirs && FINAL.test(theirs.message.trim().toUpperCase().split(/\s+/).at(-1)!);
  }
  private awaiting(call: string, band: string, now: number, maxMs: number): { id: number; mode: string }[] {
    pendingTable(this.log);
    return (this.log.db.prepare("SELECT id, adif FROM wsjtx_pending WHERE kind = 'await73' AND call = ? AND at >= ?").all(call, new Date(now - maxMs).toISOString()) as { id: number; adif: string }[])
      .map((r) => ({ id: r.id, q: heldRecord(r.adif) ?? {} })).filter((r) => (r.q.BAND ?? '').toUpperCase() === band.toUpperCase()).map((r) => ({ id: r.id, mode: r.q.MODE ?? '' }));
  }
  private dropAwait(call: string, band: string, now: number, maxMs: number): void {
    for (const r of this.awaiting(call, band, now, maxMs)) this.log.db.prepare('DELETE FROM wsjtx_pending WHERE id = ?').run(r.id);
  }
  /** Their 73 is in: a contact that waited for it is logged. If the log is busy it stays on the page's list. */
  private got73(inst: Instance, call: string, band: string, now: number): void {
    try {
      for (const r of this.awaiting(call, band, now, CALLED_MS)) {
        if (!retryPending(this.cfg, this.log, r.id, true).logged) continue;
        const q = this.log.db.prepare('SELECT id FROM qsos WHERE call = ? ORDER BY id DESC LIMIT 1').get(call) as { id: number } | undefined;
        inst.logged.unshift({ at: new Date(now).toISOString(), call, band: band.toLowerCase(), mode: r.mode, id: q?.id ?? null });
        inst.logged.splice(20);
        this.logChanged = true;
      }
    } catch (e) { console.error('wsjtx:', (e as Error).message); }
  }

  /** The log cannot take a QSO now, and WSJT-X sends it only once: keep it, say so, and try again until it is in. */
  private keepQso(inst: Instance, u: Unlogged, e: unknown): string {
    const file = keepUnlogged(this.log, u), call = u.rec.CALL ?? 'a station';
    this.retryKept();
    const why = isBusy(e) ? `The log is in use by another program. Your QSO with ${call} goes in as soon as it is free.`
      : `Your QSO with ${call} could not be saved: ${(e as Error).message}. ${file ? `It is kept in ${file} and` : 'It is only in memory, so do not restart the server. It'} goes in as soon as the log can be written.`;
    console.error('wsjtx:', why);
    this.note(inst, why, 'bad');
    return why;
  }
  /** Try the QSOs the log could not take, now and after a restart. */
  retryKept(): void {
    retryUnlogged(this.log, (u) => {
      // the file leaves out empty fields, and may put the others in another order
      const same = (q: Record<string, string>) => JSON.stringify(Object.entries(q).filter(([, v]) => v !== '' && v != null).map(([k, v]) => [k, String(v)]).sort((a, b) => (a[0]! < b[0]! ? -1 : 1)));
      const was = (this.log.db.prepare('SELECT adif FROM wsjtx_pending WHERE call = ?').all(u.rec.CALL ?? '') as { adif: string }[]).some((x) => { const q = heldRecord(x.adif); return !!q && same(q) === same(u.rec); });
      const inst = this.instances.get(u.instance);
      // their 73 came while the log could not be written: nothing to wait for any more
      const hold = u.kind === 'await73' && inst && this.signedOff(inst, u.rec.CALL ?? '', u.rec.BAND ?? '') ? null : u.hold;
      const r = was ? { id: null, error: u.hold ?? 'held for review' } : logOrHold(this.cfg, this.log, u.rec, u.instance, hold, u.kind);
      this.logChanged = true;
      // an older copy that waited for the same 73
      if (r.id && u.kind === 'await73') try { this.dropAwait(u.rec.CALL ?? '', u.rec.BAND ?? '', clock().getTime(), CALLED_MS); } catch { /* listed, not lost */ }
      const l = inst?.logged.find((x) => x.id === null && x.call === (u.rec.CALL ?? '?') && x.pending === undefined);
      if (l) { l.id = r.id; l.error = r.error; l.pending = (r as { pending?: number }).pending; }
      if (inst) this.note(inst, r.id ? `Your QSO with ${u.rec.CALL ?? 'a station'} is in the log now.` : `Your QSO with ${u.rec.CALL ?? 'a station'} is waiting for review: ${r.error ?? 'the log did not take it'}`);
    });
  }

  /** The instance to talk to: the one asked for, else the one heard from most recently. */
  pick(id?: string): Instance | undefined {
    if (id) return this.instances.get(id);
    return [...this.instances.values()].sort((a, b) => b.lastSeen.localeCompare(a.lastSeen))[0];
  }

  send(inst: Instance, buf: Buffer): Promise<void> {
    return new Promise((res, rej) => {
      if (!this.sock) return rej(new Error('the WSJT-X link is not listening'));
      this.sock.send(buf, inst.port, inst.address, (e) => (e ? rej(e) : res()));
      const type = buf.readUInt32BE(8);
      // (a free text only put in the box turns nothing on)
      if (type === T.Reply || (type === T.FreeText && buf.at(-1) === 1)) { inst.keyedAt = clock().getTime(); inst.latePress = undefined; }
      // a Halt also goes to the other ports this id was heard on. Not to other addresses: a Halt the server decides on by
      // itself must not stop a second computer of the operator's. The operator's own Halt goes to everybody (haltAll)
      if (type === T.HaltTx) for (const h of this.elsewhere()) if (h.id === inst.id && h.address === inst.address) this.sendAlso(buf, h);
    });
  }

  /** When WSJT-X was last heard from, or last logged a QSO here, for the page when nothing is linked now. */
  private lastHeard(): string | null {
    let q: string | null = null;
    try { q = (this.log.db.prepare("SELECT MAX(created_at) AS t FROM qsos WHERE source = 'wsjtx'").get() as { t: string | null } | undefined)?.t ?? null; } catch { /* no log table */ }
    return [this.lastHeardAt, q].filter((x): x is string => !!x).sort().at(-1) ?? null;
  }

  json(since = 0) {
    const now = clock().getTime();
    const instances = [...this.instances.values()].map((i) => {
      const band = i.status ? bandOf(i.status.dialHz) : null;
      return {
        id: i.id, address: i.address, version: i.version, lastSeen: i.lastSeen, online: now - Date.parse(i.lastSeen) < STALE_MS,
        status: i.status, band, periodS: i.status ? periodS(i.status) : null,
        decodes: i.decodes.filter((d) => d.seq > since),
        /** The oldest decode the server still holds: the page drops anything older (cleared, or trimmed). */
        firstSeq: i.decodes[0]?.seq ?? null,
        // name and place of every call in the last 200 decodes (filled in as lookups finish, so sent whole each time)
        who: Object.fromEntries([...new Set(i.decodes.slice(-200).map((d) => d.call).filter((c): c is string => !!c))].map((c) => {
          const w = this.whoFor(c);
          return [c, w && heardIn(w, i.decodes.slice(-200).findLast((d) => d.call === c && d.grid)?.grid ?? undefined)] as const;
        }).filter(([, w]) => w)), lastSeq: i.decodes.at(-1)?.seq ?? since, logged: i.logged,
        // who called us on this band in the last 10 minutes, newest first
        callers: [...i.addressed.values()].filter((c) => c.band === band && now - c.at < CALLED_MS && !this.ignoredOf(i, c.call, c.band)).sort((a, b) => b.at - a.at).slice(0, 12)
          .map((c) => ({ call: c.call, at: new Date(c.at).toISOString(), utc: c.utc, snr: c.snr, message: c.message })),
        run: i.run ? { since: new Date(i.run.since).toISOString() } : null,
        asked: i.asked ? { cq: i.asked.cq, call: i.asked.call, at: new Date(i.asked.at).toISOString() } : null,
        queued: i.queued ? { call: i.queued.call, at: new Date(i.queued.at).toISOString(), busyWith: i.queued.told ?? null } : null,
        tries: i.tries && i.tries.key ? { call: i.tries.key.split('|')[0], n: i.tries.n, stopped: i.tries.stopped } : null, notice: i.notice ?? null, notices: i.notices, sent: i.sent ?? [], bandSince: i.bandSince ?? null, meter: i.meter ?? null,
        // WSJT-X decodes every period it receives; none for 3 periods while online means its audio input stalled
        // (seen 2026-12-09 after a band change: Monitor on, waterfall frozen, fixed by restarting WSJT-X)
        stalledS: i.status && now - Date.parse(i.lastSeen) < STALE_MS && i.lastDecodeAt && now - i.lastDecodeAt > 3 * periodMs(i.status) ? Math.round((now - i.lastDecodeAt) / 1000) : null,
        // the station app's meter has had no receive audio either: the radio's sound card stopped, not WSJT-X
        noAudioS: audioStoppedS(this.log, now),
      };
    }).sort((a, b) => b.lastSeen.localeCompare(a.lastSeen));
    return {
      boot: this.boot,
      // where WSJT-X should send (the host's LAN address, from the stack's env; the container cannot see it)
      listening: { ...this.listening, advertise: process.env.W1GIV_WSJTX_ADVERTISE || null },
      instances,
      lastHeard: instances.length ? null : this.lastHeard(),
      triesLimit: triesLimit(this.log), firstTries: firstTries(this.log), swr: swrLimits(this.log),
      audio: { ...this.audio, helper: this.helperOn() },
      restartRig: this.restartRig,
      startWsjtx: this.startWsjtx,
      boost: this.boost?.view() ?? null,
      // only on a full fetch (since=0) and once a minute after, to keep the 0.5 s polls small
      ...(since === 0 || Date.now() - this.awardsSent > 60_000 ? (this.awardsSent = Date.now(), { awards: this.awardsNow() }) : {}),
    };
  }

  listen(port: number, host = '0.0.0.0'): Promise<void> {
    return new Promise((res) => {
      const s = createSocket({ type: 'udp4', reuseAddr: true });
      s.on('message', (b, r) => { try { this.handle(b, r); } catch (e) { console.error('wsjtx:', (e as Error).message); } });
      s.on('error', (e) => { this.listening = { port, error: e.message }; console.error('wsjtx:', e.message); res(); });
      s.bind(port, host, () => { this.sock = s; this.listening = { port: s.address().port, error: null }; res(); });
    });
  }

  close(): void { try { this.sock?.close(); } catch { /* closed */ } this.sock = null; }
}

/**
 * A mobile station's position is where the QSO was made: WSJT-X knows only the grid typed in its settings, so when
 * the live profile is mobile, its last reported position fills MY_STATE and MY_CNTY (and MY_GRIDSQUARE when WSJT-X
 * sent none or the same 4-character square).
 */
export function stampMobile(cfg: Config, log: Log, rec: Record<string, string>): void {
  const st = liveStation(cfg.stations);
  if (!st || st.kind !== 'mobile') return;
  const here = positionOf(log, st);
  const same = !rec.MY_GRIDSQUARE || rec.MY_GRIDSQUARE.slice(0, 4).toUpperCase() === here.grid.slice(0, 4).toUpperCase();
  if (!same) return; // WSJT-X says somewhere else: trust it and leave state and county to the log
  if (!rec.MY_GRIDSQUARE || rec.MY_GRIDSQUARE.length < here.grid.length) rec.MY_GRIDSQUARE = here.grid;
  if (!rec.MY_STATE && here.state) rec.MY_STATE = here.state;
  if (!rec.MY_CNTY && here.county) rec.MY_CNTY = here.state ? `${here.state},${here.county}` : here.county;
}

/** A contact WSJT-X logged without the station's grid gets the one it sent on the air in the 3 hours before. */
export function stampGrid(log: Log, rec: Record<string, string>): void {
  if (rec.GRIDSQUARE?.trim() || !rec.CALL || !rec.BAND || !rec.QSO_DATE) return;
  const t = rec.TIME_OFF ?? rec.TIME_ON ?? '', d = rec.QSO_DATE_OFF ?? rec.QSO_DATE;
  const at = Date.parse(`${d.slice(0, 4)}-${d.slice(4, 6)}-${d.slice(6, 8)}T${t.slice(0, 2)}:${t.slice(2, 4)}:${t.slice(4, 6) || '00'}Z`);
  if (!Number.isFinite(at)) return;
  // a quarter of an hour more: it was young enough when the contact began
  const g = gridSent(log, rec.CALL, at, GRID_KNOWN_MS + 900_000);
  if (g) rec.GRIDSQUARE = g;
}

/** Why a QSO is held: no live profile takes it, or the server never heard the station call. */
export type HoldKind = 'profile' | 'unheard' | 'await73';
const pendingReady = new WeakSet<Log>();
/** The `kind` column, added to tables made before it existed (holds from then: by their reason). */
function pendingTable(log: Log): void {
  if (pendingReady.has(log)) return;
  const cols = (log.db.prepare('PRAGMA table_info(wsjtx_pending)').all() as { name: string }[]).map((c) => c.name);
  if (!cols.includes('kind')) {
    log.db.exec("ALTER TABLE wsjtx_pending ADD COLUMN kind TEXT NOT NULL DEFAULT 'profile'");
    log.db.exec("UPDATE wsjtx_pending SET kind = 'unheard' WHERE reason LIKE 'Never decoded%'");
  }
  pendingReady.add(log);
}

/**
 * Log a WSJT-X QSO, or keep it in wsjtx_pending with the reason when no live profile takes it or the server could
 * not confirm the station called, so nothing WSJT-X logged is lost: the Digital page lists those for review.
 */
export function logOrHold(cfg: Config, log: Log, rec: Record<string, string>, instance: string, hold?: string | null, why: HoldKind = 'unheard'): { id: number | null; error?: string; pending?: number } {
  pendingTable(log);
  const { created, ...out } = inTx(log.db, () => logNow(cfg, log, rec, instance, hold, why));
  if (created) kickUploads(cfg, log); // only for what is really in the log: after the commit
  return out;
}
function logNow(cfg: Config, log: Log, rec: Record<string, string>, instance: string, hold: string | null | undefined, why: HoldKind): { id: number | null; error?: string; pending?: number; created?: boolean } {
  const problems = newQsoProblems(cfg, [rec]);
  if (problems.length || hold) {
    const reason = hold || problems[0]!.reason;
    const kind: HoldKind = hold ? why : 'profile';
    const r = log.db.prepare('INSERT INTO wsjtx_pending (at, instance, call, adif, reason, kind) VALUES (?, ?, ?, ?, ?, ?)')
      .run(clock().toISOString(), instance, rec.CALL ?? '', JSON.stringify(rec), reason, kind);
    return { id: null, error: reason, pending: Number(r.lastInsertRowid) };
  }
  const added = log.addQso(rec, 'wsjtx');
  return { id: added?.id ?? null, ...(added?.created ? { created: true } : {}) };
}

/**
 * A QSO WSJT-X logged that the server cannot confirm: the station was never decoded calling us on the band in the
 * 10 minutes up to the QSO (WSJT-X once sent a 73 to a call left over from a QSO on another band, and auto-logged
 * it), or the server was not receiving this instance's decodes over the QSO (a restart, a gap, a packet from
 * nowhere). Held for review (Log anyway / Discard on Digital).
 */
export function unheard(inst: Pick<Instance, 'addressed' | 'watchSince'>, rec: Record<string, string>): string | null {
  const call = bare(rec.CALL);
  if (!call) return null;
  const on = rec.QSO_DATE && rec.TIME_ON ? Date.parse(`${rec.QSO_DATE.slice(0, 4)}-${rec.QSO_DATE.slice(4, 6)}-${rec.QSO_DATE.slice(6, 8)}T${rec.TIME_ON.slice(0, 2)}:${rec.TIME_ON.slice(2, 4)}:${(rec.TIME_ON.slice(4, 6) || '00')}Z`) : NaN;
  if (!Number.isFinite(on)) return `WSJT-X sent no QSO time for ${call}, so the server cannot check that the station called you. Log it anyway or discard.`;
  // a decode of them calling us is proof enough, even when the server started listening mid-QSO (a deploy mid-QSO
  // once held a station whose report and RR73 to us had both been decoded since)
  const band = (rec.BAND ?? '').toUpperCase();
  const heard = [...inst.addressed.values()].some((c) => c.call === call && (!band || c.band === band) && c.at >= on - CALLED_MS);
  if (heard) return null;
  if (!inst.watchSince || inst.watchSince > on - 60_000) return `The server was not receiving WSJT-X's decodes before this QSO began (${hhmm(on)} UTC), so it cannot confirm ${call} called you. Log it anyway or discard.`;
  return `Never decoded ${call} calling you${band ? ` on ${band.toLowerCase()}` : ''}: WSJT-X may have logged a leftover DX call. Log it anyway or discard.`;
}

/** The record of a held QSO; null when what is stored is not one. */
function heldRecord(adif: string): Record<string, string> | null {
  try { const v = JSON.parse(adif) as unknown; return v && typeof v === 'object' && !Array.isArray(v) ? v as Record<string, string> : null; } catch { return null; }
}
export const pendingList = (log: Log) => {
  pendingTable(log);
  return (log.db.prepare('SELECT id, at, instance, call, reason, adif, kind FROM wsjtx_pending ORDER BY id DESC').all() as { id: number; at: string; instance: string; call: string; reason: string; adif: string; kind: HoldKind }[])
    .map((r) => { const q = heldRecord(r.adif) ?? {}; return { id: r.id, at: r.at, instance: r.instance, call: r.call, reason: r.reason, kind: r.kind, band: q.BAND ?? '', mode: q.MODE ?? '', date: q.QSO_DATE ?? '', time: q.TIME_ON ?? '', myGrid: q.MY_GRIDSQUARE ?? '', stationCall: q.STATION_CALLSIGN ?? '' }; });
};

/**
 * Try held QSOs again: without `force`, only the ones no profile took (after a profile was added or fixed); with
 * `force` and an id, that one QSO even if the server never heard the station (the page's Log anyway). A row stays
 * when the log refuses it. Returns how many went into the log.
 */
export function retryPending(cfg: Config, log: Log, id?: number, force = false): { logged: number; still: number } {
  pendingTable(log);
  const rows = (id !== undefined ? log.db.prepare('SELECT id, adif, kind FROM wsjtx_pending WHERE id = ?').all(id) : log.db.prepare("SELECT id, adif, kind FROM wsjtx_pending WHERE kind = 'profile'").all()) as { id: number; adif: string; kind: HoldKind }[];
  let logged = 0;
  for (const r of rows) {
    if (r.kind !== 'profile' && !force) continue;
    const rec = heldRecord(r.adif);
    if (!rec) continue; // damaged: it stays on the list, and the others go on
    if (newQsoProblems(cfg, [rec]).length) continue;
    // logged and taken off the list together, and only if no one else did it in the meantime
    const done = inTx(log.db, () => {
      if (!log.db.prepare('SELECT 1 FROM wsjtx_pending WHERE id = ?').get(r.id) || !log.addQso(rec, 'wsjtx')) return false;
      log.db.prepare('DELETE FROM wsjtx_pending WHERE id = ?').run(r.id);
      return true;
    });
    if (done) logged++;
  }
  if (logged) kickUploads(cfg, log);
  const still = (log.db.prepare('SELECT COUNT(*) AS n FROM wsjtx_pending').get() as { n: number }).n;
  return { logged, still };
}

export const hubs = new WeakMap<Log, Hub>();
// PSK Reporter's receiver record: the call and grid WSJT-X is set to, and the active rig's antenna
setReceiverSource((log) => {
  const h = hubs.get(log);
  if (!h || h.crowded()) return null;
  // nothing goes out in the name of somebody the log has no live station for
  const own = h.liveCall(), base = (c: string) => splitCall(c.toUpperCase()).base;
  const st = [...h.instances.values()].find((i) => i.status?.deCall && i.status.deGrid && (!own || base(own) === base(i.status.deCall)))?.status;
  if (!st) return null;
  let antenna: string | undefined;
  try { antenna = (() => { const id = activeRigId(log); return id === undefined ? undefined : getRig(log, id)?.preset?.antenna; })() || undefined; } catch { antenna = undefined; }
  return { call: st.deCall, grid: st.deGrid, software: `W1GIV ${VERSION} (WSJT-X decodes)`, ...(antenna ? { antenna } : {}) };
});

/** Contacts the operator discarded from the held list (CALL|BAND to when): never logged by the server on its own. */
const DISCARDED = new Map<string, number>();
export function discarded(call: string, band: string, at = clock().getTime()): void {
  DISCARDED.set(`${bare(call).toUpperCase()}|${band.toUpperCase()}`, at);
  for (const [k, t] of DISCARDED) if (at - t > 3600_000) DISCARDED.delete(k);
}
export const wasDiscarded = (call: string, band: string, since: number): boolean => (DISCARDED.get(`${bare(call).toUpperCase()}|${band.toUpperCase()}`) ?? -Infinity) >= since;

/** Called on every Halt before WSJT-X is stopped: features that key the radio themselves stop too. */
/** What a hook returns settles once what it stopped is off the air. */
export const haltHooks: ((log: Log, why: string) => void | Promise<unknown>)[] = [];

export const hubFor = (log: Log, cfg: Config) => { let h = hubs.get(log); if (!h) { h = new Hub(log, cfg); hubs.set(log, h); } return h; };

/** Stop WSJT-X before the active radio's dial moves, and wait until it says Enable Tx is off. */
rigHooks.held = (log) => hubs.get(log)?.heldReason() ?? null;
rigHooks.quiet = async (log, rigId) => {
  const hub = hubs.get(log);
  if (!hub || activeRigId(log) !== rigId) return;
  hub.jobTookRadio();
  const on = () => [...hub.instances.values()].filter((i) => clock().getTime() - Date.parse(i.lastSeen) < 20_000 && i.status && (i.status.txEnabled || i.status.transmitting));
  if (!on().length) return;
  for (const i of on()) { await hub.stop(i).catch(() => {}); hub.noteAnswer(i, 'Transmit stopped: the radio was tuned somewhere else.'); }
  for (let n = 0; n < 30 && on().length; n++) await new Promise((r) => setTimeout(r, 100));
  if (on().length) throw new RigBusy('WSJT-X, which is still set to transmit,');
};

/** How often the server answers one station by itself after one click: enough for a whole contact with repeats. */
const MAX_AUTO_REPLIES = 4;
/** How long after our last transmission to a station its answer is still switched to. */
const LATE_MS = 5 * 60_000;
/** A clock this much behind the last time seen was set back. */
const CLOCK_BACK_MS = 2_000;
/** How long a press of Enable Tx the station app was handed may take to show in WSJT-X. */
const LATE_PRESS_MS = 5_000;
/** At most `ms` ago; one later than now means the clock was set back, and counts as long ago. */
const lately = (at: number, now: number, ms: number): boolean => now - at <= ms && now - at >= -5_000;

class Bad extends Error {}
const obj = async (c: Ctx) => { const b = await c.body(); return (b && typeof b === 'object' ? b : {}) as Record<string, unknown>; };
const wrap = (fn: (c: Ctx) => unknown) => async (c: Ctx) => {
  try { return await fn(c); } catch (e) { if (e instanceof Bad) return new HttpReply(422, { error: e.message }); throw e; }
};
const target = (c: Ctx, b: Record<string, unknown>) => {
  const inst = hubFor(c.log, c.cfg).pick(typeof b.id === 'string' ? b.id : undefined);
  if (!inst) throw new Bad('no WSJT-X has been heard from: set its UDP Server to this server');
  return inst;
};

export const wsjtx: Feature = {
  name: 'wsjtx',
  schema: "CREATE TABLE IF NOT EXISTS wsjtx_pending (id INTEGER PRIMARY KEY, at TEXT NOT NULL, instance TEXT NOT NULL, call TEXT NOT NULL, adif TEXT NOT NULL, reason TEXT NOT NULL, kind TEXT NOT NULL DEFAULT 'profile');",
  routes: [
    { method: 'GET', path: '/api/wsjtx', handle: ({ log, cfg, url }) => {
      const hub = hubFor(log, cfg), since = url.searchParams.get('since');
      return hub.json(Number(since ?? 0) || 0);
    } },
    {
      // a page of the site is visible and was used in the last 10 minutes: somebody is there
      method: 'POST', path: '/api/wsjtx/watching', handle: ({ log, cfg }) => { hubFor(log, cfg).pageAt = clock().getTime(); return { ok: true }; },
    },
    {
      // Answer a decode, as a double-click on it in WSJT-X would
      method: 'POST', path: '/api/wsjtx/reply', handle: wrap(async (c) => {
        const b = await obj(c);
        const inst = target(c, b);
        const d = inst.decodes.find((x) => x.seq === Number(b.seq));
        if (!d) throw new Bad('that decode is gone (WSJT-X cleared its band activity)');
        // the numbers start again when the server restarts: an old page's number may be another station by now
        if (typeof b.message === 'string' && b.message.trim() !== d.message.trim()) throw new Bad('the list has changed since: click the station again');
        if (d.band && inst.status?.dialHz && d.band !== bandOf(inst.status.dialHz)) throw new Bad(`that was heard on ${d.band.toLowerCase()}, and the radio has moved`);
        const held = hubFor(c.log, c.cfg).heldReason();
        if (held) throw new Bad(`transmitting is held: ${held}`);
        if (!d.call) throw new Bad('that message names no station to answer');
        const { next, queued } = await hubFor(c.log, c.cfg).answerClick(inst, d, { queue: b.queue === true });
        return queued ? { ok: true, next, queued } : { ok: true, next };
      }),
    },
    {
      // from the desktop helper: the playback level it has now; the answer is the level to set (null: leave it)
      method: 'POST', path: '/api/wsjtx/audio', handle: wrap(async (c) => {
        const b = await obj(c), v = Number(b.volume);
        if (!(v >= 0 && v <= 1)) throw new Bad('volume: 0 to 1');
        hubFor(c.log, c.cfg).appSlot = b.slot === true;
        return hubFor(c.log, c.cfg).audioPoll(v, undefined, typeof b.hold === 'boolean' ? b.hold : null);
      }),
    },
    {
      // The radio dropped: ask the PC helper to restart rigctld, try to power the radio on, and restart WSJT-X
      method: 'POST', path: '/api/wsjtx/restart-rig', handle: wrap(async (c) => {
        const hub = hubFor(c.log, c.cfg);
        const helper = !!hub.audio.at && clock().getTime() - Date.parse(hub.audio.at) < 40_000;
        if (!helper) throw new Bad('the PC helper is not running, so the radio link cannot be restarted from here');
        // stopping rigctld under a transmission could leave the radio keyed with nothing left to unkey it
        if ([...hub.instances.values()].some((i) => i.status?.transmitting || i.status?.txEnabled)) {
          throw new Bad('WSJT-X is transmitting or has Enable Tx on: press Halt Tx first, then restart the radio link');
        }
        hub.requestRestartRig();
        return { ok: true, ...hub.restartRig };
      }),
    },
    {
      // WSJT-X quit, or runs without sending anything: ask the station app to start it (a hung one is closed first)
      method: 'POST', path: '/api/wsjtx/start', handle: wrap(async (c) => {
        const hub = hubFor(c.log, c.cfg);
        const helper = !!hub.audio.at && clock().getTime() - Date.parse(hub.audio.at) < 40_000;
        if (!helper) throw new Bad('the station app is not running, so WSJT-X cannot be started from here: start it on the computer next to the radio');
        if ([...hub.instances.values()].some((i) => clock().getTime() - Date.parse(i.lastSeen) < STALE_MS)) throw new Bad('WSJT-X is running and sending: nothing to start');
        hub.requestStartWsjtx();
        return { ok: true, ...hub.startWsjtx };
      }),
    },
    {
      method: 'POST', path: '/api/wsjtx/tries', handle: wrap(async (c) => {
        const b = await obj(c);
        const n = Number(b.tries);
        if (!Number.isInteger(n) || n < 0 || n > 20) throw new Bad('tries: 0 (keep calling) to 20');
        c.log.setState(b.first === true ? 'wsjtx.tries.first' : 'wsjtx.tries', String(n));
        return { tries: n };
      }),
    },
    {
      method: 'POST', path: '/api/wsjtx/swr', handle: wrap(async (c) => {
        const b = await obj(c);
        const warn = Number(b.warn), stop = Number(b.stop);
        if (!(warn >= 1.2 && warn <= 5) || !(stop >= 1.5 && stop <= 10) || stop <= warn) throw new Bad('warn 1.2 to 5, stop 1.5 to 10, stop above warn');
        c.log.setState('wsjtx.swr', `${warn},${stop}`);
        return { warn, stop };
      }),
    },
    {
      // name and place for any calls (the logbook's Who column): from the lookup cache, missing ones queued
      method: 'GET', path: '/api/who', handle: ({ cfg, log, url }) => {
        const calls = (url.searchParams.get('calls') ?? '').toUpperCase().split(',').map((c) => c.trim()).filter((c) => /^[A-Z0-9/]{3,15}$/.test(c)).slice(0, 300);
        const hub = hubFor(log, cfg);
        const out: Record<string, Who> = {};
        for (const c of new Set(calls)) {
          const w = hub.whoFor(c);
          if (w) out[c] = heardIn(w, (log.db.prepare("SELECT json_extract(fields, '$.GRIDSQUARE') AS g FROM qsos WHERE call = ? ORDER BY ts DESC LIMIT 1").get(c) as { g?: string | null } | undefined)?.g ?? undefined);
        }
        return out;
      },
    },
    { method: 'GET', path: '/api/wsjtx/pending', handle: ({ log }) => ({ pending: pendingList(log) }) },
    {
      // the held QSOs no profile took (or one of them by id), after a profile was fixed
      method: 'POST', path: '/api/wsjtx/pending/retry', handle: wrap(async (c) => {
        const b = await obj(c);
        return retryPending(c.cfg, c.log, b.id !== undefined ? Number(b.id) : undefined);
      }),
    },
    {
      // Log anyway: one held QSO the server never heard the station call for
      method: 'POST', path: '/api/wsjtx/pending/log', handle: wrap(async (c) => {
        const b = await obj(c);
        const id = Number(b.id);
        if (!Number.isInteger(id) || id < 1) throw new Bad('id: the held QSO to log');
        const r = retryPending(c.cfg, c.log, id, true);
        if (!r.logged) throw new Bad('the log did not take it: check the station profile for its grid and call');
        return r;
      }),
    },
    {
      method: 'DELETE', path: /^\/api\/wsjtx\/pending\/(?<id>\d+)$/, handle: ({ log, params }) => {
        pendingTable(log);
        const r = log.db.prepare('SELECT call, adif FROM wsjtx_pending WHERE id = ?').get(Number(params.id)) as { call: string; adif: string } | undefined;
        if (r) { try { discarded(r.call, (JSON.parse(r.adif) as Record<string, string>).BAND ?? ''); } catch { /* the row is gone either way */ } }
        log.db.prepare('DELETE FROM wsjtx_pending WHERE id = ?').run(Number(params.id));
        return { ok: true };
      },
    },
    {
      // Change WSJT-X's mode from the page (needs "Accept UDP requests", which the setup asks for)
      method: 'POST', path: '/api/wsjtx/configure', handle: wrap(async (c) => {
        const b = await obj(c);
        const inst = target(c, b);
        const cf = configureFrom(b, inst.status);
        await hubFor(c.log, c.cfg).send(inst, encode.configure(inst.id, cf));
        return { ok: true, sent: cf };
      }),
    },
    {
      method: 'POST', path: '/api/wsjtx/clear', handle: wrap(async (c) => {
        const b = await obj(c);
        const inst = target(c, b);
        const w = Number(b.window ?? 0);
        if (![0, 1, 2].includes(w)) throw new Bad('window: 0 band activity, 1 Rx frequency, 2 both');
        await hubFor(c.log, c.cfg).send(inst, encode.clear(inst.id, w as 0 | 1 | 2));
        if (w !== 1) inst.decodes = [];
        return { ok: true };
      }),
    },
    {
      method: 'POST', path: '/api/wsjtx/replay', handle: wrap(async (c) => {
        const inst = target(c, await obj(c));
        await hubFor(c.log, c.cfg).send(inst, encode.replay(inst.id));
        return { ok: true };
      }),
    },
    {
      method: 'POST', path: '/api/wsjtx/location', handle: wrap(async (c) => {
        const b = await obj(c);
        const inst = target(c, b);
        const grid = String(b.grid ?? '').trim();
        if (!/^[A-R]{2}\d{2}([A-X]{2})?$/i.test(grid)) throw new Bad('grid must be 4 or 6 characters, like FN42 or FN42ab');
        await hubFor(c.log, c.cfg).send(inst, encode.location(inst.id, grid.slice(0, 4).toUpperCase() + grid.slice(4).toLowerCase()));
        return { ok: true };
      }),
    },
    {
      method: 'POST', path: '/api/wsjtx/configuration', handle: wrap(async (c) => {
        const b = await obj(c);
        const inst = target(c, b);
        const name = String(b.name ?? '').trim();
        if (!name || name.length > 60) throw new Bad('name the WSJT-X configuration to switch to');
        await hubFor(c.log, c.cfg).send(inst, encode.switchConfig(inst.id, name));
        return { ok: true };
      }),
    },
    {
      method: 'POST', path: '/api/wsjtx/halt', handle: wrap(async (c) => {
        // anything else keying the radio stops first (an SSTV picture), WSJT-X linked or not
        const picture = rigHolders(c.log).includes('the SSTV sender');
        const ends = haltHooks.map((h) => h(c.log, 'Halt pressed'));
        const b = await obj(c).catch(() => ({}) as Record<string, unknown>), hub = hubFor(c.log, c.cfg);
        // every WSJT-X, whichever the page shows, and also when none is there: one that is restarting comes back to a
        // CQ the server had planned, and that is dropped too
        await hub.haltAll(b.autoOnly === true);
        if (!hub.instances.size) {
          // everything is halted by now; only what to say waits for the radio's keyer
          const own = b.autoOnly === true ? null : await hub.haltEnds;
          await Promise.race([Promise.allSettled(ends), new Promise((r) => { setTimeout(r, 7000).unref(); })]);
          if (own?.bad) throw new Bad(own.bad);
          if ((b.autoOnly !== true && hub.mayBeKeyed?.()) || (picture && (hub.mayBeKeyed?.() || rigHolders(c.log).includes('the SSTV sender')))) {
            throw new Bad('The radio did not confirm that it stopped, and it may still be transmitting. Switch it off at the radio. The site keeps trying to stop it.');
          }
          if (own?.ended || picture) return { ok: true };
        }
        if (hub.flooded()) throw new Bad(FLOODED);
        if (!hub.instances.size && hub.heardLately()) throw new Bad('no WSJT-X is linked now. The Halt was sent to where one was last heard, but nothing says that it arrived. If the radio is transmitting, stop it at the radio');
        if (!hub.instances.size) throw new Bad('no WSJT-X is linked now, so the Halt reached none; nothing the server had planned will be sent. If the radio is transmitting, stop it at the radio');
        return { ok: true };
      }),
    },
    {
      // forget the station queued for after this contact
      method: 'POST', path: '/api/wsjtx/unqueue', handle: wrap(async (c) => {
        const inst = target(c, await obj(c));
        inst.queued = undefined;
        return { ok: true };
      }),
    },
    {
      method: 'POST', path: '/api/wsjtx/stop-cq', handle: wrap(async (c) => {
        const inst = target(c, await obj(c));
        return { ok: true, ...await hubFor(c.log, c.cfg).stopCq(inst) };
      }),
    },
    {
      method: 'POST', path: '/api/wsjtx/freetext', handle: wrap(async (c) => {
        const b = await obj(c);
        const inst = target(c, b);
        const text = String(b.text ?? '').toUpperCase().trim();
        // cut short, "CQ N0CALL DM79" goes out with a wrong grid
        if (text.length > 13) throw new Bad(`Free text is 13 characters at most, and that is ${text.length}.`);
        if (!text.trim()) throw new Bad('free text is empty');
        const hub = hubFor(c.log, c.cfg);
        const held = hub.heldReason();
        if (b.send === true && held) throw new Bad(`transmitting is held: ${held}`);
        // the page's CQ waits for that message to end
        const mid = b.send === true && !(text.startsWith('CQ ') && hubFor(c.log, c.cfg).helperOn()) ? sendingTo(inst) : null;
        if (mid) throw new Bad(`Not sent: your message to ${mid} is going out now, and this would replace it. Send it once this transmission ends.`);
        if (b.send === true) hub.clicked(inst);
        if (b.send === true && text.startsWith('CQ ')) {
          inst.run = undefined;
          const r = await hub.pressCq(inst, text, () => true);
          if (!r) throw new Bad('The CQ was not sent: something else was clicked first.');
          return { ok: true, ...r };
        }
        if (b.send === true) inst.asked = { cq: false, call: null, at: clock().getTime() };
        await hub.send(inst, encode.freeText(inst.id, text, b.send === true));
        if (b.send === true) { hub.markSiteCq(inst, null); inst.run = undefined; }
        return { ok: true };
      }),
    },
  ],
  start: (cfg, log) => {
    const hub = hubFor(log, cfg);
    hub.retryKept();
    const stop = () => { stopUnlogged(log); hub.close(); };
    const p = process.env.W1GIV_WSJTX_PORT ?? '2237';
    // the Rust server runs the radios, and with them the link to WSJT-X
    if (p === 'off' || p === '0' || rustOwns('radio')) return stop;
    const port = Number(p);
    if (!Number.isInteger(port) || port < 1 || port > 65535) { console.error(`wsjtx: W1GIV_WSJTX_PORT ${p} is not a port; the link is off`); return stop; }
    void hub.listen(port);
    const orphan = setInterval(() => { void hub.unkeyOrphan().catch(() => {}); }, 5000);
    orphan.unref?.();
    const cq = setInterval(() => { for (const i of hub.instances.values()) { hub.cqTick(i); hub.queueTick(i); } }, 500);
    cq.unref?.();
    const widen = keepWide(log, hub), wide = setInterval(() => { void widen(); }, 10_000);
    wide.unref?.();
    return () => { clearInterval(orphan); clearInterval(cq); clearInterval(wide); stop(); };
  },
};

/** Who a call is, for lists: first name and place ("Pat", "Dayton, OH"); either may be empty. */
export interface Who { name: string; place: string; /** US state (two letters), for WAS */ state?: string; /** The square of their callbook address, for the distance of one that never sent its own */ grid?: string }

/** The name and place of a lookup, or null when it has neither. */
export function whoOf(l: LookupResult): Who | null {
  const first = l.name ? titleWord(l.name.split(/\s+/)[0]!) : '';
  // a US address on a call from elsewhere (a mail forwarder) is where their mail goes, not where they are
  const mailDrop = l.country === 'United States' && typeof l.dxcc === 'number' && ![291, 6, 110, 202, 285, 103, 105, 166, 9].includes(l.dxcc);
  const city = mailDrop ? '' : l.city, state = mailDrop ? '' : l.state;
  const where = city && state ? `${titleWord(city)}, ${state}` : city ? `${titleWord(city)}${l.entity ? `, ${l.entity}` : ''}` : state ? `${state}${l.entity && l.entity !== 'United States' ? `, ${l.entity}` : ''}` : l.entity ?? '';
  const us = l.dxcc === 291 || l.dxcc === 6 || l.dxcc === 110;
  if (!first && !where) return null;
  // not sent to the page: only heardIn reads it
  const at = !mailDrop && typeof l.lat === 'number' && typeof l.lon === 'number' ? { lat: l.lat, lon: l.lon } : null;
  const grid = at ? square(at.lat, at.lon) : null;
  const who: Who = { name: first, place: where, ...(us && state && /^[A-Z]{2}$/.test(state) ? { state } : {}), ...(grid ? { grid } : {}) };
  return Object.defineProperty(who, 'seen', { value: { at, away: l.entity ?? '' } });
}

/** The 4 character square of a place. */
function square(lat: number, lon: number): string | null {
  if (!(lat >= -90 && lat < 90 && lon >= -180 && lon < 180)) return null;
  const x = Math.floor((lon + 180) / 2), y = Math.floor(lat + 90);
  return String.fromCharCode(65 + Math.floor(x / 10), 65 + Math.floor(y / 10)) + (x % 10) + (y % 10);
}

/** "NC", "GA or AL", "ON, Canada": the states or provinces a square lies in, null for a square of neither. */
function statesOf(grid: string, entity: string): string | null {
  const land = ['United States', 'Alaska', 'Hawaii'].includes(entity) ? 'US-' : entity === 'Canada' ? 'CA-' : null;
  const at = gridToLatLon(grid.trim().slice(0, 4));
  const line = land && at && SQUARES.split('\n').find((l) => l.startsWith(`${Math.floor(at.lat)},${Math.floor(at.lon / 2) * 2} `));
  const all = line ? line.split(' ').slice(1).filter((s) => s.startsWith(land)).map((s) => s.slice(3)) : [];
  return all.length ? `${all.join(' or ')}${land === 'CA-' ? ', Canada' : ''}` : null;
}

/**
 * The address's city and state are dropped when the square they sent is nowhere near it (a square is 100 by 200 km): the
 * state or states of the square then ("United States" says nothing, 2027-01-01).
 */
export function heardIn(w: Who, grid: string | undefined): Who {
  const heard = grid ? gridToLatLon(grid) : null, seen = (w as Who & { seen?: { at: { lat: number; lon: number } | null; away: string } }).seen;
  return heard && seen?.at && pathTo(heard, seen.at).km > 300 ? { name: w.name, place: statesOf(grid!, seen.away) ?? seen.away } : w;
}

/** "DAYTON" or "dayton" -> "Dayton"; mixed case is left alone. */
function titleWord(s: string): string {
  if (s !== s.toUpperCase() && s !== s.toLowerCase()) return s;
  return s.toLowerCase().replace(/(^|[\s-])([a-z])/g, (_, a: string, b: string) => a + b.toUpperCase());
}

/**
 * The power that went out to the station of an ADIF record: the median forward power of our transmissions from
 * TIME_ON (less a period) to TIME_OFF (plus one) on its band, from perf_tx. Null when none was metered.
 */
export function txPowerUsed(log: Log, rec: Record<string, string | undefined>): number | null {
  const d = rec.QSO_DATE, on = rec.TIME_ON, band = (rec.BAND ?? '').toUpperCase();
  if (!d || !on || !band) return null;
  const t = (date: string, hhmmss: string) => Date.parse(`${date.slice(0, 4)}-${date.slice(4, 6)}-${date.slice(6, 8)}T${hhmmss.slice(0, 2)}:${hhmmss.slice(2, 4)}:${(hhmmss.slice(4, 6) || '00')}Z`);
  // WSJT-X's TIME_ON can fall after our first report to them (logged 01:31, report sent 01:30), so transmissions
  // addressed to the call count from 3 minutes before; the fallback (anything sent) keeps to 30 s
  const from = t(d, on) - 180_000;
  const to = t(rec.QSO_DATE_OFF ?? d, rec.TIME_OFF ?? on) + 30_000;
  if (!Number.isFinite(from) || !Number.isFinite(to)) return null;
  let rows: { fwd: number; msg: string; start: number }[] = [];
  try { rows = log.db.prepare('SELECT fwd, msg, start FROM perf_tx WHERE start >= ? AND start <= ? AND upper(band) = ? AND fwd IS NOT NULL AND fwd > 0').all(from, to, band) as typeof rows; } catch { return null; }
  // the transmissions sent to this station ("K9ZZA N0CALL -15"), not a CQ or another call in the window
  const call = (rec.CALL ?? '').toUpperCase();
  const toThem = rows.filter((r) => { const w = r.msg.toUpperCase().replace(/[<>]/g, '').split(/\s+/)[0]; return !!call && w === call; });
  return median((toThem.length ? toThem : rows.filter((r) => r.start >= from + 150_000)).map((r) => r.fwd));
}
