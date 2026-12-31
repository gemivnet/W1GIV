// QSO detail: one contact from /api/qsos/<id>, every ADIF field, its LoTW history, other contacts with the call,
// and a callsign lookup (/api/lookup/<call>) with each field's source. QRZ Logbook state sits beside LoTW's.
import { api, ApiError, useLoad, type Qso, type Station } from '../api';
import { lookupApi, qslLine, SOURCE_LABEL, type Lookup, type LookupField } from '../api/lookup';
import { dollars, qslApi, type Route } from '../api/qsl';
import { useState } from 'react';
import { useApp } from '../app';
import { Link, useRouter } from '../router';
import { confirmAsk, Failed, Loading, say } from '../components/ui';
import { date, freq, lotw, mode, n, utc } from '../format';
import { CallLink } from '../components/CallLink';
import { qrzChip } from '../api/qrz';
import { clublogText } from '../api/clublog';
import { hamqthChip } from '../api/hamqth';
import { wrlChip } from '../api/wrl';
import { gridToLatLon, miles, pathTo } from '../geo';
import { EditQso, sentToLotw } from '../components/log/EditQso';
import { bandName as band, listParams, qsoUrl } from '../components/log/list';
import { lotwOutlook, qrzOutlook } from '../components/log/outlook';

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

const SOURCE: [RegExp, string][] = [[/^lotw.*/, 'LoTW download'], [/^import:(.+)/, 'ADIF import · $1'], [/^operate.*/, 'Operate'], [/^manual$/, 'Added by hand'], [/^restore$/, 'Put back after a delete'], [/^api.*/, 'Logged in the app'],
  [/^wsjtx.*/, 'WSJT-X auto-log'], [/^contest.*/, 'Contest log'], [/^edit.*/, 'Corrected in the app'], [/^import$/, 'ADIF import']];
const source = (s: string) => { for (const [re, l] of SOURCE) if (re.test(s)) return s.replace(re, l); return s; };

interface Ev { title: string; sub: string; d: string; c: string }
function timeline(q: Qso): Ev[] {
  const G = 'var(--data-green)', B = 'var(--data-blue)', N = 'var(--line-strong)', f = q.fields, out: Ev[] = [];
  out.push({ title: 'Logged', sub: source(q.source), d: date(q.time), c: N });
  if (q.lotw.uploadedAt) out.push({ title: 'LoTW uploaded', sub: 'Signed and sent from this app', d: adifDate(q.lotw.uploadedAt), c: B });
  if (f.APP_LOTW_RXQSO) out.push({ title: 'In LoTW', sub: 'LoTW has the record', d: adifDate(f.APP_LOTW_RXQSO), c: B });
  if (q.lotw.status === 'new') out.push({ title: 'Not uploaded yet', sub: q.lotw.sent ? 'Sent before, but LoTW never showed it: it goes again' : 'Goes out with the next LoTW upload', d: '', c: N });
  if (q.lotw.status === 'not_for_upload') out.push({ title: 'Held from LoTW', sub: f.APP_W1GIV_BUSTED === 'Y' ? 'A busted call is never sent' : q.lotw.problem ?? 'This station does not upload', d: '', c: N });
  if (q.lotw.confirmed) out.push({ title: 'Confirmed in LoTW', sub: `${q.call} uploaded a matching record`, d: adifDate(q.lotw.confirmedOn), c: G });
  else if (q.lotw.status === 'uploaded' || q.lotw.status === 'in_lotw') out.push({ title: 'Awaiting confirmation', sub: `No matching record from ${q.call} yet`, d: '', c: N });
  if (f.QSL_RCVD === 'Y' && !q.lotw.confirmed) out.push({ title: 'QSL received', sub: f.QSL_RCVD_VIA ? `Via ${f.QSL_RCVD_VIA}` : 'Marked received in the log', d: adifDate(f.QSLRDATE), c: G });
  const z = q.qrz;
  if (z && z.linked !== false) {
    const Q = 'var(--data-violet)';
    if (z.uploadedAt) out.push({ title: 'QRZ uploaded', sub: z.logid ? `In the QRZ logbook, log id ${z.logid}` : 'In the QRZ logbook', d: adifDate(z.uploadedAt), c: Q });
    if (z.status === 'new') out.push({ title: z.logid ? 'QRZ update waiting' : 'Not on QRZ yet', sub: z.logid ? 'Changed since it went up: QRZ gets the new version next sync' : 'Goes to QRZ with the next sync', d: '', c: N });
    if (z.status === 'error') out.push({ title: 'QRZ refused it', sub: z.error ?? 'No reason given', d: '', c: 'var(--bad-ink)' });
    if (z.status === 'skip') out.push({ title: 'Not sent to QRZ', sub: f.APP_W1GIV_BUSTED === 'Y' ? 'A busted call' : 'Made before QRZ logging began', d: '', c: N });
    if (z.confirmedOn) out.push({ title: 'Confirmed on QRZ', sub: 'Shown only: awards count LoTW confirmations', d: z.confirmedOn, c: G });
  }
  const c = q.clublog;
  if (c?.linked) {
    if (c.uploadedAt) out.push({ title: 'Club Log uploaded', sub: c.qsoid ? `In the Club Log log, QSO id ${c.qsoid}` : 'In the Club Log log', d: adifDate(c.uploadedAt), c: B });
    if (c.matchedAt) out.push({ title: 'Matched in Club Log', sub: `${q.call} logged it there too. Shown only: awards count LoTW confirmations`, d: adifDate(c.matchedAt), c: G });
    if (c.status === 'error') out.push(/^Not sent/.test(c.error ?? '') ? { title: 'Not sent to Club Log', sub: c.error!.replace(/^Not sent: /, ''), d: '', c: 'var(--bad-ink)' } : { title: 'Club Log refused it', sub: c.error ?? 'No reason given', d: '', c: 'var(--bad-ink)' });
  }
  const h = q.hamqth;
  if (h?.linked) {
    if (h.uploadedAt) out.push({ title: 'HamQTH uploaded', sub: 'In the HamQTH log', d: adifDate(h.uploadedAt), c: B });
    if (h.matchedAt) out.push({ title: 'Found in their HamQTH log', sub: `${q.call} has a QSO with you on this date and band there. Shown only: awards never count it`, d: adifDate(h.matchedAt), c: G });
    if (h.status === 'error') out.push(/^Not sent/.test(h.error ?? '') ? { title: 'Not sent to HamQTH', sub: h.error!.replace(/^Not sent: /, ''), d: '', c: 'var(--bad-ink)' } : { title: 'HamQTH refused it', sub: h.error ?? 'No reason given', d: '', c: 'var(--bad-ink)' });
  }
  const w = q.wrl;
  if (w?.linked) {
    if (w.uploadedAt) out.push({ title: 'World Radio League uploaded', sub: 'In the World Radio League log', d: adifDate(w.uploadedAt), c: B });
    if (w.status === 'error') out.push(/^Not sent/.test(w.error ?? '') ? { title: 'Not sent to World Radio League', sub: w.error!.replace(/^Not sent: /, ''), d: '', c: 'var(--bad-ink)' } : { title: 'World Radio League refused it', sub: w.error ?? 'No reason given', d: '', c: 'var(--bad-ink)' });
  }
  if (f.QSL_SENT === 'Y') out.push({ title: 'QSL sent', sub: f.QSL_SENT_VIA ? `Via ${f.QSL_SENT_VIA}` : 'Marked sent in the log', d: adifDate(f.QSLSDATE), c: B });
  if (f.APP_W1GIV_BUSTED === 'Y') out.push({ title: 'Busted call', sub: f.APP_W1GIV_CORRECTED_BY ? `Corrected as QSO ${f.APP_W1GIV_CORRECTED_BY}; this one no longer counts` : 'It no longer counts for awards', d: '', c: 'var(--bad-ink)' });
  return out;
}

export default function QsoDetail({ id }: { id: number }) {
  const one = useLoad(() => api.qso(id).catch((e: unknown) => { if (e instanceof ApiError && e.status === 404) return null; throw e; }), [id]);
  const q = one.data;
  // the Logbook list it was opened from, else the whole log
  const list = new URLSearchParams(useRouter().path.split('?')[1] ?? '').get('list') ?? '';
  const book = `/logbook${list ? `?${list}` : ''}`;
  const near = useLoad(() => api.neighbors(id, listParams(list)), [id, list]);
  const nb = near.data;
  const step = (to: number | null, text: string) => (to === null ? <button className="ss-btn" type="button" disabled>{text}</button> : <Link className="ss-btn" to={qsoUrl(to, list)}>{text}</Link>);
  const crumb = (
    <nav aria-label="Breadcrumb" style={{ fontSize: 13, color: 'var(--muted)', display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
      <span><Link to={book} style={{ textDecoration: 'none' }}>Logbook</Link> <span aria-hidden="true">›</span> {q ? q.call : `QSO ${id}`}</span>
      <span style={{ flex: 1 }} />
      {nb && nb.index >= 0 && <><span>{n(nb.index + 1)} of {n(nb.total)}{list ? ' in this list' : ''}</span>{step(nb.newer, '‹ Newer')}{step(nb.older, 'Older ›')}</>}
    </nav>
  );
  if (one.error) return <>{crumb}<section className="ss-panel"><Failed error={one.error} retry={one.reload} /></section></>;
  if (q === undefined || (one.loading && q?.id !== id)) return <>{crumb}<section className="ss-panel"><Loading /></section></>;
  if (q === null) return (
    <>{crumb}<section className="ss-panel"><div className="ss-empty">This QSO does not exist. <Link to={book}>Back to the logbook</Link></div></section></>
  );
  return <Detail key={q.id} q={q} crumb={crumb} list={list} onChanged={one.reload} />;
}

type Row = [string, React.ReactNode, boolean?];

function Kv({ rows }: { rows: Row[] }) {
  return (
    <dl className="ss-kv">
      {rows.filter(([, val]) => val !== '' && val !== undefined).flatMap(([k, val, m]) => [
        <dt key={k}>{k}</dt>,
        <dd key={`${k}=`} className={m ? 'm' : undefined} style={{ minWidth: 0, overflowWrap: 'anywhere' }}>{val}</dd>,
      ])}
    </dl>
  );
}

function Detail({ q, crumb, list, onChanged }: { q: Qso; crumb: React.ReactNode; list: string; onChanged: () => void }) {
  const { stations, refresh } = useApp();
  const { go } = useRouter();
  const [editing, setEditing] = useState(false);
  const [msg, setMsg] = useState('');
  const busted = q.fields.APP_W1GIV_BUSTED === 'Y';
  const sent = sentToLotw(q);
  async function remove() {
    const ask = sent
      ? { title: `Mark the QSO with ${q.call} busted?`, body: `${q.lotw.confirmed ? 'You lose this confirmation. ' : ''}LoTW already has it and keeps it. Here it no longer counts, and it comes off QRZ.`, action: 'Mark busted', danger: true }
      : { title: `Delete the QSO with ${q.call}?`, body: 'It comes off QRZ too.', action: 'Delete', danger: true };
    if (!(await confirmAsk(ask))) return;
    try {
      const r = await api.deleteQso(q);
      refresh();
      if (r.deleted) {
        const undo = r.undo;
        say(`The QSO with ${q.call} is deleted.`, undo ? { undo: () => api.restoreQso(undo).then((x) => { refresh(); go(qsoUrl(x.id, list)); return `The QSO with ${q.call} is back.`; }) } : {});
        go(`/logbook${list ? `?${list}` : ''}`);
      } else { setMsg('Marked busted.'); onChanged(); }
    } catch (e) { setMsg((e as Error).message); }
  }
  async function unbust() {
    if (!(await confirmAsk({ title: `Undo busted for ${q.call}?`, body: 'It counts again, goes back to QRZ, and is sent to LoTW if it never was.', action: 'Undo busted' }))) return;
    try { await api.unbustQso(q.id); setMsg('Not busted any more.'); refresh(); onChanged(); } catch (e) { setMsg((e as Error).message); }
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
  const cl = clublogText(q), hq = hamqthChip(q), wl = wrlChip(q);
  const mine: Row[] = [
    ['Profile', st ? <>{st.name} · {st.grid}{st.archive && <> <span className="ss-tag">Archive</span></>}</> : q.station],
    ['Rig', v('MY_RIG') || st?.rig || ''],
    ['Antenna', v('MY_ANTENNA') || st?.antenna || ''],
    ['Power', pwr ? `${Math.round(Number(pwr))} W` : '', true],
    ['Operator', v('OPERATOR', 'STATION_CALLSIGN') || st?.callsign || '', true],
    ['My grid', myGrid, true],
    ['Logged via', source(q.source)],
    ['QRZ logbook', z ? <span title={z.title}>{z.label}{q.qrz?.status === 'error' && q.qrz.error ? `: ${q.qrz.error}` : ''}</span> : q.qrz?.linked === false ? 'This profile has no QRZ logbook' : ''],
    ['QRZ log id', q.qrz?.logid ?? '', true],
    ['Club Log', cl ? <span title={cl.title}>{cl.label}</span> : ''],
    ['Club Log QSO id', q.clublog?.qsoid ?? '', true],
    ['HamQTH', hq ? <span title={hq.title}>{hq.label}{q.hamqth?.status === 'error' && q.hamqth.error ? `: ${q.hamqth.error.replace(/^Not sent: /, '')}` : ''}</span> : ''],
    ['World Radio League', wl ? <span title={wl.title}>{wl.label}{q.wrl?.status === 'error' && q.wrl.error ? `: ${q.wrl.error.replace(/^Not sent: /, '')}` : ''}</span> : ''],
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
          {sub && <div style={{ fontSize: 15, color: 'var(--ink-2)', marginTop: 6 }}>{sub}</div>}
        </div>
        <div style={{ display: 'flex', gap: 6, paddingBottom: 4, flexWrap: 'wrap' }}>
          <span className={l.cls}>{l.label}{q.lotw.confirmed ? ' · LoTW' : ''}</span>
          {z && <span className={z.cls} title={z.title}>QRZ · {z.label}</span>}
          {st?.archive && <span className="ss-tag">Archive station</span>}
          {f.CONTEST_ID && <span className="ss-tag ss-info">{f.CONTEST_ID}</span>}
        </div>
        <div style={{ flex: 1 }} />
        {busted && <button className="ss-btn" type="button" onClick={() => void unbust()}>Undo busted</button>}
        {!busted && <button className="ss-btn" type="button" onClick={() => setEditing(!editing)}>{editing ? 'Close' : 'Edit'}</button>}
        {!busted && <button className="ss-btn" type="button" onClick={() => void remove()}>{sent ? 'Mark busted' : 'Delete'}</button>}
        <Link className="ss-btn" to={`/logbook${list ? `?${list}` : ''}`}>Back to logbook</Link>
      </header>
      {msg && <div className="ss-well" role="status" style={{ padding: '8px 12px', fontSize: 13 }}>{msg}</div>}
      {busted && <div className="ss-well" role="status" style={{ padding: '8px 12px', fontSize: 13, color: 'var(--warn-ink)' }}>
        This QSO is marked busted. {sent ? 'It stays in LoTW as it was sent, but it' : 'It'} no longer counts for awards and is off QRZ.
        {f.APP_W1GIV_CORRECTED_BY && <> The corrected contact is <Link to={`/qso/${f.APP_W1GIV_CORRECTED_BY}`}>QSO {f.APP_W1GIV_CORRECTED_BY}</Link>.</>}</div>}
      {editing && <EditQso q={q} archive={st?.archive} onCancel={() => setEditing(false)} onDone={(r) => {
        setEditing(false); refresh();
        if (r.busted) { setMsg('LoTW already has the old version, so the corrected contact was added as a new QSO and this one is marked busted.'); go(qsoUrl(r.id, list)); }
        else { setMsg('Saved.'); onChanged(); }
      }} />}

      <div className="qd-g3" style={{ display: 'grid', gridTemplateColumns: 'repeat(3,minmax(0,1fr))', gap: 16 }}>
        <section className="ss-panel" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12, minWidth: 0 }}>
          <h2>Contact</h2>
          <Kv rows={contact} />
        </section>
        <section className="ss-panel" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12, minWidth: 0 }}>
          <h2>My station</h2>
          <Kv rows={mine} />
        </section>
        <section className="ss-panel" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12, minWidth: 0 }}>
          <h2>Confirmations</h2>
          <div style={{ display: 'grid', gridTemplateColumns: '44px 1fr', gap: '6px 10px', fontSize: 13, background: 'var(--sunken)', borderRadius: 'var(--radius-lg)', padding: '10px 12px' }}>
            <b style={{ fontWeight: 600 }}>LoTW</b><span>{lotwOutlook(q, st)}</span>
            {qrzOutlook(q) && <><b style={{ fontWeight: 600 }}>QRZ</b><span>{qrzOutlook(q)}</span></>}
          </div>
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
        <details className="ss-panel" aria-label="All fields" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12, minWidth: 0 }}>
          <summary style={{ cursor: 'pointer', display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}><h2 style={{ display: 'inline' }}>{rest.length ? `${rest.length} more ADIF ${rest.length === 1 ? 'field' : 'fields'}` : `All fields (${Object.keys(f).length})`}</h2><div style={{ flex: 1 }} /><span style={{ fontSize: 12, color: 'var(--muted)' }}>Show the raw record, station defaults included</span></summary>
          {rest.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>Every field is shown above.</div> : (
            <dl className="ss-kv qd-kv" style={{ gridTemplateColumns: 'minmax(120px,max-content) minmax(0,1fr)' }}>
              {rest.flatMap((k) => [
                <dt key={k} className="m" style={{ fontSize: 12 }}>{k}</dt>,
                <dd key={`${k}=`} className="m" style={{ fontSize: 12, minWidth: 0, overflowWrap: 'anywhere' }}>{f[k]}</dd>,
              ])}
            </dl>
          )}
        </details>

        <div style={{ display: 'flex', flexDirection: 'column', gap: 16, minWidth: 0 }}>
          <LookupCard call={q.call} state={lk} />
          <PaperCard qsoId={q.id} />
          <section className="ss-panel" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 8 }}>
            <h2>Notes</h2>
            {notes.length ? notes.map((t, i) => <p key={i} style={{ margin: 0, fontSize: 13, color: 'var(--ink-2)', lineHeight: 1.5 }}>{t}</p>)
              : <p style={{ margin: 0, fontSize: 13, color: 'var(--muted)' }}>No comment or notes on this contact.</p>}
          </section>
          <section className="ss-panel" aria-label={`Other contacts with ${q.call}`} style={{ overflow: 'hidden' }}>
            <div style={{ padding: '14px 16px 6px', display: 'flex', gap: 8, alignItems: 'center' }}><h2 style={{ flex: 1 }}>Other contacts with {q.call}</h2><Link to={`/logbook?q=${encodeURIComponent(q.call)}`} style={{ fontSize: 12 }}>Open in logbook</Link></div>
            {others.error ? <Failed error={others.error} retry={others.reload} /> : !others.data ? <Loading /> : otherRows.length === 0 ? (
              <div style={{ padding: '6px 16px 16px', fontSize: 13, color: 'var(--muted)' }}>This is the only contact with {q.call}.</div>
            ) : (
              <table className="ss-table">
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
        @media (max-width: 520px) { .qd-kv { grid-template-columns: minmax(0,1fr) !important; gap: 2px 0 !important; } .qd-kv > dd { margin-bottom: 8px; } }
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
    <section className="ss-panel" aria-label={`Lookup for ${call}`} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 10, minWidth: 0 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}><h2>Lookup</h2><div style={{ flex: 1 }} />
        {l?.homeCall && <span className="m" style={{ fontSize: 12, color: 'var(--muted)' }}>as {l.homeCall}</span>}</div>
      {state.error ? <Failed error={state.error} retry={state.reload} /> : !l ? <Loading /> : (
        <>
          {!l.found && <div style={{ fontSize: 13, color: 'var(--muted)' }}>No license record found for {l.homeCall ?? call}.{rows.length ? ' Country from the callsign prefix.' : ''}</div>}
          {rows.length > 0 && (
            <dl className="ss-kv" style={{ gridTemplateColumns: 'minmax(96px,max-content) minmax(0,1fr)' }}>
              {rows.flatMap((r) => [
                <dt key={r.k}>{r.k}</dt>,
                <dd key={`${r.k}=`} style={{ minWidth: 0, overflowWrap: 'anywhere' }}>
                  {r.v}
                  <span style={{ display: 'block', fontSize: 11, color: 'var(--muted)' }}>{r.src}{r.note ? ` · ${r.note}` : ''}</span>
                </dd>,
              ])}
            </dl>
          )}
          {qslLine(l.qsl) && <div style={{ fontSize: 13 }}><span style={{ color: 'var(--muted)' }}>QSL: </span>{qslLine(l.qsl)}</div>}
          {l.address && l.address.lines.length > 0 && (
            <div style={{ fontSize: 13, lineHeight: 1.45 }}>
              <div className="ss-label" style={{ marginBottom: 2 }}>Mailing address</div>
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
    <section className="ss-panel" aria-label="Paper card" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}><h2>Paper card</h2><div style={{ flex: 1 }} /><Link to="/qsl" style={{ fontSize: 12 }}>QSL Cards</Link></div>
      {st.error ? <Failed error={st.error} retry={st.reload} /> : !st.data ? <Loading /> : !c ? (
        <>
          <div style={{ fontSize: 13, color: 'var(--muted)' }}>No card sent or received for this contact.</div>
          {warnings.length > 0 && <ul style={{ margin: 0, paddingLeft: 18, fontSize: 12, color: 'var(--warn-ink)' }}>{warnings.map((w) => <li key={w}>{w}</li>)}</ul>}
          <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
            <button className="ss-btn" type="button" onClick={() => { void (warnings.length ? confirmAsk({ title: 'Queue a card anyway?', body: warnings.join(' '), action: 'Queue it' }) : Promise.resolve(true)).then((yes) => { if (yes) act(qslApi.queue({ qsoId })); }); }}>Queue a card</button>
            <button className="ss-btn" type="button" onClick={() => act(qslApi.received(qsoId))}>Their card arrived</button>
          </div>
        </>
      ) : (
        <>
          <div style={{ display: 'grid', gridTemplateColumns: '90px 1fr', gap: '6px 12px', fontSize: 13 }}>
            <span style={{ color: 'var(--muted)' }}>Route</span><span>{ROUTE[c.route]}{c.via ? ` via ${c.via}` : ''}</span>
            <span style={{ color: 'var(--muted)' }}>Sent</span><span>{c.sentAt ? `${c.sentAt.slice(0, 10)}${c.postageCents ? ` · ${dollars(c.postageCents)}` : ''}` : c.queuedAt ? 'Queued to send' : 'Not sending'}</span>
            <span style={{ color: 'var(--muted)' }}>Received</span><span>{c.rcvdAt ? c.rcvdAt.slice(0, 10) : c.sentAt && c.sentAt.slice(0, 10) > new Date().toISOString().slice(0, 10) ? `Mailed on ${c.sentAt.slice(0, 10)}` : c.waitingDays !== null ? `Waiting ${c.waitingDays} days` : 'No'}</span>
          </div>
          {c.scans.length > 0 && <a href={qslApi.scanUrl(c.scans[0]!)} target="_blank" rel="noreferrer"><img src={qslApi.scanUrl(c.scans[0]!)} alt={`QSL card from ${c.qso.call}`} style={{ width: '100%', borderRadius: 'var(--radius-md)', border: '1px solid var(--line)' }} /></a>}
          <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
            {!c.sentAt && c.queuedAt && <button className="ss-btn" type="button" onClick={() => act(qslApi.update(c.id, { sent: {} }))}>Mark mailed</button>}
            {!c.rcvdAt && <button className="ss-btn" type="button" onClick={() => act(qslApi.update(c.id, { rcvd: {} }))}>Their card arrived</button>}
          </div>
        </>
      )}
      {err && <div role="status" style={{ fontSize: 12, color: 'var(--warn-ink)' }}>{err}</div>}
    </section>
  );
}
