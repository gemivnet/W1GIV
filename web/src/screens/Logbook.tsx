// Logbook: every QSO from every station, live from /api/qsos. Archive stations show dimmed and read-only.
// LoTW and QRZ Logbook state side by side (QRZ only for stations with a QRZ logbook; it never counts for awards).
import { useEffect, useRef, useState } from 'react';
import { api, useLoad, type Qso } from '../api';
import { useApp } from '../app';
import { useRouter } from '../router';
import { Icon } from '../components/Icon';
import { Failed, Loading, PageHeader, Seg, useNarrow } from '../components/ui';
import { band, date, lotw, mode, n, rst, utc } from '../format';
import { download, toAdif } from '../adif';
import { CallLink } from '../components/CallLink';
import { gridPath } from '../geo';
import { qrzApi, qrzChip } from '../api/qrz';

const PAGE = 50;
const QRZ_F: { value: string; label: string }[] = [
  { value: '', label: 'QRZ: Any' }, { value: 'confirmed', label: 'QRZ confirmed' }, { value: 'uploaded', label: 'QRZ uploaded' },
  { value: 'new', label: 'QRZ to upload' }, { value: 'error', label: 'QRZ error' }, { value: 'skip', label: 'QRZ skipped' },
];
type View = 'all' | 'month' | 'unconfirmed' | 'upload';
const VIEWS: { value: View; label: string }[] = [
  { value: 'all', label: 'All' }, { value: 'month', label: 'This month' }, { value: 'unconfirmed', label: 'Unconfirmed' }, { value: 'upload', label: 'To upload' },
];

export default function Logbook() {
  const { stations, status, refresh } = useApp();
  const { go } = useRouter();
  const [view, setView] = useState<View>('all');
  const [station, setStation] = useState('');
  const [bandF, setBand] = useState('');
  const [modeF, setMode] = useState('');
  const [confirmed, setConfirmed] = useState('');
  const [qrzF, setQrzF] = useState('');
  const [archive, setArchive] = useState(true);
  const [text, setText] = useState('');
  const [q, setQ] = useState('');
  const [page, setPage] = useState(0);
  const [sel, setSel] = useState<Set<number>>(new Set());
  const [busy, setBusy] = useState('');
  const [note, setNote] = useState('');
  const file = useRef<HTMLInputElement>(null);
  const narrow = useNarrow();

  useEffect(() => { const t = setTimeout(() => setQ(text), 250); return () => clearTimeout(t); }, [text]);
  useEffect(() => { setPage(0); setSel(new Set()); }, [view, station, bandF, modeF, confirmed, qrzF, archive, q]);

  const facets = useLoad(() => api.facets());
  const qrzState = useLoad(() => qrzApi.state().catch(() => null));
  const monthStart = new Date(); monthStart.setUTCDate(1); monthStart.setUTCHours(0, 0, 0, 0);
  const params = {
    station, band: bandF, mode: modeF, q,
    confirmed: view === 'unconfirmed' ? false : confirmed === '' ? undefined : confirmed === 'yes',
    lotw: view === 'upload' ? 'new' : undefined,
    qrz: qrzF || undefined,
    since: view === 'month' ? monthStart.toISOString() : undefined,
    archive: archive ? undefined : false,
    limit: PAGE, offset: page * PAGE,
  };
  const list = useLoad(() => api.qsos(params), [JSON.stringify(params)]);
  const archived = new Set(stations.filter((s) => s.archive).map((s) => s.id));
  const stName = (id: string) => stations.find((s) => s.id === id);
  const total = status?.stations.reduce((a, s) => a + s.total, 0);

  const rows = list.data?.rows ?? [];
  // who each call is (name and place, from the server's lookup cache; asked again while some are still being looked up)
  const callsKey = [...new Set(rows.map((r) => r.call))].join(',');
  const who = useLoad(() => (callsKey ? fetch(`/api/who?calls=${encodeURIComponent(callsKey)}`).then((x) => x.json() as Promise<Record<string, { name: string; place: string }>>) : Promise.resolve({} as Record<string, { name: string; place: string }>)), [callsKey]);
  const whoCount = Object.keys(who.data ?? {}).length;
  useEffect(() => { if (!callsKey || whoCount >= new Set(rows.map((r) => r.call)).size) return; const t = setTimeout(who.reload, 5000); return () => clearTimeout(t); }, [callsKey, whoCount]);
  // Phone: drop the low-value columns so the LoTW chip stays in view. Power only when this page has any.
  const wide = !narrow;
  const showPwr = wide && rows.some((r) => r.fields.TX_PWR);
  // QRZ beside LoTW once any profile has a QRZ logbook
  const qrzOn = !!qrzState.data?.stations.some((s) => s.linked) || rows.some((r) => r.qrz?.linked);
  const allOn = rows.length > 0 && rows.every((r) => sel.has(r.id));
  const toggle = (id: number) => setSel((s) => { const x = new Set(s); if (x.has(id)) x.delete(id); else x.add(id); return x; });

  async function pull() {
    setBusy('pull'); setNote('');
    try { await api.sync(false); setNote('LoTW pull finished.'); list.reload(); refresh(); }
    catch (e) { setNote(`LoTW pull failed: ${(e as Error).message}`); }
    finally { setBusy(''); }
  }
  async function importFile(f: File) {
    setBusy('import'); setNote('');
    try {
      const r = await api.importAdif(await f.text());
      setNote(`${f.name}: ${r.added} added, ${r.merged} already in the log${r.skipped ? `, ${r.skipped} unusable` : ''}.`);
      list.reload(); refresh();
    } catch (e) {
      const body = (e as { body?: { refused?: { reason: string }[] } }).body;
      setNote(`${f.name}: ${(e as Error).message}${body?.refused ? ` (${body.refused.length} records refused, e.g. ${body.refused[0]!.reason})` : ''}`);
    } finally { setBusy(''); if (file.current) file.current.value = ''; }
  }
  function exportSelected() {
    const recs = rows.filter((r) => sel.has(r.id)).map((r) => r.fields);
    download(`w1giv-${recs.length}-qsos.adi`, toAdif(recs));
  }

  return (
    <>
      <PageHeader title="Logbook" sub={total !== undefined ? `${n(total)} contacts · ${stations.length} station profiles` : undefined}>
        <label style={{ position: 'relative', display: 'flex', alignItems: 'center' }}>
          <span style={{ position: 'absolute', left: 10, display: 'flex' }}><Icon name="search" size={14} color="var(--muted)" width={2} /></span>
          <input aria-label="Search log" placeholder="Call, grid, name, note" value={text} onChange={(e) => setText(e.target.value)}
            style={{ height: 32, width: 240, border: '1px solid var(--field)', borderRadius: 8, padding: '0 10px 0 30px', font: 'inherit', fontSize: 13 }} />
        </label>
        <input ref={file} type="file" accept=".adi,.adif,.txt" hidden onChange={(e) => e.target.files?.[0] && importFile(e.target.files[0])} />
        <button className="btn" disabled={!!busy} onClick={() => file.current?.click()}>{busy === 'import' ? 'Importing…' : 'Import ADIF'}</button>
        <button className="btn" disabled={!!busy} onClick={pull}>{busy === 'pull' ? 'Pulling…' : 'Pull from LoTW'}</button>
      </PageHeader>

      {note && <div className="soft" role="status" style={{ padding: '8px 12px', fontSize: 13 }}>{note}</div>}

      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
        <Seg label="Saved views" value={view} options={VIEWS} onChange={setView} />
        <div style={{ width: 1, height: 20, background: 'var(--line)', margin: '0 4px' }} />
        <select className="flt" aria-label="Station" value={station} onChange={(e) => setStation(e.target.value)}>
          <option value="">Station: All</option>
          {stations.map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}
        </select>
        <select className="flt" aria-label="Band" value={bandF} onChange={(e) => setBand(e.target.value)}>
          <option value="">Band: All</option>
          {facets.data?.bands.map((b) => <option key={b} value={b}>{band(b)}</option>)}
        </select>
        <select className="flt" aria-label="Mode" value={modeF} onChange={(e) => setMode(e.target.value)}>
          <option value="">Mode: All</option>
          {facets.data?.modes.map((m) => <option key={m} value={m}>{m}</option>)}
        </select>
        <select className="flt" aria-label="Confirmed" value={confirmed} onChange={(e) => setConfirmed(e.target.value)} disabled={view === 'unconfirmed'}>
          <option value="">Confirmed: Any</option><option value="yes">Confirmed</option><option value="no">Not confirmed</option>
        </select>
        {qrzOn && <select className="flt" aria-label="QRZ logbook" value={qrzF} onChange={(e) => setQrzF(e.target.value)}>
          {QRZ_F.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
        </select>}
        <div style={{ flex: 1 }} />
        <label style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--ink2)' }}>
          <input type="checkbox" checked={archive} onChange={(e) => setArchive(e.target.checked)} />Show archive stations
        </label>
      </div>

      {sel.size > 0 && (
        <div style={{ display: 'flex', alignItems: 'center', gap: 12, background: 'var(--ink)', color: '#fff', borderRadius: 10, padding: '8px 10px 8px 14px', fontSize: 13, flexWrap: 'wrap' }}>
          <span style={{ fontWeight: 600 }}>{sel.size} selected</span>
          <div style={{ flex: 1 }} />
          <button className="btn" style={{ background: 'var(--ink2)', borderColor: 'var(--ink2)', color: '#fff', height: 28 }} onClick={() => setSel(new Set())}>Clear</button>
          <button className="btn" style={{ background: 'var(--ink2)', borderColor: 'var(--ink2)', color: '#fff', height: 28 }} onClick={exportSelected}>Export ADIF</button>
        </div>
      )}

      <section className="card" aria-label="Contacts" style={{ overflow: 'hidden' }}>
        {list.error ? <Failed error={list.error} retry={list.reload} /> : !list.data ? <Loading /> : rows.length === 0 ? (
          <div className="empty">No contacts match.</div>
        ) : (
          <div style={{ overflowX: 'auto' }}>
            <style>{'@media (max-width: 820px) { .lb-t th, .lb-t td { padding: 8px 6px; } }'}</style>
            <table className="lb-t">
              <thead><tr>
                <th style={{ width: 20 }}><input type="checkbox" aria-label="Select all on this page" checked={allOn} onChange={() => setSel(allOn ? new Set() : new Set(rows.map((r) => r.id)))} /></th>
                <th>Date</th>{wide && <th>UTC</th>}<th>Call</th>{wide && <><th style={{ width: '10%' }}>Name</th><th style={{ width: '20%' }}>Location</th><th style={{ textAlign: 'right' }}>Distance</th></>}{wide ? <><th>Band</th><th>Mode</th><th>RST</th><th>Rig</th><th>Antenna</th></> : <th>Band</th>}{showPwr && <th>Power</th>}{wide && <th>Station</th>}<th>{!wide && qrzOn ? 'LoTW · QRZ' : 'LoTW'}</th>{wide && qrzOn && <th>QRZ</th>}
              </tr></thead>
              <tbody>
                {rows.map((r: Qso) => {
                  const old = archived.has(r.station);
                  const dim = old ? 'var(--muted)' : undefined;
                  const l = lotw(r);
                  const z = qrzOn ? qrzChip(r) : null;
                  const st = stName(r.station);
                  return (
                    <tr key={r.id} className="click" style={{ background: sel.has(r.id) ? '#F3F8FE' : old ? '#FAFAFB' : undefined }} onClick={() => go(`/qso/${r.id}`)}>
                      <td onClick={(e) => e.stopPropagation()}><input type="checkbox" aria-label={`Select ${r.call}`} checked={sel.has(r.id)} onChange={() => toggle(r.id)} /></td>
                      <td className="m" style={{ color: dim }}>{wide ? date(r.time) : shortDate(r.time)}</td>
                      {wide && <td className="m" style={{ color: dim }}>{utc(r.time)}</td>}
                      <td className="m" style={{ fontWeight: 600 }}><CallLink call={r.call} style={{ color: 'var(--ink)' }} /></td>
                      {wide && <>
                        <td style={{ fontSize: 12, color: 'var(--ink2)', whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis', maxWidth: 0 }}>{who.data?.[r.call]?.name ?? ''}</td>
                        <td style={{ fontSize: 12, color: 'var(--ink2)', whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis', maxWidth: 0 }} title={who.data?.[r.call]?.place}>{who.data?.[r.call]?.place ?? ''}</td>
                        <td className="m" style={{ fontSize: 12, color: dim, whiteSpace: 'nowrap', textAlign: 'right' }} title={r.fields.GRIDSQUARE}>{gridPath(stName(r.station)?.grid, r.fields.GRIDSQUARE)}</td>
                      </>}
                      {wide ? <><td>{band(r.band)}</td><td>{mode(r)}</td></> : <td>{band(r.band)} {mode(r)}</td>}
                      {wide && <><td className="m">{rst(r)}</td>
                      <td style={{ color: dim }}>{r.fields.MY_RIG ?? ''}</td>
                      <td style={{ color: dim }}>{r.fields.MY_ANTENNA ?? ''}</td></>}
                      {showPwr && <td className="m" style={{ color: dim }}>{r.fields.TX_PWR ? `${Math.round(Number(r.fields.TX_PWR))} W` : ''}</td>}
                      {wide && <td><span className={old ? 'chip' : 'chip info'}>{st ? `${st.grid}${old ? ' · archive' : ''}` : r.station}</span></td>}
                      {wide ? <td><span className={l.cls}>{l.label}</span></td> : (
                        // phone: the LoTW chip, with a small QRZ chip under it (its colour is the state; hover or long-press for words)
                        <td><span style={{ display: 'inline-flex', flexDirection: 'column', alignItems: 'flex-start', gap: 3 }}>
                          <span className={l.cls}>{l.label}</span>
                          {z && <span className={z.cls} title={z.title} aria-label={`QRZ: ${z.label}`} style={{ height: 18, fontSize: 11, padding: '0 6px' }}>{z.short}{z.label === 'Confirmed' ? ' ✓' : z.label === 'Error' ? ' !' : ''}</span>}
                        </span></td>
                      )}
                      {wide && qrzOn && <td>{z && <span className={z.cls} title={z.title}>{z.label}</span>}</td>}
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
            <span>Archive rows are history: nothing new is logged or uploaded there.</span>
            <button className="btn" style={{ height: 28 }} disabled={page === 0} onClick={() => setPage(page - 1)}>Previous</button>
            <button className="btn" style={{ height: 28 }} disabled={(page + 1) * PAGE >= list.data.total} onClick={() => setPage(page + 1)}>Next</button>
          </div>
        )}
      </section>
    </>
  );
}

const MON = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
/** Phone date: "Dec 8" this year, "Jun 22 '24" before, never an ambiguous 24-06-22. */
function shortDate(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso.slice(0, 10);
  const md = `${MON[d.getUTCMonth()]} ${d.getUTCDate()}`;
  return d.getUTCFullYear() === new Date().getUTCFullYear() ? md : `${md} '${String(d.getUTCFullYear()).slice(2)}`;
}
