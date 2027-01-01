// How the session is going, how the last calls ended, and the needed stations that got away today. And, in Advanced,
// a search through the saved decodes.
import { useState } from 'react';
import { digitalApi, type DecodeRow, type DigitalAdvice } from '../../api/digital';
import { usePoll } from '../../api/spots';
import { TAIL_COLOR, tryText } from './logic';
import { CallLink } from '../CallLink';

const hm = (iso: string) => iso.slice(11, 16);
const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

export function SessionCard({ advice, onLog }: { advice: DigitalAdvice; onLog: (call: string) => void }) {
  const s = advice.session, tries = advice.tries.slice(0, 6), o = advice.odds;
  const review = usePoll(() => digitalApi.review(1), [], 30_000);
  const missed = review.data?.items ?? [];
  if (!s && !tries.length && !missed.length) return null;
  return (
    <section className="ss-panel" aria-label="Session" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div style={{ display: 'flex', alignItems: 'baseline', gap: 8 }}><h2>This session</h2><div style={{ flex: 1 }} />{s && <span className="ss-muted" style={{ fontSize: 12 }}>since {hm(s.since)} UTC</span>}</div>
      {s ? (
        <div style={{ fontSize: 13 }}>
          <b>{plural(s.qsos, 'QSO')}</b>{s.perHour > 0 ? `, ${Math.round(s.perHour)} an hour` : ''}{s.newOnes ? <>, <b style={{ color: 'var(--info-ink)' }}>{s.newOnes} new</b></> : ''}. {s.called > 0 && <span className="ss-muted">Called {plural(s.called, 'station')}, {s.unanswered ? `${s.unanswered} did not answer` : 'everyone answered'}.</span>}
        </div>
      ) : <div className="ss-muted" style={{ fontSize: 13 }}>Nothing yet.</div>}
      {o && o.tries > 0 && <div className="ss-muted" style={{ fontSize: 12 }} title={o.calibration ?? undefined}>{o.percentReady ? `${Math.round((o.answered / o.tries) * 100)}% of your calls get an answer (${o.answered} of ${o.tries}).${o.calibration ? ` ${o.calibration}` : ''}` : `${o.answered} of ${plural(o.tries, 'call')} answered so far.`}{o.record ? ` ${o.record}` : ''}</div>}
      {o?.tails && o.tails.n > 0 && <div className="ss-muted" style={{ fontSize: 12 }} title="Calls to a station as its contact with someone else ended, counted apart from the calls above">Tail-ends: {o.tails.worked} of {plural(o.tails.n, 'call')} worked.</div>}
      {tries.length > 0 && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 5, fontSize: 12 }}>
          <span className="ss-label">Last calls</span>
          {tries.map((t) => (
            <div key={t.id} style={{ display: 'grid', gridTemplateColumns: '38px minmax(0,1fr)', gap: 8 }} title={t.confidence === 'maybe' ? 'A guess' : undefined}>
              <span className="m ss-muted">{hm(t.at)}</span>
              <span style={{ color: t.outcome === 'worked' ? 'var(--good-ink)' : 'var(--ink-2)' }}>{t.tail && <span className="ss-tag" style={{ background: TAIL_COLOR, color: 'var(--tail-ink)', marginRight: 6, fontSize: 11 }} title="Called as their contact with someone else ended">Tail</span>}{tryText(t)}{/not in the log/.test(t.text) && Date.now() - Date.parse(t.at) < 1_500_000 && <> <button className="ss-btn ss-btn-sm" style={{ padding: '0 8px' }} onClick={() => onLog(t.call)}>Log it</button></>}</span>
            </div>
          ))}
        </div>
      )}
      {missed.length > 0 && (
        <details style={{ fontSize: 12 }}>
          <summary style={{ cursor: 'pointer', fontSize: 13 }}>Missed in the last 24 h ({missed.length})</summary>
          <div style={{ display: 'flex', flexDirection: 'column', gap: 8, marginTop: 8 }}>
            {missed.slice(0, 12).map((m) => (
              <div key={`${m.call}${m.band}`}>
                <div><CallLink call={m.call} /> <span className="ss-muted">{m.entity} · {m.band.toLowerCase()} · {m.why}</span></div>
                <div className="ss-muted">{[`heard ${plural(m.times, 'time')}, last ${hm(m.last)} UTC`, m.hears, m.usually].filter(Boolean).join('. ')}.</div>
              </div>
            ))}
            {missed.length > 12 && <div className="ss-muted">and {missed.length - 12} more</div>}
          </div>
        </details>
      )}
    </section>
  );
}

export function HistoryCard() {
  const [q, setQ] = useState('');
  const [res, setRes] = useState<{ q: string; rows: DecodeRow[]; to: string | null } | null>(null);
  const [err, setErr] = useState('');
  const [busy, setBusy] = useState(false);
  const find = () => { setBusy(true); setErr(''); digitalApi.history(q.trim(), 100).then((r) => setRes({ q: q.trim(), rows: r.rows, to: r.complete === false ? r.searchedTo ?? null : null }), (e: Error) => { setRes(null); setErr(e.message); }).finally(() => setBusy(false)); };
  return (
    <section className="ss-panel" aria-label="Decode history" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div style={{ display: 'flex', alignItems: 'baseline', gap: 8 }}><h2>Decode history</h2><span className="ss-muted" style={{ fontSize: 12 }}>Every decode kept</span></div>
      <form style={{ display: 'flex', gap: 6 }} onSubmit={(e) => { e.preventDefault(); if (q.trim()) find(); }}>
        <input className="ss-input m" aria-label="Search saved decodes" placeholder="Call or text" value={q} onChange={(e) => setQ(e.target.value.toUpperCase())} style={{ flex: 1, minWidth: 0 }} />
        <button className="ss-btn" type="submit" disabled={busy || !q.trim()}>{busy ? 'Searching' : 'Search'}</button>
      </form>
      {err && <div style={{ fontSize: 12, color: 'var(--warn-ink)' }}>Could not search: {err}</div>}
      {res?.to && <div className="ss-muted" style={{ fontSize: 12 }}>Searched back to {res.to.slice(0, 16).replace("T", " ")} UTC; there are older decodes.</div>}
      {res && (res.rows.length === 0 ? <div className="ss-muted" style={{ fontSize: 12 }}>No saved decode has "{res.q}" in it.</div> : (
        <div className="m" style={{ fontSize: 11.5, maxHeight: 260, overflowY: 'auto', display: 'flex', flexDirection: 'column', gap: 3 }}>
          {res.rows.map((r, i) => <div key={i} style={{ display: 'flex', gap: 8 }}><span className="ss-muted" style={{ whiteSpace: 'nowrap' }}>{r.at.slice(5, 16).replace('T', ' ')}</span><span className="dg-ell" style={{ flex: 1 }} title={r.message}>{r.message}</span><span className="ss-muted" style={{ whiteSpace: 'nowrap' }}>{r.band.toLowerCase()} {r.snr > 0 ? `+${r.snr}` : r.snr}</span></div>)}
        </div>
      ))}
    </section>
  );
}
