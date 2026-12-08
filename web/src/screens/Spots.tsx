// Spots & propagation: live spots from the DX cluster, POTA and (optionally) RBN, marked against the log; solar data
// and band conditions from N0NBH; "who hears me" from RBN skimmers.
import { useState } from 'react';
import { liveStation, useApp } from '../app';
import { Failed, Loading, Seg } from '../components/ui';
import { band as bandLabel, ago, n } from '../format';
import { spotFreq, spotsApi, usePoll, why, type SpotSource } from '../api/spots';
import { conditionCls, solarApi, vhfLabel } from '../api/solar';
import { rigCanWork, rigsApi, setActiveRig, spotTune, RigApiError } from '../api/rigs';
import { useLoad } from '../api';

type Filter = 'Needed' | 'All' | 'My rigs can work';
const FILTERS: readonly Filter[] = ['Needed', 'All', 'My rigs can work'];
const SOURCES: { key: SpotSource; label: string }[] = [{ key: 'cluster', label: 'DX cluster' }, { key: 'rbn', label: 'RBN' }, { key: 'pota', label: 'POTA' }];
const BAND_ORDER = ['160M', '80M', '60M', '40M', '30M', '20M', '17M', '15M', '12M', '10M', '6M', '2M', '1.25M', '70CM', '23CM'];
const hhmm = (iso: string) => iso.slice(11, 13) + iso.slice(14, 16);

export default function Spots() {
  const { stations } = useApp();
  const live = liveStation(stations);
  const [f, setF] = useState<Filter>('Needed');
  const [src, setSrc] = useState<Record<SpotSource, boolean>>({ cluster: true, rbn: true, pota: true });
  const [band, setBand] = useState('');
  const [note, setNote] = useState('');
  const status = usePoll(() => spotsApi.status(), []);
  const st = status.data?.sources;
  const on = SOURCES.map((s) => s.key).filter((k) => src[k] && st?.[k]?.enabled !== false);
  const key = on.join(',');

  const rigs = useLoad(() => rigsApi.list(), []);
  const mine = (rigs.data ?? []).filter((r) => r.kind === 'transceiver');
  const raw = usePoll(() => spotsApi.list({ source: on, needed: f === 'Needed', band: band || undefined, limit: 200 }), [key, f, band]);
  // "My rigs can work": a transceiver in the inventory covers the spot's band and mode
  const spots = f === 'My rigs can work' && raw.data ? { ...raw, data: raw.data.filter((s) => mine.some((r) => rigCanWork(r, s.band, s.mode))) } : raw;
  const bands = usePoll(() => (on.length ? spotsApi.bands(on) : Promise.resolve({} as Record<string, number>)), [key]);
  const heard = usePoll(() => spotsApi.heard(), []);
  const solar = usePoll(() => solarApi.get(), [], 10 * 60_000);

  const bandList = Object.entries(bands.data ?? {}).sort((a, b) => BAND_ORDER.indexOf(a[0]) - BAND_ORDER.indexOf(b[0]));
  const maxHeard = Math.max(1, ...(heard.data?.bands ?? []).map((h) => h.reporters));
  const anyConnected = st && Object.values(st).some((s) => s.connected);
  const call = live?.callsign ?? 'this station';

  return (
    <>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Spots &amp; Propagation</h1>
        <Seg label="Filter" value={f} options={FILTERS} onChange={setF} large />
        <div style={{ flex: 1 }} />
        {SOURCES.map((x) => {
          const s = st?.[x.key];
          const off = !!s && !s.enabled;
          const tip = !s ? '' : !s.enabled ? (x.key === 'rbn' ? 'RBN is off on the server (W1GIV_RBN=1 turns it on)' : 'Off on the server')
            : s.connected ? `Connected to ${s.target}, last spot ${ago(s.lastSpot)}` : `Not connected${s.lastError ? `: ${s.lastError}` : ''}`;
          return (
            <label key={x.key} title={tip} style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 13, color: off ? 'var(--muted)' : undefined }}>
              <input type="checkbox" checked={src[x.key] && !off} disabled={off} onChange={(e) => setSrc({ ...src, [x.key]: e.target.checked })} />{x.label}
              {s?.enabled && <span role="img" aria-label={s.connected ? 'connected' : 'not connected'} style={{ width: 6, height: 6, borderRadius: 3, background: s.connected ? 'var(--green)' : '#C7C7CC' }} />}
            </label>
          );
        })}
      </header>

      {note && <div className="soft" role="status" style={{ padding: '8px 12px', fontSize: 13 }}>{note}</div>}

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <section className="card" aria-label="Spots" style={{ flex: '1 1 620px', minWidth: 0, overflow: 'hidden' }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '12px 14px 6px', flexWrap: 'wrap' }}>
            <h2>Live spots</h2><span style={{ fontSize: 12, color: 'var(--muted)' }}>Click a row to tune the active rig</span>
            <div style={{ flex: 1 }} />
            {status.data && <span style={{ fontSize: 12, color: 'var(--muted)' }}>Last spot {ago(status.data.lastSpot)}</span>}
          </div>
          {bandList.length > 0 && (
            <div role="group" aria-label="Band activity" style={{ display: 'flex', gap: 6, padding: '4px 14px 8px', flexWrap: 'wrap' }}>
              <button type="button" className={band ? 'chip' : 'chip info'} aria-pressed={!band} style={{ border: 0, cursor: 'pointer' }} onClick={() => setBand('')}>All bands</button>
              {bandList.map(([b, c]) => (
                <button key={b} type="button" className={band === b ? 'chip info' : 'chip'} aria-pressed={band === b} style={{ border: 0, cursor: 'pointer' }} onClick={() => setBand(band === b ? '' : b)}>
                  {bandLabel(b)} <span className="m" style={{ opacity: 0.7 }}>{c}</span>
                </button>
              ))}
            </div>
          )}
          {spots.error ? <Failed error={spots.error} retry={spots.reload} />
            : !spots.data ? <Loading what="Loading spots" />
            : spots.data.length === 0 ? (
              <div className="empty">
                {on.length === 0 ? 'Every source is switched off.'
                  : (status.data?.spots ?? 0) === 0 ? (anyConnected || !st ? 'No spots yet.' : 'No spots yet: no spot source is connected.')
                  : f === 'My rigs can work' && mine.length === 0 ? 'No transceiver in the rig inventory yet. Add one in Rigs.'
                  : 'No spots match these filters.'}
              </div>
            ) : (
              <div style={{ overflowX: 'auto' }}>
                <table>
                  <thead><tr><th>UTC</th><th>Freq</th><th>Call</th><th>Entity</th><th>Mode</th><th>Spotter</th><th>Why</th><th></th></tr></thead>
                  <tbody>
                    {spots.data.map((s) => {
                      const w = why(s);
                      const tune = () => {
                        const t = spotTune(s.freq, s.mode);
                        setActiveRig(t).then(() => setNote(`Tuned to ${spotFreq(s.freq)}${t.mode ? ` ${t.mode}` : ''} for ${s.call}.`))
                          .catch((e: unknown) => setNote(e instanceof RigApiError && e.status === 400
                            ? `The active rig is not under rig control, so ${spotFreq(s.freq)} was not sent. Set it in Rigs.`
                            : `The radio did not answer, so ${spotFreq(s.freq)} for ${s.call} was not sent.`));
                      };
                      const spotter = s.spotter.replace(/-#$/, '');
                      const by = s.source === 'rbn' && s.count > 1 ? `${spotter} +${s.count - 1}` : spotter;
                      const tip = [s.parkName && `${s.park} ${s.parkName}${s.location ? ` (${s.location})` : ''}`, s.park && s.entity, s.comment].filter(Boolean).join('\n');
                      return (
                        <tr key={`${s.source}|${s.call}|${s.band}`} className="click" title={tip || undefined} style={{ background: s.needed === 'entity' ? '#F3F8FE' : undefined }} onClick={tune}>
                          <td className="m" style={{ color: 'var(--muted)' }}>{hhmm(s.time)}</td>
                          <td className="m">{spotFreq(s.freq)}</td>
                          <td className="m" style={{ fontWeight: 600 }}>{s.call}</td>
                          <td>{s.park ? <span className="m" style={{ fontSize: 12 }}>{s.park}</span> : s.entity ?? <span style={{ color: 'var(--muted)' }}>Unknown</span>}</td>
                          <td>{s.mode}</td>
                          <td className="m" style={{ color: 'var(--muted)' }}>{by}</td>
                          <td><span className={w.cls}>{w.label}</span></td>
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
            <div style={{ display: 'flex', alignItems: 'center' }}><h2>Who hears {call}</h2><div style={{ flex: 1 }} /><span style={{ fontSize: 12, color: 'var(--muted)' }}>Last 30 min</span></div>
            {heard.error ? <Failed error={heard.error} retry={heard.reload} />
              : !heard.data ? <Loading />
              : !heard.data.enabled ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>The Reverse Beacon Network feed is off on the server, so no skimmer reports are collected.</div>
              : heard.data.bands.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>No skimmer has heard {call} in the last 30 minutes.</div>
              : (
                <div style={{ display: 'grid', gridTemplateColumns: '52px 1fr auto auto', gap: '8px 12px', fontSize: 13, alignItems: 'center' }}>
                  <span className="lbl">BAND</span><span className="lbl">REPORTERS</span><span className="lbl">FARTHEST</span><span className="lbl">BEST</span>
                  {heard.data.bands.map((h) => [
                    <span key={h.band + 'b'} style={{ fontWeight: 600 }}>{bandLabel(h.band)}</span>,
                    <div key={h.band + 'p'} title={`${h.reporters} reporters`} style={{ height: 8, borderRadius: 4, background: '#EEEEF0', overflow: 'hidden' }}><div style={{ height: '100%', width: `${(h.reporters / maxHeard) * 100}%`, background: 'var(--blue)' }} /></div>,
                    <span key={h.band + 'f'} className="m" style={{ fontSize: 12 }}>{h.farthestKm === null ? '' : `${n(h.farthestKm)} km`}</span>,
                    <span key={h.band + 's'} className="m" style={{ fontSize: 12 }}>{h.bestSnr === null ? '' : `${h.bestSnr > 0 ? '+' : ''}${h.bestSnr} dB`}</span>,
                  ])}
                </div>
              )}
            <div style={{ fontSize: 12, color: 'var(--muted)' }}>From Reverse Beacon Network skimmers. Distance is estimated from the skimmer's callsign area.</div>
          </section>

          <section className="card" aria-label="Solar" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 12 }}>
            <h2>Solar</h2>
            {solar.error ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>{solar.error.startsWith('no solar data') ? 'No solar data yet: the server fetches it from N0NBH once an hour.' : `Could not load: ${solar.error}`}</div>
              : !solar.data ? <Loading />
              : (
                <>
                  <div style={{ display: 'grid', gridTemplateColumns: 'repeat(4,minmax(0,1fr))', gap: 8 }}>
                    {[
                      { k: 'SFI', v: solar.data.sfi ?? '?' },
                      { k: 'SSN', v: solar.data.sunspots ?? '?' },
                      { k: 'A / K', v: `${solar.data.a ?? '?'} / ${solar.data.k ?? '?'}` },
                      { k: 'X-RAY', v: solar.data.xray || '?' },
                    ].map((x) => (
                      <div key={x.k} className="soft" style={{ padding: '8px 10px' }}><div className="lbl">{x.k}</div><div className="m" style={{ fontSize: 18, fontWeight: 600 }}>{x.v}</div></div>
                    ))}
                  </div>
                  <div style={{ fontSize: 12, color: 'var(--muted)' }}>
                    {[solar.data.geomagField && `Geomagnetic field ${solar.data.geomagField.toLowerCase().replace(/^vr /, 'very ')}`, solar.data.signalNoise && `noise ${solar.data.signalNoise}`].filter(Boolean).join(', ')}
                    {solar.data.geomagField || solar.data.signalNoise ? '. ' : ''}
                    Updated {solar.data.updated ? `${hhmm(solar.data.updated)} UTC` : solar.data.updatedText} by {solar.data.source}.
                  </div>
                </>
              )}
          </section>

          <section className="card" aria-label="Band conditions" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
            <h2>Band conditions right now</h2>
            {!solar.data ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>{solar.loading ? 'Loading…' : 'No band conditions yet.'}</div> : (
              <>
                <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
                  <span className="lbl" style={{ flex: 1 }}>BANDS</span><span className="lbl" style={{ width: 52, textAlign: 'center' }}>DAY</span><span className="lbl" style={{ width: 52, textAlign: 'center' }}>NIGHT</span>
                </div>
                {solar.data.bands.map((b) => (
                  <div key={b.band} style={{ display: 'flex', alignItems: 'center', gap: 10, fontSize: 13, minHeight: 28 }}>
                    <span style={{ flex: 1 }}>{b.band.replace(/(\d)m/g, '$1 m').replace('-', ' to ')}</span>
                    {[b.day, b.night].map((c, i) => <span key={i} className={conditionCls(c)} style={{ width: 52, justifyContent: 'center' }}>{c ?? '?'}</span>)}
                  </div>
                ))}
                {solar.data.vhf.map((v) => (
                  <div key={v.name + v.location} style={{ display: 'flex', alignItems: 'center', gap: 10, fontSize: 13, minHeight: 24 }}>
                    <span style={{ flex: 1 }}>{vhfLabel(v)}</span>
                    <span className={v.value === 'Band Closed' ? 'chip' : 'chip ok'}>{v.value === 'Band Closed' ? 'Closed' : v.value}</span>
                  </div>
                ))}
              </>
            )}
          </section>
        </div>
      </div>
    </>
  );
}
