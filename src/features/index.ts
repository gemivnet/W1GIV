// Every feature module. Add a new one here; server.ts mounts their routes, db schema and background work.
import type { Feature } from './types.js';
import { lookup } from './lookup.js';
import { solar } from './solar.js';
import { spots } from './spots.js';
import { sats } from './sats.js';
import { nets } from './nets.js';
import { rigs } from './rigs.js';
import { dxcc } from './dxcc.js';
import { reminders } from './reminders.js';
import { contest } from './contest.js';
import { qsl } from './qsl.js';
import { profiles } from './profiles.js';
import { scanner } from './scanner.js';
import { dopplerTrack } from './doppler.js';
import { radioMemories } from './radio-memories.js';
import { wsjtx } from './wsjtx.js';
import { pskUpload } from './pskupload.js';
import { health } from './health.js';
import { psk } from './psk.js';
import { perf } from './perf.js';
import { tuneFeature } from './tune.js';
import { vna } from './vna/index.js';
import { logEntry } from './logentry.js';
import { boost } from './boost.js';
import { grids } from './grids.js';
import { digital } from './digital/index.js';
import { noise } from './noise.js';
import { maps } from './maps.js';
import { part97 } from './part97.js';
import { setup } from './setup.js';
import { station } from './station.js';
import { sstv } from './sstv/index.js';

export const FEATURES: Feature[] = [lookup, solar, spots, sats, nets, rigs, dxcc, reminders, contest, qsl, profiles, scanner, dopplerTrack, radioMemories, wsjtx, pskUpload, health, psk, tuneFeature, perf, vna, logEntry, digital, boost, grids, noise, maps, part97, setup, station, sstv];

/** Create every feature's tables (idempotent). Called wherever a Log is opened for real use. */
export function applySchemas(log: import('../db.js').Log): void {
  for (const f of FEATURES) if (f.schema) log.db.exec(f.schema);
}

/** Start every feature's background work (feeds, polling) for `w1giv serve`. */
export function startFeatures(cfg: import('../config.js').Config, log: import('../db.js').Log): () => void {
  const stops = FEATURES.map((f) => f.start?.(cfg, log)).filter((s): s is () => void => typeof s === 'function');
  return () => stops.forEach((s) => s());
}
