// Signing and uploading for LoTW through tqsllib, ARRL's library, with no GUI.
//
// The TQSL data directory (TQSLDIR) holds the callsign certificate, the private key (encrypted with
// TQSL_KEY_PASSWORD) and station_data, the station locations. This module writes station_data from stations.yaml,
// so the locations always match the station profiles here. Every job (certificate request, list, backup, import,
// signing) goes through the small tqsl-crq helper built from native/tqsl-crq.cpp: the TQSL program itself opens
// dialogs or crashes when run without a screen.

import { spawn } from 'node:child_process';
import { mkdirSync, writeFileSync, readFileSync, existsSync, mkdtempSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { gzipSync } from 'node:zlib';
import type { Config, Station } from '../config.js';
import { writeAdif, type AdifRecord } from '../adif.js';
import { readText, secretFetch, SMALL } from '../net.js';

// TQSL's exit codes (apps/tqslapp.h); the helper and the upload use the same numbers.
export const TQSL_EXIT: Record<number, string> = {
  0: 'success', 1: 'cancelled', 2: 'rejected by LoTW', 3: 'unexpected response from LoTW', 4: 'TQSL error',
  5: 'TQSL library error (certificate or key)', 6: 'could not open input', 7: 'could not open output',
  8: 'no QSOs to sign (all duplicates or out of range)', 9: 'some QSOs skipped (duplicates or out of range)',
  10: 'command error', 11: 'connection to LoTW failed', 12: 'unknown error', 13: 'LoTW busy',
  14: 'already uploaded', 15: 'wrong key passphrase',
};

export interface RunResult {
  code: number;
  stdout: string;
  stderr: string;
}

export function run(cmd: string, args: string[], env: NodeJS.ProcessEnv, input?: string, timeoutMs = 10 * 60 * 1000): Promise<RunResult> {
  return new Promise((resolve, reject) => {
    // A stuck helper must not hang the job forever: the timeout kills its whole process group.
    const p = spawn(cmd, args, { env, stdio: ['pipe', 'pipe', 'pipe'], detached: true });
    const timer = setTimeout(() => {
      try { process.kill(-p.pid!, 'SIGKILL'); } catch { /* already gone */ }
    }, timeoutMs);
    let stdout = '';
    let stderr = '';
    p.stdout.on('data', (d) => (stdout += d));
    p.stderr.on('data', (d) => (stderr += d));
    p.on('error', (e) => { clearTimeout(timer); reject(new Error(`${cmd}: ${e.message}`)); });
    p.on('close', (code) => { clearTimeout(timer); resolve({ code: code ?? -1, stdout, stderr }); });
    if (input !== undefined) p.stdin.end(input);
    else p.stdin.end();
  });
}

function tqslEnv(cfg: Config, extra: NodeJS.ProcessEnv = {}): NodeJS.ProcessEnv {
  return { PATH: process.env.PATH, HOME: process.env.HOME ?? '/tmp', TQSLDIR: cfg.tqslDir, ...extra };
}

function xmlEscape(s: string): string {
  return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
}

/** station_data XML for every station that uploads. */
export function stationDataXml(stations: Station[]): string {
  const blocks = stations
    .filter((s) => s.upload && s.tqslLocation)
    .map((s) => {
      const f: [string, string | number | undefined][] = [
        ['CALL', s.callsign], ['DXCC', s.dxcc], ['GRIDSQUARE', s.grid], ['ITUZ', s.ituZone], ['CQZ', s.cqZone],
        ['US_STATE', s.dxcc === 291 || s.dxcc === 6 || s.dxcc === 110 ? s.state : undefined],
        ['US_COUNTY', s.dxcc === 291 || s.dxcc === 6 || s.dxcc === 110 ? s.county : undefined],
      ];
      const inner = f
        .filter(([, v]) => v !== undefined && v !== '')
        .map(([k, v]) => `    <${k}>${xmlEscape(String(v))}</${k}>`)
        .join('\n');
      return `  <StationData name="${xmlEscape(s.tqslLocation!)}">\n${inner}\n  </StationData>`;
    });
  return `<?xml version="1.0" encoding="UTF-8"?>\n<StationDataFile>\n${blocks.join('\n')}\n</StationDataFile>\n`;
}

/** Write station_data; `extra` adds locations made on the fly (a mobile profile's location for one grid). */
export function writeStationData(cfg: Config, extra: Station[] = []): string {
  mkdirSync(cfg.tqslDir, { recursive: true });
  const path = join(cfg.tqslDir, 'station_data');
  // A mobile profile has no single location of its own; its per-grid locations come in as `extra`.
  // An extra location replaces a profile's own of the same name: it carries the call actually signing (the base
  // call for a /P profile without its own certificate) and lets an archive's last queued QSOs out.
  const names = new Set(extra.map((s) => s.tqslLocation));
  const base = cfg.stations.filter((s) => s.kind !== 'mobile' && !names.has(s.tqslLocation));
  const xml = stationDataXml([...base, ...extra]);
  if (!existsSync(path) || readFileSync(path, 'utf8') !== xml) writeFileSync(path, xml, { mode: 0o600 });
  return path;
}

/** The fields LoTW needs from each QSO; everything else stays in the local log. */
export function uploadRecord(fields: AdifRecord): AdifRecord {
  const keep = ['CALL', 'BAND', 'BAND_RX', 'MODE', 'SUBMODE', 'FREQ', 'FREQ_RX', 'QSO_DATE', 'TIME_ON', 'PROP_MODE',
    'SAT_NAME', 'STATION_CALLSIGN'];
  const out: AdifRecord = {};
  for (const k of keep) if (fields[k]) out[k] = fields[k]!;
  return out;
}

export interface UploadOutcome {
  ok: boolean;
  code: number;
  meaning: string;
  output: string;
  /** The upload failed and LoTW certainly does not have it: it refused it, or was never reached. */
  refused?: boolean;
}

/** LoTW's upload endpoint and the answer markers TQSL itself reads (apps/tqsl_prefs.h). */
export const UPLOAD_PATH = '/lotw/upload';
const UPL_STATUS = /<!-- \.UPL\.\s*([^-]+?)\s*-->/;
const UPL_MESSAGE = /<!-- \.UPLMESSAGE\.\s*([\s\S]+?)\s*-->/;

/**
 * Sign ADIF records from one station location and upload them. `station.callsign` is the call of the certificate
 * that signs (sync picks the base call, W1GIV, for a W1GIV/M or W1GIV/P profile with no certificate of its own),
 * and every record's STATION_CALLSIGN is set to it: tqsllib skips records whose call is not the certificate's, and
 * LoTW matches on the call the other station logged, which is the base call.
 *
 * Signing goes through the tqsl-crq helper (tqsllib, no GUI): TQSL 2.8's batch mode still builds a progress dialog
 * and crashes without a window (2026-12-08, SIGSEGV in wxDialog). The helper takes the key passphrase from its
 * environment, never the command line. The signed log is gzipped and posted to LoTW like TQSL does (field upfile).
 * Codes follow TQSL's exits: 0 uploaded, 8 nothing to sign, 9 uploaded with some records skipped, 2 rejected,
 * 3 unexpected answer, 11 connection failed, 5 and 15 key problems.
 */
/** The connection was never made, so nothing went out. */
const neverSent = (e: unknown): boolean =>
  /^(ECONNREFUSED|ENOTFOUND|EAI_AGAIN|ENETUNREACH|EHOSTUNREACH|UND_ERR_CONNECT_TIMEOUT)$/.test(String((e as { cause?: { code?: string } } | null)?.cause?.code));

export async function signAndUpload(cfg: Config, station: Station, records: AdifRecord[], fetchImpl: typeof fetch = fetch): Promise<UploadOutcome> {
  if (!station.tqslLocation) throw new Error(`station ${station.id} has no tqsl_location`);
  if (!cfg.tqsl.keyPassword) throw new Error('TQSL_KEY_PASSWORD is not set');
  writeStationData(cfg, [station]);
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-upload-'));
  try {
    const file = join(dir, `${station.id}.adi`);
    const out = join(dir, `${station.id}.tq8`);
    writeFileSync(file, writeAdif(records.map((r) => ({ ...uploadRecord(r), STATION_CALLSIGN: station.callsign }))), { mode: 0o600 });
    const r = await run(cfg.tqsl.helper, ['sign', file, out, station.tqslLocation, station.callsign],
      tqslEnv(cfg, { TQSL_KEY_PASSWORD: cfg.tqsl.keyPassword }), undefined, 5 * 60_000);
    const signOut = (r.stdout + r.stderr).trim();
    if (r.code !== 0 && r.code !== 9) {
      // 8: nothing signable (all out of the certificate's range): counted ok, nothing sent
      return { ok: r.code === 8, code: r.code, meaning: TQSL_EXIT[r.code] ?? `exit ${r.code}`, output: signOut };
    }
    const body = new FormData();
    body.append('upfile', new Blob([gzipSync(readFileSync(out), { level: 9 })], { type: 'application/octet-stream' }), `${station.id}.tq8`);
    let text: string;
    try {
      const res = await secretFetch(`${cfg.lotw.baseUrl}${UPLOAD_PATH}`, { method: 'POST', body, signal: AbortSignal.timeout(120_000) }, fetchImpl);
      text = await readText(res, SMALL);
      if (!res.ok) return { ok: false, refused: res.status < 500 || res.status === 503, code: res.status === 503 ? 13 : 3, meaning: `LoTW answered HTTP ${res.status}`, output: `${signOut}\n${text.slice(0, 500)}` };
    } catch (e) {
      return { ok: false, refused: neverSent(e), code: 11, meaning: TQSL_EXIT[11]!, output: `${signOut}\n${(e as Error).message}` };
    }
    const status = text.match(UPL_STATUS)?.[1]?.trim().toLowerCase();
    const message = text.match(UPL_MESSAGE)?.[1]?.trim() ?? '';
    const output = [signOut, message].filter(Boolean).join('\n');
    if (status === 'accepted') return { ok: true, code: r.code, meaning: r.code === 9 ? TQSL_EXIT[9]! : 'uploaded', output };
    if (status) return { ok: false, refused: true, code: 2, meaning: TQSL_EXIT[2]!, output };
    return { ok: false, code: 3, meaning: TQSL_EXIT[3]!, output: `${output}\n${text.slice(0, 500)}` };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/** Install a .tq6 (signed certificate from ARRL) or a .p12 backup, through tqsllib (no dialogs). */
export async function importCertificate(cfg: Config, file: string): Promise<RunResult> {
  mkdirSync(cfg.tqslDir, { recursive: true });
  return run(cfg.tqsl.helper, ['import', file], tqslEnv(cfg, {
    TQSL_KEY_PASSWORD: cfg.tqsl.keyPassword ?? '', P12_PASSWORD: cfg.p12Password ?? '',
  }), undefined, 60_000);
}

export interface CertInfo {
  call: string;
  dxcc: number;
  status: string;
  serial?: string;
  qsoFrom?: string;
  qsoTo?: string;
  expires?: string;
}

export async function listCertificates(cfg: Config): Promise<CertInfo[]> {
  mkdirSync(cfg.tqslDir, { recursive: true });
  const r = await run(cfg.tqsl.helper, ['list'], tqslEnv(cfg));
  if (r.code !== 0) throw new Error(`tqsl-crq list failed: ${r.stderr.trim()}`);
  return r.stdout
    .split('\n')
    .filter(Boolean)
    .map((line) => {
      const [call, ...kv] = line.split('\t');
      const m = Object.fromEntries(kv.map((p) => p.split('=', 2) as [string, string]));
      return {
        call: call!, dxcc: Number(m.dxcc), status: m.status ?? '?', serial: m.serial, qsoFrom: m.qso_from,
        qsoTo: m.qso_to, expires: m.expires,
      };
    });
}

export interface CertRequest {
  call: string; name: string; addr1: string; addr2?: string; city: string; state: string; zip: string;
  country?: string; email: string; dxcc: number; notBefore: string; notAfter?: string;
}

export async function createCertRequest(cfg: Config, req: CertRequest, out: string): Promise<RunResult> {
  if (!cfg.tqsl.keyPassword) throw new Error('TQSL_KEY_PASSWORD is not set');
  mkdirSync(cfg.tqslDir, { recursive: true });
  return run(cfg.tqsl.helper, ['request', out], tqslEnv(cfg, {
    CRQ_CALL: req.call, CRQ_NAME: req.name, CRQ_ADDR1: req.addr1, CRQ_ADDR2: req.addr2 ?? '', CRQ_CITY: req.city,
    CRQ_STATE: req.state, CRQ_ZIP: req.zip, CRQ_COUNTRY: req.country ?? 'USA', CRQ_EMAIL: req.email,
    CRQ_DXCC: String(req.dxcc), CRQ_NOT_BEFORE: req.notBefore, CRQ_NOT_AFTER: req.notAfter ?? '',
    TQSL_KEY_PASSWORD: cfg.tqsl.keyPassword,
  }));
}

export async function exportBackup(cfg: Config, out: string, p12Password: string, call?: string): Promise<RunResult> {
  if (!cfg.tqsl.keyPassword) throw new Error('TQSL_KEY_PASSWORD is not set');
  return run(cfg.tqsl.helper, call ? ['export', out, call] : ['export', out], tqslEnv(cfg, {
    TQSL_KEY_PASSWORD: cfg.tqsl.keyPassword, P12_PASSWORD: p12Password,
  }));
}
