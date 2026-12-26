// w1giv-station: the program beside the radio. It pairs with a W1GIV server once, then takes its settings from the
// server and runs the station: rigctld, WSJT-X, the transmit level and the presses WSJT-X's UDP link cannot make,
// the receive noise meter, the NanoVNA. Windows and Linux; docs/station.md says how to install it.
//
//   w1giv-station pair --server http://host:8080 --code ABCD-EFGH     pair with the server (code from its Station page)
//   w1giv-station run                                                   run (the installer and the image start this)
//   w1giv-station status                                                what it would report, without running
//   w1giv-station self-test                                             checks the computer side works (CI uses it)
//   w1giv-station open                                                  this station's page on the server, in the browser
//   w1giv-station version
import { spawn } from 'node:child_process';
import { Agent, loop } from './agent.js';
import { Client, ServerError } from './client.js';
import { homeDir, readPairing } from './home.js';
import { pair, stationName } from './pair.js';
import { VERSION } from './version.js';
import { log, logTo } from './log.js';
import type { Platform } from './platform/types.js';


async function platform(): Promise<Platform> {
  if (process.platform === 'win32') return new (await import('./platform/windows.js')).WindowsPlatform();
  return new (await import('./platform/linux.js')).LinuxPlatform();
}

function arg(args: string[], name: string): string | undefined {
  const i = args.indexOf(`--${name}`);
  if (i >= 0) return args[i + 1];
  const eq = args.find((a) => a.startsWith(`--${name}=`));
  return eq?.slice(name.length + 3);
}

async function main(argv: string[]): Promise<number> {
  const [cmd = 'run', ...rest] = argv;
  const home = homeDir();
  if (cmd === 'version' || cmd === '--version') { console.log(VERSION); return 0; }
  if (cmd === 'pair') {
    const server = arg(rest, 'server') ?? process.env.W1GIV_SERVER, code = arg(rest, 'code') ?? process.env.W1GIV_PAIR_CODE;
    if (!server || !code) { console.error('usage: w1giv-station pair --server http://host:8080 --code ABCD-EFGH'); return 2; }
    try { console.log(await pair(server, code, home, VERSION, stationName(arg(rest, 'name')))); return 0; } catch (e) {
      console.error(e instanceof ServerError && e.status === 403 ? `the server refused the code: ${e.message}` : `could not pair: ${(e as Error).message}`);
      return 1;
    }
  }
  if (cmd === 'self-test') {
    const p = await platform();
    try {
      const d = await p.devices();
      const w = await p.findWsjtx();
      console.log(JSON.stringify({ ok: true, version: VERSION, platform: p.name, serial: d.serial.length, playback: d.playback.length, capture: d.capture.length, wsjtx: w?.exe ?? null, rigctld: await p.findRigctld(w?.exe) }));
      return 0;
    } catch (e) { console.log(JSON.stringify({ ok: false, error: (e as Error).message })); return 1; } finally { p.close(); }
  }
  const pairing = readPairing(home);
  if (!pairing && process.env.W1GIV_SERVER && process.env.W1GIV_PAIR_CODE) {
    // the Linux image pairs itself on first start from its environment
    try { console.log(await pair(process.env.W1GIV_SERVER, process.env.W1GIV_PAIR_CODE, home, VERSION)); } catch (e) { console.error(`could not pair: ${(e as Error).message}`); }
  }
  const pr = readPairing(home);
  if (cmd === 'status') {
    if (!pr) { console.log('not paired: run w1giv-station pair --server ... --code ...'); return 1; }
    const p = await platform(), a = new Agent(p, new Client(pr.server, pr.token), VERSION, home);
    await a.discover();
    console.log(JSON.stringify({ server: pr.server, name: pr.name, report: await a.report(true) }, null, 2));
    p.close();
    return 0;
  }
  if (cmd === 'open') {
    // the Start-menu shortcut: this station's page on the server it is paired with
    const url = pr ? `${pr.server.replace(/\/+$/, '')}/station` : 'https://github.com/gemivnet/W1GIV#readme';
    if (process.platform === 'win32') spawn('explorer.exe', [url], { detached: true, stdio: 'ignore' }).unref();
    else console.log(url);
    return 0;
  }
  if (cmd !== 'run') { console.error(`unknown command ${cmd}`); return 2; }
  if (!pr) { console.error('not paired yet: run w1giv-station pair --server http://host:8080 --code ABCD-EFGH (the code is on the server\'s Station page)'); return 1; }
  logTo(home);
  log('station', `W1GIV station ${VERSION} on ${process.platform}, server ${pr.server}`);
  const p = await platform(), a = new Agent(p, new Client(pr.server, pr.token), VERSION, home);
  const stop = { stopped: false };
  const end = (sig: string) => {
    if (stop.stopped) return;
    stop.stopped = true;
    // WSJT-X and rigctld keep running: stopping the app (an update) must not drop the station off the air
    log('station', `${sig}: stopping (WSJT-X and rigctld keep running)`);
    // an SSTV picture going out stops and the radio goes back to receive before anything closes
    void a.sstvAbort().finally(() => { p.close(); setTimeout(() => process.exit(0), 500); });
  };
  process.on('SIGINT', () => end('SIGINT'));
  process.on('SIGTERM', () => end('SIGTERM'));
  loop('hello', () => a.helloStep(), stop);
  loop('radio-watch', () => a.watchStep(), stop);
  loop('rigctld', () => a.rigStep(), stop);
  loop('drive', () => a.driveStep(), stop);
  loop('noise', () => a.noiseStep(), stop);
  loop('sstv', () => a.sstvStep(), stop);
  loop('vna', () => a.vnaStep(), stop);
  loop('civ', () => a.civStep(), stop);
  loop('link', () => a.linkStep(), stop);
  loop('unkey', () => a.unkeyStep(), stop);
  return -1; // keep running
}

main(process.argv.slice(2)).then((code) => { if (code >= 0) process.exit(code); }, (e) => { console.error(e); process.exit(1); });
