// A small MQTT 3.1.1 subscriber (QoS 0, nothing is published), for PSK Reporter's live feed
// (http://www.mqtt.pskreporter.info/). Reconnects by itself, slower each time.
import { createConnection, type Socket } from 'node:net';

const MAX_PACKET = 64 * 1024;
const KEEPALIVE_S = 60;

const str = (s: string) => { const b = Buffer.from(s, 'utf8'); const n = Buffer.alloc(2); n.writeUInt16BE(b.length); return Buffer.concat([n, b]); };
/** A control packet: first byte, then the length in MQTT's 7 bits a byte, then the body. */
export function packet(first: number, body: Buffer = Buffer.alloc(0)): Buffer {
  const len: number[] = [];
  let n = body.length;
  do { let d = n % 128; n = Math.floor(n / 128); if (n) d |= 0x80; len.push(d); } while (n);
  return Buffer.concat([Buffer.from([first, ...len]), body]);
}
export const connectPacket = (clientId: string) => packet(0x10, Buffer.concat([str('MQTT'), Buffer.from([4, 2, 0, KEEPALIVE_S]), str(clientId)]));
export const subscribePacket = (topics: string[], id = 1) => packet(0x82, Buffer.concat([Buffer.from([id >> 8, id & 255]), ...topics.map((t) => Buffer.concat([str(t), Buffer.from([0])]))]));
export const PINGREQ = packet(0xc0);

/** Splits a byte stream into packets, however it was cut up on the way. Throws on one that cannot be. */
export class Parser {
  private buf: Buffer = Buffer.alloc(0);
  push(chunk: Buffer): { type: number; flags: number; body: Buffer }[] {
    this.buf = this.buf.length ? Buffer.concat([this.buf, chunk]) : chunk;
    const out: { type: number; flags: number; body: Buffer }[] = [];
    for (;;) {
      if (this.buf.length < 2) return out;
      let len = 0, i = 1, shift = 1, whole = false;
      for (; i < this.buf.length && i <= 4; i++) {
        len += (this.buf[i]! & 127) * shift; shift *= 128;
        if (!(this.buf[i]! & 128)) { whole = true; i++; break; }
      }
      if (!whole) { if (this.buf.length > 4) throw new Error('bad packet length'); return out; }
      if (len > MAX_PACKET) throw new Error(`packet of ${len} bytes`);
      if (this.buf.length < i + len) return out;
      out.push({ type: this.buf[0]! >> 4, flags: this.buf[0]! & 15, body: this.buf.subarray(i, i + len) });
      this.buf = this.buf.subarray(i + len);
    }
  }
}
/** Topic and payload of a PUBLISH. */
export function publish(flags: number, body: Buffer): { topic: string; payload: Buffer } | null {
  if (body.length < 2) return null;
  const n = body.readUInt16BE(0), qos = (flags >> 1) & 3, at = 2 + n + (qos ? 2 : 0);
  return body.length < at ? null : { topic: body.toString('utf8', 2, 2 + n), payload: body.subarray(at) };
}

export interface SubState { connected: boolean; since: string | null; lastMessage: string | null; error: string | null; tries: number }
export interface SubOptions {
  host: string; port: number; clientId: () => string; topics: () => string[]; onMessage: (topic: string, payload: Buffer) => void;
  /** First wait before reconnecting (doubles up to maxMs, reset after a connection that lasted); tests shorten it. */
  minMs?: number; maxMs?: number;
}

/** Connect, subscribe and stay connected until `stop`. While topics() is empty it waits. */
export function subscribe(o: SubOptions): { stop: () => void; state: SubState } {
  const state: SubState = { connected: false, since: null, lastMessage: null, error: null, tries: 0 };
  const minMs = o.minMs ?? 10_000, maxMs = o.maxMs ?? 15 * 60_000;
  let sock: Socket | null = null, timer: NodeJS.Timeout | undefined, ping: NodeJS.Timeout | undefined, stopped = false, wait = minMs, heard = 0, upAt = 0, topics = '';
  const later = (ms: number) => { clearTimeout(timer); timer = setTimeout(open, ms); timer.unref?.(); };
  const down = (why: string | null) => {
    if (!sock) return;
    const s = sock; sock = null;
    clearInterval(ping); s.destroy();
    state.connected = false; state.since = null;
    if (why) state.error = why;
    if (upAt && Date.now() - upAt > 10 * wait) wait = minMs; // it held for a good while: this is a new problem
    upAt = 0;
    if (stopped) return;
    later(wait * (0.8 + Math.random() * 0.4));
    wait = Math.min(maxMs, wait * 2);
  };
  function open(): void {
    if (stopped) return;
    const list = o.topics();
    if (!list.length) return later(60_000);
    topics = list.join('\n');
    state.tries++; heard = Date.now();
    const parser = new Parser();
    const s = (sock = createConnection({ host: o.host, port: o.port }));
    s.setNoDelay(true); s.unref();
    s.on('connect', () => s.write(connectPacket(o.clientId())));
    s.on('data', (d) => {
      if (s !== sock) return;
      heard = Date.now();
      try {
        for (const p of parser.push(d)) {
          if (p.type === 2) { // CONNACK
            if (p.body[1] !== 0) return down(`refused (code ${p.body[1]})`);
            s.write(subscribePacket(list));
          } else if (p.type === 9) { // SUBACK
            if (p.body.subarray(2).every((c) => c === 0x80)) return down('subscription refused');
            state.connected = true; state.since = new Date().toISOString(); state.error = null; upAt = Date.now();
          } else if (p.type === 3) {
            const m = publish(p.flags, p.body);
            if (!m) continue;
            state.lastMessage = new Date().toISOString();
            try { o.onMessage(m.topic, m.payload); } catch { /* one bad message never ends the feed */ }
          }
        }
      } catch (e) { down((e as Error).message); }
    });
    s.on('error', (e) => { if (s === sock) down(e.message); });
    s.on('close', () => { if (s === sock) down('connection closed'); });
    ping = setInterval(() => {
      if (Date.now() - heard > 2 * KEEPALIVE_S * 1000) return down('no answer');
      if (o.topics().join('\n') !== topics) { wait = minMs; return down(null); } // another station went live
      if (state.connected) s.write(PINGREQ);
    }, (KEEPALIVE_S / 2) * 1000);
    ping.unref?.();
  }
  later(0);
  return { state, stop: () => { stopped = true; clearTimeout(timer); clearInterval(ping); const s = sock; sock = null; s?.destroy(); state.connected = false; } };
}
