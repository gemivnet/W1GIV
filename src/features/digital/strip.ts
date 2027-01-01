// The contact under way, in words: who, which step, what comes next, whether it has stalled and how to pick it up
// again, and logging it by hand. Read from WSJT-X's status, our transmissions and the saved messages to us.
import { NOT_BUSTED, type Log } from '../../db.js';
import { core } from '../../qso.js';
import { assignStation, liveStation, newQsoProblems } from '../../stations.js';
import { adifTimestamp, writeAdif, type AdifRecord } from '../../adif.js';
import type { Config } from '../../config.js';
import { periodS, type Hub, type Instance } from '../wsjtx.js';
import type { Hears } from './hears.js';
import { flush, read, type Read, type What } from './messages.js';

export interface QsoStrip {
  call: string; instance: string;
  stage: 'cq' | 'calling' | 'answered' | 'reports' | 'rogers' | 'done' | 'stalled';
  step: number; now: string; next: string; tries: number; triesLimit: number; sinceMs: number;
  hears: Hears | null; rescue: { seq: number; message: string } | null; canLog: boolean;
}

const KEEP_MS = 10 * 60_000;
/** One run with a station: a longer silence between our transmissions starts another. */
const GAP_MS = 5 * 60_000;
const LEVEL: Record<What, number> = { cq: 0, other: 0, call: 1, grid: 1, report: 2, rreport: 3, roger: 4, '73': 5 };

export interface Sent extends Read { at: number; msg: string; band: string; freq: number; mode: string }
/** Our transmissions since `from`, oldest first: those in the database, and the one going out now. */
export function sentSince(log: Log, inst: Instance | undefined, from: number, now: number): Sent[] {
  const rows = log.db.prepare('SELECT start, msg, band, freq, mode FROM perf_tx WHERE start >= ? AND start <= ? ORDER BY start').all(from, now) as { start: number; msg: string; band: string; freq: number; mode: string }[];
  const out: Sent[] = rows.map((r) => ({ ...read(r.msg), at: r.start, msg: r.msg.trim().toUpperCase(), band: r.band, freq: r.freq, mode: r.mode }));
  const a = inst?.txAcc;
  if (a && a.start >= from && !out.some((o) => o.at === a.start)) out.push({ ...read(a.msg), at: a.start, msg: a.msg.toUpperCase(), band: a.band, freq: a.freq, mode: a.mode });
  return out;
}

export interface Got extends Read { at: number; msg: string; band: string; snr: number; df: number }
export interface Exchange { call: string; band: string; mine: Sent[]; theirs: Got[]; start: number }
/** The last run of messages between us and a station. */
export function exchange(log: Log, sent: Sent[], me: string, call: string, now: number): Exchange | null {
  const all = sent.filter((s) => s.to === call && s.from === me);
  const last = all.at(-1);
  if (!last) return null;
  const mine = [last];
  for (let i = all.length - 2; i >= 0 && all[i]!.band === last.band && mine[0]!.at - all[i]!.at <= GAP_MS; i--) mine.unshift(all[i]!);
  const rows = log.db.prepare('SELECT at, message AS msg, band, snr, df FROM digital_messages WHERE call = ? AND at >= ? AND at <= ? AND band = ? ORDER BY at')
    .all(call, mine[0]!.at - 150_000, now + 60_000, last.band) as { at: number; msg: string; band: string; snr: number; df: number }[];
  const theirs = rows.map((r) => ({ ...read(r.msg, me), ...r })).filter((r) => r.to === me);
  return { call, band: last.band, mine, theirs, start: Math.min(mine[0]!.at, theirs[0]?.at ?? Infinity) };
}

/** Whether both reports went across: they copied ours (R-report, RR73 or 73), and we copied theirs. */
export function bothReports(x: Pick<Exchange, 'mine' | 'theirs'>): { sent: string; rcvd: string } | null {
  const sent = x.mine.filter((m) => m.report !== null).at(-1), rcvd = x.theirs.filter((m) => m.report !== null).at(-1);
  if (!sent || !rcvd) return null;
  const confirmed = x.theirs.some((m) => m.at > x.mine.find((s) => s.report !== null)!.at && ['rreport', 'roger', '73'].includes(m.what));
  return confirmed ? { sent: sent.report!, rcvd: rcvd.report! } : null;
}

const iso = (ms: number) => new Date(ms).toISOString().replace(/\.\d+Z/, 'Z');
/** Already logged, or waiting for review on the page. */
export function logged(log: Log, inst: Instance | undefined, x: Exchange): boolean {
  return !!inst?.logged.some((l) => l.call.toUpperCase() === x.call && l.band.toUpperCase() === x.band && Date.parse(l.at) >= x.start - 60_000)
    || !!log.db.prepare(`SELECT 1 FROM qsos WHERE call = ? AND upper(band) = ? AND ts >= ? AND ${NOT_BUSTED}`).get(x.call, x.band, iso(x.start - KEEP_MS))
    || !!log.db.prepare('SELECT 1 FROM wsjtx_pending WHERE call = ? AND at >= ? AND kind != \'await73\'').get(x.call, iso(x.start - 60_000));
}

/** When a decode's period started, from its HHMMSS. */
export function decodeAt(utc: string, now: number): number {
  if (!/^\d{6}$/.test(utc)) return NaN;
  const t = Math.floor(now / 86400_000) * 86400_000 + (Number(utc.slice(0, 2)) * 3600 + Number(utc.slice(2, 4)) * 60 + Number(utc.slice(4))) * 1000;
  return t > now + 60_000 ? t - 86400_000 : t;
}

const SENDING: Partial<Record<What, string>> = { call: 'Calling them', grid: 'Calling them', report: 'Sending your report', rreport: 'Sending your report back', roger: 'Sending RR73', '73': 'Sending 73' };
const WAITING: Partial<Record<What, string>> = { call: 'Waiting for their answer', grid: 'Waiting for their answer', report: 'Waiting for their report', rreport: 'Waiting for their RR73', roger: 'Waiting for their 73', '73': 'Finishing' };
const UPNEXT: Partial<Record<What, string>> = { call: 'Your call goes out next', grid: 'Your call goes out next', report: 'Your report goes out next', rreport: 'Your report goes out next', roger: 'Your RR73 goes out next', '73': 'Your 73 goes out next' };
const AFTER: Partial<Record<What, string>> = { call: 'Then they send your report', grid: 'Then they send your report', report: 'Then they send theirs', rreport: 'Then they send RR73', roger: 'Then it is done', '73': 'Then it is done' };
const ONCE_HEARD: Partial<Record<What, string>> = { report: 'Then you send RR73', rreport: 'Then you send 73', roger: 'Then it is done', '73': '' };
const THEIRS: Partial<Record<What, string>> = { call: 'their call', grid: 'their call', report: 'their report', rreport: 'their report', roger: 'their RR73', '73': 'their 73' };

/** Who a station we are calling is working instead, from the newest thing it sent. */
function busyWith(log: Log, call: string, band: string, from: number, now: number, me: string): string | null {
  const r = log.db.prepare('SELECT message AS m FROM digital_messages WHERE call = ? AND band = ? AND at >= ? AND at <= ? ORDER BY at DESC LIMIT 1').get(call, band, from, now + 60_000) as { m: string } | undefined;
  if (!r) return null;
  const x = read(r.m, me);
  return x.to && x.to !== me && ['report', 'rreport', 'call', 'grid'].includes(x.what) ? x.to : null;
}

export function qsoStrip(o: { log: Log; inst: Instance; me: string; limit: number; /** For the opening call. */ first?: number; now: number; hears: (call: string) => Hears | null }): QsoStrip | null {
  const { log, inst, me, now } = o;
  const st = inst.status;
  if (!st || !me) return null;
  flush(log);
  const P = periodS(st) * 1000;
  const live = st.txEnabled || st.transmitting;
  const cur = read(st.txMessage);
  const sent = sentSince(log, inst, now - KEEP_MS - GAP_MS, now);
  const last = sent.at(-1);

  // WSJT-X names the message sent last until the next one starts: what was clicked since then is what is on now
  const a = inst.asked, clicked = a && !st.transmitting && (!last || a.at > last.at) && (live || now - a.at < 15_000) ? a : null;
  if (clicked?.cq && cur.what !== 'cq') {
    return { call: '', instance: inst.id, stage: 'cq', step: 0, now: 'Your CQ goes out next', next: 'The first station that answers gets your report',
      tries: 0, triesLimit: 0, sinceMs: 0, hears: null, rescue: null, canLog: false };
  }
  if (live && cur.what === 'cq' && !clicked?.call) {
    let i = sent.length; while (i > 0 && sent[i - 1]!.what === 'cq') i--;
    return { call: '', instance: inst.id, stage: 'cq', step: 0, now: st.transmitting ? 'Calling CQ' : 'Calling CQ: listening for answers', next: 'The first station that answers gets your report',
      tries: sent.length - i, triesLimit: 0, sinceMs: now - (sent[i]?.at ?? now), hears: null, rescue: null, canLog: false };
  }
  const call = clicked?.call ? clicked.call : live && cur.to && cur.from === me ? cur.to : last?.to && last.from === me && now - last.at < KEEP_MS ? last.to : null;
  if (!call) return null;

  // the run may have ended long ago when this is a fresh click on a station worked or called before
  let x = exchange(log, sent, me, call, now);
  if (x && live && x.mine.at(-1)!.at < now - GAP_MS) x = null;
  const mine = x?.mine ?? [], theirs = x?.theirs ?? [];
  const waiting = !!inst.wait && inst.wait.dx === call && !inst.wait.replied && now <= inst.wait.until;
  const isLogged = !!x && logged(log, inst, x);
  const has = (ms: { what: What }[], ...w: What[]) => ms.some((m) => w.includes(m.what));
  const inQso = theirs.length > 0;
  const onAir = st.transmitting && cur.to === call;
  const lastMine = mine.at(-1), lastTheirs = theirs.at(-1);
  const lastAt = Math.max(lastMine ? lastMine.at + P : 0, lastTheirs ? lastTheirs.at + P : 0);
  const done = !onAir && (has(theirs, '73') || (has(mine, '73') && has(theirs, 'roger')) || (isLogged && (!live || has(mine, '73'))));
  // finished and in the log it makes way at once for whoever is next; not in the log, it stays until it is
  if (!live && !waiting && (!inQso || now - lastAt > (done && isLogged ? 12_000 : KEEP_MS))) return null;
  // quiet: two of their turns gone by with nothing from them
  const quiet = inQso && !!lastMine && lastMine.at > lastTheirs!.at && now > lastTheirs!.at + 5 * P + 3000;
  // a moment for WSJT-X to take the server's own reply, or to come back on after its own transmission
  // (when the newest is theirs and nothing answers it, the time to click is now: there are only seconds left)
  const theirsNewest = !!lastTheirs && (!lastMine || lastTheirs.at > lastMine.at), taken = inst.wait?.dx === call && inst.wait.replied;
  const off = !live && !waiting && (theirsNewest ? !taken || now > lastTheirs!.at + P : now > (lastMine ? lastMine.at + (lastMine.what === 'roger' ? 2 : 1) * P + 3000 : 0));
  const stalled = inQso && !done && (off || quiet);
  const both = x ? bothReports(x) : null;
  const stage: QsoStrip['stage'] = done ? 'done' : stalled ? 'stalled' : !inQso ? 'calling'
    : has(theirs, 'roger', '73') || has(mine, 'roger', '73') ? 'rogers' : has(mine, 'report', 'rreport') ? 'reports' : 'answered';

  // with transmit on WSJT-X is already sending the answer again
  const rescue = stalled && !live ? rescueFor(inst, call, x!.band, theirs, now) : null;
  // while it is going well WSJT-X logs it by itself
  const canLog = !!both && !isLogged && (done || stalled);
  const n = inst.tries?.key.startsWith(`${call}|`) ? inst.tries.n : mine.length;
  const ourTurn = live && !onAir && (!lastMine || (lastTheirs && lastTheirs.at > lastMine.at));
  const ours = (live && cur.to === call ? cur.what : lastMine?.what) ?? 'other';
  const limit = ours === 'call' || ours === 'grid' ? o.first ?? o.limit : o.limit;
  let text: string, next: string;
  if (done) {
    text = isLogged ? 'Done and logged' : 'Done, but not logged yet';
    next = isLogged ? '' : canLog ? 'Log it now if WSJT-X does not' : '';
  } else if (stalled) {
    const step = THEIRS[lastTheirs!.what] ?? 'their last message';
    text = onAir ? `${SENDING[ours] ?? 'Transmitting'} again: nothing heard since ${step}` : live ? `Nothing heard since ${step}` : lastMine && lastMine.at > lastTheirs!.at ? `Stopped: nothing heard since ${step}` : `Stopped after ${step}: transmit is off`;
    next = rescue ? `"Pick it back up" answers "${rescue.message}"` : live ? 'It keeps sending until the tries run out' : 'Wait for them to send again';
    if (canLog) next = `Both reports went across: you can log it. ${rescue ? next : ''}`.trim();
  } else if (onAir) { text = SENDING[ours] ?? 'Transmitting'; next = WAITING[ours] ?? ''; }
  else if (ourTurn) { text = UPNEXT[ours] ?? 'Your message goes out next'; next = AFTER[ours] ?? ''; }
  else {
    const other = stage === 'calling' && lastMine ? busyWith(log, call, lastMine.band, mine[0]!.at - P, now, me) : null;
    text = other ? `${call} is working ${other}` : WAITING[ours] ?? 'Waiting';
    next = stage === 'calling' ? (!limit ? 'Keeps calling until you stop it' : n >= limit ? 'No more calls unless they answer' : `${limit - n} more ${limit - n === 1 ? 'call' : 'calls'}, then transmit stops`) : isLogged ? 'Logged' : ONCE_HEARD[ours] ?? '';
  }
  const step = Math.max(0, ...mine.map((m) => LEVEL[m.what]), ...theirs.map((m) => LEVEL[m.what]));
  // the server allows an R-report one more (its answer ends in a 73)
  const most = limit && ours === 'rreport' ? limit + 1 : limit;
  return { call, instance: inst.id, stage, step: done ? 5 : step, now: text, next, tries: n, triesLimit: most, sinceMs: x ? Math.max(0, now - x.start) : 0, hears: o.hears(call), rescue, canLog };
}

/** Their newest message to us in the last 10 minutes on this band, as WSJT-X still has it, unless it is a 73. */
function rescueFor(inst: Instance, call: string, band: string, theirs: Got[], now: number): QsoStrip['rescue'] {
  for (let i = inst.decodes.length - 1; i >= 0; i--) {
    const d = inst.decodes[i]!;
    if (d.call?.toUpperCase() !== call || !d.toMe || d.band !== band) continue;
    const at = decodeAt(d.utc, now);
    // a list WSJT-X sent again (after a restart) has no band of its own: only what was really heard on this one counts
    if (!(now - at < KEEP_MS) || !theirs.some((t) => t.msg === d.message.trim().toUpperCase())) continue;
    const w = read(d.message).what;
    return w === '73' || w === 'other' ? null : { seq: d.seq, message: d.message.trim() };
  }
  return null;
}

/** Why a contact cannot be logged by hand. */
export class Refused extends Error { constructor(msg: string, public status = 422) { super(msg); } }

/**
 * Log the contact with a station by hand, from what was exchanged: the last run in half an hour. It goes the way
 * a QSO WSJT-X logs goes (rig, measured power, station profile, QRZ), and is refused when it is already there.
 */
export function logByHand(cfg: Config, log: Log, hub: Hub, call: string, now = Date.now()): { id: number } {
  const C = call.trim().toUpperCase();
  if (!/^[A-Z0-9/]{3,15}$/.test(C) || !/\d/.test(C)) throw new Refused('not a callsign');
  flush(log);
  const inst = hub.pick();
  if (!inst) throw new Refused('WSJT-X is not linked: use the log form');
  const me = (inst.status?.deCall || liveStation(cfg.stations)?.callsign || '').toUpperCase();
  const x = exchange(log, sentSince(log, inst, now - 30 * 60_000, now), me, C, now);
  if (!x || !x.theirs.length) throw new Refused(`no contact with ${C} in the last 30 minutes`);
  const r = bothReports(x);
  if (!r) throw new Refused(`reports were not exchanged both ways with ${C}, so there is no contact to log`);
  const st = liveStation(cfg.stations);
  const ymdhms = (ms: number) => { const s = new Date(ms).toISOString(); return [s.slice(0, 10).replace(/-/g, ''), s.slice(11, 19).replace(/:/g, '')] as const; };
  // from their first message to us: our own calls before that were to nobody yet
  const [d1, t1] = ymdhms(x.theirs[0]!.at), [d2, t2] = ymdhms(Math.min(now, Math.max(x.mine.at(-1)!.at, x.theirs.at(-1)!.at)));
  const mode = x.mine.at(-1)!.mode.toUpperCase();
  const deGrid = inst.status?.deGrid ?? '';
  const sameSquare = !!st && st.callsign.toUpperCase() === me && (!deGrid || st.grid.slice(0, 4).toUpperCase() === deGrid.slice(0, 4).toUpperCase());
  const grid = [...inst.decodes].reverse().find((d) => d.call?.toUpperCase() === C && d.grid)?.grid
    ?? (log.db.prepare("SELECT message FROM digital_messages WHERE call = ? AND at >= ? ORDER BY at DESC LIMIT 200").all(C, now - 86400_000) as { message: string }[])
      .map((m) => /\b([A-R]{2}\d{2})$/.exec(m.message)?.[1]).find((g) => g && g !== 'RR73');
  const rec: AdifRecord = {
    CALL: C, QSO_DATE: d1, TIME_ON: t1, QSO_DATE_OFF: d2, TIME_OFF: t2, BAND: x.band.toLowerCase(), FREQ: (x.mine.at(-1)!.freq / 1e6).toFixed(6),
    ...(mode === 'FT4' ? { MODE: 'MFSK', SUBMODE: 'FT4' } : { MODE: mode }), RST_SENT: r.sent, RST_RCVD: r.rcvd,
    STATION_CALLSIGN: me, MY_GRIDSQUARE: sameSquare ? st!.grid : deGrid, ...(grid ? { GRIDSQUARE: grid } : {}),
  };
  if (!adifTimestamp(d1, t1) || !core(rec)) throw new Refused('that contact is missing its time or band');
  const problem = newQsoProblems(cfg, [rec])[0];
  if (problem) throw new Refused(problem.reason);
  if (logged(log, inst, x) || log.findMatch(core(rec)!, assignStation(rec, cfg.stations))) throw new Refused(`${C} on ${x.band.toLowerCase()} is already in the log`, 409);
  const out = hub.logAdif(inst, writeAdif([rec]), true)[0];
  if (!out?.id) throw new Refused(out?.error ?? 'the log did not take it');
  return { id: out.id };
}
