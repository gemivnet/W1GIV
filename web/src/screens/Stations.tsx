// Station profiles: live from stations.yaml (/api/stations) with per-station counts from /api/status.
// The planned /P, /M and /AM profiles are canvas samples; editing happens in stations.yaml on the server for now.
import { Fragment, useState, type ReactNode } from 'react';
import type { CertInfo, Station, StationSummary } from '../api';
import { liveStation, useApp } from '../app';
import { Link } from '../router';
import { Loading, PageHeader, Sample } from '../components/ui';
import { date, n } from '../format';
import { PLANNED } from '../sample/stations';

const EDIT_NOTE = 'Profiles live in stations.yaml on the server for now. Editing them here is not built yet.';
const SETS = ['Call suffix', 'Grid', 'County / state', 'CQ + ITU zones', 'LoTW station location', 'Which awards a QSO counts toward'];

function Kv({ rows }: { rows: [string, ReactNode, boolean?][] }) {
  return (
    <div className="kv" style={{ gridTemplateColumns: '96px 1fr', gap: '7px 12px' }}>
      {rows.map(([k, v, mono]) => <Fragment key={k}><span>{k}</span><span className={mono ? 'm' : undefined} style={{ minWidth: 0 }}>{v}</span></Fragment>)}
    </div>
  );
}

function certLine(certs: CertInfo[] | { error: string } | undefined, call: string): { text: string; title?: string } {
  if (!certs) return { text: 'Checking…' };
  if (!Array.isArray(certs)) return { text: 'Could not read the certificate', title: certs.error };
  const c = certs.find((x) => x.call.toUpperCase() === call.toUpperCase());
  if (!c) return { text: `No certificate for ${call}` };
  return { text: `${c.status}${c.expires ? ` · expires ${date(c.expires)}` : ''}`, title: c.qsoFrom ? `Covers QSOs ${date(c.qsoFrom)} to ${c.qsoTo ? date(c.qsoTo) : 'open'}` : undefined };
}

function ProfileCard({ s, sum, live, certs }: { s: Station; sum?: StationSummary; live: boolean; certs?: CertInfo[] | { error: string } }) {
  const st = s.archive ? { label: 'Legacy archive', cls: 'chip' } : live ? { label: 'Active', cls: 'chip ok' } : { label: 'Not current', cls: 'chip' };
  const loc = [s.county && `${s.county} County`, s.state].filter(Boolean).join(', ');
  const zones = [s.cqZone && `CQ ${s.cqZone}`, s.ituZone && `ITU ${s.ituZone}`].filter(Boolean).join(' · ');
  const since = sum?.first ? sum.first.slice(0, 4) : s.from?.slice(0, 4);
  const qsos = sum ? `${n(sum.total)}${since && !s.archive ? ` · since ${since}` : ''}` : '';
  const lotw = s.archive ? 'Imported, read-only' : s.upload ? (s.tqslLocation ? `Location “${s.tqslLocation}”` : 'Uploads, no location set') : 'Not uploaded';
  const cert = certLine(certs, s.callsign);
  const rows: [string, ReactNode, boolean?][] = [['Grid', s.grid, true], ['Location', loc], ['Zones', zones], ['LoTW', lotw], ['Contacts', qsos, true]];
  if (s.archive && sum?.first) rows.push(['Dates', `${date(sum.first)} to ${date(sum.last ?? sum.first)}`, true]);
  if (!s.archive && s.upload) {
    rows.push(['Upload', sum ? (
      <span style={{ display: 'inline-flex', gap: 6, flexWrap: 'wrap' }}>
        {sum.to_upload > 0 && <span className="chip warn">{n(sum.to_upload)} to upload</span>}
        {sum.uploaded > 0 && <span className="chip info">{n(sum.uploaded)} uploaded</span>}
        {sum.in_lotw > 0 && <span className="chip info">{n(sum.in_lotw)} in LoTW</span>}
        {sum.confirmed > 0 && <span className="chip ok">{n(sum.confirmed)} confirmed</span>}
        {sum.total === 0 && <span className="chip">Nothing logged yet</span>}
      </span>
    ) : '']);
    rows.push(['Certificate', <span title={cert.title}>{cert.text}</span>]);
  }
  const note = s.archive
    ? 'Pulled from LoTW. Kept as history: no rig, antenna or power fields, nothing new can be logged to it, and it is never uploaded.'
    : `${live ? 'Default profile. New QSOs are logged here.' : 'Not the current profile: its dates do not cover today.'}${s.rig || s.antenna ? ` ${[s.rig, s.antenna].filter(Boolean).join(' on ')}.` : ''}`;
  return (
    <section className="card" aria-label={s.name} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12, borderColor: live ? '#0071E3' : undefined }}>
      <div style={{ display: 'flex', alignItems: 'flex-start', gap: 8 }}>
        <div style={{ flex: 1, minWidth: 0 }}>
          <div style={{ fontSize: 17, fontWeight: 700 }}>{s.name}</div>
          <div className="m" style={{ fontSize: 13, color: 'var(--ink2)', marginTop: 2 }}>{s.callsign}</div>
        </div>
        <span className={st.cls}>{st.label}</span>
      </div>
      <Kv rows={rows} />
      <div style={{ fontSize: 12, color: 'var(--muted)', lineHeight: 1.5, borderTop: '1px solid var(--line2)', paddingTop: 10, display: 'flex', flexDirection: 'column', gap: 6, marginTop: 'auto' }}>
        <span>{note}</span>
        <Link to="/logbook" style={{ fontWeight: 500, alignSelf: 'flex-start' }}>Open in logbook</Link>
      </div>
    </section>
  );
}

export default function Stations() {
  const { stations, status } = useApp();
  const [note, setNote] = useState('');
  const live = liveStation(stations);
  const sums = new Map(status?.stations.map((x) => [x.station, x]));
  const showNote = () => setNote(EDIT_NOTE);

  return (
    <>
      <PageHeader title="Station Profiles" sub="Where you were when you made the contact">
        <button className="btn bp" onClick={showNote}>New profile</button>
      </PageHeader>

      {note && <div className="soft" role="status" style={{ padding: '8px 12px', fontSize: 13 }}>{note}</div>}

      <div style={{ display: 'flex', alignItems: 'center', gap: 14, background: 'var(--soft)', borderRadius: 12, padding: '12px 16px', fontSize: 13, color: 'var(--ink2)', flexWrap: 'wrap' }}>
        <span className="lbl">A PROFILE SETS</span>
        {SETS.map((x, i) => <Fragment key={x}>{i > 0 && <span style={{ color: '#C7C7CC' }}>·</span>}<span>{x}</span></Fragment>)}
      </div>

      {stations.length === 0 ? <div className="card"><Loading what="Loading station profiles" /></div> : (
        <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fill, minmax(min(300px, 100%), 1fr))', gap: 16 }}>
          {stations.map((s) => <ProfileCard key={s.id} s={s} sum={sums.get(s.id)} live={s.id === live?.id} certs={status?.certificates} />)}
          {PLANNED.map((p) => (
            <section key={p.call} className="card" aria-label={`${p.n} (planned, not configured)`} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12, borderStyle: 'dashed' }}>
              <div style={{ display: 'flex', alignItems: 'flex-start', gap: 8, flexWrap: 'wrap' }}>
                <div style={{ flex: 1, minWidth: 0 }}>
                  <div style={{ fontSize: 17, fontWeight: 700, color: 'var(--ink2)' }}>{p.n}</div>
                  <div className="m" style={{ fontSize: 13, color: 'var(--muted)', marginTop: 2 }}>{p.call}</div>
                </div>
                <span className="chip info">Planned</span>
                <Sample what="This planned profile" />
              </div>
              <Kv rows={[['Grid', p.grid, true], ['Location', p.loc], ['Zones', p.zones], ['LoTW', p.lotw], ['Contacts', 'Not configured']]} />
              <div style={{ fontSize: 12, color: 'var(--muted)', lineHeight: 1.5, borderTop: '1px solid var(--line2)', paddingTop: 10, marginTop: 'auto' }}>{p.note} Not set up in stations.yaml yet.</div>
            </section>
          ))}
          <button onClick={showNote} style={{ border: '1.5px dashed #C7C7CC', borderRadius: 14, background: '#fff', display: 'flex', flexDirection: 'column', alignItems: 'center', justifyContent: 'center', gap: 6, font: 'inherit', color: 'var(--ink2)', cursor: 'pointer', minHeight: 240 }}>
            <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="#0066CC" strokeWidth="2" strokeLinecap="round" aria-hidden="true"><path d="M12 5v14 M5 12h14" /></svg>
            <span style={{ fontSize: 14, fontWeight: 600 }}>New profile</span><span style={{ fontSize: 12, color: 'var(--muted)' }}>Field Day, a trip, a new house</span>
          </button>
        </div>
      )}
    </>
  );
}
