#!/usr/bin/env node
// A stand-in for tqsl-crq in the sync tests: what it does is set in $TQSLDIR/fake.json, and every call is written
// to $TQSLDIR/calls.jsonl (with the ADIF it was given to sign and the station_data it found). Invented data only.
import { readFileSync, writeFileSync, appendFileSync, existsSync } from 'node:fs';
import { basename, join } from 'node:path';

const dir = process.env.TQSLDIR ?? '';
const cfg = existsSync(join(dir, 'fake.json')) ? JSON.parse(readFileSync(join(dir, 'fake.json'), 'utf8')) : {};
const [cmd, ...args] = process.argv.slice(2);
const rec = { cmd, args: args.map((a) => (a.includes('/') ? basename(a) : a)), key: !!process.env.TQSL_KEY_PASSWORD, home: !!process.env.HOME };
const log = () => appendFileSync(join(dir, 'calls.jsonl'), JSON.stringify(rec) + '\n');

if (cmd === 'list') {
  log();
  for (const l of cfg.certs ?? []) process.stdout.write(l + '\n');
  process.exit(cfg.listCode ?? 0);
}
if (cmd === 'sign') {
  const [input, out] = args;
  const adif = readFileSync(input, 'utf8');
  rec.adif = adif;
  rec.station_data = existsSync(join(dir, 'station_data')) ? readFileSync(join(dir, 'station_data'), 'utf8') : null;
  log();
  if (cfg.sqlOnSign) {
    // a QSO changes while it is being signed
    const { DatabaseSync } = await import('node:sqlite');
    const db = new DatabaseSync(join(dir, '..', 'w1giv.sqlite'), { timeout: 10000 });
    db.exec(cfg.sqlOnSign);
    db.close();
  }
  const sign = cfg.sign ?? {};
  const code = sign.code ?? 0;
  if (sign.stdout) process.stdout.write(sign.stdout);
  if (sign.stderr) process.stderr.write(sign.stderr);
  if (code === 0 || code === 9) {
    const recs = adif.split(/<eor>/i).slice(0, -1);
    let n = 0, text = '';
    for (const r of recs) {
      n++;
      if (code === 9 && sign.skipEvery && n % sign.skipEvery === 0) continue;
      const get = (k) => { const m = new RegExp(`<${k}:(\\d+)[^>]*>`, 'i').exec(r); return m ? r.slice(m.index + m[0].length, m.index + m[0].length + Number(m[1])) : ''; };
      const d = get('QSO_DATE'), t = get('TIME_ON').padEnd(6, '0');
      const date = `${d.slice(0, 4)}-${d.slice(4, 6)}-${d.slice(6, 8)}`, time = `${t.slice(0, 2)}:${t.slice(2, 4)}:${t.slice(4, 6)}Z`;
      const f = (k, v) => `<${k}:${v.length}>${v}`;
      text += `<Rec_Type:8>tCONTACT\n${f('CALL', get('CALL'))}\n${f('BAND', get('BAND'))}\n${f('QSO_DATE', date)}\n${f('QSO_TIME', time)}\n`;
    }
    if (!sign.noFile) writeFileSync(out, text || '');
  }
  process.exit(code);
}
log();
if (cmd === 'import' && cfg.import?.stdout) process.stdout.write(cfg.import.stdout);
if (cmd === 'import' && cfg.import?.password && process.env.P12_PASSWORD !== cfg.import.password) process.exit(1);
process.exit(cfg[cmd]?.code ?? 0);
