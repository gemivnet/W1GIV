// Spots & propagation: canvas sample data until a DX cluster / RBN / POTA feed and solar data are connected.
import { useState } from 'react';
import { liveStation, useApp } from '../app';
import { Sample, Seg } from '../components/ui';
import { HEARD, PATHS, SOLAR, SPOTS, type SpotSource } from '../sample/spots';

type Filter = 'Needed' | 'All' | 'My rigs can work';
const FILTERS: readonly Filter[] = ['Needed', 'All', 'My rigs can work'];
const SOURCES: { key: SpotSource; label: string }[] = [{ key: 'cluster', label: 'DX cluster' }, { key: 'rbn', label: 'RBN' }, { key: 'pota', label: 'POTA' }];
const WHY_CLS = { 'New one': 'chip info', 'New band': 'chip', 'New mode': 'chip', Grid: 'chip', POTA: 'chip ok' } as const;

export default function Spots() {
  const { stations } = useApp();
  const live = liveStation(stations);
  const [f, setF] = useState<Filter>('Needed');
  const [src, setSrc] = useState<Record<SpotSource, boolean>>({ cluster: true, rbn: true, pota: true });
  const [note, setNote] = useState('');
  const maxHeard = Math.max(...HEARD.map((h) => h.n));

  const spots = SPOTS.filter((s) => src[s.src] && (f === 'All' || (f === 'Needed' ? s.kind !== 'POTA' : s.rig)));

  return (
    <>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Spots &amp; Propagation</h1>
        <Seg label="Filter" value={f} options={FILTERS} onChange={setF} large />
        <Sample what="The spot feed" />
        <div style={{ flex: 1 }} />
        {SOURCES.map((x) => (
          <label key={x.key} style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 13 }}>
            <input type="checkbox" checked={src[x.key]} onChange={(e) => setSrc({ ...src, [x.key]: e.target.checked })} />{x.label}
          </label>
        ))}
      </header>

      {note && <div className="soft" role="status" style={{ padding: '8px 12px', fontSize: 13 }}>{note}</div>}

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <section className="card" aria-label="Spots" style={{ flex: '1 1 620px', minWidth: 0, overflow: 'hidden' }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '12px 14px 6px', flexWrap: 'wrap' }}>
            <h2>Live spots</h2><span style={{ fontSize: 12, color: 'var(--muted)' }}>Click a row to tune the active rig</span>
          </div>
          {spots.length === 0 ? <div className="empty">No spots match these filters.</div> : (
            <div style={{ overflowX: 'auto' }}>
              <table>
                <thead><tr><th>UTC</th><th>Freq</th><th>Call</th><th>Entity</th><th>Mode</th><th>Spotter</th><th>Why</th><th></th></tr></thead>
                <tbody>
                  {spots.map((s) => {
                    const tune = () => setNote(`Rig control is not connected yet, so ${s.f} for ${s.call} was not sent to a rig.`);
                    return (
                      <tr key={s.t + s.call} className="click" style={{ background: s.kind === 'New one' ? '#F3F8FE' : undefined }} onClick={tune}>
                        <td className="m" style={{ color: 'var(--muted)' }}>{s.t}</td>
                        <td className="m">{s.f}</td>
                        <td className="m" style={{ fontWeight: 600 }}>{s.call}</td>
                        <td>{s.ent}</td><td>{s.mode}</td>
                        <td className="m" style={{ color: 'var(--muted)' }}>{s.by}</td>
                        <td><span className={WHY_CLS[s.kind]}>{s.why}</span></td>
                        <td><button className="btn" style={{ height: 26, padding: '0 9px', fontSize: 12 }} onClick={(e) => { e.stopPropagation(); tune(); }}>Tune</button></td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </section>

        <div style={{ flex: '0 1 380px', minWidth: 'min(300px, 100%)', display: 'flex', flexDirection: 'column', gap: 16 }}>
          <section className="card" aria-label="Who hears me" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
            <div style={{ display: 'flex', alignItems: 'center' }}><h2>Who hears {live?.callsign ?? 'W1GIV'}</h2><div style={{ flex: 1 }} /><span style={{ fontSize: 12, color: 'var(--muted)' }}>Last 30 min</span></div>
            <div style={{ display: 'grid', gridTemplateColumns: '52px 1fr auto auto', gap: '8px 12px', fontSize: 13, alignItems: 'center' }}>
              <span className="lbl">BAND</span><span className="lbl">REPORTERS</span><span className="lbl">FARTHEST</span><span className="lbl">BEST</span>
              {HEARD.map((h) => [
                <span key={h.b + 'b'} style={{ fontWeight: 600 }}>{h.b}</span>,
                <div key={h.b + 'p'} title={`${h.n} reporters`} style={{ height: 8, borderRadius: 4, background: '#EEEEF0', overflow: 'hidden' }}><div style={{ height: '100%', width: `${(h.n / maxHeard) * 100}%`, background: 'var(--blue)' }} /></div>,
                <span key={h.b + 'f'} className="m" style={{ fontSize: 12 }}>{h.far}</span>,
                <span key={h.b + 's'} className="m" style={{ fontSize: 12 }}>{h.snr}</span>,
              ])}
            </div>
            <div style={{ fontSize: 12, color: 'var(--muted)' }}>From PSKReporter and the Reverse Beacon Network, matched to the rig and antenna you were on.</div>
          </section>

          <section className="card" aria-label="Solar" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 12 }}>
            <h2>Solar</h2>
            <div style={{ display: 'grid', gridTemplateColumns: 'repeat(4,minmax(0,1fr))', gap: 8 }}>
              {SOLAR.map((x) => (
                <div key={x.k} className="soft" style={{ padding: '8px 10px' }}><div className="lbl">{x.k}</div><div className="m" style={{ fontSize: 18, fontWeight: 600 }}>{x.v}</div></div>
              ))}
            </div>
          </section>

          <section className="card" aria-label="Paths" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
            <h2>Paths from {live ? live.grid.slice(0, 4).toUpperCase() : 'your grid'} right now</h2>
            {PATHS.map((p) => (
              <div key={p.to} style={{ display: 'flex', alignItems: 'center', gap: 10, fontSize: 13, minHeight: 28 }}>
                <span style={{ flex: 1 }}>{p.to}</span>
                <span className="m" style={{ fontSize: 12, color: 'var(--muted)' }}>MUF {p.muf}</span>
                <span className={p.good ? 'chip ok' : 'chip warn'} style={{ width: 52, justifyContent: 'center' }}>{p.best}</span>
              </div>
            ))}
          </section>
        </div>
      </div>
    </>
  );
}
