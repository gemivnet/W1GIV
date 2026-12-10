// Heavy questions (the Performance page, long searches) are answered by another thread with its own read-only
// connection: the server's event loop also runs Halt TX, the SWR cutoff and the rules that stop calling, so no page
// may hold it up. A log in memory (tests) has no second connection, and is asked in place.
import { Worker } from 'node:worker_threads';
import type { Config } from './config.js';
import type { Log } from './db.js';

/** Longest a question may take; its thread is then stopped. */
export const offloadLimits = { jobMs: 120_000, idleMs: 10 * 60_000 };

interface Wait { resolve: (v: unknown) => void; reject: (e: Error) => void; timer: NodeJS.Timeout }
interface Thread { worker: Worker; waits: Map<number, Wait>; idle?: NodeJS.Timeout }
interface Offloader { threads: Map<string, Thread>; kept: Map<string, { at: number; v: Promise<unknown>; busy: boolean }> }
const all = new WeakMap<Log, Offloader>();
let seq = 0;

/** Set on an error the question itself caused (a bad period), as against a failure. */
export class BadQuestion extends Error {}

const of = (log: Log): Offloader => { let o = all.get(log); if (!o) all.set(log, (o = { threads: new Map(), kept: new Map() })); return o; };

/** Forget kept answers (the antenna setups changed). */
export const forgetAnswers = (log: Log): void => of(log).kept.clear();

/**
 * Answer `job` (src/worker.ts) with `arg`, in the thread `lane`; `inline` gives the same answer here. The answer is
 * kept for `keepMs`, and one already being worked out is shared.
 */
export function offload<T>(cfg: Config, log: Log, lane: string, job: string, arg: unknown, inline: () => T, keepMs = 30_000): Promise<T> {
  const file = log.db.location();
  if (!file) return new Promise((r) => r(inline()));
  const o = of(log), key = `${job}|${JSON.stringify(arg)}`, now = Date.now();
  const have = o.kept.get(key);
  if (have && (have.busy || (now >= have.at && now - have.at < keepMs))) return have.v as Promise<T>;
  if (o.kept.size > 40) for (const [k, x] of o.kept) if (!x.busy) o.kept.delete(k);
  const v = ask(o, file, lane, { job, arg, stations: cfg.stations }).then((x) => { const e = o.kept.get(key); if (e?.v === v) Object.assign(e, { at: Date.now(), busy: false }); return x; },
    (e) => { if (o.kept.get(key)?.v === v) o.kept.delete(key); throw e; });
  o.kept.set(key, { at: now, v, busy: true });
  return v as Promise<T>;
}

function ask(o: Offloader, file: string, lane: string, msg: { job: string; arg: unknown; stations: unknown }): Promise<unknown> {
  let t = o.threads.get(lane);
  if (!t) o.threads.set(lane, (t = open(o, file, lane)));
  const th = t, id = ++seq;
  clearTimeout(th.idle);
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => stop(o, lane, th, 'it took too long'), offloadLimits.jobMs * (th.waits.size + 1));
    th.waits.set(id, { resolve, reject, timer });
    th.worker.ref();
    th.worker.postMessage({ id, ...msg });
  });
}

function open(o: Offloader, file: string, lane: string): Thread {
  // worker.ts under tsx, worker.js in the build
  const worker = new Worker(new URL(import.meta.url.endsWith('.ts') ? './worker.ts' : './worker.js', import.meta.url), { workerData: { file } });
  const t: Thread = { worker, waits: new Map() };
  worker.on('message', (m: { id: number; ok: boolean; v?: unknown; error?: string; bad?: boolean }) => {
    const w = t.waits.get(m.id);
    if (!w) return;
    t.waits.delete(m.id); clearTimeout(w.timer);
    if (m.ok) w.resolve(m.v); else w.reject(m.bad ? new BadQuestion(m.error) : new Error(m.error));
    if (t.waits.size) return;
    worker.unref();
    t.idle = setTimeout(() => stop(o, lane, t, 'idle'), offloadLimits.idleMs); t.idle.unref();
  });
  worker.on('error', (e) => stop(o, lane, t, e.message));
  worker.on('exit', () => stop(o, lane, t, 'the thread ended'));
  return t;
}

function stop(o: Offloader, lane: string, t: Thread, why: string): void {
  if (o.threads.get(lane) === t) o.threads.delete(lane);
  clearTimeout(t.idle);
  for (const w of t.waits.values()) { clearTimeout(w.timer); w.reject(new Error(why)); }
  t.waits.clear();
  void t.worker.terminate();
}

/** End the threads (shutdown). */
export function stopThreads(log: Log): void {
  const o = all.get(log);
  if (o) for (const [lane, t] of o.threads) stop(o, lane, t, 'the server is stopping');
}
