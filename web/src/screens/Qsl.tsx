// QSL Cards: LoTW confirmations are live (/api/qsos?confirmed=true&sort=qsl). Paper, bureau and scans are sample.
import { useState } from 'react';
import { api, useLoad } from '../api';
import { useApp } from '../app';
import { useRouter, Link } from '../router';
import { Failed, Loading, Sample, Seg } from '../components/ui';
import { band, date, mode, n } from '../format';
import { AWAITING, PAPER_STATS, RECEIVED, SCANS, TO_SEND, type CardRow } from '../sample/qsl';

const PAGE = 50;
const adifDate = (d?: string) => (d && /^\d{8}$/.test(d) ? `${d.slice(0, 4)}-${d.slice(4, 6)}-${d.slice(6, 8)}` : d ?? '');
const title = (s?: string) => (s && s === s.toUpperCase() ? s.toLowerCase().replace(/\b[a-z]/g, (c) => c.toUpperCase()).replace(/\b(Of|And|The)\b/g, (w) => w.toLowerCase()) : s ?? '');

type Tab = 'send' | 'await' | 'recv' | 'archive';
const TABS: { value: Tab; label: string }[] = [
  { value: 'send', label: `To send · ${TO_SEND.length}` }, { value: 'await', label: `Awaiting · ${AWAITING.length}` },
  { value: 'recv', label: 'Received' }, { value: 'archive', label: 'Archive' },
];
const TAB_VIEW: Record<Tab, { title: string; rows: CardRow[]; cols: [string, string, string]; note: string }> = {
  send: { title: 'To send', rows: TO_SEND, cols: ['Return', 'Address', 'Why'], note: 'Grouped by route' },
  await: { title: 'Awaiting reply', rows: AWAITING, cols: ['Sent', 'Waiting', 'Why'], note: 'Oldest first' },
  recv: { title: 'Received', rows: RECEIVED, cols: ['Arrived', 'Scan', 'Note'], note: 'Newest first' },
  archive: { title: 'Archive', rows: [], cols: ['Return', 'Address', 'Why'], note: '' },
};

export default function Qsl() {
  const { stations, status } = useApp();
  const { go } = useRouter();
  const [page, setPage] = useState(0);
  const [tab, setTab] = useState<Tab>('send');
  const [pick, setPick] = useState('3B8FA');
  const list = useLoad(() => api.qsos({ confirmed: true, sort: 'qsl', limit: PAGE, offset: page * PAGE }), [page]);
  const per = status?.stations ?? [];
  const confirmed = per.reduce((a, s) => a + s.confirmed, 0);
  const awaiting = per.reduce((a, s) => a + Math.max(0, s.in_lotw + s.uploaded - s.confirmed), 0);
  const stName = (id: string) => stations.find((s) => s.id === id);
  const view = TAB_VIEW[tab];
  const sel = view.rows.find((r) => r.call === pick) ?? view.rows[0];
  const rows = list.data?.rows ?? [];

  return (
    <>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>QSL Cards</h1>
        <span style={{ fontSize: 14, color: 'var(--muted)' }}>LoTW confirmations from the log, paper cards below</span>
      </header>

      <div className="qsl-stats" style={{ display: 'grid', gridTemplateColumns: 'repeat(4,minmax(0,1fr))', gap: 12 }}>
        <div className="card" style={{ padding: '12px 14px', minWidth: 0 }}>
          <div className="lbl">LOTW CONFIRMED</div>
          <div className="m" style={{ fontSize: 26, fontWeight: 600 }}>{status ? n(confirmed) : '…'}</div>
          <div style={{ fontSize: 12, color: 'var(--muted)' }}>{per.map((s) => `${stName(s.station)?.grid ?? s.name} ${n(s.confirmed)}`).join(' · ')}</div>
        </div>
        <div className="card" style={{ padding: '12px 14px', minWidth: 0 }}>
          <div className="lbl">AWAITING LOTW MATCH</div>
          <div className="m" style={{ fontSize: 26, fontWeight: 600 }}>{status ? n(awaiting) : '…'}</div>
          <div style={{ fontSize: 12, color: 'var(--muted)' }}>In LoTW, the other station has not uploaded</div>
        </div>
        {PAPER_STATS.map((s) => (
          <div key={s.lbl} className="card" style={{ padding: '12px 14px', minWidth: 0 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}><span className="lbl" style={{ whiteSpace: 'nowrap' }}>{s.lbl}</span><div style={{ flex: 1 }} /><Sample what="Paper card tracking" /></div>
            <div className="m" style={{ fontSize: 26, fontWeight: 600 }}>{s.val}</div>
            <div style={{ fontSize: 12, color: 'var(--muted)' }}>{s.sub}</div>
          </div>
        ))}
      </div>

      <section className="card" aria-label="LoTW confirmations" style={{ overflow: 'hidden' }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '14px 16px 6px', flexWrap: 'wrap' }}>
          <h2>LoTW confirmations</h2><div style={{ flex: 1 }} /><span style={{ fontSize: 12, color: 'var(--muted)' }}>Newest confirmation first</span>
        </div>
        {list.error ? <Failed error={list.error} retry={list.reload} /> : !list.data ? <Loading /> : rows.length === 0 ? (
          <div className="empty">No LoTW confirmations yet.</div>
        ) : (
          <div style={{ overflowX: 'auto' }}>
            <table>
              <thead><tr><th>Confirmed</th><th>Call</th><th>QSO date</th><th>Band</th><th>Mode</th><th>Entity</th><th>Station</th></tr></thead>
              <tbody>
                {rows.map((r) => {
                  const st = stName(r.station);
                  return (
                    <tr key={r.id} className="click" onClick={() => go(`/qso/${r.id}`)}>
                      <td className="m">{adifDate(r.lotw.confirmedOn)}</td>
                      <td className="m" style={{ fontWeight: 600 }}><Link to={`/qso/${r.id}`} onClick={(e) => e.stopPropagation()} style={{ color: 'var(--ink)', textDecoration: 'none' }}>{r.call}</Link></td>
                      <td className="m" style={{ color: 'var(--ink2)' }}>{date(r.time)}</td>
                      <td>{band(r.band)}</td><td>{mode(r)}</td>
                      <td style={{ color: 'var(--ink2)' }}>{title(r.fields.COUNTRY)}{r.fields.STATE ? ` · ${r.fields.STATE}` : ''}</td>
                      <td><span className={st?.archive ? 'chip' : 'chip info'}>{st ? `${st.grid}${st.archive ? ' · archive' : ''}` : r.station}</span></td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
        {list.data && list.data.total > 0 && (
          <div style={{ display: 'flex', alignItems: 'center', padding: '10px 14px', fontSize: 12, color: 'var(--muted)', gap: 10, flexWrap: 'wrap' }}>
            <span>Showing {n(page * PAGE + 1)}–{n(Math.min((page + 1) * PAGE, list.data.total))} of {n(list.data.total)}</span>
            <div style={{ flex: 1 }} />
            <button className="btn" style={{ height: 28 }} disabled={page === 0} onClick={() => setPage(page - 1)}>Previous</button>
            <button className="btn" style={{ height: 28 }} disabled={(page + 1) * PAGE >= list.data.total} onClick={() => setPage(page + 1)}>Next</button>
          </div>
        )}
      </section>

      <div style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap', marginTop: 4 }}>
        <h2 style={{ fontSize: 18 }}>Paper and bureau cards</h2>
        <Sample what="Paper card tracking" />
        <Seg label="Queue" value={tab} options={TABS} onChange={setTab} />
        <div style={{ flex: 1 }} />
        <button className="btn">Scan received cards</button>
        <button className="btn bp">Mark batch mailed</button>
      </div>

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <section className="card" aria-label={view.title} style={{ flex: '1 1 600px', minWidth: 0, overflow: 'hidden' }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '14px 16px 6px' }}><h2>{view.title}</h2><div style={{ flex: 1 }} /><span style={{ fontSize: 12, color: 'var(--muted)' }}>{view.note}</span></div>
          {view.rows.length === 0 ? <div className="empty">No archived cards yet.</div> : (
            <div style={{ overflowX: 'auto' }}><table>
              <thead><tr><th>Call</th><th>QSO</th><th>Route</th>{view.cols.map((c) => <th key={c}>{c}</th>)}</tr></thead>
              <tbody>
                {view.rows.map((q) => (
                  <tr key={q.call} className="click" style={{ background: sel?.call === q.call ? '#F3F8FE' : undefined }} onClick={() => setPick(q.call)} aria-selected={sel?.call === q.call}>
                    <td className="m" style={{ fontWeight: 600 }}>{q.call}</td>
                    <td style={{ color: 'var(--ink2)' }}>{q.qso}</td>
                    <td><span className={q.route === 'Direct' ? 'chip info' : 'chip'}>{q.route}</span></td>
                    <td>{q.ret}</td>
                    <td>{q.ac ? <span className={q.ac}>{q.addr}</span> : q.addr}</td>
                    <td style={{ color: 'var(--muted)' }}>{q.why}</td>
                  </tr>
                ))}
              </tbody>
            </table></div>
          )}
        </section>

        <div style={{ flex: '0 1 360px', minWidth: 'min(300px, 100%)', display: 'flex', flexDirection: 'column', gap: 16 }}>
          {sel && (
            <section className="card" aria-label="Selected card" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}><span className="m" style={{ fontSize: 18, fontWeight: 600 }}>{sel.call}</span><span className={sel.route === 'Direct' ? 'chip info' : 'chip'}>{sel.route}</span><div style={{ flex: 1 }} /><span style={{ fontSize: 12, color: 'var(--muted)' }}>{sel.country}</span></div>
              <div style={{ aspectRatio: '1.55', borderRadius: 10, background: 'var(--soft)', border: '1px dashed #C7C7CC', display: 'flex', flexDirection: 'column', alignItems: 'center', justifyContent: 'center', gap: 4, fontSize: 12, color: 'var(--muted)', textAlign: 'center', padding: 12 }}>
                <span style={{ fontWeight: 600, color: 'var(--ink2)' }}>W1GIV QSL · back</span>
                <span className="m">{sel.back}</span>
                <span>TS-520S · G5RV Jr · 100 W</span>
              </div>
              <div style={{ display: 'grid', gridTemplateColumns: '110px 1fr', gap: '8px 12px', fontSize: 13 }}>
                <span style={{ color: 'var(--muted)' }}>Via</span><span>{sel.via}</span>
                <span style={{ color: 'var(--muted)' }}>Return</span><span>{sel.ret || 'None'}</span>
                <span style={{ color: 'var(--muted)' }}>Address</span><span>{sel.verified}</span>
                <span style={{ color: 'var(--muted)' }}>Postage</span><span className="m">{sel.postage}</span>
              </div>
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}><button className="btn">Print envelope</button><button className="btn">Print SAE</button><button className="btn">Mark sent</button></div>
            </section>
          )}

          <section className="card" aria-label="Scan inbox" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 10 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}><h2>Scan inbox</h2><span className="chip warn">{SCANS.length} to match</span></div>
            {SCANS.map((s) => (
              <div key={s.call} style={{ display: 'flex', alignItems: 'center', gap: 12, paddingTop: 8, borderTop: '1px solid var(--line2)' }}>
                <div style={{ width: 58, height: 38, borderRadius: 5, background: '#EEF1F5', border: '1px solid #E0E4EA', flex: 'none' }} />
                <div style={{ flex: 1, minWidth: 0 }}><div className="m" style={{ fontSize: 13, fontWeight: 600 }}>{s.call}</div><div style={{ fontSize: 12, color: 'var(--muted)' }}>{s.match}</div></div>
                <button className="btn" style={{ height: 28 }}>{s.act}</button>
              </div>
            ))}
          </section>
        </div>
      </div>
      <style>{`
        @media (max-width: 1000px) { .qsl-stats { grid-template-columns: repeat(2, minmax(0, 1fr)) !important; } }
      `}</style>
    </>
  );
}
