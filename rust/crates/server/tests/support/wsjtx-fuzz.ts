// The TypeScript half of tests/wsjtx_fuzz.rs and tests/wsjtx_sim.rs: one JSON case per line of the file named, one JSON
// answer per line out. Time and timers are the cases' own; nothing opens a socket or a database.
import { registerHooks } from 'node:module';
import { createWriteStream, readFileSync, rmSync, existsSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const root = resolve(import.meta.dirname, '../../../../..');
const stubs = pathToFileURL(join(import.meta.dirname, 'wsjtx-stubs.ts')).href;
const STUBBED = new Set(['./rigs/index.js', './perf.js', './pskupload.js', './digital/messages.js', './noiseaudio.js', './profiles.js', './spots.js', './dxcc.js', './lookup.js', './rigs/power.js']);
registerHooks({
  resolve(spec, ctx, next) {
    if (STUBBED.has(spec) && /\/src\/features\/(wsjtx|boost|rxwidth)\.ts$/.test(ctx.parentURL ?? '')) {
      // wsjtx.ts takes median and wattsText from power.js: those stay real
      if (!(spec === './rigs/power.js' && ctx.parentURL!.endsWith('wsjtx.ts'))) return { url: stubs, shortCircuit: true };
    }
    return next(spec, ctx);
  },
});

// ---- time -----------------------------------------------------------------------------------------------------------
declare global { var F: any }
globalThis.F = { out: [], state: {}, now: 0 };
interface Timer { at: number; n: number; f: () => void; every?: number; id: number }
let timers: Timer[] = [], order = 0;
const realImmediate = setImmediate;
const drain = () => new Promise<void>((r) => realImmediate(() => r()));
const add = (f: () => void, ms: number, every?: number) => { const id = ++order; timers.push({ at: F.now + ms, n: id, f, every, id }); return { id, unref() { return this; } }; };
const drop = (h: any) => { timers = timers.filter((t) => t.id !== h?.id); };
globalThis.setTimeout = ((f: () => void, ms = 0) => add(f, ms)) as any;
globalThis.setInterval = ((f: () => void, ms = 0) => add(f, ms, ms)) as any;
globalThis.clearTimeout = drop as any;
globalThis.clearInterval = drop as any;
Date.now = () => F.now;
const setNow = (t: number) => { F.now = t; process.env.W1GIV_FAKE_NOW = new Date(t).toISOString(); };
async function advance(to: number) {
  for (;;) {
    let best: Timer | undefined;
    for (const t of timers) if (t.at <= to && (!best || t.at < best.at || (t.at === best.at && t.n < best.n))) best = t;
    if (!best) break;
    setNow(best.at);
    if (best.every) { best.at += best.every; best.n = ++order; } else timers = timers.filter((t) => t !== best);
    best.f();
    await drain();
  }
  setNow(to);
}

const W: any = await import(join(root, 'src/features/wsjtx.ts'));
const B: any = await import(join(root, 'src/features/boost.ts'));
const X: any = await import(join(root, 'src/features/rxwidth.ts'));
const A: any = await import(join(root, 'src/features/txaudio.ts'));
const U: any = await import(join(root, 'src/features/unlogged.ts'));
const P: any = await import(join(root, 'src/features/pskupload.ts'));
const R: any = await import(join(root, 'src/rules60.ts'));
const V: any = await import(join(root, 'src/privileges.ts'));
const D: any = await import(join(root, 'src/features/digital/bands.ts'));
const S: any = await import(join(root, 'src/features/sstv/index.ts'));

const fakeLog = () => ({
  getState: (k: string) => F.state[k], setState: (k: string, v: string) => { F.state[k] = v; }, stationList: [],
  db: { location: () => F.dbPath ?? '', exec() {}, prepare: (sql: string) => ({ all: (...a: unknown[]) => { if (/perf_tx/.test(sql)) { F.query = a; return F.rows ?? []; } return []; }, get: () => undefined, run: () => ({}) }) },
});
const hex = (b: Buffer) => b.toString('hex');
/** A double as its bits: -0 and NaN come through. */
const bits = (x: number) => { const b = Buffer.alloc(8); b.writeDoubleBE(Number.isNaN(x) ? NaN : x); return hex(b); };
const exact = (o: any): any => JSON.parse(JSON.stringify(o, (_k, v) => (typeof v === 'number' && (!Number.isFinite(v) || Object.is(v, -0)) ? `#${Object.is(v, -0) ? '-0' : String(v)}` : v)));
const parsed = (b: Buffer) => {
  const m = W.parse(b);
  if (!m) return null;
  if (m.type === 'decode') m.decode.dt = bits(m.decode.dt);
  if (m.type === 'wspr') m.wspr.dt = bits(m.wspr.dt);
  return m;
};
const instance = (x: any): any => ({
  id: 'w', address: '127.0.0.1', port: 1, version: '', logged: [], notices: [], decodes: [], seen: new Map(), ...x,
  lastSeen: new Date(x.lastSeen ?? F.now).toISOString(),
  addressed: new Map((x.addressed ?? []).map((c: any) => [`${c.call}|${c.band}`, c])),
});

/** A route of the feature itself: what it stored or sent, or the words of its refusal (null for the SWR form). */
async function route(path: string, body: unknown, result: () => unknown): Promise<unknown> {
  const r = W.wsjtx.routes.find((x: any) => x.path === path && x.method === 'POST');
  const log = fakeLog(), cfg = { stations: [] };
  const hub = W.hubFor(log, cfg);
  hub.instances.set('w', instance({ id: 'w', status: null }));
  hub.send = async (_i: unknown, b: Buffer) => { F.sentText = b.subarray(b.readUInt32BE(12) + 20, -1).toString(); };
  F.sentText = undefined;
  const out = await r.handle({ log, cfg, body: async () => body, params: {}, url: new URL('http://x/') });
  // a refusal comes back as a reply with the words in it
  if (out?.body?.error !== undefined) return path.endsWith('swr') ? null : out.body.error;
  return result();
}

async function answer(c: any): Promise<unknown> {
  switch (c.k) {
    case 'parse': return parsed(Buffer.from(c.hex, 'hex'));
    case 'enc': {
      const e = W.encode, d = c.d, s = c.s;
      const all = [
        e.reply(c.id, d, c.mod), e.haltTx(c.id, c.flag), e.freeText(c.id, c.text, c.flag), e.replay(c.id), e.configure(c.id, c.cfg), e.configure(c.id, c.text),
        e.clear(c.id, c.window), e.location(c.id, c.text), e.switchConfig(c.id, c.text), e.heartbeat(c.id, c.text), e.heartbeat(c.id),
        e.decode(c.id, d), e.status(c.id, s), e.adif(c.id, c.text),
      ];
      return all.map(hex);
    }
    case 'text': {
      const who = (call: string) => c.who[call] ?? null;
      return {
        p: W.parseMessage(c.m, c.me), cq: W.cqNotForMe(c.m, c.me, who), opens: W.opensQso(c.m), bare: W.bare(c.m),
        can: W.canSendGrid(c.m), can1: c.m.split(' ').map((w: string) => W.canSendGrid(w)),
      };
    }
    case 'slot': {
      const st = c.st;
      return exact({
        sig: W.signalHz(st.mode, st.subMode, st.trPeriod), span: W.txSpan(st), ps: W.periodS(st), band: W.bandOf(st.dialHz),
        dead: W.answerDeadline(c.utc, c.ps, c.now), into: W.intoSlot(c.utc, c.ps, c.now),
      });
    }
    case 'cfg': {
      try { const out = W.configureFrom(c.b, c.st); return { ok: JSON.stringify(out) }; }
      catch (e) { return { err: (e as Error).message }; }
    }
    case 'r60': {
      process.env.W1GIV_60M_GAIN_DBD = c.gain ?? '';
      if (c.gain === null) delete process.env.W1GIV_60M_GAIN_DBD;
      return exact({
        watts: R.radioWatts(c.erp), where: R.where60(c.lo, c.hi), span: R.spanOf(c.lo, c.mode), why: R.check60(c.lo, c.hi, c.mode, c.watts),
        lim: R.limit60(c.lo, c.mode), is: R.is60m(c.lo),
      });
    }
    case 'priv': {
      const cls = V.parseLicenseClass(c.cls), env = { W1GIV_LICENSE_CLASS: c.cls };
      return { cls, d: V.checkPrivileges(cls, c.lo, c.hi), i: V.checkImagePrivileges(cls, c.lo, c.hi), unread: V.unreadableClass(env), send: S.sendRefusal(c.lo, c.mode, env) };
    }
    case 'misc': {
      F.state = { ...c.state };
      const l = fakeLog();
      return exact({
        allowed: W.allowed(c.addr, c.spec), swr: W.swrLimits(l), tries: W.triesLimit(l) + 0, first: W.firstTries(l) + 0, who: W.whoOf(c.look),
        step: A.audioStep(c.vol, c.alc, c.fwd, c.setW), narrow: X.tooNarrow(c.st, c.rig), boost: B.boostTo(c.watts),
        swrSet: await route('/api/wsjtx/swr', { warn: c.warn, stop: c.stop }, () => F.state['wsjtx.swr']),
        free: await route('/api/wsjtx/freetext', { text: c.free }, () => F.sentText),
      });
    }
    case 'log': {
      F.here = c.here; F.gridSent = c.sent; F.asked = undefined; F.rows = c.rows;
      const cfg = { stations: [{ id: 'm', kind: c.kind, name: 'm', callsign: 'N0CALL', grid: 'DM79', dxcc: 291 }] };
      const a = { ...c.rec }, b = { ...c.rec };
      W.stampMobile(cfg, fakeLog(), a);
      W.stampGrid(fakeLog(), b);
      F.query = undefined;
      const power = W.txPowerUsed(fakeLog(), c.rec);
      // the rows the query would give for the window it asked for
      const q = F.query as [number, number, string] | undefined;
      if (q) F.rows = c.rows.filter((r: any) => r.start >= q[0] && r.start <= q[1]);
      const power2 = q ? W.txPowerUsed(fakeLog(), c.rec) : power;
      const inst = instance(c.inst);
      return exact({ a: Object.entries(a), b: Object.entries(b), asked: F.asked ?? null, query: q ?? null, power: power2, unheard: W.unheard(inst, c.rec), wants73: new W.Hub(fakeLog(), cfg).wants73(inst, c.rec.CALL ?? '', c.rec.BAND ?? '') });
    }
    case 'unlogged': {
      F.dbPath = c.db;
      const file = join(c.db, '..', 'unlogged.adi');
      if (existsSync(file)) rmSync(file);
      const l = fakeLog();
      for (const u of c.list) U.keepUnlogged(l, u);
      timers = [];
      return { text: existsSync(file) ? readFileSync(file, 'utf8') : '' };
    }
    case 'psk': {
      const out: unknown[] = [];
      let rx: any = c.rx, fail = false, sent = '';
      const u = new P.PskUploader(async (b: Buffer) => { sent = hex(b); if (fail) throw new Error('no route'); }, () => rx, () => F.now);
      (u as any).domain = c.domain;
      return (async () => {
        for (const o of c.ops) {
          setNow(o.at);
          if (o.op === 'add') { const q = u.add(o.spot); await drain(); out.push({ q, sent, n: u.queue.length, seq: u.seq }); sent = ''; }
          else { fail = o.fail; rx = o.rx === false ? null : c.rx; const n = await u.flush(); out.push({ n, sent, len: u.queue.length, q: u.queue.map((s: any) => s.call).join(' '), st: u.status() }); sent = ''; }
        }
        return out;
      })();
    }
    case 'spots': {
      setNow(c.now);
      const inst = instance(c.inst);
      return exact({ quiet: D.quietSpots(inst, c.now), cq: D.cqSpot(inst, c.now), ans: D.answerSpot(inst, c.d, c.now) });
    }
    case 'boost': return boostRun(c);
    case 'sim': return sim(c);
  }
  return null;
}

async function boostRun(c: any): Promise<unknown> {
  timers = []; order = 0; F.state = { ...c.state }; setNow(c.now);
  const inst = instance({});
  inst.status = null;
  const notes: string[] = [];
  let held: string | null = null, radio: any = null, busy = false, setFail = false;
  const hub = { instances: new Map([[inst.id, inst]]), heldReason: () => held, noteAnswer: (_i: unknown, t: string) => notes.push(t) };
  const sets: number[] = [];
  const b = new B.Boost(fakeLog(), hub, {
    rig: () => c.rig ?? undefined, read: async () => radio, busy: () => busy, wattsAt: (_r: number, level: number) => (radio.max ? Math.round(level * radio.max * 10) / 10 : null),
    set: async (_r: number, w: number) => { if (setFail) throw new Error('x'); sets.push(w); },
  });
  const out: unknown[] = [];
  for (const o of c.ops) {
    await advance(o.at);
    held = o.held; radio = o.radio; busy = o.busy; setFail = o.setFail;
    inst.lastSeen = new Date(o.seen).toISOString();
    inst.meter = o.meter ?? undefined; inst.wait = o.wait ?? undefined;
    if (o.addressed) inst.addressed.set(`${o.addressed.call}|${o.addressed.band}`, o.addressed);
    if (o.op === 'status') { const prev = inst.status; inst.status = o.st; b.onStatus(inst, prev, o.st); }
    else if (o.op === 'tick') await b.tick();
    else if (o.op === 'raise') await b.raise(inst, true);
    else if (o.op === 'halt') b.halted();
    else if (o.op === 'set') b.operatorSet();
    await drain();
    out.push(exact({ active: b.active, sets: sets.splice(0), notes: notes.splice(0), stored: F.state['wsjtx.boosted'] ?? '' }));
  }
  return out;
}

// ---- the hub, event by event ----------------------------------------------------------------------------------------
async function sim(c: any): Promise<unknown> {
  timers = []; order = 0; setNow(c.start);
  Object.assign(F, { out: [], poll: undefined, moveMs: c.moveMs ?? null, state: { ...c.state }, rig: 1, holder: null, freed: null, reading: { status: 'offline', at: new Date(c.start).toISOString() }, held: null });
  process.env.W1GIV_LICENSE_CLASS = c.cls;
  process.env.W1GIV_60M_GAIN_DBD = c.gain;
  process.env.W1GIV_WSJTX_WHO = 'off';
  W.cqTiming.waitMs = c.cqWait;
  const cfg = { stations: [{ id: 'h', kind: 'fixed', name: 'h', callsign: 'N0CALL', grid: 'DM79', dxcc: 291 }] };
  const hub = new W.Hub(fakeLog(), cfg);
  hub.send = async (_i: unknown, buf: Buffer) => { F.out.push(hex(buf)); };
  let shiftRead: any = { rid: 1, shift: 'None' }, powerRead: any = { rid: 1, watts: null }, helper = false;
  hub.readShift = async () => shiftRead;
  hub.readPower = async () => powerRead;
  hub.clearShift = async (rid: number) => { F.out.push(`clearShift ${rid}`); };
  // the real wait, with an app that sets the frequency at once, later, or never
  const realMove = hub.moveTxTo.bind(hub);
  hub.moveTxTo = (i: any, df: number, waitMs?: number) => {
    F.out.push(`move ${df}`);
    const set = () => { if (i.status) i.status = { ...i.status, txDf: df }; };
    if (F.moveMs === 0) set(); else if (F.moveMs !== null) add(set, F.moveMs);
    return realMove(i, df, waitMs);
  };
  hub.heldReason = () => F.held;
  hub.bandListeners.push((_i: unknown, band: string, mode: string) => F.out.push(`band ${band} ${mode}`));
  const from = { address: '127.0.0.1', port: 2237 };
  const inf = (v: any) => (v === undefined || v === -Infinity ? null : v);
  const ms = (v: string | undefined) => (v === undefined ? null : Date.parse(v));
  const changed = (last: Record<string, string>, all: Record<string, unknown>) => {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(all)) { const j = JSON.stringify(v); if (j !== last[k]) { out[k] = j === undefined ? null : JSON.parse(j); last[k] = j!; } }
    return out;
  };
  const hubLast: Record<string, string> = {}, lasts = new WeakMap<object, Record<string, string>>();
  const fields = (i: any): Record<string, unknown> => {
    const view = hub.json(1e12).instances.find((x: any) => x.id === i.id);
    return {
      stops: i.stops ?? 0, haltSent: inf(i.haltSent), stoppedAt: inf(i.stoppedAt), noColdAt: inf(i.noColdAt), watchSince: inf(i.watchSince),
      tries: i.tries ? [i.tries.key, i.tries.n, i.tries.stopped, !!i.tries.off, !!i.tries.manual, inf(i.tries.txEnd)] : null,
      wait: i.wait ? [i.wait.dx, i.wait.since, i.wait.until, i.wait.last, i.wait.replied] : null,
      tried: [...(i.tried ?? [])], busyDx: inf(i.busyDx), deadTx: i.deadTx ?? 0,
      notices: i.notices.map((n: any) => [n.text, n.level ?? null, Date.parse(n.at)]),
      sent: (i.sent ?? []).map((s: any) => [s.utc, s.message, s.df, Date.parse(s.at)]),
      bandSince: ms(i.bandSince), jobBand: inf(i.jobBand), dialSince: inf(i.dialSince), lastDecodeAt: inf(i.lastDecodeAt),
      txAcc: i.txAcc ? [i.txAcc.start, i.txAcc.band, i.txAcc.freq, i.txAcc.mode, i.txAcc.msg, inf(i.txAcc.watts), i.txAcc.swr, i.txAcc.fwd, i.txAcc.alc] : null,
      meter: i.meter ? [Date.parse(i.meter.at), i.meter.swr, i.meter.peakSwr, i.meter.fwd, i.meter.alc, i.meter.band, i.meter.setW ?? null, (i.meter.samples ?? []).length] : null,
      answeredUtc: inf(i.answeredUtc), autoReplies: i.autoReplies && i.autoReplies.dx ? [i.autoReplies.dx, i.autoReplies.n] : null, siteCq: inf(i.siteCq),
      run: i.run ? [i.run.text, i.run.dialHz, i.run.mode, i.run.since, i.run.askedAt, i.run.asked, i.run.gaveUp ?? null, !!i.run.busy, i.run.dropped ?? []] : null,
      answered: i.answered ? [i.answered.call, i.answered.at] : null, asked: i.asked ? [i.asked.cq, i.asked.call, i.asked.at] : null,
      queued: i.queued ? [i.queued.call, i.queued.band, i.queued.at, i.queued.d.seq, i.queued.busySince ?? null, i.queued.told ?? null, inf(i.queued.clickAt), i.queued.stops] : null,
      lastTx: i.lastTx ? [i.lastTx.start, i.lastTx.end, i.lastTx.message] : null,
      addressed: [...i.addressed], seen: [...i.seen],
      power60: i.power60 ? [i.power60.rid, i.power60.watts, i.power60.at] : null, shift: i.shift ?? null, shiftAt: inf(i.shiftAt), last60: inf(i.last60), lastPriv: inf(i.lastPriv),
      nDecodes: i.decodes.length, decode: i.decodes.at(-1) ?? null, outside: inf(i.outside),
      view: [view.stalledS ?? null, view.callers],
    };
  };
  const snapshot = () => {
    const snap: Record<string, unknown> = { out: F.out.splice(0) };
    if (F.poll !== undefined) { snap.poll = F.poll; F.poll = undefined; }
    hub.awardsSent = F.now; // the awards are not this test's
    snap.hub = changed(hubLast, {
      enable: [hub.enableTxAt !== undefined, hub.enableFor?.inst.id ?? null, hub.enableFor?.call ?? null],
      restart: [inf(hub.restartWsjtxAt), !!hub.restartWsjtxSent, hub.resumeCq],
      audio: [hub.audio.volume ?? null, ms(hub.audio.changedAt), hub.audio.from ?? null, hub.audio.reason ?? null],
      move: hub.moveTx ? [hub.moveTx.inst.id, hub.moveTx.df] : null,
    });
    for (const i of hub.instances.values()) {
      if (!lasts.has(i)) lasts.set(i, {});
      snap[`i:${i.id}`] = changed(lasts.get(i)!, fields(i));
    }
    return snap;
  };
  const out: unknown[] = [];
  for (const e of c.events) {
    await advance(e.at);
    const inst: any = hub.instances.get(e.id ?? 'w');
    helper = e.helper ?? helper;
    hub.audio.at = helper ? new Date(F.now).toISOString() : null;
    hub.audio.hold = helper;
    switch (e.ev) {
      case 'status': hub.handle(W.encode.status(e.id ?? 'w', e.s), from); break;
      case 'decode': hub.handle(W.encode.decode(e.id ?? 'w', e.d), from); break;
      case 'close': hub.handle(Buffer.from(e.hex, 'hex'), from); break;
      case 'click': { const d = inst?.decodes.at(-1 - e.back); if (d?.call) void hub.answerClick(inst, d, { queue: e.queue }); break; }
      case 'tick': for (const i of [...hub.instances.values()]) { hub.cqTick(i); await drain(); hub.queueTick(i); await drain(); } break;
      case 'cq': if (inst) { hub.clicked(inst); inst.run = undefined; void hub.callCq(inst, e.text).then((r: unknown) => { if (r) hub.startRun(inst, e.text); }); } break;
      case 'stopcq': if (inst) void hub.stopCq(inst); break;
      case 'halt': void hub.haltAll(e.auto); break;
      case 'job': hub.jobTookRadio(); break;
      case 'page': hub.pageAt = F.now; break;
      case 'held': F.held = e.v; break;
      case 'logged': if (inst) inst.logged.unshift({ at: new Date(F.now).toISOString(), call: e.call, band: e.band, mode: 'FT8', id: 1 }); break;
      case 'radio':
        F.holder = e.holder; F.freed = e.freed === null ? null : F.now - e.freed; F.reading = { ...Object.fromEntries(Object.entries(e.reading).filter(([, v]) => v !== null)), at: new Date(F.now).toISOString() };
        shiftRead = e.shift; powerRead = e.power; F.state = { ...e.state };
        if (e.moveMs !== undefined) F.moveMs = e.moveMs;
        break;
      // the machine's clock is set: what waits for a time goes on waiting as long
      case 'step': for (const t of timers) t.at += e.by; setNow(F.now + e.by); break;
      case 'poll': F.poll = hub.audioReport(e.volume, e.hold); break;
    }
    await drain();
    out.push(snapshot());
  }
  return out;
}

const [input, output] = process.argv.slice(2);
const out = createWriteStream(output!);
// split on \n only: readline also breaks at U+2028, which a message can hold
for (const line of readFileSync(input!, 'utf8').split('\n')) {
  if (!line) continue;
  const c = JSON.parse(line);
  setNow(c.now ?? c.start ?? 1_770_000_000_000);
  let a: unknown;
  try { a = await answer(c); } catch (e) { a = { threw: (e as Error).message }; }
  if (!out.write(`${JSON.stringify(a)}\n`)) await new Promise((r) => out.once('drain', r));
}
out.end();
