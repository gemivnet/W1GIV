// Settings made in the web app (the setup wizard and the Settings page), kept in the data folder so a new station
// needs no environment variables at all. The environment still wins: a key set there is shown as "set by the
// environment" and cannot be changed from the page (a stack fed from a vault stays exactly as it is).
//
//   <data>/settings.json   { "values": { KEY: "text" }, "secrets": { KEY: "<iv>.<tag>.<ciphertext>" } }   mode 0600
//   <data>/secret.key      32 random bytes, made on first use, mode 0600: AES-256-GCM for the secrets
//
// Secrets are never sent back: the page sees whether one is set and its last four characters. Losing secret.key loses
// the secrets (they read as unset and the page asks for them again); nothing else depends on it.
import { LICENSE_CLASSES, parseLicenseClass } from './privileges.js';
import { TZ_NAMES } from './tz-names.js';
import { createCipheriv, createDecipheriv, randomBytes } from 'node:crypto';
import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

export type SettingGroup = 'operator' | 'lotw' | 'qrz' | 'clublog' | 'hamqth' | 'wrl' | 'server' | 'feeds';

export interface SettingDef {
  key: string;
  group: SettingGroup;
  label: string;
  help: string;
  secret?: boolean;
  /** Read only when the server starts: a change shows "restart to apply". */
  restart?: boolean;
  /** Why the value is refused, or null. An empty value always clears the setting. */
  check?: (v: string) => string | null;
  /** A fixed list: the page shows a choice, and nothing else is taken. */
  choices?: { value: string; label: string }[];
}

const hhmm = (v: string) => (/^([01]\d|2[0-3]):[0-5]\d$/.test(v) ? null : 'a time as HH:MM, 24-hour');
const url = (v: string) => { try { const u = new URL(v); return /^https?:$/.test(u.protocol) ? null : 'an http or https address'; } catch { return 'an http or https address'; } };
const urlOrFile = (v: string) => (v.startsWith('/') ? null : url(v));
const ZONES = new Set(TZ_NAMES), ZONES_LOWER = new Set(TZ_NAMES.map((n) => n.toLowerCase()));
/**
 * The time zone forms the Rust server reads exactly as Node does (`tz_supported` in rust/crates/core/src/stations.rs):
 * an IANA name as written, or in another letter case unless it holds a digit and no slash (then it is a POSIX string);
 * one leading colon only with the name as written. The Rust server will not start on any other, so no other is stored.
 */
export const tzOk = (v: string): boolean => {
  // ASCII only, as tz_supported compares: JS toLowerCase would turn the Kelvin sign into k
  if (!/^[\x20-\x7e]*$/.test(v)) return false;
  const c = v.startsWith(':') ? v.slice(1) : v;
  if (ZONES.has(c)) return true;
  return !v.startsWith(':') && !(/\d/.test(v) && !v.includes('/')) && ZONES_LOWER.has(v.toLowerCase());
};
const zone = (v: string) => (tzOk(v) ? null : `the time zone ${JSON.stringify(v)} is not one W1GIV can use: set an IANA zone name such as America/Denver`);
const flag = (v: string) => (v === '0' || v === '1' ? null : '1 (on) or 0 (off)');
const hostPorts = (v: string) => (v === 'off' || v.split(',').every((x) => /^[\w.-]+:\d{1,5}$/.test(x.trim())) ? null : 'host:port, comma-separated for several, or off');
const hosts = (v: string) => (v.split(',').every((h) => /^[\w.-]+$/.test(h.trim())) ? null : 'host names separated by commas');
const nets = (v: string) => (v.split(',').every((x) => /^!?[\d.]+(\/\d{1,2})?$/.test(x.trim())) ? null : 'addresses or ranges such as 192.0.2.0/24, separated by commas; ! in front refuses one');
const books = (v: string) => (v.split(',').every((x) => /^[\w-]+=\S+$/.test(x.trim())) ? null : 'station=KEY pairs separated by commas');
const lineText = (v: string) => (/[\r\n]/.test(v) ? 'one line' : null);
const latLon = (v: string) => (/^-?\d{1,2}(\.\d+)?\s*[, ]\s*-?\d{1,3}(\.\d+)?$/.test(v.trim()) && Math.abs(Number(v.split(/[, ]+/)[0])) <= 90 && Math.abs(Number(v.split(/[, ]+/).pop())) <= 180 ? null : 'latitude, longitude in degrees, like 39.70, -105.00');

/** Everything the web app can set. Anything else stays an environment variable (see docs/configuration.md). */
export const SETTINGS: SettingDef[] = [
  {
    key: 'W1GIV_LICENSE_CLASS', group: 'operator', label: 'Control operator license class',
    help: 'With a US class set, Enable Tx is turned off before WSJT-X sends data outside that class\'s privileges (47 CFR 97.301, 97.305). Not a US license, or not set: nothing is checked, and your own license and country\'s rules apply.',
    choices: LICENSE_CLASSES, check: (v) => (parseLicenseClass(v) ? null : 'one of the listed classes'),
  },
  { key: 'W1GIV_HOME_LATLON', group: 'operator', label: 'Home position', help: 'Latitude, longitude of the station, used only for the distance and bearing of each Memories entry. Empty: the centre of the home station\'s grid square.', check: latLon },
  { key: 'LOTW_USERNAME', group: 'lotw', label: 'LoTW username', help: 'Your Logbook of The World website login, usually your callsign.', check: lineText },
  { key: 'LOTW_PASSWORD', group: 'lotw', label: 'LoTW password', help: 'The LoTW website password, used to download your QSOs and QSLs.', secret: true, check: lineText },
  { key: 'TQSL_KEY_PASSWORD', group: 'lotw', label: 'Certificate key passphrase', help: 'Protects the private key of your LoTW certificate on this server. Made for you when you request a certificate here.', secret: true, check: lineText },
  { key: 'P12_PASSWORD', group: 'lotw', label: 'Certificate backup passphrase', help: 'Protects the .p12 backup written after a certificate is installed. Made for you when not set.', secret: true, check: lineText },
  { key: 'QRZ_USERNAME', group: 'qrz', label: 'QRZ username', help: 'For callsign lookups through QRZ XML (needs a QRZ XML subscription).', check: lineText },
  { key: 'QRZ_PASSWORD', group: 'qrz', label: 'QRZ password', help: 'The QRZ.com password for those lookups.', secret: true, check: lineText },
  { key: 'QRZ_LOGBOOKS', group: 'qrz', label: 'QRZ Logbook API keys', help: 'One QRZ logbook per station profile: its API key from the logbook settings on QRZ.com.', secret: true, check: books },
  { key: 'CLUBLOG_TOKEN', group: 'clublog', label: 'Club Log API token', help: 'From Club Log: Settings, API tab. Every QSO goes to the Club Log log of its callsign.', secret: true, check: lineText },
  { key: 'HAMQTH_API_KEY', group: 'hamqth', label: 'HamQTH API key', help: 'From HamQTH: Modify profile, Account & privacy, Apps and API keys. With a key, no password is needed.', secret: true, check: lineText },
  { key: 'HAMQTH_USERNAME', group: 'hamqth', label: 'HamQTH callsign', help: 'The callsign you log in to HamQTH with. Only used without an API key.', check: lineText },
  { key: 'HAMQTH_PASSWORD', group: 'hamqth', label: 'HamQTH password', help: 'The HamQTH password. Only used without an API key.', secret: true, check: lineText },
  { key: 'TZ', group: 'server', label: 'Time zone', help: 'Local time for the nightly sync, net times and daily totals.', restart: true, check: zone },
  { key: 'WRL_API_KEY', group: 'wrl', label: 'World Radio League API key', help: 'From World Radio League: Integrations, Developer API, Generate API key. It is shown once.', secret: true, check: lineText },
  { key: 'SYNC_AT', group: 'server', label: 'Nightly sync time', help: 'When the LoTW, QRZ, Club Log, HamQTH and World Radio League sync runs each night, local time (default 03:30).', restart: true, check: hhmm },
  { key: 'W1GIV_HOSTS', group: 'server', label: 'Site names', help: 'The names this site is reached by (for example w1giv.example.net). Requests naming another host are refused. Empty: any.', check: hosts },
  { key: 'W1GIV_WSJTX_ALLOW', group: 'server', label: 'Who may send WSJT-X traffic', help: 'Addresses allowed to talk to the WSJT-X link. Default: private networks.', check: nets }, // gitleaks:allow (a variable name)
  { key: 'W1GIV_WSJTX_ADVERTISE', group: 'server', label: 'Address WSJT-X sends to', help: 'This server\'s address as the station computer sees it, shown in the setup steps.', check: hosts }, // gitleaks:allow (a variable name)
  { key: 'KUMA_PUSH_URL', group: 'server', label: 'Monitor push address', help: 'Called with status=up or down after each nightly sync (Uptime Kuma and the like).', check: url },
  { key: 'W1GIV_DXCLUSTER', group: 'feeds', label: 'DX cluster', help: 'host:port of a DX cluster for live spots (default dxc.ve7cc.net:23), or off. Several, comma-separated: the next is tried when one fails or stays silent after login.', restart: true, check: hostPorts },
  { key: 'W1GIV_RBN', group: 'feeds', label: 'Reverse Beacon Network', help: '1 adds skimmer spots heard near you and who hears you.', restart: true, check: flag },
  { key: 'W1GIV_POTA', group: 'feeds', label: 'POTA spots', help: '0 stops polling Parks on the Air activator spots.', restart: true, check: flag },
  { key: 'HAMALERT_USERNAME', group: 'feeds', label: 'HamAlert username', help: 'The account name you log in to hamalert.org with. Your triggers there decide which alerts come: they show on Spots, with a sound and a notice.', check: lineText },
  { key: 'HAMALERT_PASSWORD', group: 'feeds', label: 'HamAlert password', help: 'The hamalert.org password, sent only to HamAlert\'s own telnet server (hamalert.org port 7300), which takes it unencrypted: use one you use nowhere else. Under 128 characters.', secret: true, check: lineText },
  { key: 'W1GIV_NET_DIRECTORY_CSV', group: 'feeds', label: 'Net directory sheet', help: 'A published sheet of nets (CSV address) in the CAND format.', restart: true, check: urlOrFile },
  { key: 'W1GIV_HAMFEST_CSV', group: 'feeds', label: 'Hamfest sheet', help: 'A published sheet of hamfests (CSV address).', restart: true, check: urlOrFile }, // gitleaks:allow (a variable name)
];
const DEFS = new Map(SETTINGS.map((d) => [d.key, d]));

interface Stored { values: Record<string, string>; secrets: Record<string, string> }

export class SettingsStore {
  readonly file: string;
  readonly keyFile: string;
  /** Keys the real environment set when the server started: those win and are not changed here. */
  readonly fromEnv: Set<string>;
  /** Secrets that could not be read (secret.key lost or replaced). */
  unreadable: string[] = [];

  constructor(readonly dataDir: string, env: NodeJS.ProcessEnv = process.env) {
    this.file = join(dataDir, 'settings.json');
    this.keyFile = join(dataDir, 'secret.key');
    this.fromEnv = new Set(SETTINGS.map((d) => d.key).filter((k) => (env[k] ?? '') !== ''));
  }

  private read(): Stored {
    if (!existsSync(this.file)) return { values: {}, secrets: {} };
    const s = JSON.parse(readFileSync(this.file, 'utf8')) as Partial<Stored>;
    return { values: s.values ?? {}, secrets: s.secrets ?? {} };
  }

  private write(s: Stored): void {
    mkdirSync(this.dataDir, { recursive: true });
    const tmp = `${this.file}.${process.pid}.tmp`;
    writeFileSync(tmp, JSON.stringify(s, null, 2) + '\n', { mode: 0o600 });
    renameSync(tmp, this.file);
  }

  private key(make: boolean): Buffer | null {
    if (existsSync(this.keyFile)) {
      const k = readFileSync(this.keyFile);
      return k.length === 32 ? k : null;
    }
    if (!make) return null;
    mkdirSync(this.dataDir, { recursive: true });
    const k = randomBytes(32);
    writeFileSync(this.keyFile, k, { mode: 0o600, flag: 'wx' });
    try { chmodSync(this.keyFile, 0o600); } catch { /* not ours to change */ }
    return k;
  }

  private seal(plain: string): string {
    const iv = randomBytes(12), c = createCipheriv('aes-256-gcm', this.key(true)!, iv);
    const body = Buffer.concat([c.update(plain, 'utf8'), c.final()]);
    return `${iv.toString('base64url')}.${c.getAuthTag().toString('base64url')}.${body.toString('base64url')}`;
  }

  private open(sealed: string): string | null {
    const k = this.key(false);
    if (!k) return null;
    try {
      const [iv, tag, body] = sealed.split('.').map((x) => Buffer.from(x, 'base64url'));
      const d = createDecipheriv('aes-256-gcm', k, iv!);
      d.setAuthTag(tag!);
      return Buffer.concat([d.update(body!), d.final()]).toString('utf8');
    } catch { return null; }
  }

  /** Every stored setting, secrets opened. */
  all(): Record<string, string> {
    const s = this.read(), out: Record<string, string> = { ...s.values };
    this.unreadable = [];
    for (const [k, v] of Object.entries(s.secrets)) { const p = this.open(v); if (p === null) this.unreadable.push(k); else out[k] = p; }
    return out;
  }

  /**
   * Change settings: a value sets, '' or null clears. Refuses keys set by the environment, keys it does not know and
   * values that fail their check, all before anything is written. Returns the keys that changed.
   */
  set(changes: Record<string, string | null>): string[] {
    for (const [k, v] of Object.entries(changes)) {
      const d = DEFS.get(k);
      if (!d) throw new SettingError(`${k} is not a setting the app can change`);
      if (this.fromEnv.has(k)) throw new SettingError(`${d.label} is set by the server's environment (${k}); change it there`);
      const why = v ? d.check?.(v.trim()) : null;
      if (why) throw new SettingError(`${d.label}: ${why}`);
    }
    const s = this.read(), changed: string[] = [];
    for (const [k, raw] of Object.entries(changes)) {
      const v = (raw ?? '').trim(), d = DEFS.get(k)!;
      const had = d.secret ? (s.secrets[k] !== undefined ? this.open(s.secrets[k]!) : undefined) : s.values[k];
      if ((had ?? '') === v) continue;
      changed.push(k);
      delete s.values[k]; delete s.secrets[k];
      if (v) { if (d.secret) s.secrets[k] = this.seal(v); else s.values[k] = v; }
    }
    if (changed.length) this.write(s);
    return changed;
  }

  /** What the page shows: where each value comes from, the value itself unless it is a secret. */
  describe(env: NodeJS.ProcessEnv = process.env) {
    const stored = this.all();
    return SETTINGS.map((d) => {
      const source = this.fromEnv.has(d.key) ? 'environment' : stored[d.key] ? 'app' : this.unreadable.includes(d.key) ? 'unreadable' : 'unset';
      const v = source === 'environment' ? env[d.key] ?? '' : stored[d.key] ?? '';
      return {
        key: d.key, group: d.group, label: d.label, help: d.help, secret: !!d.secret, restart: !!d.restart, choices: d.choices, source,
        value: d.secret ? undefined : v || undefined,
        // the last four of a short one would be most of it
        hint: d.secret && v.length >= 8 ? `…${v.slice(-4)}` : undefined,
      };
    });
  }
}

export class SettingError extends Error {}

const stores = new Map<string, SettingsStore>();
/**
 * The one store for a data folder. The server registers its own before it puts stored values into the environment;
 * one made later would take those values for the environment's own.
 */
export function registerStore(store: SettingsStore): SettingsStore { stores.set(store.dataDir, store); return store; }
export const storeFor = (dataDir: string) => stores.get(dataDir) ?? registerStore(new SettingsStore(dataDir));

/**
 * Put the stored settings into the environment, under whatever the environment already holds. Called once, before
 * the configuration is read, so every part of the server sees one set of values whichever way they were made.
 */
export function applyStoredSettings(store: SettingsStore, env: NodeJS.ProcessEnv = process.env): void {
  for (const [k, v] of Object.entries(store.all())) if (!store.fromEnv.has(k) && DEFS.has(k)) env[k] = v;
}

/** After a change on the page: the environment follows the store for every key it does not hold itself. */
export function applyChanges(store: SettingsStore, changed: string[], env: NodeJS.ProcessEnv = process.env): void {
  const now = store.all();
  for (const k of changed) { if (store.fromEnv.has(k)) continue; if (now[k]) env[k] = now[k]; else delete env[k]; }
}

/** A passphrase for the certificate key or its backup, when the operator did not choose one. */
export const makePassphrase = () => randomBytes(24).toString('base64url');
