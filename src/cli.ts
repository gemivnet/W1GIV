#!/usr/bin/env node
// w1giv command line. Every command reads the same data directory and environment as the server.

import { Command } from 'commander';
import { dataDirOf, loadConfig, noStations } from './config.js';
import { applyStoredSettings, registerStore, SettingsStore } from './settings.js';
import { Log } from './db.js';
import { importAdif } from './importer.js';
import { readFileSync } from 'node:fs';
import { basename } from 'node:path';
import { flushDeferred, isBusy, shortWaits } from './dbsafe.js';
import { clearDead, releaseOwn, stopNewWork } from './locks.js';
import { stopThreads } from './offload.js';
import { stopTunes } from './features/tune.js';
import { stopAllMorse } from './features/rigs/index.js';
import { stopSend } from './features/sstv/index.js';
import { pull, upload } from './sync.js';
import { applySchemas, startFeatures } from './features/index.js';
import { createApp, schedule, runSync, statusReport, watchInbox, withLock } from './server.js';
import { processInbox } from './inbox.js';
import { writeAdif } from './adif.js';
import { createCertRequest, importCertificate, listCertificates, exportBackup, writeStationData } from './lotw/tqsl.js';
import { renderStatus, renderQsos } from './render.js';
import { qrzStatus, qrzSync } from './qrzlog/sync.js';
import { kickUploads } from './kick.js';
import { checkOwnsAgree, rustOwns, watchOwns } from './owns.js';
import { clublogStatus, clublogSync } from './clublog/sync.js';
import { CHECKS, hamqthStatus, hamqthSync } from './hamqth/sync.js';
import { wrlStatus, wrlSync } from './wrl/sync.js';
import { checkSchema, markSchema, SCHEMA_VERSION } from './schema.js';
import { VERSION } from './version.js';

// settings made in the web app go into the environment first, under anything the environment itself sets
applyStoredSettings(registerStore(new SettingsStore(dataDirOf())));
const cfg = loadConfig();
const open = () => {
  // a log from a newer W1GIV is refused; one from an older W1GIV is copied aside before this version changes it
  const was = checkSchema(cfg.dbPath, VERSION);
  if (was.backup) console.log(`upgrading the log from schema ${was.found} to ${SCHEMA_VERSION}; the copy from before is ${was.backup}`);
  const l = new Log(cfg.dbPath, cfg.stations); applySchemas(l); markSchema(l.db); return l;
};
/** The log, for a command that may file, delete or upload QSOs by their station. */
const openToChange = () => { const l = open(), why = noStations(cfg, l); if (why) { l.close(); throw new Error(why); } return l; };
const program = new Command('w1giv').description('Ham station manager backend: local log, LoTW sync, API').version(VERSION);

program.command('serve').description('run the API and the nightly LoTW sync').action(async () => {
  await checkOwnsAgree(); // W1GIV_RUST_OWNS: stop here when the Rust server was told something else
  watchOwns();
  process.env.W1GIV_SERVING = '1'; // live jobs (the QRZ upload after a new QSO) run only under serve
  const log = openToChange();
  writeStationData(cfg);
  const changed = log.reassign();
  if (changed) console.log(`stations.yaml applied: ${changed} QSOs changed station or upload state`);
  const dead = clearDead(log);
  if (dead.length) console.log(`released what a stopped run held: ${dead.join(', ')}`);
  shortWaits(log); // from here on this thread also runs the radio's safety rules
  const stop = startFeatures(cfg, log);
  kickUploads(cfg, log, 60_000); // a QSO logged just before a restart lost its timer: upload what is pending
  const server = createApp(cfg, log).listen(cfg.port, cfg.host, () => {
    console.log(`w1giv listening on ${cfg.host}:${cfg.port}, nightly sync at ${cfg.syncAt} (${Intl.DateTimeFormat().resolvedOptions().timeZone})`);
  });
  // A stray rejection in a background job is logged, not fatal: one feed failing must not take the log down.
  process.on('unhandledRejection', (e) => console.error('unhandled:', e instanceof Error ? e.stack ?? e.message : e));
  // a job that ran into another program's lock on the log runs again later; anything else is a fault
  process.on('uncaughtException', (e) => { if (isBusy(e)) { console.error('log busy:', e.stack ?? e.message); return; } console.error(e); process.exit(1); });
  // docker stop: let the features stop (scanner, Doppler, WSJT-X socket) and close the database before exiting
  for (const sig of ['SIGTERM', 'SIGINT'] as const) {
    process.once(sig, async () => {
      stopNewWork(); // nothing more is started or sent while the rest is put away
      // a carrier must not outlive the server, nor a text in the radio's keyer
      await Promise.all([stopTunes(4000, log), Promise.race([Promise.all([stopAllMorse(log, { closing: true }), stopSend(log, 'the server is stopping')]), new Promise((r) => setTimeout(r, 7000))])]);
      log.db.exec('PRAGMA busy_timeout = 2000'); // what is still waiting to be written goes in now
      try { stop?.(); } catch (e) { console.error('stop:', (e as Error).message); }
      server.close();
      stopThreads(log);
      flushDeferred(log, true);
      try { releaseOwn(log); } catch (e) { console.error('locks:', (e as Error).message); }
      try { log.close(); } catch { /* already closed */ }
      process.exit(0);
    });
  }
  // the Rust server owns the sync, its schedule and the inbox (W1GIV_RUST_OWNS=sync): nothing of them starts here
  if (!rustOwns('sync')) { schedule(cfg, log); watchInbox(cfg, log); }
});

program.command('inbox').description('install any new certificate file from the inbox folder now').action(async () => {
  console.log(JSON.stringify(await processInbox(cfg, openToChange(), { p12Password: cfg.p12Password }), null, 2));
});

program.command('sync').description('pull from LoTW, upload what it is missing, pull again')
  .option('--no-upload', 'only pull')
  .action(async (o: { upload: boolean }) => {
    const log = openToChange();
    const r = await runSync(cfg, log, { upload: o.upload });
    console.log(JSON.stringify(r, null, 2));
    process.exitCode = r.ok ? 0 : 1;
  });

program.command('pull').description('download new QSOs and QSLs from LoTW').action(async () => {
  const log = openToChange();
  console.log(JSON.stringify(await withLock(log, 'sync', () => pull(cfg, log)), null, 2));
});

program.command('requeue').description('put QSOs TQSL called uploaded, but LoTW never showed, back in the queue')
  .option('--hours <n>', 'only those uploaded more than this long ago', '48')
  .action((o: { hours: string }) => console.log(`${open().requeueStuck(Number(o.hours))} QSOs queued again`));

program.command('upload').description('sign and upload QSOs LoTW does not have yet')
  .option('--dry-run', 'only count them')
  .action(async (o: { dryRun?: boolean }) => {
    const log = openToChange();
    const r = await withLock(log, 'sync', () => upload(cfg, log, { dryRun: o.dryRun }));
    console.log(JSON.stringify(r, null, 2));
    process.exitCode = r.every((u) => u.ok) ? 0 : 1;
  });

program.command('import').description('import ADIF files into the log (duplicates merge)')
  .argument('<files...>')
  .action(async (files: string[]) => {
    const log = openToChange();
    for (const f of files) console.log(JSON.stringify(await importAdif(log, readFileSync(f), `import:${basename(f)}`)));
  });

program.command('status').description('per-station summary').option('--json').action(async (o: { json?: boolean }) => {
  const s = await statusReport(cfg, open());
  console.log(o.json ? JSON.stringify(s, null, 2) : renderStatus(s));
});

program.command('qsos').description('list QSOs, newest first')
  .option('-s, --station <id>').option('-n, --limit <n>', 'how many', '20').option('--call <call>')
  .action((o: { station?: string; limit: string; call?: string }) => {
    console.log(renderQsos(open().qsos({ station: o.station, call: o.call, limit: Number(o.limit) })));
  });

program.command('export').description('write QSOs as ADIF to stdout').option('-s, --station <id>')
  .action((o: { station?: string }) => {
    process.stdout.write(writeAdif(open().qsos({ station: o.station }).reverse().map((r) => Log.fullFields(r))));
  });

program.command('stations').description('show station profiles and write TQSL station locations').action(() => {
  const path = writeStationData(cfg);
  for (const s of cfg.stations) {
    console.log(`${s.id.padEnd(10)} ${s.callsign} ${s.grid}  ${s.name}  ${s.from ?? '…'} to ${s.to ?? 'now'}  ${s.upload ? `uploads as TQSL location "${s.tqslLocation}"` : 'archive, no upload'}`);
  }
  console.log(`TQSL station locations: ${path}`);
});

program.command('reassign').description('re-run station assignment after editing stations.yaml').action(() => {
  console.log(`${openToChange().reassign()} QSOs changed station or upload state`);
});

const qrz = program.command('qrz').description('QRZ Logbook: one logbook per station profile (keys in QRZ_LOGBOOKS)');
qrz.command('sync').description('upload what each linked QRZ logbook is missing, then pull its confirmations')
  .option('-s, --station <id>', 'only this station')
  .option('--retry-errors', 'send QSOs QRZ refused before again')
  .action(async (o: { station?: string; retryErrors?: boolean }) => {
    if (!Object.keys(cfg.qrzLogbooks).length) throw new Error('no QRZ logbook is linked: set QRZ_LOGBOOKS (stationId=APIKEY, comma separated)');
    const r = await qrzSync(cfg, openToChange(), { station: o.station, retryErrors: o.retryErrors });
    console.log(JSON.stringify(r, null, 2));
    process.exitCode = r.ok ? 0 : 1;
  });
qrz.command('status').description('per station: linked or not, QSOs uploaded, confirmed, waiting, refused').option('--json')
  .action((o: { json?: boolean }) => {
    const s = qrzStatus(cfg, open());
    if (o.json) { console.log(JSON.stringify(s, null, 2)); return; }
    for (const b of s.stations) {
      const c = b.counts;
      const line = b.linked
        ? `linked (${b.keyHint})${b.book?.callsign ? ` book ${b.book.callsign}` : ''}  ${c.uploaded} uploaded, ${c.confirmed} confirmed, ${c.new} to upload, ${c.error} refused${c.skip ? `, ${c.skip} skipped` : ''}`
        : 'not linked: add its API key to QRZ_LOGBOOKS';
      console.log(`${b.station.padEnd(10)} ${line}${b.lastRun ? `  last run ${b.lastRun.at.slice(0, 16).replace('T', ' ')}${b.lastError ? `: ${b.lastError}` : ''}` : ''}`);
    }
  });

const clublog = program.command('clublog').description('Club Log: every QSO to the log of its profile\'s callsign (token in CLUBLOG_TOKEN)');
clublog.command('sync').description('upload what Club Log is missing or has an old version of, take off what left the log, read matches')
  .option('--retry-errors', 'send QSOs Club Log refused before again')
  .option('--allow-deletes', 'take many QSOs off Club Log in one run (more than 25 or 5% are held, in case a profile was dropped by mistake)')
  .action(async (o: { retryErrors?: boolean; allowDeletes?: boolean }) => {
    if (!cfg.clublogToken) throw new Error('Club Log is not linked: set CLUBLOG_TOKEN');
    const r = await clublogSync(cfg, openToChange(), { retryErrors: o.retryErrors, allowDeletes: o.allowDeletes, manual: true });
    console.log(JSON.stringify(r, null, 2));
    process.exitCode = r.ok ? 0 : 1;
  });
clublog.command('status').description('linked or not, QSOs uploaded, waiting, refused, matched').option('--json')
  .action((o: { json?: boolean }) => {
    const s = clublogStatus(cfg, open());
    if (o.json) { console.log(JSON.stringify(s, null, 2)); return; }
    if (!s.linked) { console.log('not linked: set CLUBLOG_TOKEN'); return; }
    const c = s.counts;
    console.log(`linked (${s.tokenHint}) ${s.calls.join(', ')}  ${c.uploaded} uploaded, ${c.waiting} to upload, ${c.error} refused, ${c.matched} matched${s.pendingDeletes ? `, ${s.pendingDeletes} to delete` : ''}`);
    if (s.tokenRefused) console.log('Club Log refused the token: automatic runs are stopped until it changes');
    if (s.holdUntil) console.log(`Club Log asked to wait until ${s.holdUntil}`);
    if (s.lastRun) console.log(`last run ${s.lastRun.finished.slice(0, 16).replace('T', ' ')}${s.lastRun.error ? `: ${s.lastRun.error}` : ''}`);
  });

const wrl = program.command('wrl').description('World Radio League: every QSO to one logbook of the account (WRL_API_KEY)');
wrl.command('sync').description('upload what World Radio League is missing or has an old version of, take off what left the log')
  .option('--retry-errors', 'send QSOs World Radio League refused before again')
  .option('--allow-deletes', 'take many QSOs off World Radio League in one run (more than 25 or 5% are held, in case a profile was dropped by mistake)')
  .action(async (o: { retryErrors?: boolean; allowDeletes?: boolean }) => {
    const r = await wrlSync(cfg, openToChange(), { ...o, manual: true });
    console.log(JSON.stringify(r, null, 2));
    process.exitCode = r.ok ? 0 : 1;
  });
wrl.command('status').description('linked or not, QSOs uploaded, waiting, refused').option('--json')
  .action((o: { json?: boolean }) => {
    const s = wrlStatus(cfg, open());
    if (o.json) { console.log(JSON.stringify(s, null, 2)); return; }
    if (!s.linked) { console.log('not linked: set WRL_API_KEY'); return; }
    console.log(`linked  ${s.counts.uploaded} uploaded, ${s.counts.waiting} to upload, ${s.counts.error} refused`);
    if (s.keyRefused) console.log('World Radio League refused the API key: automatic runs are stopped until it changes');
    if (s.holdUntil) console.log(`World Radio League asked to wait until ${s.holdUntil}`);
    if (s.lastRun) console.log(`last run ${s.lastRun.finished.slice(0, 16).replace('T', ' ')}${s.lastRun.error ? `: ${s.lastRun.error}` : ''}`);
  });

const hamqth = program.command('hamqth').description('HamQTH: every QSO to the log of its profile\'s callsign (HAMQTH_API_KEY, or HAMQTH_USERNAME and HAMQTH_PASSWORD)');
hamqth.command('sync').description('upload what HamQTH is missing or has an old version of, take off what left the log, look for our QSOs in the other stations\' logs')
  .option('--retry-errors', 'send QSOs HamQTH refused before again')
  .option('--allow-deletes', 'take many QSOs off HamQTH in one run (more than 25 or 5% are held, in case a profile was dropped by mistake)')
  .option('--replace', 'replace the whole log on HamQTH with this one, even a log W1GIV did not put there')
  .action(async (o: { retryErrors?: boolean; allowDeletes?: boolean; replace?: boolean }) => {
    const r = await hamqthSync(cfg, openToChange(), { ...o, manual: true, checks: CHECKS });
    console.log(JSON.stringify(r, null, 2));
    process.exitCode = r.ok ? 0 : 1;
  });
hamqth.command('status').description('linked or not, QSOs uploaded, waiting, refused, found in the other log').option('--json')
  .action((o: { json?: boolean }) => {
    const s = hamqthStatus(cfg, open());
    if (o.json) { console.log(JSON.stringify(s, null, 2)); return; }
    if (!s.linked) { console.log('not linked: set HAMQTH_API_KEY, or HAMQTH_USERNAME and HAMQTH_PASSWORD'); return; }
    const c = s.counts;
    console.log(`linked (${s.login}) ${s.calls.join(', ')}  ${c.uploaded} uploaded, ${c.waiting} to upload, ${c.error} refused, ${c.matched} in the other log`);
    if (s.loginRefused) console.log('HamQTH refused the login: automatic runs are stopped until it changes');
    if (s.holdUntil) console.log(`HamQTH asked to wait until ${s.holdUntil}`);
    if (s.lastRun) console.log(`last run ${s.lastRun.finished.slice(0, 16).replace('T', ' ')}${s.lastRun.error ? `: ${s.lastRun.error}` : ''}`);
  });

const cert = program.command('cert').description('LoTW callsign certificate');
cert.command('list').action(async () => console.log(JSON.stringify(await listCertificates(cfg), null, 2)));
cert.command('request').description('make a new key pair and a .tq5 request for ARRL (fields from CRQ_* env)')
  .argument('<out.tq5>')
  .action(async (out: string) => {
    const e = process.env;
    const need = ['CRQ_CALL', 'CRQ_NAME', 'CRQ_ADDR1', 'CRQ_CITY', 'CRQ_STATE', 'CRQ_ZIP', 'CRQ_EMAIL', 'CRQ_NOT_BEFORE'];
    const missing = need.filter((k) => !e[k]);
    if (missing.length) throw new Error(`missing ${missing.join(', ')}`);
    const r = await createCertRequest(cfg, {
      call: e.CRQ_CALL!, name: e.CRQ_NAME!, addr1: e.CRQ_ADDR1!, addr2: e.CRQ_ADDR2, city: e.CRQ_CITY!,
      state: e.CRQ_STATE!, zip: e.CRQ_ZIP!, country: e.CRQ_COUNTRY, email: e.CRQ_EMAIL!,
      dxcc: Number(e.CRQ_DXCC ?? 291), notBefore: e.CRQ_NOT_BEFORE!, notAfter: e.CRQ_NOT_AFTER,
    }, out);
    process.stdout.write(r.stdout); process.stderr.write(r.stderr);
    process.exitCode = r.code;
  });
cert.command('import').description('install the .tq6 ARRL sends back (or a .p12 backup)').argument('<file>')
  .action(async (file: string) => {
    const r = await importCertificate(cfg, file);
    process.stdout.write(r.stdout); process.stderr.write(r.stderr);
    process.exitCode = r.code;
  });
cert.command('backup').description('export certificate + key as .p12 (password from P12_PASSWORD)').argument('<out.p12>')
  .action(async (out: string) => {
    if (!process.env.P12_PASSWORD) throw new Error('P12_PASSWORD is not set');
    const r = await exportBackup(cfg, out, process.env.P12_PASSWORD);
    process.stdout.write(r.stdout); process.stderr.write(r.stderr);
    process.exitCode = r.code;
  });

program.parseAsync().catch((e: Error) => {
  console.error(`w1giv: ${e.message}`);
  process.exit(1);
});

