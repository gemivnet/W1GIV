// Scheduler arithmetic of the TypeScript server for the Rust differential test: one JSON request per stdin line, one
// JSON answer per line. Run with TZ set. Invented data only.
import { createInterface } from 'node:readline';
import { resolve, join } from 'node:path';

const root = resolve(import.meta.dirname, '../../../../..');
process.env.W1GIV_DATA = '/tmp/w1giv-sched-runner-unused';
const { msUntil, lastSlot, missedSync, retryDelay } = await import(join(root, 'src/server.ts'));
const { transientFailure } = await import(join(root, 'src/sync.ts'));

const rl = createInterface({ input: process.stdin });
for await (const line of rl) {
  if (!line.trim()) continue;
  const q = JSON.parse(line);
  const now = new Date(q.now);
  let out: unknown;
  switch (q.op) {
    case 'until': out = msUntil(q.syncAt, now); break;
    case 'slot': out = lastSlot(q.syncAt, now).getTime(); break;
    case 'missed': out = missedSync(q.syncAt, q.last, q.retry, now); break;
    case 'transient': out = transientFailure(q.error !== undefined ? new Error(q.error) : { uploads: q.uploads }); break;
    case 'delay': out = retryDelay(q.error !== undefined ? new Error(q.error) : { uploads: q.uploads }, q.attempt); break;
  }
  console.log(JSON.stringify({ out: out ?? null }));
}
