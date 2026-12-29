// The station app's log: one line per event, to stdout and to station.log in its home folder (kept to about 3 x 2 MB).
// Only changes are written (a job that keeps failing the same way logs once), so the file says what happened.
import { appendFileSync, existsSync, renameSync, statSync } from 'node:fs';
import { join } from 'node:path';

let file: string | null = null;
const last = new Map<string, string>();
const MAX = 2 * 1024 * 1024;

export function logTo(dir: string): void { file = join(dir, 'station.log'); }

function rotate(f: string): void {
  try {
    if (!existsSync(f) || statSync(f).size < MAX) return;
    if (existsSync(`${f}.2`)) renameSync(`${f}.2`, `${f}.3`);
    if (existsSync(`${f}.1`)) renameSync(`${f}.1`, `${f}.2`);
    renameSync(f, `${f}.1`);
  } catch { /* another process rotated it */ }
}

export function log(topic: string, text: string): void {
  const line = `${new Date().toISOString()} ${topic}: ${text}`;
  process.stdout.write(`${line}\n`);
  if (!file) return;
  rotate(file);
  try { appendFileSync(file, `${line}\n`); } catch { /* the folder went away: stdout still has it */ }
}

/** The next logChange on this topic is written whatever it says. */
export function forget(topic: string): void { last.delete(topic); }

/** Log only when what a topic says changes. */
export function logChange(topic: string, text: string): void {
  if (last.get(topic) === text) return;
  last.set(topic, text);
  log(topic, text);
}
