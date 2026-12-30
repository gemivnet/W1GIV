// The unkey watch: a small process of its own that the station app beats to about every second, from its own event
// loop, down a pipe. When the pipe closes (the app ended) or falls silent (the app hangs) it unkeys straight at
// rigctld until the radio reads back on receive, and a hung app is ended so that it gets started again. With the app
// gone or stuck, so is the guard: nothing else reaches rigctld through the station's port. It runs from a copy of the
// program, so the program's own file is never held. (The Rust app's twin: watch.rs.)
import { spawn, type ChildProcess } from 'node:child_process';
import { createHash } from 'node:crypto';
import { chmodSync, constants, createReadStream, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, renameSync, rmSync, statSync } from 'node:fs';
import { copyFile } from 'node:fs/promises';
import { createConnection } from 'node:net';
import { tmpdir } from 'node:os';
import { basename, extname, join } from 'node:path';
import { readHidden, type RigAddr } from './guard.js';
import { log } from './log.js';
import { VERSION } from './version.js';

/** Silence this long is a hung app. */
export const SILENCE = 5000;
/** The silence allowed once for a step the app announced (starting an installer), only while the radio receives. */
const LONG = 60_000;
/** Ordinary beats for this long before an announced step gets the whole of it again. */
const REARM = 30_000;
const BEAT = 1000, TICK = 250;
/** A tick this late means this process did not run either (the computer slept, or was starved): no hang to tell. */
const GAP = 2000;
const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));

/** One line to the rigctld there on a connection of its own, and its first answer ('' none, null nobody there). */
export function ask(a: RigAddr, line: string, forMs = 1000, refused: string | null = null): Promise<string | null> {
  return new Promise((r) => {
    const c = createConnection({ host: a.host, port: a.port });
    let there = false;
    const end = (got: string | null) => { clearTimeout(t); c.destroy(); r(got); };
    const t = setTimeout(() => end(there ? '' : null), forMs);
    c.once('connect', () => { there = true; c.write(`${line}\n`); }).once('data', (d) => end(String(d))).once('error', (e: NodeJS.ErrnoException) => end(there ? '' : e.code === 'ECONNREFUSED' ? refused : null)).once('close', () => end(there ? '' : null));
  });
}

/** 'T 0' to the rigctld there. True when it said it took it. */
export async function unkey(port: number, host = '127.0.0.1'): Promise<boolean> {
  return (await ask({ host, port }, 'T 0'))?.startsWith('RPRT 0') ?? false;
}

/** Where a radio left keyed can be reached with the app not there: the hidden rigctld, and whatever listens on the
 *  port the app noted as keyed (a rigctld of an older version, when the hidden address is a stale one). */
export function unkeyTargets(home: string): RigAddr[] {
  const hidden = readHidden(home);
  let port = 0;
  try { port = Number(readFileSync(join(home, 'keyed'), 'utf8')); } catch { /* not keyed */ }
  return [...(hidden ? [hidden] : []), ...(Number.isInteger(port) && port > 0 && port < 65536 ? [{ host: '127.0.0.1', port }] : [])];
}

/** 'T 0', and 't' reading 0 twice after it: one taken 'T 0' proves nothing (a 'T 1' on its way may land after it, and
 *  Hamlib answers 't' from memory for half a second). 'none' when nobody is there, 'blind' when the radio took 'T 0'
 *  and answers 't' with an error. */
async function confirmed(a: RigAddr): Promise<'yes' | 'no' | 'none' | 'blind'> {
  const said = await ask(a, 'T 0');
  if (said === null) return 'none';
  if (!said.startsWith('RPRT 0')) return 'no';
  for (let i = 0; i < 2; i++) {
    await sleep(700);
    const t = (await ask(a, 't'))?.trim();
    if (t !== '0') return t?.startsWith('RPRT') ? 'blind' : 'no';
  }
  return 'yes';
}

/** Again and again until every rigctld that answers reads receive, for `forMs`. Given up when nobody is there for a
 *  minute, or after 5 rounds in a row of a radio that cannot report its PTT. */
export async function unkeyUntilReceive(home: string, forMs = 5 * 60_000): Promise<boolean> {
  const end = performance.now() + forMs;
  let wait = 200, silentSince = 0, blind = 0;
  for (;;) {
    const said = await Promise.all(unkeyTargets(home).map(confirmed));
    if (!said.length) return false;
    blind = said.includes('blind') && !said.includes('no') ? blind + 1 : 0;
    if (blind >= 5) return false;
    if (said.every((s) => s === 'none')) silentSince ||= performance.now();
    else {
      silentSince = 0;
      if (!said.includes('no') && !said.includes('blind')) return true;
    }
    if (performance.now() >= end || (silentSince && performance.now() - silentSince > 60_000)) return false;
    await sleep(wait);
    wait = Math.min(wait * 2, 2000);
  }
}

/** End the app, after making sure its number is still its own. */
function endApp(pid: number, image: string): void {
  if (process.platform === 'win32') {
    try {
      spawn('taskkill', ['/F', '/PID', String(pid), '/FI', `IMAGENAME eq ${image}`], { stdio: 'ignore', windowsHide: true }).on('error', () => {});
    } catch (e) { log('watch', `the hung app could not be ended: ${(e as Error).message}`); }
    return;
  }
  // still our parent, so the number cannot have gone to another program
  if (process.ppid === pid) try { process.kill(pid, 'SIGKILL'); } catch { /* gone by itself */ }
}

/** Whether every rigctld there is says plainly that the radio receives. With no note of a keyed radio, a port that
 *  refuses counts too: nothing runs there (the radio is off). No answer in time does not. */
async function onReceive(home: string): Promise<boolean> {
  const noted = existsSync(join(home, 'keyed'));
  // (long enough for a refusal to arrive: Windows takes 2 s to give one)
  const said = await Promise.all(unkeyTargets(home).map((a) => ask(a, 't', 3000, 'refused')));
  return said.every((t) => t?.trim() === '0' || (!noted && t === 'refused'));
}

/** What the app has said down the pipe, and whether that makes it hung. */
export class Life {
  private last: number;
  /** The first 'L' of the allowance in use, and since when only ordinary beats have come. */
  private first: number | null = null;
  private plain: number | null = null;
  private long = false;
  constructor(now: number) { this.last = now; }

  /** '.' is a sign of life. 'L' is not: it asks for the long silence, counted from the first one. */
  heard(byte: string, now: number): void {
    if (byte === 'L') { this.long = true; this.plain = null; this.first ??= now; return; }
    this.long = false;
    this.last = now;
    if (this.first === null) return;
    this.plain ??= now;
    if (now - this.plain >= REARM) this.first = this.plain = null;
  }

  /** This process did not run either: the app gets a fresh stretch to be heard in. */
  slept(now: number): void { this.last = now; if (this.first !== null) this.first = now; }

  /** `quiet`: not heard for too long. `allowed`: unless the radio says it receives, during an announced step. */
  state(now: number): 'alive' | 'quiet' | 'allowed' {
    if (now - this.last <= SILENCE) return 'alive';
    return this.long && this.first !== null && now - this.first <= LONG ? 'allowed' : 'quiet';
  }
}

/** `unkey-watch HOME PID IMAGE`. The app sends '.' about every second, and 'L' before a step that may hold it up. */
export async function unkeyWatch(home: string, pid: number, image: string, input: NodeJS.ReadableStream = process.stdin): Promise<void> {
  let tick = performance.now(), closed = false;
  const life = new Life(tick);
  const shut = () => { closed = true; };
  input.on('data', (d: Buffer | string) => { for (const byte of String(d)) life.heard(byte, performance.now()); })
    .on('end', shut).on('close', shut).on('error', shut);
  let hung = false;
  while (!closed && !hung) {
    await sleep(TICK);
    const now = performance.now();
    if (now - tick > GAP) life.slept(now);
    const state = life.state(now);
    // never with the radio transmitting, or not saying: then the short silence holds
    hung = !closed && (state === 'quiet' || (state === 'allowed' && !(await onReceive(home))));
    tick = performance.now();
  }
  // the radio first, briefly; then the hung app (its end closes what it had on the way to rigctld); then for as long as
  // it takes
  const radio = unkeyTargets(home).length > 0;
  if (hung) {
    log('watch', 'the station app stopped answering: unkeying, then ending it');
    await unkeyUntilReceive(home, 5000);
    if (pid > 1) {
      endApp(pid, image);
      log('watch', 'the hung station app was ended');
    }
  }
  const done = await unkeyUntilReceive(home);
  if (radio) log('watch', done ? 'the station app is gone: unkeyed, the radio reads receive' : 'gave up: the radio could not be confirmed on receive, check it');
}

/** Where the watch's copy goes when the station's folder will not take it. */
export function secondPlace(): string {
  if (process.platform === 'win32') return join(process.env.LOCALAPPDATA || tmpdir(), 'W1GIV Station Watch');
  return join(tmpdir(), `w1giv-station-watch-${process.getuid?.() ?? 0}`);
}

async function hash(file: string): Promise<string> {
  const h = createHash('sha256');
  for await (const part of createReadStream(file)) h.update(part as Buffer);
  return h.digest('hex');
}

async function copyInto(exe: string, dir: string): Promise<string> {
  const size = statSync(exe).size;
  const name = `w1giv-watcher-${VERSION}-${size}${extname(exe)}`, copy = join(dir, name);
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  // (the temp folder is shared: a folder another user made there is not used)
  const owner = process.getuid?.();
  if (dir === secondPlace() && owner !== undefined && (!lstatSync(dir).isDirectory() || lstatSync(dir).uid !== owner)) throw new Error('the folder is not this user\'s');
  // (a link where the copy goes is not the copy, whatever it points to)
  const there = lstatSync(copy, { throwIfNoEntry: false });
  if (!there || there.isSymbolicLink() || (await hash(copy)) !== (await hash(exe))) {
    const half = `${copy}.${process.pid}`;
    try {
      // (made new: nothing planted under that name is written through)
      await copyFile(exe, half, constants.COPYFILE_EXCL);
      chmodSync(half, 0o755);
      renameSync(half, copy);
    } catch (e) {
      rmSync(half, { force: true });
      throw e;
    }
  }
  // (one that still runs cannot be removed on Windows: another time)
  for (const f of readdirSync(dir)) if (f !== name && f.startsWith('w1giv-watcher-')) try { rmSync(join(dir, f)); } catch { /* in use */ }
  return copy;
}

/** The copy of the program the watch runs from, in the app's folder: named for the version and size, so one that an
 *  older watch still runs from is left alone. When that folder will not take it (tried for a few seconds, as a virus
 *  scanner may hold a new file) a second folder is used, and only then the program itself. */
export async function watcherCopy(exe: string, home: string, second = secondPlace(), forMs = 3000): Promise<string> {
  for (const dir of [join(home, 'watch'), second]) {
    const end = performance.now() + forMs;
    let why: string;
    do {
      try { return await copyInto(exe, dir); } catch (e) { why = (e as Error).message; }
      await sleep(500);
    } while (performance.now() < end);
    log('station', `no copy for the unkey watch in ${dir}: ${why}`);
  }
  return exe;
}

/** The watch's copy, made ahead of when it is needed. Nothing when none could be made. */
export function prepareWatcher(home: string, exe = process.execPath): Promise<string | undefined> {
  return watcherCopy(exe, home).then((copy) => (copy === exe ? undefined : copy), () => undefined);
}

export interface Watch {
  (): ChildProcess | undefined;
  /** Run a step that may hold the event loop up (not for while the radio transmits). */
  long<T>(run: () => T): T;
}

/** Starts the watch and beats to it from this process's event loop. It outlives this one: not in its process group.
 *  With a `copy` already made and checked it runs from that. Else from the program itself at once, so that it is there
 *  as soon as the guard is, and from the copy as soon as that is made and checked. One that goes while the app runs is started again, with a longer pause each time it ends
 *  at once. Nothing that goes wrong here ends the app. */
export function startUnkeyWatch(home: string, { exe = process.execPath, entry = process.argv[1] ?? '', copy: ready = undefined as string | undefined } = {}): Watch {
  // (run from its source there is a script to name; the built app is the program itself)
  const script = /\.(ts|js|mjs|cjs)$/.test(entry);
  const args = [...(script ? [...process.execArgv, entry] : []), 'unkey-watch', home, String(process.pid), basename(process.execPath)];
  let child: ChildProcess | undefined, next = 1000;
  const long = <T>(run: () => T): T => {
    child?.stdin?.write('L');
    try { return run(); } finally { child?.stdin?.write('.'); }
  };
  const again = () => {
    const pause = next;
    next = Math.min(next * 2, 30_000);
    log('watch', `the unkey watch ended: starting it again in ${pause / 1000} s`);
    setTimeout(launch, pause).unref();
  };
  /** One watch process, beaten to for as long as it runs. null: it could not be started. */
  const run = (from: string): ChildProcess | null => {
    const failed = (e: Error) => log('station', `the unkey watch did not start from ${from}: ${e.message}`);
    let c: ChildProcess;
    // (spawn throws for some failures: a program another one holds open, a virus scanner)
    try { c = spawn(from, args, { detached: true, stdio: ['pipe', 'ignore', 'ignore'], windowsHide: true }); } catch (e) { failed(e as Error); return null; }
    let over = false;
    const started = performance.now();
    const beat = setInterval(() => { c.stdin?.write('.'); }, BEAT);
    beat.unref();
    const end = () => {
      if (over) return;
      over = true;
      clearInterval(beat);
      if (child !== c) return;
      child = undefined;
      if (performance.now() - started >= 10_000) next = 1000;
      again();
    };
    c.stdin?.on('error', () => {});
    c.on('error', (e) => { failed(e); end(); });
    c.on('exit', end);
    c.unref();
    (c.stdin as unknown as { unref(): void } | null)?.unref();
    return c;
  };
  const launch = () => {
    // (a copy made before the first start is used as it is; a later start checks again)
    const made = ready;
    ready = undefined;
    const copied = made ? run(made) : null;
    if (copied) { child = copied; return; }
    const first = run(exe);
    if (!first) { again(); return; }
    child = first;
    watcherCopy(exe, home).then((copy) => {
      if (copy === exe || child !== first) return;
      const c = long(() => run(copy));
      c?.once('spawn', () => {
        if (child !== first) { c.kill('SIGKILL'); return; }
        child = c;
        // (killed, not let go: it must not take this for the app's end)
        first.kill('SIGKILL');
      });
    }).catch((e: Error) => log('station', `no copy for the unkey watch: ${e.message}`));
  };
  launch();
  return Object.assign(() => child, { long });
}
