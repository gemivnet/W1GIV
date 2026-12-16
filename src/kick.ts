// After a QSO is logged, changed, deleted or put back: QRZ and Club Log each get it within a minute (their own 30 s
// timers, restarted by every change, so an evening of FT8 goes up in a few runs instead of one per QSO).
import type { Config } from './config.js';
import type { Log } from './db.js';
import { kickClublog } from './clublog/sync.js';
import { kickQrz } from './qrzlog/sync.js';

export function kickUploads(cfg: Config, log: Log, delayMs?: number): void {
  kickQrz(cfg, log, delayMs);
  kickClublog(cfg, log, delayMs);
}
