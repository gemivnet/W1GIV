// The station app (station/ in the repo): the program on the computer beside the radio that runs rigctld and WSJT-X,
// sets the transmit audio, presses what WSJT-X's UDP link cannot, and listens for noise. Here: pairing it with this
// server, what it reports, what it should run, and the version it should update itself to.
//
//   POST   /api/station/pair-code        (page) a one-time code, valid 30 minutes
//   POST   /api/station/pair             (app)  { code, name, platform, host, version } -> { id, token }
//   POST   /api/station/beat             (app, Authorization: Bearer <token>) -> { ok }: the link check, every 15 s
//   POST   /api/station/hello            (app, Authorization: Bearer <token>) what it found and how its jobs are;
//                                        answers with its config, this server's version, an update and whether now is idle
//   GET    /api/station/agents           (page) every paired station computer
//   PUT    /api/station/agents/:id       (page) { name?, config? }
//   DELETE /api/station/agents/:id       (page) unpair: its token stops working
//
// The token proves which station computer is talking. The helper endpoints it uses besides these (HELPER_PATHS) need it
// too once a computer is paired: what they answer (press Enable Tx, a job for the analyzer) is for that computer only.
import { createHash, randomBytes, randomInt, timingSafeEqual } from 'node:crypto';
import type { Log } from '../db.js';
import type { Station } from '../config.js';
import { VERSION } from '../version.js';
import { stationIdle } from '../idle.js';
import { Reply, type Ctx, type Feature } from './types.js';

export const REPO = 'gemivnet/W1GIV';
const CODE_ALPHABET = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789';
const CODE_MS = 30 * 60_000;
const ONLINE_MS = 120_000;

export interface RadioConfig { model: number; port: string; baud?: number; civ?: string; rigctldPort?: number; extra?: string }
/** The CI-V radios the station app knows (station/src/civ.ts CIV_MODELS; test/civ.test.ts keeps the two equal). */
export const CIV_MODEL_NAMES = ['IC-735', 'IC-275', 'IC-375', 'IC-475', 'IC-575', 'IC-1275', 'IC-R7000', 'IC-R7100'];
export interface CivConfig { port: string; baud?: number; radios: { model: string; address?: string; tcp: number }[] }
export interface StationConfig {
  /** The radio WSJT-X and the server control through rigctld on this computer. */
  radio?: RadioConfig;
  /** A CI-V bus (CT-17) with old Icoms on one serial port, each served as its own rigctld port. Receive and memory only. */
  civ?: CivConfig;
  /** Playback device toward the radio (transmit audio) and capture device from it (receive audio), by name. */
  audio?: { playback?: string; capture?: string };
  /** WSJT-X: where it is (found by the app when empty) and whether the app starts and stops it with the radio. */
  wsjtx?: { path?: string; manage?: boolean };
  /** Jobs the app runs. All on unless turned off. */
  jobs?: { drive?: boolean; noise?: boolean; vna?: boolean; clock?: boolean };
  /** The UDP address WSJT-X reports to, host:port (this server's WSJT-X link). */
  udp?: string;
  /** Update by itself to the server's version when the station is idle (default on). */
  autoUpdate?: boolean;
}

export interface Devices {
  serial?: { path: string; name?: string; vid?: string; pid?: string }[];
  playback?: string[];
  capture?: string[];
}

export const stationSchema = `
CREATE TABLE IF NOT EXISTS station_agents (
  id INTEGER PRIMARY KEY, name TEXT NOT NULL, token_hash TEXT NOT NULL UNIQUE, created_at TEXT NOT NULL,
  last_seen TEXT, version TEXT, platform TEXT, host TEXT, report TEXT, config TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS station_pair_codes (code TEXT PRIMARY KEY, expires_at TEXT NOT NULL);
`;

const hash = (token: string) => createHash('sha256').update(token).digest('hex');
const now = () => new Date().toISOString();

export function newPairCode(log: Log): { code: string; expiresAt: string } {
  log.db.prepare('DELETE FROM station_pair_codes WHERE expires_at < ?').run(now());
  let code = '';
  for (let i = 0; i < 8; i++) code += CODE_ALPHABET[randomInt(CODE_ALPHABET.length)];
  const expiresAt = new Date(Date.now() + CODE_MS).toISOString();
  log.db.prepare('INSERT INTO station_pair_codes (code, expires_at) VALUES (?, ?)').run(code, expiresAt);
  return { code: `${code.slice(0, 4)}-${code.slice(4)}`, expiresAt };
}

export class PairError extends Error {}

/** Trade a pairing code for a token. The code works once; the token is shown only here. */
export function pair(log: Log, b: { code?: unknown; name?: unknown; platform?: unknown; host?: unknown; version?: unknown }): { id: number; token: string; name: string } {
  const code = String(b.code ?? '').toUpperCase().replace(/[^A-Z0-9]/g, '');
  const row = log.db.prepare('SELECT code FROM station_pair_codes WHERE code = ? AND expires_at >= ?').get(code, now()) as { code: string } | undefined;
  if (!row) throw new PairError('that pairing code is wrong or has expired: make a new one on the Station page');
  log.db.prepare('DELETE FROM station_pair_codes WHERE code = ?').run(code);
  const token = randomBytes(32).toString('base64url');
  const host = String(b.host ?? '').slice(0, 80);
  const name = String(b.name ?? '').trim().slice(0, 60) || host || 'Station computer';
  const r = log.db.prepare('INSERT INTO station_agents (name, token_hash, created_at, platform, host, version) VALUES (?, ?, ?, ?, ?, ?)')
    .run(name, hash(token), now(), String(b.platform ?? '').slice(0, 20), host, String(b.version ?? '').slice(0, 40));
  log.event('station', true, `station computer paired: ${name}`);
  return { id: Number(r.lastInsertRowid), token, name };
}

const NOT_PAIRED = 'this station computer is not paired with this server (or was unpaired): pair it again';
/** What only the station app sends. */
export const HELPER_PATHS = ['/api/wsjtx/audio', '/api/noise/audio', '/api/vna/agent', '/api/vna/agent/result'];
/** Why a request to one of them is refused, or null. Without a paired computer (the old scripts) they stay open. */
export function helperRefused(log: Log, path: string, authorization: string | string[] | undefined): string | null {
  if (!HELPER_PATHS.includes(path) || agentOf(log, authorization)) return null;
  return log.db.prepare('SELECT 1 FROM station_agents LIMIT 1').get() ? NOT_PAIRED : null;
}

interface AgentRow { id: number; name: string; token_hash: string; created_at: string; last_seen: string | null; version: string | null; platform: string | null; host: string | null; report: string | null; config: string }

/** The paired station computer a request comes from, by its bearer token; null when there is none or it is wrong. */
export function agentOf(log: Log, authorization: string | string[] | undefined): AgentRow | null {
  const m = /^Bearer\s+([\w-]{20,})$/.exec(String(Array.isArray(authorization) ? authorization[0] : authorization ?? ''));
  if (!m) return null;
  const want = Buffer.from(hash(m[1]!), 'hex');
  const row = log.db.prepare('SELECT * FROM station_agents WHERE token_hash = ?').get(hash(m[1]!)) as AgentRow | undefined;
  return row && timingSafeEqual(Buffer.from(row.token_hash, 'hex'), want) ? row : null;
}

/** USB serial chips found in radios and their CAT cables (vendor ids). */
const RADIO_SERIAL = /^(10c4|0403|1a86|067b|0c26)$/i;
/** A radio's own sound card: the USB codec most transceivers use, or one named after the radio. */
// Windows names ("Microphone (USB Audio CODEC )") and PulseAudio names ("alsa_input.usb-Burr-Brown_from_TI_USB_Audio_CODEC-00...")
const RADIO_AUDIO = /usb[ _]audio[ _]codec|ic-\d|ft-?\d|ts-?\d|k3|k4|flex/i;

/**
 * Fill what the app could only guess from one candidate: the radio's serial port when exactly one USB serial chip of
 * the kind radios use is present, the audio devices when exactly one radio sound card is. A choice made on the page
 * is never replaced. The radio's model is never guessed (the same chip is in many radios).
 */
export function autoConfig(config: StationConfig, devices: Devices): StationConfig {
  const out: StationConfig = JSON.parse(JSON.stringify(config));
  const serial = (devices.serial ?? []).filter((s) => s.vid && RADIO_SERIAL.test(s.vid));
  if (out.radio && !out.radio.port && serial.length === 1) out.radio.port = serial[0]!.path;
  const play = (devices.playback ?? []).filter((d) => RADIO_AUDIO.test(d)), cap = (devices.capture ?? []).filter((d) => RADIO_AUDIO.test(d));
  out.audio ??= {};
  if (!out.audio.playback && play.length === 1) out.audio.playback = play[0];
  if (!out.audio.capture && cap.length === 1) out.audio.capture = cap[0];
  return out;
}

/** Where a station app of `version` comes from. */
export function updateFor(version: string) {
  const tag = `v${version}`;
  return {
    version,
    windows: { file: `W1GIV-Station-Setup-${version}.exe`, url: `https://github.com/${REPO}/releases/download/${tag}/W1GIV-Station-Setup-${version}.exe`, sums: `https://github.com/${REPO}/releases/download/${tag}/SHA256SUMS` },
    image: `ghcr.io/${REPO.toLowerCase()}-station:${version}`,
  };
}

/** A version a release can have (x.y.z, maybe -pre): a development build (0.0.0, or a +local tag) offers no update. */
const releasable = (v: string) => /^\d+\.\d+\.\d+(-[\w.]+)?$/.test(v) && v !== '0.0.0';

/** The station operating now: the first profile that is not archived and has not ended. WSJT-X gets its call and grid. */
export function operatingStation(stations: Pick<Station, 'callsign' | 'grid' | 'archive' | 'to'>[], today = new Date().toISOString().slice(0, 10)) {
  const s = stations.find((x) => !x.archive && (!x.to || x.to >= today));
  return s ? { callsign: s.callsign, grid: s.grid.length > 6 ? s.grid.slice(0, 6) : s.grid } : null;
}

/** Where WSJT-X sends its UDP: the address the server advertises (W1GIV_WSJTX_ADVERTISE), else the station app uses
 * the host of the server's own URL. */
export function udpTarget(env: NodeJS.ProcessEnv = process.env) {
  const port = Number(env.W1GIV_WSJTX_PORT ?? 2237);
  return { host: env.W1GIV_WSJTX_ADVERTISE || null, port: Number.isInteger(port) && port > 0 && port < 65536 ? port : 2237 };
}

export function hello(log: Log, agent: AgentRow, b: Record<string, unknown>, serverVersion = VERSION, stations: Station[] = []) {
  const devices = (b.devices && typeof b.devices === 'object' ? b.devices : {}) as Devices;
  const stored = JSON.parse((log.db.prepare('SELECT config FROM station_agents WHERE id = ?').get(agent.id) as { config: string } | undefined)?.config || '{}') as StationConfig;
  const config = autoConfig(stored, devices);
  const version = String(b.version ?? '').slice(0, 40);
  // a short hello (between full reports) keeps what the last full one said
  const prev = (log.db.prepare('SELECT report FROM station_agents WHERE id = ?').get(agent.id) as { report: string | null } | undefined)?.report;
  const before = prev ? JSON.parse(prev) as Record<string, unknown> : {};
  const report = JSON.stringify({ ...before, ...b, at: now() });
  if (report.length > 500_000) throw new Error('the station report is too large');
  log.db.prepare('UPDATE station_agents SET last_seen = ?, version = ?, platform = ?, host = ?, report = ?, config = ? WHERE id = ?')
    .run(now(), version, String(b.platform ?? agent.platform ?? '').slice(0, 20), String(b.host ?? agent.host ?? '').slice(0, 80), report, JSON.stringify(config), agent.id);
  const update = config.autoUpdate !== false && releasable(serverVersion) && version !== serverVersion ? updateFor(serverVersion) : null;
  return { id: agent.id, name: agent.name, config, server: { version: serverVersion }, update, idle: stationIdle(log), station: operatingStation(stations), udp: udpTarget() };
}

export function agentsJson(log: Log) {
  const rows = log.db.prepare('SELECT * FROM station_agents ORDER BY id').all() as unknown as AgentRow[];
  return rows.map((r) => {
    const report = r.report ? JSON.parse(r.report) as Record<string, unknown> : null;
    return {
      id: r.id, name: r.name, platform: r.platform, host: r.host, version: r.version, pairedAt: r.created_at, lastSeen: r.last_seen,
      online: !!r.last_seen && Date.now() - Date.parse(r.last_seen) < ONLINE_MS,
      upToDate: !r.version || r.version === VERSION,
      config: JSON.parse(r.config || '{}') as StationConfig,
      devices: (report?.devices ?? null) as Devices | null,
      wsjtx: report?.wsjtx ?? null, hamlib: report?.hamlib ?? null, radio: report?.radio ?? null, jobs: report?.jobs ?? null,
      civ: report?.civ ?? null, addresses: (report?.rigctld as { addresses?: string[] } | undefined)?.addresses ?? [],
      models: report?.models ?? null, problems: report?.problems ?? [], update: report?.update ?? null,
    };
  });
}

/** Check a config from the page: only known fields, sane values. Returns the error, or null. */
export function configProblem(c: unknown): string | null {
  if (!c || typeof c !== 'object' || Array.isArray(c)) return 'config is an object';
  const x = c as StationConfig;
  if (x.radio !== undefined) {
    if (!x.radio || typeof x.radio !== 'object') return 'radio is an object';
    if (!Number.isInteger(x.radio.model) || x.radio.model < 1 || x.radio.model > 99_999) return 'radio.model is a hamlib model number (rigctl -l lists them)';
    if (typeof x.radio.port !== 'string' || x.radio.port.length > 200 || /[\r\n"]/.test(x.radio.port)) return 'radio.port is a serial port (COM6, /dev/serial/by-id/...)';
    if (x.radio.baud !== undefined && ![1200, 4800, 9600, 19200, 38400, 57600, 115200].includes(x.radio.baud)) return 'radio.baud is 1200 to 115200';
    if (x.radio.civ !== undefined && !/^(0x)?[0-9a-f]{2}$/i.test(x.radio.civ)) return 'radio.civ is a CI-V address such as 0x88';
    if (x.radio.rigctldPort !== undefined && (!Number.isInteger(x.radio.rigctldPort) || x.radio.rigctldPort < 1024 || x.radio.rigctldPort > 65535)) return 'radio.rigctldPort is 1024 to 65535';
    if (x.radio.extra !== undefined && (typeof x.radio.extra !== 'string' || !/^[\w=,.:/ -]{0,200}$/.test(x.radio.extra))) return 'radio.extra holds rigctld -C options (key=value,...)';
  }
  if (x.civ !== undefined) {
    const v = x.civ;
    if (!v || typeof v !== 'object') return 'civ is an object';
    if (typeof v.port !== 'string' || !v.port.trim() || v.port.length > 200 || /[\r\n"]/.test(v.port)) return 'civ.port is a serial port (COM9, /dev/serial/by-id/...)';
    if (v.baud !== undefined && ![300, 1200, 4800, 9600, 19200].includes(v.baud)) return 'civ.baud is 300, 1200, 4800, 9600 or 19200';
    if (!Array.isArray(v.radios) || v.radios.length > 16) return 'civ.radios is a list of up to 16 radios';
    const tcps = new Set<number>(), addrs = new Set<string>();
    for (const r of v.radios) {
      if (!r || typeof r !== 'object') return 'each CI-V radio is an object';
      if (!CIV_MODEL_NAMES.includes(r.model)) return `civ radio model is one of ${CIV_MODEL_NAMES.join(', ')}`;
      if (r.address !== undefined && !/^(0x)?[0-9a-f]{2}$/i.test(r.address)) return 'civ radio address is a CI-V address such as 34';
      if (!Number.isInteger(r.tcp) || r.tcp < 1024 || r.tcp > 65535) return 'civ radio tcp is a port from 1024 to 65535';
      if (tcps.has(r.tcp) || r.tcp === (x.radio?.rigctldPort ?? 4532)) return `port ${r.tcp} is used twice`;
      tcps.add(r.tcp);
      const a = (r.address ?? r.model).toLowerCase().replace(/^0x/, '');
      if (addrs.has(a)) return `two radios on the bus with the same address (${r.address ?? r.model}): give one its own address`;
      addrs.add(a);
    }
  }
  for (const k of ['playback', 'capture'] as const) {
    const v = x.audio?.[k];
    if (v !== undefined && (typeof v !== 'string' || v.length > 120 || /[\r\n"]/.test(v))) return `audio.${k} is a device name`;
  }
  if (x.wsjtx?.path !== undefined && (typeof x.wsjtx.path !== 'string' || x.wsjtx.path.length > 300 || /[\r\n"]/.test(x.wsjtx.path))) return 'wsjtx.path is a file path';
  if (x.udp !== undefined && !/^[\w.-]+:\d{1,5}$/.test(String(x.udp))) return 'udp is host:port';
  return null;
}

const obj = async (c: Ctx) => { const b = await c.body(); return (b && typeof b === 'object' && !Array.isArray(b) ? b : {}) as Record<string, unknown>; };
const ID = /^\/api\/station\/agents\/(?<id>\d+)$/;

export const station: Feature = {
  name: 'station',
  schema: stationSchema,
  routes: [
    { method: 'POST', path: '/api/station/pair-code', handle: ({ log }) => newPairCode(log) },
    {
      method: 'POST', path: '/api/station/pair', handle: async (c) => {
        try { return pair(c.log, await obj(c)); } catch (e) { if (e instanceof PairError) return new Reply(403, { error: e.message }); throw e; }
      },
    },
    {
      method: 'POST', path: '/api/station/hello', handle: async (c) => {
        const agent = agentOf(c.log, c.req.headers.authorization);
        if (!agent) return new Reply(401, { error: NOT_PAIRED });
        return hello(c.log, agent, await obj(c), VERSION, c.cfg.stations);
      },
    },
    {
      // the station app's link check: answered at once, nothing written, so a quiet station still knows the server is there
      method: 'POST', path: '/api/station/beat', handle: (c) => agentOf(c.log, c.req.headers.authorization)
        ? { ok: true } : new Reply(401, { error: NOT_PAIRED }),
    },
    { method: 'GET', path: '/api/station/agents', handle: ({ log }) => ({ agents: agentsJson(log), server: { version: VERSION }, idle: stationIdle(log) }) },
    {
      method: 'PUT', path: ID, handle: async (c) => {
        const id = Number(c.params.id), b = await obj(c);
        const row = c.log.db.prepare('SELECT id FROM station_agents WHERE id = ?').get(id);
        if (!row) return new Reply(404, { error: 'no such station computer' });
        if (b.name !== undefined) {
          const name = String(b.name).trim().slice(0, 60);
          if (!name) return new Reply(422, { error: 'give it a name' });
          c.log.db.prepare('UPDATE station_agents SET name = ? WHERE id = ?').run(name, id);
        }
        if (b.config !== undefined) {
          const why = configProblem(b.config);
          if (why) return new Reply(422, { error: why });
          c.log.db.prepare('UPDATE station_agents SET config = ? WHERE id = ?').run(JSON.stringify(b.config), id);
        }
        return agentsJson(c.log).find((a) => a.id === id);
      },
    },
    {
      method: 'DELETE', path: ID, handle: ({ log, params }) => {
        const r = log.db.prepare('DELETE FROM station_agents WHERE id = ?').run(Number(params.id));
        if (!r.changes) return new Reply(404, { error: 'no such station computer' });
        log.event('station', true, `station computer ${params.id} unpaired`);
        return { ok: true };
      },
    },
  ],
};
