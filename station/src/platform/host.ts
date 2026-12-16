// A long-lived helper process spoken to in JSON lines ({id, cmd, args} out, {id, ok, result|error} back): the
// Windows PowerShell host, and the Linux AT-SPI helper. Restarted when it dies. A call that gets no answer in time fails
// and the helper is stopped (it is single-threaded: a stuck call would hold every later one, Halt included); the next
// call starts a fresh one.
import { spawn, type ChildProcess } from 'node:child_process';
import { createInterface } from 'node:readline';
import { log } from '../log.js';

export class LineHost {
  private child: ChildProcess | null = null;
  private seq = 0;
  private waiting = new Map<number, { ok: (v: unknown) => void; bad: (e: Error) => void; t: NodeJS.Timeout }>();
  private closed = false;

  constructor(readonly label: string, private cmd: string, private args: string[], private env?: NodeJS.ProcessEnv) {}

  private start(): ChildProcess {
    const c = spawn(this.cmd, this.args, { stdio: ['pipe', 'pipe', 'pipe'], windowsHide: true, env: this.env ?? process.env });
    createInterface({ input: c.stdout! }).on('line', (line) => {
      let m: { id?: number; ok?: boolean; result?: unknown; error?: string };
      try { m = JSON.parse(line); } catch { return; }
      const w = m.id === undefined ? undefined : this.waiting.get(m.id);
      if (!w) return;
      clearTimeout(w.t); this.waiting.delete(m.id!);
      if (m.ok) w.ok(m.result); else w.bad(new Error(m.error ?? 'failed'));
    });
    createInterface({ input: c.stderr! }).on('line', (line) => { if (line.trim()) log(this.label, line.trim().slice(0, 300)); });
    c.on('exit', (code) => {
      if (this.child === c) this.child = null;
      for (const [id, w] of this.waiting) { clearTimeout(w.t); w.bad(new Error(`${this.label} stopped (${code})`)); this.waiting.delete(id); }
      if (!this.closed) log(this.label, `helper exited with ${code}; it starts again on the next call`);
    });
    c.on('error', (e) => log(this.label, `could not start: ${e.message}`));
    return c;
  }

  call<T>(cmd: string, args: Record<string, unknown> = {}, timeoutMs = 15_000): Promise<T> {
    if (this.closed) return Promise.reject(new Error('closed'));
    this.child ??= this.start();
    const id = ++this.seq;
    return new Promise<T>((ok, bad) => {
      const t = setTimeout(() => {
        this.waiting.delete(id);
        bad(new Error(`${this.label}: ${cmd} got no answer in ${timeoutMs} ms`));
        const c = this.child;
        if (c) { log(this.label, `${cmd} got no answer: starting the helper again`); this.child = null; c.kill(); }
      }, timeoutMs);
      this.waiting.set(id, { ok: ok as (v: unknown) => void, bad, t });
      this.child!.stdin!.write(`${JSON.stringify({ id, cmd, args })}\n`);
    });
  }

  close(): void { this.closed = true; this.child?.kill(); this.child = null; }
}

/** PowerShell turns an empty array into {} and a one-item array into the item. */
export function asList<T>(x: unknown): T[] {
  if (Array.isArray(x)) return x as T[];
  if (typeof x === 'string' || typeof x === 'number') return [x as T];
  if (x && typeof x === 'object' && Object.keys(x).length) return [x as T];
  return [];
}
