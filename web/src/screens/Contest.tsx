// Contest: the calendar is live (/api/contests, WA7BNM feed). Contest logging below is mock UI until it has a backend.
import { useEffect, useState, type FormEvent } from 'react';
import { api, useLoad, type Contest as ContestItem } from '../api';
import { liveStation, useApp } from '../app';
import { Icon } from '../components/Icon';
import { Failed, Loading, Mock, Seg } from '../components/ui';
import { n } from '../format';
import { BANDMAP, EARLIER, KEYS, NEEDED, RATE, MOCK_CONTEST, MOCK_LOG, MOCK_STATS, type ContestQso } from '../mock/contest';

const localFmt = new Intl.DateTimeFormat(undefined, { weekday: 'short', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
const localTime = new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' });
const z = (d: Date) => `${String(d.getUTCHours()).padStart(2, '0')}${String(d.getUTCMinutes()).padStart(2, '0')}Z`;
const sameDay = (a: Date, b: Date) => a.toDateString() === b.toDateString();

function span(c: ContestItem): { local: string; utc: string } {
  if (!c.start) return { local: '', utc: c.when };
  const s = new Date(c.start), e = c.end ? new Date(c.end) : undefined;
  const local = e ? `${localFmt.format(s)} – ${sameDay(s, e) ? localTime.format(e) : localFmt.format(e)}` : localFmt.format(s);
  const utc = `${z(s)}${e ? `–${z(e)}` : ''}, ${s.toLocaleDateString('en-US', { month: 'short', day: 'numeric', timeZone: 'UTC' })}${e && e.toISOString().slice(0, 10) !== s.toISOString().slice(0, 10) ? ` to ${e.toLocaleDateString('en-US', { month: 'short', day: 'numeric', timeZone: 'UTC' })}` : ''}`;
  return { local, utc };
}
function left(end: string | undefined, now: number) {
  if (!end) return '';
  const m = Math.max(0, Math.round((Date.parse(end) - now) / 60000));
  return m >= 60 ? `${Math.floor(m / 60)} h ${m % 60} m left` : `${m} m left`;
}
function until(start: string, now: number) {
  const m = Math.max(0, Math.round((Date.parse(start) - now) / 60000));
  if (m < 60) return `in ${m} m`;
  if (m < 48 * 60) return `in ${Math.round(m / 60)} h`;
  return `in ${Math.round(m / 1440)} days`;
}

function ContestRow({ c, now, live }: { c: ContestItem; now: number; live?: boolean }) {
  const t = span(c);
  return (
    <li style={{ display: 'flex', alignItems: 'flex-start', gap: 10, padding: '9px 0', borderTop: '1px solid var(--line2)' }}>
      <div style={{ flex: 1, minWidth: 0 }}>
        <a href={c.link} target="_blank" rel="noopener noreferrer" style={{ fontSize: 13, fontWeight: 600, textDecoration: 'none', display: 'inline-flex', alignItems: 'center', gap: 5 }}>
          {c.title}<Icon name="external" size={12} width={2} />
        </a>
        <div style={{ fontSize: 12, color: 'var(--muted)', marginTop: 2 }}>
          {t.local && <span>{t.local}</span>}{t.local && <span aria-hidden="true"> · </span>}<span className="m">{t.utc}</span>
        </div>
      </div>
      {live ? <span className="chip ok">{left(c.end, now) || 'On now'}</span> : c.start ? <span className="chip">{until(c.start, now)}</span> : null}
    </li>
  );
}

function Calendar() {
  const cal = useLoad(() => api.contests());
  const [now, setNow] = useState(Date.now());
  useEffect(() => { const t = setInterval(() => setNow(Date.now()), 60_000); return () => clearInterval(t); }, []);
  const [major, setMajor] = useState(true);
  const all = (cal.data ?? []).filter((c) => !major || c.major);
  const hidden = (cal.data?.length ?? 0) - all.length;
  const onNow = all.filter((c) => c.start && c.end && Date.parse(c.start) <= now && now < Date.parse(c.end));
  const next = all.filter((c) => !c.start || Date.parse(c.start) > now)
    .sort((a, b) => (a.start ? Date.parse(a.start) : Infinity) - (b.start ? Date.parse(b.start) : Infinity));

  return (
    <section className="card" aria-label="Contest calendar" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 8 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
        <h2>Contest calendar</h2>
        <Seg label="Contests" value={major ? 'Major' : 'All'} options={['Major', 'All'] as const} onChange={(v) => setMajor(v === 'Major')} />
        {major && hidden > 0 && <span style={{ fontSize: 12, color: 'var(--muted)' }}>{hidden} weekly tests and small sprints hidden</span>}
        <div style={{ flex: 1 }} />
        <span style={{ fontSize: 12, color: 'var(--muted)' }}>Next 8 days from the <a href="https://www.contestcalendar.com/" target="_blank" rel="noopener noreferrer">WA7BNM Contest Calendar</a></span>
      </div>
      {cal.error ? <Failed error={`contest calendar unavailable (${cal.error})`} retry={cal.reload} /> : !cal.data ? <Loading what="Loading the contest calendar" /> : (
        <div style={{ display: 'flex', gap: 24, flexWrap: 'wrap', alignItems: 'flex-start' }}>
          <div style={{ flex: '1 1 300px', minWidth: 0 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginBottom: 2 }}><span className="lbl">ON NOW</span><span className="chip ok" style={{ height: 18, fontSize: 11 }}>{onNow.length}</span></div>
            {onNow.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)', padding: '9px 0', borderTop: '1px solid var(--line2)' }}>Nothing running right now.</div> : (
              <ul style={{ listStyle: 'none', margin: 0, padding: 0 }}>{onNow.map((c) => <ContestRow key={c.link + c.title} c={c} now={now} live />)}</ul>
            )}
          </div>
          <div style={{ flex: '2 1 420px', minWidth: 0 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginBottom: 2 }}><span className="lbl">COMING UP</span><span className="chip" style={{ height: 18, fontSize: 11 }}>{next.length}</span></div>
            {next.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)', padding: '9px 0', borderTop: '1px solid var(--line2)' }}>No contests listed for the next few days.</div> : (
              <ul style={{ listStyle: 'none', margin: 0, padding: 0, maxHeight: 340, overflowY: 'auto' }}>{next.map((c) => <ContestRow key={c.link + c.title} c={c} now={now} />)}</ul>
            )}
          </div>
        </div>
      )}
    </section>
  );
}

export default function Contest() {
  const { stations } = useApp();
  const sent = `599 ${liveStation(stations)?.state ?? ''}`.trim();
  const [log, setLog] = useState<ContestQso[]>(MOCK_LOG);
  const [call, setCall] = useState('K5ZD');
  const [rst, setRst] = useState('599');
  const [exch, setExch] = useState('MA');
  const [msg, setMsg] = useState('');
  const C = call.trim().toUpperCase();
  const dupeIn = log.find((q) => q.call === C);
  const dupe = C ? (dupeIn ? `${dupeIn.f} ${dupeIn.mode} at ${dupeIn.t} UTC` : EARLIER[C]) : undefined;
  const stats = { ...MOCK_STATS, qsos: MOCK_STATS.qsos + log.length - MOCK_LOG.length, score: MOCK_STATS.score + (log.length - MOCK_LOG.length) * 4 * MOCK_STATS.mults };

  function submit(e: FormEvent) {
    e.preventDefault();
    if (!C) return;
    const d = new Date();
    const t = `${String(d.getUTCHours()).padStart(2, '0')}:${String(d.getUTCMinutes()).padStart(2, '0')}`;
    setLog((l) => [{ n: (l[0]?.n ?? 0) + 1, t, call: C, f: '28.025.4', mode: 'CW', rx: `${rst} ${exch.toUpperCase()}`.trim(), mult: '', pts: dupe ? 0 : 4 }, ...l]);
    setMsg(`${C} logged${dupe ? ' as a dupe, 0 points' : ''}. Mock log only, nothing was saved.`);
    setCall(''); setExch('');
  }

  const inp: React.CSSProperties = { height: 52, fontSize: 22, fontWeight: 600, borderRadius: 10, padding: '0 12px' };
  const maxRate = Math.max(...RATE);

  return (
    <>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Contest</h1>
      </header>

      <Calendar />

      <div style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap', marginTop: 4 }}>
        <button className="btn" type="button" aria-label={`Contest: ${MOCK_CONTEST.name}, ${MOCK_CONTEST.category}`}>
          <span style={{ fontWeight: 600 }}>{MOCK_CONTEST.name}</span><span style={{ color: 'var(--muted)' }}>{MOCK_CONTEST.category}</span>
          <Icon name="chevron" size={12} color="var(--muted)" width={2.4} />
        </button>
        <span className="chip ok">Running · {MOCK_CONTEST.left}</span>
        <Mock what="Contest logging" />
        <div style={{ flex: 1 }} />
        <span className="chip m">{MOCK_CONTEST.rig}</span>
        <button className="btn" type="button">Export Cabrillo</button>
      </div>

      <div className="ct-stats" style={{ display: 'grid', gridTemplateColumns: 'repeat(5,minmax(0,1fr))', gap: 12 }}>
        <div className="card" style={{ padding: '12px 14px' }}><div className="lbl">QSOS</div><div className="m" style={{ fontSize: 26, fontWeight: 600 }}>{n(stats.qsos)}</div></div>
        <div className="card" style={{ padding: '12px 14px' }}><div className="lbl">MULTS</div><div className="m" style={{ fontSize: 26, fontWeight: 600 }}>{stats.mults}</div></div>
        <div className="card" style={{ padding: '12px 14px' }}><div className="lbl">CLAIMED SCORE</div><div className="m" style={{ fontSize: 26, fontWeight: 600 }}>{n(stats.score)}</div></div>
        <div className="card" style={{ padding: '12px 14px' }}><div className="lbl">RATE · LAST 10</div><div className="m" style={{ fontSize: 26, fontWeight: 600 }}>{stats.rate10}<span style={{ fontSize: 13, color: 'var(--muted)', fontWeight: 500 }}> /hr</span></div></div>
        <div className="card" style={{ padding: '12px 14px' }}><div className="lbl">RATE · LAST 60</div><div className="m" style={{ fontSize: 26, fontWeight: 600 }}>{stats.rate60}<span style={{ fontSize: 13, color: 'var(--muted)', fontWeight: 500 }}> /hr</span></div></div>
      </div>

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <div style={{ flex: '1 1 600px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 16 }}>
          <form className="card" aria-label="Entry" onSubmit={submit} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
            <div className="ct-entry" style={{ display: 'grid', gridTemplateColumns: '2fr 0.8fr 1fr', gap: 12 }}>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 5, minWidth: 0 }}><span className="lbl">CALL</span>
                <input className="inp m" autoComplete="off" spellCheck={false} value={call} onChange={(e) => setCall(e.target.value.toUpperCase())}
                  style={{ ...inp, ...(dupe ? { borderColor: '#C93400', boxShadow: '0 0 0 3px #FBE3D3' } : {}) }} /></label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 5, minWidth: 0 }}><span className="lbl">RST</span>
                <input className="inp m" autoComplete="off" value={rst} onChange={(e) => setRst(e.target.value)} style={inp} /></label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 5, minWidth: 0 }}><span className="lbl">STATE / SERIAL</span>
                <input className="inp m" autoComplete="off" value={exch} onChange={(e) => setExch(e.target.value.toUpperCase())} style={inp} /></label>
            </div>
            {dupe ? (
              <div role="status" style={{ display: 'flex', alignItems: 'center', gap: 10, background: '#FFF0E0', borderRadius: 10, padding: '10px 12px', fontSize: 13, color: '#7A3100' }}>
                <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="#9A3D00" strokeWidth="2" strokeLinecap="round" aria-hidden="true"><path d="M12 3l10 18H2z M12 10v5 M12 18h.01" /></svg>
                <span><span style={{ fontWeight: 600 }}>Dupe.</span> {C} worked {dupe}. Press Enter to log anyway.</span>
              </div>
            ) : msg ? <div role="status" className="soft" style={{ padding: '10px 12px', fontSize: 13 }}>{msg}</div> : null}
            <button type="submit" hidden>Log</button>
            <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
              {KEYS.map(([k, label]) => (
                <button key={k} type="button" className="fk" onClick={() => setMsg(`${k} · ${label}: no keyer connected (sample).`)}><span className="lbl">{k}</span><span style={{ fontSize: 13, fontWeight: 500 }}>{label}</span></button>
              ))}
            </div>
          </form>

          <section className="card" aria-label="Contest log" style={{ overflow: 'hidden' }}>
            <div style={{ display: 'flex', alignItems: 'center', padding: '12px 14px 6px', gap: 8, flexWrap: 'wrap' }}><h2>Log</h2><div style={{ flex: 1 }} /><span style={{ fontSize: 12, color: 'var(--muted)' }}>Also written to the main logbook, tagged {MOCK_CONTEST.tag}</span></div>
            <div style={{ overflowX: 'auto' }}><table className="ct-t">
              <thead><tr><th>#</th><th>UTC</th><th>Call</th><th>Freq</th><th>Mode</th><th>Sent</th><th>Rcvd</th><th>Mult</th><th>Pts</th></tr></thead>
              <tbody>
                {log.map((q) => (
                  <tr key={q.n}>
                    <td className="m" style={{ color: 'var(--muted)' }}>{q.n}</td><td className="m">{q.t}</td><td className="m" style={{ fontWeight: 600 }}>{q.call}</td>
                    <td className="m">{q.f}</td><td>{q.mode}</td><td className="m">{sent}</td><td className="m">{q.rx}</td>
                    <td>{q.mult && <span className="chip info">{q.mult}</span>}</td><td className="m">{q.pts}</td>
                  </tr>
                ))}
              </tbody>
            </table></div>
          </section>
        </div>

        <div style={{ flex: '0 1 340px', minWidth: 'min(290px, 100%)', display: 'flex', flexDirection: 'column', gap: 16 }}>
          <section className="card" aria-label="Rate" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
            <div style={{ display: 'flex', alignItems: 'center' }}><h2>QSOs per hour</h2><div style={{ flex: 1 }} /><span style={{ fontSize: 12, color: 'var(--muted)' }}>UTC</span></div>
            <div role="img" aria-label={`Rate per hour: ${RATE.join(', ')}`} style={{ display: 'flex', alignItems: 'flex-end', gap: 5, height: 100 }}>
              {RATE.map((v, i) => <div key={i} style={{ flex: 1, height: Math.round((v / maxRate) * 92), borderRadius: '3px 3px 0 0', background: i === RATE.length - 1 ? 'var(--blue)' : '#B9D5F6' }} />)}
            </div>
            <div className="m" style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11, color: 'var(--muted)' }}><span>08</span><span>11</span><span>14</span><span>17</span><span>19</span></div>
          </section>

          <section className="card" aria-label="Band map" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 2 }}>
            <div style={{ display: 'flex', alignItems: 'center', marginBottom: 6 }}><h2>Band map · 10 m</h2><div style={{ flex: 1 }} /><span className="chip">CW</span></div>
            {BANDMAP.map((b) => (
              <button key={b.f} type="button" onClick={() => b.call !== 'W1GIV' && setCall(b.call)}
                style={{ display: 'flex', alignItems: 'center', gap: 10, height: 30, border: 0, borderTop: '1px solid var(--line2)', background: 'transparent', font: 'inherit', fontSize: 13, color: 'var(--ink)', opacity: b.op, padding: 0, textAlign: 'left', cursor: 'pointer' }}>
                <span className="m" style={{ fontSize: 12, color: 'var(--muted)', width: 62 }}>{b.f}</span>
                <span className="m" style={{ fontWeight: 600, flex: 1 }}>{b.call}</span>
                <span className={b.cls}>{b.tag}</span>
              </button>
            ))}
          </section>

          <section className="card" aria-label="Needed" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 8 }}>
            <h2>Mults still needed</h2>
            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>{NEEDED.map((m) => <span key={m} className="chip">{m}</span>)}</div>
          </section>
        </div>
      </div>
      <style>{`
        .ct-t th { padding: 7px 12px; } .ct-t td { padding: 7px 12px; }
        @media (max-width: 1000px) { .ct-stats { grid-template-columns: repeat(3, minmax(0, 1fr)) !important; } }
        @media (max-width: 560px) { .ct-stats { grid-template-columns: repeat(2, minmax(0, 1fr)) !important; } .ct-entry { grid-template-columns: minmax(0,1fr) minmax(0,1fr) !important; } .ct-entry > label:first-child { grid-column: 1 / -1; } }
      `}</style>
    </>
  );
}
