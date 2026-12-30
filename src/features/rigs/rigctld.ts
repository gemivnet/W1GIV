// A small client for hamlib's rigctld network protocol (default port 4532), plus the per-rig poller.
//
// We speak the "extended response" form: every command is sent with a leading '+', and every answer ends with a
// line `RPRT <code>` (0 = ok, negative = hamlib error), so each reply is easy to frame:
//
//   +f            ->  get_freq:\nFrequency: 14074000\nRPRT 0\n
//   +m            ->  get_mode:\nMode: USB\nPassband: 2400\nRPRT 0\n
//   +l STRENGTH   ->  get_level: STRENGTH\n-49\nRPRT 0\n        (dB relative to S9)
//   +l RFPOWER    ->  get_level: RFPOWER\n0.500000\nRPRT 0\n     (fraction of full power, the set level)
//   +l SWR        ->  get_level: SWR\n1.200000\nRPRT 0\n
//   +t            ->  get_ptt:\nPTT: 0\nRPRT 0\n
//   +F 7074000    ->  set_freq: 7074000\nRPRT 0\n
//   +M USB 0      ->  set_mode: USB 0\nRPRT 0\n                  (passband 0 = the rig's default)
//
// A read the rig cannot do answers `RPRT -11` (not available) or `RPRT -4` (not implemented); we remember that and
// stop asking until the next reconnect. Other negative codes (a busy rig, a timeout on the CI-V bus) are one-off. A refused connection or a timeout makes the rig "offline": never an exception that escapes.
import { bandMaxPower } from './power.js';
import { lookup as dnsLookup, type LookupAddress } from 'node:dns';
import { BlockList, isIP, isIPv6, Socket, type LookupFunction } from 'node:net';
import { rustOwns } from '../../owns.js';

export class RigctldError extends Error {
  constructor(message: string, public code?: number) { super(message); }
}

export interface Reply { lines: string[]; values: Record<string, string> }

const lateSets = new Map<string, number>(), setTimes = new Map<string, number>();

const PRIVATE = new BlockList();
for (const [net, bits] of [['10.0.0.0', 8], ['172.16.0.0', 12], ['192.168.0.0', 16], ['100.64.0.0', 10]] as const) PRIVATE.addSubnet(net, bits, 'ipv4');
PRIVATE.addSubnet('fc00::', 7, 'ipv6');
PRIVATE.addSubnet('fe80::', 10, 'ipv6');
/** Whether an address a rig's NAME resolved to may be connected to: private networks only, so whoever answers for the name
 * cannot point the server at itself or out to the internet. Docker's and Tailscale's (100.64.0.0/10) are real setups. */
export const rigIpAllowed = (ip: string): boolean => {
  const v4 = ip.toLowerCase().match(/^::ffff:(\d+\.\d+\.\d+\.\d+)$/)?.[1];
  return isIP(ip) !== 0 && PRIVATE.check(v4 ?? ip, !v4 && isIPv6(ip) ? 'ipv6' : 'ipv4');
};
/** The resolver for rig names. `localhost` can only come from an older log: saving it is refused. */
export const rigLookup: LookupFunction = (host, opts, cb) => {
  dnsLookup(host, { ...opts, all: true }, (e, found) => {
    if (e) return cb(e, '', 0);
    const all = found as LookupAddress[];
    const ok = host.toLowerCase() === 'localhost' ? all : all.filter((a) => rigIpAllowed(a.address));
    if (!ok.length) return cb(new Error(`${host} is at ${all[0]?.address ?? 'no address'}, which is not a private network address`), '', 0);
    if (opts.all) cb(null, ok); else cb(null, ok[0]!.address, ok[0]!.family);
  });
};

/** One TCP connection to one rigctld, commands sent one at a time. */
export class RigctldClient {
  private sock: Socket | null = null;
  private buf = '';
  private waiting: { resolve: (r: string[]) => void; reject: (e: Error) => void; timer: ReturnType<typeof setTimeout> } | null = null;
  private chain: Promise<unknown> = Promise.resolve();

  constructor(public host: string, public port: number, private timeoutMs = 1500) {}

  /** PTT commands to this rigctld that got no answer: each may still be carried out, late. Shared by every connection. */
  get late(): number { return lateSets.get(`${this.host}:${this.port}`) ?? 0; }
  /** The radio has been seen receiving in spite of them. */
  settled(): void { lateSets.delete(`${this.host}:${this.port}`); }
  /** When any connection of ours last sent rigctld a PTT command or had it answered (performance.now), if ever. */
  get setAt(): number | undefined { return setTimes.get(`${this.host}:${this.port}`); }

  get connected(): boolean { return !!this.sock && !this.sock.destroyed && !this.sock.connecting; }

  connect(): Promise<void> {
    // the one way to a radio from this server: shut when the Rust server runs the radios
    if (rustOwns('radio')) return Promise.reject(new RigctldError('the Rust server runs the radio'));
    if (this.connected) return Promise.resolve();
    this.close();
    return new Promise((resolve, reject) => {
      const s = new Socket();
      this.sock = s;
      s.setNoDelay(true);
      s.setEncoding('utf8');
      const fail = (e: Error) => { s.destroy(); if (this.sock === s) this.sock = null; reject(e); };
      const t = setTimeout(() => fail(new RigctldError(`timeout connecting to ${this.host}:${this.port}`)), this.timeoutMs);
      s.once('error', (e) => { clearTimeout(t); fail(new RigctldError(describe(e as NodeJS.ErrnoException, this.host, this.port))); });
      s.connect({ port: this.port, host: this.host, lookup: rigLookup }, () => {
        clearTimeout(t);
        s.removeAllListeners('error');
        s.on('error', (e) => this.drop(new RigctldError(describe(e as NodeJS.ErrnoException, this.host, this.port))));
        s.on('close', () => this.drop(new RigctldError('connection closed')));
        s.on('data', (d: string) => this.onData(d));
        resolve();
      });
    });
  }

  /** Send one command (without the '+'); resolves with the reply, rejects on RPRT < 0, timeout or a dropped link. */
  /** `mayGo` is called right before the command is written; when it throws, nothing is sent. */
  command(cmd: string, mayGo?: () => void): Promise<Reply> {
    const run = async (): Promise<Reply> => {
      await this.connect();
      mayGo?.();
      let answered = false;
      const ptt = /^T /.test(cmd), key = `${this.host}:${this.port}`;
      if (ptt) setTimes.set(key, performance.now());
      const raw = await new Promise<string[]>((resolve, reject) => {
        const timer = setTimeout(() => {
          this.waiting = null;
          reject(new RigctldError(`timeout waiting for "${cmd}"`));
          this.close(); // the reply may still arrive later and would be read as the next one
        }, this.timeoutMs);
        this.waiting = { resolve, reject, timer };
        this.buf = ''; // anything left here answers no command of ours
        this.sock!.write(`+${cmd}\n`);
      }).then((r) => { answered = true; return r; }).finally(() => {
        if (!ptt) return;
        setTimes.set(key, performance.now());
        if (!answered) lateSets.set(key, this.late + 1);
      });
      return parseReply(raw);
    };
    const p = this.chain.then(run, run);
    this.chain = p.catch(() => undefined);
    return p;
  }

  close(): void {
    const s = this.sock;
    this.sock = null;
    this.buf = '';
    if (s) { s.removeAllListeners(); s.on('error', () => undefined); s.destroy(); }
    this.drop(new RigctldError('connection closed'));
  }

  private drop(e: Error): void {
    if (this.sock?.destroyed) this.sock = null;
    const w = this.waiting;
    if (!w) return;
    this.waiting = null;
    clearTimeout(w.timer);
    w.reject(e);
  }

  private onData(d: string): void {
    this.buf += d;
    // A reply is complete at its RPRT line.
    const m = this.buf.match(/^RPRT -?\d+\r?\n/m);
    if (!m || m.index === undefined) return;
    const end = m.index + m[0].length;
    const chunk = this.buf.slice(0, end);
    this.buf = this.buf.slice(end);
    const w = this.waiting;
    this.waiting = null;
    if (!w) return;
    clearTimeout(w.timer);
    w.resolve(chunk.split(/\r?\n/).filter((l) => l !== ''));
  }
}

function describe(e: NodeJS.ErrnoException, host: string, port: number): string {
  if (e.code === 'ECONNREFUSED') return `connection refused by ${host}:${port} (is rigctld running?)`;
  if (e.code === 'EHOSTUNREACH' || e.code === 'ENETUNREACH') return `${host} is unreachable`;
  if (e.code === 'ENOTFOUND' || e.code === 'EAI_AGAIN') return `cannot resolve ${host}`;
  if (e.code === 'ETIMEDOUT') return `timeout connecting to ${host}:${port}`;
  return e.message;
}

/** Turn the raw lines of one extended reply into values; throws on a negative RPRT. */
export function parseReply(lines: string[]): Reply {
  const last = lines[lines.length - 1] ?? '';
  const code = Number(last.match(/^RPRT (-?\d+)/)?.[1] ?? NaN);
  if (code !== 0) throw new RigctldError(`rigctld error ${code}${HAMLIB_ERR[code] ? ` (${HAMLIB_ERR[code]})` : ''}`, code);
  const body = lines.slice(1, -1); // first line echoes the command ("get_freq:")
  const values: Record<string, string> = {};
  body.forEach((l, i) => {
    const kv = l.match(/^([A-Za-z][\w ]*?):\s*(.*)$/);
    if (kv) values[kv[1]!] = kv[2]!;
    else values[String(i)] = l.trim();
  });
  return { lines: body, values };
}

/** The first value of a reply, without its key ("Frequency: 146520000" and a bare "146520000" both give the number). */
export const first = (r: Reply): string => (r.lines[0] ?? '').replace(/^[A-Za-z][\w ]*?:\s*/, '').trim();

const HAMLIB_ERR: Record<number, string> = {
  [-1]: 'invalid parameter', [-2]: 'invalid configuration', [-4]: 'not implemented', [-5]: 'communication timed out',
  [-6]: 'IO error', [-8]: 'protocol error', [-9]: 'command rejected by the rig', [-11]: 'not available',
};

// ---------- the live state of one rig ----------

export type LinkStatus = 'online' | 'offline' | 'unconfigured' | 'manual' | 'none';

export interface RigState {
  id: number;
  status: LinkStatus;
  /** Hz */
  freq?: number;
  mode?: string;
  passband?: number;
  /** dB relative to S9 (hamlib STRENGTH): -54 = S0, 0 = S9, +20 = S9+20. */
  strength?: number;
  /** Something the server did on its own with the last change (e.g. lowered power for the 60 m rules). */
  notice?: string;
  /** RF power setting as a fraction 0..1, and in watts when the rig's max power is known. */
  powerLevel?: number;
  power?: number;
  swr?: number;
  /** While transmitting: forward power in watts from the rig's meter, and ALC (0..1). */
  fwd?: number;
  alc?: number;
  ptt?: boolean;
  error?: string;
  /** ISO time of the last successful read (online) or of the check (offline). */
  at: string;
}

export interface RigTarget { id: number; address: string; maxPower: number | null; control: string; model?: string }

/** "host", "host:port", "[v6]:port" -> host and port (default 4532). */
export function parseAddress(a: string): { host: string; port: number } | null {
  const s = a.trim();
  if (!s) return null;
  const v6 = s.match(/^\[([^\]]+)\](?::(\d+))?$/);
  if (v6) return { host: v6[1]!, port: Number(v6[2] ?? 4532) };
  const m = s.match(/^([^:\s]+)(?::(\d+))?$/);
  if (!m) return null;
  const port = Number(m[2] ?? 4532);
  if (!(port > 0 && port < 65536)) return null;
  return { host: m[1]!, port };
}

/** Codes that mean the rig will never answer this read, so it is worth not asking again. */
export const UNSUPPORTED = new Set([-11, -4]);

/** Read everything the rig can tell us in one go. Unsupported reads (-11, -4) are remembered in `skip`. */
export async function readState(c: RigctldClient, skip: Set<string>, maxPower: number | null, model = ''): Promise<Omit<RigState, 'id' | 'status' | 'at'>> {
  const out: Omit<RigState, 'id' | 'status' | 'at'> = {};
  const f = await c.command('f'); // frequency is required: if this fails the rig counts as offline
  out.freq = Math.round(Number(f.values.Frequency ?? f.lines[0]));
  // the power setting and the meter are scaled to the HF maximum; this band's maximum may be lower (power.ts)
  const bandMax = bandMaxPower(model, maxPower, out.freq);
  const meterScale = maxPower && bandMax ? bandMax / maxPower : 1;
  const opt = async (key: string, cmd: string, use: (r: Reply) => void) => {
    if (skip.has(key)) return;
    try { use(await c.command(cmd)); } catch (e) {
      if (!(e instanceof RigctldError) || e.code === undefined) throw e; // the link is gone
      if (UNSUPPORTED.has(e.code)) skip.add(key); // any other rig error: just not this time
    }
  };
  await opt('mode', 'm', (r) => { out.mode = r.values.Mode; const pb = Number(r.values.Passband); if (Number.isFinite(pb)) out.passband = pb; });
  await opt('ptt', 't', (r) => { out.ptt = (r.values.PTT ?? r.lines[0]) === '1'; });
  await opt('strength', 'l STRENGTH', (r) => { const v = Number(r.lines[0]); if (Number.isFinite(v)) out.strength = v; });
  await opt('rfpower', 'l RFPOWER', (r) => {
    const v = Number(r.lines[0]);
    // to 0.1 W: whole watts would hide 9.4 W behind "9 W" next to the 60 m limit of 9.1 W
    if (Number.isFinite(v)) { out.powerLevel = v; if (bandMax) out.power = Math.round(v * bandMax * 10) / 10; }
  });
  // SWR, forward power and ALC only mean something while transmitting (a receiving IC-7100 reads SWR 1.0)
  if (out.ptt) {
    await opt('swr', 'l SWR', (r) => { const v = Number(r.lines[0]); if (Number.isFinite(v) && v >= 1) out.swr = v; });
    await opt('fwd', 'l RFPOWER_METER_WATTS', (r) => { const v = Number(r.lines[0]); if (Number.isFinite(v)) out.fwd = Math.round(v * meterScale * 10) / 10; });
    await opt('alc', 'l ALC', (r) => { const v = Number(r.lines[0]); if (Number.isFinite(v)) out.alc = Math.round(v * 100) / 100; });
  }
  return out;
}

type Listener = (s: RigState) => void;

/**
 * Polls one rig while anyone is watching: an SSE subscriber, or a GET of its state in the last `idleMs`.
 * The target (address, max power) is looked up on every tick, so edits apply without a restart.
 */
export class RigWatcher {
  private listeners = new Set<Listener>();
  private lastTouch = 0;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private client: RigctldClient | null = null;
  private skip = new Set<string>();
  private retryAt = 0;
  private inFlight: Promise<void> | null = null;
  state: RigState;

  constructor(public id: number, private target: () => RigTarget | null, private opts: { pollMs: number; timeoutMs: number; idleMs: number; retryMs: number }) {
    this.state = { id, status: 'offline', at: new Date().toISOString() };
  }

  get watching(): boolean { return this.listeners.size > 0 || Date.now() - this.lastTouch < this.opts.idleMs; }
  get running(): boolean { return this.timer !== null; }

  subscribe(fn: Listener): () => void {
    this.listeners.add(fn);
    this.ensure();
    return () => { this.listeners.delete(fn); };
  }

  /** Someone asked for the state: keep polling for a while, and return a fresh reading if there is none yet. */
  async touch(): Promise<RigState> {
    this.lastTouch = Date.now();
    const fresh = this.running && Date.now() - Date.parse(this.state.at) < this.opts.pollMs * 3;
    this.ensure();
    if (!fresh) await this.poll();
    return this.state;
  }

  /** The connection to use for set commands (connects on demand). */
  async link(): Promise<RigctldClient> {
    const t = this.target();
    const a = t && t.control === 'rigctld' ? parseAddress(t.address) : null;
    if (!a) throw new RigctldError('no rigctld address set for this rig');
    if (!this.client || this.client.host !== a.host || this.client.port !== a.port) {
      this.client?.close();
      this.client = new RigctldClient(a.host, a.port, this.opts.timeoutMs);
      this.skip.clear();
    }
    return this.client;
  }

  stop(): void {
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
    this.client?.close();
    this.client = null;
  }

  private ensure(): void {
    if (this.timer || rustOwns('radio')) return;
    const loop = async () => {
      if (!this.watching) { this.stop(); return; }
      await this.poll();
      if (this.timer) this.timer = setTimeout(loop, this.opts.pollMs);
    };
    this.timer = setTimeout(loop, 0);
  }

  /** Poll now even inside the back-off after a failure (a set command just worked, so the rig answers). */
  refresh(): Promise<void> {
    this.retryAt = 0;
    return this.poll();
  }

  poll(): Promise<void> {
    if (!this.inFlight) this.inFlight = this.pollOnce().finally(() => { this.inFlight = null; });
    return this.inFlight;
  }

  private async pollOnce(): Promise<void> {
    const t = this.target();
    const at = new Date().toISOString();
    if (!t) { this.emit({ id: this.id, status: 'none', error: 'rig not found', at }); return; }
    if (t.control !== 'rigctld') { this.emit({ id: this.id, status: t.control === 'manual' ? 'manual' : 'none', at }); return; }
    if (!parseAddress(t.address)) { this.emit({ id: this.id, status: 'unconfigured', at }); return; }
    if (this.state.status === 'offline' && Date.now() < this.retryAt) return; // back off after a failure
    try {
      const c = await this.link();
      if (!c.connected) this.skip.clear(); // a new connection (maybe a different radio behind it): ask everything again
      const s = await readState(c, this.skip, t.maxPower, t.model);
      this.emit({ id: this.id, status: 'online', ...s, at });
    } catch (e) {
      this.client?.close();
      this.retryAt = Date.now() + this.opts.retryMs;
      this.emit({ id: this.id, status: 'offline', error: (e as Error).message, at });
    }
  }

  private emit(s: RigState): void {
    this.state = s;
    for (const l of this.listeners) { try { l(s); } catch { /* a broken listener must not stop the poller */ } }
  }
}
