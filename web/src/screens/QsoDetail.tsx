// QSO detail: one contact from /api/qsos/<id>, every ADIF field, its LoTW history, other contacts with the call,
// and a callsign lookup (/api/lookup/<call>) with each field's source. QRZ Logbook state sits beside LoTW's.
import { api, ApiError, useLoad, type Qso, type QsoEdit, type Station } from '../api';
import { lookupApi, qslLine, SOURCE_LABEL, type Lookup, type LookupField } from '../api/lookup';
import { dollars, qslApi, type Route } from '../api/qsl';
import { useState } from 'react';
import { useApp } from '../app';
import { Link, useRouter } from '../router';
import { Failed, Loading } from '../components/ui';
import { band, date, freq, lotw, mode, n, utc } from '../format';
import { CallLink } from '../components/CallLink';
import { qrzChip } from '../api/qrz';
import { gridToLatLon, miles, pathTo } from '../geo';

/** ADIF date "20261204" or "2026-12-04 12:24:17" to "2026-12-04". */
const adifDate = (d?: string) => (!d ? '' : /^\d{8}$/.test(d) ? `${d.slice(0, 4)}-${d.slice(4, 6)}-${d.slice(6, 8)}` : d.slice(0, 10));
/** ADIF time "2334" or "233400" to "23:34". */
const adifTime = (t?: string) => (t && /^\d{4}/.test(t) ? `${t.slice(0, 2)}:${t.slice(2, 4)}` : '');

/** Great-circle distance and bearing between two locators, e.g. "2,166 mi · 163°" (miles, like the logbook). */
function path(from?: string, to?: string): string {
  const a = from ? gridToLatLon(from) : null, b = to ? gridToLatLon(to) : null;
  if (!a || !b) return '';
  const p = pathTo(a, b);
  return `${miles(p.km)} · ${Math.round(p.bearing)}°`;
}
/** "UNITED STATES OF AMERICA" to "United States of America"; mixed case is left alone. */
const title = (s?: string) => (s && s === s.toUpperCase() ? s.toLowerCase().replace(/\b[a-z]/g, (c) => c.toUpperCase()).replace(/\b(Of|And|The)\b/g, (w) => w.toLowerCase()) : s ?? '');

const SOURCE: [RegExp, string][] = [[/^lotw.*/, 'LoTW download'], [/^import:(.+)/, 'ADIF import · $1'], [/^operate.*/, 'Operate'], [/^api.*/, 'Logged in the app'],
  [/^wsjtx.*/, 'WSJT-X auto-log'], [/^contest.*/, 'Contest log'], [/^edit.*/, 'Corrected in the app'], [/^import$/, 'ADIF import']];
const source = (s: string) => { for (const [re, l] of SOURCE) if (re.test(s)) return s.replace(re, l); return s; };

interface Ev { title: string; sub: string; d: string; c: string }
function timeline(q: Qso): Ev[] {
  const G = '#28A745', B = '#0071E3', N = '#C7C7CC', f = q.fields, out: Ev[] = [];
  out.push({ title: 'Logged', sub: source(q.source), d: date(q.time), c: N });
  if (q.lotw.uploadedAt) out.push({ title: 'LoTW uploaded', sub: 'Signed and sent from this app', d: adifDate(q.lotw.uploadedAt), c: B });
  if (f.APP_LOTW_RXQSO) out.push({ title: 'In LoTW', sub: 'LoTW has the record', d: adifDate(f.APP_LOTW_RXQSO), c: B });
  if (q.lotw.status === 'new') out.push({ title: 'Not uploaded yet', sub: 'Goes out with the next LoTW upload', d: '', c: N });
  if (q.lotw.status === 'not_for_upload') out.push({ title: 'Held from LoTW', sub: 'This station does not upload', d: '', c: N });
  if (q.lotw.confirmed) out.push({ title: 'Confirmed in LoTW', sub: `${q.call} uploaded a matching record`, d: adifDate(q.lotw.confirmedOn), c: G });
  else if (q.lotw.status === 'uploaded' || q.lotw.status === 'in_lotw') out.push({ title: 'Awaiting confirmation', sub: `No matching record from ${q.call} yet`, d: '', c: N });
  if (f.QSL_RCVD === 'Y' && !q.lotw.confirmed) out.push({ title: 'QSL received', sub: f.QSL_RCVD_VIA ? `Via ${f.QSL_RCVD_VIA}` : 'Marked received in the log', d: adifDate(f.QSLRDATE), c: G });
  const z = q.qrz;
  if (z && z.linked !== false) {
    const Q = '#7A5AF8';
    if (z.uploadedAt) out.push({ title: 'QRZ uploaded', sub: z.logid ? `In the QRZ logbook, log id ${z.logid}` : 'In the QRZ logbook', d: adifDate(z.uploadedAt), c: Q });
    if (z.status === 'new') out.push({ title: z.logid ? 'QRZ update waiting' : 'Not on QRZ yet', sub: z.logid ? 'Changed since it went up: QRZ gets the new version next sync' : 'Goes to QRZ with the next sync', d: '', c: N });
    if (z.status === 'error') out.push({ title: 'QRZ refused it', sub: z.error ?? 'No reason given', d: '', c: '#B0001A' });
    if (z.status === 'skip') out.push({ title: 'Not sent to QRZ', sub: f.APP_W1GIV_BUSTED === 'Y' ? 'A busted call' : 'Made before QRZ logging began', d: '', c: N });
    if (z.confirmedOn) out.push({ title: 'Confirmed on QRZ', sub: 'Shown only: awards count LoTW confirmations', d: z.confirmedOn, c: G });
  }
  if (f.QSL_SENT === 'Y') out.push({ title: 'QSL sent', sub: f.QSL_SENT_VIA ? `Via ${f.QSL_SENT_VIA}` : 'Marked sent in the log', d: adifDate(f.QSLSDATE), c: B });
  if (f.APP_W1GIV_BUSTED === 'Y') out.push({ title: 'Busted call', sub: f.APP_W1GIV_CORRECTED_BY ? `Corrected as QSO ${f.APP_W1GIV_CORRECTED_BY}; this one no longer counts` : 'It no longer counts for awards', d: '', c: '#B0001A' });
  return out;
}

export default function QsoDetail({ id }: { id: number }) {
  const one = useLoad(() => api.qso(id).catch((e: unknown) => { if (e instanceof ApiError && e.status === 404) return null; throw e; }), [id]);
  const q = one.data;
  const crumb = (
    <nav aria-label="Breadcrumb" style={{ fontSize: 13, color: 'var(--muted)' }}>
      <Link to="/logbook" style={{ textDecoration: 'none' }}>Logbook</Link> <span aria-hidden="true">›</span> {q ? q.call : `QSO ${id}`}
    </nav>
  );
  if (one.error) return <>{crumb}<section className="card"><Failed error={one.error} retry={one.reload} /></section></>;
  if (q === undefined || (one.loading && q?.id !== id)) return <>{crumb}<section className="card"><Loading /></section></>;
  if (q === null) return (
    <>{crumb}<section className="card"><div className="empty">This QSO does not exist. <Link to="/logbook">Back to the logbook</Link></div></section></>
  );
  return <Detail key={q.id} q={q} crumb={crumb} onChanged={one.reload} />;
}

type Row = [string, React.ReactNode, boolean?];

function Kv({ rows }: { rows: Row[] }) {
  return (
    <div className="kv">
      {rows.filter(([, val]) => val !== '' && val !== undefined).flatMap(([k, val, m]) => [
        <span key={k}>{k}</span>,
        <span key={`${k}=`} className={m ? 'm' : undefined} style={{ minWidth: 0, overflowWrap: 'anywhere' }}>{val}</span>,
      ])}
    </div>
  );
}

function Detail({ q, crumb, onChanged }: { q: Qso; crumb: React.ReactNode; onChanged: () => void }) {
  const { stations } = useApp();
  const { go } = useRouter();
  const [editing, setEditing] = useState(false);
  const [msg, setMsg] = useState('');
  const busted = q.fields.APP_W1GIV_BUSTED === 'Y';
  const sent = !!q.lotw.uploadedAt || q.lotw.status === 'uploaded' || q.lotw.status === 'in_lotw';
  async function remove() {
    const ask = sent
      ? `LoTW already has this QSO with ${q.call} and keeps it. Mark it busted, so it no longer counts and comes off QRZ?`
      : `Delete the QSO with ${q.call}? It comes off QRZ too. You can undo it from the Logbook.`;
    if (!confirm(ask)) return;
    try {
      const r = await api.deleteQso(q.id);
      if (r.deleted) go(`/logbook${r.undo ? `?undo=${r.undo}` : ''}`); else { setMsg('Marked busted.'); onChanged(); }
    } catch (e) { setMsg((e as Error).message); }
  }
  const others = useLoad(() => api.qsos({ call: q.call, limit: 20 }), [q.call]);
  const lk = useLoad(() => lookupApi.lookup(q.call), [q.call]);
  const f = q.fields;
  const st: Station | undefined = stations.find((s) => s.id === q.station);
  const l = lotw(q);
  const z = qrzChip(q);
  const used = new Set<string>();
  const v = (...keys: string[]) => { for (const k of keys) used.add(k); for (const k of keys) if (f[k]) return f[k]!; return ''; };

  const name = v('NAME'), qth = v('QTH'), country = title(v('COUNTRY')), grid = v('GRIDSQUARE'), state = v('STATE');
  const sub = [name, qth, state, country, grid].filter(Boolean).join(' · ');
  v('CALL', 'BAND', 'MODE', 'SUBMODE', 'FREQ', 'QSO_DATE', 'TIME_ON', 'QSO_DATE_OFF');
  const off = adifTime(v('TIME_OFF'));
  const rstS = v('RST_SENT'), rstR = v('RST_RCVD');
  const dxcc = v('DXCC'), cq = v('CQZ'), itu = v('ITUZ');
  const myGrid = v('MY_GRIDSQUARE');
  // A DXCC number without COUNTRY: the name from the callsign lookup when it is the same entity, else just the number.
  const dxccName = (d: string) => {
    const name = country || (lk.data?.entity && lk.data.dxcc === Number(d) ? lk.data.entity : '');
    return name ? `${name} (${Number(d)})` : `DXCC ${Number(d)}`;
  };

  const contact: Row[] = [
    ['Date', date(q.time), true],
    ['Time on / off', `${utc(q.time)}${off && off !== utc(q.time) ? ` – ${off}` : ''} UTC`, true],
    ['Frequency', q.freq ? `${freq(q.freq)} MHz` : '', true],
    ['Band · mode', `${band(q.band)} · ${mode(q)}`],
    ['RST sent / rcvd', rstS || rstR ? `${rstS || '?'} / ${rstR || '?'}` : '', true],
    ['Distance', path(myGrid || st?.grid, grid), true],
    ['DXCC', dxcc ? dxccName(dxcc) : country || (lk.data?.dxcc
      ? <>{lk.data.entity} ({lk.data.dxcc}) <span style={{ color: 'var(--muted)' }}>· from the callsign</span></> : '')],
    ['County', v('CNTY')],
    ['Zones', [cq && `CQ ${Number(cq)}`, itu && `ITU ${Number(itu)}`].filter(Boolean).join(' · ')],
  ];
  const pwr = v('TX_PWR');
  const mine: Row[] = [
    ['Profile', st ? <>{st.name} · {st.grid}{st.archive && <> <span className="chip">Archive</span></>}</> : q.station],
    ['Rig', v('MY_RIG') || st?.rig || ''],
    ['Antenna', v('MY_ANTENNA') || st?.antenna || ''],
    ['Power', pwr ? `${Math.round(Number(pwr))} W` : '', true],
    ['Operator', v('OPERATOR', 'STATION_CALLSIGN') || st?.callsign || '', true],
    ['My grid', myGrid, true],
    ['Logged via', source(q.source)],
    ['QRZ logbook', z ? <span title={z.title}>{z.label}{q.qrz?.status === 'error' && q.qrz.error ? `: ${q.qrz.error}` : ''}</span> : q.qrz?.linked === false ? 'This profile has no QRZ logbook' : ''],
    ['QRZ log id', q.qrz?.logid ?? '', true],
  ];
  const notes = [v('COMMENT'), v('NOTES')].filter(Boolean);
  const rest = Object.keys(f).filter((k) => !used.has(k)).sort((a, b) => Number(a.startsWith('APP_')) - Number(b.startsWith('APP_')) || a.localeCompare(b));
  const events = timeline(q);
  const otherRows = (others.data?.rows ?? []).filter((r) => r.id !== q.id);

  return (
    <>
      {crumb}
      <header style={{ display: 'flex', alignItems: 'flex-end', gap: 16, flexWrap: 'wrap' }}>
        <div style={{ minWidth: 0 }}>
          <h1 className="m" style={{ fontSize: 38, fontWeight: 600, letterSpacing: '-0.02em', lineHeight: 1 }}><CallLink call={q.call} className="" /></h1>
          {sub && <div style={{ fontSize: 15, color: 'var(--ink2)', marginTop: 6 }}>{sub}</div>}
        </div>
        <div style={{ display: 'flex', gap: 6, paddingBottom: 4, flexWrap: 'wrap' }}>
          <span className={l.cls}>{l.label}{q.lotw.confirmed ? ' · LoTW' : ''}</span>
          {z && <span className={z.cls} title={z.title}>QRZ · {z.label}</span>}
          {st?.archive && <span className="chip">Archive station</span>}
          {f.CONTEST_ID && <span className="chip info">{f.CONTEST_ID}</span>}
        </div>
        <div style={{ flex: 1 }} />
        {!busted && <button className="btn" type="button" onClick={() => setEditing(!editing)}>{editing ? 'Close' : 'Edit'}</button>}
        {!busted && <button className="btn" type="button" onClick={() => void remove()}>{sent ? 'Mark busted' : 'Delete'}</button>}
        <Link className="btn" to="/logbook">Back to logbook</Link>
      </header>
      {msg && <div className="soft" role="status" style={{ padding: '8px 12px', fontSize: 13 }}>{msg}</div>}
      {busted && <div className="soft" role="status" style={{ padding: '8px 12px', fontSize: 13, color: '#9A3D00' }}>
        This QSO is marked busted. It stays in LoTW as it was sent, but it no longer counts for awards and is off QRZ.
        {f.APP_W1GIV_CORRECTED_BY && <> The corrected contact is <Link to={`/qso/${f.APP_W1GIV_CORRECTED_BY}`}>QSO {f.APP_W1GIV_CORRECTED_BY}</Link>.</>}</div>}
      {editing && <EditForm q={q} sent={sent} onDone={(r) => {
        setEditing(false);
        if (r.busted) { setMsg('LoTW already has the old version, so the corrected contact was added as a new QSO and this one is marked busted.'); go(`/qso/${r.id}`); }
        else { setMsg('Saved.'); onChanged(); }
      }} />}

      <div className="qd-g3" style={{ display: 'grid', gridTemplateColumns: 'repeat(3,minmax(0,1fr))', gap: 16 }}>
        <section className="card" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12, minWidth: 0 }}>
          <h2>Contact</h2>
          <Kv rows={contact} />
        </section>
        <section className="card" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12, minWidth: 0 }}>
          <h2>My station</h2>
          <Kv rows={mine} />
        </section>
        <section className="card" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12, minWidth: 0 }}>
          <h2>Confirmations</h2>
          <ol style={{ listStyle: 'none', margin: 0, padding: 0, display: 'flex', flexDirection: 'column', gap: 12 }}>
            {events.map((e, i) => (
              <li key={i} style={{ display: 'flex', gap: 12 }}>
                <span style={{ width: 10, height: 10, borderRadius: '50%', marginTop: 4, flex: 'none', background: e.c }} />
                <div style={{ flex: 1, minWidth: 0 }}><div style={{ fontSize: 13, fontWeight: 600 }}>{e.title}</div><div style={{ fontSize: 12, color: 'var(--muted)', overflowWrap: 'anywhere' }}>{e.sub}</div></div>
                <span className="m" style={{ fontSize: 12, color: 'var(--muted)' }}>{e.d}</span>
              </li>
            ))}
          </ol>
        </section>
      </div>

      <div className="qd-g2" style={{ display: 'grid', gridTemplateColumns: '2fr 1fr', gap: 16, alignItems: 'start' }}>
        <details className="card" aria-label="All fields" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12, minWidth: 0 }}>
          <summary style={{ cursor: 'pointer', display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}><h2 style={{ display: 'inline' }}>{rest.length ? `${rest.length} more ADIF ${rest.length === 1 ? 'field' : 'fields'}` : `All fields (${Object.keys(f).length})`}</h2><div style={{ flex: 1 }} /><span style={{ fontSize: 12, color: 'var(--muted)' }}>Show the raw record, station defaults included</span></summary>
          {rest.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>Every field is shown above.</div> : (
            <div className="kv qd-kv" style={{ gridTemplateColumns: 'minmax(120px,max-content) minmax(0,1fr)' }}>
              {rest.flatMap((k) => [
                <span key={k} className="m" style={{ fontSize: 12 }}>{k}</span>,
                <span key={`${k}=`} className="m" style={{ fontSize: 12, minWidth: 0, overflowWrap: 'anywhere' }}>{f[k]}</span>,
              ])}
            </div>
          )}
        </details>

        <div style={{ display: 'flex', flexDirection: 'column', gap: 16, minWidth: 0 }}>
          <LookupCard call={q.call} state={lk} />
          <PaperCard qsoId={q.id} />
          <section className="card" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 8 }}>
            <h2>Notes</h2>
            {notes.length ? notes.map((t, i) => <p key={i} style={{ margin: 0, fontSize: 13, color: 'var(--ink2)', lineHeight: 1.5 }}>{t}</p>)
              : <p style={{ margin: 0, fontSize: 13, color: 'var(--muted)' }}>No comment or notes on this contact.</p>}
          </section>
          <section className="card" aria-label={`Other contacts with ${q.call}`} style={{ overflow: 'hidden' }}>
            <div style={{ padding: '14px 16px 6px' }}><h2>Other contacts with {q.call}</h2></div>
            {others.error ? <Failed error={others.error} retry={others.reload} /> : !others.data ? <Loading /> : otherRows.length === 0 ? (
              <div style={{ padding: '6px 16px 16px', fontSize: 13, color: 'var(--muted)' }}>This is the only contact with {q.call}.</div>
            ) : (
              <table>
                <tbody>
                  {otherRows.map((r) => {
                    const rl = lotw(r);
                    return (
                      <tr key={r.id} className="click" onClick={() => go(`/qso/${r.id}`)}>
                        <td className="m"><Link to={`/qso/${r.id}`} onClick={(e) => e.stopPropagation()} style={{ textDecoration: 'none' }}>{date(r.time)}</Link></td>
                        <td>{band(r.band)} · {mode(r)}</td>
                        <td style={{ textAlign: 'right' }}><span className={rl.cls}>{rl.label}</span></td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            )}
            {others.data && others.data.total > 20 && <div style={{ padding: '8px 16px 12px', fontSize: 12, color: 'var(--muted)' }}>Showing the latest 20 of {n(others.data.total)}.</div>}
          </section>
        </div>
      </div>
      <style>{`
        @media (max-width: 1180px) { .qd-g3, .qd-g2 { grid-template-columns: minmax(0,1fr) !important; } }
        @media (max-width: 520px) { .qd-kv { grid-template-columns: minmax(0,1fr) !important; gap: 2px 0 !important; } .qd-kv > span:nth-child(even) { margin-bottom: 8px; } }
      `}</style>
    </>
  );
}

const LK_ROWS: [string, LookupField[], (l: Lookup) => string][] = [
  ['Name', ['name'], (l) => l.name ?? ''],
  ['Location', ['city', 'state', 'zip'], (l) => [l.city, [l.state, l.zip].filter(Boolean).join(' ')].filter(Boolean).join(', ')],
  ['Country', ['country'], (l) => l.country ?? ''],
  ['Grid', ['grid'], (l) => l.grid ?? ''],
  ['License', ['licenseClass', 'licenseStatus'], (l) => [l.licenseClass, l.licenseStatus].filter(Boolean).join(' · ')],
  ['Granted / expires', ['granted', 'expires'], (l) => (l.granted || l.expires ? `${l.granted ?? '?'} / ${l.expires ?? '?'}` : '')],
  ['Previous call', ['previousCall'], (l) => l.previousCall ?? ''],
  ['Zones', ['cqz', 'ituz'], (l) => [l.cqz && `CQ ${l.cqz}`, l.ituz && `ITU ${l.ituz}`].filter(Boolean).join(' · ')],
];

/** Who holds the call, from /api/lookup: each row says which provider it came from. */
function LookupCard({ call, state }: { call: string; state: { data?: Lookup; error?: string; reload: () => void } }) {
  const l = state.data;
  const rows = l ? LK_ROWS.map(([k, fields, val]) => {
    const v = val(l);
    const srcs = [...new Set(fields.map((f) => l.from[f]).filter(Boolean))].map((s) => SOURCE_LABEL[s!]);
    const note = fields.map((f) => l.notes[f]).filter(Boolean).join('; ');
    return { k, v, src: srcs.join(', '), note };
  }).filter((r) => r.v) : [];
  const failed = l?.sources.filter((s) => s.status === 'error') ?? [];
  return (
    <section className="card" aria-label={`Lookup for ${call}`} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 10, minWidth: 0 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}><h2>Lookup</h2><div style={{ flex: 1 }} />
        {l?.homeCall && <span className="m" style={{ fontSize: 12, color: 'var(--muted)' }}>as {l.homeCall}</span>}</div>
      {state.error ? <Failed error={state.error} retry={state.reload} /> : !l ? <Loading /> : (
        <>
          {!l.found && <div style={{ fontSize: 13, color: 'var(--muted)' }}>No license record found for {l.homeCall ?? call}.{rows.length ? ' Country from the callsign prefix.' : ''}</div>}
          {rows.length > 0 && (
            <div className="kv" style={{ gridTemplateColumns: 'minmax(96px,max-content) minmax(0,1fr)' }}>
              {rows.flatMap((r) => [
                <span key={r.k}>{r.k}</span>,
                <span key={`${r.k}=`} style={{ minWidth: 0, overflowWrap: 'anywhere' }}>
                  {r.v}
                  <span style={{ display: 'block', fontSize: 11, color: 'var(--muted)' }}>{r.src}{r.note ? ` · ${r.note}` : ''}</span>
                </span>,
              ])}
            </div>
          )}
          {qslLine(l.qsl) && <div style={{ fontSize: 13 }}><span style={{ color: 'var(--muted)' }}>QSL: </span>{qslLine(l.qsl)}</div>}
          {l.address && l.address.lines.length > 0 && (
            <div style={{ fontSize: 13, lineHeight: 1.45 }}>
              <div className="lbl" style={{ marginBottom: 2 }}>Mailing address</div>
              {l.address.lines.map((line, i) => <div key={i}>{line}</div>)}
            </div>
          )}
          {l.found && <a href={l.qrzUrl} target="_blank" rel="noreferrer" style={{ fontSize: 13 }}>Open on QRZ</a>}
          {failed.length > 0 && <div style={{ fontSize: 12, color: 'var(--muted)' }}>{failed.map((s) => `${SOURCE_LABEL[s.source]} unavailable: ${s.detail ?? 'error'}`).join('. ')}</div>}
        </>
      )}
    </section>
  );
}

/** The paper card for this QSO: queue one, mark it mailed or received (/api/qsl). */
function PaperCard({ qsoId }: { qsoId: number }) {
  const st = useLoad(() => qslApi.forQso(qsoId), [qsoId]);
  const [err, setErr] = useState('');
  const c = st.data?.card;
  const warnings = (st.data as { warnings?: string[] } | undefined)?.warnings ?? [];
  const act = (p: Promise<unknown>) => p.then(() => { setErr(''); st.reload(); }, (e: Error) => setErr(e.message));
  const ROUTE: Record<Route, string> = { direct: 'Direct', bureau: 'Bureau', manager: 'Manager' };
  return (
    <section className="card" aria-label="Paper card" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}><h2>Paper card</h2><div style={{ flex: 1 }} /><Link to="/qsl" style={{ fontSize: 12 }}>QSL Cards</Link></div>
      {st.error ? <Failed error={st.error} retry={st.reload} /> : !st.data ? <Loading /> : !c ? (
        <>
          <div style={{ fontSize: 13, color: 'var(--muted)' }}>No card sent or received for this contact.</div>
          {warnings.length > 0 && <ul style={{ margin: 0, paddingLeft: 18, fontSize: 12, color: '#9A3D00' }}>{warnings.map((w) => <li key={w}>{w}</li>)}</ul>}
          <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
            <button className="btn" type="button" onClick={() => { if (!warnings.length || confirm(`${warnings.join(' ')} Queue a card anyway?`)) act(qslApi.queue({ qsoId })); }}>Queue a card</button>
            <button className="btn" type="button" onClick={() => act(qslApi.received(qsoId))}>Their card arrived</button>
          </div>
        </>
      ) : (
        <>
          <div style={{ display: 'grid', gridTemplateColumns: '90px 1fr', gap: '6px 12px', fontSize: 13 }}>
            <span style={{ color: 'var(--muted)' }}>Route</span><span>{ROUTE[c.route]}{c.via ? ` via ${c.via}` : ''}</span>
            <span style={{ color: 'var(--muted)' }}>Sent</span><span>{c.sentAt ? `${c.sentAt.slice(0, 10)}${c.postageCents ? ` · ${dollars(c.postageCents)}` : ''}` : c.queuedAt ? 'Queued to send' : 'Not sending'}</span>
            <span style={{ color: 'var(--muted)' }}>Received</span><span>{c.rcvdAt ? c.rcvdAt.slice(0, 10) : c.waitingDays !== null ? `Waiting ${c.waitingDays} days` : 'No'}</span>
          </div>
          {c.scans.length > 0 && <a href={qslApi.scanUrl(c.scans[0]!)} target="_blank" rel="noreferrer"><img src={qslApi.scanUrl(c.scans[0]!)} alt={`QSL card from ${c.qso.call}`} style={{ width: '100%', borderRadius: 8, border: '1px solid var(--line2)' }} /></a>}
          <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
            {!c.sentAt && c.queuedAt && <button className="btn" type="button" onClick={() => act(qslApi.update(c.id, { sent: {} }))}>Mark mailed</button>}
            {!c.rcvdAt && <button className="btn" type="button" onClick={() => act(qslApi.update(c.id, { rcvd: {} }))}>Their card arrived</button>}
          </div>
        </>
      )}
      {err && <div role="status" style={{ fontSize: 12, color: '#9A3D00' }}>{err}</div>}
    </section>
  );
}

/** Change the contact: an unsent QSO in place; a sent one whose call, band, mode or time changes is corrected as a new QSO. */
function EditForm({ q, sent, onDone }: { q: Qso; sent: boolean; onDone: (r: { id: number; busted?: number }) => void }) {
  const f = q.fields;
  const initial: Required<Pick<QsoEdit, 'call' | 'band' | 'mode' | 'time' | 'freq' | 'rstSent' | 'rstRcvd' | 'grid' | 'name' | 'qth' | 'comment'>> = {
    call: q.call, band: q.band, mode: q.submode || q.mode, time: q.time.slice(0, 16), freq: q.freq ?? '', rstSent: f.RST_SENT ?? '', rstRcvd: f.RST_RCVD ?? '',
    grid: f.GRIDSQUARE ?? '', name: f.NAME ?? '', qth: f.QTH ?? '', comment: f.COMMENT ?? '',
  };
  const [v, setV] = useState(initial);
  const [err, setErr] = useState('');
  const [busy, setBusy] = useState(false);
  const field = (k: keyof typeof v, label: string, w = 120) => (
    <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 12 }}><span className="lbl">{label}</span>
      <input className="inp" value={v[k]} onChange={(e) => setV({ ...v, [k]: e.target.value })} style={{ width: w }} /></label>
  );
  async function save(e: React.FormEvent) {
    e.preventDefault(); setBusy(true); setErr('');
    // the mode box holds the submode for FT4 and friends; the server keeps MODE and SUBMODE apart
    // only what changed goes up: an untouched time (shown to the minute) must not move the QSO
    const body: QsoEdit = {};
    for (const k of Object.keys(v) as (keyof typeof v)[]) if (v[k] !== initial[k]) body[k] = v[k];
    if (body.time !== undefined) body.time = `${v.time}${v.time.length === 16 ? ':00' : ''}Z`;
    if (body.mode !== undefined) body.submode = '';
    if (!Object.keys(body).length) { setBusy(false); onDone({ id: q.id }); return; }
    try { const r = await api.editQso(q.id, body); onDone(r); } catch (x) { setErr((x as Error).message); } finally { setBusy(false); }
  }
  return (
    <form className="card" onSubmit={save} aria-label="Edit QSO" style={{ padding: '14px 16px', display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'flex-end' }}>
      {field('call', 'CALL', 110)}
      <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 12 }}><span className="lbl">UTC START</span>
        <input className="inp m" type="datetime-local" value={v.time} onChange={(e) => setV({ ...v, time: e.target.value })} /></label>
      {field('band', 'BAND', 70)}{field('mode', 'MODE', 80)}{field('freq', 'MHZ', 100)}
      {field('rstSent', 'RST SENT', 70)}{field('rstRcvd', 'RST RCVD', 70)}{field('grid', 'GRID', 90)}
      {field('name', 'NAME', 140)}{field('qth', 'QTH', 160)}{field('comment', 'COMMENT', 220)}
      <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
        <button className="btn bp" type="submit" disabled={busy}>{busy ? 'Saving…' : 'Save'}</button>
      </div>
      <div style={{ flexBasis: '100%', fontSize: 12, color: 'var(--muted)' }}>
        {sent ? 'LoTW already has this QSO. A new call, band, mode or time is saved as a corrected QSO that uploads, and this one is marked busted. Name, QTH, grid, reports and comment change here.'
          : 'LoTW has not seen this QSO yet, so everything changes in place. QRZ gets the new version with the next sync.'}
      </div>
      {err && <div role="status" style={{ flexBasis: '100%', fontSize: 12, color: '#9A3D00' }}>{err}</div>}
    </form>
  );
}
