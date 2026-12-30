// Certificate inbox: drop ARRL's signed certificate (.tq6) or a .p12 backup into the inbox folder and the server
// installs it, writes a fresh .p12 backup of certificate + key, and runs an upload. Files are never modified or
// deleted (the inbox may be a read-only mount); a file is handled once, remembered by its SHA-256.

import { createHash } from 'node:crypto';
import { readdirSync, statSync, mkdirSync, openSync, readSync, closeSync } from 'node:fs';
import { join } from 'node:path';
import { gunzipSync } from 'node:zlib';
import type { Config } from './config.js';
import type { Log } from './db.js';
import { importCertificate, exportBackup, listCertificates } from './lotw/tqsl.js';

export interface InboxResult {
  file: string;
  ok: boolean;
  detail: string;
}

// Real certificates are a few kilobytes. tqsllib unpacks a .tq6 without a limit, so it is measured here first.
const MAX_P12 = 256 * 1024, MAX_TQ6 = 2 * 1024 * 1024;

/** At most `limit` + 1 bytes of a file: enough to tell that it is too large without holding it. */
function head(path: string, limit: number): Buffer {
  const fd = openSync(path, 'r'), buf = Buffer.alloc(limit + 1);
  try {
    let n = 0, got = 0;
    while (n < buf.length && (got = readSync(fd, buf, n, buf.length - n, null)) > 0) n += got;
    return buf.subarray(0, n);
  } finally { closeSync(fd); }
}

/** Why a file is not handed to tqsllib, or null. A .tq6 is XML, usually gzipped, and must bring a certificate. */
export function certificateRefusal(name: string, bytes: Buffer): string | null {
  const p12 = /\.p12$/i.test(name);
  if (bytes.length > (p12 ? MAX_P12 : MAX_TQ6)) return 'the file is too large to be a certificate';
  if (p12) return null;
  let xml = bytes;
  if (bytes[0] === 0x1f && bytes[1] === 0x8b) {
    try { xml = gunzipSync(bytes, { maxOutputLength: MAX_TQ6 }); } catch (e) {
      return (e as NodeJS.ErrnoException).code === 'ERR_BUFFER_TOO_LARGE' ? 'the file unpacks to more than any certificate holds' : 'the file cannot be unpacked';
    }
  }
  return /<usercert[\s/>]/.test(xml.toString('latin1')) ? null : 'the file holds no certificate of yours (send the .tq6 ARRL sent you)';
}

export async function processInbox(cfg: Config, log: Log, opts: { p12Password?: string; backupDir?: string } = {}): Promise<InboxResult[]> {
  // the watched folder (often a read-only share) and the data folder's own inbox, where the setup page puts uploads
  const files: { name: string; path: string }[] = [];
  for (const dir of [cfg.inboxDir, join(cfg.dataDir, 'inbox')]) {
    if (!dir) continue;
    let names: string[];
    try { names = readdirSync(dir); } catch { continue; }
    for (const name of names.filter((n) => /\.(tq6|p12)$/i.test(n)).sort()) files.push({ name, path: join(dir, name) });
  }
  const out: InboxResult[] = [];
  for (const { name, path } of files) {
    if (!statSync(path).isFile()) continue;
    const bytes = head(path, MAX_TQ6);
    const sha = createHash('sha256').update(bytes).digest('hex');
    const key = `inbox.${sha}`;
    const seen = log.getState(key);
    if (seen) {
      const prev = JSON.parse(seen) as { ok: boolean; at: string };
      // Installed files are done; a failed one is tried again every 6 hours (a fixed password, a TQSL hiccup).
      if (prev.ok || Date.now() - Date.parse(prev.at) < 6 * 3600 * 1000) continue;
    }
    const refused = certificateRefusal(name, bytes);
    if (refused) {
      log.setState(key, JSON.stringify({ name, at: new Date().toISOString(), ok: false }));
      log.event('certificate', false, `could not install ${name}: ${refused}`);
      out.push({ file: name, ok: false, detail: refused });
      continue;
    }
    const r = await importCertificate(cfg, path);
    const text = (r.stdout + r.stderr).trim().slice(-2000);
    const certs = await listCertificates(cfg).catch(() => []);
    const active = certs.filter((c) => c.status === 'active');
    // A backup of a certificate that is already in the store is answered "Duplicate Callsign certificate" with a
    // non-zero code: that is done, not a failure, as long as an active certificate is listed.
    const already = r.code !== 0 && /duplicate callsign certificate/i.test(text) && active.length > 0;
    const ok = (r.code === 0 || already) && active.length > 0;
    log.setState(key, JSON.stringify({ name, at: new Date().toISOString(), ok, code: r.code }));
    const have = active.map((c) => `${c.call} until ${c.expires}`).join(', ');
    log.event('certificate', ok, ok ? `${already ? 'already installed' : 'installed'} ${name}: ${have}` : `could not install ${name} (TQSL exit ${r.code})`, { output: text });
    let detail = ok ? (already ? 'already installed' : 'installed') : `TQSL exit ${r.code}: ${text}`;
    if (ok && opts.p12Password) {
      const backupDir = opts.backupDir ?? join(cfg.dataDir, 'backup');
      mkdirSync(backupDir, { recursive: true });
      const target = join(backupDir, `${active[0]!.call}-${new Date().toISOString().slice(0, 10)}.p12`);
      const b = await exportBackup(cfg, target, opts.p12Password, active[0]!.call);
      log.event('certificate', b.code === 0, b.code === 0 ? `backup written: ${target}` : `backup failed: ${b.stderr.trim()}`);
      detail += b.code === 0 ? `, backup ${target}` : ', backup FAILED';
    }
    out.push({ file: name, ok, detail });
  }
  return out;
}
