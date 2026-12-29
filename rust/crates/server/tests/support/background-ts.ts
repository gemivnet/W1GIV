// The TypeScript server's background fetches, run once against stand-ins, for tests/alone_background.rs to compare
// what the Rust server that runs alone keeps. Run: tsx background-ts.ts <database> <stand-in base URL> <call> <grid4>
import { applySchemas } from '../../../../../src/features/index.js';
import { Log } from '../../../../../src/db.js';
import { refreshCty } from '../../../../../src/features/dxcc.js';
import { refresh as refreshSheet } from '../../../../../src/features/nets.js';
import { refreshPart97 } from '../../../../../src/features/part97.js';
import { pollWspr, pollWsprNeighbors } from '../../../../../src/features/perf.js';
import { refreshUsers } from '../../../../../src/features/digital/lotw.js';

const [db, base, call, grid] = process.argv.slice(2) as [string, string, string, string];
const log = new Log(db, []);
applySchemas(log);
// the server's timers only print what these throw
const passed = (p: Promise<unknown>) => (process.argv[6] === 'failing' ? p.catch(() => {}) : p);
await passed(refreshCty(log));
await refreshSheet(log, 'directory');
await refreshSheet(log, 'hamfests');
await refreshPart97(log, (url, init) => fetch(String(url).replace('https://www.ecfr.gov', base), init));
const from = Date.now() - 30 * 86400_000;
await passed(pollWspr(log, call, from));
await passed(pollWsprNeighbors(log, call, grid, from));
await passed(refreshUsers(log));
process.exit(0);
