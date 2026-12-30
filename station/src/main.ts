// w1giv-station: the program beside the radio. It pairs with a W1GIV server once, then takes its settings from the
// server and runs the station: rigctld, WSJT-X, the transmit level and the presses WSJT-X's UDP link cannot make,
// the receive noise meter, the NanoVNA. Windows and Linux; docs/station.md says how to install it.
//
//   w1giv-station pair --server http://host:8080 --code ABCD-EFGH     pair with the server (code from its Station page)
//   w1giv-station run                                                   run (the installer and the image start this)
//   w1giv-station supervise [--app PATH]                                run it, and again if it crashes (Windows)
//   w1giv-station status                                                what it would report, without running
//   w1giv-station self-test                                             checks the computer side works (CI uses it)
//   w1giv-station open                                                  this station's page on the server, in the browser
//   w1giv-station version
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { join } from 'node:path';
import { Agent, loop } from './agent.js';
import { Client, ServerError } from './client.js';
import { homeDir, readPairing } from './home.js';
import { lockRun } from './runlock.js';
import { pair, stationName } from './pair.js';
import { VERSION } from './version.js';
import { log, logTo } from './log.js';
import type { Platform } from './platform/types.js';
import { ON_TRIAL, supervise } from './supervise.js';
import { prepareWatcher, startUnkeyWatch, unkeyWatch } from './watch.js';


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
  // (started by `run`, with a pipe from it: see startUnkeyWatch)
  if (cmd === 'unkey-watch') { logTo(rest[0] ?? home); await unkeyWatch(rest[0] ?? home, Number(rest[1] ?? 0), rest[2] ?? ''); return 0; }
  if (cmd === 'supervise') {
    // (the installer asks an older app whether it can do this: an older one answers "unknown command")
    if (rest.includes('--probe')) return 0;
    const app = arg(rest, 'app') ?? process.execPath;
    // (run from its source there is a script to name; the built app is the program itself)
    const script = /\.(ts|js|mjs|cjs)$/.test(process.argv[1] ?? '') && app === process.execPath;
    const stop = new AbortController();
    for (const sig of ['SIGINT', 'SIGTERM', 'SIGHUP', 'SIGBREAK'] as const) process.on(sig, () => stop.abort());
    logTo(home);
    return supervise(app, script ? [...process.execArgv, process.argv[1]!, 'run'] : ['run'], app, home, undefined, stop.signal);
  }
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
  // held until this process ends (both apps take it: never two on one radio)
  const running = await lockRun(home, (text) => console.error(text));
  logTo(home);
  if (!running) {
    const why = 'a station app is already running for this folder: one app at a time holds the radio';
    console.error(why);
    log('station', why);
    return 1;
  }
  log('station', `W1GIV station ${VERSION} on ${process.platform}, server ${pr.server}`);
  const p = await platform(), a = new Agent(p, new Client(pr.server, pr.token), VERSION, home);
  // the unkey watch's copy is made now, so that it is ready when the guard opens. A new version on trial waits for it
  // (10 s at most): an older supervisor puts the version before back by writing over the program, so nothing that
  // outlives a crash may run from the program by then
  let copy: string | undefined;
  const made = prepareWatcher(home).then((c) => { copy = c; });
  if (existsSync(join(home, ON_TRIAL))) await Promise.race([made, new Promise((r) => setTimeout(r, 10_000).unref())]);
  a.startUnkeyWatch = () => { a.longStep = startUnkeyWatch(home, { copy }).long; };
  const stop = { stopped: false };
  const end = (sig: string) => {
    if (stop.stopped) return;
    stop.stopped = true;
    // in the Linux image they are stopped with the app. Elsewhere both processes are left alone, but WSJT-X reaches the
    // radio through the app's guard: it loses that link (the unkey watch puts the radio on receive) until the app is
    // back and starts it again
    const everythingDies = p.name === 'linux';
    log('station', `${sig}: stopping (${everythingDies ? 'WSJT-X is halted and the radio unkeyed first' : 'rigctld keeps running; WSJT-X loses its radio link until the app is back'})`);
    // an SSTV picture going out stops and the radio goes back to receive before anything closes
    const late = new Promise<void>((r) => setTimeout(r, 30_000).unref());
    void Promise.race([a.shutdown(everythingDies), late]).finally(() => { p.close(); setTimeout(() => process.exit(0), 500); });
  };
  process.on('SIGINT', () => end('SIGINT'));
  process.on('SIGTERM', () => end('SIGTERM'));
  // a closed console window, or terminal
  process.on('SIGHUP', () => end('SIGHUP'));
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
