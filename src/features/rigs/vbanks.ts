// Virtual banks: named runs of channels on a radio ("2 m repeaters" on 001-036), kept by W1GIV, never by the radio.
//
// A virtual bank is a name and a channel range on one radio; the entries on channels inside the range are its
// members. The same name on several radios is the same virtual bank, and W1GIV keeps it in the same order on every
// one of them:
//   - a Heard or Worked mark never moves an entry: every virtual bank keeps the operator's own order (the owner,
//     2026-12-17, after verified-first broke the IC-7100's air bank, laid out by airport: "organized ones should not
//     get re-written");
//   - moving an entry in a virtual bank on one radio moves it on every radio that has the same virtual bank;
//   - a new entry goes at the end of its virtual bank;
//   - a full virtual bank refuses a new entry and names the last entry nobody verified as the one that could make room:
//     W1GIV never takes out a verified entry, and takes out an unverified one only when asked.
// A layout repacks a radio's virtual banks with free channels at the end of each (2 by default); when that does not fit
// it takes out unverified entries from the ends of the banks that have the most of them, never a verified one. It is
// shown first and applied only when asked, because every channel that moves needs the radio programmed again.
// On a radio with banks of its own (the IC-7100's A-E) a virtual bank stays inside one of them.
import type { Log } from '../../db.js';
import { inSnapshot, rollback } from '../../dbsafe.js';
import { bandFromFreq } from '../../qso.js';
import { parseStoredProfile, channelLabel, channelFromLabel, bankIndex, UNREADABLE_TX, type RigProfile } from './fit.js';

export const VBANK_SCHEMA = `
CREATE TABLE IF NOT EXISTS rigs_vbanks (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  rig_id INTEGER NOT NULL REFERENCES rigs_rigs(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  first_ch INTEGER NOT NULL,
  last_ch INTEGER NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  UNIQUE (rig_id, name)
);
`;

/** Free channels a layout keeps at the end of each virtual bank (the operator, 2026-12-16). */
export const SPARE = 2;

/** A request W1GIV refuses, with the reason (HTTP 400). */
export class VBankError extends Error {}
export class VBankMissing extends Error { constructor() { super('not found'); } }

interface Row { id: number; rig_id: number; name: string; first_ch: number; last_ch: number }
interface Member { id: number; channel: number; name: string; verified: boolean }
interface RigInfo { name: string; channels: number | null; profile: RigProfile }

export interface VBankJson {
  id: number; rig: number; name: string;
  first: number; last: number; firstLabel: string; lastLabel: string;
  /** Channels in the range, and how many hold an entry. */
  size: number; used: number; free: number; full: boolean;
  /** Entry ids in channel order. */
  members: number[];
  /** When full: the last entry nobody verified, which could make room (taken out only when asked). */
  dropCandidate: { id: number; name: string } | null;
}

const now = () => new Date().toISOString();

function rigInfo(log: Log, rig: number): RigInfo {
  const r = log.db.prepare('SELECT name, channels, profile FROM rigs_rigs WHERE id = ?').get(rig) as { name: string; channels: number | null; profile: string } | undefined;
  if (!r) throw new VBankError(`no rig ${rig}`);
  return { name: r.name, channels: r.channels, profile: parseStoredProfile(r.profile) };
}
const rowsOf = (log: Log, rig?: number): Row[] => (rig === undefined
  ? log.db.prepare('SELECT id, rig_id, name, first_ch, last_ch FROM rigs_vbanks ORDER BY rig_id, first_ch').all()
  : log.db.prepare('SELECT id, rig_id, name, first_ch, last_ch FROM rigs_vbanks WHERE rig_id = ? ORDER BY first_ch').all(rig)) as unknown as Row[];
function rowById(log: Log, id: number): Row {
  const r = log.db.prepare('SELECT id, rig_id, name, first_ch, last_ch FROM rigs_vbanks WHERE id = ?').get(id) as unknown as Row | undefined;
  if (!r) throw new VBankMissing();
  return r;
}
const sameName = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

/** The verified mark lives in a column added by later versions: a log without it has nothing verified. */
function verifiedSql(log: Log): string {
  const cols = (log.db.prepare('PRAGMA table_info(rigs_memories)').all() as { name: string }[]).map((c) => c.name);
  return cols.includes('verified') ? "COALESCE(m.verified, '') IN ('rx', 'txrx')" : '0';
}
function membersOf(log: Log, r: Pick<Row, 'rig_id' | 'first_ch' | 'last_ch'>): Member[] {
  const rows = log.db.prepare(`SELECT s.memory_id id, s.channel, m.name, ${verifiedSql(log)} v FROM rigs_memory_slots s
    JOIN rigs_memories m ON m.id = s.memory_id WHERE s.rig_id = ? AND s.channel BETWEEN ? AND ? ORDER BY s.channel`)
    .all(r.rig_id, r.first_ch, r.last_ch) as { id: number; channel: number; name: string; v: number }[];
  return rows.map((x) => ({ id: x.id, channel: x.channel, name: x.name, verified: x.v === 1 }));
}
/** Verified entries first, then the rest, each part in the order given. */
/** The order a virtual bank keeps: its own, whatever is verified. */
function canonical(order: Member[]): Member[] {
  return [...order];
}
const lastUnverified = (members: Member[]): Member | null => canonical(members).filter((m) => !m.verified).at(-1) ?? null;

function json(log: Log, r: Row, info: RigInfo): VBankJson {
  const members = membersOf(log, r);
  const size = r.last_ch - r.first_ch + 1;
  const full = members.length >= size;
  const cand = full ? lastUnverified(members) : null;
  return {
    id: r.id, rig: r.rig_id, name: r.name, first: r.first_ch, last: r.last_ch,
    firstLabel: channelLabel(info.profile, r.first_ch), lastLabel: channelLabel(info.profile, r.last_ch),
    size, used: members.length, free: Math.max(0, size - members.length), full,
    members: members.map((m) => m.id), dropCandidate: cand ? { id: cand.id, name: cand.name } : null,
  };
}

export function listVBanks(log: Log, rig?: number): VBankJson[] {
  return inSnapshot(log.db, () => vbankList(log, rig));
}
function vbankList(log: Log, rig?: number): VBankJson[] {
  const infos = new Map<number, RigInfo>();
  return rowsOf(log, rig).map((r) => {
    let info = infos.get(r.rig_id);
    if (!info) { info = rigInfo(log, r.rig_id); infos.set(r.rig_id, info); }
    return json(log, r, info);
  });
}
export function getVBank(log: Log, id: number): VBankJson {
  const r = rowById(log, id);
  return json(log, r, rigInfo(log, r.rig_id));
}

/** For the channel list: the virtual bank a radio's channel is in, by name. */
export function vbankLookup(log: Log): (rig: number, channel: number) => string | null {
  // a log opened by code that has not made the table yet (an older schema being migrated) has no virtual banks
  if (!log.db.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'rigs_vbanks'").get()) return () => null;
  const by = new Map<number, Row[]>();
  for (const r of rowsOf(log)) by.set(r.rig_id, [...(by.get(r.rig_id) ?? []), r]);
  return (rig, ch) => by.get(rig)?.find((r) => ch >= r.first_ch && ch <= r.last_ch)?.name ?? null;
}

function channelOf(info: RigInfo, v: unknown, what: string): number {
  const ch = typeof v === 'number' ? v : v === undefined || v === null || v === '' ? NaN : channelFromLabel(info.profile, String(v)) ?? NaN;
  if (!Number.isSafeInteger(ch) || ch < 1) throw new VBankError(`${what}: ${v === undefined || v === '' ? 'missing' : `${String(v)} is not one of the radio's channels`}`);
  if (info.channels && ch > info.channels) throw new VBankError(`${what}: ${channelLabel(info.profile, ch)} is past the radio's ${info.channels} channels`);
  return ch;
}
function checkRange(log: Log, rig: number, info: RigInfo, name: string, first: number, last: number, except?: number) {
  const p = info.profile;
  if (last < first) throw new VBankError(`${name}: the last channel (${channelLabel(p, last)}) comes before the first (${channelLabel(p, first)})`);
  const a = bankIndex(p, first), b = bankIndex(p, last);
  if (a !== b) {
    const word = p.bankWord || 'bank';
    throw new VBankError(`${name}: ${channelLabel(p, first)}-${channelLabel(p, last)} crosses from one ${word} into the next: a virtual bank stays inside one of the radio's ${word}s`);
  }
  for (const o of rowsOf(log, rig)) {
    if (o.id === except) continue;
    if (sameName(o.name, name)) throw new VBankError(`${info.name} already has a virtual bank called ${o.name}`);
    if (first <= o.last_ch && last >= o.first_ch) throw new VBankError(`${name}: ${channelLabel(p, first)}-${channelLabel(p, last)} overlaps ${o.name} (${channelLabel(p, o.first_ch)}-${channelLabel(p, o.last_ch)})`);
  }
}
const nameOf = (v: unknown): string => {
  if (v !== undefined && v !== null && typeof v !== 'string') throw new VBankError('name must be text');
  const t = v === undefined || v === null ? '' : String(v).replace(/\s+/g, ' ').trim();
  if (!t) throw new VBankError('a virtual bank needs a name');
  if (t.length > 40) throw new VBankError('a virtual bank name holds at most 40 characters');
  return t;
};

/** Make a virtual bank on a radio, or change one (name or range). Channels never move: entries outside a new range
 * simply stop being in the bank. Channels may be numbers or the labels the radio shows ("A23", "345"). */
/** Where the radio's own banks lie is in its profile: when that cannot be read, no bank is made or moved by a guess. */
function banksKnown(info: { name: string; profile: RigProfile }): void {
  if (info.profile.tx === UNREADABLE_TX) throw new VBankError(`${info.name}'s stored profile cannot be read, so where its banks lie is not known: save its profile again first`);
}
export function saveVBank(log: Log, b: Record<string, unknown>, opts: { rig?: number; id?: number }): VBankJson {
  const base = opts.id !== undefined ? rowById(log, opts.id) : null;
  const rig = base?.rig_id ?? opts.rig;
  if (rig === undefined) throw new VBankError('rig is required');
  const info = rigInfo(log, rig);
  banksKnown(info);
  const name = 'name' in b || !base ? nameOf(b.name) : base.name;
  const first = 'first' in b || !base ? channelOf(info, b.first, 'first channel') : base.first_ch;
  const last = 'last' in b || !base ? channelOf(info, b.last, 'last channel') : base.last_ch;
  checkRange(log, rig, info, name, first, last, base?.id);
  let id = base?.id;
  if (base) log.db.prepare('UPDATE rigs_vbanks SET name = ?, first_ch = ?, last_ch = ?, updated_at = ? WHERE id = ?').run(name, first, last, now(), base.id);
  else id = Number(log.db.prepare('INSERT INTO rigs_vbanks (rig_id, name, first_ch, last_ch, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)').run(rig, name, first, last, now(), now()).lastInsertRowid);
  return getVBank(log, id!);
}
export function deleteVBank(log: Log, id: number): { ok: true } {
  rowById(log, id);
  log.db.prepare('DELETE FROM rigs_vbanks WHERE id = ?').run(id);
  return { ok: true };
}

/** Put the given entries of each bank on its channels in that order, from the bank's first channel. Two passes, so
 * entries can trade channels and cross banks without two of them ever holding one channel. */
function placeAll(log: Log, rig: number, plan: { first: number; order: Member[] }[]): number {
  const upd = log.db.prepare('UPDATE rigs_memory_slots SET channel = ? WHERE rig_id = ? AND memory_id = ?');
  let moved = 0;
  for (const p of plan) for (const m of p.order) upd.run(-m.id, rig, m.id);
  for (const p of plan) p.order.forEach((m, i) => { upd.run(p.first + i, rig, m.id); if (m.channel !== p.first + i) moved++; });
  return moved;
}
function tx<T>(log: Log, fn: () => T): T {
  if (log.db.isTransaction) return fn();
  log.db.exec('BEGIN');
  try { const out = fn(); log.db.exec('COMMIT'); return out; } catch (e) { rollback(log.db); throw e; }
}
/** The bank's own order, with no gaps. */
function normalize(log: Log, r: Row, order?: Member[]): number {
  const members = order ?? membersOf(log, r);
  if (members.length > r.last_ch - r.first_ch + 1) throw new VBankError(`${r.name} holds more entries than channels`);
  return placeAll(log, r.rig_id, [{ first: r.first_ch, order: canonical(members) }]);
}

/**
 * Put a virtual bank in a new order (the entry ids, every member once). Every other radio with a virtual bank of the
 * same name gets the same order for the entries it shares; its own other entries keep their places. Returns the banks
 * that changed.
 */
export function reorderVBank(log: Log, id: number, ids: unknown): VBankJson[] {
  const r = rowById(log, id);
  const list = Array.isArray(ids) ? ids.map(Number) : [];
  return tx(log, () => {
    const members = membersOf(log, r);
    const want = new Set(members.map((m) => m.id));
    if (list.length !== members.length || new Set(list).size !== list.length || list.some((x) => !want.has(x))) {
      throw new VBankError(`the new order must list each of the ${members.length} entries in ${r.name} once`);
    }
    const byId = new Map(members.map((m) => [m.id, m]));
    const rank = new Map(list.map((x, i) => [x, i]));
    const changed: number[] = [];
    if (normalize(log, r, list.map((x) => byId.get(x)!))) changed.push(r.id);
    for (const o of rowsOf(log)) {
      if (o.id === r.id || !sameName(o.name, r.name)) continue;
      const theirs = membersOf(log, o);
      const shared = theirs.filter((m) => rank.has(m.id)).sort((a, b) => rank.get(a.id)! - rank.get(b.id)!);
      let k = 0;
      const merged = theirs.map((m) => (rank.has(m.id) ? shared[k++]! : m));
      if (normalize(log, o, merged)) changed.push(o.id);
    }
    return changed.map((x) => getVBank(log, x));
  });
}


/**
 * Where a new entry goes in a radio's virtual bank: the channel after its last entry. A full bank is refused, naming
 * the unverified entry that could make room; with makeRoom that entry is taken out first (never a verified one).
 * Call inside a transaction with the assignment that follows, so a refusal there puts the entry taken out back.
 */
export function vbankChannelFor(log: Log, rig: number, bankName: string, memoryId: number, makeRoom = false): { channel: number; tookOut: { id: number; name: string } | null; bank: Row } {
  const info = rigInfo(log, rig);
  const r = rowsOf(log, rig).find((x) => sameName(x.name, bankName));
  if (!r) throw new VBankError(`${info.name} has no virtual bank called ${bankName}`);
  const on = log.db.prepare('SELECT channel FROM rigs_memory_slots WHERE rig_id = ? AND memory_id = ?').get(rig, memoryId) as { channel: number } | undefined;
  if (on) throw new VBankError(`it is already on ${info.name}, channel ${channelLabel(info.profile, on.channel)}`);
  let members = membersOf(log, r);
  const size = r.last_ch - r.first_ch + 1;
  let tookOut: Member | null = null;
  if (members.length >= size) {
    const cand = lastUnverified(members);
    if (!makeRoom || !cand) {
      throw new VBankError(`${r.name} on ${info.name} is full (${size} channels)`
        + (cand ? `: taking out ${cand.name}, which is not verified, would make room` : ', and every entry in it is verified'));
    }
    log.db.prepare('DELETE FROM rigs_memory_slots WHERE rig_id = ? AND memory_id = ?').run(rig, cand.id);
    tookOut = cand;
    members = members.filter((m) => m.id !== cand.id);
  }
  placeAll(log, rig, [{ first: r.first_ch, order: canonical(members) }]);
  return { channel: r.first_ch + members.length, tookOut: tookOut ? { id: tookOut.id, name: tookOut.name } : null, bank: r };
}
/** After a new entry is on its channel: the bank closes any gap. */
export function settleVBank(log: Log, bankId: number): void { normalize(log, rowById(log, bankId)); }

// ---------- making virtual banks ----------

const prettyBand = (b: string) => b.replace(/^(\d+(?:\.\d+)?)(m|cm|mm)$/i, (_, n: string, u: string) => `${n} ${u.toLowerCase()}`);

/**
 * A radio's first virtual banks, from what is on it now: each run of channels whose entries share a Category (and a
 * band, when the Category spans several on this radio) becomes a virtual bank of that name, over exactly the channels
 * it holds now, so nothing moves. A run never crosses one of the radio's own banks. Refused when the radio has
 * virtual banks already.
 */
export function seedVBanks(log: Log, rig: number): VBankJson[] {
  const info = rigInfo(log, rig);
  banksKnown(info);
  if (rowsOf(log, rig).length) throw new VBankError(`${info.name} has virtual banks already: change those, or delete them to start again`);
  const slots = log.db.prepare('SELECT s.channel, m.grp, CAST(m.freq_hz AS REAL) AS freq_hz FROM rigs_memory_slots s JOIN rigs_memories m ON m.id = s.memory_id WHERE s.rig_id = ? ORDER BY s.channel')
    .all(rig) as { channel: number; grp: string; freq_hz: number }[];
  if (!slots.length) throw new VBankError(`${info.name} has no channels in its plan yet`);
  const band = (hz: number) => bandFromFreq(String(hz / 1e6)) ?? '';
  const runs: { grp: string; band: string; first: number; last: number }[] = [];
  for (const s of slots) {
    const g = s.grp || 'Uncategorized', bd = band(s.freq_hz), cur = runs.at(-1);
    if (cur && cur.grp === g && cur.band === bd && bankIndex(info.profile, cur.first) === bankIndex(info.profile, s.channel)) cur.last = s.channel;
    else runs.push({ grp: g, band: bd, first: s.channel, last: s.channel });
  }
  const bands = new Map<string, Set<string>>();
  for (const r of runs) bands.set(r.grp, (bands.get(r.grp) ?? new Set()).add(r.band));
  const used = new Set<string>();
  return tx(log, () => runs.map((r) => {
    let name = (bands.get(r.grp)!.size > 1 && r.band ? `${r.grp} ${prettyBand(r.band)}` : r.grp).slice(0, 40);
    for (let k = 2; used.has(name.toLowerCase()); k++) name = `${(bands.get(r.grp)!.size > 1 && r.band ? `${r.grp} ${prettyBand(r.band)}` : r.grp).slice(0, 36)} ${k}`;
    used.add(name.toLowerCase());
    return saveVBank(log, { name, first: r.first, last: r.last }, { rig });
  }));
}

export interface LayoutPlan {
  rig: number; spare: number; applied: boolean;
  banks: { id: number; name: string; from: string; to: string; first: number; last: number; entries: number; tookOut: { id: number; name: string }[] }[];
  /** Unverified entries taken out (or to be) so every bank keeps its free channels. */
  tookOut: { id: number; name: string; bank: string }[];
  /** Channels that change: the radio needs programming again when this is not 0. */
  moved: number;
}

/**
 * Repack a radio's virtual banks one after another, each in its own order, with `spare` free channels at
 * the end of each. Banks keep their order; inside a radio's own bank (7100 A-E) they stay in that bank. When they do
 * not fit, unverified entries are taken out from the ends of the banks that have the most of them; never a verified
 * one (then it is refused). Shown only, unless apply.
 */
export function layoutVBanks(log: Log, rig: number, opts: { spare?: number; apply?: boolean } = {}): LayoutPlan {
  const info = rigInfo(log, rig);
  banksKnown(info);
  const spare = opts.spare === undefined ? SPARE : Math.trunc(Number(opts.spare));
  if (!(spare >= 0 && spare <= 50)) throw new VBankError('spare must be 0 to 50 free channels a bank');
  const rows = rowsOf(log, rig);
  if (!rows.length) throw new VBankError(`${info.name} has no virtual banks yet`);
  const p = info.profile;
  // the stretch of channels each bank is packed into: its radio bank, or the whole radio
  const span = (r: Row): [number, number] => {
    const b = bankIndex(p, r.first_ch);
    if (b === null || !p.bankSize) return [1, info.channels ?? Number.MAX_SAFE_INTEGER];
    return [b * p.bankSize + 1, Math.min((b + 1) * p.bankSize, info.channels ?? Number.MAX_SAFE_INTEGER)];
  };
  const groups = new Map<string, Row[]>();
  for (const r of rows) { const k = span(r).join('-'); groups.set(k, [...(groups.get(k) ?? []), r]); }
  const result: LayoutPlan = { rig, spare, applied: false, banks: [], tookOut: [], moved: 0 };
  const plan: { row: Row; first: number; last: number; order: Member[] }[] = [];
  for (const [k, list] of groups) {
    const [lo, hi] = k.split('-').map(Number) as [number, number];
    const loose = (log.db.prepare('SELECT channel FROM rigs_memory_slots WHERE rig_id = ? AND channel BETWEEN ? AND ? ORDER BY channel').all(rig, lo, hi) as { channel: number }[])
      .filter((s) => !list.some((r) => s.channel >= r.first_ch && s.channel <= r.last_ch));
    if (loose.length) {
      throw new VBankError(`channels not in any virtual bank: ${loose.slice(0, 8).map((s) => channelLabel(p, s.channel)).join(', ')}${loose.length > 8 ? ` and ${loose.length - 8} more` : ''}. Put them in one first`);
    }
    const members = list.map((r) => canonical(membersOf(log, r)));
    let over = members.reduce((n, m) => n + m.length + spare, 0) - (hi - lo + 1);
    const out = list.map(() => [] as Member[]);
    while (over > 0) {
      let pick = -1, most = 0;
      members.forEach((m, i) => { const n = m.filter((x) => !x.verified).length; if (n >= most && n > 0) { most = n; pick = i; } });
      if (pick < 0) {
        throw new VBankError(`${channelLabel(p, lo)}-${channelLabel(p, hi)} is ${over} channel${over === 1 ? '' : 's'} short for ${spare} free in every virtual bank, and every entry left is verified`);
      }
      const m = members[pick]!, gone = m.filter((x) => !x.verified).at(-1)!;
      members[pick] = m.filter((x) => x !== gone);
      out[pick]!.push(gone);
      over--;
    }
    let cur = lo;
    list.forEach((r, i) => {
      const first = cur, last = cur + members[i]!.length + spare - 1;
      cur = last + 1;
      plan.push({ row: r, first, last, order: members[i]! });
      result.banks.push({ id: r.id, name: r.name, from: `${channelLabel(p, r.first_ch)}-${channelLabel(p, r.last_ch)}`, to: `${channelLabel(p, first)}-${channelLabel(p, last)}`,
        first, last, entries: members[i]!.length, tookOut: out[i]!.map((x) => ({ id: x.id, name: x.name })) });
      for (const x of out[i]!) result.tookOut.push({ id: x.id, name: x.name, bank: r.name });
    });
  }
  result.moved = plan.reduce((n, b) => n + b.order.filter((m, i) => m.channel !== b.first + i).length, 0) + result.tookOut.length;
  if (!opts.apply) return result;
  tx(log, () => {
    const del = log.db.prepare('DELETE FROM rigs_memory_slots WHERE rig_id = ? AND memory_id = ?');
    for (const x of result.tookOut) del.run(rig, x.id);
    const upd = log.db.prepare('UPDATE rigs_vbanks SET first_ch = ?, last_ch = ?, updated_at = ? WHERE id = ?');
    // ranges first under temporary numbers, so two banks never overlap on the way
    for (const b of plan) upd.run(-b.last, -b.first, now(), b.row.id);
    for (const b of plan) upd.run(b.first, b.last, now(), b.row.id);
    placeAll(log, rig, plan.map((b) => ({ first: b.first, order: b.order })));
  });
  result.applied = true;
  return result;
}
