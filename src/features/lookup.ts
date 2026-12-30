// Callsign lookup: who holds a call and where, merged from several providers, each field labelled with its source.
//
//   GET /api/lookup/:call      (URL-encode a slash; ?refresh=1 skips the cache)
//
// Providers, by priority when they disagree:
//   qrz      QRZ XML (QRZ_USERNAME / QRZ_PASSWORD), worldwide, with grid. Unused until both are set.
//   fcc      a local FCC amateur license build (W1GIV_LICENSES_DIR): sharded gzipped JSON, read from disk.
//   callook  callook.info, for US calls when the local build has nothing (none configured, or not in it).
//   cty      the DXCC resolver (src/features/dxcc.ts): country, zones and continent for any call.
// QRZ also gives the QSL picture (LoTW, eQSL, paper, manager, attention line), contact details, photo and time offset;
// the result carries them as fields plus a `qsl` summary, the envelope `address` and the `qrzUrl`.
// Remote answers are cached in lookup_cache for 30 days, "not found" for 3 days; errors are not cached. The local
// build is read directly (it is on disk and rebuilt often), so it is never cached.
import { readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { gunzipSync } from 'node:zlib';
import type { Log } from '../db.js';
import { resolveCall, usCqZone, type Resolved } from './dxcc.js';
import { lookupChanged, openCdata } from '../extras.js';
import { rustInternal, rustOwns } from '../owns.js';
import { Reply, type Feature } from './types.js';
import { readJson, readText, safeFetch, secretFetch, SMALL } from '../net.js';

export type LookupSource = 'qrz' | 'fcc' | 'callook' | 'cty';

export interface LookupFields {
  name?: string; street?: string; city?: string; state?: string; zip?: string; county?: string; country?: string;
  grid?: string; lat?: number; lon?: number;
  licenseClass?: string; licenseStatus?: string; granted?: string; expires?: string; previousCall?: string;
  dxcc?: number; entity?: string; cqz?: number; ituz?: number; continent?: string;
  /** QSL manager's callsign, when QRZ qslmgr names one ("QSL via K9ABC"). */
  qslVia?: string;
  /** QRZ qslmgr when it is a request in words, not a manager ("VIA BUREAU", "LOTW OR DIRECT WITH SASE"). */
  qslNote?: string;
  /** QRZ lotw / eqsl / mqsl: accepts LoTW, accepts eQSL, returns paper cards. Absent when unknown. */
  qslLotw?: boolean; qslEqsl?: boolean; qslPaper?: boolean;
  /** QRZ attn: the attention line, printed above the rest of the mailing address. */
  attn?: string;
  email?: string;
  /** Web page (QRZ url). */
  web?: string;
  /** Full URL of the primary photo on QRZ (image). */
  photo?: string;
  /** Other calls the same person uses (QRZ aliases). */
  aliases?: string[];
  iota?: string;
  /** QRZ TimeZone, e.g. "Central". */
  timeZone?: string;
  /** Hours from UTC (QRZ GMTOffset), e.g. -6 or 5.5. */
  utcOffset?: number;
}
export type LookupField = keyof LookupFields;

export interface SourceStatus {
  source: LookupSource;
  status: 'found' | 'not found' | 'error' | 'skipped';
  /** When a cached answer was fetched (absent: fetched or read just now). */
  cachedAt?: string;
  detail?: string;
}

export interface LookupResult extends LookupFields {
  call: string;
  /** The licensed call behind a portable one (W1AW for VP2E/W1AW or W1AW/P); absent when the same. */
  homeCall?: string;
  /** A license provider knew the call (cty alone does not count). */
  found: boolean;
  /** Which provider each field came from. */
  from: Partial<Record<LookupField, LookupSource>>;
  /** Notes on single fields, e.g. grid: "from geocoded address". */
  notes: Partial<Record<LookupField, string>>;
  sources: SourceStatus[];
  /** The call's page on QRZ.com (the licensed call behind a portable one). */
  qrzUrl: string;
  /** The QSL picture in one place; each part's provider is in `from` (qslLotw, qslEqsl, qslPaper, qslVia, attn). */
  qsl: QslPrefs;
  /** The mailing address as printed on an envelope, attention line first, all from one provider. Absent without a street. */
  address?: { lines: string[]; from: LookupSource };
}

export interface QslPrefs { lotw?: boolean; eqsl?: boolean; paper?: boolean; manager?: string; note?: string; attn?: string }

/** `raw`: the provider's own record, kept in the cache so a newer mapping can be applied to old answers. */
interface Hit { fields: LookupFields; notes?: Partial<Record<LookupField, string>>; raw?: Record<string, string> }

const UA = 'w1giv-station-manager';
const DAY = 86400_000;
const TTL_FOUND = 30 * DAY;
const TTL_MISSING = 3 * DAY;
const PRIORITY: LookupSource[] = ['qrz', 'fcc', 'callook', 'cty'];

// ── helpers ─────────────────────────────────────────────────────────────

/** FNV-1a 32-bit, the shard hash of the license build. */
export function fnv(s: string): number {
  let h = 0x811c9dc5;
  for (let i = 0; i < s.length; i++) { h ^= s.charCodeAt(i); h = Math.imul(h, 0x01000193); }
  return h >>> 0;
}

/** "PAUL F MACDONALD" to "Paul F Macdonald"; mixed case as typed is kept. */
export function titleCase(s: string): string {
  if (s !== s.toUpperCase()) return s.trim();
  return s.toLowerCase().replace(/(^|[\s\-'.(/])([a-z])/g, (_m, a: string, b: string) => a + b.toUpperCase())
    .replace(/\b(Ii|Iii|Iv|Arrl|Arc|Hq|Ares|Races|Usa)\b/g, (w) => w.toUpperCase()).replace(/\s+\.$/, '').trim();
}

const CLASS: Record<string, string> = { T: 'Technician', G: 'General', E: 'Amateur Extra', A: 'Advanced', N: 'Novice', P: 'Technician Plus' };
const STATUS: Record<string, string> = { A: 'Active', C: 'Cancelled', E: 'Expired', T: 'Terminated' };

/** DXCC entities whose amateur licenses the FCC issues: USA, Alaska, Hawaii, Puerto Rico and the other territories. */
const FCC_DXCC = new Set([291, 6, 110, 202, 285, 9, 103, 166, 105, 43, 182, 515, 20, 123, 138, 174, 197, 297]);

/** The licensed call inside a portable one: the part that looks like a full call (prefix, digit, letters). */
export function homeCall(call: string): string {
  const parts = call.split('/').filter((p) => p && !/^(P|M|MM|AM|QRP|QRPP|A|B|LH|AE|AG|KT|J|\d)$/.test(p));
  if (parts.length === 0) return call;
  if (parts.length === 1) return parts[0]!;
  // VP2E/W1AW: the longer part; on a tie the one with more letters after its digit (W1AW over VP2E).
  const tail = (p: string) => p.match(/\d([A-Z]*)$/)?.[1]?.length ?? 0;
  return parts.slice().sort((a, b) => b.length - a.length || tail(b) - tail(a))[0]!;
}

// ── local FCC license build ────────────────────────────────────────────

interface Manifest { build: string; shards: Record<string, { n?: number }> }
interface PlaceRecord { s: string; cur?: number; latest?: number; withheld?: number; d?: Record<string, string> }
interface Place {
  b: string; a?: { st?: string; c?: string; s?: string; z?: string };
  people?: { p: string; n?: { k?: string; first?: string; middle?: string; last?: string; sfx?: string; org?: string; d?: string }; r?: PlaceRecord[] }[];
}

/**
 * Reads the license build: manifest.json names the build; `<build>/<index>/<fnv(key) % n>.json.gz` holds a JSON
 * object per shard. `ids` maps a call to rows [type, placeKey, personSlug, src, recordId]; `places` maps a placeKey
 * to its address and the people licensed there with their records.
 */
export class LicenseStore {
  private man: Manifest | null = null;
  private manAt = 0;
  private shards = new Map<string, Record<string, unknown>>();

  constructor(readonly dir: string) {}

  /** The manifest, re-read when the file changes (a new build). Null when the build is missing. */
  manifest(): Manifest | null {
    try {
      const file = join(this.dir, 'manifest.json');
      const m = statSync(file).mtimeMs;
      if (!this.man || m !== this.manAt) {
        const man = JSON.parse(readFileSync(file, 'utf8')) as Manifest;
        if (!man.build || !man.shards?.ids?.n || !man.shards?.places?.n) throw new Error('manifest without ids/places shards');
        this.man = man; this.manAt = m; this.shards.clear();
      }
      return this.man;
    } catch {
      this.man = null;
      return null;
    }
  }

  private shard(index: 'ids' | 'places', key: string): Record<string, unknown> {
    const man = this.man!;
    const file = join(this.dir, man.build, index, `${fnv(key) % man.shards[index]!.n!}.json.gz`);
    let s = this.shards.get(file);
    if (s) { this.shards.delete(file); this.shards.set(file, s); return s; }
    s = JSON.parse(gunzipSync(readFileSync(file)).toString('utf8')) as Record<string, unknown>;
    this.shards.set(file, s);
    if (this.shards.size > 24) this.shards.delete(this.shards.keys().next().value!);
    return s;
  }

  /** The license record for a call, or null when the build does not have it. Throws if the build is unreadable. */
  lookup(call: string): Hit | null {
    if (!this.manifest()) throw new Error(`no license build in ${this.dir}`);
    const rows = (this.shard('ids', call)[call] ?? []) as unknown[][];
    const found: { place: Place; person: NonNullable<Place['people']>[number]; rec: PlaceRecord }[] = [];
    for (const [type, placeKey, slug, src] of rows) {
      if (type !== 'call' || src !== 'am' || typeof placeKey !== 'string') continue;
      const place = this.shard('places', placeKey)[placeKey] as Place | undefined;
      const person = place?.people?.find((p) => p.p === slug);
      for (const rec of person?.r ?? []) if (rec.s === 'am' && rec.d?.call === call) found.push({ place: place!, person: person!, rec });
    }
    if (!found.length) return null;
    // The current record first, then an active one, then the latest grant.
    const score = (r: PlaceRecord) => (r.cur ? 4 : 0) + (r.d?.st === 'A' ? 2 : 0) + (r.latest ? 1 : 0);
    found.sort((a, b) => score(b.rec) - score(a.rec) || String(b.rec.d?.g ?? '').localeCompare(String(a.rec.d?.g ?? '')));
    const { place, person, rec } = found[0]!;
    const n = person.n ?? {};
    const name = n.d ? n.d : n.k === 'o' ? n.org ?? '' : [n.first, n.middle, n.last, n.sfx].filter(Boolean).join(' ');
    const d = rec.d ?? {};
    const a = place.a ?? {};
    const fields: LookupFields = {
      name: name ? titleCase(name) : undefined,
      // A licensee who asked the FCC to withhold the address keeps only the state.
      street: !rec.withheld && a.st ? titleCase(a.st) : undefined,
      city: !rec.withheld && a.c ? titleCase(a.c) : undefined,
      state: a.s || undefined,
      zip: !rec.withheld && a.z ? a.z : undefined,
      licenseClass: d.cls ? CLASS[d.cls] ?? d.cls : undefined,
      licenseStatus: d.st ? STATUS[d.st] ?? d.st : undefined,
      granted: d.g || undefined,
      expires: d.e || undefined,
      previousCall: d.pc || undefined,
    };
    return { fields };
  }
}

let store: LicenseStore | null = null;
function licenseStore(dir: string): LicenseStore {
  if (!store || store.dir !== dir) store = new LicenseStore(dir);
  return store;
}

// ── callook.info ───────────────────────────────────────────────────────

/** callook.info JSON to fields; null for INVALID (no such call). Throws on anything else unexpected. */
export function parseCallook(json: unknown): Hit | null {
  const j = json as {
    status?: string; name?: string; current?: { callsign?: string; operClass?: string }; previous?: { callsign?: string };
    address?: { line1?: string; line2?: string }; location?: { latitude?: string; longitude?: string; gridsquare?: string };
    otherInfo?: { grantDate?: string; expiryDate?: string };
  };
  if (j?.status === 'INVALID') return null;
  if (j?.status !== 'VALID') throw new Error(`callook status ${j?.status ?? 'missing'}`);
  const m = (j.address?.line2 ?? '').match(/^(.*?),\s*([A-Z]{2})\s+(\d{5})/);
  const date = (s?: string) => { const x = s?.match(/^(\d{2})\/(\d{2})\/(\d{4})$/); return x ? `${x[3]}-${x[1]}-${x[2]}` : undefined; };
  const cls = j.current?.operClass ? titleCase(j.current.operClass) : undefined;
  const lat = Number(j.location?.latitude), lon = Number(j.location?.longitude);
  const fields: LookupFields = {
    name: j.name ? titleCase(j.name) : undefined,
    street: j.address?.line1 ? titleCase(j.address.line1) : undefined,
    city: m ? titleCase(m[1]!) : undefined, state: m?.[2], zip: m?.[3],
    grid: j.location?.gridsquare || undefined,
    lat: Number.isFinite(lat) && j.location?.latitude ? lat : undefined,
    lon: Number.isFinite(lon) && j.location?.longitude ? lon : undefined,
    licenseClass: cls === 'Extra' ? 'Amateur Extra' : cls,
    licenseStatus: 'Active',
    granted: date(j.otherInfo?.grantDate), expires: date(j.otherInfo?.expiryDate),
    previousCall: j.previous?.callsign || undefined,
  };
  return { fields, notes: fields.grid ? { grid: 'from geocoded address' } : undefined };
}

async function callook(call: string, f: typeof fetch): Promise<Hit | null> {
  const base = process.env.W1GIV_CALLOOK_URL || 'https://callook.info';
  const res = await safeFetch(`${base}/${encodeURIComponent(call)}/json`, { headers: { 'User-Agent': UA }, signal: AbortSignal.timeout(15_000) }, f);
  if (!res.ok) throw new Error(`callook HTTP ${res.status}`);
  return parseCallook(await readJson(res, SMALL));
}

// ── QRZ XML ────────────────────────────────────────────────────────────

const QRZ_URL = () => process.env.W1GIV_QRZ_XML_URL || 'https://xmldata.qrz.com/xml/current/';

export interface QrzParsed { key?: string; error?: string; message?: string; callsign?: Record<string, string> }

/**
 * `<name>value</name>` pairs, the first close of the same name ending each. Where each name closes is found once:
 * searching the rest for every open tag grows with the square of the answer.
 */
function tags(s: string): [string, string][] {
  const closes = new Map<string, number[]>();
  for (const m of s.matchAll(/<\/(\w+)>/g)) { const a = closes.get(m[1]!); if (a) a.push(m.index); else closes.set(m[1]!, [m.index]); }
  const out: [string, string][] = [];
  let next = 0;
  for (const m of s.matchAll(/<(\w+)>/g)) {
    if (m.index < next) continue;
    const name = m[1]!, start = m.index + m[0].length, at = closes.get(name);
    if (!at) continue;
    let lo = 0, hi = at.length;
    while (lo < hi) { const mid = (lo + hi) >> 1; if (at[mid]! < start) lo = mid + 1; else hi = mid; }
    const end = at[lo];
    if (end === undefined) continue;
    out.push([name, s.slice(start, end)]);
    next = end + name.length + 3;
  }
  return out;
}

/** The parts of a QRZ XML reply the client needs: session key, error, message and the Callsign record. */
export function parseQrz(xml: string): QrzParsed {
  const dec = (s: string) => openCdata(s).replace(/&lt;/g, '<').replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"').replace(/&apos;|&#39;/g, "'").replace(/&amp;/g, '&').trim();
  const block = (tag: string, s: string) => s.match(new RegExp(`<${tag}>([\\s\\S]*?)</${tag}>`))?.[1];
  const session = block('Session', xml) ?? '';
  const out: QrzParsed = {};
  const key = block('Key', session), error = block('Error', session), message = block('Message', session);
  if (key) out.key = dec(key);
  if (error) out.error = dec(error);
  if (message) out.message = dec(message);
  const cs = block('Callsign', xml);
  if (cs) {
    out.callsign = {};
    for (const [name, value] of tags(cs)) out.callsign[name] = dec(value);
  }
  return out;
}

/** QRZ yes/no flags: 1 or Y is yes, 0 or N is no, anything else (blank) unknown. */
export function qrzFlag(s?: string): boolean | undefined {
  const v = (s ?? '').trim().toUpperCase();
  return v === '1' || v === 'Y' ? true : v === '0' || v === 'N' ? false : undefined;
}

/** A QSL manager worth printing: "NONE", "N/A", "-" and the like mean there is none. */
const manager = (s?: string) => { const v = (s ?? '').trim(); return v && !/^(none|no|n\/?a|-+|\.)$/i.test(v) ? v : undefined; };

/**
 * QRZ's qslmgr is free text: a manager's call ("K9ABC", "QSL VIA EA5XX"), or a request in words ("VIA BUREAU",
 * "US STATIONS PLEASE QSL VIA LOTW OR DIRECT WITH SASE", "eQSL"). Only a callsign is a manager; the rest is a note.
 * The station's own call is never its own manager.
 */
export function parseQslmgr(text: string | undefined, own?: string): { manager?: string; note?: string } {
  const v = manager(text);
  if (!v) return {};
  const up = v.toUpperCase();
  const CALL = /\b((?:[A-Z0-9]{1,3}\/)?(?:[A-Z]{1,2}\d{1,2}|\d[A-Z]\d?)[A-Z]{1,4}(?:\/[A-Z0-9]{1,3})?)\b/g;
  const calls = [...up.matchAll(CALL)].map((m) => m[1]!).filter((c) => /\d/.test(c) && c !== (own ?? '').toUpperCase());
  const afterVia = up.match(/\bVIA\s+([A-Z0-9/]+)/)?.[1];
  const pick = calls.find((c) => c === afterVia) ?? calls[0];
  const rest = pick ? up.replace(pick, '').replace(/\b(QSL|VIA|MGR|MANAGER|PSE|PLS|PLEASE)\b/g, '').replace(/[\s.,:;-]+/g, '') : up;
  // a lone call (with "QSL via" around it) is the manager; a sentence that only mentions a call keeps its words
  if (pick && rest.length <= 6) return { manager: pick };
  return pick ? { manager: pick, note: v } : { note: v };
}

/** A QRZ Callsign record to fields. */
export function qrzFields(c: Record<string, string>): Hit {
  const num = (s?: string) => (s && /^\d+$/.test(s) ? Number(s) : undefined);
  const flt = (s?: string) => (s && s.trim() !== '' && Number.isFinite(Number(s)) ? Number(s) : undefined);
  const url = (s?: string) => (s && /^https?:\/\//i.test(s.trim()) ? s.trim() : undefined);
  const aliases = (c.aliases ?? '').split(/[,\s]+/).map((a) => a.trim().toUpperCase()).filter(Boolean);
  const name = c.name_fmt || [c.nickname || c.fname, c.name].filter(Boolean).join(' ');
  const fields: LookupFields = {
    name: name ? titleCase(name) : undefined,
    street: c.addr1 || undefined, qslVia: parseQslmgr(c.qslmgr, c.call).manager, qslNote: parseQslmgr(c.qslmgr, c.call).note,
    city: c.addr2 || undefined, state: c.state || undefined, zip: c.zip || undefined, county: c.county || undefined,
    country: c.country || c.land || undefined,
    grid: c.grid || undefined, lat: flt(c.lat), lon: flt(c.lon),
    licenseClass: c.class ? CLASS[c.class] ?? c.class : undefined,
    granted: c.efdate && c.efdate !== '0000-00-00' ? c.efdate : undefined,
    expires: c.expdate && c.expdate !== '0000-00-00' ? c.expdate : undefined,
    previousCall: c.p_call || undefined,
    dxcc: num(c.dxcc), cqz: num(c.cqzone), ituz: num(c.ituzone),
    qslLotw: qrzFlag(c.lotw), qslEqsl: qrzFlag(c.eqsl), qslPaper: qrzFlag(c.mqsl),
    attn: c.attn?.trim() || undefined, email: c.email?.trim() || undefined, web: url(c.url), photo: url(c.image),
    aliases: aliases.length ? aliases : undefined, iota: c.iota?.trim() || undefined,
    timeZone: c.TimeZone?.trim() || undefined, utcOffset: flt(c.GMTOffset),
  };
  for (const k of Object.keys(fields) as LookupField[]) if (fields[k] === undefined) delete fields[k];
  const geo = c.geoloc;
  return { fields, raw: c, notes: fields.grid && geo && geo !== 'user' ? { grid: `QRZ location from ${geo}` } : undefined };
}

/**
 * An error text of QRZ's with the password and the session key taken out, however they are written: it is shown on the
 * page, kept and logged, and QRZ (or whatever answers in its place) can repeat back what it was sent.
 */
export function redact(text: string, secrets: (string | null)[]): string {
  const forms = new Set<string>();
  for (const s of secrets) {
    if (!s) continue;
    for (const f of [s, new URLSearchParams({ s }).toString().slice(2), encodeURIComponent(s)]) {
      forms.add(f);
      forms.add(f.replace(/%[0-9A-F]{2}/g, (x) => x.toLowerCase()));
    }
  }
  return [...forms].sort((a, b) => b.length - a.length).reduce((t, f) => t.split(f).join('[hidden]'), text);
}

/** QRZ XML client: logs in once, keeps the session key, logs in again when QRZ says the session is gone. */
export class Qrz {
  private key: string | null = null;
  constructor(private user: string, private pass: string, private f: typeof fetch = fetch) {}

  private async get(params: Record<string, string>): Promise<QrzParsed> {
    const res = await secretFetch(`${QRZ_URL()}?${new URLSearchParams(params)}`, { headers: { 'User-Agent': UA }, signal: AbortSignal.timeout(15_000) }, this.f);
    if (!res.ok) throw new Error(`QRZ HTTP ${res.status}`);
    return parseQrz(await readText(res, SMALL));
  }

  private async login(): Promise<void> {
    const p = await this.get({ username: this.user, password: this.pass, agent: UA });
    if (!p.key) throw new Error(`QRZ login: ${redact(p.error ?? 'no session key', [this.pass])}`);
    this.key = p.key;
  }

  /** The record for a call, or null when QRZ does not know it. */
  async lookup(call: string): Promise<Hit | null> {
    if (!this.key) await this.login();
    let p = await this.get({ s: this.key!, callsign: call });
    if (!p.callsign && p.error && /session|timeout|invalid key|password/i.test(p.error)) {
      this.key = null;
      await this.login();
      p = await this.get({ s: this.key!, callsign: call });
    }
    if (p.callsign) return qrzFields(p.callsign);
    if (p.error && /not found/i.test(p.error)) return null;
    throw new Error(`QRZ: ${redact(p.error ?? 'no record and no error', [this.pass, this.key])}`);
  }
}

let qrzClient: Qrz | null = null;
let qrzCreds = '';
function qrzFor(user: string, pass: string, f: typeof fetch): Qrz {
  if (!qrzClient || qrzCreds !== `${user}\n${pass}` || f !== fetch) { qrzClient = new Qrz(user, pass, f); qrzCreds = `${user}\n${pass}`; }
  return qrzClient;
}

/**
 * QRZ asked through the Rust server, which holds the one session when it owns `lookup` (W1GIV_RUST_OWNS). Never falls
 * back to asking here: that would be a second session.
 */
async function rustQrz(call: string): Promise<Hit | null> {
  const r = rustInternal();
  if (!r) throw new Error('the Rust server asks QRZ, and W1GIV_RUST_URL is not set');
  // longer than a login, a query, a new login and the query again (15 s each)
  const res = await secretFetch(`${r.url}/api/internal/qrz-lookup?call=${encodeURIComponent(call)}`,
    { method: 'POST', headers: { 'x-w1giv-internal': r.token }, signal: AbortSignal.timeout(75_000) });
  if (!res.ok) throw new Error(`the Rust server answered ${res.status}`);
  const b = (await readJson(res, SMALL)) as { hit?: Hit | null; error?: string };
  if (b.error !== undefined) throw new Error(b.error);
  return b.hit ?? null;
}

// ── cty ────────────────────────────────────────────────────────────────

/** cty's answer; for a US call with a known state the CQ zone comes from the state (cty has one zone for all of the USA). */
function ctyFields(r: Resolved, state?: string): Hit {
  const z = r.dxcc === 291 && state ? usCqZone(state) : undefined;
  return {
    fields: { country: r.entity, dxcc: r.dxcc, entity: r.entity, cqz: z ?? r.cqz, ituz: r.ituz, continent: r.cont },
    notes: z ? { cqz: `from the state (${state})` } : undefined,
  };
}

// ── cache and merge ────────────────────────────────────────────────────

const SCHEMA = `
CREATE TABLE IF NOT EXISTS lookup_cache (
  call TEXT NOT NULL,
  source TEXT NOT NULL,
  at TEXT NOT NULL,
  found INTEGER NOT NULL,
  data TEXT,
  PRIMARY KEY (call, source)
);`;

/**
 * `revive` re-maps a cached hit with today's mapping; null means the cached answer is too old to re-map (no raw
 * record) and is fetched again, though it still serves when the provider is down.
 */
async function cached(log: Log, call: string, source: LookupSource, now: Date, refresh: boolean, get: () => Promise<Hit | null>,
  revive: (h: Hit) => Hit | null = (h) => h): Promise<{ hit: Hit | null; status: SourceStatus }> {
  const row = log.db.prepare('SELECT at, found, data FROM lookup_cache WHERE call = ? AND source = ?').get(call, source) as
    { at: string; found: number; data: string | null } | undefined;
  if (row && !refresh && now.getTime() - Date.parse(row.at) < (row.found ? TTL_FOUND : TTL_MISSING)) {
    const hit = row.found ? revive(JSON.parse(row.data!) as Hit) : null;
    if (!row.found || hit) return { hit, status: { source, status: row.found ? 'found' : 'not found', cachedAt: row.at } };
  }
  try {
    const hit = await get();
    log.db.prepare(
      `INSERT INTO lookup_cache (call, source, at, found, data) VALUES (?, ?, ?, ?, ?)
       ON CONFLICT(call, source) DO UPDATE SET at = excluded.at, found = excluded.found, data = excluded.data`,
    ).run(call, source, now.toISOString(), hit ? 1 : 0, hit ? JSON.stringify(hit) : null);
    lookupChanged(log);
    return { hit, status: { source, status: hit ? 'found' : 'not found' } };
  } catch (e) {
    // A stale answer beats none when the provider is down.
    if (row?.found) { const old = JSON.parse(row.data!) as Hit; return { hit: revive(old) ?? old, status: { source, status: 'found', cachedAt: row.at, detail: `refresh failed: ${(e as Error).message}` } }; }
    return { hit: null, status: { source, status: 'error', detail: (e as Error).message } };
  }
}

/** Fold provider answers into one result: for each field the first provider in PRIORITY that has it. */
export function merge(call: string, hits: Partial<Record<LookupSource, Hit | null>>, sources: SourceStatus[], home?: string): LookupResult {
  const out: LookupResult = {
    call, ...(home && home !== call ? { homeCall: home } : {}), found: false, from: {}, notes: {}, sources,
    qrzUrl: `https://www.qrz.com/db/${encodeURIComponent(home || call)}`, qsl: {},
  };
  for (const src of PRIORITY) {
    const h = hits[src];
    if (!h) continue;
    if (src !== 'cty') out.found = true;
    for (const [k, v] of Object.entries(h.fields) as [LookupField, unknown][]) {
      if (v === undefined || v === '' || out.from[k]) continue;
      (out as unknown as Record<string, unknown>)[k] = v;
      out.from[k] = src;
      const note = h.notes?.[k];
      if (note) out.notes[k] = note;
    }
  }
  // Coordinates belong with the grid they came with.
  if (out.from.lat && out.from.grid && out.from.lat !== out.from.grid) { delete out.lat; delete out.lon; delete out.from.lat; delete out.from.lon; }
  const q: QslPrefs = { lotw: out.qslLotw, eqsl: out.qslEqsl, paper: out.qslPaper, manager: out.qslVia, note: out.qslNote, attn: out.attn };
  for (const k of Object.keys(q) as (keyof QslPrefs)[]) if (q[k] === undefined) delete q[k];
  out.qsl = q;
  const addr = mailingAddress(hits);
  if (addr) out.address = addr;
  return out;
}

/**
 * The envelope address from the first provider (by priority) that has a street, never a mix of two: attention line,
 * name, street, city/state/ZIP, then the country unless it is the United States.
 */
export function mailingAddress(hits: Partial<Record<LookupSource, Hit | null>>): { lines: string[]; from: LookupSource } | undefined {
  for (const src of PRIORITY) {
    const f = hits[src]?.fields;
    if (!f?.street) continue;
    const country = f.country ?? hits.cty?.fields.country;
    const lines = [f.attn, f.name, f.street, [f.city, [f.state, f.zip].filter(Boolean).join(' ')].filter(Boolean).join(', '),
      country && !/^(united states|usa)$/i.test(country) ? country : ''];
    return { lines: lines.filter((l): l is string => !!l && !!l.trim()), from: src };
  }
  return undefined;
}

export interface LookupOptions {
  fetch?: typeof fetch;
  now?: Date;
  refresh?: boolean;
  /** Defaults from env: W1GIV_LICENSES_DIR, QRZ_USERNAME, QRZ_PASSWORD, W1GIV_CALLOOK ("off" disables). */
  licensesDir?: string;
  qrz?: { user: string; pass: string } | null;
  callook?: boolean;
}

/** Look a call up through every provider that applies. */
export async function lookupCall(log: Log, input: string, opts: LookupOptions = {}): Promise<LookupResult> {
  const call = input.toUpperCase().trim();
  const home = homeCall(call);
  const f = opts.fetch ?? fetch;
  const now = opts.now ?? new Date();
  const refresh = !!opts.refresh;
  // W1GIV_FAKE_NOW marks a demo run (README screenshots from invented data): no real person's record may show up,
  // so the license providers stay off unless a caller passes them explicitly.
  const demo = !!process.env.W1GIV_FAKE_NOW;
  const dir = opts.licensesDir ?? (demo ? '' : process.env.W1GIV_LICENSES_DIR?.trim() ?? '');
  const qrz = opts.qrz !== undefined ? opts.qrz
    : !demo && process.env.QRZ_USERNAME && process.env.QRZ_PASSWORD ? { user: process.env.QRZ_USERNAME, pass: process.env.QRZ_PASSWORD } : null;
  const useCallook = opts.callook ?? (!demo && process.env.W1GIV_CALLOOK?.trim() !== 'off');

  const hits: Partial<Record<LookupSource, Hit | null>> = {};
  const status: SourceStatus[] = [];
  const resolved = resolveCall(log, call);
  // Whether the licensed (home) call is FCC-issued: VP2E/W1AW operates from Anguilla on a US license.
  const homeEntity = home === call ? resolved : resolveCall(log, home);
  const usCall = homeEntity ? FCC_DXCC.has(homeEntity.dxcc) : /^[AKNW]/.test(home);

  const viaRust = opts.qrz === undefined && !opts.fetch && rustOwns('lookup');
  const qrzP = qrz ? cached(log, home, 'qrz', now, refresh, () => (viaRust ? rustQrz(home) : qrzFor(qrz.user, qrz.pass, f).lookup(home)), (h) => (h.raw ? qrzFields(h.raw) : null))
    : Promise.resolve({ hit: null, status: { source: 'qrz', status: 'skipped', detail: 'QRZ_USERNAME and QRZ_PASSWORD not set' } as SourceStatus });

  let fcc: SourceStatus;
  if (!dir) fcc = { source: 'fcc', status: 'skipped', detail: 'W1GIV_LICENSES_DIR not set' };
  else if (!usCall) fcc = { source: 'fcc', status: 'skipped', detail: 'not an FCC-issued call' };
  else {
    try {
      hits.fcc = licenseStore(dir).lookup(home);
      fcc = { source: 'fcc', status: hits.fcc ? 'found' : 'not found' };
    } catch (e) {
      fcc = { source: 'fcc', status: 'error', detail: (e as Error).message };
    }
  }
  status.push(fcc);

  let ck: SourceStatus;
  if (hits.fcc) ck = { source: 'callook', status: 'skipped', detail: 'local license data had the call' };
  else if (!usCall) ck = { source: 'callook', status: 'skipped', detail: 'not an FCC-issued call' };
  else if (!useCallook) ck = { source: 'callook', status: 'skipped', detail: 'W1GIV_CALLOOK=off' };
  else {
    const r = await cached(log, home, 'callook', now, refresh, () => callook(home, f));
    hits.callook = r.hit; ck = r.status;
  }
  status.push(ck);

  const q = await qrzP;
  hits.qrz = q.hit;
  status.unshift(q.status);

  if (resolved) { hits.cty = ctyFields(resolved, resolved === homeEntity ? hits.fcc?.fields.state ?? hits.callook?.fields.state : undefined); status.push({ source: 'cty', status: 'found', detail: `${resolved.entity} (${resolved.matched})` }); }
  else status.push({ source: 'cty', status: 'not found', detail: /\/(MM|AM)$/.test(call) ? 'maritime or aeronautical mobile' : 'no DXCC prefix matches' });
  return merge(call, hits, status, home);
}

/**
 * What the cache already says about a call, at once and without asking anyone: null unless QRZ has answered for it
 * before. `stale`: old enough to be asked again.
 */
export function lookupCached(log: Log, input: string): { result: LookupResult; stale: boolean } | null {
  if (process.env.W1GIV_FAKE_NOW) return null; // a demo shows no real record
  const call = input.toUpperCase().trim(), home = homeCall(call);
  const row = log.db.prepare("SELECT at, data FROM lookup_cache WHERE call = ? AND source = 'qrz' AND found = 1").get(home) as { at: string; data: string | null } | undefined;
  if (!row?.data) return null;
  let hit: Hit | null;
  try { const h = JSON.parse(row.data) as Hit; hit = h.raw ? qrzFields(h.raw) : h; } catch { return null; }
  const resolved = resolveCall(log, call);
  const hits = { qrz: hit, ...(resolved ? { cty: ctyFields(resolved, undefined) } : {}) };
  return { result: merge(call, hits, [{ source: 'qrz', status: 'found', cachedAt: row.at }], home), stale: Date.now() - Date.parse(row.at) > TTL_FOUND };
}

export const lookup: Feature = {
  name: 'lookup',
  schema: SCHEMA,
  routes: [{
    method: 'GET',
    path: /^\/api\/lookup\/(?<call>.+)$/,
    handle: async ({ log, params, url }) => {
      let call: string;
      try { call = decodeURIComponent(params.call!).toUpperCase().trim(); } catch { return new Reply(400, { error: 'bad callsign' }); }
      if (!/^[A-Z0-9/]{3,20}$/.test(call) || !/\d/.test(call)) return new Reply(400, { error: 'bad callsign' });
      // the providers' own records stay in the cache: the page gets the merged fields only
      const { raw: _raw, ...out } = (await lookupCall(log, call, { refresh: url.searchParams.get('refresh') === '1' })) as LookupResult & { raw?: unknown };
      return out;
    },
  }],
};
