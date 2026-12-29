// `w1giv-station supervise`: keeps the station app running on Windows, where nothing else would start it again before the
// next logon, and puts the version before back when a new one does not stay up. (Linux has Docker for this.)
// (The Rust app's twin: rust/crates/station/src/supervise.rs.)
import { spawn } from 'node:child_process';
import { copyFileSync, existsSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { createConnection } from 'node:net';
import { dirname, join } from 'node:path';
import { log } from './log.js';

export interface Rules {
  /** The wait before each new start after a crash; past the last one it gives up. */
  waits: number[];
  /** An app that ran this long stayed up: a new version has passed its trial, and earlier crashes are forgotten. */
  steady: number;
}
export const RULES: Rules = { waits: [30, 30, 120, 600, 600].map((s) => s * 1000), steady: 120_000 };
/** Written by the installer on an update: the version on trial. */
export const ON_TRIAL = 'on-trial';
/** The version that did not stay up: not installed again. */
export const FAILED = 'failed-version';
const REPLACED = 'another app was installed here: this supervisor ends';

/** Every file of `previous` (beside the app) back over the installed ones. */
function putBack(app: string, home: string): boolean {
  const dir = dirname(app);
  let files: string[];
  try { files = readdirSync(join(dir, 'previous')); } catch { return false; }
  if (!files.length) return false;
  try { for (const f of files) copyFileSync(join(dir, 'previous', f), join(dir, f)); } catch (e) { log('supervise', `could not put the version before back: ${(e as Error).message}`); return false; }
  let version = '';
  try { version = readFileSync(join(home, ON_TRIAL), 'utf8').trim(); } catch { /* gone */ }
  try { writeFileSync(join(home, FAILED), version); } catch (e) { log('supervise', `could not note the version that failed: ${(e as Error).message}`); }
  rmSync(join(home, ON_TRIAL), { force: true });
  log('supervise', `version ${version} did not stay up: the one before is back`);
  return true;
}

/** The installed file, as far as telling whether it was replaced goes. */
function stamp(app: string): string {
  try { const s = statSync(app); return `${s.size} ${s.mtimeMs}`; } catch { return ''; }
}

/** 'T 0' to the rigctld on `port`, its answer waited for a moment. */
function unkey(port: number): Promise<void> {
  return new Promise((r) => {
    const c = createConnection({ host: '127.0.0.1', port });
    const end = () => { clearTimeout(t); c.destroy(); r(); };
    const t = setTimeout(end, 1000);
    c.once('connect', () => c.write('T 0\n')).once('data', end).once('error', end);
  });
}

/** Run `cmd args` (the app at `app`) until it ends on purpose (exit 0), `stop` says so, or it has crashed too often. */
export async function supervise(cmd: string, args: string[], app: string, home: string, rules: Rules = RULES, stop: AbortSignal = new AbortController().signal): Promise<number> {
  let crashes = 0, onTrialCrashes = 0;
  const aborted = new Promise<void>((r) => stop.addEventListener('abort', () => r(), { once: true }));
  for (;;) {
    const began = Date.now();
    const started = stamp(app);
    let putBackNow = false;
    const child = spawn(cmd, args, { stdio: 'inherit', windowsHide: true });
    const ended = new Promise<number | string>((r) => { child.once('exit', (code, sig) => r(code ?? sig ?? 'unknown')); child.once('error', (e) => r(e.message)); });
    const trial = setTimeout(() => rmSync(join(home, ON_TRIAL), { force: true }), rules.steady);
    const how = await Promise.race([ended, aborted.then(() => null)]);
    clearTimeout(trial);
    if (how === null) {
      // it has the same notice on Windows; elsewhere it is passed on
      if (process.platform !== 'win32') child.kill('SIGTERM');
      let late: NodeJS.Timeout | undefined;
      await Promise.race([ended, new Promise((r) => { late = setTimeout(r, 40_000); })]);
      clearTimeout(late);
      return 0;
    }
    if (how === 0 || stop.aborted) return 0;
    // it may have died with the radio keyed: the note it left says where to send the unkey
    let port = 0;
    try { port = Number(readFileSync(join(home, 'keyed'), 'utf8')); } catch { /* not keyed */ }
    if (port > 0 && port < 65536) await unkey(port);
    const ran = Date.now() - began;
    log('supervise', `the station app ended (${how}) after ${Math.round(ran / 1000)} s`);
    if (ran >= rules.steady) crashes = 0;
    else if (existsSync(join(home, ON_TRIAL)) && ++onTrialCrashes >= 2 && putBack(app, home)) { crashes = 0; putBackNow = true; }
    // Another installer put another app here (an older one does not end this process first), and starts it itself: two
    // apps on one radio otherwise. An update of ours ends this process, or leaves the trial note.
    const replaced = () => !putBackNow && stamp(app) !== started && !existsSync(join(home, ON_TRIAL));
    if (replaced()) { log('supervise', REPLACED); return 0; }
    const wait = rules.waits[crashes++];
    if (wait === undefined) { log('supervise', 'it keeps ending: not started again until the next logon'); return 1; }
    let timer: NodeJS.Timeout | undefined;
    await Promise.race([new Promise((r) => { timer = setTimeout(r, wait); }), aborted]);
    clearTimeout(timer);
    if (stop.aborted) return 0;
    if (replaced()) { log('supervise', REPLACED); return 0; }
  }
}
