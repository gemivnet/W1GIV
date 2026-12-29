// One station app per home folder, whichever app it is: the Rust app locks run.lock (flock on Linux, LockFileEx on
// Windows), and two apps would both drive the radio. Node has no file locks, so a small program holds it for us: it
// takes the lock, says so, and waits on its stdin, which closes (and the lock with it) when this app ends however it
// ends.
import { spawn, type ChildProcess } from 'node:child_process';
import { join } from 'node:path';

export interface RunLock { release(): void }

/** How long a holder that is just ending gets to let go (an installer stops one app and starts the next at once). */
const WAIT_S = 5;
const TAKEN = 75;

const POWERSHELL = `$ErrorActionPreference = 'Stop'
$f = [IO.File]::Open($env:W1GIV_RUN_LOCK, 'OpenOrCreate', 'ReadWrite', 'ReadWrite')
$end = (Get-Date).AddSeconds(${WAIT_S})
while ($true) { try { $f.Lock(0, [Int64]::MaxValue); break } catch { if ((Get-Date) -gt $end) { exit ${TAKEN} }; Start-Sleep -Milliseconds 250 } }
[Console]::Out.WriteLine('held')
[Console]::Out.Flush()
[void][Console]::In.ReadToEnd()`;

/** The lock, or null when another app holds it. Where it cannot be asked for at all the app runs, as the Rust one does. */
export function lockRun(home: string, warn: (text: string) => void): Promise<RunLock | null> {
  const file = join(home, 'run.lock');
  let c: ChildProcess;
  if (process.platform === 'win32') {
    c = spawn('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', POWERSHELL], { stdio: ['pipe', 'pipe', 'ignore'], windowsHide: true, env: { ...process.env, W1GIV_RUN_LOCK: file } });
  } else {
    // detached: a Ctrl-C meant for the app must not free the lock while the app is still unkeying
    c = spawn('flock', ['-w', String(WAIT_S), '-E', String(TAKEN), file, 'sh', '-c', 'echo held; exec cat >/dev/null'], { stdio: ['pipe', 'pipe', 'ignore'], detached: true });
  }
  return new Promise((resolve) => {
    let done = false;
    const release = () => { c.stdin?.end(); };
    const finish = (lock: RunLock | null, why?: string) => {
      if (done) return;
      done = true;
      clearTimeout(t);
      if (why) warn(`the run lock could not be asked for (${why}): make sure no other station app runs`);
      // the holder never keeps this app running
      c.unref(); (c.stdout as unknown as { unref?: () => void })?.unref?.(); (c.stdin as unknown as { unref?: () => void })?.unref?.();
      resolve(lock);
    };
    const t = setTimeout(() => finish({ release }, 'no answer'), 30_000);
    c.stdin?.on('error', () => { /* it has ended */ });
    c.stdout?.once('data', () => finish({ release }));
    c.on('error', (e) => finish({ release }, e.message));
    c.on('exit', (code) => finish(code === TAKEN ? null : { release }, code === TAKEN ? undefined : `exit ${code}`));
  });
}
