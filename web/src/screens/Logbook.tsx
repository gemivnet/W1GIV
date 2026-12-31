// Logbook: every QSO from every station, live from /api/qsos. Archive stations show dimmed and read-only.
// LoTW, QRZ Logbook, Club Log, HamQTH and World Radio League state side by side (QRZ only for stations with a QRZ logbook; Club Log and HamQTH never count for awards). The
// status card (server, LoTW, QRZ, Club Log, HamQTH, World Radio League, feeds) sits under the header; the header's buttons push the log out.
import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import { api, useLoad, type ApiError, type Qso } from '../api';
import { useApp } from '../app';
import { useQueryState, useRouter } from '../router';
import { Icon } from '../components/Icon';
import { confirmAsk, Failed, Loading, PageHeader, say, Seg, useNarrow } from '../components/ui';
import { date, lotw, mode, n, rst, utc } from '../format';
import { CallLink } from '../components/CallLink';
import { Link } from '../router';
import { gridPath } from '../geo';
import { qrzApi, qrzChip, runLine } from '../api/qrz';
import { clublogApi, clublogChip, clublogLine } from '../api/clublog';
import { hamqthApi, hamqthChip, hamqthLine } from '../api/hamqth';
import { wrlApi, wrlChip, wrlLine } from '../api/wrl';
import { StatusCard } from '../components/StatusCard';
import { StatusIcon, StatusKey } from '../components/StatusIcon';
import { download } from '../adif';
import { AddQso } from '../components/log/AddQso';
import { Imports } from '../components/log/Imports';
import { bandName as band, listParams, listSearch, qsoUrl } from '../components/log/list';
import { syncLine } from '../status';

const PAGE = 50;

/** A sync the server goes on with after answering: look every 3 s (10 minutes at most), then its last run. */
async function whenDone<R>(state: () => Promise<{ running: boolean; lastRun: R | null }>, tick: () => void): Promise<R | null> {
  for (let i = 0; i < 200; i++) {
    await new Promise((ok) => setTimeout(ok, 3000));
    const s = await state().catch(() => null);
    tick();
    if (s && !s.running) return s.lastRun;
  }
  return null;
}
const QRZ_F: { value: string; label: string }[] = [
  { value: '', label: 'QRZ: Any' }, { value: 'confirmed', label: 'QRZ confirmed' }, { value: 'uploaded', label: 'QRZ uploaded' },
  { value: 'new', label: 'QRZ to upload' }, { value: 'error', label: 'QRZ error' }, { value: 'skip', label: 'QRZ skipped' },
];
const CL_F: { value: string; label: string }[] = [
  { value: '', label: 'Club Log: Any' }, { value: 'matched', label: 'Club Log matched' }, { value: 'unmatched', label: 'Club Log, no match yet' }, { value: 'error', label: 'Not on Club Log' },
];
const HQ_F: { value: string; label: string }[] = [
  { value: '', label: 'HamQTH: Any' }, { value: 'matched', label: 'HamQTH matched' }, { value: 'unmatched', label: 'HamQTH, no match' }, { value: 'error', label: 'Not on HamQTH' },
];
const WRL_F: { value: string; label: string }[] = [
  { value: '', label: 'WRL: Any' }, { value: 'uploaded', label: 'On World Radio League' }, { value: 'error', label: 'Not on World Radio League' },
];
type View = 'all' | 'month' | 'unconfirmed' | 'upload';
const VIEWS: { value: View; label: string }[] = [
  { value: 'all', label: 'All' }, { value: 'month', label: 'This month' }, { value: 'unconfirmed', label: 'Unconfirmed' }, { value: 'upload', label: 'To upload' },
];

export default function Logbook() {
  const { stations, status, refresh } = useApp();
  const { go, path: here } = useRouter();
  // Every filter lives in the URL, so Back, a reload and a link bring the same list back
  const [view, setViewQ] = useQueryState('view', 'all');
  const [station, setStationQ] = useQueryState('station', '');
  const [bandF, setBandQ] = useQueryState('band', '');
  const [modeF, setModeQ] = useQueryState('mode', '');
  const [confirmed, setConfirmedQ] = useQueryState('confirmed', '');
  const [qrzF, setQrzQ] = useQueryState('qrz', '');
  const [clF, setClQ] = useQueryState('clublog', '');
  const [hqF, setHqQ] = useQueryState('hamqth', '');
  const [wrlF, setWrlQ] = useQueryState('wrl', '');
  const [archiveF, setArchiveQ] = useQueryState('archive', '1');
  const [q, setQQ] = useQueryState('q', '');
  const [pageQ, setPageQ] = useQueryState('page', '1');
  const [undoQ, setUndo] = useQueryState('undo', '');
  const [add, setAdd] = useQueryState('add', '');
  const undo = Number(undoQ) || 0;
  const archive = archiveF !== '0';
  const page = Math.max(0, Math.floor(Number(pageQ) || 1) - 1);
  const [text, setText] = useState(q);
  const [sel, setSel] = useState<Set<number>>(new Set());
  const [busy, setBusy] = useState('');
  const [note, setNote] = useState('');
  const [stamp, setStamp] = useState(0);
  const file = useRef<HTMLInputElement>(null);
  const narrow = useNarrow();

  /** A changed filter starts at the first page with nothing selected. */
  const filter = (set: (v: string) => void) => (v: string) => { set(v); setPageQ('1'); setSel(new Set()); };
  const setPage = (p: number) => { setPageQ(String(p + 1)); scrollTo(0, 0); };
  // the search box follows the URL (a link, Back), and the URL follows the box a moment after typing stops
  const pushed = useRef(q);
  useEffect(() => { if (q !== pushed.current) { pushed.current = q; setText(q); } }, [q]);
  useEffect(() => {
    if (text === pushed.current) return;
    const t = setTimeout(() => { pushed.current = text; filter(setQQ)(text); }, 250);
    return () => clearTimeout(t);
  }, [text]);

  const facets = useLoad(() => api.facets());
  const qrzState = useLoad(() => qrzApi.state().catch(() => null));
  const clState = useLoad(() => clublogApi.state().catch(() => null));
  const hqState = useLoad(() => hamqthApi.state().catch(() => null));
  const wrlState = useLoad(() => wrlApi.state().catch(() => null));
  const [cardStamp, setCardStamp] = useState(0);
  const search = listSearch(here.split('?')[1] ?? '');
  const params = { ...listParams(search), limit: PAGE, offset: page * PAGE };
  const list = useLoad(() => api.qsos(params), [JSON.stringify(params)]);
  // QSOs WSJT-X logged that the server holds for review (Digital page)
  const held = useLoad(() => api.heldCount(), []);
  const archived = new Set(stations.filter((s) => s.archive).map((s) => s.id));
  const stName = (id: string) => stations.find((s) => s.id === id);
  const total = status?.stations.reduce((a, s) => a + s.total, 0);

  const rows = list.data?.rows ?? [];
  // who each call is: the QSO's own NAME and QTH first; else the lookup (today's holder of the call), asked only for
  // contacts on live stations (an archive's old calls may have changed hands, and each lookup costs a QRZ query)
  const callsKey = [...new Set(rows.filter((r) => !archived.has(r.station) && !r.fields.NAME && !r.fields.QTH).map((r) => r.call))].join(',');
  const who = useLoad(() => (callsKey ? fetch(`/api/who?calls=${encodeURIComponent(callsKey)}`).then((x) => x.json() as Promise<Record<string, { name: string; place: string }>>) : Promise.resolve({} as Record<string, { name: string; place: string }>)), [callsKey]);
  const whoCount = Object.keys(who.data ?? {}).length;
  // the server answers at once for every call it has looked up before; a new one takes it a moment, or has no name at all
  const whoTries = useRef({ key: '', n: 0 });
  useEffect(() => {
    if (whoTries.current.key !== callsKey) whoTries.current = { key: callsKey, n: 0 };
    if (!callsKey || who.loading || whoCount >= callsKey.split(',').length || whoTries.current.n >= 5) return;
    const t = setTimeout(() => { whoTries.current.n++; who.reload(); }, 1500 * 2 ** whoTries.current.n);
    return () => clearTimeout(t);
  }, [callsKey, who.data, who.loading]);
  const whoOf = (r: Qso): { text: string; title: string; holder: boolean } => {
    const own = [r.fields.NAME, r.fields.QTH].filter(Boolean).join(' · ');
    if (own) return { text: own, title: 'From the QSO', holder: false };
    const w = who.data?.[r.call];
    const text = [w?.name, w?.place].filter(Boolean).join(' · ');
    return { text, title: text ? 'Current holder of the call, from the lookup' : '', holder: true };
  };
  // Phone: drop the low-value columns so the LoTW chip stays in view. Power only when this page has any; rig and
  // antenna only when they differ on this page (one value everywhere says nothing per row).
  const wide = !narrow;
  const showPwr = wide && rows.some((r) => r.fields.TX_PWR);
  const varies = (k: string) => new Set(rows.map((r) => r.fields[k] ?? '')).size > 1;
  // one live station: every other row is an archive's, and says so on its own
  const showStation = wide && stations.filter((s) => !s.archive).length > 1 && new Set(rows.map((r) => r.station)).size > 1;
  const showRig = wide && varies('MY_RIG'), showAnt = wide && varies('MY_ANTENNA');
  const lastUp = status?.lastUpload;
  // QRZ beside LoTW once any profile has a QRZ logbook
  const qrzOn = !!qrzState.data?.stations.some((s) => s.linked) || rows.some((r) => r.qrz?.linked);
  // Club Log beside them once it is linked (a match is shown, never counted)
  const clOn = !!clState.data?.linked || rows.some((r) => r.clublog?.linked);
  const hqOn = !!hqState.data?.linked || rows.some((r) => r.hamqth?.linked);
  const wrlOn = !!wrlState.data?.linked || rows.some((r) => r.wrl?.linked);
  const waiting = status?.stations.reduce((a, s) => a + s.to_upload, 0) ?? 0;
  const matches = list.data?.total ?? 0;
  const open = (id: number) => go(qsoUrl(id, search));
  const reload = () => { list.reload(); refresh(); setCardStamp((x) => x + 1); };
  const allOn = rows.length > 0 && rows.every((r) => sel.has(r.id));
  const toggle = (id: number) => setSel((s) => { const x = new Set(s); if (x.has(id)) x.delete(id); else x.add(id); return x; });

  async function pull() {
    setBusy('pull'); setNote('');
    try { await api.sync(false); say('LoTW pull finished.', { tone: 'ok' }); reload(); }
    catch (e) { setNote(`LoTW pull failed: ${(e as Error).message}`); }
    finally { setBusy(''); }
  }
  async function importFile(f: File) {
    setBusy('import'); setNote('');
    try {
      const r = await api.importAdif(f);
      setNote(r.heldCount ? `${n(r.heldCount)} QSO${r.heldCount === 1 ? ' is' : 's are'} in the log but will not go to LoTW: ${r.held!.slice(0, 3).map((h) => `${h.call}: ${h.why}`).join(' ')}${r.heldCount > 3 ? ` And ${n(r.heldCount - 3)} more.` : ''}` : r.records ? '' : `${f.name} has no QSOs in it. Is it an ADIF file?`);
      setStamp((x) => x + 1); reload();
    } catch (e) {
      const body = (e as { body?: { refused?: { reason: string }[] } }).body;
      setNote(`${f.name}: ${(e as Error).message}${body?.refused ? ` (${body.refused.length} records refused, e.g. ${body.refused[0]!.reason})` : ''}`);
    } finally { setBusy(''); if (file.current) file.current.value = ''; }
  }
  async function upload() {
    if (!(await confirmAsk({ title: `Send ${n(waiting)} QSO${waiting === 1 ? '' : 's'} to LoTW now?`, body: 'LoTW keeps what it is sent for good.', action: 'Upload' }))) return;
    setBusy('upload'); say('Uploading to LoTW. It takes about a minute.');
    try {
      const r = await api.sync(true);
      say(syncLine(r), { tone: r.ok ? 'ok' : 'warn' });
    } catch (e) {
      // a proxy in front gives up long before LoTW answers; the server carries on
      setNote([502, 504, 524].includes((e as ApiError).status) ? 'Still uploading on the server. Reload in a minute to see the result.' : `LoTW upload failed: ${(e as Error).message}`);
    } finally { setBusy(''); reload(); }
  }
  async function syncQrz() {
    setBusy('qrz'); setNote('');
    try {
      const r = (await qrzApi.sync()).body;
      if ('books' in r) say(runLine(r), { tone: r.ok ? 'ok' : 'warn' });
      else {
        say('QRZ sync running. A long queue takes a few minutes.');
        const last = await whenDone(qrzApi.state, () => { setCardStamp((x) => x + 1); });
        if (last) say(runLine(last), { tone: last.ok ? 'ok' : 'warn' });
      }
    } catch (e) { setNote(`QRZ sync failed: ${(e as Error).message}`); }
    finally { setBusy(''); qrzState.reload(); reload(); }
  }
  async function syncClublog() {
    setBusy('clublog'); setNote('');
    try {
      // also sends again what Club Log refused before
      const r = (await clublogApi.sync({ retryErrors: true })).body;
      if ('uploaded' in r) say(clublogLine(r), { tone: r.ok ? 'ok' : 'warn' });
      else {
        say('Club Log sync running. A long queue takes a minute or two.');
        const last = await whenDone(clublogApi.state, () => { setCardStamp((x) => x + 1); });
        if (last) say(clublogLine(last), { tone: last.ok ? 'ok' : 'warn' });
      }
    } catch (e) { setNote(`Club Log sync failed: ${(e as Error).message}`); }
    finally { setBusy(''); clState.reload(); reload(); }
  }
  async function syncHamqth() {
    setBusy('hamqth'); setNote('');
    try {
      // also sends again what HamQTH refused before
      const r = (await hamqthApi.sync({ retryErrors: true })).body;
      if ('uploaded' in r) say(hamqthLine(r), { tone: r.ok ? 'ok' : 'warn' });
      else {
        say('HamQTH sync running. A long queue takes a few minutes.');
        const last = await whenDone(hamqthApi.state, () => { setCardStamp((x) => x + 1); });
        if (last) say(hamqthLine(last), { tone: last.ok ? 'ok' : 'warn' });
      }
    } catch (e) { setNote(`HamQTH sync failed: ${(e as Error).message}`); }
    finally { setBusy(''); hqState.reload(); reload(); }
  }
  async function syncWrl() {
    setBusy('wrl'); setNote('');
    try {
      // also sends again what it refused before
      const r = (await wrlApi.sync({ retryErrors: true })).body;
      if ('uploaded' in r) say(wrlLine(r), { tone: r.ok ? 'ok' : 'warn' });
      else {
        say('World Radio League sync running. A whole log takes a few minutes.');
        const last = await whenDone(wrlApi.state, () => { setCardStamp((x) => x + 1); });
        if (last) say(wrlLine(last), { tone: last.ok ? 'ok' : 'warn' });
      }
    } catch (e) { setNote(`World Radio League sync failed: ${(e as Error).message}`); }
    finally { setBusy(''); wrlState.reload(); reload(); }
  }
  async function selectAll() {
    setBusy('select');
    try { setSel(new Set(await api.qsoIds(listParams(search)))); } catch (e) { setNote((e as Error).message); } finally { setBusy(''); }
  }
  // exports come from the server: LoTW and card state in their own ADIF fields, internal fields left out
  const exportAll = api.adifUrl(listParams(search));
  const exportSelected = () => { void api.exportIds([...sel]).then((t) => download(`w1giv-${sel.size}-qsos.adi`, t), (e: Error) => setNote(e.message)); };

  /** On a row: Enter opens it, the arrows move, the space bar selects. Keys in its links and boxes are theirs. */
  function rowKey(e: KeyboardEvent<HTMLTableRowElement>, id: number) {
    if (e.target !== e.currentTarget) return;
    const to = e.key === 'ArrowDown' ? e.currentTarget.nextElementSibling : e.key === 'ArrowUp' ? e.currentTarget.previousElementSibling : null;
    if (e.key === 'Enter') open(id); else if (e.key === ' ') toggle(id); else if (to instanceof HTMLElement) to.focus(); else return;
    e.preventDefault();
  }

  return (
    <>
      <PageHeader title="Logbook" sub={total !== undefined ? `${n(total)} contacts · ${stations.length} station profiles` : undefined}>
        <label style={{ position: 'relative', display: 'flex', alignItems: 'center' }}>
          <span style={{ position: 'absolute', left: 10, display: 'flex' }}><Icon name="search" size={14} color="var(--muted)" width={2} /></span>
          <input aria-label="Search log" placeholder="Call, grid, state, note" value={text} onChange={(e) => setText(e.target.value)}
            style={{ height: 32, width: 240, border: '1px solid var(--line-strong)', borderRadius: 'var(--radius-md)', padding: '0 10px 0 30px', font: 'inherit', fontSize: 13 }} />
        </label>
        <button className="ss-btn ss-btn-primary" type="button" aria-expanded={!!add} onClick={() => setAdd(add ? '' : '1')}>{add ? 'Close the form' : 'Add QSO'}</button>
        <input ref={file} type="file" accept=".adi,.adif,.txt" hidden onChange={(e) => e.target.files?.[0] && importFile(e.target.files[0])} />
        <button className="ss-btn" disabled={!!busy} onClick={() => file.current?.click()}>{busy === 'import' ? 'Importing…' : 'Import ADIF'}</button>
        <a className="ss-btn" href={exportAll} download>Export ADIF</a>
        <div style={{ display: 'flex', gap: 12, flexWrap: 'wrap', marginLeft: narrow ? undefined : 'auto' }}>
        <button className="ss-btn" disabled={!!busy} onClick={pull}>{busy === 'pull' ? 'Pulling…' : 'Pull from LoTW'}</button>
        <button className="ss-btn" disabled={!!busy || !waiting} title={waiting ? 'Sign and send what is waiting to LoTW' : 'Nothing is waiting for LoTW'} onClick={() => void upload()}>{busy === 'upload' ? 'Uploading…' : waiting ? `Upload ${n(waiting)} now` : 'Upload now'}</button>
        {qrzOn && <button className="ss-btn" disabled={!!busy || qrzState.data?.running} onClick={() => void syncQrz()}>{busy === 'qrz' ? 'Syncing…' : 'Sync QRZ'}</button>}
        {clState.data?.linked && <button className="ss-btn" disabled={!!busy || clState.data.running} title="Send what Club Log is missing, including QSOs it refused before" onClick={() => void syncClublog()}>{busy === 'clublog' ? 'Syncing…' : 'Sync Club Log'}</button>}
        {hqState.data?.linked && <button className="ss-btn" disabled={!!busy || hqState.data.running} title="Send what HamQTH is missing, including QSOs it refused before. HamQTH emails you when more than 200 go at once" onClick={() => void syncHamqth()}>{busy === 'hamqth' ? 'Syncing…' : 'Sync HamQTH'}</button>}
        {wrlState.data?.linked && <button className="ss-btn" disabled={!!busy || wrlState.data.running} title="Send what World Radio League is missing, including QSOs it refused before" onClick={() => void syncWrl()}>{busy === 'wrl' ? 'Syncing…' : 'Sync WRL'}</button>}
        </div>
      </PageHeader>

      <StatusCard stamp={cardStamp} />

      {add && <section className="ss-panel" aria-label="Add a QSO" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
        <h2>Add a QSO</h2><AddQso draft="logbook.add" onSaved={reload} />
      </section>}

      {undo > 0 && (
        <div className="ss-well" role="status" style={{ padding: '8px 12px', fontSize: 13, display: 'flex', gap: 10, alignItems: 'center' }}>QSO deleted.
          <button className="ss-btn" type="button" onClick={() => void api.restoreQso(undo).then((r) => { refresh(); go(`/qso/${r.id}`); }, (e: Error) => { setNote(e.message); setUndo(''); })}>Undo</button>
        </div>
      )}
      <Imports stamp={stamp} onUndone={reload} />
      {note && <div className="ss-well" role="status" style={{ padding: '8px 12px', fontSize: 13 }}>{note}</div>}
      {!!held.data && <div className="ss-well" role="status" style={{ padding: '8px 12px', fontSize: 13 }}>
        {held.data} QSO{held.data === 1 ? '' : 's'} from WSJT-X {held.data === 1 ? 'is' : 'are'} held for review and not in the log yet. <Link to="/digital">Review on the Digital page</Link>.</div>}
      {view === 'upload' && lastUp && !lastUp.ok && <div className="ss-well" role="status" style={{ padding: '8px 12px', fontSize: 13, color: 'var(--warn-ink)' }}>
        The last LoTW upload failed ({date(lastUp.at)} {utc(lastUp.at)} UTC): {lastUp.summary}.{status?.retry ? ` The server ${lastUp.summary.includes('sent again by the nightly sync') ? 'looks' : 'tries'} again at ${utc(status.retry.at)} UTC.` : ' It tries again with the nightly sync.'}</div>}

      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
        <Seg label="Saved views" value={view as View} options={VIEWS} onChange={filter(setViewQ)} />
        <div style={{ width: 1, height: 20, background: 'var(--line)', margin: '0 4px' }} />
        <select className="ss-input ss-input-sm flt" aria-label="Station" value={station} onChange={(e) => filter(setStationQ)(e.target.value)}>
          <option value="">Station: All</option>
          {stations.map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}
          {station && !stName(station) && <option value={station}>{station === 'unassigned' ? 'No station' : station}</option>}
        </select>
        <select className="ss-input ss-input-sm flt" aria-label="Band" value={bandF} onChange={(e) => filter(setBandQ)(e.target.value)}>
          <option value="">Band: All</option>
          {facets.data?.bands.map((b) => <option key={b} value={b}>{band(b)}</option>)}
        </select>
        <select className="ss-input ss-input-sm flt" aria-label="Mode" value={modeF} onChange={(e) => filter(setModeQ)(e.target.value)}>
          <option value="">Mode: All</option>
          {facets.data?.modes.map((m) => <option key={m} value={m}>{m}</option>)}
        </select>
        <select className="ss-input ss-input-sm flt" aria-label="Confirmed" value={confirmed} onChange={(e) => filter(setConfirmedQ)(e.target.value)} disabled={view === 'unconfirmed'}>
          <option value="">Confirmed: Any</option><option value="yes">Confirmed</option><option value="no">Not confirmed</option>
        </select>
        {qrzOn && <select className="ss-input ss-input-sm flt" aria-label="QRZ logbook" value={qrzF} onChange={(e) => filter(setQrzQ)(e.target.value)}>
          {QRZ_F.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
        </select>}
        {clOn && <select className="ss-input ss-input-sm flt" aria-label="Club Log" value={clF} onChange={(e) => filter(setClQ)(e.target.value)}>
          {CL_F.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
        </select>}
        {hqOn && <select className="ss-input ss-input-sm flt" aria-label="HamQTH" value={hqF} onChange={(e) => filter(setHqQ)(e.target.value)}>
          {HQ_F.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
        </select>}
        {wrlOn && <select className="ss-input ss-input-sm flt" aria-label="World Radio League" value={wrlF} onChange={(e) => filter(setWrlQ)(e.target.value)}>
          {WRL_F.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
        </select>}
        <div style={{ flex: 1 }} />
        <label className="ss-check" style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--ink-2)' }}>
          <input type="checkbox" checked={archive} onChange={(e) => filter(setArchiveQ)(e.target.checked ? '1' : '0')} />Show archive stations
        </label>
      </div>

      {sel.size > 0 && (
        <div style={{ display: 'flex', alignItems: 'center', gap: 12, background: 'var(--ink)', color: 'var(--ground)', borderRadius: 'var(--radius-lg)', padding: '8px 10px 8px 14px', fontSize: 13, flexWrap: 'wrap' }}>
          <span style={{ fontWeight: 600 }}>{n(sel.size)} selected</span>
          {allOn && sel.size < matches && <button className="ss-btn ss-btn-sm" style={{ background: 'var(--ink-2)', color: 'var(--ground)' }} disabled={!!busy} onClick={() => void selectAll()}>Select all {n(matches)} that match</button>}
          <div style={{ flex: 1 }} />
          <button className="ss-btn ss-btn-sm" style={{ background: 'var(--ink-2)', color: 'var(--ground)' }} onClick={() => setSel(new Set())}>Clear</button>
          <button className="ss-btn ss-btn-sm" style={{ background: 'var(--ink-2)', color: 'var(--ground)' }} onClick={exportSelected}>Export ADIF</button>
        </div>
      )}

      <section className="ss-panel" aria-label="Contacts" style={{ overflow: 'hidden' }}>
        {list.error ? <Failed error={list.error} retry={list.reload} /> : !list.data ? <Loading /> : rows.length === 0 ? (
          <div className="ss-empty">{page > 0 ? <>Nothing on this page. <button className="ss-btn" onClick={() => setPage(0)}>First page</button></> : 'No contacts match.'}</div>
        ) : (
          <div style={{ overflowX: 'auto' }}>
            <style>{`
              .lb-t th, .lb-t td { padding: 8px 8px; } .lb-t .cut { max-width: 110px; overflow: hidden; text-overflow: ellipsis; }
              .lb-t .sv { text-align: center; }
              @media (max-width: 1500px) { .lb-t .lb3 { display: none; } }
              @media (max-width: 1240px) { .lb-t .lb2 { display: none; } }
              @media (max-width: 820px) { .lb-t th, .lb-t td { padding: 8px 4px; font-size: 12px; } .lb-t th:first-child, .lb-t td:first-child { padding-left: 8px; } .lb-t th:last-child, .lb-t td:last-child { padding-right: 8px; } }
            `}</style>
            <table className="ss-table lb-t">
              <thead><tr>
                <th style={{ width: 20 }}><input type="checkbox" aria-label="Select all on this page" checked={allOn} onChange={() => setSel(allOn ? new Set() : new Set(rows.map((r) => r.id)))} /></th>
                <th>{wide ? 'Date' : 'UTC'}</th>{wide && <th>UTC</th>}<th>Call</th>{wide && <><th style={{ width: '34%' }}>Name · place</th><th className="lb2" style={{ textAlign: 'right' }}>Distance</th></>}{wide ? <><th>Band</th><th>Mode</th><th className="lb2">RST</th>{showRig && <th className="lb3">Rig</th>}{showAnt && <th className="lb3">Antenna</th>}</> : <th>Band</th>}{showPwr && <th className="lb3">Power</th>}{showStation && <th className="lb2">Station</th>}<th className="sv">LoTW</th>{qrzOn && <th className="sv">QRZ</th>}{clOn && <th className="sv" title="Club Log">{wide ? 'Club Log' : 'CL'}</th>}{hqOn && <th className="sv" title="HamQTH">{wide ? 'HamQTH' : 'HQ'}</th>}{wrlOn && <th className="sv" title="World Radio League">WRL</th>}
              </tr></thead>
              <tbody>
                {rows.map((r: Qso) => {
                  const old = archived.has(r.station);
                  const dim = old ? 'var(--muted)' : undefined;
                  const l = lotw(r);
                  const z = qrzOn ? qrzChip(r) : null;
                  const k = clOn ? clublogChip(r) : null;
                  const h = hqOn ? hamqthChip(r) : null;
                  const wl = wrlOn ? wrlChip(r) : null;
                  const st = stName(r.station);
                  const w = wide ? whoOf(r) : null;
                  const bust = r.fields.APP_W1GIV_BUSTED === 'Y';
                  return (
                    <tr key={r.id} className="click" tabIndex={0} aria-label={`${r.call}, ${band(r.band)} ${mode(r)}, ${date(r.time)} ${utc(r.time)} UTC`} onKeyDown={(e) => rowKey(e, r.id)} style={{ background: sel.has(r.id) ? 'var(--accent-soft)' : old ? 'var(--sunken)' : undefined }} onClick={() => open(r.id)}>
                      <td onClick={(e) => e.stopPropagation()}><input type="checkbox" aria-label={`Select ${r.call}`} checked={sel.has(r.id)} onChange={() => toggle(r.id)} /></td>
                      <td className="m" title={st ? `${st.name} · ${st.grid}` : undefined} style={{ color: dim, whiteSpace: 'nowrap' }}><Link to={qsoUrl(r.id, search)} tabIndex={-1} onClick={(e) => e.stopPropagation()} style={{ color: 'inherit', textDecoration: 'none' }}>{wide ? date(r.time) : `${shortDate(r.time)} ${utc(r.time)}`}</Link></td>
                      {wide && <td className="m" style={{ color: dim }}>{utc(r.time)}</td>}
                      <td className="m" style={{ fontWeight: 600, whiteSpace: 'nowrap' }}><CallLink call={r.call} style={{ color: 'var(--ink)', textDecoration: bust ? 'line-through' : 'none' }} />{bust && <span className="ss-tag ss-bad" style={{ marginLeft: 6 }} title="A busted call: it does not count for awards">Busted</span>}</td>
                      {wide && w && <>
                        <td style={{ fontSize: 12, color: w.holder ? 'var(--muted)' : 'var(--ink-2)', whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis', maxWidth: 0 }} title={[w.text, w.title].filter(Boolean).join('\n')}>{w.text}</td>
                        <td className="m lb2" style={{ fontSize: 12, color: dim, whiteSpace: 'nowrap', textAlign: 'right' }} title={r.fields.GRIDSQUARE}>{gridPath(stName(r.station)?.grid, r.fields.GRIDSQUARE)}</td>
                      </>}
                      {wide ? <><td>{band(r.band)}</td><td>{mode(r)}</td></> : <td>{band(r.band)} {mode(r)}</td>}
                      {wide && <><td className="m lb2">{rst(r)}</td>
                      {showRig && <td className="lb3 cut" title={r.fields.MY_RIG} style={{ color: dim, whiteSpace: 'nowrap' }}>{r.fields.MY_RIG ?? ''}</td>}
                      {showAnt && <td className="lb3 cut" title={r.fields.MY_ANTENNA} style={{ color: dim, whiteSpace: 'nowrap' }}>{r.fields.MY_ANTENNA ?? ''}</td>}</>}
                      {showPwr && <td className="m lb3" style={{ color: dim }}>{r.fields.TX_PWR ? `${Math.round(Number(r.fields.TX_PWR))} W` : ''}</td>}
                      {showStation && <td className="lb2" style={{ whiteSpace: 'nowrap' }}><span className={old ? 'ss-tag' : 'ss-tag ss-info'}>{st ? `${st.grid}${old ? ' · archive' : ''}` : r.station}</span></td>}
                      <td className="sv"><StatusIcon service="LoTW" state={l} /></td>
                      {qrzOn && <td className="sv"><StatusIcon service="QRZ" state={z} /></td>}
                      {clOn && <td className="sv"><StatusIcon service="Club Log" state={k} /></td>}
                      {hqOn && <td className="sv"><StatusIcon service="HamQTH" state={h} /></td>}
                      {wrlOn && <td className="sv"><StatusIcon service="World Radio League" state={wl} /></td>}
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
        {list.data && list.data.total > 0 && <StatusKey matches={clOn || hqOn} />}
        {list.data && list.data.total > 0 && (
          <div style={{ display: 'flex', alignItems: 'center', padding: '10px 14px', fontSize: 12, color: 'var(--muted)', gap: 10, flexWrap: 'wrap' }}>
            <span>Showing {n(page * PAGE + 1)}–{n(Math.min((page + 1) * PAGE, list.data.total))} of {n(list.data.total)}</span>
            <div style={{ flex: 1 }} />
            <span>Archive rows are history: nothing new is logged or uploaded there.</span>
            <button className="ss-btn ss-btn-sm" disabled={page === 0} onClick={() => setPage(page - 1)}>Previous</button>
            <button className="ss-btn ss-btn-sm" disabled={(page + 1) * PAGE >= list.data.total} onClick={() => setPage(page + 1)}>Next</button>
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
