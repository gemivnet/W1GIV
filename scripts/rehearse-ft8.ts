// Rehearse an FT8 evening end to end against a running w1giv (BASE, WSJTX_PORT): pretend to be WSJT-X over UDP,
// check the rig answers and tunes, a decode shows up, a reply from the page reaches "WSJT-X", the logged QSO lands
// in the log under the right station and goes to QRZ. Use a scratch server with a fake QRZ, never prod.
import dgram from 'node:dgram';
import { encode, parse } from '../src/features/wsjtx.ts';

const BASE = process.env.BASE ?? 'http://127.0.0.1:5213';
const PORT = Number(process.env.WSJTX_PORT ?? 22237);
const ID = 'WSJT-X';
const H = { 'X-W1GIV': '1', 'content-type': 'application/json' };
const get = async (p: string) => { const r = await fetch(BASE + p); if (!r.ok) throw new Error(`${p}: ${r.status} ${await r.text()}`); return r.json() as Promise<any>; };
const post = async (p: string, b: unknown) => { const r = await fetch(BASE + p, { method: 'POST', headers: H, body: JSON.stringify(b) }); const t = await r.text(); if (!r.ok) throw new Error(`${p}: ${r.status} ${t}`); return JSON.parse(t); };
const ok = (c: unknown, m: string) => { if (!c) throw new Error(`FAIL: ${m}`); console.log(`ok  ${m}`); };
const wait = async (f: () => Promise<unknown>, ms: number, what: string) => { const t = Date.now(); for (;;) { const v = await f(); if (v) return v; if (Date.now() - t > ms) throw new Error(`FAIL: timed out: ${what}`); await new Promise((r) => setTimeout(r, 500)); } };

const sock = dgram.createSocket('udp4');
const got: ReturnType<typeof parse>[] = [];
sock.on('message', (m) => got.push(parse(m)));
await new Promise<void>((r) => sock.bind(0, '127.0.0.1', r));
const send = (b: Buffer) => new Promise<void>((r) => sock.send(b, PORT, '127.0.0.1', () => r()));

// 1. rig control
const rig = await get('/api/rigs/active');
ok(rig && rig.rig?.rigctld || rig?.rigctld, `active rig: ${rig.rig?.name ?? rig.name}`);
const rid = rig.rig?.id ?? rig.id;
await post(`/api/rigs/${rid}/set`, { freq: 14074000, mode: 'USB' });
const st = await wait(async () => { const s = await get(`/api/rigs/${rid}/state`); return s.freq === 14074000 || s.state?.freq === 14074000 ? s : null; }, 15000, 'rig at 14.074');
ok(st, 'rig tuned to 14.074 USB through rigctld');

// 2. WSJT-X appears, decodes show
const now = new Date(); const ms = (now.getUTCHours() * 3600 + now.getUTCMinutes() * 60 + now.getUTCSeconds()) * 1000;
await send(encode.heartbeat(ID));
await send(encode.status(ID, { dialHz: 14074000, mode: 'FT8', dxCall: '', report: '', txMode: 'FT8', txEnabled: false, transmitting: false, decoding: true, rxDf: 1500, txDf: 1500, deCall: 'N0CALL', deGrid: '', dxGrid: '', txWatchdog: false, subMode: '', fastMode: false, config: 'Default', txMessage: '' } as any));
await send(encode.decode(ID, { isNew: true, timeMs: ms, snr: -9, dt: 0.2, df: 1234, mode: '~', message: 'CQ K9TST EN52', lowConfidence: false, offAir: false } as any));
const w = await wait(async () => { const j = await get('/api/wsjtx'); const i = (j.instances ?? [])[0]; return i?.decodes?.length ? j : null; }, 10000, 'decode on the page');
const inst = (w as any).instances[0]; const dec = inst.decodes.find((d: any) => d.call === 'K9TST');
ok(dec && dec.cq, `decode shown: ${dec.message} (needed: ${dec.needed ?? 'no'})`);

// 3. reply from the page reaches WSJT-X
await post('/api/wsjtx/reply', { seq: dec.seq, id: inst.id });
await wait(async () => got.find((g) => g?.type === 'other' && (g as any).kind === 4), 5000, 'Reply packet');
ok(true, 'Reply packet sent back to WSJT-X (as a double-click)');

// 4. WSJT-X logs the QSO, from the active home profile's grid and call
const sts = await get('/api/stations'); const home = (Array.isArray(sts) ? sts : sts.stations).find((x: any) => x.here) ?? (Array.isArray(sts) ? sts : sts.stations).find((x: any) => !x.archive);
const d = now.toISOString().slice(0, 10).replace(/-/g, ''); const t = now.toISOString().slice(11, 19).replace(/:/g, '');
const adif = `<call:5>K9TST <gridsquare:4>EN52 <mode:3>FT8 <rst_sent:3>-09 <rst_rcvd:3>-12 <qso_date:8>${d} <time_on:6>${t} <qso_date_off:8>${d} <time_off:6>${t} <band:3>20m <freq:9>14.075234 <station_callsign:${home.callsign.length}>${home.callsign} <my_gridsquare:${home.grid.length}>${home.grid} <tx_pwr:3>100 <eor>`;
const list = async () => { const r = await get('/api/qsos?call=K9TST'); return (Array.isArray(r) ? r : r.items) as any[]; };
const before = (await list()).length;
await send(encode.adif(ID, adif));
const q = await wait(async () => { const r = await list(); return r.length > before ? r[0] : null; }, 10000, 'QSO in the log') as any;
ok(q, `QSO logged: id ${q.id}, station ${q.station}, ${q.band} ${q.mode}, lotw ${JSON.stringify(q.lotw)}, qrz ${q.qrz?.status}`);

// 5. QRZ picks it up within a minute
const qq = await wait(async () => { const r = await get(`/api/qsos/${q.id}`); const s = r.qrz?.status; return s === 'uploaded' ? r : null; }, 60000, 'QRZ upload') as any;
ok(qq, 'QSO uploaded to the station\'s QRZ book after the 30 s quiet');
sock.close();
