// Paper QSL cards: a card per QSO that moves from "to send" to "awaiting reply" to "received", direct or through
// the bureau or a manager, with postage, the return enclosed, and card scans matched to QSOs. Suggestions come from
// the log: entities worked but confirmed neither on LoTW nor by a card. The callsign lookup (QRZ first) says how a
// station confirms: a QSL manager sets the route, a station that does not return paper cards is never suggested for
// a direct card, and LoTW or eQSL users are flagged as the alternative. Labels for the back of a card (or an
// envelope, with the attention line and the QRZ address) print from an HTML page. A card received also counts as a confirmation on this screen; LoTW stays the
// source the awards page reads.
import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { idHighSchema, nextIdSql, useId, type Log, type QsoRow } from '../db.js';
import { inTx } from '../dbsafe.js';
import { awardScope, clock } from '../extras.js';
import { utcTime } from './contest.js';
import { resolveCall } from './dxcc.js';
import { lookupCall, type LookupOptions, type LookupSource } from './lookup.js';
import { liveStation } from '../stations.js';
import { Reply, type Ctx, type Feature } from './types.js';

export type Route = 'direct' | 'bureau' | 'manager';
export type Tab = 'send' | 'await' | 'recv';
interface CardRow {
  id: number; qso_id: number; route: Route; via: string; reason: string; queued_at: string | null; sent_at: string | null;
  postage_cents: number | null; enclosed: string; rcvd_at: string | null; rcvd_route: string | null; note: string; created_at: string;
}
interface ScanRow { id: number; file: string; mime: string; call: string; note: string; uploaded_at: string; card_id: number | null }

export interface Card {
  id: number; qsoId: number; route: Route; via: string; reason: string; queuedAt: string | null; sentAt: string | null;
  postageCents: number | null; enclosed: string; rcvdAt: string | null; rcvdRoute: string | null; note: string;
  qso: { call: string; ts: string; band: string; mode: string; freq: string | null; rstSent: string; rstRcvd: string; station: string };
  entity: string | null; dxcc: number | null; domestic: boolean; lotwConfirmed: boolean; waitingDays: number | null; scans: number[];
}

class Bad extends Error {}
const ROUTES: Route[] = ['direct', 'bureau', 'manager'];
/** USA, Alaska, Hawaii, Puerto Rico, US Virgin Islands, Guam, American Samoa, Northern Marianas: domestic postage. */
const US_POST = new Set([291, 6, 110, 202, 285, 103, 9, 166]);
const DEFAULT_POSTAGE = { us: 78, intl: 170 };

const toDate = (v: unknown, fallback: Date): string => {
  if (v === undefined || v === null || v === '') return fallback.toISOString();
  const d = utcTime(v); // a time with no zone is UTC, like the log
  if (Number.isNaN(d.getTime())) throw new Bad('not a date');
  return d.toISOString();
};

function settings(log: Log) {
  const n = (k: string, d: number) => { const v = Number(log.getState(k)); return Number.isFinite(v) && v > 0 ? v : d; };
  return { returnAddress: log.getState('qsl.return') ?? '', postageUs: n('qsl.postage.us', DEFAULT_POSTAGE.us), postageIntl: n('qsl.postage.intl', DEFAULT_POSTAGE.intl) };
}

function entityOf(log: Log, q: QsoRow): { dxcc: number | null; entity: string | null } {
  const f = JSON.parse(q.fields) as Record<string, string>;
  const r = resolveCall(log, q.call);
  const adif = f.DXCC && Number(f.DXCC) > 0 ? Number(f.DXCC) : null;
  return { dxcc: adif ?? r?.dxcc ?? null, entity: (adif && r?.dxcc !== adif ? f.COUNTRY : r?.entity) ?? f.COUNTRY ?? null };
}

const busted = (q: Pick<QsoRow, 'fields'>) => (JSON.parse(q.fields) as Record<string, string>).APP_W1GIV_BUSTED === 'Y';

/** What the lookup cache already knows about how a call confirms (no network): QRZ's paper, LoTW and eQSL flags. */
export function cachedQsl(log: Log, call: string): { paper?: boolean; lotw?: boolean; eqsl?: boolean } {
  let rows: { data: string }[] = [];
  try { rows = log.db.prepare('SELECT data FROM lookup_cache WHERE call = ? AND found = 1 AND data IS NOT NULL').all(call.toUpperCase()) as typeof rows; } catch { return {}; }
  const out: { paper?: boolean; lotw?: boolean; eqsl?: boolean } = {};
  for (const r of rows) {
    try {
      const f = (JSON.parse(r.data) as { fields?: Record<string, unknown> }).fields ?? {};
      if (typeof f.qslPaper === 'boolean' && out.paper === undefined) out.paper = f.qslPaper;
      if (typeof f.qslLotw === 'boolean' && out.lotw === undefined) out.lotw = f.qslLotw;
      if (typeof f.qslEqsl === 'boolean' && out.eqsl === undefined) out.eqsl = f.qslEqsl;
    } catch { /* bad row */ }
  }
  return out;
}

/**
 * Before a card goes in the queue: reasons it may not be worth the postage. The entity already confirmed (LoTW or a
 * card), the station does not return paper cards, the QSO is a busted call, the entity comes from the call alone.
 */
export function cardWarnings(log: Log, qsoId: number): string[] {
  const q = log.qso(qsoId);
  if (!q) return [];
  const out: string[] = [];
  if (busted(q)) out.push('This QSO is marked busted.');
  const e = entityOf(log, q);
  const conf = confirmedEntities(log, q.station);
  const name = e.entity ? titleName(e.entity) : 'This entity';
  if (q.lotw_qsl === 1) out.push('This QSO is already confirmed on LoTW.');
  else if (e.dxcc !== null && conf.lotw.has(e.dxcc)) out.push(`${name} is already confirmed on LoTW.`);
  else if (e.dxcc !== null && conf.paper.has(e.dxcc)) out.push(`${name} is already confirmed by a card.`);
  const f = JSON.parse(q.fields) as Record<string, string>;
  if (!(f.DXCC && Number(f.DXCC) > 0) && e.dxcc !== null && !conf.lotw.has(e.dxcc)) out.push('The entity comes from the callsign only. Check the QSO before you send a card.');
  const p = cachedQsl(log, q.call);
  if (p.paper === false) out.push(`${q.call} says on QRZ that they do not return paper cards.`);
  if (p.lotw) out.push(`${q.call} uses LoTW, which confirms without a card.`);
  return out;
}

const titleName = (s: string) => (s === s.toUpperCase() ? s.toLowerCase().replace(/\b([a-z])/g, (m) => m.toUpperCase()).replace(/(?!^)\b(Of|And|The)\b/g, (w) => w.toLowerCase()) : s);

/**
 * DXCC entities confirmed by LoTW, and by a paper card received, for one station by the award rules (the live one when
 * none is given): an archived profile's confirmations count for itself, never for the live station.
 */
function confirmedEntities(log: Log, station?: string): { lotw: Set<number>; paper: Set<number> } {
  const { home, scope } = awardScope(log.stationList, station);
  const ids = home === null ? null : new Set(scope.dxcc.stations);
  const lotw = new Set<number>(), paper = new Set<number>();
  const rows = log.db.prepare(`SELECT q.*, c.rcvd_at FROM qsos q LEFT JOIN qsl_cards c ON c.qso_id = q.id WHERE q.lotw_qsl = 1 OR c.rcvd_at IS NOT NULL`).all() as unknown as (QsoRow & { rcvd_at: string | null })[];
  for (const r of rows) {
    if (busted(r) || (ids && !ids.has(r.station))) continue;
    const { dxcc } = entityOf(log, r);
    if (dxcc === null) continue;
    if (r.lotw_qsl) lotw.add(dxcc);
    if (r.rcvd_at) paper.add(dxcc);
  }
  return { lotw, paper };
}

type Conf = (station: string) => { lotw: Set<number> };
/** confirmedEntities per station, each worked out once. */
function confirmedBy(log: Log): Conf {
  const m = new Map<string, { lotw: Set<number> }>();
  return (station) => { let c = m.get(station); if (!c) m.set(station, c = confirmedEntities(log, station)); return c; };
}

function toCard(log: Log, c: CardRow, conf?: Conf): Card {
  const q = log.qso(c.qso_id)!;
  const f = JSON.parse(q.fields) as Record<string, string>;
  const e = entityOf(log, q);
  const scans = (log.db.prepare('SELECT id FROM qsl_scans WHERE card_id = ? ORDER BY id').all(c.id) as { id: number }[]).map((s) => s.id);
  const now = clock().getTime();
  return {
    id: c.id, qsoId: c.qso_id, route: c.route, via: c.via, reason: c.reason, queuedAt: c.queued_at, sentAt: c.sent_at,
    postageCents: c.postage_cents, enclosed: c.enclosed, rcvdAt: c.rcvd_at, rcvdRoute: c.rcvd_route, note: c.note,
    qso: { call: q.call, ts: q.ts, band: q.band, mode: q.submode || q.mode, freq: q.freq, rstSent: f.RST_SENT ?? '', rstRcvd: f.RST_RCVD ?? '', station: q.station },
    entity: e.entity, dxcc: e.dxcc, domestic: e.dxcc !== null && US_POST.has(e.dxcc),
    lotwConfirmed: e.dxcc !== null && !!conf?.(q.station).lotw.has(e.dxcc),
    waitingDays: c.sent_at && !c.rcvd_at ? Math.max(0, Math.floor((now - Date.parse(c.sent_at)) / 86_400_000)) : null,
    scans,
  };
}

// ── route advice from the lookup ───────────────────────────────────────

/** How a station confirms, and the card route that fits. */
export interface QslAdvice {
  call: string;
  /** QSL manager: the QSO's QSL_VIA, else the lookup's (QRZ qslmgr). */
  manager: string | null;
  managerFrom: 'log' | LookupSource | null;
  /** Accepts LoTW, accepts eQSL, returns paper cards (QRZ lotw / eqsl / mqsl). Null when unknown. */
  lotw: boolean | null; eqsl: boolean | null; paper: boolean | null;
  route: Route;
  /** A direct card makes sense (false when the station does not return paper cards). */
  direct: boolean;
  /** Where the envelope goes: the manager's address when there is one, else the station's; attention line first. */
  address: { to: string; lines: string[]; from: LookupSource } | null;
  /** Ways to confirm without a card, for stations that use them. */
  alternatives: ('LoTW' | 'eQSL')[];
  notes: string[];
  qrzUrl: string;
  /** The lookup failed; the advice comes from the log alone. */
  error?: string;
}

/**
 * Advice for a card to `call` (DXCC entity `dxcc`, QSL_VIA `via` from the log). Looks the call up (and the
 * manager, for the address); a failed lookup falls back to the log's own rules.
 */
export async function adviseCard(log: Log, call: string, dxcc: number | null, via = '', opts: LookupOptions = {}): Promise<QslAdvice> {
  const l = await lookupCall(log, call, opts).catch((e: Error) => e);
  const ok = l instanceof Error ? null : l;
  const logVia = via.trim().toUpperCase();
  const manager = logVia || ok?.qsl.manager?.toUpperCase() || null;
  const paper = ok?.qsl.paper ?? null;
  const domestic = dxcc !== null && US_POST.has(dxcc);
  const route: Route = manager && paper !== false ? 'manager' : paper === false ? 'bureau' : domestic ? 'direct' : 'bureau';
  const alternatives = [...(ok?.qsl.lotw ? ['LoTW' as const] : []), ...(ok?.qsl.eqsl ? ['eQSL' as const] : [])];
  const notes: string[] = [];
  if (paper === false) notes.push('Does not return paper cards');
  if (manager) notes.push(`QSL via ${manager}`);
  if (alternatives.length) notes.push(`Confirms on ${alternatives.join(' and ')}, an alternative to a card`);
  let address: QslAdvice['address'] = null;
  const to = manager && manager !== ok?.call ? manager : call.toUpperCase();
  const src = to === call.toUpperCase() ? ok : await lookupCall(log, to, opts).catch(() => null);
  if (src?.address) address = { to, lines: src.address.lines, from: src.address.from };
  return {
    call: call.toUpperCase(), manager, managerFrom: logVia ? 'log' : manager ? ok!.from.qslVia ?? null : null,
    lotw: ok?.qsl.lotw ?? null, eqsl: ok?.qsl.eqsl ?? null, paper, route, direct: paper !== false, address, alternatives, notes,
    qrzUrl: ok?.qrzUrl ?? `https://www.qrz.com/db/${encodeURIComponent(call.toUpperCase())}`,
    ...(l instanceof Error ? { error: l.message } : {}),
  };
}

/** Run `fn` over `items`, at most `n` at a time, keeping the order. */
async function pool<T, R>(items: T[], n: number, fn: (x: T) => Promise<R>): Promise<R[]> {
  const out: R[] = new Array(items.length);
  let i = 0;
  await Promise.all(Array.from({ length: Math.min(n, items.length) }, async () => { while (i < items.length) { const k = i++; out[k] = await fn(items[k]!); } }));
  return out;
}

const cardRow = (log: Log, id: number) => log.db.prepare('SELECT * FROM qsl_cards WHERE id = ?').get(id) as unknown as CardRow | undefined;
const cardFor = (log: Log, qsoId: number) => log.db.prepare('SELECT * FROM qsl_cards WHERE qso_id = ?').get(qsoId) as unknown as CardRow | undefined;

export function listCards(log: Log, tab: Tab): Card[] {
  const where = tab === 'send' ? 'queued_at IS NOT NULL AND sent_at IS NULL ORDER BY route, queued_at'
    : tab === 'await' ? 'sent_at IS NOT NULL AND rcvd_at IS NULL ORDER BY sent_at'
      : 'rcvd_at IS NOT NULL ORDER BY rcvd_at DESC';
  const conf = confirmedBy(log);
  return (log.db.prepare(`SELECT * FROM qsl_cards WHERE qso_id IN (SELECT id FROM qsos) AND ${where}`).all() as unknown as CardRow[]).map((c) => toCard(log, c, conf));
}

export function summary(log: Log) {
  const one = (sql: string, ...a: (string | number)[]) => (log.db.prepare(sql).get(...a) as { n: number }).n ?? 0;
  const year = String(clock().getUTCFullYear());
  return {
    toSend: one('SELECT COUNT(*) n FROM qsl_cards WHERE queued_at IS NOT NULL AND sent_at IS NULL'),
    toSendDirect: one("SELECT COUNT(*) n FROM qsl_cards WHERE queued_at IS NOT NULL AND sent_at IS NULL AND route != 'bureau'"),
    awaiting: one('SELECT COUNT(*) n FROM qsl_cards WHERE sent_at IS NOT NULL AND rcvd_at IS NULL'),
    received: one('SELECT COUNT(*) n FROM qsl_cards WHERE rcvd_at IS NOT NULL'),
    postageYear: one('SELECT COALESCE(SUM(postage_cents), 0) n FROM qsl_cards WHERE substr(sent_at, 1, 4) = ?', year),
    postageAll: one('SELECT COALESCE(SUM(postage_cents), 0) n FROM qsl_cards'),
    unmatchedScans: one('SELECT COUNT(*) n FROM qsl_scans WHERE card_id IS NULL'),
    year,
    settings: settings(log),
  };
}

/**
 * One QSO per entity that neither LoTW nor a card has confirmed, the newest contact, and not already on a card. Each
 * carries the lookup's advice: the route (manager when there is one, never direct for a station that does not
 * return paper cards) and the LoTW or eQSL alternative.
 */
export async function suggestions(log: Log, limit = 30, opts: LookupOptions = {}) {
  const { home, scope } = awardScope(log.stationList);
  const ids = home === null ? null : new Set(scope.dxcc.stations); // the live station's own: never an archive's
  const conf = confirmedEntities(log);
  const carded = new Set((log.db.prepare('SELECT qso_id FROM qsl_cards').all() as { qso_id: number }[]).map((r) => r.qso_id));
  const cardedEntities = new Set<number>();
  const best = new Map<number, { qso: QsoRow; entity: string | null; n: number; fromCall: boolean }>();
  for (const q of log.db.prepare('SELECT * FROM qsos ORDER BY ts DESC').all() as unknown as QsoRow[]) {
    if (busted(q) || (ids && !ids.has(q.station))) continue;
    const e = entityOf(log, q);
    if (e.dxcc === null || conf.lotw.has(e.dxcc) || conf.paper.has(e.dxcc)) continue;
    if (carded.has(q.id)) { cardedEntities.add(e.dxcc); continue; }
    const b = best.get(e.dxcc);
    const fromCall = !(Number((JSON.parse(q.fields) as Record<string, string>).DXCC) > 0);
    if (b) { b.n++; if (!fromCall) b.fromCall = false; } else best.set(e.dxcc, { qso: q, entity: e.entity, n: 1, fromCall });
  }
  const picks = [...best.entries()].filter(([d]) => !cardedEntities.has(d)).slice(0, limit);
  return pool(picks, 4, async ([dxcc, b]) => {
    const f = JSON.parse(b.qso.fields) as Record<string, string>;
    const advice = await adviseCard(log, b.qso.call, dxcc, f.QSL_VIA ?? '', opts);
    return {
      qsoId: b.qso.id, call: b.qso.call, ts: b.qso.ts, band: b.qso.band, mode: b.qso.submode || b.qso.mode, entity: b.entity, dxcc, qsos: b.n,
      via: advice.manager ?? '', route: advice.route, advice,
      reason: `${b.entity ?? 'Entity'} not confirmed`,
      fromCall: b.fromCall,
    };
  });
}

function routeOf(v: unknown, fallback: Route): Route {
  const r = String(v ?? '').toLowerCase();
  return (ROUTES as string[]).includes(r) ? (r as Route) : fallback;
}

/** Queue a card for a QSO (or update the one already there). */
export function queueCard(log: Log, b: Record<string, unknown>): Card {
  return inTx(log.db, () => putCard(log, b));
}
function putCard(log: Log, b: Record<string, unknown>): Card {
  const qsoId = Number(b.qsoId);
  const q = log.qso(qsoId);
  if (!q) throw new Bad('no such QSO');
  const f = JSON.parse(q.fields) as Record<string, string>;
  const e = entityOf(log, q);
  const ex = cardFor(log, qsoId);
  const now = clock().toISOString();
  const via = String(b.via === null ? '' : b.via ?? ex?.via ?? f.QSL_VIA ?? '').toUpperCase().trim().slice(0, 20);
  const route = routeOf(b.route, ex?.route ?? (via ? 'manager' : e.dxcc !== null && US_POST.has(e.dxcc) ? 'direct' : 'bureau'));
  const reason = String(b.reason === null ? '' : b.reason ?? ex?.reason ?? '').slice(0, 80);
  if (ex) {
    log.db.prepare('UPDATE qsl_cards SET route = ?, via = ?, reason = ?, queued_at = COALESCE(queued_at, ?) WHERE id = ?').run(route, via, reason, now, ex.id);
    return toCard(log, cardRow(log, ex.id)!, confirmedBy(log));
  }
  const r = log.db.prepare(`INSERT INTO qsl_cards (id, qso_id, route, via, reason, queued_at, enclosed, note, created_at) VALUES (${nextIdSql('qsl_cards')}, ?, ?, ?, ?, ?, ?, ?, ?)`)
    .run(qsoId, route, via, reason, now, '', '', now);
  return toCard(log, cardRow(log, useId(log.db, 'qsl_cards', Number(r.lastInsertRowid)))!, confirmedBy(log));
}

/**
 * Queue a card, filling the route and via the caller left out from the lookup: the manager when there is one, and
 * not direct for a station that does not return paper cards. A card already there keeps its own.
 */
export async function queueCardAdvised(log: Log, b: Record<string, unknown>, opts: LookupOptions = {}): Promise<Card> {
  const q = log.qso(Number(b.qsoId));
  if (!q || cardFor(log, q.id) || (b.route !== undefined && b.via !== undefined)) return queueCard(log, b);
  const f = JSON.parse(q.fields) as Record<string, string>;
  const a = await adviseCard(log, q.call, entityOf(log, q).dxcc, f.QSL_VIA ?? '', opts);
  return queueCard(log, { ...b, route: b.route ?? a.route, via: b.via === undefined ? a.manager ?? '' : b.via });
}

/**
 * Advice for a card on file: its own via when set, else what the lookup says. The address is the one the address
 * label prints: the manager's on a manager card with a via, else the station's.
 */
export async function cardAdvice(log: Log, id: number, opts: LookupOptions = {}): Promise<QslAdvice> {
  const c = cardRow(log, id);
  if (!c) throw new Bad('no such card');
  const q = log.qso(c.qso_id)!;
  const f = JSON.parse(q.fields) as Record<string, string>;
  const a = await adviseCard(log, q.call, entityOf(log, q).dxcc, c.via || f.QSL_VIA || '', opts);
  const to = c.route === 'manager' && c.via ? c.via : q.call;
  if (a.address?.to !== to) {
    const l = await lookupCall(log, to, opts).catch(() => null);
    a.address = l?.address ? { to, lines: l.address.lines, from: l.address.from } : null;
  }
  return a;
}

function defaultPostage(log: Log, c: CardRow): number {
  if (c.route === 'bureau') return 0;
  const s = settings(log);
  const q = log.qso(c.qso_id)!;
  const { dxcc } = entityOf(log, q);
  return dxcc !== null && US_POST.has(dxcc) ? s.postageUs : s.postageIntl;
}

/** Change a card: route, via, reason, note; sent ({ at, postageCents, enclosed } or false to undo); received (same). */
export function updateCard(log: Log, id: number, b: Record<string, unknown>): Card {
  return inTx(log.db, () => changeCard(log, id, b));
}
function changeCard(log: Log, id: number, b: Record<string, unknown>): Card {
  const c = cardRow(log, id);
  if (!c) throw new Bad('no such card');
  const now = clock();
  const next = { ...c };
  if (b.route !== undefined) next.route = routeOf(b.route, c.route);
  if (b.via !== undefined) next.via = String(b.via ?? '').toUpperCase().trim().slice(0, 20);
  if (b.reason !== undefined) next.reason = String(b.reason ?? '').slice(0, 80);
  if (b.note !== undefined) next.note = String(b.note ?? '').slice(0, 500);
  if (b.sent === false) { next.sent_at = null; next.postage_cents = null; next.enclosed = ''; }
  else if (b.sent !== undefined) {
    const s = (b.sent && typeof b.sent === 'object' ? b.sent : {}) as Record<string, unknown>;
    next.sent_at = toDate(s.at, now);
    next.queued_at ??= next.sent_at;
    next.postage_cents = s.postageCents !== undefined ? Math.max(0, Math.round(Number(s.postageCents) || 0)) : defaultPostage(log, next);
    if (s.enclosed !== undefined) next.enclosed = String(s.enclosed).slice(0, 60);
  }
  if (b.rcvd === false) { next.rcvd_at = null; next.rcvd_route = null; }
  else if (b.rcvd !== undefined) {
    const r = (b.rcvd && typeof b.rcvd === 'object' ? b.rcvd : {}) as Record<string, unknown>;
    next.rcvd_at = toDate(r.at, now);
    next.rcvd_route = routeOf(r.route, next.route);
  }
  if (b.skip === true) next.queued_at = null; // not sending one after all (a card received, no reply owed)
  log.db.prepare(`UPDATE qsl_cards SET route = ?, via = ?, reason = ?, note = ?, queued_at = ?, sent_at = ?, postage_cents = ?, enclosed = ?,
    rcvd_at = ?, rcvd_route = ? WHERE id = ?`).run(next.route, next.via, next.reason, next.note, next.queued_at, next.sent_at, next.postage_cents,
    next.enclosed, next.rcvd_at, next.rcvd_route, id);
  return toCard(log, cardRow(log, id)!, confirmedBy(log));
}

/** A card arrived for a QSO: mark it received, and queue a reply when none was sent. */
export function receiveCard(log: Log, qsoId: number, b: { at?: unknown; route?: unknown; reply?: boolean } = {}): Card {
  return inTx(log.db, () => {
    const ex = cardFor(log, qsoId) ?? null;
    const card = ex ? toCard(log, ex) : queueCard(log, { qsoId, reason: 'Reply to their card', route: b.route });
    const id = card.id;
    if (!ex && b.reply === false) log.db.prepare('UPDATE qsl_cards SET queued_at = NULL WHERE id = ?').run(id);
    return updateCard(log, id, { rcvd: { at: b.at, route: b.route } });
  });
}

export function markSent(log: Log, ids: number[], at?: unknown): { sent: number; postageCents: number } {
  return inTx(log.db, () => {
    let total = 0;
    for (const id of ids) {
      const c = updateCard(log, id, { sent: { at } });
      total += c.postageCents ?? 0;
    }
    return { sent: ids.length, postageCents: total };
  });
}

// ── scans ─────────────────────────────────────────────────────────────

const MIME: Record<string, string> = { 'image/jpeg': 'jpg', 'image/png': 'png', 'image/webp': 'webp' };
const looksLike: Record<string, (b: Buffer) => boolean> = {
  'image/jpeg': (b) => b[0] === 0xff && b[1] === 0xd8 && b[2] === 0xff,
  'image/png': (b) => b.subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])),
  'image/webp': (b) => b.toString('latin1', 0, 4) === 'RIFF' && b.toString('latin1', 8, 12) === 'WEBP',
};
const scanDir = (dataDir: string) => join(dataDir, 'qsl-scans');

export function addScan(log: Log, dataDir: string, b: Record<string, unknown>) {
  const m = /^data:(image\/(?:jpeg|png|webp));base64,([A-Za-z0-9+/=]+)$/.exec(String(b.image ?? ''));
  if (!m) throw new Bad('send image as a data URL (JPEG, PNG or WebP)');
  const buf = Buffer.from(m[2]!, 'base64');
  if (buf.length < 100 || buf.length > 12 * 1024 * 1024) throw new Bad('the image must be under 12 MB');
  if (!looksLike[m[1]!]!(buf)) throw new Bad(`that is not a ${MIME[m[1]!]!.toUpperCase()} image`);
  const call = String(b.call ?? '').toUpperCase().replace(/[^A-Z0-9/]/g, '').slice(0, 20);
  // the file is written inside the transaction, so a row never goes without one; a rollback takes the file away again
  let written = '', id: number;
  try {
    id = inTx(log.db, () => {
      const r = log.db.prepare(`INSERT INTO qsl_scans (id, file, mime, call, note, uploaded_at) VALUES (${nextIdSql('qsl_scans')}, ?, ?, ?, ?, ?)`).run('', m[1]!, call, String(b.note ?? '').slice(0, 200), clock().toISOString());
      const n = useId(log.db, 'qsl_scans', Number(r.lastInsertRowid));
      const file = `${n}.${MIME[m[1]!]}`;
      mkdirSync(scanDir(dataDir), { recursive: true });
      written = join(scanDir(dataDir), file);
      writeFileSync(written, buf);
      log.db.prepare('UPDATE qsl_scans SET file = ? WHERE id = ?').run(file, n);
      return n;
    });
  } catch (e) {
    if (written) rmSync(written, { force: true });
    throw e;
  }
  return scanView(log, (log.db.prepare('SELECT * FROM qsl_scans WHERE id = ?').get(id) as unknown as ScanRow));
}

function scanView(log: Log, s: ScanRow) {
  const cands = s.call ? (log.db.prepare('SELECT id, call, ts, band, mode, submode FROM qsos WHERE call = ? ORDER BY ts DESC LIMIT 8').all(s.call) as { id: number; call: string; ts: string; band: string; mode: string; submode: string }[]) : [];
  return { id: s.id, call: s.call, note: s.note, uploadedAt: s.uploaded_at, cardId: s.card_id, candidates: cands.map((c) => ({ qsoId: c.id, ts: c.ts, band: c.band, mode: c.submode || c.mode })) };
}
export const unmatchedScans = (log: Log) => (log.db.prepare('SELECT * FROM qsl_scans WHERE card_id IS NULL ORDER BY uploaded_at').all() as unknown as ScanRow[]).map((s) => scanView(log, s));

/** Match a scan to a QSO: the card for that QSO is marked received (and a reply queued if none went out). */
export function matchScan(log: Log, scanId: number, b: Record<string, unknown>): Card {
  return inTx(log.db, () => {
    const s = log.db.prepare('SELECT * FROM qsl_scans WHERE id = ?').get(scanId) as unknown as ScanRow | undefined;
    if (!s) throw new Bad('no such scan');
    const qsoId = Number(b.qsoId);
    if (!log.qso(qsoId)) throw new Bad('no such QSO');
    const card = receiveCard(log, qsoId, { route: b.route, at: b.at });
    log.db.prepare('UPDATE qsl_scans SET card_id = ?, call = ? WHERE id = ?').run(card.id, log.qso(qsoId)!.call, scanId);
    return toCard(log, cardRow(log, card.id)!, confirmedBy(log));
  });
}

// ── labels ────────────────────────────────────────────────────────────

const esc = (s: string) => s.replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]!);
const mhz = (freq: string | null) => (freq ? Number(freq).toFixed(3) : '');

/**
 * A printable page of labels on a 30-up sheet (2 5/8 x 1 in, Avery 5160 layout): "qso" labels for the back of a
 * card, "address" labels for envelopes (from the lookup; a card with no address found says so).
 */
export async function labels(log: Log, myCall: string, ids: number[], kind: 'qso' | 'address', opts: LookupOptions = {}): Promise<string> {
  const cards = ids.map((id) => cardRow(log, id)).filter((c): c is CardRow => !!c).map((c) => toCard(log, c));
  const cells: string[] = [];
  const live = liveStation(log.stationList);
  for (const c of cards) {
    const t = new Date(c.qso.ts);
    const to = c.route === 'manager' && c.via ? `${c.qso.call} via ${c.via}` : c.qso.call;
    if (kind === 'qso') {
      // a QSO made from another location than the one printed on the card says where it was made
      const st = log.station(c.qso.station);
      const from = st && live && st.id !== live.id ? `<br>QSO from ${esc(st.grid)}${st.state ? `, ${esc(st.state)}` : ''}` : '';
      cells.push(`<b>To: ${esc(to)}</b><br>${esc(myCall)} confirms our QSO<br>${t.toISOString().slice(0, 10)} ${t.toISOString().slice(11, 16)} UTC · ${esc(mhz(c.qso.freq) || c.qso.band.toLowerCase())} ${c.qso.freq ? 'MHz' : ''} · ${esc(c.qso.mode)}${c.qso.rstSent ? ` · RST ${esc(c.qso.rstSent)}` : ''}${from}<br>${c.rcvdAt ? 'TNX QSL' : 'PSE QSL'} · 73`);
    } else {
      // The manager's address for a manager card, else the station's: attention line first, all from one provider.
      const who = c.route === 'manager' && c.via ? c.via : c.qso.call;
      const l = await lookupCall(log, who, opts).catch(() => null);
      const lines = l?.address?.lines ?? [];
      cells.push(lines.length ? `<b>${esc(who)}</b><br>${lines.map(esc).join('<br>')}` : `<b>${esc(who)}</b><br><i>No address in the lookup. Check QRZ.</i>`);
    }
  }
  const ret = settings(log).returnAddress;
  return `<!doctype html><html><head><meta charset="utf-8"><title>${kind === 'qso' ? 'QSO labels' : 'Address labels'}</title><style>
@page { size: letter; margin: 0.5in 0.19in 0; }
body { margin: 0; font: 9pt/1.25 system-ui, sans-serif; }
.sheet { display: grid; grid-template-columns: repeat(3, 2.625in); grid-auto-rows: 1in; column-gap: 0.125in; }
.l { padding: 0.08in 0.12in; overflow: hidden; box-sizing: border-box; }
.hint { font: 12px system-ui; padding: 8px; background: #f2f2f7; } @media print { .hint { display: none; } }
</style></head><body><div class="hint">${cards.length} label${cards.length === 1 ? '' : 's'} on a 30-up letter sheet (Avery 5160 layout). Print at 100%, no scaling.${kind === 'address' && ret ? ' The return address is on the last label.' : ''}</div>
<div class="sheet">${cells.map((c) => `<div class="l">${c}</div>`).join('')}${kind === 'address' && ret ? `<div class="l"><b>${esc(myCall)}</b><br>${ret.split('\n').map(esc).join('<br>')}</div>` : ''}</div></body></html>`;
}

// ── routes ────────────────────────────────────────────────────────────

const obj = async (c: Ctx) => { const b = await c.body(); return (b && typeof b === 'object' ? b : {}) as Record<string, unknown>; };
const wrap = (fn: (c: Ctx) => unknown) => async (c: Ctx) => {
  try { return await fn(c); } catch (e) { if (e instanceof Bad) return new Reply(422, { error: e.message }); throw e; }
};
const idList = (s: string | null) => (s ?? '').split(',').map(Number).filter((n) => Number.isInteger(n) && n > 0);

export const qsl: Feature = {
  name: 'qsl',
  schema: `
CREATE TABLE IF NOT EXISTS qsl_cards (
  id INTEGER PRIMARY KEY, qso_id INTEGER NOT NULL UNIQUE REFERENCES qsos(id), route TEXT NOT NULL, via TEXT NOT NULL DEFAULT '',
  reason TEXT NOT NULL DEFAULT '', queued_at TEXT, sent_at TEXT, postage_cents INTEGER, enclosed TEXT NOT NULL DEFAULT '',
  rcvd_at TEXT, rcvd_route TEXT, note TEXT NOT NULL DEFAULT '', created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS qsl_scans (
  id INTEGER PRIMARY KEY, file TEXT NOT NULL, mime TEXT NOT NULL, call TEXT NOT NULL DEFAULT '', note TEXT NOT NULL DEFAULT '',
  uploaded_at TEXT NOT NULL, card_id INTEGER REFERENCES qsl_cards(id)
);
${idHighSchema('qsl_cards')}
${idHighSchema('qsl_scans')}`,
  routes: [
    { method: 'GET', path: '/api/qsl/summary', handle: ({ log }) => summary(log) },
    { method: 'GET', path: '/api/qsl/cards', handle: ({ log, url }) => listCards(log, (['send', 'await', 'recv'].includes(url.searchParams.get('tab') ?? '') ? url.searchParams.get('tab') : 'send') as Tab) },
    { method: 'GET', path: '/api/qsl/suggest', handle: ({ log }) => suggestions(log) },
    { method: 'POST', path: '/api/qsl/cards', handle: wrap(async (c) => queueCardAdvised(c.log, await obj(c))) },
    { method: 'GET', path: /^\/api\/qsl\/cards\/(?<id>\d+)\/advice$/, handle: wrap(({ log, params }) => cardAdvice(log, Number(params.id))) },
    { method: 'POST', path: '/api/qsl/cards/sent', handle: wrap(async (c) => { const b = await obj(c); return markSent(c.log, (Array.isArray(b.ids) ? b.ids : []).map(Number).filter((n) => cardRow(c.log, n)), b.at); }) },
    {
      method: 'GET', path: /^\/api\/qsl\/qso\/(?<id>\d+)$/, handle: ({ log, params }) => {
        const c = cardFor(log, Number(params.id));
        return { card: c ? toCard(log, c, confirmedBy(log)) : null, warnings: cardWarnings(log, Number(params.id)) };
      },
    },
    { method: 'POST', path: /^\/api\/qsl\/qso\/(?<id>\d+)\/received$/, handle: wrap(async (c) => { const b = await obj(c); return receiveCard(c.log, Number(c.params.id), { at: b.at, route: b.route, reply: b.reply !== false }); }) },
    { method: 'PUT', path: /^\/api\/qsl\/cards\/(?<id>\d+)$/, handle: wrap(async (c) => updateCard(c.log, Number(c.params.id), await obj(c))) },
    {
      method: 'DELETE', path: /^\/api\/qsl\/cards\/(?<id>\d+)$/, handle: wrap(({ log, params }) => {
        const id = Number(params.id);
        if (!cardRow(log, id)) throw new Bad('no such card');
        inTx(log.db, () => {
          log.db.prepare('UPDATE qsl_scans SET card_id = NULL WHERE card_id = ?').run(id);
          log.db.prepare('DELETE FROM qsl_cards WHERE id = ?').run(id);
        });
        return { deleted: id };
      }),
    },
    {
      method: 'PUT', path: '/api/qsl/settings', handle: wrap(async (c) => {
        const b = await obj(c);
        // everything is checked before anything is saved
        const save: [string, string][] = [];
        if (b.returnAddress !== undefined) save.push(['qsl.return', String(b.returnAddress ?? '').slice(0, 300)]);
        for (const [k, key] of [['postageUs', 'qsl.postage.us'], ['postageIntl', 'qsl.postage.intl']] as const) {
          if (b[k] === undefined) continue;
          const v = Math.round(Number(b[k]));
          if (!(v > 0 && v < 10_000)) throw new Bad(`${k} is in cents`);
          save.push([key, String(v)]);
        }
        inTx(c.log.db, () => { for (const [k, v] of save) c.log.setState(k, v); });
        return settings(c.log);
      }),
    },
    {
      method: 'GET', path: '/api/qsl/labels', handle: async ({ log, cfg, url, res }) => {
        const ids = idList(url.searchParams.get('ids'));
        const myCall = cfg.stations.find((s) => !s.archive)?.callsign ?? cfg.stations[0]?.callsign ?? '';
        const html = await labels(log, myCall.toUpperCase(), ids, url.searchParams.get('kind') === 'address' ? 'address' : 'qso');
        res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
        res.end(html);
      },
    },
    { method: 'GET', path: '/api/qsl/scans', handle: ({ log }) => unmatchedScans(log) },
    { method: 'POST', path: '/api/qsl/scans', handle: wrap(async (c) => addScan(c.log, c.cfg.dataDir, await obj(c))) },
    {
      method: 'PUT', path: /^\/api\/qsl\/scans\/(?<id>\d+)$/, handle: wrap(async (c) => {
        const b = await obj(c);
        const call = String(b.call ?? '').toUpperCase().replace(/[^A-Z0-9/]/g, '').slice(0, 20);
        const r = c.log.db.prepare('UPDATE qsl_scans SET call = ? WHERE id = ?').run(call, Number(c.params.id));
        if (!r.changes) throw new Bad('no such scan');
        return scanView(c.log, c.log.db.prepare('SELECT * FROM qsl_scans WHERE id = ?').get(Number(c.params.id)) as unknown as ScanRow);
      }),
    },
    { method: 'POST', path: /^\/api\/qsl\/scans\/(?<id>\d+)\/match$/, handle: wrap(async (c) => matchScan(c.log, Number(c.params.id), await obj(c))) },
    {
      method: 'GET', path: /^\/api\/qsl\/scans\/(?<id>\d+)\/image$/, handle: ({ log, cfg, params, res }) => {
        const s = log.db.prepare('SELECT * FROM qsl_scans WHERE id = ?').get(Number(params.id)) as unknown as ScanRow | undefined;
        if (!s || !s.file) return new Reply(404, { error: 'no such scan' });
        let buf: Buffer;
        try { buf = readFileSync(join(scanDir(cfg.dataDir), s.file)); } catch { return new Reply(404, { error: 'scan file missing' }); }
        res.writeHead(200, { 'Content-Type': s.mime, 'Cache-Control': 'private, max-age=86400' });
        res.end(buf);
      },
    },
    {
      method: 'DELETE', path: /^\/api\/qsl\/scans\/(?<id>\d+)$/, handle: wrap(({ log, cfg, params }) => {
        const s = log.db.prepare('SELECT * FROM qsl_scans WHERE id = ?').get(Number(params.id)) as unknown as ScanRow | undefined;
        if (!s) throw new Bad('no such scan');
        log.db.prepare('DELETE FROM qsl_scans WHERE id = ?').run(s.id);
        // the file only once the row is gone: a row never points at a missing picture
        try { if (s.file) rmSync(join(scanDir(cfg.dataDir), s.file), { force: true }); } catch (e) { console.error(`qsl scan ${s.id}:`, (e as Error).message); }
        return { deleted: s.id };
      }),
    },
  ],
};

