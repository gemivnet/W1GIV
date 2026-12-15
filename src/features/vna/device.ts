// The NanoVNA, driven from the server. It is plugged into the shack PC, where a small helper (desktop/w1giv-vna.ps1)
// long-polls POST /api/vna/agent: the server hands it a job (shell commands for the NanoVNA's USB serial port), the
// helper runs them and posts the text back. All the sweep logic, calibration and analysis live here, so the helper
// stays dumb and the PC needs no Python. The shell protocol is the DiSlord / hugen firmware's (NanoVNA-H, H4).
import { MHZ } from './profiles.js';

export class VnaError extends Error {}

export interface AgentCmd { cmd: string; timeoutMs: number }
export interface AgentJob { id: number; commands: AgentCmd[] }
interface Pending extends AgentJob { resolve: (out: string[]) => void; reject: (e: Error) => void; timer: ReturnType<typeof setTimeout> }

/** Bits of the `scan` command's output mask. */
export const OUT_FREQ = 0x01, OUT_S11 = 0x02, NO_CAL = 0x08, NO_EDELAY = 0x10;

export class Agent {
  seen = 0;
  present = false;
  port: string | null = null;
  error: string | null = null;
  host = '';
  private queue: Pending[] = [];
  private inflight = new Map<number, Pending>();
  private waiter: ((j: AgentJob | null) => void) | null = null;
  private nextId = 1;
  constructor(private now: () => number = Date.now) {}

  /** The helper polls at least every 20 s; 45 s of silence means it is not running. */
  online(): boolean { return this.now() - this.seen < 45_000; }

  /** Run shell commands on the NanoVNA; resolves with each command's output (the echo line removed). */
  run(commands: AgentCmd[]): Promise<string[]> {
    if (!this.online()) return Promise.reject(new VnaError('the NanoVNA helper on the shack PC is not running'));
    if (!this.present) return Promise.reject(new VnaError(this.error ?? 'no NanoVNA on the shack PC: plug it in and switch it on (it only shows on USB while its screen is lit)'));
    return new Promise((resolve, reject) => {
      const id = this.nextId++;
      const limit = commands.reduce((a, c) => a + c.timeoutMs, 0) + 30_000;
      const job: Pending = {
        id, commands, resolve, reject,
        timer: setTimeout(() => { this.drop(id); reject(new VnaError('the NanoVNA helper did not answer in time')); }, limit),
      };
      this.queue.push(job);
      this.wake();
    });
  }
  private drop(id: number): void { this.queue = this.queue.filter((j) => j.id !== id); this.inflight.delete(id); }
  private wake(): void {
    if (!this.waiter || !this.queue.length) return;
    const j = this.queue.shift()!;
    this.inflight.set(j.id, j);
    const w = this.waiter; this.waiter = null;
    w({ id: j.id, commands: j.commands });
  }

  /** The helper's long poll: its report in, a job out (or null after waitMs). */
  poll(report: { present?: unknown; port?: unknown; error?: unknown; host?: unknown }, waitMs = 20_000): Promise<AgentJob | null> {
    this.seen = this.now();
    this.present = report.present === true;
    this.port = typeof report.port === 'string' ? report.port.slice(0, 20) : null;
    this.error = typeof report.error === 'string' && report.error ? report.error.slice(0, 300) : null;
    this.host = typeof report.host === 'string' ? report.host.slice(0, 60) : '';
    if (!this.present) for (const j of [...this.queue]) { this.drop(j.id); clearTimeout(j.timer); j.reject(new VnaError(this.error ?? 'the NanoVNA was unplugged')); }
    if (this.waiter) { const w = this.waiter; this.waiter = null; w(null); } // one poller at a time: the older one gives up
    return new Promise((resolve) => {
      this.waiter = resolve;
      this.wake();
      if (this.waiter === resolve) setTimeout(() => { if (this.waiter === resolve) { this.waiter = null; resolve(null); } }, waitMs);
    });
  }

  /** The helper's answer to a job. */
  result(id: number, outputs: unknown, error: unknown): boolean {
    this.seen = this.now();
    const j = this.inflight.get(id);
    if (!j) return false;
    this.inflight.delete(id);
    clearTimeout(j.timer);
    if (typeof error === 'string' && error) j.reject(new VnaError(error.slice(0, 300)));
    else if (!Array.isArray(outputs) || outputs.length !== j.commands.length) j.reject(new VnaError('the NanoVNA helper sent back a broken answer'));
    else j.resolve(outputs.map((o, i) => clean(String(o ?? ''), j.commands[i]!.cmd)));
    return true;
  }
}

/** A command's output lines without the echo and the prompt. */
function clean(text: string, cmd: string): string {
  const lines = text.replace(/\r/g, '').split('\n').map((l) => l.trim()).filter((l) => l && l !== 'ch>');
  if (lines[0] === cmd) lines.shift();
  return lines.join('\n');
}

export interface DeviceInfo { version: string; board: string; maxPoints: number; at: number; port: string | null }
export interface Scan { f: number[]; re: number[]; im: number[] }

/** How many times one short chunk is asked for again before the sweep fails. */
const RESCANS = 2;
export class NanoVNA {
  info: DeviceInfo | null = null;
  /** Chunks asked for again since start, and the last one that came back wrong, as it came (shown by /api/vna/status). */
  rescans = 0;
  lastBad: { at: string; cmd: string; rows: number; expected: number; text: string } | null = null;
  constructor(private agent: Agent, private now: () => number = Date.now) {}

  /** Firmware version and the most points one `scan` may ask for ("Version: 1.2.44 [p:401, ...]"). */
  async ensureInfo(): Promise<DeviceInfo> {
    if (this.info && this.info.port === this.agent.port && this.now() - this.info.at < 600_000) return this.info;
    const [version, info] = await this.agent.run([{ cmd: 'version', timeoutMs: 5000 }, { cmd: 'info', timeoutMs: 5000 }]);
    const lines = (info ?? '').split('\n');
    const p = /\bp:\s*(\d+)/.exec(info ?? '');
    const board = lines.find((l) => /^board/i.test(l))?.split(':').slice(1).join(':').trim() || 'NanoVNA';
    this.info = { version: (version ?? '').split('\n')[0] || 'unknown', board, maxPoints: p ? Number(p[1]) : 101, at: this.now(), port: this.agent.port };
    return this.info;
  }

  /**
   * One S11 sweep, `reads` times over (one job, so the helper keeps the port open): 3 or more reads give the median,
   * 2 the mean. raw asks the firmware to skip its own calibration and electrical delay, since the server applies its
   * own (older firmware ignores those bits, which is also fine). Long sweeps are split into chunks it accepts.
   */
  async scan(startHz: number, stopHz: number, points: number, o: { raw?: boolean; reads?: number } = {}): Promise<Scan> {
    const info = await this.ensureInfo();
    const raw = o.raw !== false, reads = Math.max(1, o.reads ?? 1);
    const mask = OUT_FREQ | OUT_S11 | (raw ? NO_CAL | NO_EDELAY : 0);
    const grid = (i: number) => startHz + ((stopHz - startHz) * i) / Math.max(1, points - 1);
    const nChunks = Math.ceil(points / info.maxPoints);
    const edges = Array.from({ length: nChunks + 1 }, (_, k) => Math.round((points * k) / nChunks));
    const chunks = edges.slice(0, -1).map((a, k) => ({ f0: Math.round(grid(a)), f1: Math.round(grid(edges[k + 1]! - 1)), n: edges[k + 1]! - a }));
    const commands: AgentCmd[] = [];
    for (let r = 0; r < reads; r++) for (const c of chunks) commands.push({ cmd: `scan ${c.f0} ${c.f1} ${c.n} ${mask}`, timeoutMs: 20_000 + 150 * c.n });
    const outs = await this.agent.run(commands);
    // a row is exactly "frequency re im", at the frequency the chunk asked for: bytes lost on the serial link can cut or
    // merge lines, and a merged line would otherwise pass as one row with a wrong value
    const rowsOf = (text: string, c: { f0: number; f1: number; n: number }) => {
      const half = c.n > 1 ? (c.f1 - c.f0) / (c.n - 1) / 2 : 1;
      const rows = text.split('\n').map((l) => l.trim()).filter(Boolean).map((l) => l.split(/\s+/).map(Number)).filter((p) => p.length === 3 && p.every(Number.isFinite));
      // with the count right, a row off its frequency is dropped, so the chunk reads short and is asked for again
      return rows.length !== c.n ? rows : rows.filter((p, i) => Math.abs(p[0]! - (c.f0 + (c.n > 1 ? ((c.f1 - c.f0) * i) / (c.n - 1) : 0))) <= Math.max(half, 2));
    };
    const readsOut: Scan[] = [];
    for (let r = 0; r < reads; r++) {
      const s: Scan = { f: [], re: [], im: [] };
      for (let k = 0; k < chunks.length; k++) {
        let text = outs[r * chunks.length + k] ?? '';
        let rows = rowsOf(text, chunks[k]!);
        // A chunk now and then comes back short or garbled over the USB serial link (2026-12-15: 359 of 362 rows in a
        // calibration; four repeats of that command came back whole): keep what came back, then ask for it again.
        for (let tries = 0; rows.length !== chunks[k]!.n && !/exceeds range/i.test(text) && tries < RESCANS; tries++) {
          this.rescans++;
          this.lastBad = { at: new Date(this.now()).toISOString(), cmd: commands[r * chunks.length + k]!.cmd, rows: rows.length, expected: chunks[k]!.n, text: text.slice(0, 4000) };
          text = (await this.agent.run([commands[r * chunks.length + k]!]))[0] ?? '';
          rows = rowsOf(text, chunks[k]!);
        }
        if (rows.length !== chunks[k]!.n) {
          const m = /exceeds range\s*(\d+)/i.exec(text);
          if (m && Number(m[1]) >= 2 && Number(m[1]) < info.maxPoints) { info.maxPoints = Number(m[1]); return this.scan(startHz, stopHz, points, o); }
          throw new VnaError(`scan returned ${rows.length} of ${chunks[k]!.n} points: ${text.split('\n').slice(0, 2).join(' | ') || 'no output'}`);
        }
        for (const p of rows) { s.f.push(p[0]!); s.re.push(p[1]!); s.im.push(p[2]!); }
      }
      readsOut.push(s);
    }
    return combine(readsOut);
  }
}

const median = (xs: number[]) => { const s = [...xs].sort((a, b) => a - b), n = s.length; return n % 2 ? s[n >> 1]! : (s[n / 2 - 1]! + s[n / 2]!) / 2; };
/** Three or more reads are combined by median, which throws out the odd spike from a broadcast station; two are averaged. */
export function combine(reads: Scan[]): Scan {
  if (reads.length === 1) return reads[0]!;
  const n = reads[0]!.f.length, out: Scan = { f: reads[0]!.f, re: [], im: [] };
  for (let i = 0; i < n; i++) {
    const re = reads.map((r) => r.re[i]!), im = reads.map((r) => r.im[i]!);
    out.re.push(reads.length >= 3 ? median(re) : re.reduce((a, b) => a + b, 0) / re.length);
    out.im.push(reads.length >= 3 ? median(im) : im.reduce((a, b) => a + b, 0) / im.length);
  }
  return out;
}

// ---- one-port calibration (open / short / load) ---------------------------------------------------------------

export interface CalTerms { f: number[]; e00re: number[]; e00im: number[]; e11re: number[]; e11im: number[]; dere: number[]; deim: number[] }
type C = [number, number];
const cadd = (a: C, b: C): C => [a[0] + b[0], a[1] + b[1]];
const csub = (a: C, b: C): C => [a[0] - b[0], a[1] - b[1]];
const cmul = (a: C, b: C): C => [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]];
const cdiv = (a: C, b: C): C => { const d = b[0] * b[0] + b[1] * b[1] || 1e-30; return [(a[0] * b[0] + a[1] * b[1]) / d, (a[1] * b[0] - a[0] * b[1]) / d]; };

/**
 * Error terms from raw readings of ideal standards (open +1, short -1, load 0). The one-port model
 * Gm = e00 + Ga Gm e11 - Ga de gives, per frequency: e00 = Gload, e11 = (Gopen + Gshort - 2 e00) / (Gopen - Gshort),
 * de = e00 + Gopen e11 - Gopen.
 */
export function solveCal(open: Scan, short: Scan, load: Scan): CalTerms {
  const t: CalTerms = { f: load.f, e00re: [], e00im: [], e11re: [], e11im: [], dere: [], deim: [] };
  for (let i = 0; i < load.f.length; i++) {
    const go: C = [open.re[i]!, open.im[i]!], gs: C = [short.re[i]!, short.im[i]!], e00: C = [load.re[i]!, load.im[i]!];
    const e11 = cdiv(csub(cadd(go, gs), [2 * e00[0], 2 * e00[1]]), csub(go, gs));
    const de = csub(cadd(e00, cmul(go, e11)), go);
    t.e00re.push(e00[0]); t.e00im.push(e00[1]); t.e11re.push(e11[0]); t.e11im.push(e11[1]); t.dere.push(de[0]); t.deim.push(de[1]);
  }
  return t;
}
/** Raw reading -> calibrated reflection: (Gm - e00) / (Gm e11 - de). */
export function correct(s: Scan, t: CalTerms): Scan {
  const out: Scan = { f: s.f, re: [], im: [] };
  for (let i = 0; i < s.f.length; i++) {
    const gm: C = [s.re[i]!, s.im[i]!];
    const g = cdiv(csub(gm, [t.e00re[i]!, t.e00im[i]!]), csub(cmul(gm, [t.e11re[i]!, t.e11im[i]!]), [t.dere[i]!, t.deim[i]!]));
    out.re.push(g[0]); out.im.push(g[1]);
  }
  return out;
}
/** Terms for other frequencies, by linear interpolation of each term (inside the calibrated span only). */
export function interpTerms(t: CalTerms, f: number[]): CalTerms {
  const at = (ys: number[]) => f.map((x) => {
    if (x <= t.f[0]!) return ys[0]!;
    if (x >= t.f[t.f.length - 1]!) return ys[ys.length - 1]!;
    let lo = 0, hi = t.f.length - 1;
    while (hi - lo > 1) { const m = (lo + hi) >> 1; if (t.f[m]! <= x) lo = m; else hi = m; }
    const u = (x - t.f[lo]!) / (t.f[hi]! - t.f[lo]!);
    return ys[lo]! + u * (ys[hi]! - ys[lo]!);
  });
  return { f, e00re: at(t.e00re), e00im: at(t.e00im), e11re: at(t.e11re), e11im: at(t.e11im), dere: at(t.dere), deim: at(t.deim) };
}
/** The classic mistake: a standard was not swapped between two steps. */
export function checkStandards(raw: Record<'open' | 'short' | 'load', Scan>): string[] {
  const names = ['open', 'short', 'load'] as const;
  const dist: [string, string, number][] = [];
  for (let a = 0; a < 3; a++) for (let b = a + 1; b < 3; b++) {
    const x = raw[names[a]!], y = raw[names[b]!];
    dist.push([names[a]!, names[b]!, median(x.re.map((r, i) => Math.hypot(r - y.re[i]!, x.im[i]! - y.im[i]!)))]);
  }
  const biggest = Math.max(...dist.map((d) => d[2]));
  return dist.filter(([, , d]) => d < 0.05 || d < 0.1 * biggest).map(([a, b]) => `the ${a.toUpperCase()} and ${b.toUpperCase()} readings are almost identical: was the standard changed?`);
}

export const describeSweep = (s: { start: number; stop: number; points: number }): string => `${+(s.start / MHZ).toFixed(3)}-${+(s.stop / MHZ).toFixed(3)} MHz, ${s.points} points`;
