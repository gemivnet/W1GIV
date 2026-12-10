// The thread that answers heavy questions (offload.ts), on its own read-only connection to the log.
import { DatabaseSync } from 'node:sqlite';
import { parentPort, workerData } from 'node:worker_threads';
import type { Config } from './config.js';
import { Log } from './db.js';
import { BadQuestion } from './offload.js';
import { DIGITAL_JOBS } from './features/digital/index.js';
import { PERF_JOBS } from './features/perf.js';
import { PSK_JOBS } from './features/psk.js';

type Job = (cfg: Config, log: Log, arg: never) => unknown;
const JOBS: Record<string, Job> = {};
for (const [group, jobs] of Object.entries({ perf: PERF_JOBS, digital: DIGITAL_JOBS, psk: PSK_JOBS })) for (const [k, f] of Object.entries(jobs)) JOBS[`${group}.${k}`] = f as Job;

const db = new DatabaseSync((workerData as { file: string }).file, { readOnly: true, timeout: 10_000 });

let log: Log | undefined, sig = '';
parentPort!.on('message', (m: { id: number; job: string; arg: unknown; stations: Config['stations'] }) => {
  try {
    // a Log without its constructor, which writes (schema, migrations)
    if (!log || sig !== JSON.stringify(m.stations)) { sig = JSON.stringify(m.stations); log = Object.assign(Object.create(Log.prototype) as object, { db, stations: m.stations }) as unknown as Log; }
    const v = JOBS[m.job]!({ stations: m.stations } as Config, log, m.arg as never);
    parentPort!.postMessage({ id: m.id, ok: true, v });
  } catch (e) { parentPort!.postMessage({ id: m.id, ok: false, error: (e as Error).message, bad: e instanceof BadQuestion }); }
});
