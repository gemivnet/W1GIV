// The status card on the Logbook page: is everything working, in plain words. The server, LoTW, QRZ, Club Log, HamQTH and World Radio League (how many
// QSOs still wait, when it last ran), feeds that stopped, and the reminder switch. Held QSOs have the page's own notice.
import { useEffect, useRef, type ReactNode } from 'react';
import { netFetch, useLoad } from '../api';
import { qrzApi } from '../api/qrz';
import { clublogApi } from '../api/clublog';
import { hamqthApi } from '../api/hamqth';
import { wrlApi } from '../api/wrl';
import { useNotifyPermission } from '../api/reminders';
import { useApp } from '../app';
import { clublogWords, hamqthWords, qrzWords, lotwWords, staleWords, wrlWords, type Feed } from '../status';

type Tone = 'ok' | 'warn' | 'bad' | 'off';
const DOT: Record<Tone, string> = { ok: 'var(--good-ink)', warn: 'var(--warn-ink)', bad: 'var(--bad-ink)', off: 'var(--line-strong)' };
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

/**
 * On the Logbook page, under its header: the lines only. The page's own buttons push the log out (Upload now, Sync QRZ,
 * Sync Club Log, Sync HamQTH, Sync WRL); `stamp` changes when one of them did, so the lines are read again at once.
 */
export function StatusCard({ stamp = 0 }: { stamp?: number }) {
  const { status, down } = useApp();
  const health = useLoad(async () => { const r = await netFetch('/api/health'); if (!r.ok) throw new Error(`HTTP ${r.status}`); return (await r.json()) as { feeds: Feed[] }; }, [stamp]);
  const qrz = useLoad(() => qrzApi.state(), [stamp]);
  const cl = useLoad(() => clublogApi.state(), [stamp]);
  const hq = useLoad(() => hamqthApi.state(), [stamp]);
  const wl = useLoad(() => wrlApi.state(), [stamp]);
  useEvery(() => { health.reload(); qrz.reload(); cl.reload(); hq.reload(); wl.reload(); }, 60_000);
  // while a run goes on, every 3 s, so "syncing now" turns into how it ended
  const running = !!qrz.data?.running, clRunning = !!cl.data?.running, hqRunning = !!hq.data?.running, wlRunning = !!wl.data?.running;
  useEffect(() => { if (running) { const t = setTimeout(qrz.reload, 3000); return () => clearTimeout(t); } return undefined; }, [running, qrz.data, qrz.reload]);
  useEffect(() => { if (clRunning) { const t = setTimeout(cl.reload, 3000); return () => clearTimeout(t); } return undefined; }, [clRunning, cl.data, cl.reload]);
  useEffect(() => { if (hqRunning) { const t = setTimeout(hq.reload, 3000); return () => clearTimeout(t); } return undefined; }, [hqRunning, hq.data, hq.reload]);
  useEffect(() => { if (wlRunning) { const t = setTimeout(wl.reload, 3000); return () => clearTimeout(t); } return undefined; }, [wlRunning, wl.data, wl.reload]);

  const feeds = health.data?.feeds ?? [];
  const lotw = status ? lotwWords(status, feeds) : null;
  const q = qrz.data ? qrzWords(qrz.data) : null;
  const c = cl.data ? clublogWords(cl.data) : null;
  const h = hq.data ? hamqthWords(hq.data) : null;
  const w = wl.data ? wrlWords(wl.data) : null;
  const stale = staleWords(feeds);
  const certs = status && Array.isArray(status.certificates) ? status.certificates : [];
  const badCert = status && !certs.some((c) => c.status === 'active') ? (certs[0] ? `LoTW certificate for ${certs[0].call} is ${certs[0].status.replace(/-/g, ' ')}` : 'No LoTW certificate') : '';
  return (
    <section aria-label="Status" className="ss-panel" style={{ padding: '10px 14px', display: 'flex', flexWrap: 'wrap', gap: '4px 22px', fontSize: 12 }}>
      <Line tone={down ? 'bad' : status ? 'ok' : 'off'}>{down ? 'Server not answering' : status ? 'Server online' : 'Connecting'}</Line>
      {lotw && <Line tone={lotw.tone}>{lotw.text}</Line>}
      {badCert && <Line tone="warn">{badCert}</Line>}
      {q ? <Line tone={q.tone}>{q.text}</Line> : qrz.error ? <Line tone="off">QRZ: no answer</Line> : null}
      {c && c.linked ? <Line tone={c.tone}>{c.text}</Line> : null}
      {h && h.linked ? <Line tone={h.tone}>{h.text}</Line> : null}
      {w && w.linked ? <Line tone={w.tone}>{w.text}</Line> : null}
      {stale.map((t) => <Line key={t} tone="warn">{t}</Line>)}
      {health.error && !down && <Line tone="off">Feeds: not known right now</Line>}
      {(health.stale || qrz.stale || cl.stale || hq.stale || wl.stale) && !down && <Line tone="off">Not refreshed just now</Line>}
      <Notify />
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
