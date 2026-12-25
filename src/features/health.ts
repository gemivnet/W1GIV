// GET /api/health: every outside feed's last success, judged against how often it should succeed. A feed is "stale"
// when it has not worked within its maximum age (counted from server start when it never has), so one failed fetch
// is not an outage. `summary` is "ok" or "stale: <feeds>" for any feed that alerts: Uptime Kuma 152 checks it. The nightly LoTW
// sync has its own push monitor and the contest calendar is only fetched when a page asks, so those two are
// reported but never alert.
import { existsSync, readdirSync } from 'node:fs';
import type { Config } from '../config.js';
import type { Log } from '../db.js';
import { clock, contestsHealth } from '../extras.js';
import { ownsProblem } from '../owns.js';
import { ctyInfo } from './dxcc.js';
import { sourceState } from './nets.js';
import { satsStatus } from './sats.js';
import { solarHealth } from './solar.js';
import { spotSources } from './spots.js';
import { hubFor } from './wsjtx.js';
import { writeProblem } from '../dbsafe.js';
import { unloggedCount } from './unlogged.js';
import { Reply, type Feature } from './types.js';

export interface FeedHealth {
  id: string; label: string; enabled: boolean;
  /** Last success, ISO; null if never since the data began. */
  okAt: string | null; error: string | null;
  /** Hours it may go without a success; null when age does not matter. */
  maxAgeH: number | null; alert: boolean; stale: boolean;
}

const STARTED = Date.now();

export function feeds(cfg: Config, log: Log, now = clock().getTime()): FeedHealth[] {
  const out: FeedHealth[] = [];
  const add = (f: Omit<FeedHealth, 'stale'> & { down?: boolean }) => {
    const since = f.okAt ? Date.parse(f.okAt) : null;
    // never worked: allow the server its first maxAge to get going
    const base = since ?? STARTED;
    const stale = f.enabled && (f.down === true || (f.maxAgeH !== null && now - base > f.maxAgeH * 3600_000));
    const { down: _d, ...rest } = f;
    out.push({ ...rest, stale });
  };
  const env = process.env;

  // the log itself: a full disk, or QSOs from WSJT-X still waiting to get in
  const problem = writeProblem(log), waiting = unloggedCount(log);
  add({ id: 'log', label: 'Log can be written', enabled: true, okAt: problem ? null : clock().toISOString(), error: problem ?? (waiting ? `${waiting} QSO${waiting === 1 ? '' : 's'} waiting to be saved` : null), maxAgeH: null, alert: true, down: !!problem || waiting > 0 });

  const last = log.getState('sync.last');
  const sync = last ? JSON.parse(last) as { finished?: string; ok?: boolean; error?: string } : null;
  add({ id: 'lotw', label: 'LoTW sync', enabled: !!cfg.lotw?.username, okAt: sync?.ok ? sync.finished ?? null : null, error: sync && !sync.ok ? sync.error ?? 'last sync failed' : null, maxAgeH: 30, alert: false });

  // QRZ Logbook runs after the nightly LoTW sync; reported, never alerting (like LoTW)
  const qrzLast = log.getState('qrz.last');
  const qrz = qrzLast ? JSON.parse(qrzLast) as { finished?: string; ok?: boolean; books?: { station: string; error?: string }[] } : null;
  const qrzErr = qrz && !qrz.ok ? qrz.books?.filter((b) => b.error).map((b) => `${b.station}: ${b.error}`).join('; ') || 'last run failed' : null;
  add({ id: 'qrz', label: 'QRZ Logbook sync', enabled: Object.keys(cfg.qrzLogbooks ?? {}).length > 0, okAt: qrz?.ok ? qrz.finished ?? null : null, error: qrzErr, maxAgeH: 30, alert: false });
  // Club Log runs after QRZ; reported, never alerting
  const clLast = log.getState('clublog.last');
  const cl = clLast ? JSON.parse(clLast) as { finished?: string; ok?: boolean; error?: string } : null;
  add({ id: 'clublog', label: 'Club Log sync', enabled: !!cfg.clublogToken, okAt: cl?.ok ? cl.finished ?? null : null, error: cl && !cl.ok ? cl.error ?? 'last run failed' : null, maxAgeH: 30, alert: false });

  // HamQTH runs after Club Log; reported, never alerting
  const hqLast = log.getState('hamqth.last');
  const hq = hqLast ? JSON.parse(hqLast) as { finished?: string; ok?: boolean; error?: string } : null;
  add({ id: 'hamqth', label: 'HamQTH sync', enabled: !!cfg.hamqth, okAt: hq?.ok ? hq.finished ?? null : null, error: hq && !hq.ok ? hq.error ?? 'last run failed' : null, maxAgeH: 30, alert: false });
  const wrlLast = log.getState('wrl.last');
  const wrl = wrlLast ? JSON.parse(wrlLast) as { finished?: string; ok?: boolean; error?: string } : null;
  add({ id: 'wrl', label: 'World Radio League sync', enabled: !!cfg.wrlKey, okAt: wrl?.ok ? wrl.finished ?? null : null, error: wrl && !wrl.ok ? wrl.error ?? 'last run failed' : null, maxAgeH: 30, alert: false });

  const sol = solarHealth(log);
  add({ id: 'solar', label: 'Solar (HamQSL)', enabled: true, okAt: sol.okAt, error: sol.error, maxAgeH: 4, alert: true });

  const sp = spotSources();
  // okAt is the last parsed spot line (cluster, RBN) or successful poll (POTA, every 90 s; an empty list still counts)
  add({ id: 'cluster', label: 'DX cluster', enabled: sp.cluster.enabled, okAt: sp.cluster.okAt ?? null, error: sp.cluster.connected ? null : sp.cluster.lastError ?? 'not connected', maxAgeH: 1, alert: true });
  add({ id: 'rbn', label: 'Reverse Beacon Network', enabled: sp.rbn.enabled, okAt: sp.rbn.okAt ?? null, error: sp.rbn.connected ? null : sp.rbn.lastError ?? 'not connected', maxAgeH: 1, alert: true });
  add({ id: 'pota', label: 'POTA spots', enabled: sp.pota.enabled, okAt: sp.pota.okAt ?? null, error: sp.pota.lastError, maxAgeH: 1, alert: true });

  const sats = satsStatus(log);
  add({ id: 'tle', label: 'Satellite elements (CelesTrak)', enabled: true, okAt: sats.tleUpdated, error: sats.tleError, maxAgeH: 48, alert: true });
  add({ id: 'satnogs', label: 'Satellite transmitters (SatNOGS)', enabled: env.SATS_TX_URL !== 'off', okAt: sats.txUpdated, error: sats.txError, maxAgeH: 96, alert: true });

  const cty = ctyInfo(log);
  add({ id: 'cty', label: 'Country file (cty.csv)', enabled: env.W1GIV_CTY_URL?.trim() !== 'off', okAt: cty.checkedAt ?? null, error: null, maxAgeH: 8 * 24, alert: true });

  for (const [id, label] of [['directory', 'Net directory sheet'], ['hamfests', 'Hamfest sheet']] as const) {
    const s = sourceState(log, id);
    // refetched once a day, retried every 3 h after a failure (nets.ts due())
    add({ id, label, enabled: s.configured, okAt: s.okAt, error: s.error, maxAgeH: 30, alert: true });
  }

  add({ id: 'contests', label: 'Contest calendar (WA7BNM)', enabled: !env.W1GIV_CONTESTS_FILE, okAt: contestsHealth.okAt, error: contestsHealth.error, maxAgeH: null, alert: false });

  const dir = env.W1GIV_LICENSES_DIR?.trim();
  let licenses = false;
  try { licenses = !!dir && existsSync(dir) && readdirSync(dir).length > 0; } catch { /* unreadable */ }
  add({ id: 'licenses', label: 'FCC license build', enabled: !!dir, okAt: licenses ? clock().toISOString() : null, error: licenses ? null : 'the license folder is missing or empty', maxAgeH: null, alert: true, down: !licenses });

  const w = env.W1GIV_WSJTX_PORT === 'off' || env.W1GIV_WSJTX_PORT === '0' ? null : hubFor(log, cfg).listening;
  add({ id: 'wsjtx', label: 'WSJT-X UDP listener', enabled: !!w, okAt: w && !w.error && w.port ? clock().toISOString() : null, error: w?.error ?? null, maxAgeH: null, alert: true, down: !!w?.error });

  // W1GIV_RUST_OWNS: this server's view (watchOwns) and the Rust server's (it leaves it in the log while it lasts).
  // Without the variables there is neither, and no entry
  const here = ownsProblem(), rust = rustOwnsNotice(log);
  if (here || rust) add({ id: 'units', label: 'Which server runs what', enabled: true, okAt: null, error: [here, rust?.error].filter(Boolean).join('. '), maxAgeH: null, alert: !!here || rust!.alert !== false, down: true });

  return out;
}

/** The Rust server's notice (state `owns.rust`), which it renews while the trouble lasts. */
function rustOwnsNotice(log: Log): { error: string; alert?: boolean } | null {
  try {
    const n = JSON.parse(log.getState('owns.rust') ?? 'null') as { at: string; error: string; alert?: boolean } | null;
    return n && Date.now() - Date.parse(n.at) < 3 * 60_000 ? n : null;
  } catch { return null; }
}

export const health: Feature = {
  name: 'health',
  routes: [{
    method: 'GET', path: '/api/health', handle: ({ cfg, log, url }) => {
      const list = feeds(cfg, log);
      const bad = list.filter((f) => f.alert && f.stale);
      // Kuma 152 is a JSON query on `summary`: its alert then quotes the value, which names the stale feeds.
      // ?strict=1 answers 503 instead, for checks that only look at the status code.
      const summary = bad.length ? `stale: ${bad.map((f) => f.id).join(', ')}` : 'ok';
      const body = { ok: bad.length === 0, summary, checkedAt: clock().toISOString(), stale: bad.map((f) => f.id), feeds: list };
      return bad.length && url.searchParams.get('strict') === '1' ? new Reply(503, body) : body;
    },
  }],
};
