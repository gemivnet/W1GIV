// "Heard by": PSK Reporter receivers that decoded us on this band and mode in the last 30 minutes, as numbers and a
// map. The median SNR is the figure to watch after a power or antenna change (give it two or three periods).
import { getPsk, fmtSnr } from '../api/psk';
import { usePoll } from '../api/spots';
import { HeardMap, SnrLegend } from './HeardMap';

const ago = (iso: string | null) => (iso ? `${Math.max(0, Math.round((Date.now() - Date.parse(iso)) / 60000))} min ago` : 'not yet');

export function HeardCard({ band, mode, minutes = 30, map = true }: { band?: string | null; mode?: string; minutes?: number; map?: boolean }) {
  const r = usePoll(() => getPsk({ minutes, band: band ?? undefined, mode }), [band, mode, minutes], 60_000);
  const d = r.data;
  const top = d ? [...d.receivers].filter((x) => x.km !== null).sort((a, b) => b.km! - a.km!).slice(0, 5) : [];
  return (
    <section className="card" aria-label="Heard by" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
        <h2>Heard by</h2>{band && <span className="chip">{band.toLowerCase()}{mode ? ` ${mode}` : ''}</span>}<div style={{ flex: 1 }} />
        <span style={{ fontSize: 12, color: 'var(--muted)' }}>last {minutes} min · PSK Reporter</span>
      </div>
      {r.error ? <div style={{ fontSize: 13, color: '#9A3D00' }}>Could not load PSK Reporter data.</div>
        : !d ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>Loading…</div>
        : !d.enabled ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>PSK Reporter polling is off on the server.</div>
        : (
          <>
            <div style={{ display: 'grid', gridTemplateColumns: 'repeat(4, 1fr)', gap: 8 }}>
              {([['Stations', String(d.summary.receivers)], ['Median', fmtSnr(d.summary.median)], ['Best', fmtSnr(d.summary.best)], ['Farthest', d.summary.farthestKm ? `${d.summary.farthestKm.toLocaleString('en-US')} km` : '–']] as const).map(([k, v]) => (
                <div key={k}><div className="lbl">{k.toUpperCase()}</div><div className="m" style={{ fontSize: 17, fontWeight: 600 }}>{v}</div></div>
              ))}
            </div>
            {d.summary.receivers === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>Nobody has reported {d.call} here yet. Reports reach PSK Reporter a few minutes after you transmit.</div> : (
              <>
                {map && d.from?.lat != null && <HeardMap lat={d.from.lat} lon={d.from.lon!} receivers={d.receivers} size={340} />}
                {map && <SnrLegend />}
                <div style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 12 }}>
                  {top.map((x) => <div key={x.call + x.band} style={{ display: 'flex', gap: 8 }}><span className="m" style={{ fontWeight: 600, width: 78 }}>{x.call}</span><span style={{ flex: 1, color: 'var(--muted)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{x.country}</span><span className="m">{x.km!.toLocaleString('en-US')} km</span><span className="m" style={{ width: 52, textAlign: 'right' }}>{fmtSnr(x.best)}</span></div>)}
                </div>
              </>
            )}
            <div style={{ fontSize: 11, color: 'var(--muted)' }}>Checked {ago(d.okAt)}, every 5 minutes.{d.error ? ` Last try failed: ${d.error}` : ''}</div>
          </>
        )}
    </section>
  );
}
