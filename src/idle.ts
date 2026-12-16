// Whether the station is idle: nothing is set to transmit now and nothing went out in the last 30 minutes. A server
// restart from the page and a station-app update both wait for this, so neither can cut into a contact.
import type { Log } from './db.js';
import { hubs } from './features/wsjtx.js';
import { clock } from './extras.js';

export const IDLE_AFTER_MS = 30 * 60_000;

export interface Idle { idle: boolean; reason: string; lastTx: string | null }

export function stationIdle(log: Log, now = clock().getTime()): Idle {
  const hub = hubs.get(log);
  const live = hub ? [...hub.instances.values()].filter((i) => now - Date.parse(i.lastSeen) < 20_000 && i.status) : [];
  if (live.some((i) => i.status!.transmitting)) return { idle: false, reason: 'WSJT-X is transmitting', lastTx: new Date(now).toISOString() };
  if (live.some((i) => i.status!.txEnabled)) return { idle: false, reason: 'WSJT-X has Enable Tx on', lastTx: null };
  let end: number | null = null;
  try { end = (log.db.prepare('SELECT MAX(end) m FROM perf_tx').get() as { m: number | null }).m; } catch { end = null; }
  const lastTx = end ? new Date(end).toISOString() : null;
  if (end && now - end < IDLE_AFTER_MS) return { idle: false, reason: `transmitted ${Math.round((now - end) / 60_000)} min ago`, lastTx };
  return { idle: true, reason: end ? `nothing transmitted for ${Math.round((now - end) / 60_000)} min` : 'nothing transmitted yet', lastTx };
}
