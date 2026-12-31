// Station profiles: stations.yaml through /api/stations (create, edit, archive, delete), per-station counts from
// /api/status, and a mobile profile's current position (typed or from the browser's GPS). Each profile's QRZ logbook
// (/api/qrz: linked or not, counts) and "Sync QRZ now".
import { Fragment, useEffect, useRef, useState, type FormEvent, type ReactNode } from 'react';
import type { CertInfo, Station, StationKind, StationSummary } from '../api';
import { gpsGrid, profilesApi, type ProfileInput } from '../api/stations';
import { liveStation, useApp } from '../app';
import { Link } from '../router';
import { Loading, PageHeader, Seg, useConfirm, useNarrow, useNotes } from '../components/ui';
import { date, n } from '../format';
import { netFetch, useLoad } from '../api';
import { qrzApi, runLine, type QrzRun, type QrzStation } from '../api/qrz';
const SETS = ['Call suffix', 'Grid', 'County / state', 'CQ + ITU zones', 'LoTW station location', 'Which awards a QSO counts toward'];

function Kv({ rows }: { rows: [string, ReactNode, boolean?][] }) {
  return (
    <dl className="ss-kv" style={{ gridTemplateColumns: '96px 1fr', gap: '7px 12px' }}>
      {rows.map(([k, v, mono]) => <Fragment key={k}><dt>{k}</dt><dd className={mono ? 'm' : undefined} style={{ minWidth: 0 }}>{v}</dd></Fragment>)}
    </dl>
  );
}

function certLine(certs: CertInfo[] | { error: string } | undefined, call: string): { text: string; title?: string } {
  if (!certs) return { text: 'Checking…' };
  if (!Array.isArray(certs)) return { text: 'Could not read the certificate', title: certs.error };
  const c = certs.find((x) => x.call.toUpperCase() === call.toUpperCase());
  if (!c) return { text: `No certificate for ${call}` };
  return { text: `${c.status.replace(/-/g, ' ')}${c.expires ? ` · expires ${date(c.expires)}` : ''}`, title: c.qsoFrom ? `Covers QSOs ${date(c.qsoFrom)} to ${c.qsoTo ? date(c.qsoTo) : 'open'}` : undefined };
}

const KIND: Record<StationKind, string> = { fixed: 'Home', portable: 'Portable', mobile: 'Mobile' };
const today = () => new Date().toISOString().slice(0, 10);

/** "linked (…1234) · 12 uploaded · 3 confirmed", or how to link it. */
function qrzRow(z: QrzStation | undefined): ReactNode {
  if (!z) return <span className="ss-muted">Checking…</span>;
  if (!z.linked) return <span className="ss-muted" title="QRZ_LOGBOOKS on the server: stationId=APIKEY, comma separated">Not linked: add its API key</span>;
  const c = z.counts;
  return (
    <span style={{ display: 'inline-flex', gap: 6, flexWrap: 'wrap', alignItems: 'center' }}>
      <span title={z.book?.callsign ? `QRZ logbook of ${z.book.callsign}${z.book.count !== undefined ? `, ${n(z.book.count)} QSOs on QRZ` : ''}` : undefined}>Linked ({z.keyHint})</span>
      <span className="ss-tag ss-info">{n(c.uploaded + c.confirmed)} uploaded</span>
      <span className="ss-tag ss-good">{n(c.confirmed)} confirmed</span>
      {c.new > 0 && <span className="ss-tag ss-warn">{n(c.new)} to upload</span>}
      {c.error > 0 && <span className="ss-tag ss-bad" title="Open the logbook with the QRZ error filter to see why">{n(c.error)} refused</span>}
      {z.lastError && <span className="ss-tag ss-bad" title={z.lastError}>Last run stopped</span>}
    </span>
  );
}

function ProfileCard({ s, sum, live, certs, qrz, onEdit }: { s: Station; sum?: StationSummary; live: boolean; certs?: CertInfo[] | { error: string }; qrz?: QrzStation | null; onEdit: () => void }) {
  const planned = !s.archive && !!s.from && s.from > today();
  const over = !s.archive && !!s.to && s.to < today();
  const st = s.archive ? { label: 'Legacy archive', cls: 'ss-tag' } : live ? { label: 'Active', cls: 'ss-tag ss-good' } : planned ? { label: `Planned · ${date(s.from!)}`, cls: 'ss-tag ss-info' } : over ? { label: 'Over', cls: 'ss-tag' } : { label: 'Not current', cls: 'ss-tag' };
  const loc = [s.county && `${s.county} County`, s.state].filter(Boolean).join(', ');
  const zones = [s.cqZone && `CQ ${s.cqZone}`, s.ituZone && `ITU ${s.ituZone}`].filter(Boolean).join(' · ');
  const since = sum?.first ? sum.first.slice(0, 4) : s.from?.slice(0, 4);
  const qsos = sum ? `${n(sum.total)}${since && !s.archive ? ` · since ${since}` : ''}` : 'None yet';
  const lotw = s.archive ? 'Imported, read-only' : s.upload ? (s.tqslLocation ? `Location “${s.tqslLocation}”` : 'Uploads, no location set') : 'Not uploaded';
  const cert = certLine(certs, s.callsign);
  const rows: [string, ReactNode, boolean?][] = [['Kind', KIND[s.kind ?? 'fixed']], ['Grid', s.kind === 'mobile' ? `${s.here?.grid ?? s.grid} now · per QSO` : s.grid, true], ['Location', loc], ['Zones', zones], ['LoTW', s.kind === 'mobile' && s.upload ? 'One location per grid, made at upload' : lotw], ['Contacts', qsos, true]];
  if ((s.from || s.to) && !s.archive) rows.splice(1, 0, ['Dates', `${s.from ? date(s.from) : 'open'} to ${s.to ? date(s.to) : 'open'}`, true]);
  if (s.archive && sum?.first) rows.push(['Dates', `${date(sum.first)} to ${date(sum.last ?? sum.first)}`, true]);
  if (!s.archive && s.upload) {
    rows.push(['Upload', sum ? (
      <span style={{ display: 'inline-flex', gap: 6, flexWrap: 'wrap' }}>
        {sum.to_upload > 0 && <span className="ss-tag ss-warn">{n(sum.to_upload)} to upload</span>}
        {sum.uploaded > 0 && <span className="ss-tag ss-info">{n(sum.uploaded)} uploaded</span>}
        {sum.in_lotw > 0 && <span className="ss-tag ss-info">{n(sum.in_lotw)} in LoTW</span>}
        {sum.confirmed > 0 && <span className="ss-tag ss-good">{n(sum.confirmed)} confirmed</span>}
        {sum.total === 0 && <span className="ss-tag">Nothing logged yet</span>}
      </span>
    ) : <span className="ss-tag">Nothing logged yet</span>]);
    rows.push(['Certificate', <span title={cert.title}>{cert.text}</span>]);
  }
  // null: /api/qrz failed, so say nothing rather than guess
  if (qrz !== null) rows.push(['QRZ logbook', qrzRow(qrz)]);
  const note = s.archive
    ? `Pulled from LoTW. Kept as history: no rig, antenna or power fields, nothing new can be logged to it, and nothing goes to LoTW again.${qrz?.linked ? ' Its QRZ logbook still gets the whole history.' : ''}`
    : `${live ? 'New QSOs are logged here.' : planned ? 'Takes over as the live profile on its first day.' : s.kind !== 'fixed' && !s.from && !s.to ? 'Not live: give it the days you will be out, and it takes over on those days.' : 'Not the current profile: its dates do not cover today.'}${s.rig || s.antenna ? ` ${[s.rig, s.antenna].filter(Boolean).join(' on ')}.` : ''}`;
  return (
    <section className="ss-panel" aria-label={s.name} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12, boxShadow: live ? 'inset 0 0 0 1.5px var(--accent-ink)' : undefined }}>
      <div style={{ display: 'flex', alignItems: 'flex-start', gap: 8 }}>
        <div style={{ flex: 1, minWidth: 0 }}>
          <h2 style={{ fontSize: 17, fontWeight: 700 }}>{s.name}</h2>
          <div className="m" style={{ fontSize: 13, color: 'var(--ink-2)', marginTop: 2 }}>{s.callsign}</div>
        </div>
        <span className={st.cls}>{st.label}</span>
      </div>
      <Kv rows={rows} />
      {s.kind === 'mobile' && !s.archive && <MobilePosition s={s} />}
      <div style={{ fontSize: 12, color: 'var(--muted)', lineHeight: 1.5, borderTop: '1px solid var(--line)', paddingTop: 10, display: 'flex', flexDirection: 'column', gap: 6, marginTop: 'auto' }}>
        <span>{note}</span>
        <span style={{ display: 'flex', gap: 14 }}><Link to={`/logbook?station=${encodeURIComponent(s.id)}`} style={{ fontWeight: 500 }}>Open in logbook</Link><button type="button" className="linkbtn" aria-label={`Edit ${s.name}`} onClick={onEdit} style={{ fontWeight: 500 }}>Edit</button></span>
      </div>
    </section>
  );
}

function MobilePosition({ s }: { s: Station }) {
  const { refresh } = useApp();
  const [grid, setGrid] = useState(s.here?.grid ?? s.grid);
  const [state, setState] = useState(s.here?.state ?? '');
  const [county, setCounty] = useState(s.here?.county ?? '');
  const [note, setNote] = useState('');
  async function save(src: 'gps' | 'typed', g = grid) {
    try { const p = await profilesApi.position(s.id, { grid: g, state, county, source: src }); setGrid(p.grid); setNote(`Now ${p.grid}${src === 'gps' ? ' from GPS' : ''}. New QSOs carry it.`); refresh(); } catch (e) { setNote((e as Error).message); }
  }
  return (
    <form onSubmit={(e) => { e.preventDefault(); void save('typed'); }} style={{ display: 'flex', flexDirection: 'column', gap: 8, background: 'var(--sunken)', borderRadius: 'var(--radius-lg)', padding: 10 }}>
      <span className="ss-label">Where you are now{s.here?.at ? ` · set ${s.here.at.slice(11, 16)} UTC ${s.here.at.slice(0, 10)}` : ''}</span>
      <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
        <input className="ss-input m" aria-label="Grid now" value={grid} onChange={(e) => setGrid(e.target.value)} style={{ width: 90 }} />
        <input className="ss-input" aria-label="State now" placeholder="State" value={state} onChange={(e) => setState(e.target.value.toUpperCase())} style={{ width: 62 }} />
        <input className="ss-input" aria-label="County now" placeholder="County" value={county} onChange={(e) => setCounty(e.target.value)} style={{ flex: 1, minWidth: 90 }} />
      </div>
      <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
        <button className="ss-btn ss-btn-sm" type="submit">Set</button>
        <button className="ss-btn ss-btn-sm" type="button" onClick={() => gpsGrid().then((g) => { setGrid(g); return save('gps', g); }, (e: Error) => setNote(e.message))}>Use my location</button>
      </div>
      {note && <span role="status" style={{ fontSize: 12, color: 'var(--ink-2)' }}>{note}</span>}
    </form>
  );
}

const BLANK: Record<StationKind, ProfileInput> = {
  fixed: { kind: 'fixed', name: '', grid: '' },
  portable: { kind: 'portable', name: '', grid: '', from: today(), to: today() },
  mobile: { kind: 'mobile', name: 'Mobile', grid: '', from: today(), to: today() },
};

function ProfileForm({ s, kind, qsos, onDone }: { s?: Station; kind: StationKind; qsos: number; onDone: (msg?: string) => void }) {
  const { stations } = useApp();
  const [f, setF] = useState<ProfileInput>(s ? { ...s, cqZone: s.cqZone ?? '', ituZone: s.ituZone ?? '' } : { ...BLANK[kind], callsign: stations.find((x) => !x.archive)?.callsign ?? '' });
  const [err, setErr] = useState('');
  const confirm = useConfirm();
  const set = (k: keyof ProfileInput) => (e: React.ChangeEvent<HTMLInputElement>) => setF({ ...f, [k]: e.target.type === 'checkbox' ? e.target.checked : e.target.value });
  const k = f.kind ?? 'fixed';
  async function submit(e: FormEvent) {
    e.preventDefault();
    // '' asks the server to derive the zone from the state and grid
    const body = { ...f, cqZone: f.cqZone === '' ? '' : Number(f.cqZone), ituZone: f.ituZone === '' ? '' : Number(f.ituZone) } as unknown as ProfileInput;
    try {
      const r = s ? await profilesApi.update(s.id, body) : await profilesApi.create(body);
      onDone(`${r.name} saved to stations.yaml${r.tqslLocation && r.upload ? `, LoTW location "${r.tqslLocation}"` : ''}.`);
    } catch (x) { setErr((x as Error).message); }
  }
  const field = (label: string, key: keyof ProfileInput, opts: { mono?: boolean; type?: string; ph?: string; w?: number } = {}) => (
    <label style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0, flex: `1 1 ${opts.w ?? 140}px` }}><span className="ss-label">{label}</span>
      <input className={opts.mono ? 'ss-input m' : 'ss-input'} type={opts.type ?? 'text'} placeholder={opts.ph} value={String(f[key] ?? '')} onChange={set(key)} /></label>
  );
  return (
    <form className="ss-panel" aria-label={s ? `Edit ${s.name}` : 'New profile'} onSubmit={submit} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <h2>{s ? `Edit ${s.name}` : 'New profile'}</h2>
        <Seg label="Kind" value={k} options={(Object.keys(KIND) as StationKind[]).map((x) => ({ value: x, label: KIND[x] }))} onChange={(v) => setF({ ...f, kind: v, ...(v === 'portable' && !f.from ? { from: today(), to: today() } : {}) })} />
        <div style={{ flex: 1 }} />
        <span style={{ fontSize: 12, color: 'var(--muted)' }}>{k === 'portable' ? 'One place for a while: Field Day, a park, a trip. It is the live profile on its days.' : k === 'mobile' ? 'The grid changes per QSO; set where you are as you go. It is the live profile on its days.' : 'A home station.'}</span>
      </div>
      <div style={{ display: 'flex', gap: 12, flexWrap: 'wrap' }}>
        {field('Name', 'name', { ph: k === 'portable' ? 'Field Day 2027' : '', w: 200 })}
        {field('Callsign', 'callsign', { mono: true, ph: k === 'mobile' ? 'with /M if you sign it' : '' })}
        {field(k === 'mobile' ? 'Starting grid' : 'Grid', 'grid', { mono: true, ph: 'DM79wa', w: 110 })}
        {field('First day', 'from', { type: 'date', w: 150 })}
        {field('Last day', 'to', { type: 'date', w: 150 })}
      </div>
      <div style={{ display: 'flex', gap: 12, flexWrap: 'wrap' }}>
        {k !== 'mobile' && field('State', 'state', { ph: 'IL', w: 70 })}
        {k !== 'mobile' && field('County', 'county', { w: 150 })}
        {field('CQ zone', 'cqZone', { mono: true, ph: 'from state', w: 90 })}
        {field('ITU zone', 'ituZone', { mono: true, ph: 'from grid', w: 90 })}
        {field('Rig', 'rig', { w: 140 })}
        {field('Antenna', 'antenna', { w: 140 })}
      </div>
      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'center', fontSize: 13 }}>
        <label className="ss-check" style={{ display: 'flex', gap: 6, alignItems: 'center' }}><input type="checkbox" checked={f.upload ?? true} disabled={!!f.archive} onChange={set('upload')} /> Upload to LoTW</label>
        {s && <label className="ss-check" style={{ display: 'flex', gap: 6, alignItems: 'center' }}><input type="checkbox" checked={!!f.archive} onChange={set('archive')} /> Archive (history only)</label>}
        {(f.upload ?? true) && !f.archive && <label style={{ display: 'flex', gap: 6, alignItems: 'center', flex: '1 1 260px' }}><span style={{ color: 'var(--muted)' }}>TQSL location</span><input className="ss-input" value={f.tqslLocation ?? ''} placeholder="made from the call and grid" onChange={set('tqslLocation')} style={{ flex: 1 }} /></label>}
      </div>
      {err && <div role="alert" className="ss-tag ss-bad" style={{ height: 'auto', padding: '5px 10px', whiteSpace: 'normal', alignSelf: 'flex-start' }}>{err}</div>}
      <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
        <button className="ss-btn ss-btn-primary" type="submit">{s ? 'Save' : 'Add profile'}</button>
        <button className="ss-btn" type="button" onClick={() => onDone()}>Cancel</button>
        {s && qsos === 0 && <button className="ss-btn" type="button" onClick={() => void confirm({ title: `Delete ${s.name}?`, body: 'It has no QSOs, so nothing in the log changes.', action: 'Delete', danger: true }).then((yes) => { if (yes) void profilesApi.drop(s.id).then(() => onDone(`${s.name} deleted.`), (x: Error) => setErr(x.message)); })}>Delete</button>}
      </div>
    </form>
  );
}

export default function Stations() {
  const { stations, status, refresh } = useApp();
  const narrow = useNarrow();
  const say = useNotes();
  const [editing, setEditing] = useState<{ s?: Station; kind: StationKind } | null>(null);
  const qrz = useLoad(() => qrzApi.state());
  // Profiles that overlap in a way the assignment rules cannot settle (their shared QSOs would stay unassigned)
  const warn = useLoad(async () => (await (await netFetch('/api/stations/warnings')).json()) as { warnings: { ids: [string, string]; text: string }[] }, [stations]);
  const [qrzBusy, setQrzBusy] = useState(false);
  const before = useRef<string | null>(null);
  const qrzById = new Map(qrz.data?.stations.map((z) => [z.station, z]));
  const anyLinked = !!qrz.data?.stations.some((z) => z.linked);
  const syncing = qrzBusy || !!qrz.data?.running;
  // a long run answers 202: poll until it is done, then say how it went
  useEffect(() => {
    if (!qrz.data?.running) return;
    const t = setTimeout(qrz.reload, 3000);
    return () => clearTimeout(t);
  }, [qrz.data, qrz.reload]);
  useEffect(() => {
    // the run ours became (a later finish than the one before it) is over: say how it went
    if (before.current !== null && qrz.data && !qrz.data.running && qrz.data.lastRun && qrz.data.lastRun.finished !== before.current) {
      before.current = null;
      setQrzBusy(false);
      say(runLine(qrz.data.lastRun), { tone: qrz.data.lastRun.ok ? 'ok' : 'warn' });
    }
  }, [qrz.data, say]);
  async function syncQrz() {
    setQrzBusy(true);
    try {
      const r = await qrzApi.sync();
      if (r.status === 202) { before.current = qrz.data?.lastRun?.finished ?? ''; say('QRZ sync running: a long queue takes a few minutes. This page updates when it is done.'); qrz.reload(); return; }
      const run = r.body as QrzRun;
      say(runLine(run), { tone: run.ok ? 'ok' : 'warn' });
      setQrzBusy(false); qrz.reload();
    } catch (e) { say(`QRZ sync failed: ${(e as Error).message}`, { tone: 'bad' }); setQrzBusy(false); qrz.reload(); }
  }
  const live = liveStation(stations);
  const sums = new Map(status?.stations.map((x) => [x.station, x]));
  const done = (msg?: string) => { setEditing(null); if (msg) { say(msg, { tone: 'ok' }); refresh(); } };
  const order = [...stations].sort((a, b) => Number(a.archive) - Number(b.archive) || Number(b.id === live?.id) - Number(a.id === live?.id) || (b.from ?? '').localeCompare(a.from ?? ''));

  return (
    <>
      <PageHeader title="Station Profiles" sub="Where you were when you made the contact">
        {anyLinked && <button className="ss-btn" disabled={syncing} onClick={syncQrz}>{syncing ? 'Syncing QRZ…' : 'Sync QRZ now'}</button>}
        <button className="ss-btn ss-btn-primary" onClick={() => setEditing({ kind: 'portable' })}>New profile</button>
      </PageHeader>

      {warn.data?.warnings.map((w) => <div key={w.ids.join('|')} role="alert" className="ss-tag ss-warn" style={{ height: 'auto', padding: '8px 12px', fontSize: 13, whiteSpace: 'normal', lineHeight: 1.45 }}>{w.text}</div>)}

      <div style={{ display: 'flex', alignItems: 'center', gap: 14, background: 'var(--sunken)', borderRadius: 'var(--radius-lg)', padding: '12px 16px', fontSize: 13, color: 'var(--ink-2)', flexWrap: 'wrap' }}>
        <span className="ss-label">A profile sets</span>
        {narrow ? <span>{SETS.map((x, i) => (i && /^[A-Z][a-z]+(?=\s|$)/.test(x) ? x[0]!.toLowerCase() + x.slice(1) : x)).join(', ')}.</span>
          : SETS.map((x, i) => <Fragment key={x}>{i > 0 && <span style={{ color: 'var(--line-strong)' }}>·</span>}<span>{x}</span></Fragment>)}
      </div>

      {editing && <ProfileForm key={editing.s?.id ?? editing.kind} s={editing.s} kind={editing.kind} qsos={editing.s ? sums.get(editing.s.id)?.total ?? 0 : 0} onDone={done} />}

      {stations.length === 0 ? <div className="ss-panel"><Loading what="Loading station profiles" /></div> : (
        <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fill, minmax(min(300px, 100%), 1fr))', gap: 16 }}>
          {order.map((s) => <ProfileCard key={s.id} s={s} sum={sums.get(s.id)} live={s.id === live?.id} certs={status?.certificates} qrz={qrz.error ? null : qrzById.get(s.id) ?? (qrz.data ? { linked: false } as QrzStation : undefined)} onEdit={() => setEditing({ s, kind: s.kind ?? 'fixed' })} />)}
          {([['portable', 'Plan an outing', 'Field Day, a park, a trip: one grid for some days'], ['mobile', 'Mobile', 'The grid follows you, QSO by QSO']] as const).map(([k, t, sub]) => (
            <button key={k} onClick={() => setEditing({ kind: k })} style={{ border: '1.5px dashed var(--line-strong)', borderRadius: 'var(--radius-lg)', background: 'var(--surface)', display: 'flex', flexDirection: 'column', alignItems: 'center', justifyContent: 'center', gap: 6, font: 'inherit', color: 'var(--ink-2)', cursor: 'pointer', minHeight: 200, padding: 16, textAlign: 'center' }}>
              <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="var(--accent-ink)" strokeWidth="2" strokeLinecap="round" aria-hidden="true"><path d="M12 5v14 M5 12h14" /></svg>
              <span style={{ fontSize: 14, fontWeight: 600 }}>{t}</span><span style={{ fontSize: 12, color: 'var(--muted)' }}>{sub}</span>
            </button>
          ))}
        </div>
      )}
    </>
  );
}
