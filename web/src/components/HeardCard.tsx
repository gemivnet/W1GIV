// "Heard by": PSK Reporter receivers that decoded us on this band and mode in the last 30 minutes, as numbers and a
// map. The median SNR is the figure to watch after a power or antenna change (give it two or three periods).
import { useState } from 'react';
import { getPsk, fmtSnr, getPskUpload, setPskUpload, type PskUpload } from '../api/psk';
import { usePoll } from '../api/spots';
import { HeardMap, SnrLegend } from './HeardMap';
import { miles } from '../geo';

const ago = (iso: string | null) => (iso ? `${Math.max(0, Math.round((Date.now() - Date.parse(iso)) / 60000))} min ago` : 'not yet');

export function HeardCard({ band, mode, minutes = 30, map = true, size = 340, bands = false }: { band?: string | null; mode?: string; minutes?: number; map?: boolean; size?: number; bands?: boolean }) {
  const r = usePoll(() => getPsk({ minutes, band: band ?? undefined, mode }), [band, mode, minutes], 60_000);
  const d = r.data;
  // farthest five stations (a station heard on two bands counts once)
  const top = d ? [...d.receivers].filter((x) => x.km !== null).sort((a, b) => b.km! - a.km!).filter((x, i, a) => a.findIndex((y) => y.call === x.call) === i).slice(0, 5) : [];
  return (
    <section className="ss-panel" aria-label="Heard by" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
        <h2>Heard by</h2>{band && <span className="ss-tag">{band.toLowerCase()}{mode ? ` ${mode}` : ''}</span>}<div style={{ flex: 1 }} />
        <span style={{ fontSize: 12, color: 'var(--muted)' }}>last {minutes} min · PSK Reporter</span>
      </div>
      <UploadSwitch />
      {r.error ? <div style={{ fontSize: 13, color: 'var(--warn-ink)' }}>Could not load PSK Reporter data.</div>
        : !d ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>Loading…</div>
        : !d.enabled ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>PSK Reporter polling is off on the server.</div>
        : (
          <>
            <div style={{ display: 'grid', gridTemplateColumns: 'repeat(4, 1fr)', gap: 8 }}>
              {([['Stations', String(d.summary.receivers)], ['Median', fmtSnr(d.summary.median)], ['Best', fmtSnr(d.summary.best)], ['Farthest', d.summary.farthestKm ? miles(d.summary.farthestKm) : '–']] as const).map(([k, v]) => (
                <div key={k}><div className="ss-label">{k}</div><div className="m" style={{ fontSize: 17, fontWeight: 600 }}>{v}</div></div>
              ))}
            </div>
            {d.summary.receivers === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>Nobody has reported {d.call} here yet. Reports reach PSK Reporter a few minutes after you transmit.</div> : (
              <>
                {map && d.from?.lat != null && <HeardMap lat={d.from.lat} lon={d.from.lon!} receivers={d.receivers} size={size} />}
                {map && <SnrLegend />}
                {bands && d.bands.length > 0 && (
                  <table className="ss-table" style={{ fontSize: 12 }}>
                    <thead><tr><th>Band</th><th>Stations</th><th>Median</th><th>Best</th><th style={{ textAlign: 'right' }}>Farthest</th></tr></thead>
                    <tbody>{d.bands.map((b) => <tr key={b.band}><td style={{ fontWeight: 600 }}>{b.band.toLowerCase()}</td><td className="m">{b.receivers}</td><td className="m">{fmtSnr(b.median)}</td><td className="m">{fmtSnr(b.best)}</td><td className="m" style={{ textAlign: 'right' }}>{b.farthestKm ? miles(b.farthestKm) : ''}</td></tr>)}</tbody>
                  </table>
                )}
                <div className="ss-label">Farthest</div>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 12 }}>
                  {top.map((x) => <div key={x.call + x.band} style={{ display: 'flex', gap: 8 }}><span className="m" style={{ fontWeight: 600, width: 78 }}>{x.call}</span><span style={{ flex: 1, color: 'var(--muted)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{x.country}</span><span className="m">{miles(x.km!)}</span><span className="m" style={{ width: 52, textAlign: 'right' }}>{fmtSnr(x.best)}</span></div>)}
                </div>
              </>
            )}
            <div style={{ fontSize: 11, color: 'var(--muted)' }}>Checked {ago(d.okAt)}, every 10 minutes.{d.error ? ` Last try failed: ${d.error}` : ''}</div>
          </>
        )}
    </section>
  );
}

/** Whether the server reports what we decode to PSK Reporter (so the stations we hear see us on the map too). */
function UploadSwitch() {
  const r = usePoll(getPskUpload, [], 60_000);
  const [now, setNow] = useState<PskUpload | null>(null);
  const [err, setErr] = useState('');
  const u = now ?? r.data;
  if (!u) return null;
  const flip = (on: boolean) => { setErr(''); setPskUpload(on).then(setNow, (e: Error) => setErr(e.message)); };
  return (
    <label className="ss-check" style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 12, color: 'var(--ink-2)', flexWrap: 'wrap' }}>
      <input type="checkbox" checked={u.on} onChange={(e) => flip(e.target.checked)} />
      Report what I decode to PSK Reporter
      <span style={{ color: u.lastError ? 'var(--warn-ink)' : 'var(--muted)' }}>
        {err ? `Could not change it: ${err}` : !u.on ? '' : u.lastError ? `Last send failed: ${u.lastError}` : u.lastSentAt ? `${u.sent} sent, last ${ago(u.lastSentAt)}${u.queued ? `, ${u.queued} waiting` : ''}` : u.queued ? `${u.queued} waiting, sent every 5 minutes` : 'nothing decoded yet'}
      </span>
    </label>
  );
}
