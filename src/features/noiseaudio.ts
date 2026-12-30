// The radio's receive audio as a second noise meter, beside the S-meter. The PC helper (the station app, station/)
// listens to the radio's USB audio next to WSJT-X and sends, for every 50 ms, the median power of the spectrum between
// 300 and 2700 Hz (signals fill only a few of those bins, so the median is the noise under them), the RMS and the peak,
// in dB of full scale. The S-meter moves in steps of about 6 dB and shows nothing below S0; the audio is finer and keeps
// going lower, but the radio's AGC (the IC-7100 has no off) levels it once the noise is loud. Each covers the other.
import type { Log } from '../db.js';
import { clock } from '../extras.js';

/** One 50 ms block, on the server's clock: `t` its start, `med` the spectrum median, `rms` and `peak` in dBFS. */
export interface Block { t: number; med: number; rms: number; peak: number; tx: boolean }

const KEEP_MS = 15 * 60_000, BLOCK_MS = 50, LIVE_MS = 10_000, STOPPED_MS = 30_000;
/** A block dated further ahead than this would never age out; 15 minutes of blocks is 18,000. */
const AHEAD_MS = 5_000, MAX_BLOCKS = 20_000;
interface Store { blocks: Block[]; offsets: { at: number; off: number }[]; lastPost: number; postingSince: number; lastBlocks: number; device: string; error: string | null; listeners: Set<() => void> }
const stores = new WeakMap<Log, Store>();
function store(log: Log): Store {
  let s = stores.get(log);
  if (!s) stores.set(log, s = { blocks: [], offsets: [], lastPost: -Infinity, postingSince: -Infinity, lastBlocks: -Infinity, device: '', error: null, listeners: new Set() });
  return s;
}

/**
 * A batch from the helper. Its times are on the PC's clock; the PC to server offset is the smallest (received - sent)
 * of the last minute, so the network delay drops out. `tx`: WSJT-X was transmitting when the batch arrived.
 */
export function ingest(log: Log, body: { sent?: unknown; blocks?: unknown; device?: unknown; error?: unknown }, tx = false, now = clock().getTime()): number {
  const s = store(log), sent = Number(body.sent);
  if (now - s.lastPost >= LIVE_MS) s.postingSince = now; // sending again after a pause (radio off, app restarted)
  s.lastPost = now;
  s.device = typeof body.device === 'string' ? body.device.slice(0, 80) : s.device;
  s.error = typeof body.error === 'string' && body.error ? body.error.slice(0, 200) : null;
  if (Number.isFinite(sent)) {
    s.offsets.push({ at: now, off: now - sent });
    s.offsets = s.offsets.filter((o) => now - o.at <= 60_000);
  }
  const off = s.offsets.length ? Math.min(...s.offsets.map((o) => o.off)) : 0;
  let n = 0;
  for (const b of Array.isArray(body.blocks) ? body.blocks.slice(0, 400) : []) {
    if (!Array.isArray(b) || b.length < 4) continue;
    const [t, med, rms, peak] = b.map(Number) as [number, number, number, number];
    if (![t, med, rms, peak].every(Number.isFinite)) continue;
    // judged on the server's clock, so a station computer set wrong loses nothing
    if (t + off > now + AHEAD_MS || t + off < now - KEEP_MS) continue;
    s.blocks.push({ t: t + off, med, rms, peak, tx });
    n++;
  }
  if (n) {
    s.lastBlocks = now;
    s.blocks.sort((a, b) => a.t - b.t);
    const cut = now - KEEP_MS;
    if (s.blocks[0]!.t < cut) s.blocks = s.blocks.filter((b) => b.t >= cut);
    if (s.blocks.length > MAX_BLOCKS) s.blocks.splice(0, s.blocks.length - MAX_BLOCKS);
    for (const f of s.listeners) f();
  }
  return n;
}

/** Called after each batch (the scan fills in its steps' audio as it arrives). */
export function onAudio(log: Log, f: () => void): () => void {
  const s = store(log);
  s.listeners.add(f);
  return () => s.listeners.delete(f);
}

/** The newest block's end, or -Infinity: windows ending before it are complete. */
export function audioUpTo(log: Log): number {
  const b = store(log).blocks;
  return b.length ? b[b.length - 1]!.t + BLOCK_MS : -Infinity;
}

const median = (xs: number[]) => { const s = [...xs].sort((a, b) => a - b); return s.length ? s[Math.floor((s.length - 1) / 2)]! : null; };

/** The audio noise over a window of the server's clock: the median of its blocks' spectrum medians (null: none). */
export function audioIn(log: Log, from: number, to: number): { db: number; n: number; clipped: boolean } | null {
  const xs = store(log).blocks.filter((b) => b.t >= from && b.t + BLOCK_MS <= to && !b.tx);
  if (!xs.length) return null;
  return { db: Math.round(median(xs.map((b) => b.med))! * 10) / 10, n: xs.length, clipped: xs.some((b) => b.peak > -0.5) };
}

/** For the page: is the helper sending, and the last `minutes` as one value a second. */
export function audioLive(log: Log, minutes = 10, now = clock().getTime()) {
  const s = store(log), since = now - minutes * 60_000;
  const by = new Map<number, Block[]>();
  for (const b of s.blocks) if (b.t >= since) { const k = Math.floor(b.t / 1000), l = by.get(k); if (l) l.push(b); else by.set(k, [b]); }
  const series = [...by.entries()].map(([k, bs]) => ({ t: k * 1000, db: Math.round(median(bs.map((b) => b.med))! * 10) / 10, tx: bs.some((b) => b.tx), clipped: bs.some((b) => b.peak > -0.5) }));
  const recent = series.filter((p) => !p.tx && p.t >= now - 5_000);
  return {
    helper: now - s.lastPost < LIVE_MS ? (s.error ? 'error' : 'live') : s.lastPost > 0 ? 'silent' : 'never',
    device: s.device || null, error: s.error, lastAt: Number.isFinite(s.lastPost) ? new Date(s.lastPost).toISOString() : null,
    now: recent.length ? median(recent.map((p) => p.db)) : null, series,
  };
}

/**
 * Seconds the station app has kept sending with no audio in its batches and no error (null: audio is coming, the app
 * is not sending, it says why, or under 30 s). The app reopens its input every 30 s while it gets nothing, so this
 * means the radio's sound card itself has stopped, not one program's stream: 2026-12-17 the IC-7100's USB audio went
 * silent mid-transmission, a fresh WSJT-X heard nothing either, and only a reset of the USB device brought it back.
 */
export function audioStoppedS(log: Log, now = clock().getTime()): number | null {
  const s = store(log);
  if (now - s.lastPost >= LIVE_MS || s.error) return null;
  const since = Math.max(s.lastBlocks, s.postingSince);
  return now - since >= STOPPED_MS ? Math.round((now - since) / 1000) : null;
}

/** Tests and the simulator: forget everything. */
export function resetAudio(log: Log): void { stores.delete(log); }
