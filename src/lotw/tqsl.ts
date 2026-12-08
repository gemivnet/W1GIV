// Signing and uploading with TQSL, ARRL's own client, run headless.
//
// TQSL is a wxWidgets program even in batch mode, so it runs under xvfb-run. Its data directory (TQSLDIR) holds
// the callsign certificate, the private key (encrypted with TQSL_KEY_PASSWORD) and station_data, the station
// locations. This module writes station_data from stations.yaml, so the TQSL locations always match the
// station profiles here.
//
// Certificate jobs that TQSL only offers in its GUI (making a request, exporting a backup) go through the small
// tqsl-crq helper built from native/tqsl-crq.cpp against tqsllib.

import { spawn } from 'node:child_process';
import { mkdirSync, writeFileSync, readFileSync, existsSync, mkdtempSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import type { Config, Station } from '../config.js';
import { writeAdif, type AdifRecord } from '../adif.js';

// TQSL exit codes (apps/tqslapp.h).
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
    // A TQSL dialog nobody can click would otherwise hang the job forever. TQSL runs under xvfb-run, so the
    // timeout kills the whole process group (xvfb-run, Xvfb and tqsl), not only the wrapper.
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

/** Run the tqsl binary, wrapped in xvfb-run when configured. */
function tqsl(cfg: Config, args: string[]): Promise<RunResult> {
  mkdirSync(cfg.tqslDir, { recursive: true });
  const env = tqslEnv(cfg);
  return cfg.tqsl.xvfb ? run('xvfb-run', ['-a', cfg.tqsl.binary, ...args], env) : run(cfg.tqsl.binary, args, env);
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
}

/**
 * Sign and upload ADIF records from one station location. `station.callsign` is the call of the certificate that
 * signs (sync picks the base call, W1GIV, for a W1GIV/M or W1GIV/P profile with no certificate of its own), and
 * every record's STATION_CALLSIGN is set to it: TQSL skips records whose call is not the certificate's, and LoTW
 * matches on the call the other station logged, which is the base call.
 */
export async function signAndUpload(cfg: Config, station: Station, records: AdifRecord[]): Promise<UploadOutcome> {
  if (!station.tqslLocation) throw new Error(`station ${station.id} has no tqsl_location`);
  if (!cfg.tqsl.keyPassword) throw new Error('TQSL_KEY_PASSWORD is not set');
  writeStationData(cfg, [station]);
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-upload-'));
  try {
    const file = join(dir, `${station.id}.adi`);
    writeFileSync(file, writeAdif(records.map((r) => ({ ...uploadRecord(r), STATION_CALLSIGN: station.callsign }))), { mode: 0o600 });
    // -x batch, -d no date dialog, -a compliant (sign the QSOs that match the location, skip the rest),
    // -u upload, -c/-l pick the certificate and location. The passphrase goes through -p because TQSL has no
    // other non-interactive way; it only exists inside this container.
    const r = await tqsl(cfg, ['-x', '-d', '-u', '-a', 'compliant', '-c', station.callsign, '-l', station.tqslLocation,
      '-p', cfg.tqsl.keyPassword, file]);
    const output = (r.stdout + r.stderr).replaceAll(cfg.tqsl.keyPassword, '***').trim();
    // 0 uploaded; 14 means LoTW already has them. 8 (none signed) and 9 (some skipped) are duplicates in TQSL's own
    // upload history or out of range: counted ok, the caller marks the batch uploaded and lets the LoTW pull and
    // the 72-hour stuck check sort out which really arrived (see sync.ts).
    const ok = [0, 8, 9, 14].includes(r.code);
    return { ok, code: r.code, meaning: TQSL_EXIT[r.code] ?? `exit ${r.code}`, output };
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
