// Which parts of W1GIV the Rust server runs instead of this one: W1GIV_RUST_OWNS, a comma list of units.
//
//   sync      the LoTW sync (pull, upload, confirm pull, stuck check), its nightly schedule with the catch-up and
//             retries, and the certificate inbox watcher. This server then starts none of them, and what it would start
//             after a change (kickUploads) goes to the Rust server's own internal route instead. One thing still runs
//             here: a sync by hand (POST /api/sync) that the Rust server passes on, as it does while it holds the sync
//             back because the two lists differ. It takes the same lock, so it never runs beside another one.
//   services  the QRZ, Club Log, HamQTH and World Radio League syncs, their kicks and timers and their run routes. Only
//             together with sync (the Rust nightly run calls them where this server's syncRest would). This server then
//             never starts them itself, not even when a hand-over to the Rust server fails.
//   solar     the N0NBH solar fetch loop and its in-memory copy, and GET /api/solar. This server then does not start the
//             loop; its /api/health reads the Rust server's copy from the log (solar_cache, state solar.error).
//   lookup    the QRZ XML session. This server's lookupCall then asks QRZ through the Rust server
//             (POST /api/internal/qrz-lookup), never itself, so the two together hold one session.
//   psk       the PSK Reporter polling loop and live MQTT feed with their in-memory state, and GET /api/psk. This
//             server then starts neither (it still adds the columns an older log lacks).
//   radio     everything that reaches a radio: rigctld and the watchers, set and read, morse, tuning, the scanner, the
//             noise scans, the satellite tracker, memory writes, the NanoVNA, and the WSJT-X link. This server then opens
//             no rigctld connection and no WSJT-X socket, and starts no scan or tracking. The Rust server runs all of it,
//             SSTV and the station app's routes included. Off unless named.
//   sats      the CelesTrak and SatNOGS fetch loop, and the computed satellite passes. This server then does not start
//             the loop; it notices new elements in the log (sats_meta) for its own Doppler tracker and SSTV page.
//   spots     the DX cluster and Reverse Beacon Network logins, the POTA poll, the spot buffer, and the routes made from
//             it (/api/spots and the rest, the live station's /api/awards/detail, the contest band map, the "Spot me"
//             button). This server then opens none of the three connections (two logins with one callsign throw each
//             other off) and copies the spots from the Rust server every few seconds (GET /api/internal/spots) for what
//             it still does with them (WSJT-X decodes, /api/health).
//
// The Rust server reads the same variable and refuses to start when it does not match this server's (it asks
// GET /api/internal/owns); this server does the same when the Rust server answers at W1GIV_RUST_URL at its start.
import { readJson, secretFetch, SMALL } from './net.js';

export const UNITS = ['lookup', 'psk', 'radio', 'sats', 'services', 'solar', 'spots', 'sync'] as const;
export type Unit = (typeof UNITS)[number];

/** The units named in W1GIV_RUST_OWNS, sorted; throws on a name that is not a unit. */
export function ownedUnits(env: NodeJS.ProcessEnv = process.env): Unit[] {
  const names = (env.W1GIV_RUST_OWNS ?? '').split(',').map((s) => s.trim().toLowerCase()).filter(Boolean);
  const bad = names.filter((n) => !(UNITS as readonly string[]).includes(n));
  if (bad.length) throw new Error(`W1GIV_RUST_OWNS names ${bad.join(', ')}: the units are ${UNITS.join(', ')}`);
  const units = [...new Set(names)].sort() as Unit[];
  if (units.includes('services') && !units.includes('sync')) throw new Error('W1GIV_RUST_OWNS names services without sync: the services follow the LoTW sync, so they need it');
  return units;
}

export const rustOwns = (unit: Unit, env: NodeJS.ProcessEnv = process.env): boolean => ownedUnits(env).includes(unit);

/** Where the Rust server listens for what this one hands over (loopback), and the token both share. */
export function rustInternal(env: NodeJS.ProcessEnv = process.env): { url: string; token: string } | null {
  const url = env.W1GIV_RUST_URL?.replace(/\/+$/, ''), token = env.W1GIV_INTERNAL_TOKEN;
  return url && token ? { url, token } : null;
}

/** What the Rust server says it runs: the list, the status it refused with, or null when it does not answer. */
async function theirList(r: { url: string; token: string }, fetchImpl: typeof fetch): Promise<string[] | number | null> {
  try {
    const res = await secretFetch(`${r.url}/api/internal/owns`, { headers: { 'x-w1giv-internal': r.token }, signal: AbortSignal.timeout(3000) }, fetchImpl);
    if (res.status >= 400 && res.status < 500) return res.status;
    if (!res.ok) return null;
    const owns = ((await readJson(res, SMALL)) as { owns?: unknown }).owns;
    return Array.isArray(owns) && owns.every((u) => typeof u === 'string') ? owns : null;
  } catch { return null; } // not up yet, or cut off
}

/** At start: stop when the Rust server (if it answers) owns other units than this one is told it does. */
export async function checkOwnsAgree(env: NodeJS.ProcessEnv = process.env, fetchImpl: typeof fetch = fetch): Promise<void> {
  const mine = ownedUnits(env).join(',');
  const r = rustInternal(env);
  if (!r) {
    if (mine) throw new Error('W1GIV_RUST_OWNS is set, so W1GIV_RUST_URL and W1GIV_INTERNAL_TOKEN must be too');
    return;
  }
  // only a list that differs stops the start: a refusal or silence is shown and asked again (watchOwns)
  const theirs = await theirList(r, fetchImpl);
  if (Array.isArray(theirs) && theirs.join(',') !== mine) throw new Error(`W1GIV_RUST_OWNS disagrees: this server has "${mine}", the Rust server "${theirs.join(',')}"`);
}

/** What is wrong between this server and the Rust one, in words for the log and /api/health; null when nothing is. */
export function ownsVerdict(mine: string[], theirs: string[] | number | null): string | null {
  const list = mine.join(', ');
  if (typeof theirs === 'number') return `the Rust server refuses this server's token (HTTP ${theirs}): ${list} may run nowhere. Give both the same W1GIV_INTERNAL_TOKEN`;
  if (!theirs) return `the Rust server does not answer: ${list} run nowhere until it does`;
  const nobody = mine.filter((u) => !theirs.includes(u)), both = theirs.filter((u) => !mine.includes(u));
  const said = [nobody.length ? `${nobody.join(', ')} run nowhere (left to the Rust server, which is not set to run them)` : '', both.length ? `${both.join(', ')} are named for the Rust server but run here too` : ''].filter(Boolean);
  return said.length ? `W1GIV_RUST_OWNS differs between the two servers: ${said.join('; ')}` : null;
}

let problem: string | null = null;
/** The latest verdict of watchOwns. */
export const ownsProblem = (): string | null => problem;

/**
 * When this server leaves units to the Rust one, ask it again every minute (W1GIV_OWNS_CHECK_MS): a unit that runs
 * nowhere must be seen, and the notice goes when the two agree again. Without W1GIV_RUST_OWNS this does nothing.
 */
export function watchOwns(env: NodeJS.ProcessEnv = process.env, fetchImpl: typeof fetch = fetch): () => void {
  const mine = ownedUnits(env), r = rustInternal(env);
  problem = null;
  if (!mine.length || !r) return () => {};
  const every = Number(env.W1GIV_OWNS_CHECK_MS) || 60_000;
  let timer: NodeJS.Timeout, stopped = false;
  const ask = async () => {
    const now = ownsVerdict(mine, await theirList(r, fetchImpl));
    if (stopped) return;
    if (now !== problem) console.log(now ?? 'the Rust server and this one agree on what each runs');
    problem = now;
    timer = setTimeout(ask, every);
    timer.unref();
  };
  timer = setTimeout(ask, Math.min(every, 5_000));
  timer.unref();
  return () => { stopped = true; clearTimeout(timer); };
}
