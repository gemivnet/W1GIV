// One CI-V bus (an Icom CT-17 or any CI-V cable) shared by several old Icom radios, each served to W1GIV as its own
// rigctld on a TCP port of its own. Ported from the Python helper of 2026-12-15 (station/tools/w1giv-civ-bus.py, now
// removed), with its tests (test/civ.test.ts).
//
// Why here: only one program can hold a serial port, and rigctld drives one radio per process. CI-V is a single shared
// wire, so every radio hears every frame and answers only frames sent to its own address. Old Icoms keep their default
// addresses (CIV_MODELS, from Hamlib's icom drivers and the CT-17 manual's table), which all differ, so they can share
// the bus as long as CI-V transceive is off on each one.
//
// The rigctld side speaks what W1GIV's client sends: the extended form ("+f" -> "get_freq:\nFrequency: N\nRPRT 0\n").
// Supported: f F m M V E G (FROM_VFO, TO_VFO), l STRENGTH (radios with a CI-V S-meter), t (always 0). Everything else
// answers RPRT -11 (not available). Nothing here can transmit: these radios have no PTT command over CI-V, and T
// answers -11.
//
// CI-V framing: FE FE <to> <from> <cmd> [data] FD; the controller is E0. The CT-17 sends every byte the computer
// writes back to it (its MAX232's receiver output and driver input share the bus wire: CT-17 manual, schematic), so the
// controller hears its own frame first, which is skipped. FB = ok, FA = refused, FC = a collision (sent again).
import { createServer, type Server } from 'node:net';
import { LineGate, looksWeb } from './guard.js';

export const CONTROLLER = 0xe0;

/** Default CI-V address, frequency bytes (4 = the IC-735's older format) and whether it has a CI-V S-meter (15 02). */
export const CIV_MODELS: Record<string, { address: number; freqBytes: number; smeter: boolean }> = {
  'IC-735': { address: 0x04, freqBytes: 4, smeter: false },
  'IC-275': { address: 0x10, freqBytes: 5, smeter: false },
  'IC-375': { address: 0x12, freqBytes: 5, smeter: false },
  'IC-475': { address: 0x14, freqBytes: 5, smeter: false },
  'IC-575': { address: 0x16, freqBytes: 5, smeter: false },
  'IC-1275': { address: 0x18, freqBytes: 5, smeter: false },
  'IC-R7000': { address: 0x08, freqBytes: 5, smeter: false },
  'IC-R7100': { address: 0x34, freqBytes: 5, smeter: true },
};
export const MODE_TO_CIV: Record<string, number> = { LSB: 0x00, USB: 0x01, AM: 0x02, CW: 0x03, RTTY: 0x04, FM: 0x05, WFM: 0x06, CWR: 0x07, RTTYR: 0x08 };
const CIV_TO_MODE = Object.fromEntries(Object.entries(MODE_TO_CIV).map(([k, v]) => [v, k])) as Record<number, string>;

export class CivError extends Error {
  constructor(message: string, readonly code = -5) { super(message); }
}

const hex2 = (n: number) => n.toString(16).toUpperCase().padStart(2, '0');
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** CI-V frequency: BCD, least significant byte first (14.074 MHz in 5 bytes -> 00 40 07 14 00). */
export function toBcdLe(value: number, nbytes: number): Buffer {
  const digits = String(Math.trunc(value)).padStart(nbytes * 2, '0');
  if (digits.length > nbytes * 2) throw new RangeError(`${value} does not fit in ${nbytes} BCD bytes`);
  const out = Buffer.alloc(nbytes);
  for (let i = 0; i < nbytes; i++) {
    const pair = digits.slice(digits.length - 2 * (i + 1), digits.length - 2 * i);
    out[i] = (Number(pair[0]) << 4) | Number(pair[1]);
  }
  return out;
}

export function fromBcdLe(data: Buffer): number {
  let n = 0;
  for (let i = data.length - 1; i >= 0; i--) {
    const hi = data[i]! >> 4, lo = data[i]! & 0x0f;
    if (hi > 9 || lo > 9) throw new RangeError(`not BCD: ${data.toString('hex')}`);
    n = n * 100 + hi * 10 + lo;
  }
  return n;
}

export const toBcdBe = (value: number, nbytes: number) => Buffer.from(toBcdLe(value, nbytes).reverse());
export const fromBcdBe = (data: Buffer) => fromBcdLe(Buffer.from(data).reverse());

/** Icom's usual meter scale (0 = S0, 120 = S9, 241 = S9+60) as dB over S9. Approximate: the R7100's own calibration
 * is not published (Hamlib: UNKNOWN_IC_STR_CAL). */
export function smeterDb(raw: number): number {
  const r = Math.max(0, Math.min(255, raw));
  return r <= 120 ? Math.round(-54 + r * 54 / 120) : Math.round((r - 120) * 60 / 121);
}

/** Whole frames (FE FE .. FD) in the bytes read, extra preamble bytes dropped; a frame holding FC is a collision. */
export function civFrames(buf: Buffer): (Buffer | 'collision')[] {
  const out: (Buffer | 'collision')[] = [];
  let i = 0;
  for (;;) {
    const start = buf.indexOf(Buffer.from([0xfe, 0xfe]), i);
    if (start < 0) break;
    const end = buf.indexOf(0xfd, start + 2);
    if (end < 0) break;
    let f = buf.subarray(start, end + 1);
    while (f.length > 2 && f[2] === 0xfe) f = f.subarray(1);
    out.push(f.subarray(2, f.length - 1).includes(0xfc) ? 'collision' : Buffer.from(f));
    i = end + 1;
  }
  return out;
}

/** The bytes read hold a frame starting with `until` (FE FE E0 <radio>) through its FD: the answer is in. */
export function civReplyIn(buf: Buffer, until: Buffer): boolean {
  const i = buf.indexOf(until);
  return i >= 0 && buf.indexOf(0xfd, i + until.length) >= 0;
}

/** Write `data` to the port, then read for up to waitMs or until civReplyIn(read, until). The port stays open. */
export type CivXfer = (data: Buffer, waitMs: number, until: Buffer) => Promise<Buffer>;

/** The serial port and one CI-V exchange at a time. */
export class CivBus {
  private chain: Promise<unknown> = Promise.resolve();

  constructor(private xfer: CivXfer, private closePort: () => Promise<void>, readonly timeoutMs = 600, readonly retries = 2,
    private pause = () => 50 + Math.random() * 100) {}

  /** Send `payload` (cmd + data) to `address`; the radio's reply payload (cmd + data, or FB). */
  exchange(address: number, payload: number[] | Buffer): Promise<Buffer> {
    const run = () => this.once(address, Buffer.from(payload));
    const p = this.chain.then(run, run);
    this.chain = p.catch(() => {});
    return p;
  }

  private async once(address: number, payload: Buffer): Promise<Buffer> {
    const frame = Buffer.from([0xfe, 0xfe, address, CONTROLLER, ...payload, 0xfd]);
    const until = Buffer.from([0xfe, 0xfe, CONTROLLER, address]);
    let last = 'no answer';
    for (let attempt = 0; attempt <= this.retries; attempt++) {
      try {
        const got = await this.xfer(frame, this.timeoutMs, until);
        let echo = false, collided = false;
        for (const f of civFrames(got)) {
          if (f === 'collision') { collided = true; break; }
          if (f.equals(frame)) { echo = true; continue; }
          if (f[2] === CONTROLLER && f[3] === address) {
            const body = f.subarray(4, f.length - 1);
            if (body.length === 1 && body[0] === 0xfa) throw new CivError(`radio ${hex2(address)}h refused ${payload.toString('hex')}`, -9);
            return body;
          }
          // anything else: another radio's broadcast (transceive) or chatter
        }
        // on a one-wire bus our own frame always comes back: without it the bytes never reached the bus (the CI-V
        // interface's power, or its cable to the computer), whatever the radios do
        last = collided ? 'collision on the bus' : echo ? 'no answer' : 'no answer and no echo from the CI-V interface (check its power and its cable to the computer)';
      } catch (e) {
        if (e instanceof CivError) throw e;
        last = `serial port: ${(e as Error).message}`;
        await this.closePort().catch(() => {});
      }
      if (attempt < this.retries) await sleep(this.pause());
    }
    throw new CivError(`radio ${hex2(address)}h: ${last}`, -5);
  }
}

export interface CivRadioState { answering: boolean | null; detail?: string; at: number }

export class CivRadio {
  readonly address: number;
  readonly freqBytes: number;
  readonly hasSmeter: boolean;
  state: CivRadioState = { answering: null, at: 0 };

  constructor(private bus: CivBus, readonly model: string, address?: string, private now = () => Date.now()) {
    const m = CIV_MODELS[model];
    if (!m) throw new CivError(`unknown CI-V model ${model}: one of ${Object.keys(CIV_MODELS).join(', ')}`, -1);
    this.address = address ? parseInt(address.replace(/^0x/i, ''), 16) : m.address;
    this.freqBytes = m.freqBytes; this.hasSmeter = m.smeter;
  }

  private async exchange(payload: number[]): Promise<Buffer> {
    try {
      const body = await this.bus.exchange(this.address, payload);
      this.state = { answering: true, at: this.now() };
      return body;
    } catch (e) {
      // a refusal is an answer
      this.state = e instanceof CivError && e.code === -9 ? { answering: true, at: this.now() } : { answering: false, detail: (e as Error).message, at: this.now() };
      throw e;
    }
  }

  private async ask(payload: number[], expect: number): Promise<Buffer> {
    const body = await this.exchange(payload);
    if (body[0] !== expect) throw new CivError(`radio ${hex2(this.address)}h answered ${body.toString('hex')} to ${Buffer.from(payload).toString('hex')}`, -8);
    return body.subarray(1);
  }

  /** Run a command that answers FB. */
  async do(payload: number[]): Promise<void> {
    const body = await this.exchange(payload);
    if (body.length !== 1 || body[0] !== 0xfb) throw new CivError(`radio ${hex2(this.address)}h answered ${body.toString('hex')} to ${Buffer.from(payload).toString('hex')}`, -8);
  }

  async getFreq(): Promise<number> { return fromBcdLe((await this.ask([0x03], 0x03)).subarray(0, this.freqBytes)); }

  async setFreq(hz: number): Promise<void> {
    if (this.model === 'IC-R7000') hz %= 1_000_000_000; // above 1 GHz the R7000 uses a front-panel switch (Hamlib)
    await this.do([0x05, ...toBcdLe(hz, this.freqBytes)]);
  }

  async getMode(): Promise<string> {
    const d = await this.ask([0x04], 0x04);
    return d.length ? CIV_TO_MODE[d[0]!] ?? 'FM' : 'FM';
  }

  async setMode(mode: string): Promise<void> {
    const m = MODE_TO_CIV[mode.toUpperCase()];
    if (m === undefined) throw new CivError(`mode ${mode} not on this radio`, -1);
    await this.do([0x06, m]);
  }

  async vfoMode(): Promise<void> {
    try { await this.do([0x07]); } catch (e) {
      if (!(e instanceof CivError) || e.code !== -9) throw e;
      await this.do([0x07, 0x00]);
    }
  }

  async selectMemory(ch: number): Promise<void> {
    try { await this.do([0x08, ...toBcdBe(ch, 2)]); } catch (e) {
      if (!(e instanceof CivError) || e.code !== -9 || ch > 99) throw e;
      await this.do([0x08, ...toBcdBe(ch, 1)]);
    }
  }

  async strength(): Promise<number> {
    if (!this.hasSmeter) throw new CivError('no S-meter over CI-V', -11);
    const d = await this.ask([0x15, 0x02], 0x15);
    return smeterDb(fromBcdBe(d.subarray(1, 3)));
  }
}

/** One rigctld command line -> the reply text; null closes the connection. */
export async function handleLine(radio: CivRadio, raw: string): Promise<string | null> {
  let line = raw.trim();
  const ext = line.startsWith('+');
  if (ext) line = line.slice(1);
  const parts = line.split(/\s+/).filter(Boolean);
  if (!parts.length) return '';
  const [c, ...a] = parts as [string, ...string[]];
  const ok = (name: string, body = '') => {
    if (!ext) { const i = body.indexOf(': '); return body ? (i >= 0 ? body.slice(i + 2) : body) : 'RPRT 0\n'; }
    return `${a.length ? `${name}: ${a.join(' ')}` : `${name}:`}\n${body}RPRT 0\n`;
  };
  const fail = (code: number) => (ext ? `${c}:\nRPRT ${code}\n` : `RPRT ${code}\n`);
  try {
    if (c === 'f' || c === '\\get_freq') return ok('get_freq', `Frequency: ${await radio.getFreq()}\n`);
    if (c === 'F' || c === '\\set_freq') {
      const hz = Number(a[0]);
      if (!Number.isFinite(hz) || hz <= 0) return fail(-1);
      await radio.setFreq(Math.trunc(hz)); return ok('set_freq');
    }
    if (c === 'm' || c === '\\get_mode') return ok('get_mode', `Mode: ${await radio.getMode()}\nPassband: 0\n`);
    if (c === 'M' || c === '\\set_mode') { if (!a[0]) return fail(-1); await radio.setMode(a[0]); return ok('set_mode'); }
    if ((c === 'V' || c === '\\set_vfo') && ['VFOA', 'VFO', 'currVFO'].includes(a[0] ?? '')) { await radio.vfoMode(); return ok('set_vfo'); }
    if (c === 'E' || c === '\\set_mem') {
      const ch = Number(a[0]);
      if (!Number.isInteger(ch) || ch < 0 || ch > 9999) return fail(-1);
      await radio.selectMemory(ch); return ok('set_mem');
    }
    if ((c === 'G' || c === '\\vfo_op') && a[0] === 'FROM_VFO') { await radio.do([0x09]); return ok('vfo_op'); }
    if ((c === 'G' || c === '\\vfo_op') && a[0] === 'TO_VFO') { await radio.do([0x0a]); return ok('vfo_op'); }
    if ((c === 'l' || c === '\\get_level') && a[0] === 'STRENGTH') return ok('get_level', `${await radio.strength()}\n`);
    if (c === 't' || c === '\\get_ptt') return ok('get_ptt', 'PTT: 0\n');
    if (c === 'q' || c === 'Q' || c === '\\quit') return null;
    return fail(-11);
  } catch (e) {
    if (e instanceof CivError) return fail(e.code);
    if (e instanceof RangeError) return fail(-1);
    throw e;
  }
}

/** A rigctld-style TCP server for one radio. Lines are answered one at a time, in order. */
export function serveRadio(radio: CivRadio, host: string, port: number): Promise<Server> {
  const srv = createServer((sock) => {
    // the same as the rigctld port's guard: what a web browser sends closes the connection
    const gate = new LineGate((l) => (looksWeb(l) ? 'web' : null));
    let queue = Promise.resolve();
    sock.on('data', (d: Buffer) => {
      const { pass, refused } = gate.feed(d);
      if (refused) { sock.destroy(); return; }
      for (const line of pass.split('\n').slice(0, -1)) {
        queue = queue.then(async () => {
          if (sock.destroyed) return;
          const reply = await handleLine(radio, line).catch(() => 'RPRT -5\n');
          if (reply === null) sock.end(); else if (reply) sock.write(reply);
        });
      }
    });
    sock.on('error', () => {});
  });
  return new Promise((resolve, reject) => {
    srv.once('error', reject);
    srv.listen(port, host, () => { srv.off('error', reject); resolve(srv); });
  });
}
