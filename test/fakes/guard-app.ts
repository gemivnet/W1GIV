// The station app's rigctld, guard and unkey watch in a process of its own, for a test to freeze or kill. argv: the
// home folder (with the stand-in rigctld in it) and the station's rigctld port.
import { join } from 'node:path';
import { Agent } from '../../station/src/agent.js';
import { Client } from '../../station/src/client.js';
import { startUnkeyWatch } from '../../station/src/watch.js';
import { FakePlatform } from './station.js';

const [home, port] = [process.argv[2]!, Number(process.argv[3])];
const a = new Agent(new FakePlatform(), new Client('http://127.0.0.1:1', null), '1.2.0', home);
a.config = { radio: { model: 3070, port: '/dev/ttyUSB0', rigctldPort: port } };
a.rigctldExe = join(home, 'rigctld');
a.startUnkeyWatch = () => startUnkeyWatch(home, { entry: new URL('../../station/src/main.ts', import.meta.url).pathname });
await a.startRigctld();
process.stdout.write('up\n');
setInterval(() => {}, 1000);
