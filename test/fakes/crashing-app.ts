// An app on trial that starts its unkey watch and crashes, for the supervisor's test. argv: the home folder.
import { writeFileSync, appendFileSync } from 'node:fs';
import { join } from 'node:path';
import { startUnkeyWatch } from '../../station/src/watch.js';

const home = process.argv[2]!;
const watch = startUnkeyWatch(home, { entry: new URL('../../station/src/main.ts', import.meta.url).pathname });
appendFileSync(join(home, 'watch-pids'), `${watch().pid}\n`);
writeFileSync(join(home, 'started'), '');
setTimeout(() => process.exit(1), 800);
