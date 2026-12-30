// `w1giv-station supervise`: keeps the station app running on Windows, where nothing else would start it again before the
// next logon, and puts the version before back when a new one does not stay up. (Linux has Docker for this.)
// (The Rust app's twin: rust/crates/station/src/supervise.rs.)
import { spawn } from 'node:child_process';
import { copyFileSync, existsSync, readFileSync, readdirSync, renameSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';
import { log } from './log.js';
import { unkey, unkeyTargets } from './watch.js';

export interface Rules {
  /** The wait before each new start after a crash; past the last one it gives up. */
  waits: number[];
  /** An app that ran this long stayed up: a new version has passed its trial, and earlier crashes are forgotten. */
  steady: number;
  putBackFor?: number;
}
export const RULES: Rules = { waits: [30, 30, 120, 600, 600].map((s) => s * 1000), steady: 120_000 };
/** Written by the installer on an update: the version on trial. */
export const ON_TRIAL = 'on-trial';
/** The version that did not stay up: not installed again. */
export const FAILED = 'failed-version';
const REPLACED = 'another app was installed here: this supervisor ends';

/** How long a put back is tried: something may hold a file for a moment. */
const PUT_BACK_FOR = 10_000;

/** Every file of `previous` (beside the app) in place of the installed ones: all of them or none. Each is copied beside
 *  the old one first and then swapped in by renaming, the program first; a swap that fails is undone. */
function swapIn(dir: string, files: string[]): void {
  for (const f of files) copyFileSync(join(dir, 'previous', f), join(dir, `${f}.back`));
  const done: { f: string; had: boolean }[] = [];
  try {
    for (const f of files) {
      const had = existsSync(join(dir, f));
      if (had) { rmSync(join(dir, `${f}.failed`), { force: true }); renameSync(join(dir, f), join(dir, `${f}.failed`)); }
      done.push({ f, had });
      renameSync(join(dir, `${f}.back`), join(dir, f));
    }
  } catch (e) {
    for (const { f, had } of done.reverse()) if (had) renameSync(join(dir, `${f}.failed`), join(dir, f));
    throw e;
  }
  for (const f of files) try { rmSync(join(dir, `${f}.failed`), { force: true }); } catch { /* still running: next time */ }
}

/** The version before back over the one on trial. The version is noted as failed either way. */
async function putBack(app: string, home: string, forMs: number): Promise<boolean> {
  const dir = dirname(app), name = basename(app);
  let files: string[];
  try { files = readdirSync(join(dir, 'previous')).sort((a, b) => Number(b === name) - Number(a === name)); } catch { return false; }
  if (!files.length) return false;
  let version = '';
  try { version = readFileSync(join(home, ON_TRIAL), 'utf8').trim(); } catch { /* gone */ }
  try { writeFileSync(join(home, FAILED), version); } catch (e) { log('supervise', `could not note the version that failed: ${(e as Error).message}`); }
  const end = Date.now() + forMs;
  for (;;) {
    try { swapIn(dir, files); break; } catch (e) {
      if (Date.now() >= end) { log('supervise', `could not put the version before back: ${(e as Error).message}`); return false; }
      await new Promise((r) => setTimeout(r, 500));
    }
  }
  rmSync(join(home, ON_TRIAL), { force: true });
  log('supervise', `version ${version} did not stay up: the one before is back`);
  return true;
}

/** The installed file, as far as telling whether it was replaced goes. */
function stamp(app: string): string {
  try { const s = statSync(app); return `${s.size} ${s.mtimeMs}`; } catch { return ''; }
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
    // a guarded rigctld is reached through the app only, so since it died nothing can unkey: the key comes off now,
    // noted or not, at the hidden address and at the port the note names (one of the two may be stale)
    for (const t of unkeyTargets(home)) await unkey(t.port, t.host);
    const ran = Date.now() - began;
    log('supervise', `the station app ended (${how}) after ${Math.round(ran / 1000)} s`);
    if (ran >= rules.steady) crashes = 0;
    else if (existsSync(join(home, ON_TRIAL)) && ++onTrialCrashes >= 2 && await putBack(app, home, rules.putBackFor ?? PUT_BACK_FOR)) { crashes = 0; putBackNow = true; }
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
