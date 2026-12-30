// After a QSO is logged, changed, deleted or put back: QRZ and Club Log each get it within a minute (their own 30 s
// timers, restarted by every change, so an evening of FT8 goes up in a few runs instead of one per QSO).
import type { Config } from './config.js';
import type { Log } from './db.js';
import { kickClublog } from './clublog/sync.js';
import { kickQrz } from './qrzlog/sync.js';
import { rustInternal, rustOwns } from './owns.js';
import { secretFetch } from './net.js';

/** Start the timers here (what the Rust server's own internal route asks for as well). */
export function kickUploadsHere(cfg: Config, log: Log, delayMs?: number): void {
  kickQrz(cfg, log, delayMs);
  kickClublog(cfg, log, delayMs);
}

/** A change: here, or with the Rust server when it owns the sync (it passes this on to the internal route). */
export function kickUploads(cfg: Config, log: Log, delayMs?: number): void {
  const r = rustOwns('sync') ? rustInternal() : null;
  if (!r) return kickUploadsHere(cfg, log, delayMs);
  const path = `/api/internal/kick-uploads${delayMs === undefined ? '' : `?delay=${delayMs}`}`;
  void hand(r, path).then((ok) => {
    if (ok) return;
    if (!rustOwns('services')) kickUploadsHere(cfg, log, delayMs); else tryAgain('kick-uploads', r, path);
  });
}

/** Ask the Rust server; false when it does not answer, or answers with anything but ok. */
const hand = (r: { url: string; token: string }, path: string): Promise<boolean> =>
  secretFetch(`${r.url}${path}`, { method: 'POST', headers: { 'x-w1giv-internal': r.token }, signal: AbortSignal.timeout(5000) }).then((res) => res.ok, () => false);

/** One timer per kind of request, until the Rust server takes it (W1GIV_KICK_RETRY_MS: 30 s). */
const waiting = new Map<string, NodeJS.Timeout>();
function tryAgain(kind: string, r: { url: string; token: string }, path: string): void {
  if (waiting.has(kind)) return;
  const t = setTimeout(() => {
    waiting.delete(kind);
    void hand(r, path).then((ok) => { if (!ok) tryAgain(kind, r, path); });
  }, Number(process.env.W1GIV_KICK_RETRY_MS) || 30_000);
  t.unref();
  waiting.set(kind, t);
}

/**
 * Ask the Rust server, which owns the sync, to run one now (a certificate was just installed). False when it does not
 * own it; when it does, it is asked until it takes it, and the sync never runs here.
 */
export function requestRustSync(): Promise<boolean> {
  const r = rustOwns('sync') ? rustInternal() : null;
  if (!r) return Promise.resolve(false);
  return hand(r, '/api/internal/run-sync').then((ok) => { if (!ok) tryAgain('run-sync', r, '/api/internal/run-sync'); return true; });
}
