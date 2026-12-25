// Spots & propagation: live spots from the DX cluster, POTA and (optionally) RBN, marked against the log; solar data
// and band conditions from N0NBH; "who hears me" from RBN skimmers.
import { HeardCard } from '../components/HeardCard';
import { useEffect, useState } from 'react';
import { liveStation, useApp } from '../app';
import { Failed, Loading, Seg, useNarrow } from '../components/ui';
import { band as bandLabel, ago } from '../format';
import { spotsApi, usePoll, why, type SpotSource } from '../api/spots';
import { bandRange, conditionCls, solarApi, vhfLabel } from '../api/solar';
import { rigCanWork } from '../api/rigs';
import { useSpotAlerts } from '../api/reminders';
import { miles } from '../geo';
import { Link, useQueryState } from '../router';
import { needLabel } from '../components/spots/needs';
import { noSpottingHelp, NOT_CHECKED } from '../components/spots/contestGuard';
import { useTuneWork } from '../components/spots/TuneWork';
import { CallLink } from '../components/CallLink';

type Filter = 'needed' | 'unconfirmed' | 'all';
const FILTERS: { value: Filter; label: string }[] = [{ value: 'needed', label: 'Needed' }, { value: 'unconfirmed', label: 'Not confirmed' }, { value: 'all', label: 'All' }];
const AWARDS: { value: string; label: string }[] = [{ value: '', label: 'Any award' }, { value: 'DXCC', label: 'DXCC' }, { value: 'WAS', label: 'States (WAS)' }, { value: 'WAZ', label: 'Zones (WAZ)' }, { value: 'VUCC', label: 'Grids (VUCC)' }];
const SOURCES: { key: SpotSource; label: string }[] = [{ key: 'cluster', label: 'DX cluster' }, { key: 'rbn', label: 'RBN' }, { key: 'pota', label: 'POTA' }];
const BAND_ORDER = ['160M', '80M', '60M', '40M', '30M', '20M', '17M', '15M', '12M', '10M', '6M', '2M', '1.25M', '70CM', '23CM'];
const hhmm = (iso: string) => iso.slice(11, 13) + iso.slice(14, 16);
const MON = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
/** "9 Dec 1748". */
const solarWhen = (iso: string) => `${Number(iso.slice(8, 10))} ${MON[Number(iso.slice(5, 7)) - 1]} ${hhmm(iso)}`;
const PAGE = 50;

export default function Spots() {
  const { stations } = useApp();
  const live = liveStation(stations);
  // Every filter lives in the address, so a reload or a link keeps it
  const [fq, setF] = useQueryState('show', 'needed');
  const f: Filter = fq === 'all' || fq === 'unconfirmed' ? fq : 'needed';
  const [offQ, setOff] = useQueryState('off', ''); // sources switched off
  const offList = offQ.split(',').filter(Boolean);
  const src = Object.fromEntries(SOURCES.map((s) => [s.key, !offList.includes(s.key)])) as Record<SpotSource, boolean>;
  const [band, setBand] = useQueryState('band', '');
  const [award, setAward] = useQueryState('award', '');
  const [mineQ, setMine] = useQueryState('rigs', '');
  const onlyMine = mineQ === '1';
  // New calls (never worked, any entity) are off by default: on HF nearly every spot is one.
  const [callsQ, setCalls] = useQueryState('calls', '');
  const newCalls = callsQ === '1';
  const { rigs, noCtl, buttons } = useTuneWork();
  const alerts = useSpotAlerts();
  const contest = usePoll(noSpottingHelp, [], 60_000);
  const [anyway, setAnyway] = useState(false);
  const [shown, setShown] = useState(PAGE);
  const narrow = useNarrow();
  const status = usePoll(() => spotsApi.status(), []);
  const st = status.data?.sources;
  const on = SOURCES.map((s) => s.key).filter((k) => src[k] && st?.[k]?.enabled !== false);
  const key = on.join(',');
  useEffect(() => setShown(PAGE), [key, f, band, newCalls, award, onlyMine]);

  const mine = (rigs ?? []).filter((r) => r.kind === 'transceiver');
  const needed = f === 'needed';
  const q = { source: on, needed, newCalls: needed && newCalls, award: award || undefined, status: f === 'unconfirmed' ? 'unconfirmed' as const : undefined };
  const deps = [key, f, newCalls, award];
  const raw = usePoll(() => spotsApi.list({ ...q, band: band || undefined, limit: 200 }), [...deps, band]);
  // "My rigs can work": a transceiver in the inventory covers the spot's band and mode
  const spots = onlyMine && raw.data ? { ...raw, data: raw.data.filter((s) => mine.some((r) => rigCanWork(r, s.band, s.mode))) } : raw;
  const bands = usePoll(() => spotsApi.bands(q), deps);
  const heard = usePoll(() => spotsApi.heard(), []);
  const solar = usePoll(() => solarApi.get(), [], 10 * 60_000);

  const bandList = Object.entries(bands.data ?? {}).sort((a, b) => BAND_ORDER.indexOf(a[0]) - BAND_ORDER.indexOf(b[0]));
  const maxHeard = Math.max(1, ...(heard.data?.bands ?? []).map((h) => h.reporters));
  const hidden = !!contest.data && !anyway;
  const anyConnected = st && Object.values(st).some((s) => s.connected);
  const call = live?.callsign ?? 'this station';

  const solarCard = (
    <section className="ss-panel" aria-label="Solar" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 12 }}>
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
                <div key={x.k} className="soft" style={{ padding: '8px 10px' }}><div className="ss-label">{x.k}</div><div className="m" style={{ fontSize: 18, fontWeight: 600 }}>{x.v}</div></div>
              ))}
            </div>
            <div style={{ fontSize: 12, color: 'var(--muted)' }}>
              {[solar.data.geomagField && `Geomagnetic field ${solar.data.geomagField.toLowerCase().replace(/^vr /, 'very ')}`, solar.data.signalNoise && `noise ${solar.data.signalNoise}`].filter(Boolean).join(', ')}
              {solar.data.geomagField || solar.data.signalNoise ? '. ' : ''}
              Updated {solar.data.updated ? `${solarWhen(solar.data.updated)} UTC, ${ago(solar.data.updated)}` : solar.data.updatedText} by <a href="https://www.hamqsl.com/solar.html" target="_blank" rel="noreferrer">N0NBH, hamqsl.com</a>.
            </div>
            {(solar.data.stale || solar.data.error) && <div className="ss-tag ss-warn" role="status" style={{ height: 'auto', padding: '5px 10px', whiteSpace: 'normal', alignSelf: 'flex-start' }}>{[solar.data.stale, solar.data.error && `The last fetch failed: ${solar.data.error}`].filter(Boolean).join('. ')}.</div>}
          </>
        )}
    </section>
  );
  const bandsCard = (
    <section className="ss-panel" aria-label="Band conditions" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
      <h2>Band conditions right now</h2>
      {!solar.data ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>{solar.loading ? 'Loading…' : 'No band conditions yet.'}</div> : (
        <>
          <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
            <span className="ss-label" style={{ flex: 1 }}>Bands</span><span className="ss-label" style={{ width: 52, textAlign: 'center' }}>Day</span><span className="ss-label" style={{ width: 52, textAlign: 'center' }}>Night</span>
          </div>
          {solar.data.bands.map((b) => (
            <div key={b.band} style={{ display: 'flex', alignItems: 'center', gap: 10, fontSize: 13, minHeight: 28 }}>
              <span style={{ flex: 1 }}>{bandRange(b.band)}</span>
              {[b.day, b.night].map((c, i) => <span key={i} className={conditionCls(c)} style={{ width: 52, justifyContent: 'center' }}>{c ?? '?'}</span>)}
            </div>
          ))}
          {solar.data.vhf.map((v) => (
            <div key={v.name + v.location} style={{ display: 'flex', alignItems: 'center', gap: 10, fontSize: 13, minHeight: 24 }}>
              <span style={{ flex: 1 }}>{vhfLabel(v)}</span>
              <span className={v.value === 'Band Closed' ? 'ss-tag' : 'ss-tag ss-good'}>{v.value === 'Band Closed' ? 'Closed' : v.value}</span>
            </div>
          ))}
        </>
      )}
    </section>
  );

  return (
    <>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Spots &amp; Propagation</h1>
        <Seg label="Show" value={f} options={FILTERS} onChange={setF} large />
        <select className="ss-input" aria-label="Award" value={award} onChange={(e) => setAward(e.target.value)} style={{ width: 'auto' }}>{AWARDS.map((a) => <option key={a.value} value={a.value}>{a.label}</option>)}</select>
        <label className="ss-check" style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 13 }}><input type="checkbox" checked={onlyMine} onChange={(e) => setMine(e.target.checked ? '1' : '')} />My rigs can work</label>
        {f === 'needed' && !award && (
          <label className="ss-check" title="Also list calls you have never worked, in countries and bands you already have" style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 13 }}>
            <input type="checkbox" checked={newCalls} onChange={(e) => setCalls(e.target.checked ? '1' : '')} />Never contacted too
          </label>
        )}
        <div style={{ flex: 1 }} />
        <button type="button" className="ss-btn" aria-pressed={alerts.on} disabled={alerts.perm === 'unsupported'} onClick={() => alerts.set(!alerts.on)}
          title="A browser notification when a new DXCC entity or state that your rigs can work is spotted. At most one per station and band an hour, while W1GIV is open.">
          Alerts: {alerts.on ? 'on' : 'off'}</button>
        <span style={{ display: 'inline-flex', gap: 12, flexWrap: 'wrap', flexBasis: '100%' }}>{SOURCES.map((x) => {
          const s = st?.[x.key];
          const off = !!s && !s.enabled;
          const tip = !s ? '' : !s.enabled ? (x.key === 'rbn' ? 'RBN is off on the server (W1GIV_RBN=1 turns it on)' : 'Off on the server')
            : s.connected ? `Connected${s.target ? ` to ${s.target}` : ''}, last spot ${ago(s.lastSpot)}` : `Not connected${s.lastError ? `: ${s.lastError}` : ''}`;
          return (
            <label className="ss-check" key={x.key} title={tip} style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 13, color: off ? 'var(--muted)' : undefined }}>
              <input type="checkbox" checked={src[x.key] && !off} disabled={off} onChange={(e) => setOff((e.target.checked ? offList.filter((k) => k !== x.key) : [...offList, x.key]).join(','))} />{x.label}
              {s?.enabled && <span role="img" aria-label={s.connected ? 'connected' : 'not connected'} style={{ width: 6, height: 6, borderRadius: 3, background: s.connected ? 'var(--good-ink)' : 'var(--line-strong)' }} />}
            </label>
          );
        })}</span>
      </header>

      {alerts.on && alerts.perm === 'denied' && <div className="soft" role="status" style={{ padding: '8px 12px', fontSize: 13 }}>Alerts are on, but this browser blocks notifications for W1GIV. Allow them in the site settings.</div>}
      {hidden && <div className="soft" role="status" style={{ padding: '8px 12px', fontSize: 13, display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <span style={{ flex: '1 1 260px' }}>{contest.data!.unknown ? NOT_CHECKED : <>You are logging {contest.data!.title} as not assisted, so spots are hidden. <Link to="/contest">Change that in the contest log</Link>.</>}</span>
        <button type="button" className="ss-btn" onClick={() => setAnyway(true)}>Show anyway</button>
      </div>}

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        {!hidden && <section className="ss-panel" aria-label="Spots" style={{ flex: '1 1 620px', minWidth: 0, overflow: 'hidden' }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '12px 14px 6px', flexWrap: 'wrap' }}>
            <h2>Live spots</h2><span style={{ fontSize: 12, color: 'var(--muted)' }}>{noCtl ? `Tune is off. ${noCtl} Work opens the log form.` : 'Work tunes the rig and opens the log form'}</span>
            <div style={{ flex: 1 }} />
            {status.data && <span style={{ fontSize: 12, color: 'var(--muted)' }}>Last spot {ago(status.data.lastSpot)}</span>}
          </div>
          {bandList.length > 0 && (
            <div role="group" aria-label="Band activity" style={{ display: 'flex', gap: 6, padding: '4px 14px 8px', flexWrap: 'wrap' }}>
              <button type="button" className={band ? 'ss-tag' : 'ss-tag ss-info'} aria-pressed={!band} style={{ border: 0, cursor: 'pointer' }} onClick={() => setBand('')}>All bands</button>
              {bandList.map(([b, c]) => (
                <button key={b} type="button" className={band === b ? 'ss-tag ss-info' : 'ss-tag'} aria-pressed={band === b} style={{ border: 0, cursor: 'pointer' }} onClick={() => setBand(band === b ? '' : b)}>
                  {bandLabel(b)} <span className="m" style={{ fontSize: 13 }}>{c}</span>
                </button>
              ))}
            </div>
          )}
          {spots.error ? <Failed error={spots.error} retry={spots.reload} />
            : !spots.data || contest.data === undefined ? <Loading what="Loading spots" />
            : spots.data.length === 0 ? (
              <div className="ss-empty">
                {on.length === 0 ? 'Every source is switched off.'
                  : (status.data?.spots ?? 0) === 0 ? (anyConnected || !st ? 'No spots yet.' : 'No spots yet: no spot source is connected.')
                  : onlyMine && mine.length === 0 ? 'No transceiver in the rig inventory yet. Add one in Rigs.'
                  : f === 'all' ? 'No spots match these filters.' : f === 'unconfirmed' ? 'Nothing on the air right now that waits for a confirmation.' : 'Nothing on the air right now that you need.'}
                {f !== 'all' && (status.data?.spots ?? 0) > 0 && <div style={{ marginTop: 8 }}><button type="button" className="ss-btn" onClick={() => setF('all')}>Show all spots</button></div>}
              </div>
            ) : (
              <div style={{ overflowX: 'auto' }}>
                <style>{`.sp-t tr { background: var(--surface); } .sp-t tr.hot { background: var(--accent-soft); } .sp-t th, .sp-t td { padding: 7px 8px; white-space: normal; }
                  .sp-t th:first-child, .sp-t td:first-child { padding-left: 14px; }
                  /* the buttons stay in sight whatever the width */
                  .sp-t td:last-child, .sp-t th:last-child { position: sticky; right: 0; background: inherit; padding-right: 14px; white-space: nowrap; text-align: right; }
                  @media (max-width: 820px) { .sp-t th, .sp-t td { padding: 7px 5px; } .sp-t td:last-child, .sp-t th:last-child { padding-right: 10px; } }`}</style>
                <table className="ss-table sp-t" style={{ width: '100%' }}>
                  <thead><tr>{!narrow && <th>UTC</th>}<th>kHz</th><th>Call</th>{!narrow && <><th>Entity</th><th>Need</th></>}<th></th></tr></thead>
                  <tbody>
                    {spots.data.slice(0, shown).map((s) => {
                      const y = why(s), w = s.needed === 'band' && y.label === 'Country new on band' ? { ...y, label: needLabel({ award: 'DXCC', key: '', name: '', status: 'new', band: s.band }) } : y;
                      const rest = (s.awards ?? []).filter((x) => needLabel(x) !== w.label && !(s.needed === 'band' && x.award === 'DXCC'));
                      const also2 = rest.length ? `also ${needLabel(rest[0]!).replace(/^New/, 'new')}${rest.length > 1 ? ` and ${rest.length - 1} more` : ''}` : '';
                      const spotter = s.spotter.replace(/-#$/, '');
                      // RBN: count is skimmer reports in the last 15 minutes, not distinct skimmers
                      const more = s.source === 'rbn' && s.count > 1 ? ` · ${s.count} reports` : '';
                      const also = (s.sources ?? []).filter((x) => x !== s.source).map((x) => SOURCES.find((y) => y.key === x)?.label ?? x);
                      const tip = [s.parkName && `${s.park} ${s.parkName}${s.location ? ` (${s.location})` : ''}`, s.park && s.entity, s.comment, w.title].filter(Boolean).join('\n');
                      return (
                        <tr key={`${s.call}|${s.band}`} title={tip || undefined} className={s.needed === 'entity' || s.awards?.some((x) => x.status === 'new' && x.award === 'DXCC' && !x.band) ? 'hot' : undefined}>
                          {!narrow && <td className="m" style={{ color: 'var(--muted)' }}>{hhmm(s.time)}</td>}
                          <td className="m" style={{ whiteSpace: 'nowrap', fontSize: narrow ? 12 : undefined }}>{s.freq.toFixed(1)}<div style={{ fontSize: 11, color: 'var(--muted)' }}>{s.mode}</div></td>
                          <td><CallLink call={s.call} freq={s.freq / 1000} mode={s.mode} />{narrow && <div style={{ fontSize: 11, fontWeight: 400, color: 'var(--muted)', fontFamily: 'var(--font-sans)', maxWidth: 110, overflow: 'hidden', textOverflow: 'ellipsis' }}>{[s.state ?? (s.entity || 'Unknown'), s.park].filter(Boolean).join(' · ')}</div>}{narrow && <span className={w.cls} title={w.title} style={{ whiteSpace: 'normal', height: 'auto', padding: '2px 6px', lineHeight: 1.2, fontFamily: 'var(--font-sans)' }}>{w.label}</span>}</td>
                          {!narrow && <><td>{s.entity ?? <span style={{ color: 'var(--muted)' }}>Unknown</span>}{s.state && <span title={s.stateFrom === 'park' ? 'The state the park is in' : 'The state on the license, from the callsign lookup'} style={{ color: 'var(--muted)' }}> · {s.state}</span>}{s.park && <span className="m" style={{ fontSize: 11, color: 'var(--muted)' }} title={s.parkName}> · {s.park}</span>}
                            <div className="m" style={{ fontSize: 11, color: 'var(--muted)' }}>{spotter ? <>by <CallLink call={spotter} style={{ fontWeight: 400 }} /></> : null}{more}{also.length ? `, also ${also.join(', ')}` : null}</div></td>
                          <td><span className={w.cls} title={w.title}>{w.label}</span>{also2 && <div style={{ fontSize: 11, color: 'var(--muted)' }}>{also2}</div>}</td>
                          </>}
                          <td>{buttons(s)}</td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
                {spots.data.length > shown && (
                  <div style={{ display: 'flex', alignItems: 'center', gap: 10, padding: '10px 14px', borderTop: '1px solid var(--line)', fontSize: 13, color: 'var(--muted)' }}>
                    Showing {shown} of {spots.data.length}
                    <button className="ss-btn" type="button" style={{ height: 28 }} onClick={() => setShown(shown + PAGE)}>Show more</button>
                  </div>
                )}
              </div>
            )}
        </section>}

        <div style={{ flex: '0 1 380px', minWidth: 'min(300px, 100%)', display: 'flex', flexDirection: 'column', gap: 16 }}>
          <HeardCard minutes={60} size={360} bands />
          {heard.data?.enabled && heard.data.bands.length > 0 && <section className="ss-panel" aria-label="Who hears me" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
            <div style={{ display: 'flex', alignItems: 'center' }}><h2>Who hears {call}</h2><div style={{ flex: 1 }} /><span style={{ fontSize: 12, color: 'var(--muted)' }}>Last 30 min</span></div>
            {heard.error ? <Failed error={heard.error} retry={heard.reload} />
              : !heard.data ? <Loading />
              : !heard.data.enabled ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>The Reverse Beacon Network feed is off on the server, so no skimmer reports are collected.</div>
              : heard.data.bands.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>No skimmer has heard {call} in the last 30 minutes.</div>
              : (
                <div style={{ display: 'grid', gridTemplateColumns: '52px 1fr auto auto', gap: '8px 12px', fontSize: 13, alignItems: 'center' }}>
                  <span className="ss-label">Band</span><span className="ss-label">Reporters</span><span className="ss-label">Farthest</span><span className="ss-label">Best</span>
                  {heard.data.bands.map((h) => [
                    <span key={h.band + 'b'} style={{ fontWeight: 600 }}>{bandLabel(h.band)}</span>,
                    <div key={h.band + 'p'} title={`${h.reporters} reporters`} style={{ height: 8, borderRadius: 4, background: 'var(--sunken)', overflow: 'hidden' }}><div style={{ height: '100%', width: `${(h.reporters / maxHeard) * 100}%`, background: 'var(--accent-ink)' }} /></div>,
                    <span key={h.band + 'f'} className="m" style={{ fontSize: 12 }}>{h.farthestKm === null ? '' : miles(h.farthestKm)}</span>,
                    <span key={h.band + 's'} className="m" style={{ fontSize: 12 }}>{h.bestSnr === null ? '' : `${h.bestSnr > 0 ? '+' : ''}${h.bestSnr} dB`}</span>,
                  ])}
                </div>
              )}
            <div style={{ fontSize: 12, color: 'var(--muted)' }}>From Reverse Beacon Network skimmers, which hear CW and RTTY only. Distance is estimated from the skimmer's callsign area.</div>
          </section>}

          {solarCard}
          {bandsCard}
        </div>
      </div>
    </>
  );
}
