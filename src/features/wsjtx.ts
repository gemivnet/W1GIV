// WSJT-X (and JTDX, which speaks the same protocol) over its UDP reporting link. WSJT-X sends heartbeats, status,
// decodes and logged QSOs to the address in Settings > Reporting > UDP Server; this listens there (W1GIV_WSJTX_PORT,
// default 2237, "off" to disable), keeps the last decodes and status per instance, logs each QSO WSJT-X logs into
// the main log, and sends Reply (answer a CQ, as a double-click would), Halt Tx and Free Text back to the instance.
// Messages are Qt QDataStream, big-endian: magic 0xadbccbda, schema, type, id, then the type's fields
// (NetworkMessage.hpp in the WSJT-X source).
import { createSocket, type Socket } from 'node:dgram';
import type { Config } from '../config.js';
import type { Log } from '../db.js';
import { parseAdif } from '../adif.js';
import { clock } from '../extras.js';
import { bandFromFreq } from '../qso.js';
import { liveStation, newQsoProblems } from '../stations.js';
import { positionOf } from './profiles.js';
import { kickQrz } from '../qrzlog/sync.js';
import { activeRigId, getRig, setRig, watcher } from './rigs/index.js';
import { check60, is60m, where60 } from '../rules60.js';
import { recordRx, recordTx } from './perf.js';
import { entityOf, neededFor } from './spots.js';
import { lookupCall } from './lookup.js';
import { awards } from '../extras.js';
import { Reply as HttpReply, type Ctx, type Feature } from './types.js';

export const MAGIC = 0xadbccbda;

export interface WConfigure { mode?: string; freqTolerance?: number; submode?: string; fastMode?: boolean; trPeriod?: number; rxDf?: number; dxCall?: string; dxGrid?: string; generate?: boolean }
export const T = { Heartbeat: 0, Status: 1, Decode: 2, Clear: 3, Reply: 4, QSOLogged: 5, Close: 6, Replay: 7, HaltTx: 8, FreeText: 9, WSPRDecode: 10, Location: 11, LoggedADIF: 12, Configure: 15 } as const;

/** Submodes WSJT-X knows per mode (Q65 and JT65 tone spacing, JT9 fast submodes). */
export const SUBMODES: Record<string, string[]> = { Q65: ['A', 'B', 'C', 'D', 'E'], JT65: ['A', 'B', 'C'], JT9: ['A', 'B', 'C', 'D', 'E', 'F', 'G', 'H'], JT4: ['A', 'B', 'C', 'D', 'E', 'F', 'G'] };
/** T/R periods (s) a mode can be switched to; the others have a fixed period. */
export const TR_PERIODS: Record<string, number[]> = { Q65: [15, 30, 60, 120, 300], FST4: [15, 30, 60, 120, 300, 900, 1800], FST4W: [120, 300, 900, 1800], MSK144: [5, 10, 15, 30] };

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
export interface DecodeOut extends WDecode { seq: number; utc: string; at: string; band?: string; cq: boolean; call: string | null; grid: string | null; toMe: boolean; needed: string | null; dx?: boolean; dxcc?: number; wspr?: { freqHz: number; drift: number; dbm: number } }
export interface Instance {
  id: string; address: string; port: number; version: string; lastSeen: string; status: WStatus | null;
  decodes: DecodeOut[]; logged: { at: string; call: string; band: string; mode: string; id: number | null; error?: string; pending?: number }[];
  /** Transmissions of the current message to the current call (see watchTries). */
  tries?: { key: string; n: number; stopped: boolean; heardUntil?: number; txEnd?: number };
  /** The last thing the server did on its own (stopped calling, high SWR). */
  notice?: { at: string; text: string; level?: 'warn' | 'bad' };
  /** The transmission in progress, collected for perf_tx. */
  txAcc?: { start: number; band: string; freq: number; mode: string; msg: string; watts: number | null; swr: number[]; fwd: number[]; alc: number[] };
  /** When WSJT-X last started a decode pass (ms), to spot a stalled audio stream. */
  lastDecodeAt?: number;
  /** Meter readings of the current (or last) transmission. */
  meter?: { at: string; swr: number | null; peakSwr: number | null; fwd: number | null; alc: number | null; band: string };
  swrTimer?: NodeJS.Timeout;
  /** The period (HHMMSS) in which the server last answered a caller of our CQ. */
  answeredUtc?: string;
}

/** How many times to call a station that does not answer before stopping auto TX; 0 = never stop (WSJT-X's watchdog only). */
/** SWR that earns a warning, and SWR that stops transmitting (state wsjtx.swr = "warn,stop"). */
export const swrLimits = (log: Log) => {
  const [w, s] = (log.getState('wsjtx.swr') ?? '2,3').split(',').map(Number);
  return { warn: w! >= 1.2 && w! <= 5 ? w! : 2, stop: s! >= 1.5 && s! <= 10 ? s! : 3 };
};
/** Width of each mode's signal above its Tx offset, in Hz (for the 60 m edges). */
const SIGNAL_HZ: Record<string, number> = { FT8: 50, FT4: 90, WSPR: 6, JT65: 180, JT9: 16, Q65: 700, FST4: 100, MSK144: 2_400 };
/** How long the one-call guard waits for a late decode before it stops TX (0 decides at once; tests). */
export const guardTiming = { answerWaitMs: 150 };
/** Length of one T/R period in ms: WSJT-X's own, else the mode's. */
/** Seconds per T/R period by mode, when WSJT-X does not say. */
const PERIOD_S: Record<string, number> = { FT8: 15, FT4: 7.5, JT65: 60, JT9: 60, Q65: 60, FST4: 60, WSPR: 120, MSK144: 15 };
const periodMs = (st: WStatus) => (st.trPeriod && st.trPeriod > 0 ? st.trPeriod : PERIOD_S[st.mode] ?? 15) * 1000;
export const triesLimit = (log: Log) => { const v = Number(log.getState('wsjtx.tries') ?? 1); return Number.isInteger(v) && v >= 0 && v <= 20 ? v : 1; };

const GRID = /^[A-R]{2}\d{2}$/;
/** Caller and grid from a free-form FT8/FT4 message: "CQ DX K1ABC FN42", "W1XYZ K1ABC -12", "K1ABC W1XYZ RR73". */
export function parseMessage(msg: string, me: string): { cq: boolean; call: string | null; grid: string | null; toMe: boolean } {
  const bare = (x: string | undefined) => (x ?? '').replace(/[<>]/g, '');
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

/** "20M" from a dial frequency in Hz. */
export const bandOf = (hz: number) => (bandFromFreq(String(hz / 1e6)) ?? '').toUpperCase();

const MAX_DECODES = 400;
const MAX_INSTANCES = 8;
const MAX_PACKET = 16_384;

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

export class Hub {
  instances = new Map<string, Instance>();
  private seq = 0;
  /** Set when this logged a QSO, so the next decode re-reads what is worked. */
  private logChanged = false;
  sock: Socket | null = null;
  listening: { port: number; error: string | null } = { port: 0, error: null };

  constructor(private log: Log, private cfg: Config) {}

  /**
   * Who each decoded call is (name "Pat", place "Dayton, OH"), for the band activity list. Looked up in the background
   * through the lookup feature (its lookup_cache table keeps every answer, so a call costs QRZ one query a month), one at
   * a time, a second after each real QRZ query (cache hits go straight on); a miss is remembered
   * as empty so it is not asked again this run.
   */
  private who = new Map<string, Who | null>();
  private whoQueue: string[] = [];
  private whoBusy = 0;
  whoFor(call: string): Who | undefined {
    const v = this.who.get(call);
    if (v !== undefined) return v ?? undefined;
    if (process.env.W1GIV_WSJTX_WHO === 'off' || this.whoQueue.includes(call)) return undefined;
    this.whoQueue.push(call);
    this.pumpWho();
    return undefined;
  }
  private pumpWho(): void {
    while (this.whoBusy < 1 && this.whoQueue.length) {
      const call = this.whoQueue.shift()!;
      this.whoBusy++;
      let gap = 0;
      lookupCall(this.log, call).then((l) => {
        // only a query that really went to QRZ (or callook) earns the pause; a cache hit goes straight on
        gap = l.sources.some((x) => (x.source === 'qrz' || x.source === 'callook') && x.status !== 'skipped' && !x.cachedAt) ? 1000 : 0;
        const first = l.name ? titleWord(l.name.split(/\s+/)[0]!) : '';
        const where = l.city && l.state ? `${titleWord(l.city)}, ${l.state}` : l.city ? `${titleWord(l.city)}${l.entity ? `, ${l.entity}` : ''}` : l.state ? `${l.state}${l.entity && l.entity !== 'United States' ? `, ${l.entity}` : ''}` : l.entity ?? '';
        const us = l.dxcc === 291 || l.dxcc === 6 || l.dxcc === 110;
        this.who.set(call, first || where ? { name: first, place: where, ...(us && l.state && /^[A-Z]{2}$/.test(l.state) ? { state: l.state } : {}) } : null);
      }, () => { this.who.set(call, null); gap = 1000; }).finally(() => { const t = setTimeout(() => { this.whoBusy--; this.pumpWho(); }, gap); t.unref?.(); });
    }
    if (this.who.size > 5000) this.who.clear();
  }

  handle(buf: Buffer, from: { address: string; port: number }): void {
    if (buf.length > MAX_PACKET || !allowed(from.address)) return;
    const m = parse(buf);
    if (!m || !m.id || m.id.length > 64) return;
    const now = clock().toISOString();
    this.evict(Date.parse(now));
    let inst = this.instances.get(m.id);
    // An instance stays with the address it was first heard from while it is alive: a packet from elsewhere with
    // the same id cannot redirect Halt Tx or replies
    if (inst && inst.address !== from.address && Date.parse(now) - Date.parse(inst.lastSeen) < 120_000) return;
    if (!inst) {
      if (this.instances.size >= MAX_INSTANCES) {
        const oldest = [...this.instances.values()].sort((a, b) => a.lastSeen.localeCompare(b.lastSeen))[0]!;
        this.instances.delete(oldest.id);
      }
      inst = { id: m.id, address: from.address, port: from.port, version: '', lastSeen: now, status: null, decodes: [], logged: [] };
      this.instances.set(m.id, inst);
      // A new instance (or this server just restarted): ask WSJT-X to send its band activity again, so the page is
      // not empty until the next period
      if (m.type !== 'close') { const i = inst; setTimeout(() => { this.send(i, encode.replay(i.id)).catch(() => {}); }, 500); }
    }
    inst.address = from.address; inst.port = from.port; inst.lastSeen = now;
    switch (m.type) {
      case 'heartbeat': inst.version = m.version; break;
      case 'status': if (m.status.decoding || !inst.lastDecodeAt) inst.lastDecodeAt = Date.now(); this.watch60(inst, m.status); this.watchStale(inst, m.status); this.watchTx(inst, m.status); this.watchTries(inst, m.status); this.watchSwr(inst, m.status); inst.status = m.status; break;
      case 'clear': inst.decodes = []; break;
      case 'close': this.instances.delete(m.id); break;
      case 'decode': {
        const d = m.decode;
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
        if (!d.offAir && !d.lowConfidence && p.call && band) {
          // the period start: today's date with WSJT-X's time of day (yesterday's when that is ahead of the clock)
          const day = Math.floor(Date.now() / 86400_000) * 86400_000;
          const at = day + d.timeMs > Date.now() + 60_000 ? day - 86400_000 + d.timeMs : day + d.timeMs;
          const md = d.mode === '~' ? 'FT8' : d.mode === '+' ? 'FT4' : d.mode === '`' ? 'FST4' : inst.status?.mode ?? d.mode;
          try { recordRx(this.log, { at, band, freq: (inst.status?.dialHz ?? 0) + d.df, mode: md, call: p.call, grid: p.grid ?? null, snr: d.snr, dt: d.dt }); } catch { /* collecting never breaks decoding */ }
        }
        inst.decodes.push({ ...d, seq: ++this.seq, utc, at: now, band, ...p, needed, dx, ...(ent?.dxcc ? { dxcc: ent.dxcc } : {}) });
        // Calling CQ (the site sends it as free text, which WSJT-X does not auto-sequence): answer the first station
        // that calls us in a period, as WSJT-X's "Call 1st" would. The exchange then runs on WSJT-X's auto-sequencing.
        const tx = inst.status?.txMessage.trim() ?? '';
        if (p.toMe && p.call && tx.startsWith('CQ ') && inst.status?.txEnabled && inst.answeredUtc !== utc && !d.lowConfidence) {
          inst.answeredUtc = utc;
          this.send(inst, encode.reply(inst.id, d, 0)).catch(() => {});
          inst.notice = { at: now, text: `${p.call} answered your CQ: replying.` };
        }
        if (inst.decodes.length > MAX_DECODES) inst.decodes.splice(0, inst.decodes.length - MAX_DECODES);
        break;
      }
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
   * One call, then stop (the owner's rule; the exchange itself stays automatic). WSJT-X repeats a call every period
   * until its watchdog. After `tries` transmissions of one message to one call, the server waits for the other
   * station's period to be decoded: when WSJT-X ends its last decode pass of that period (measured: about 14.8 s into
   * a 15 s FT8 period, after passes near 11.9 and 13.6 s) and still holds the same message, nobody answered, so it
   * sends Halt Tx (auto only) before the next slot keys the radio. An answer is decoded by then and has already moved
   * the message on, so this cannot cut one off. Backstop: if the repeat starts anyway, it is halted at once.
   */
  private watchTries(inst: Instance, next: WStatus): void {
    const prev = inst.status;
    const limit = triesLimit(this.log);
    const msg = next.txMessage.trim();
    const calling = !!next.dxCall && msg.startsWith(`${next.dxCall} `);
    const key = calling ? `${next.dxCall}|${msg}` : '';
    if (key !== inst.tries?.key) inst.tries = { key, n: 0, stopped: false };
    if (!calling || !limit) return;
    const t = inst.tries!;
    const stop = (when: string, now: boolean) => {
      t.stopped = true;
      this.send(inst, encode.haltTx(inst.id, !now)).catch(() => {});
      inst.notice = { at: clock().toISOString(), text: `No answer from ${next.dxCall} after ${t.n} call${t.n === 1 ? '' : 's'}: auto TX stopped ${when}.` };
    };
    if (next.transmitting && !prev?.transmitting) {
      if (t.n < limit) { t.n++; return; }
      const dx = next.dxCall.toUpperCase();
      if (inst.decodes.some((d) => d.call === dx && d.toMe && Date.parse(d.at) >= (t.txEnd ?? 0))) return; // they answered
      if (!t.stopped) stop('as the repeat began', true);
      return;
    }
    if (prev?.transmitting && !next.transmitting && t.n >= limit) { t.heardUntil = clock().getTime() + 2 * periodMs(next); t.txEnd = clock().getTime(); }
    // The last decode pass of their period just ended and WSJT-X still means to call again. Judge by the decodes the
    // server holds, not by WSJT-X's message: on 2026-12-09 it reported the pass done before moving its message on
    // after KE2UK answered at -24 in that pass. Wait 150 ms for stragglers, then stop only if nothing from them to us
    // arrived since our transmission ended.
    if (prev?.decoding && !next.decoding && t.n >= limit && !t.stopped && next.txEnabled && t.heardUntil && clock().getTime() < t.heardUntil) {
      const len = periodMs(next);
      if (clock().getTime() % len >= len * 0.94) {
        const dx = next.dxCall.toUpperCase(), since = t.txEnd ?? 0;
        const answered = () => inst.decodes.some((d) => d.call === dx && d.toMe && Date.parse(d.at) >= since);
        if (answered()) return;
        const check = () => { if (inst.tries === t && !t.stopped && inst.status?.txEnabled && !answered()) stop('after their period was decoded', false); };
        if (!guardTiming.answerWaitMs) check(); else setTimeout(check, guardTiming.answerWaitMs).unref?.();
      }
    }
  }

  /**
   * US 60 m rules (src/rules60.ts) for WSJT-X, which keys the radio on its own. On 60 m: a signal (dial + Tx offset,
   * the mode's width) outside the segment or a channel turns Enable Tx off before it can key; a radio set over the
   * limit while TX is enabled is turned down to it; and a transmission that starts against the rules anyway is
   * halted at once. The SWR guard also halts on a forward reading well over the limit.
   */
  private last60 = 0;
  private watch60(inst: Instance, next: WStatus): void {
    if (!is60m(next.dialHz)) return;
    const lo = next.dialHz + next.txDf, hi = lo + (SIGNAL_HZ[next.mode] ?? 200);
    const rid = activeRigId(this.log);
    const st = rid ? watcher(this.log, rid).state : null;
    const watts = st && st.status === 'online' && st.power !== undefined && Date.now() - Date.parse(st.at) < 120_000 ? st.power : null;
    const where = check60(lo, hi, 'PKTUSB', null);
    const over = !where && watts !== null ? check60(lo, hi, 'PKTUSB', watts) : null;
    const startedNow = next.transmitting && !inst.status?.transmitting;
    if (startedNow && (where || over)) {
      this.send(inst, encode.haltTx(inst.id, false)).catch(() => {});
      inst.notice = { at: clock().toISOString(), text: `Transmit stopped: ${where ?? over}`, level: 'bad' };
      return;
    }
    if (next.transmitting || !next.txEnabled || Date.now() - this.last60 < 20_000) return;
    if (where) {
      this.last60 = Date.now();
      this.send(inst, encode.haltTx(inst.id, true)).catch(() => {});
      inst.notice = { at: clock().toISOString(), text: `Enable Tx turned off: ${where} Move the Tx offset or the dial.`, level: 'bad' };
    } else if (over && rid) {
      this.last60 = Date.now();
      const lim = where60(lo, hi)!.maxW;
      setRig(this.log, rid, { power: lim }).catch(() => {});
      inst.notice = { at: clock().toISOString(), text: `Power turned down to ${lim} W: the 60 m limit (9.15 W ERP).`, level: 'warn' };
    }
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
      inst.txAcc = { start: Date.now(), band: bandOf(next.dialHz), freq: next.dialHz + next.txDf, mode: next.mode, msg: next.txMessage.trim(),
        watts: st && st.status === 'online' && st.power !== undefined ? st.power : null, swr: [], fwd: [], alc: [] };
    } else if (!next.transmitting && was && inst.txAcc) {
      const a = inst.txAcc; inst.txAcc = undefined;
      const med = (xs: number[]) => { if (!xs.length) return null; const s = [...xs].sort((x, y) => x - y); return s[s.length >> 1]!; };
      try { recordTx(this.log, { start: a.start, end: Date.now(), band: a.band, freq: a.freq, mode: a.mode, msg: a.msg, watts: a.watts, fwd: med(a.fwd), swr: med(a.swr), swrPeak: a.swr.length ? Math.max(...a.swr) : null, alc: med(a.alc) }); } catch { /* never break the link */ }
    }
  }

  /**
   * Never answer a station that did not call: a report, R-report, RR73, RRR or 73 goes only to a station decoded
   * calling us on this band in the last 10 minutes. On 2026-12-09 WSJT-X, calling CQ, sent "KG6PH W1GIV 73" to a call
   * left in its DX box from a QSO on another band, then auto-logged it. When the server has watched long enough to
   * know (decodes going back two minutes), such a transmission is halted the moment it starts.
   */
  private watchStale(inst: Instance, next: WStatus): void {
    if (!next.transmitting || inst.status?.transmitting) return;
    const words = next.txMessage.trim().toUpperCase().split(/\s+/);
    const dx = next.dxCall.toUpperCase();
    if (!dx || words[0] !== dx || words.length < 3) return;
    const last = words[words.length - 1]!;
    if (!/^(R?[+-]\d{2}|RR73|RRR|73)$/.test(last)) return; // a first call ends in a grid (or nothing): fine
    const now = clock().getTime();
    const first = inst.decodes[0] ? Date.parse(inst.decodes[0].at) : now;
    if (now - first < 120_000) return;
    const band = bandOf(next.dialHz);
    if (inst.decodes.some((d) => d.call === dx && d.toMe && now - Date.parse(d.at) < 600_000 && (!d.band || d.band === band))) return;
    this.send(inst, encode.haltTx(inst.id, false)).catch(() => {});
    inst.notice = { at: clock().toISOString(), text: `WSJT-X started "${next.txMessage.trim()}" but ${dx} has not called you on ${band.toLowerCase()}: stopped. A leftover DX call; pick a station or call CQ again.`, level: 'warn' };
  }

  /**
   * SWR guard. While WSJT-X transmits, keep the active rig's watcher polling (SWR, forward watts, ALC once a second)
   * and look at each reading with PTT on: SWR at or above `warn` leaves a notice; at or above `stop` on two readings
   * in a row (one can be a ramp-up glitch) the server sends Halt Tx at once and says why. The worst reading of each
   * transmission is kept for the page.
   */
  private watchSwr(inst: Instance, next: WStatus): void {
    if (!next.transmitting) { if (inst.swrTimer) { clearInterval(inst.swrTimer); inst.swrTimer = undefined; } return; }
    if (inst.swrTimer) return;
    const rid = activeRigId(this.log);
    if (!rid) return;
    const lim = swrLimits(this.log);
    const meter: NonNullable<Instance['meter']> = { at: clock().toISOString(), swr: null, peakSwr: null, fwd: null, alc: null, band: bandOf(next.dialHz) };
    inst.meter = meter;
    let high = 0;
    const tick = async () => {
      const st = await watcher(this.log, rid).touch().catch(() => null);
      if (!st || st.status !== 'online' || !st.ptt || !inst.status?.transmitting) return;
      meter.at = clock().toISOString();
      if (st.fwd !== undefined) {
        meter.fwd = st.fwd; inst.txAcc?.fwd.push(st.fwd);
        const dial = inst.status?.dialHz ?? 0;
        const lim = is60m(dial) ? where60(dial + (inst.status?.txDf ?? 0), dial + (inst.status?.txDf ?? 0) + 50)?.maxW : undefined;
        if (lim !== undefined && st.fwd > lim * 1.5) {
          clearInterval(inst.swrTimer); inst.swrTimer = undefined;
          this.send(inst, encode.haltTx(inst.id, false)).catch(() => {});
          inst.notice = { at: clock().toISOString(), text: `Transmit stopped: the radio reads ${st.fwd.toFixed(0)} W forward on 60 m, over the ${lim} W limit. Check the power setting.`, level: 'bad' };
          return;
        }
      }
      if (st.alc !== undefined) { meter.alc = st.alc; inst.txAcc?.alc.push(st.alc); }
      if (st.swr === undefined) return;
      inst.txAcc?.swr.push(st.swr);
      meter.swr = st.swr; meter.peakSwr = Math.max(meter.peakSwr ?? 0, st.swr);
      if (st.swr >= lim.stop) high++; else high = 0;
      if (high >= 2) {
        clearInterval(inst.swrTimer); inst.swrTimer = undefined;
        this.send(inst, encode.haltTx(inst.id, false)).catch(() => {});
        inst.notice = { at: clock().toISOString(), text: `SWR ${st.swr.toFixed(1)} on ${meter.band.toLowerCase()}: transmit stopped. Check the antenna and tuner before you transmit again.`, level: 'bad' };
      } else if (st.swr >= lim.warn && !(inst.notice?.level === 'warn' && Date.now() - Date.parse(inst.notice.at) < 60_000)) {
        inst.notice = { at: clock().toISOString(), text: `SWR ${st.swr.toFixed(1)} on ${meter.band.toLowerCase()}: high. The server stops TX at ${lim.stop}.`, level: 'warn' };
      }
    };
    inst.swrTimer = setInterval(() => void tick(), 1000);
    inst.swrTimer.unref?.();
  }

  /** DXCC entities and US states worked and confirmed (LoTW), all stations, for the band activity flags; one minute old at most. */
  private awardsAt = 0;
  private awardsSent = 0;
  private awardSets: { dxcc: { worked: string[]; confirmed: string[] }; states: { worked: string[]; confirmed: string[] } } | null = null;
  awardsNow() {
    if (!this.awardSets || Date.now() - this.awardsAt > 60_000) {
      const a = awards(this.log);
      this.awardSets = {
        dxcc: { worked: a.dxcc.entities.map((e) => e.dxcc), confirmed: a.dxcc.entities.filter((e) => e.confirmed).map((e) => e.dxcc) },
        states: { worked: a.was.states.map((x) => x.state), confirmed: a.was.states.filter((x) => x.confirmed).map((x) => x.state) },
      };
      this.awardsAt = Date.now();
    }
    return this.awardSets;
  }

  /** Forget instances not heard from for 10 minutes. */
  private evict(now: number): void {
    for (const [id, i] of this.instances) if (now - Date.parse(i.lastSeen) > 600_000) this.instances.delete(id);
  }

  /** Put a QSO WSJT-X logged into the main log, with the active rig when WSJT-X did not say. */
  logAdif(inst: Instance, adif: string): void {
    const at = clock().toISOString();
    for (const rec of parseAdif(adif).records) {
      const call = rec.CALL ?? '?';
      const rid = activeRigId(this.log);
      if (!rec.MY_RIG) {
        const rig = rid ? getRig(this.log, rid) : null;
        if (rig) rec.MY_RIG = rig.model || rig.name;
      }
      // WSJT-X's auto-log carries TX_PWR only if its log dialog was told one: take the power the radio is set to,
      // when the reading is live (online, under two minutes old)
      if (!rec.TX_PWR && rid) {
        const st = watcher(this.log, rid).state;
        if (st.status === 'online' && st.power !== undefined && Date.now() - Date.parse(st.at) < 120_000) rec.TX_PWR = String(st.power);
      }
      stampMobile(this.cfg, this.log, rec);
      const r = logOrHold(this.cfg, this.log, rec, inst.id, unheard(inst, rec));
      inst.logged.unshift({ at, call, band: rec.BAND ?? '', mode: rec.MODE ?? '', id: r.id, ...(r.error ? { error: r.error, pending: r.pending } : {}) });
      if (r.id) this.logChanged = true;
    }
    inst.logged.splice(20);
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
    });
  }

  json(since = 0) {
    const now = clock().getTime();
    return {
      // where WSJT-X should send (the host's LAN address, from the stack's env; the container cannot see it)
      listening: { ...this.listening, advertise: process.env.W1GIV_WSJTX_ADVERTISE || null },
      instances: [...this.instances.values()].map((i) => ({
        id: i.id, address: i.address, version: i.version, lastSeen: i.lastSeen, online: now - Date.parse(i.lastSeen) < STALE_MS,
        status: i.status, band: i.status ? bandOf(i.status.dialHz) : null,
        decodes: i.decodes.filter((d) => d.seq > since),
        // name and place of every call in the last 200 decodes (filled in as lookups finish, so sent whole each time)
        who: Object.fromEntries([...new Set(i.decodes.slice(-200).map((d) => d.call).filter((c): c is string => !!c))].map((c) => [c, this.whoFor(c)]).filter(([, w]) => w)), lastSeq: i.decodes.at(-1)?.seq ?? since, logged: i.logged,
        tries: i.tries && i.tries.key ? { call: i.tries.key.split('|')[0], n: i.tries.n, stopped: i.tries.stopped } : null, notice: i.notice ?? null, meter: i.meter ?? null,
        // WSJT-X decodes every period it receives; none for 3 periods while online means its audio input stalled
        // (seen 2026-12-09 after a band change: Monitor on, waterfall frozen, fixed by restarting WSJT-X)
        stalledS: i.status && now - Date.parse(i.lastSeen) < STALE_MS && i.lastDecodeAt && now - i.lastDecodeAt > 3 * periodMs(i.status) ? Math.round((now - i.lastDecodeAt) / 1000) : null,
      })).sort((a, b) => b.lastSeen.localeCompare(a.lastSeen)),
      triesLimit: triesLimit(this.log), swr: swrLimits(this.log),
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

/**
 * Log a WSJT-X QSO, or keep it in wsjtx_pending with the reason when no live profile takes it, so nothing WSJT-X
 * logged is lost: the Digital page lists those and retries them after a profile is fixed.
 */
export function logOrHold(cfg: Config, log: Log, rec: Record<string, string>, instance: string, hold?: string | null): { id: number | null; error?: string; pending?: number } {
  const problems = newQsoProblems(cfg, [rec]);
  if (problems.length || hold) {
    const reason = hold || problems[0]!.reason;
    const r = log.db.prepare('INSERT INTO wsjtx_pending (at, instance, call, adif, reason) VALUES (?, ?, ?, ?, ?)')
      .run(clock().toISOString(), instance, rec.CALL ?? '', JSON.stringify(rec), reason);
    return { id: null, error: reason, pending: Number(r.lastInsertRowid) };
  }
  const added = log.addQso(rec, 'wsjtx');
  if (added?.created) kickQrz(cfg, log);
  return { id: added?.id ?? null };
}

/**
 * A QSO WSJT-X logged with a station it never decoded calling us: on 2026-12-09 WSJT-X sent "KG6PH W1GIV 73" to a
 * call left over from a QSO on another band, and auto-logged it. Held for review (Log anyway / Discard on Digital)
 * when the server saw this instance decoding over the whole QSO window and nothing from that call addressed us on
 * the band. Without that coverage (a restart, a gap) the QSO is logged as before.
 */
export function unheard(inst: Pick<Instance, 'decodes'>, rec: Record<string, string>): string | null {
  const call = (rec.CALL ?? '').toUpperCase();
  const on = rec.QSO_DATE && rec.TIME_ON ? Date.parse(`${rec.QSO_DATE.slice(0, 4)}-${rec.QSO_DATE.slice(4, 6)}-${rec.QSO_DATE.slice(6, 8)}T${rec.TIME_ON.slice(0, 2)}:${rec.TIME_ON.slice(2, 4)}:${(rec.TIME_ON.slice(4, 6) || '00')}Z`) : NaN;
  if (!call || !Number.isFinite(on) || !inst.decodes.length) return null;
  const first = Date.parse(inst.decodes[0]!.at);
  if (!(first < on - 120_000)) return null; // not watching long enough to know
  const band = (rec.BAND ?? '').toUpperCase();
  const heard = inst.decodes.some((d) => d.call === call && d.toMe && Date.parse(d.at) >= on - 600_000 && (!band || !d.band || d.band === band));
  return heard ? null : `Never decoded ${call} calling you${band ? ` on ${band.toLowerCase()}` : ''}: WSJT-X may have logged a leftover DX call. Log it anyway or discard.`;
}

export const pendingList = (log: Log) => (log.db.prepare('SELECT id, at, instance, call, reason, adif FROM wsjtx_pending ORDER BY id DESC').all() as { id: number; at: string; instance: string; call: string; reason: string; adif: string }[])
  .map((r) => { const q = JSON.parse(r.adif) as Record<string, string>; return { id: r.id, at: r.at, instance: r.instance, call: r.call, reason: r.reason, band: q.BAND ?? '', mode: q.MODE ?? '', date: q.QSO_DATE ?? '', time: q.TIME_ON ?? '', myGrid: q.MY_GRIDSQUARE ?? '', stationCall: q.STATION_CALLSIGN ?? '' }; });

/** Try every held QSO again (after a profile was added or fixed); returns how many went into the log. */
export function retryPending(cfg: Config, log: Log, id?: number): { logged: number; still: number } {
  const rows = (id ? log.db.prepare('SELECT id, adif FROM wsjtx_pending WHERE id = ?').all(id) : log.db.prepare('SELECT id, adif FROM wsjtx_pending').all()) as { id: number; adif: string }[];
  let logged = 0;
  for (const r of rows) {
    const rec = JSON.parse(r.adif) as Record<string, string>;
    if (newQsoProblems(cfg, [rec]).length) continue;
    log.addQso(rec, 'wsjtx');
    log.db.prepare('DELETE FROM wsjtx_pending WHERE id = ?').run(r.id);
    logged++;
  }
  const still = (log.db.prepare('SELECT COUNT(*) AS n FROM wsjtx_pending').get() as { n: number }).n;
  return { logged, still };
}

const hubs = new WeakMap<Log, Hub>();
export const hubFor = (log: Log, cfg: Config) => { let h = hubs.get(log); if (!h) { h = new Hub(log, cfg); hubs.set(log, h); } return h; };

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
  schema: 'CREATE TABLE IF NOT EXISTS wsjtx_pending (id INTEGER PRIMARY KEY, at TEXT NOT NULL, instance TEXT NOT NULL, call TEXT NOT NULL, adif TEXT NOT NULL, reason TEXT NOT NULL);',
  routes: [
    { method: 'GET', path: '/api/wsjtx', handle: ({ log, cfg, url }) => hubFor(log, cfg).json(Number(url.searchParams.get('since') ?? 0) || 0) },
    {
      // Answer a decode, as a double-click on it in WSJT-X would
      method: 'POST', path: '/api/wsjtx/reply', handle: wrap(async (c) => {
        const b = await obj(c);
        const inst = target(c, b);
        const d = inst.decodes.find((x) => x.seq === Number(b.seq));
        if (!d) throw new Bad('that decode is gone (WSJT-X cleared its band activity)');
        await hubFor(c.log, c.cfg).send(inst, encode.reply(inst.id, d, 0));
        return { ok: true };
      }),
    },
    {
      method: 'POST', path: '/api/wsjtx/tries', handle: wrap(async (c) => {
        const b = await obj(c);
        const n = Number(b.tries);
        if (!Number.isInteger(n) || n < 0 || n > 20) throw new Bad('tries: 0 (keep calling) to 20');
        c.log.setState('wsjtx.tries', String(n));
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
        for (const c of new Set(calls)) { const w = hub.whoFor(c); if (w) out[c] = w; }
        return out;
      },
    },
    { method: 'GET', path: '/api/wsjtx/pending', handle: ({ log }) => ({ pending: pendingList(log) }) },
    {
      method: 'POST', path: '/api/wsjtx/pending/retry', handle: wrap(async (c) => {
        const b = await obj(c);
        return retryPending(c.cfg, c.log, b.id !== undefined ? Number(b.id) : undefined);
      }),
    },
    {
      method: 'DELETE', path: /^\/api\/wsjtx\/pending\/(?<id>\d+)$/, handle: ({ log, params }) => {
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
        const b = await obj(c);
        const inst = target(c, b);
        await hubFor(c.log, c.cfg).send(inst, encode.haltTx(inst.id, b.autoOnly === true));
        return { ok: true };
      }),
    },
    {
      method: 'POST', path: '/api/wsjtx/freetext', handle: wrap(async (c) => {
        const b = await obj(c);
        const inst = target(c, b);
        const text = String(b.text ?? '').toUpperCase().slice(0, 13);
        if (!text.trim()) throw new Bad('free text is empty');
        await hubFor(c.log, c.cfg).send(inst, encode.freeText(inst.id, text, b.send === true));
        return { ok: true };
      }),
    },
  ],
  start: (cfg, log) => {
    const p = process.env.W1GIV_WSJTX_PORT ?? '2237';
    if (p === 'off' || p === '0') return;
    const port = Number(p);
    if (!Number.isInteger(port) || port < 1 || port > 65535) { console.error(`wsjtx: W1GIV_WSJTX_PORT ${p} is not a port; the link is off`); return; }
    const hub = hubFor(log, cfg);
    void hub.listen(port);
    return () => hub.close();
  },
};

/** Who a call is, for lists: first name and place ("Pat", "Dayton, OH"); either may be empty. */
export interface Who { name: string; place: string; /** US state (two letters), for WAS */ state?: string }

/** "DAYTON" or "dayton" -> "Dayton"; mixed case is left alone. */
function titleWord(s: string): string {
  if (s !== s.toUpperCase() && s !== s.toLowerCase()) return s;
  return s.toLowerCase().replace(/(^|[\s-])([a-z])/g, (_, a: string, b: string) => a + b.toUpperCase());
}
