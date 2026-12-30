// 47 CFR Part 97 (the amateur service rules) from the official eCFR API, cached in part97_* tables and refreshed
// weekly. The eCFR "full" endpoint answers with the whole part as XML (it needs gzip, which fetch sends and
// unpacks); its date comes from titles.json (title 47's up_to_date_as_of). A failed fetch keeps the old copy.
// Routes: /api/part97 (subparts and section list), /api/part97/section/<num>, /api/part97/search?q=.
import type { Feature } from './types.js';
import { Reply } from './types.js';
import type { Log } from '../db.js';
import { clock } from '../extras.js';
import { PART97_NOTES } from './part97-notes.js';
import { BIG, readJson, readText, safeFetch } from '../net.js';

const TITLES = 'https://www.ecfr.gov/api/versioner/v1/titles.json';
const fullUrl = (date: string) => `https://www.ecfr.gov/api/versioner/v1/full/${date}/title-47.xml?part=97`;
const UA = 'w1giv-station-manager';
export const REFRESH_MS = 7 * 24 * 3600_000;
const RETRY_MS = 6 * 3600_000;

// ─── A small XML reader (the eCFR XML is well formed) ─────────────────────────────────────────────────────────
interface El { tag: string; attrs: Record<string, string>; kids: (El | string)[] }

const ENT: Record<string, string> = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", nbsp: ' ' };
const unent = (s: string) => s.replace(/&(#x[0-9a-fA-F]+|#\d+|\w+);/g, (m, e: string) => {
  if (e[0] === '#') {
    const code = e[1] === 'x' ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10);
    return Number.isFinite(code) && code > 0 && code < 0x110000 ? String.fromCodePoint(code) : m;
  }
  return ENT[e] ?? m;
});

const MAX_DEPTH = 64;

export function parseXml(xml: string): El {
  // one without its end would be searched for to the end of the text at every other one
  for (const [open, end] of [['<!--', '-->'], ['<?', '?>']] as const) {
    if (xml.lastIndexOf(open) > xml.lastIndexOf(end)) throw new Error('the eCFR XML of Part 97 has a comment without an end');
  }
  const root: El = { tag: '#root', attrs: {}, kids: [] };
  const stack = [root];
  const re = /<!--[\s\S]*?-->|<\?[\s\S]*?\?>|<(\/?)([A-Za-z][\w:.-]*)((?:\s+[\w:.-]+\s*=\s*(?:"[^"]*"|'[^']*'))*)\s*(\/?)>|([^<]+)/g;
  for (let m: RegExpExecArray | null; (m = re.exec(xml)); ) {
    const top = stack[stack.length - 1]!;
    if (m[5] !== undefined) { top.kids.push(unent(m[5])); continue; }
    if (!m[2]) continue; // comment or declaration
    if (m[1]) {
      const at = stack.map((e) => e.tag).lastIndexOf(m[2]);
      if (at > 0) stack.length = at; // tolerate a stray close tag
      continue;
    }
    const attrs: Record<string, string> = {};
    for (const a of m[3]!.matchAll(/([\w:.-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g)) attrs[a[1]!] = unent(a[2] ?? a[3] ?? '');
    const el: El = { tag: m[2], attrs, kids: [] };
    top.kids.push(el);
    if (!m[4]) stack.push(el);
    // deeper than any part of the CFR goes; the walks over the tree recurse
    if (stack.length > MAX_DEPTH + 1) throw new Error('the eCFR XML of Part 97 is nested too deep');
  }
  return root;
}

const ITALIC_ON = '';
const ITALIC_OFF = '';
/** Text of an element, italics wrapped in private-use markers (the page turns them into <em>). */
function inline(n: El | string, marks = true): string {
  if (typeof n === 'string') return n;
  if (n.tag === 'br') return ' ';
  const inner = n.kids.map((k) => inline(k, marks)).join('');
  return marks && (n.tag === 'I' || n.tag === 'E') && inner.trim() ? `${ITALIC_ON}${inner}${ITALIC_OFF}` : inner;
}
const squash = (s: string) => s.replace(/\s+/g, ' ').trim();
export const plain = (s: string) => s.replace(/[]/g, '');
const els = (n: El, tag: string) => n.kids.filter((k): k is El => typeof k !== 'string' && k.tag === tag);
const find = (n: El, tag: string): El | undefined => {
  for (const k of n.kids) if (typeof k !== 'string') { if (k.tag === tag) return k; const f = find(k, tag); if (f) return f; }
  return undefined;
};

// ─── Paragraph levels: (a) -> (1) -> (i) -> (A) -> (1) ────────────────────────────────────────────────────────
type Kind = 'lower' | 'digit' | 'roman' | 'upper' | 'ROMAN';
const ROMAN: Record<string, number> = { i: 1, v: 5, x: 10 };
function romanValue(s: string): number {
  if (!/^[ivx]+$/.test(s)) return 0;
  let n = 0;
  for (let i = 0; i < s.length; i++) { const v = ROMAN[s[i]!]!; n += ROMAN[s[i + 1]!] > v ? -v : v; }
  return n;
}
/** The readings a label like "i" can have: a letter and/or a roman numeral, with their order values. */
function readings(label: string): { kind: Kind; value: number; ambiguous: boolean }[] {
  const out: { kind: Kind; value: number; ambiguous: boolean }[] = [];
  const letters = /^[a-z]+$/.test(label) ? label : /^[A-Z]+$/.test(label) ? label : '';
  if (/^\d+$/.test(label)) return [{ kind: 'digit', value: Number(label), ambiguous: false }];
  const value = (s: string) => (s.length === 1 ? s.charCodeAt(0) - 96 : 26 + (s.charCodeAt(0) - 96)); // aa after z
  if (letters) {
    const lower = label === label.toLowerCase();
    const rv = romanValue(label.toLowerCase());
    const ambiguous = rv > 0 && label.length === 1;
    if (label.length === 1 || rv === 0) out.push({ kind: lower ? 'lower' : 'upper', value: value(label.toLowerCase()), ambiguous });
    if (rv > 0) out.push({ kind: lower ? 'roman' : 'ROMAN', value: rv, ambiguous });
  }
  return out;
}

/** Assigns an indentation level to each paragraph from its (a)/(1)/(i)/(A) label. */
export function makeLeveler() {
  const stack: { kind: Kind; value: number }[] = [];
  let last = 0;
  return (text: string): number => {
    const m = /^\((\w+)\)/.exec(text.trim());
    const rs = m ? readings(m[1]!) : [];
    if (!rs.length) return stack.length ? last : 0;
    // continue a level already open: the deepest one the label follows
    for (let i = stack.length - 1; i >= 0; i--) {
      for (const r of rs) {
        const s = stack[i]!;
        if (s.kind !== r.kind) continue;
        if (r.ambiguous ? r.value === s.value + 1 : r.value > s.value) { stack.length = i + 1; s.value = r.value; return (last = i); }
      }
    }
    // a new level: the first reading that is a plausible first item; a kind already open restarts there
    const r = rs.find((x) => x.value === 1) ?? rs[0]!;
    const at = stack.findIndex((s) => s.kind === r.kind);
    const lvl = at >= 0 ? at : stack.length;
    stack.length = lvl;
    stack.push({ kind: r.kind, value: r.value });
    return (last = lvl);
  };
}

// ─── The document ────────────────────────────────────────────────────────────────────────────────────────────
export type Block =
  | { k: 'p'; level: number; text: string }
  | { k: 'note'; text: string }
  | { k: 'table'; head: string[][]; rows: string[][] };

export interface Section {
  num: string; ord: number; subpart: string; heading: string; blocks: Block[]; citation: string;
  /** Plain text of the whole section (for search). */
  text: string;
}
export interface Subpart { id: string; title: string; ord: number }
export interface Part97 { subparts: Subpart[]; sections: Section[] }

const cells = (tr: El) => tr.kids.filter((k): k is El => typeof k !== 'string' && (k.tag === 'TH' || k.tag === 'TD')).map((c) => squash(inline(c)));
function tableOf(t: El): Block {
  const head: string[][] = [];
  const rows: string[][] = [];
  const trs = (parent: El) => els(parent, 'TR');
  for (const th of els(t, 'THEAD')) for (const tr of trs(th)) head.push(cells(tr));
  for (const tb of els(t, 'TBODY')) for (const tr of trs(tb)) rows.push(cells(tr));
  for (const tr of trs(t)) rows.push(cells(tr)); // a table with no THEAD/TBODY
  return { k: 'table', head, rows };
}

function blocksOf(sec: El): { blocks: Block[]; citation: string } {
  const blocks: Block[] = [];
  let citation = '';
  const level = makeLeveler();
  const walk = (n: El) => {
    for (const k of n.kids) {
      if (typeof k === 'string') continue;
      switch (k.tag) {
        case 'HEAD': break;
        case 'P': { const text = squash(inline(k)); if (text) blocks.push({ k: 'p', level: level(plain(text)), text }); break; }
        case 'CITA': citation = squash(inline(k, false)); break;
        case 'NOTE': case 'EDNOTE': case 'XREF': case 'AUTH': case 'SOURCE': {
          const text = squash(k.kids.map((c) => (typeof c !== 'string' && c.tag === 'HED' ? `${squash(inline(c, false))} ` : inline(c))).join(' '));
          if (text) blocks.push({ k: 'note', text });
          break;
        }
        case 'TABLE': blocks.push(tableOf(k)); break;
        default: walk(k); // DIV wrappers around tables
      }
    }
  };
  walk(sec);
  return { blocks, citation };
}

const sectionText = (heading: string, blocks: Block[]) => plain([heading, ...blocks.map((b) => (b.k === 'table' ? [...b.head, ...b.rows].map((r) => r.join(' ')).join(' ') : b.text))].join(' '));

/** Parse the eCFR XML of Part 97. Throws when it is not that document. */
export function parsePart97(xml: string): Part97 {
  const root = parseXml(xml);
  const part = root.kids.find((k): k is El => typeof k !== 'string' && k.tag === 'DIV5');
  if (!part || part.attrs.N !== '97') throw new Error('not the eCFR XML of Part 97');
  const subparts: Subpart[] = [];
  const sections: Section[] = [];
  const add = (div: El, subpart: string) => {
    const num = div.attrs.N ?? '';
    const head = squash(inline(find(div, 'HEAD') ?? { tag: 'HEAD', attrs: {}, kids: [] }, false));
    const appendix = div.attrs.TYPE === 'APPENDIX';
    const heading = appendix ? head.replace(/^.*?—\s*/, '') : head.replace(/^§+\s*[\d.–-]+\s*/, '');
    const { blocks, citation } = blocksOf(div);
    sections.push({ num, ord: sections.length, subpart, heading, blocks, citation, text: sectionText(heading, blocks) });
  };
  for (const k of part.kids) {
    if (typeof k === 'string') continue;
    if (k.tag === 'DIV6' && k.attrs.TYPE === 'SUBPART') {
      const id = k.attrs.N ?? '';
      const head = squash(inline(find(k, 'HEAD') ?? { tag: 'HEAD', attrs: {}, kids: [] }, false));
      subparts.push({ id, title: head.replace(/^Subpart\s+\S+\s*—\s*/, ''), ord: subparts.length });
      for (const d of k.kids) if (typeof d !== 'string' && d.tag === 'DIV8' && d.attrs.TYPE === 'SECTION') add(d, id);
    } else if (k.tag === 'DIV9' && k.attrs.TYPE === 'APPENDIX') {
      if (!subparts.some((s) => s.id === 'Appendix')) subparts.push({ id: 'Appendix', title: 'Appendices', ord: subparts.length });
      add(k, 'Appendix');
    }
  }
  if (!sections.length) throw new Error('no sections found in the eCFR XML of Part 97');
  return { subparts, sections };
}

// ─── Storage ─────────────────────────────────────────────────────────────────────────────────────────────────
const SCHEMA = `
CREATE TABLE IF NOT EXISTS part97_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS part97_subparts (id TEXT PRIMARY KEY, ord INTEGER NOT NULL, title TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS part97_sections (
  num TEXT PRIMARY KEY, ord INTEGER NOT NULL, subpart TEXT NOT NULL, heading TEXT NOT NULL,
  blocks TEXT NOT NULL, citation TEXT NOT NULL, text TEXT NOT NULL
);`;

const meta = (log: Log, key: string): string | null => (log.db.prepare('SELECT value FROM part97_meta WHERE key = ?').get(key) as { value: string } | undefined)?.value ?? null;
const setMeta = (log: Log, key: string, value: string | null) => {
  if (value === null) log.db.prepare('DELETE FROM part97_meta WHERE key = ?').run(key);
  else log.db.prepare('INSERT INTO part97_meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value').run(key, value);
};

/** Replace the cached copy with a parsed document (all or nothing). `asOf` is eCFR's "current as of" date. */
export function storePart97(log: Log, doc: Part97, asOf: string, now: Date = clock()): number {
  const db = log.db;
  db.exec('BEGIN');
  try {
    db.exec('DELETE FROM part97_sections; DELETE FROM part97_subparts;');
    const sp = db.prepare('INSERT INTO part97_subparts (id, ord, title) VALUES (?, ?, ?)');
    for (const s of doc.subparts) sp.run(s.id, s.ord, s.title);
    const ins = db.prepare('INSERT INTO part97_sections (num, ord, subpart, heading, blocks, citation, text) VALUES (?, ?, ?, ?, ?, ?, ?)');
    for (const s of doc.sections) ins.run(s.num, s.ord, s.subpart, s.heading, JSON.stringify(s.blocks), s.citation, s.text);
    setMeta(log, 'as_of', asOf);
    setMeta(log, 'fetched_at', now.toISOString());
    setMeta(log, 'error', null);
    db.exec('COMMIT');
  } catch (e) { db.exec('ROLLBACK'); throw e; }
  return doc.sections.length;
}

export interface FetchLike { (url: string, init?: RequestInit): Promise<Response> }

/** Fetch, parse and store Part 97. On any failure the old copy stays and the error is recorded. */
export async function refreshPart97(log: Log, fetchImpl: FetchLike = fetch, now: Date = clock(), minSections = 40): Promise<{ ok: boolean; sections?: number; error?: string }> {
  setMeta(log, 'attempted_at', now.toISOString());
  try {
    const get = async (url: string) => {
      const res = await safeFetch(url, { headers: { 'User-Agent': UA, 'Accept-Encoding': 'gzip' }, signal: AbortSignal.timeout(90_000) }, fetchImpl as typeof fetch);
      if (!res.ok) throw new Error(`eCFR answered HTTP ${res.status}`);
      return res;
    };
    const titles = (await readJson(await get(TITLES), BIG)) as { titles?: { number: number; up_to_date_as_of?: string; latest_amended_on?: string }[] };
    const t47 = titles.titles?.find((t) => t.number === 47);
    const asOf = t47?.up_to_date_as_of || t47?.latest_amended_on;
    if (!asOf || !/^\d{4}-\d{2}-\d{2}$/.test(asOf)) throw new Error('eCFR gave no date for title 47');
    const doc = parsePart97(await readText(await get(fullUrl(asOf)), BIG));
    // the real part has about 60 sections: far fewer means a damaged answer, which must not replace a good copy
    if (doc.sections.length < minSections) throw new Error(`only ${doc.sections.length} sections found in the eCFR XML of Part 97`);
    const sections = storePart97(log, doc, asOf, now);
    return { ok: true, sections };
  } catch (e) {
    const error = (e as Error).message;
    setMeta(log, 'error', error);
    return { ok: false, error };
  }
}

// ─── What the API answers ────────────────────────────────────────────────────────────────────────────────────
// sections by eCFR's documented link form; an appendix opens the part (its own link form could not be checked: ecfr.gov refuses automated page fetches)
const ecfrUrl = (num: string) => (/^\d/.test(num) ? `https://www.ecfr.gov/current/title-47/section-${num}` : 'https://www.ecfr.gov/current/title-47/part-97');
const isReserved = (heading: string) => /^\[Reserved\]$/i.test(heading);

export function listPart97(log: Log) {
  const subs = log.db.prepare('SELECT id, title FROM part97_subparts ORDER BY ord').all() as { id: string; title: string }[];
  const secs = log.db.prepare('SELECT num, subpart, heading FROM part97_sections ORDER BY ord').all() as { num: string; subpart: string; heading: string }[];
  return {
    asOf: meta(log, 'as_of'), fetchedAt: meta(log, 'fetched_at'), error: meta(log, 'error'),
    source: 'eCFR, ecfr.gov (47 CFR Part 97)',
    subparts: subs.map((s) => ({ ...s, sections: secs.filter((x) => x.subpart === s.id).map((x) => ({ num: x.num, heading: x.heading, reserved: isReserved(x.heading) })) })),
  };
}

export function sectionPart97(log: Log, num: string) {
  const r = log.db.prepare(`SELECT s.num, s.heading, s.blocks, s.citation, s.subpart, p.title AS subpart_title
    FROM part97_sections s JOIN part97_subparts p ON p.id = s.subpart WHERE s.num = ?`).get(num) as
    { num: string; heading: string; blocks: string; citation: string; subpart: string; subpart_title: string } | undefined;
  if (!r) return null;
  return {
    num: r.num, heading: r.heading, subpart: { id: r.subpart, title: r.subpart_title }, reserved: isReserved(r.heading),
    blocks: JSON.parse(r.blocks) as Block[], citation: r.citation, note: PART97_NOTES[r.num] ?? '',
    ecfrUrl: ecfrUrl(r.num), asOf: meta(log, 'as_of'), fetchedAt: meta(log, 'fetched_at'),
  };
}

export function searchPart97(log: Log, q: string) {
  const terms = q.toLowerCase().split(/\s+/).filter(Boolean);
  if (!terms.length || q.trim().length < 2) return [];
  const rows = log.db.prepare('SELECT num, heading, text FROM part97_sections ORDER BY ord').all() as { num: string; heading: string; text: string }[];
  const hits: { num: string; heading: string; snippet: string; score: number }[] = [];
  for (const r of rows) {
    const low = r.text.toLowerCase();
    if (!terms.every((t) => low.includes(t) || r.num.includes(t))) continue;
    const head = r.heading.toLowerCase();
    const score = (r.num === q.trim() ? 100 : r.num.startsWith(q.trim()) ? 50 : 0) + terms.filter((t) => head.includes(t)).length * 10 + terms.reduce((n, t) => n + Math.min(5, low.split(t).length - 1), 0);
    const at = low.indexOf(terms[0]!);
    const from = Math.max(0, at - 60);
    const snippet = at < 0 ? '' : `${from > 0 ? '...' : ''}${r.text.slice(from, at + 100).trim()}${at + 100 < r.text.length ? '...' : ''}`;
    hits.push({ num: r.num, heading: r.heading, snippet, score });
  }
  return hits.sort((a, b) => b.score - a.score).map(({ score: _s, ...h }) => h);
}

export const part97: Feature = {
  name: 'part97',
  schema: SCHEMA,
  routes: [
    { method: 'GET', path: '/api/part97', handle: ({ log }) => listPart97(log) },
    {
      method: 'GET', path: /^\/api\/part97\/section\/(?<num>[^/]+)$/,
      handle: ({ log, params }) => {
        let num = params.num!;
        try { num = decodeURIComponent(num); } catch { /* keep as sent */ }
        return sectionPart97(log, num) ?? new Reply(404, { error: `no section ${num} in the cached Part 97` });
      },
    },
    { method: 'GET', path: '/api/part97/search', handle: ({ log, url }) => ({ q: url.searchParams.get('q') ?? '', results: searchPart97(log, url.searchParams.get('q') ?? '') }) },
  ],
  start: (_cfg, log) => {
    // Fetch at start when the cache is empty or a week old, then weekly; retry in 6 h after a failure.
    let timer: NodeJS.Timeout;
    const age = () => { const f = meta(log, 'fetched_at'); return f ? clock().getTime() - Date.parse(f) : Infinity; };
    const tick = async () => {
      const r = await refreshPart97(log);
      timer = setTimeout(tick, r.ok ? REFRESH_MS : RETRY_MS);
      timer.unref?.();
    };
    timer = setTimeout(tick, Math.max(0, Math.min(REFRESH_MS - age(), REFRESH_MS)));
    timer.unref?.();
    return () => clearTimeout(timer);
  },
};
