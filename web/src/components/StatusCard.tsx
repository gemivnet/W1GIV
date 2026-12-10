// The card at the foot of the menu: is everything working, in plain words. The server, LoTW and QRZ (how many QSOs
// still wait, when it last ran), QSOs held back, feeds that stopped, and the two buttons that push the log out now.
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { api, netFetch, useLoad, type Status } from '../api';
import { qrzApi, runLine, type QrzRun } from '../api/qrz';
import { useNotifyPermission } from '../api/reminders';
import { useApp } from '../app';
import { ago, n } from '../format';
import { Link } from '../router';
import { qrzWords, lotwWords, staleWords, syncLine, type Feed, type SyncResult } from '../status';
import { useNotes } from './ui';

type Tone = 'ok' | 'warn' | 'bad' | 'off';
const DOT: Record<Tone, string> = { ok: 'var(--green)', warn: '#E8A400', bad: '#C8102E', off: '#8E8E93' };
/** Color is never the only sign: the words say it, and a problem is bold. */
function Line({ tone, children }: { tone: Tone; children: ReactNode }) {
  return (
    <div style={{ display: 'flex', gap: 7, alignItems: 'baseline' }}>
      <span aria-hidden="true" style={{ width: 7, height: 7, borderRadius: '50%', flex: 'none', background: DOT[tone] }} />
      <span style={{ minWidth: 0, overflowWrap: 'anywhere', color: tone === 'ok' || tone === 'off' ? 'var(--muted)' : 'var(--ink)', fontWeight: tone === 'bad' ? 600 : 400 }}>{children}</span>
    </div>
  );
}

/** Once a minute, while the page can be seen. */
function useEvery(fn: () => void, ms: number) {
  const f = useRef(fn);
  f.current = fn;
  useEffect(() => { const t = setInterval(() => { if (!document.hidden) f.current(); }, ms); return () => clearInterval(t); }, [ms]);
}

export function StatusCard({ status, onNavigate }: { status?: Status; onNavigate: () => void }) {
  const { down, refresh } = useApp();
  const say = useNotes();
  const health = useLoad(async () => { const r = await netFetch('/api/health'); if (!r.ok) throw new Error(`HTTP ${r.status}`); return (await r.json()) as { feeds: Feed[] }; });
  const qrz = useLoad(() => qrzApi.state());
  const held = useLoad(() => api.heldCount());
  const [busy, setBusy] = useState<'' | 'lotw' | 'qrz'>('');
  const reload = () => { health.reload(); qrz.reload(); held.reload(); };
  useEvery(reload, 60_000);

  // a QRZ run too long for one answer: look again every 3 s, then say how it went
  const waiting = useRef<string | null>(null); // the finish time of the run before ours
  const running = !!qrz.data?.running;
  useEffect(() => {
    if (running) { const t = setTimeout(qrz.reload, 3000); return () => clearTimeout(t); }
    const last = qrz.data?.lastRun;
    if (waiting.current !== null && qrz.data && last && last.finished !== waiting.current) { waiting.current = null; say(runLine(last), { tone: last.ok ? 'ok' : 'warn' }); }
    return undefined;
  }, [running, qrz.data, qrz.reload, say]);

  async function upload() {
    setBusy('lotw');
    say('Uploading to LoTW. It takes about a minute.');
    try {
      const r = await api.sync(true) as SyncResult;
      say(syncLine(r), { tone: r.ok ? 'ok' : 'warn' });
    } catch (e) { say(`LoTW upload did not work: ${(e as Error).message}`, { tone: 'bad' }); } finally { setBusy(''); refresh(); reload(); }
  }
  async function syncQrz() {
    setBusy('qrz');
    try {
      const before = qrz.data?.lastRun?.finished ?? '';
      const r = await qrzApi.sync();
      if (r.status === 202) { waiting.current = before; say('QRZ sync running. A long queue takes a few minutes.'); } else { const run = r.body as QrzRun; say(runLine(run), { tone: run.ok ? 'ok' : 'warn' }); }
    } catch (e) { say(`QRZ sync did not work: ${(e as Error).message}`, { tone: 'bad' }); } finally { setBusy(''); refresh(); reload(); }
  }

  const feeds = health.data?.feeds ?? [];
  const lotw = status ? lotwWords(status, feeds) : null;
  const q = qrz.data ? qrzWords(qrz.data) : null;
  const stale = staleWords(feeds);
  const certs = status && Array.isArray(status.certificates) ? status.certificates : [];
  const badCert = status && !certs.some((c) => c.status === 'active') ? (certs[0] ? `LoTW certificate for ${certs[0].call} is ${certs[0].status.replace(/-/g, ' ')}` : 'No LoTW certificate') : '';
  return (
    <section aria-label="Status" style={{ background: '#fff', border: '1px solid var(--line)', borderRadius: 10, padding: '10px 12px', display: 'flex', flexDirection: 'column', gap: 6, fontSize: 12 }}>
      <Line tone={down ? 'bad' : status ? 'ok' : 'off'}>{down ? 'Server not answering' : status ? 'Server online' : 'Connecting'}</Line>
      {lotw && <Line tone={lotw.tone}>{lotw.text}</Line>}
      {badCert && <Line tone="warn">{badCert}</Line>}
      {q ? <Line tone={q.tone}>{q.text}</Line> : qrz.error ? <Line tone="off">QRZ: no answer</Line> : null}
      {!!held.data && <Line tone="warn"><Link to="/digital" onClick={onNavigate}>{n(held.data)} QSO{held.data === 1 ? '' : 's'} held: not logged yet</Link></Line>}
      {stale.map((t) => <Line key={t} tone="warn">{t}</Line>)}
      {health.error && !down && <Line tone="off">Feeds: not known right now</Line>}
      {(health.stale || qrz.stale) && !down && <Line tone="off">Not refreshed just now</Line>}
      <Notify />
      <div style={{ display: 'flex', gap: 6, paddingTop: 2 }}>
        <button type="button" className="btn" style={{ flex: 1, justifyContent: 'center', padding: '0 6px', fontSize: 12 }} disabled={!!busy || down || !status} onClick={() => void upload()} title={status?.lastSync ? `LoTW last synced ${ago(status.lastSync.finished)}` : undefined}>{busy === 'lotw' ? 'Uploading…' : 'Upload now'}</button>
        {q && q.linked && <button type="button" className="btn" style={{ flex: 1, justifyContent: 'center', padding: '0 6px', fontSize: 12 }} disabled={!!busy || down || running} onClick={() => void syncQrz()}>{busy === 'qrz' || running ? 'Syncing…' : 'Sync QRZ'}</button>}
      </div>
    </section>
  );
}

/** Reminder notifications for this browser: shown when they need something. */
function Notify() {
  const [st, ask] = useNotifyPermission();
  if (st === 'unsupported' || st === 'granted') return null;
  if (st === 'denied') return <Line tone="off">Reminders are blocked in the browser settings</Line>;
  return <Line tone="off">Reminders are off. <button type="button" className="linkbtn" onClick={ask}>Turn on notifications</button></Line>;
}
