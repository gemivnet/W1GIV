// First-run setup and the Settings page: what the app can configure by itself, so a new station needs no environment
// variables (src/settings.ts keeps them; the environment still wins).
//
//   GET  /api/setup                       what is done and what is left: profile, LoTW, certificate, QRZ, Club Log, HamQTH, World Radio League, station app
//   GET  /api/settings                    every setting: where it comes from, its value (never a secret's)
//   PUT  /api/settings                    { KEY: value | '' } set or clear; refuses keys the environment sets
//   POST /api/settings/test/lotw          try the LoTW login (stored, or { username, password } given)
//   POST /api/setup/certificate/request   { name, addr1, city, state, zip, email, notBefore, ... }: make a .tq5 here
//   GET  /api/setup/certificate/request/:file   download it, to upload on the LoTW website
//   POST /api/setup/certificate/upload?name=    a .tq6 from ARRL or a .p12 backup (raw bytes; header X-P12-Password for a .p12)
//   POST /api/restart                     restart the server to apply settings; only when the station is idle
import { licenseClass, parseLicenseClass } from '../privileges.js';
import { pskUploadOn } from './pskupload.js';
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { refreshSecrets, type Config } from '../config.js';
import type { Log } from '../db.js';
import { applyChanges, makePassphrase, SettingError, storeFor } from '../settings.js';
import { fetchReport, LotwAuthError } from '../lotw/report.js';
import { createCertRequest, listCertificates, type CertRequest } from '../lotw/tqsl.js';
import { processInbox } from '../inbox.js';
import { requestRustSync } from '../kick.js';
import { stationIdle } from '../idle.js';
import { Reply, type Ctx, type Feature } from './types.js';
import { realDay } from '../config.js';

const obj = async (c: Ctx) => { const b = await c.body(); return (b && typeof b === 'object' && !Array.isArray(b) ? b : {}) as Record<string, unknown>; };
const bad = (error: string) => new Reply(422, { error });

/** Change settings and make the running server use them. */
export function changeSettings(cfg: Config, changes: Record<string, string | null>): string[] {
  const store = storeFor(cfg.dataDir);
  const changed = store.set(changes);
  applyChanges(store, changed);
  refreshSecrets(cfg);
  return changed;
}

/** A passphrase the operator never has to know: made and kept when the setting is empty and the environment does not set it. */
function ensurePassphrase(cfg: Config, key: 'TQSL_KEY_PASSWORD' | 'P12_PASSWORD'): string | null {
  if (process.env[key]) return process.env[key]!;
  const store = storeFor(cfg.dataDir);
  if (store.fromEnv.has(key)) return null;
  changeSettings(cfg, { [key]: makePassphrase() });
  return process.env[key] ?? null;
}

async function certificates(cfg: Config) {
  try { return { ok: true as const, list: await listCertificates(cfg) }; } catch (e) { return { ok: false as const, error: (e as Error).message, list: [] }; }
}

export async function setupState(cfg: Config, log: Log) {
  const certs = await certificates(cfg);
  const active = certs.list.filter((c) => c.status === 'active');
  const requests = existsSync(join(cfg.dataDir, 'requests')) ? readdirSync(join(cfg.dataDir, 'requests')).filter((f) => f.endsWith('.tq5')).sort() : [];
  let agents = 0, online = 0;
  try {
    const rows = log.db.prepare('SELECT last_seen FROM station_agents').all() as { last_seen: string | null }[];
    agents = rows.length;
    online = rows.filter((r) => r.last_seen && Date.now() - Date.parse(r.last_seen) < 120_000).length;
  } catch { /* the station feature's table is not there yet */ }
  const live = cfg.stations.filter((s) => !s.archive);
  const steps = {
    profile: { done: cfg.stations.length > 0, stations: cfg.stations.length, live: live.length, callsign: live[0]?.callsign ?? cfg.stations[0]?.callsign ?? null },
    lotw: { done: !!(cfg.lotw.username && cfg.lotw.password), username: cfg.lotw.username ?? null },
    certificate: { done: active.length > 0, active: active.map((c) => ({ call: c.call, expires: c.expires, qsoFrom: c.qsoFrom })), requests, error: certs.ok ? undefined : certs.error },
    qrz: { done: Object.keys(cfg.qrzLogbooks).length > 0 || !!process.env.QRZ_USERNAME, books: Object.keys(cfg.qrzLogbooks), xml: !!process.env.QRZ_USERNAME },
    clublog: { done: !!cfg.clublogToken },
    hamqth: { done: !!cfg.hamqth },
    wrl: { done: !!cfg.wrlKey },
    station: { done: agents > 0, agents, online },
    // read and accepted the control operator warning (asked once, existing installs too)
    operator: { done: !!log.getState('operator.ack'), at: log.getState('operator.ack') ?? null, licenseClass: licenseClass(), psk: pskUploadOn(log) },
  };
  return { needed: !steps.profile.done || !steps.operator.done, steps, supervised: process.env.W1GIV_SUPERVISED === '1' };
}

const REQUIRED: (keyof CertRequest)[] = ['name', 'addr1', 'city', 'zip', 'email', 'notBefore'];

async function requestCertificate(cfg: Config, b: Record<string, unknown>) {
  const home = cfg.stations.find((s) => !s.archive) ?? cfg.stations[0];
  const call = String(b.call ?? home?.callsign ?? '').trim().toUpperCase();
  if (!/^[A-Z0-9]{3,}(\/[A-Z0-9]{1,4})?$/.test(call)) return bad('give the callsign the certificate is for');
  const r: CertRequest = {
    call, name: String(b.name ?? '').trim(), addr1: String(b.addr1 ?? '').trim(), addr2: String(b.addr2 ?? '').trim() || undefined,
    city: String(b.city ?? '').trim(), state: String(b.state ?? '').trim(), zip: String(b.zip ?? '').trim(),
    country: String(b.country ?? '').trim() || 'USA', email: String(b.email ?? '').trim(),
    dxcc: Number(b.dxcc ?? home?.dxcc ?? 291), notBefore: String(b.notBefore ?? '').trim(), notAfter: String(b.notAfter ?? '').trim() || undefined,
  };
  for (const k of REQUIRED) if (!r[k]) return bad(`${k} is needed for the request`);
  if (/[\r\n]/.test(Object.values(r).join(''))) return bad('one line per field');
  if (!realDay(r.notBefore) || (r.notAfter && !realDay(r.notAfter))) return bad('dates are YYYY-MM-DD');
  if (!/^\S+@\S+\.\S+$/.test(r.email)) return bad('the email address LoTW will write to');
  if (!Number.isInteger(r.dxcc) || r.dxcc < 1 || r.dxcc > 600) return bad('dxcc is an entity number (291 is the USA)');
  if (!ensurePassphrase(cfg, 'TQSL_KEY_PASSWORD')) return bad('set TQSL_KEY_PASSWORD in the server environment first');
  const dir = join(cfg.dataDir, 'requests');
  mkdirSync(dir, { recursive: true });
  const file = `${call.replace(/\//g, '_')}-${new Date().toISOString().slice(0, 10)}.tq5`;
  const out = await createCertRequest(cfg, r, join(dir, file));
  if (out.code !== 0) return new Reply(500, { error: `the request could not be made: ${(out.stderr || out.stdout).trim().slice(-500)}` });
  return { file, download: `/api/setup/certificate/request/${encodeURIComponent(file)}` };
}

async function uploadCertificate(cfg: Config, log: Log, c: Ctx) {
  const name = (c.url.searchParams.get('name') ?? '').replace(/[^\w.-]/g, '_').slice(0, 80);
  if (!/\.(tq6|p12)$/i.test(name)) return bad('send a .tq6 (from ARRL) or a .p12 (a certificate backup)');
  const bytes = await c.raw(256 * 1024);
  if (!bytes.length) return bad('the file is empty');
  if (/\.p12$/i.test(name)) {
    const pass = String(c.req.headers['x-p12-password'] ?? '');
    if (!pass) return bad('a .p12 needs the passphrase it was saved with');
    if (!process.env.P12_PASSWORD || process.env.P12_PASSWORD !== pass) changeSettings(cfg, { P12_PASSWORD: pass });
    if (!ensurePassphrase(cfg, 'TQSL_KEY_PASSWORD')) return bad('set TQSL_KEY_PASSWORD in the server environment first');
  } else {
    if (!cfg.tqsl.keyPassword) return bad('this .tq6 answers a request made with a key passphrase this server does not have: set TQSL_KEY_PASSWORD');
    ensurePassphrase(cfg, 'P12_PASSWORD');
  }
  const dir = join(cfg.dataDir, 'inbox');
  mkdirSync(dir, { recursive: true });
  let target = join(dir, name);
  for (let i = 2; existsSync(target) && !readFileSync(target).equals(bytes); i++) target = join(dir, name.replace(/(\.\w+)$/, `-${i}$1`));
  writeFileSync(target, bytes, { mode: 0o600 });
  const results = await processInbox(cfg, log, { p12Password: cfg.p12Password });
  const mine = results.find((r) => join(dir, r.file) === target) ?? results.at(-1);
  if (mine?.ok) {
    // the QSOs waiting for a certificate go up now, not at night
    void requestRustSync().then(async (handed) => { if (!handed) await import('../server.js').then((s) => s.runSync(cfg, log, { auto: true })); }).catch((e: Error) => console.error('sync after certificate:', e.message));
  }
  return { installed: !!mine?.ok, detail: mine?.detail ?? 'this file was installed before', certificates: (await certificates(cfg)).list };
}

export const setup: Feature = {
  name: 'setup',
  routes: [
    {
      // the "Before you transmit" step: the warning accepted, the license class, PSK Reporter on or off
      method: 'POST', path: '/api/setup/operator', handle: async (c) => {
        const b = ((await c.body()) ?? {}) as { ack?: unknown; licenseClass?: unknown; psk?: unknown };
        if (b.ack !== true) return new Reply(422, { error: 'Tick that you have read it and are the control operator.' });
        if (b.licenseClass !== undefined) {
          const v = String(b.licenseClass ?? '');
          if (v && !parseLicenseClass(v)) return new Reply(422, { error: 'Choose a license class from the list.' });
          try { changeSettings(c.cfg, { W1GIV_LICENSE_CLASS: v || null }); } catch (e) { return new Reply(422, { error: (e as Error).message }); }
        }
        if (typeof b.psk === 'boolean') c.log.setState('psk.upload', b.psk ? 'on' : 'off');
        c.log.setState('operator.ack', new Date().toISOString());
        return { ok: true };
      },
    },

    { method: 'GET', path: '/api/setup', handle: ({ cfg, log }) => setupState(cfg, log) },
    { method: 'GET', path: '/api/settings', handle: ({ cfg }) => ({ settings: storeFor(cfg.dataDir).describe(), supervised: process.env.W1GIV_SUPERVISED === '1' }) },
    {
      method: 'PUT', path: '/api/settings', handle: async (c) => {
        const b = await obj(c), changes: Record<string, string | null> = {};
        // QRZ_LOGBOOK:<station> sets or clears one station's key inside QRZ_LOGBOOKS, keeping the others
        let books: Record<string, string> | null = null;
        for (const [k, v] of Object.entries(b)) {
          const one = /^QRZ_LOGBOOK:(.+)$/.exec(k);
          if (!one) { changes[k] = v === null ? null : String(v); continue; }
          if (!c.cfg.stations.some((s) => s.id === one[1])) return bad(`no station profile ${one[1]}`);
          const key = v === null ? '' : String(v).trim();
          if (key && !/^[\w-]{4,64}$/.test(key)) return bad('a QRZ Logbook API key is letters, digits and dashes');
          books ??= { ...c.cfg.qrzLogbooks };
          if (key) books[one[1]!] = key; else delete books[one[1]!];
        }
        if (books) changes.QRZ_LOGBOOKS = Object.entries(books).map(([id, key]) => `${id}=${key}`).join(',') || null;
        try {
          const changed = changeSettings(c.cfg, changes);
          const store = storeFor(c.cfg.dataDir);
          const restart = store.describe().filter((d) => d.restart && changed.includes(d.key)).map((d) => d.key);
          return { changed, restart, settings: store.describe() };
        } catch (e) { if (e instanceof SettingError) return bad(e.message); throw e; }
      },
    },
    {
      method: 'POST', path: '/api/settings/test/lotw', handle: async (c) => {
        const b = await obj(c);
        const username = String(b.username ?? c.cfg.lotw.username ?? ''), password = String(b.password ?? c.cfg.lotw.password ?? '');
        if (!username || !password) return bad('give the LoTW username and password');
        try {
          // QSLs from tomorrow on: none, so only the login is checked and almost nothing comes back
          const tomorrow = new Date(Date.now() + 86_400_000).toISOString().slice(0, 10);
          await fetchReport({ username, password, baseUrl: c.cfg.lotw.baseUrl }, { kind: 'qsls', since: tomorrow });
          return { ok: true };
        } catch (e) {
          return { ok: false, error: e instanceof LotwAuthError ? 'LoTW refused that username and password' : `LoTW could not be reached: ${(e as Error).message}` };
        }
      },
    },
    { method: 'POST', path: '/api/setup/certificate/request', handle: async (c) => requestCertificate(c.cfg, await obj(c)) },
    {
      method: 'GET', path: /^\/api\/setup\/certificate\/request\/(?<file>[\w.-]+\.tq5)$/, handle: ({ cfg, params, res }) => {
        const file = join(cfg.dataDir, 'requests', params.file!);
        if (!existsSync(file)) return new Reply(404, { error: 'no such request' });
        res.writeHead(200, { 'Content-Type': 'application/octet-stream', 'Content-Disposition': `attachment; filename="${params.file}"`, 'Cache-Control': 'no-store' });
        res.end(readFileSync(file));
      },
    },
    { method: 'POST', path: '/api/setup/certificate/upload', handle: (c) => uploadCertificate(c.cfg, c.log, c) },
    {
      method: 'POST', path: '/api/restart', handle: ({ log, res }) => {
        if (process.env.W1GIV_SUPERVISED !== '1') return new Reply(409, { error: 'this server is not run under a supervisor that would start it again: restart it yourself' });
        const idle = stationIdle(log);
        if (!idle.idle) return new Reply(409, { error: `not now: ${idle.reason}. Try again when the station is idle.` });
        res.on('finish', () => setTimeout(() => process.kill(process.pid, 'SIGTERM'), 200));
        return { restarting: true };
      },
    },
  ],
};
