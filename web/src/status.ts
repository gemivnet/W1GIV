// The words on the status card (components/StatusCard.tsx). No React: tests import it.
import type { Status } from './api';
import type { QrzState } from './api/qrz';
import type { ClublogState } from './api/clublog';
import type { HamqthState } from './api/hamqth';
import type { WrlState } from './api/wrl';

export interface Feed { id: string; label: string; enabled: boolean; okAt: string | null; error: string | null; stale: boolean }
export interface Words { tone: 'ok' | 'warn' | 'bad' | 'off'; text: string }
/** What POST /api/sync answers (src/sync.ts SyncSummary). */
export interface SyncResult {
  ok: boolean;
  pull?: { newToLog: number; newQsls: number }; confirm?: { newToLog: number; newQsls: number };
  uploads?: { count: number; ok: boolean; sent: boolean; meaning: string }[];
}

/** "just now", "5 min ago", "3 h ago", "2 days ago". */
function since(iso: string, now: number): string {
  const s = Math.max(0, (now - Date.parse(iso)) / 1000);
  return s < 90 ? 'just now' : s < 3600 ? `${Math.round(s / 60)} min ago` : s < 129_600 ? `${Math.round(s / 3600)} h ago` : `${Math.round(s / 86_400)} days ago`;
}
const qsos = (x: number) => `${x.toLocaleString('en-US')} new QSO${x === 1 ? '' : 's'}`;
/** QRZ and Club Log also send a QSO again after an edit or a new confirmation, so theirs are not all new. */
const toSend = (x: number) => `${x.toLocaleString('en-US')} QSO${x === 1 ? '' : 's'} to send`;

/** How the server words contacts that were sent and not answered (`WAITING_WORDS` in src/sync.ts). */
const WAITING = 'waiting for LoTW to show them';

export function lotwWords(st: Pick<Status, 'stations' | 'lastSync' | 'retry'>, feeds: Feed[], now = Date.now()): Words {
  const waiting = st.stations.reduce((a, s) => a + s.to_upload, 0), w = waiting ? `, ${qsos(waiting)} waiting` : '';
  const s = st.lastSync;
  if (!s) return { tone: waiting ? 'warn' : 'off', text: `LoTW: not synced yet${w}` };
  if (!s.ok) {
    // contacts that have had their tries go at the nightly sync: until then a sync only looks
    const ups = s.result?.uploads ?? [], look = ups.length > 0 && ups.every((u) => u.meaning.includes('sent again by the nightly sync'));
    const again = st.retry && Date.parse(st.retry.at) > now ? `, ${look ? 'looking' : 'trying'} again at ${st.retry.at.slice(11, 16)} UTC` : '';
    return { tone: 'bad', text: `LoTW: failed ${since(s.finished, now)}${w}${again}` };
  }
  const held = (s.result?.uploads ?? []).filter((u) => u.meaning.startsWith(WAITING)).reduce((a, u) => a + u.count, 0);
  if (held && waiting) return { tone: 'ok', text: `LoTW: ${held.toLocaleString('en-US')} QSO${held === 1 ? '' : 's'} waiting for LoTW to show them${waiting > held ? `, ${qsos(waiting - held)} waiting` : ''}, synced ${since(s.finished, now)}` };
  if (feeds.some((f) => f.id === 'lotw' && f.stale)) return { tone: 'warn', text: `LoTW: last synced ${since(s.finished, now)}${w}` };
  // a QSO logged today waits for tonight's upload: normal, so no warning
  return { tone: 'ok', text: waiting ? `LoTW: ${qsos(waiting)} waiting, synced ${since(s.finished, now)}` : `LoTW: all sent, synced ${since(s.finished, now)}` };
}

export function qrzWords(z: QrzState, now = Date.now()): Words & { linked: boolean } {
  const books = z.stations.filter((s) => s.linked);
  if (!books.length) return { tone: 'off', text: 'QRZ: no logbook linked', linked: false };
  const waiting = books.reduce((a, b) => a + b.counts.new, 0), refused = books.reduce((a, b) => a + b.counts.error, 0);
  const last = z.lastRun ? `synced ${since(z.lastRun.finished, now)}` : 'not synced yet';
  if (z.running) return { tone: 'ok', text: 'QRZ: syncing now', linked: true };
  const failed = books.find((b) => b.lastError);
  if (failed) return { tone: 'bad', text: `QRZ: ${failed.lastError}`, linked: true };
  const parts = [waiting ? toSend(waiting) : '', refused ? `${refused} refused` : ''].filter(Boolean);
  return { tone: refused ? 'warn' : 'ok', text: `QRZ: ${parts.length ? parts.join(', ') : z.lastRun ? 'all sent' : ''}${parts.length || z.lastRun ? ', ' : ''}${last}`, linked: true };
}

export function clublogWords(c: ClublogState, now = Date.now()): Words & { linked: boolean } {
  if (!c.linked) return { tone: 'off', text: 'Club Log: not linked', linked: false };
  if (c.running) return { tone: 'ok', text: 'Club Log: syncing now', linked: true };
  if (c.tokenRefused) return { tone: 'bad', text: 'Club Log: the token was refused', linked: true };
  if (c.holdUntil) return { tone: 'warn', text: `Club Log: asked to wait until ${c.holdUntil.slice(11, 16)} UTC`, linked: true };
  const last = c.lastRun ? `synced ${since(c.lastRun.finished, now)}` : 'not synced yet';
  if (c.lastRun && !c.lastRun.ok && c.lastRun.error) return { tone: 'bad', text: `Club Log: ${c.lastRun.error}`, linked: true };
  const parts = [c.counts.waiting ? toSend(c.counts.waiting) : '', c.counts.error ? `${c.counts.error} not on Club Log` : ''].filter(Boolean);
  return { tone: c.counts.error ? 'warn' : 'ok', text: `Club Log: ${parts.length ? parts.join(', ') : c.lastRun ? 'all sent' : ''}${parts.length || c.lastRun ? ', ' : ''}${last}`, linked: true };
}

/** A QSO logged today waits for the nightly run: normal, so no warning. */
export function hamqthWords(c: HamqthState, now = Date.now()): Words & { linked: boolean } {
  if (!c.linked) return { tone: 'off', text: 'HamQTH: not linked', linked: false };
  if (c.running) return { tone: 'ok', text: 'HamQTH: syncing now', linked: true };
  if (c.loginRefused) return { tone: 'bad', text: 'HamQTH: the login was refused', linked: true };
  if (c.holdUntil) return { tone: 'warn', text: `HamQTH: asked to wait until ${c.holdUntil.slice(11, 16)} UTC`, linked: true };
  if (c.lastRun && !c.lastRun.ok && c.lastRun.error) return { tone: 'bad', text: `HamQTH: ${c.lastRun.error}`, linked: true };
  const parts = [c.counts.waiting ? toSend(c.counts.waiting) : c.lastRun ? 'all sent' : '', c.counts.error ? `${c.counts.error} not on HamQTH` : '', c.lastRun ? `synced ${since(c.lastRun.finished, now)}` : 'not synced yet'].filter(Boolean);
  return { tone: c.counts.error ? 'warn' : 'ok', text: `HamQTH: ${parts.join(', ')}`, linked: true };
}

export function wrlWords(c: WrlState, now = Date.now()): Words & { linked: boolean } {
  if (!c.linked) return { tone: 'off', text: 'World Radio League: not linked', linked: false };
  if (c.running) return { tone: 'ok', text: 'World Radio League: syncing now', linked: true };
  if (c.keyRefused) return { tone: 'bad', text: 'World Radio League: the API key was refused', linked: true };
  if (c.holdUntil) return { tone: 'warn', text: `World Radio League: asked to wait until ${c.holdUntil.slice(11, 16)} UTC`, linked: true };
  if (c.lastRun && !c.lastRun.ok && c.lastRun.error) return { tone: 'bad', text: `World Radio League: ${c.lastRun.error}`, linked: true };
  const parts = [c.counts.waiting ? toSend(c.counts.waiting) : c.lastRun ? 'all sent' : '', c.counts.error ? `${c.counts.error} not there` : '', c.lastRun ? `synced ${since(c.lastRun.finished, now)}` : 'not synced yet'].filter(Boolean);
  return { tone: c.counts.error ? 'warn' : 'ok', text: `World Radio League: ${parts.join(', ')}`, linked: true };
}

/** One line per feed that stopped; LoTW, QRZ, Club Log, HamQTH and World Radio League have their own lines. */
export function staleWords(feeds: Feed[], now = Date.now()): string[] {
  return feeds.filter((f) => f.enabled && f.stale && !['lotw', 'qrz', 'clublog', 'hamqth', 'wrl'].includes(f.id)).map((f) => {
    if (f.id === 'wsjtx') return `WSJT-X link: ${f.error ?? 'not listening'}`;
    if (f.id === 'licenses') return 'FCC license data is missing';
    return f.okAt ? `${f.label}: last data ${since(f.okAt, now)}` : `${f.label}: no data yet`;
  });
}

/** What an upload did, in a sentence or two. */
export function syncLine(r: SyncResult): string {
  const ups = r.uploads ?? [];
  const sent = ups.filter((u) => u.sent && u.ok).reduce((a, u) => a + u.count, 0);
  const stuck = ups.filter((u) => !u.sent || !u.ok);
  const qsl = (r.pull?.newQsls ?? 0) + (r.confirm?.newQsls ?? 0), added = (r.pull?.newToLog ?? 0) + (r.confirm?.newToLog ?? 0);
  const out = [sent ? `${sent} QSO${sent === 1 ? '' : 's'} uploaded to LoTW.` : stuck.length ? '' : 'Nothing new to upload to LoTW.'];
  for (const u of stuck) out.push(`${u.count} QSO${u.count === 1 ? '' : 's'}${u.meaning.startsWith(WAITING) ? '' : ' not sent:'} ${u.meaning}.`);
  out.push(qsl ? `${qsl} new confirmation${qsl === 1 ? '' : 's'}.` : 'No new confirmations.');
  if (added) out.push(`${added} QSO${added === 1 ? '' : 's'} from LoTW added to your log.`);
  if (!r.ok && !stuck.length) out.push('Some earlier uploads never reached LoTW: they are queued again.');
  return out.filter(Boolean).join(' ');
}
