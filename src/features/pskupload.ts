// Reports what WSJT-X decodes to PSK Reporter, from the server, so WSJT-X's own spotting can stay off and the switch
// lives on the website. Protocol: https://pskreporter.info/pskdev.html (IPFIX over UDP to report.pskreporter.info:4739).
//   - at most one datagram every 5 minutes (sooner only when one fills), on a timer that is not aligned to the clock
//   - the templates go in the first three datagrams and then at least once an hour
//   - a call is reported at most once in 5 minutes; again on the same band only after an hour, or when its locator
//     first becomes known
import { createSocket, type Socket } from 'node:dgram';
import type { Log } from '../db.js';
import { clock } from '../extras.js';
import type { Feature } from './types.js';

export const PSK_HOST = 'report.pskreporter.info';
export const PSK_PORT = 4739;
const EN = 30351; // PSK Reporter's IPFIX enterprise number
const SEND_MS = 5 * 60_000;
const REPEAT_MS = 60 * 60_000;
const MIN_GAP_MS = 5 * 60_000;
const MAX_RECORDS = 80;
const RX_TEMPLATE = 0x9992, TX_TEMPLATE = 0x9993;

export interface Spot { call: string; grid: string | null; hz: number; snr: number; mode: string; at: number; band: string }
export interface Receiver { call: string; grid: string; software: string; antenna?: string }

// ---- encoding -------------------------------------------------------------------------------------------------------

/** At most 254 bytes (the length is one byte), cut between letters. */
const ascii = (s: string) => { let b = Buffer.from(s, 'utf8'); if (b.length > 254) { let n = 254; while ((b[n]! & 0xc0) === 0x80) n--; b = b.subarray(0, n); } return b; };
const str = (s: string) => { const b = ascii(s); return Buffer.concat([Buffer.from([b.length]), b]); };
const u16 = (n: number) => { const b = Buffer.alloc(2); b.writeUInt16BE(n); return b; };
const u32 = (n: number) => { const b = Buffer.alloc(4); b.writeUInt32BE(n >>> 0); return b; };
const pad4 = (b: Buffer) => (b.length % 4 ? Buffer.concat([b, Buffer.alloc(4 - (b.length % 4))]) : b);
/** An enterprise field spec: id with the top bit set, length (0xFFFF = variable), enterprise number. */
const ef = (id: number, len: number) => Buffer.concat([u16(0x8000 | id), u16(len), u32(EN)]);
const set = (id: number, body: Buffer) => { const b = pad4(Buffer.concat([u16(id), u16(0), body])); b.writeUInt16BE(b.length, 2); return b; };

/** Receiver options template (set 3, one scope field): callsign, locator, software, and antenna when given. */
export function rxTemplate(antenna: boolean): Buffer {
  const f = [ef(2, 0xffff), ef(4, 0xffff), ef(8, 0xffff), ...(antenna ? [ef(9, 0xffff)] : [])];
  return set(3, Buffer.concat([u16(RX_TEMPLATE), u16(f.length), u16(1), ...f]));
}
/** Sender template (set 2): callsign, frequency (4 bytes), sNR (1), mode, informationSource (1), locator, flowStartSeconds. */
export function txTemplate(): Buffer {
  const f = [ef(1, 0xffff), ef(5, 4), ef(6, 1), ef(10, 0xffff), ef(11, 1), ef(3, 0xffff), Buffer.concat([u16(150), u16(4)])];
  return set(2, Buffer.concat([u16(TX_TEMPLATE), u16(f.length), ...f]));
}
export function rxRecord(r: Receiver): Buffer {
  return set(RX_TEMPLATE, Buffer.concat([str(r.call), str(r.grid), str(r.software), ...(r.antenna ? [str(r.antenna)] : [])]));
}
export function txRecords(spots: Spot[]): Buffer {
  const snr = (n: number) => { const b = Buffer.alloc(1); b.writeInt8(Math.max(-128, Math.min(127, Math.round(n)))); return b; };
  return set(TX_TEMPLATE, Buffer.concat(spots.map((s) => Buffer.concat([
    str(s.call), u32(Math.round(s.hz)), snr(s.snr), str(s.mode), Buffer.from([1]), str(s.grid ?? ''), u32(Math.floor(s.at / 1000)),
  ]))));
}
/** One datagram. `seq` counts records sent before this one (the spec's sequence number counts reports). */
export function datagram(o: { now: number; seq: number; domain: number; templates: boolean; rx: Receiver; spots: Spot[] }): Buffer {
  const body = Buffer.concat([
    ...(o.templates ? [rxTemplate(!!o.rx.antenna), txTemplate()] : []),
    rxRecord(o.rx), txRecords(o.spots),
  ]);
  const head = Buffer.concat([u16(10), u16(16 + body.length), u32(Math.floor(o.now / 1000)), u32(o.seq), u32(o.domain)]);
  return Buffer.concat([head, body]);
}

// ---- the uploader ---------------------------------------------------------------------------------------------------

type Send = (b: Buffer) => Promise<void>;

export class PskUploader {
  queue: Spot[] = [];
  /** last report time and whether a locator went with it, by CALL|BAND; and last report time by call */
  private reported = new Map<string, { at: number; grid: boolean }>();
  private lastByCall = new Map<string, number>();
  private packets = 0;
  private templatesAt = 0;
  seq = 0;
  sent = 0;
  lastSentAt: string | null = null;
  lastError: string | null = null;
  private readonly domain = Math.floor(Math.random() * 0xffffffff) >>> 0;
  private timer: NodeJS.Timeout | null = null;

  constructor(private send: Send, private receiver: () => Receiver | null, private now = () => clock().getTime()) {}

  /** Queues a decode unless the call was reported too recently. Returns whether it was queued. */
  add(s: Spot): boolean {
    const call = s.call.toUpperCase().trim();
    if (!/^[A-Z0-9/]{3,}$/.test(call) || !/\d/.test(call) || !(s.hz > 0)) return false;
    const t = this.now(), k = `${call}|${s.band}`;
    const last = this.lastByCall.get(call);
    if (last !== undefined && t - last < MIN_GAP_MS) return false;
    const prev = this.reported.get(k);
    if (prev && t - prev.at < REPEAT_MS && (prev.grid || !s.grid)) return false;
    this.reported.set(k, { at: t, grid: !!s.grid });
    this.lastByCall.set(call, t);
    this.queue.push({ ...s, call });
    if (this.queue.length >= MAX_RECORDS) void this.flush();
    if (this.reported.size > 5000) for (const [key, v] of this.reported) if (t - v.at > REPEAT_MS) this.reported.delete(key);
    return true;
  }

  async flush(): Promise<number> {
    const rx = this.receiver();
    if (!this.queue.length || !rx) return 0;
    const spots = this.queue.splice(0, MAX_RECORDS);
    const t = this.now();
    const templates = this.packets < 3 || t - this.templatesAt >= REPEAT_MS;
    try {
      await this.send(datagram({ now: t, seq: this.seq, domain: this.domain, templates, rx, spots }));
      this.packets++; this.seq += spots.length; this.sent += spots.length;
      if (templates) this.templatesAt = t;
      this.lastSentAt = new Date(t).toISOString(); this.lastError = null;
      return spots.length;
    } catch (e) {
      this.lastError = (e as Error).message;
      this.queue.unshift(...spots.slice(0, Math.max(0, MAX_RECORDS - this.queue.length))); // try again next round, without growing
      return 0;
    }
  }

  /** Sends every 5 minutes from now plus a random offset, so stations do not all send on the same second. */
  start(): () => void {
    const tick = () => { void this.flush(); this.timer = setTimeout(tick, SEND_MS + Math.floor(Math.random() * 20_000)); };
    this.timer = setTimeout(tick, SEND_MS + Math.floor(Math.random() * 20_000));
    this.timer.unref?.();
    return () => { if (this.timer) clearTimeout(this.timer); this.timer = null; };
  }

  status() { return { queued: this.queue.length, sent: this.sent, lastSentAt: this.lastSentAt, lastError: this.lastError }; }
}

// ---- wiring ---------------------------------------------------------------------------------------------------------

/**
 * Off until the operator turns it on (setup wizard or the Digital page): it publishes the station's call, grid and
 * antenna on pskreporter.info. A log that already had QSOs before this rule (it uploaded by default then) keeps
 * uploading: settled once at start, in settleDefault.
 */
export const pskUploadOn = (log: Log) => log.getState('psk.upload') === 'on';

export function settleDefault(log: Log): void {
  if (log.getState('psk.upload') !== undefined && log.getState('psk.upload') !== null) return;
  const existing = (log.db.prepare('SELECT EXISTS (SELECT 1 FROM qsos) AS e').get() as { e: number }).e === 1;
  log.setState('psk.upload', existing ? 'on' : 'off');
}

let socket: Socket | null = null;
const udpSend: Send = (b) => new Promise((ok, fail) => {
  socket ??= createSocket('udp4'); // one socket, so every datagram has the same source port (the spec asks for that)
  socket.unref();
  socket.send(b, PSK_PORT, PSK_HOST, (e) => (e ? fail(e) : ok()));
});

const uploaders = new WeakMap<Log, PskUploader>();
let receiverOf: (log: Log) => Receiver | null = () => null;
/** wsjtx.ts tells the uploader who is listening (call and grid from WSJT-X's status). */
export function setReceiverSource(fn: (log: Log) => Receiver | null) { receiverOf = fn; }

export function uploaderFor(log: Log, send: Send = udpSend): PskUploader {
  let u = uploaders.get(log);
  if (!u) { u = new PskUploader(send, () => receiverOf(log)); uploaders.set(log, u); }
  return u;
}

/** Called for every fresh decode with a plain sender call. */
export function reportDecode(log: Log, s: Spot): void {
  if (!pskUploadOn(log)) return;
  uploaderFor(log).add(s);
}

export const pskUpload: Feature = {
  name: 'psk-upload',
  routes: [
    { method: 'GET', path: '/api/psk/upload', handle: ({ log }) => ({ on: pskUploadOn(log), ...uploaderFor(log).status() }) },
    {
      method: 'POST', path: '/api/psk/upload', handle: async (c) => {
        const b = (await c.body()) as { on?: unknown } | null;
        const on = b?.on === true;
        c.log.setState('psk.upload', on ? 'on' : 'off');
        if (!on) uploaderFor(c.log).queue = [];
        return { on, ...uploaderFor(c.log).status() };
      },
    },
  ],
  start: (_cfg, log) => { settleDefault(log); return uploaderFor(log).start(); },
};
