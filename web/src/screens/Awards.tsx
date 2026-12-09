// Awards: DXCC, WAS, WAZ, VUCC and contacts by rig, counted live by /api/awards for one station (the live one until
// another is picked). Each award counts what its rules allow: DXCC and WAZ every profile in the same entity, WAS the
// profiles within 50 miles, VUCC within 200 km; each tile says which. Confirmed means confirmed in LoTW.
import { useState } from 'react';
import { nextEndorsement, useLoad } from '../api';
import { dxccApi } from '../api/dxcc';
import { useApp } from '../app';
import { Failed, Loading, Seg, useNarrow } from '../components/ui';
import { band, n } from '../format';

const DXCC_CURRENT = 340;
const STATES = 'AL AK AZ AR CA CO CT DE FL GA HI ID IL IN IA KS KY LA ME MD MA MI MN MS MO MT NE NV NH NJ NM NY NC ND OH OK OR PA RI SC SD TN TX UT VT VA WA WV WI WY'.split(' ');
const BANDS = ['2190M', '630M', '160M', '80M', '60M', '40M', '30M', '20M', '17M', '15M', '12M', '10M', '6M', '4M', '2M', '1.25M', '70CM', '33CM', '23CM', '13CM'];
const bandIdx = (b: string) => { const i = BANDS.indexOf(b.toUpperCase()); return i < 0 ? 99 : i; };
type Basis = 'Confirmed' | 'Worked';
const plural = (x: number, one: string) => `${n(x)} ${one}${x === 1 ? '' : 's'}`;

function Tile({ name, conf, worked, goal, tag, next, scope }: { name: string; conf: number; worked: number; goal: number; tag: React.ReactNode; next: string; scope?: string }) {
  const cp = Math.min(100, (conf / goal) * 100), wp = Math.min(100, (worked / goal) * 100);
  return (
    <div className="card" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 8, minWidth: 0 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}><span className="lbl">{name}</span><div style={{ flex: 1 }} />{tag}</div>
      <div style={{ display: 'flex', alignItems: 'baseline', gap: 6, flexWrap: 'wrap' }}>
        <span className="m" style={{ fontSize: 28, fontWeight: 600 }}>{n(conf)}</span>
        <span style={{ fontSize: 13, color: 'var(--muted)' }}>of {n(goal)} · {n(worked)} worked</span>
      </div>
      <div role="img" aria-label={`${conf} confirmed, ${worked} worked, of ${goal}`} style={{ height: 6, borderRadius: 3, background: '#EEEEF0', position: 'relative', overflow: 'hidden' }}>
        <div style={{ position: 'absolute', left: 0, top: 0, bottom: 0, width: `${wp}%`, background: '#B9D5F6' }} />
        <div style={{ position: 'absolute', left: 0, top: 0, bottom: 0, width: `${cp}%`, background: 'var(--blue)' }} />
      </div>
      <div style={{ fontSize: 12, color: 'var(--muted)' }}>{next}</div>
      {scope && <div style={{ fontSize: 11, color: 'var(--muted)' }}>{scope}</div>}
    </div>
  );
}


const legend = (bg: string, label: string, border?: string) => (
  <span style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--ink2)' }}>
    <span style={{ width: 10, height: 10, borderRadius: 3, background: bg, border, boxSizing: 'border-box' }} />{label}
  </span>
);

export default function Awards() {
  const { stations } = useApp();
  // the live station until another is picked: each award then counts the profiles its own rules allow
  const [picked, setStation] = useState<string | null>(null);
  const station = picked ?? '';
  const [basis, setBasis] = useState<Basis>('Confirmed');
  const narrow = useNarrow();
  const aw = useLoad(() => dxccApi.awards(station || undefined), [station]);
  const d = aw.data;

  const dx = d?.dxcc;
  const nextDx = dx ? (dx.confirmed < 100 ? `${100 - dx.confirmed} more confirmed for the DXCC award` : dx.confirmed >= DXCC_CURRENT ? 'Every current entity confirmed' : `Next endorsement at ${nextEndorsement(dx.confirmed)}`) : '';
  const nameOf = (id: string) => stations.find((s) => s.id === id)?.name ?? id;
  const scopeLine = (k: 'dxcc' | 'was' | 'waz' | 'vucc') => {
    const sc = d?.scope?.[k];
    if (!sc) return undefined;
    return `${sc.rule}: ${sc.stations.map(nameOf).join(', ')}`;
  };
  const derived = new Set((d?.was.states ?? []).filter((s) => s.derived).map((s) => s.state));
  // WAS for one band and/or mode group (ARRL endorsements), from the per band and mode counts
  const [wasBand, setWasBand] = useState('');
  const [wasMode, setWasMode] = useState('');
  const combos = d?.was.combos ?? {};
  const wasBands = [...new Set(Object.keys(combos).map((k) => k.split('|')[0]!))].sort((a, b) => bandIdx(a) - bandIdx(b));
  const wasModes = [...new Set(Object.keys(combos).map((k) => k.split('|')[1]!))].sort();
  const wasList = !wasBand && !wasMode ? d?.was.states ?? []
    : Object.entries(combos).filter(([k]) => { const [b, m] = k.split('|'); return (!wasBand || b === wasBand) && (wasMode ? m === wasMode : m !== 'FT8'); }).flatMap(([, v]) => v);
  const conf = new Set(wasList.filter((s) => s.confirmed).map((s) => s.state));
  const worked = new Set(wasList.map((s) => s.state));
  const wasConf = STATES.filter((s) => conf.has(s)).length, wasWorked = STATES.filter((s) => worked.has(s)).length;
  const needed = STATES.filter((s) => !worked.has(s)), waiting = STATES.filter((s) => worked.has(s) && !conf.has(s));
  const bandRows = dx ? Object.entries(dx.byBand).sort(([a], [b]) => bandIdx(a) - bandIdx(b)) : [];
  const entities = (dx?.entities ?? []).filter((e) => basis === 'Worked' || e.confirmed)
    .slice().sort((a, b) => (a.country || '~').localeCompare(b.country || '~'));
  const rigs = d?.rigs ?? [];
  const maxRig = Math.max(1, ...rigs.map((r) => r.qsos));
  // VUCC: the band with the most grids (6 m when nothing above 6 m has a grid yet).
  const vuccBand = d ? Object.entries(d.vucc).sort(([a, x], [b, y]) => y.worked - x.worked || bandIdx(a) - bandIdx(b))[0] : undefined;
  const vucc = vuccBand ? { band: vuccBand[0], ...vuccBand[1] } : { band: '6M', worked: 0, confirmed: 0, goal: 100, grids: [] };
  const vuccWaiting = vucc.grids.filter((g) => !g.confirmed).length;
  const zConf = new Set(d?.waz.zones.filter((z) => z.confirmed).map((z) => z.zone));
  const zWorked = new Set(d?.waz.zones.map((z) => z.zone));
  const zNeeded = Array.from({ length: 40 }, (_, i) => i + 1).filter((z) => !zWorked.has(z));
  const zWaiting = [...zWorked].filter((z) => !zConf.has(z)).sort((a, b) => a - b);
  const list = (xs: (string | number)[], max = 6) => `${xs.slice(0, max).join(', ')}${xs.length > max ? ` and ${xs.length - max} more` : ''}`;

  return (
    <>
      <style>{`
        .aw-t th { text-align: right; padding: 6px 10px; } .aw-t td { text-align: right; padding: 6px 10px; }
        .aw-t th:first-child, .aw-t td:first-child { text-align: left; }
        .aw-states { display: grid; grid-template-columns: repeat(10, minmax(0, 1fr)); gap: 6px; }
        @media (max-width: 560px) { .aw-states { grid-template-columns: repeat(6, minmax(0, 1fr)); } }
        .aw-tiles { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 12px; }
        @media (max-width: 1100px) { .aw-tiles { grid-template-columns: repeat(2, minmax(0, 1fr)); } }
        @media (max-width: 560px) { .aw-tiles { grid-template-columns: minmax(0, 1fr); } }
      `}</style>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Awards</h1>
        <label className="btn" style={{ paddingRight: 6 }}>
          <span style={{ color: 'var(--muted)' }}>Counting from</span>
          <select aria-label="Station" value={station} onChange={(e) => setStation(e.target.value)}
            style={{ border: 0, background: 'transparent', font: 'inherit', fontSize: 13, fontWeight: 500, color: 'var(--ink)', cursor: 'pointer', padding: 0, maxWidth: 240 }}>
            <option value="">Live station{d?.station ? ` (${nameOf(d.station)})` : ''}</option>
            {stations.map((s) => <option key={s.id} value={s.id}>{s.name} · {s.grid}</option>)}
          </select>
        </label>
        <Seg label="Status" large value={basis} options={['Confirmed', 'Worked'] as const} onChange={setBasis} />
        <div style={{ flex: 1 }} />
        {d && <span style={{ fontSize: 13, color: 'var(--muted)' }}>{n(d.totals.qsos)} contacts · {n(d.totals.confirmed)} confirmed · {plural(d.totals.bands, 'band')} · {plural(d.totals.modes, 'mode')}</span>}
      </header>

      {aw.error ? <section className="card"><Failed error={aw.error} retry={aw.reload} /></section> : !d || !dx ? <section className="card"><Loading /></section> : (
        <>
          <div className="aw-tiles">
            <Tile name="DXCC MIXED" conf={dx.confirmed} worked={dx.worked} goal={DXCC_CURRENT}
              tag={dx.confirmed >= 100 ? <span className="chip ok" title="Enough LoTW confirmations to apply">Qualifies</span> : <span className="chip info">In progress</span>} next={nextDx} scope={scopeLine('dxcc')} />
            <Tile name="WORKED ALL STATES" conf={wasConf} worked={wasWorked} goal={50}
              tag={wasConf >= 50 ? <span className="chip ok" title="Enough LoTW confirmations to apply">Qualifies</span> : <span className="chip warn">{50 - wasConf} to go</span>}
              next={needed.length ? `${needed.slice(0, 6).join(', ')}${needed.length > 6 ? ` and ${needed.length - 6} more` : ''} still needed` : waiting.length ? `${waiting.join(', ')} worked, awaiting QSL` : 'All 50 states confirmed'} scope={scopeLine('was')} />
            <Tile name={`VUCC · ${band(vucc.band).toUpperCase()}`} conf={vucc.confirmed} worked={vucc.worked} goal={vucc.goal}
              tag={vucc.confirmed >= vucc.goal ? <span className="chip ok" title="Enough LoTW confirmations to apply">Qualifies</span> : <span className="chip info">{vucc.goal - vucc.confirmed} to go</span>}
              next={vucc.worked === 0 ? `No grids logged on ${band(vucc.band)} yet` : vuccWaiting ? `${vuccWaiting} ${vuccWaiting === 1 ? 'grid' : 'grids'} awaiting confirmation` : 'Every worked grid confirmed'} scope={scopeLine('vucc')} />
            <Tile name="WAZ" conf={zConf.size} worked={zWorked.size} goal={40}
              tag={zConf.size >= 40 ? <span className="chip ok" title="Enough LoTW confirmations to apply">Qualifies</span> : <span className="chip warn">{40 - zConf.size} to go</span>}
              next={zNeeded.length ? `${zNeeded.length === 40 ? 'No zones worked yet' : `Zones ${list(zNeeded)} never worked`}` : zWaiting.length ? `Zones ${list(zWaiting)} awaiting QSL` : 'All 40 zones confirmed'} scope={scopeLine('waz')} />
          </div>

          <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
            <div style={{ flex: '1 1 520px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 16 }}>
              <section className="card" aria-label="Worked All States" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
                  <h2>Worked All States</h2>
                  <select className="inp" aria-label="WAS band" value={wasBand} onChange={(e) => setWasBand(e.target.value)}><option value="">All bands</option>{wasBands.map((b) => <option key={b} value={b}>{b.toLowerCase()}</option>)}</select>
                  <select className="inp" aria-label="WAS mode" value={wasMode} onChange={(e) => setWasMode(e.target.value)}><option value="">All modes</option>{wasModes.map((m) => <option key={m} value={m}>{m === 'DATA' ? 'Digital' : m === 'PHONE' ? 'Phone' : m}</option>)}</select>
                  <div style={{ flex: 1 }} />
                  {legend('var(--blue)', 'Confirmed')}{legend('#B9D5F6', 'Worked')}{legend('transparent', 'Needed', '1.5px solid #C7C7CC')}
                </div>
                <div className="aw-states">
                  {STATES.map((s) => {
                    const st = conf.has(s) ? { background: 'var(--blue)', color: '#fff', border: '1.5px solid var(--blue)' }
                      : worked.has(s) ? { background: '#B9D5F6', color: '#0B3E78', border: '1.5px solid #B9D5F6' }
                        : { background: '#fff', color: 'var(--ink2)', border: '1.5px solid #C7C7CC' };
                    return <div key={s} className="m" title={`${s}: ${conf.has(s) ? 'confirmed' : worked.has(s) ? (derived.has(s) ? 'worked; the state comes from the callsign lookup, not the QSO' : 'worked, not confirmed') : 'needed'}`}
                      style={{ height: 34, borderRadius: 7, display: 'flex', alignItems: 'center', justifyContent: 'center', fontSize: 12, fontWeight: 600, boxSizing: 'border-box', ...st }}>{s}</div>;
                  })}
                </div>
                <div style={{ fontSize: 13, color: 'var(--ink2)' }}>
                  {needed.length ? <>Needed: <span style={{ fontWeight: 600 }}>{needed.join(', ')}</span>. </> : 'Every state worked. '}
                  {waiting.length ? <>Worked, awaiting QSL: {waiting.join(', ')}.</> : needed.length ? '' : 'All confirmed.'}
                  {derived.size > 0 && <span style={{ color: 'var(--muted)' }}> {[...derived].sort().join(', ')}: the state comes from the callsign lookup, so it counts as worked only.</span>}
                  {!!d.busted && <span style={{ color: 'var(--muted)' }}> {plural(d.busted, 'busted call')} left out.</span>}
                </div>
              </section>

              <section className="card" aria-label="DXCC entities" style={{ overflow: 'hidden' }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '14px 16px 6px', flexWrap: 'wrap' }}>
                  <h2>DXCC entities · {basis.toLowerCase()}</h2><div style={{ flex: 1 }} />
                  <span style={{ fontSize: 12, color: 'var(--muted)' }}>{n(entities.length)} {entities.length === 1 ? 'entity' : 'entities'}</span>
                </div>
                {entities.length === 0 ? <div className="empty">No {basis.toLowerCase()} entities for this station.</div> : (
                  <div style={{ maxHeight: 420, overflowY: 'auto', overflowX: 'auto' }}>
                    <table>
                      <thead><tr><th>Entity</th>{!narrow && <th>DXCC</th>}<th>Bands</th><th>Status</th></tr></thead>
                      <tbody>
                        {entities.map((e) => (
                          <tr key={e.dxcc}>
                            <td style={{ fontWeight: 500, whiteSpace: 'normal' }}>{e.country || `DXCC ${e.dxcc}`}</td>
                            {!narrow && <td className="m" style={{ color: 'var(--muted)' }}>{e.dxcc}</td>}
                            <td style={{ color: 'var(--ink2)', whiteSpace: 'normal', minWidth: narrow ? 90 : 160 }}>{e.bands.slice().sort((a, b) => bandIdx(a) - bandIdx(b)).map(band).join(', ')}</td>
                            <td style={{ whiteSpace: 'nowrap' }}><span className={e.confirmed ? 'chip ok' : 'chip warn'}>{e.confirmed ? 'Confirmed' : 'Worked'}</span>
                              {!e.confirmed && e.fromCall && <span className="chip" style={{ marginLeft: 4 }} title="No QSO with this entity carries a DXCC field: it comes from the callsign prefix. Check the QSO.">From the call</span>}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                )}
              </section>
            </div>

            <div style={{ flex: '0 1 420px', minWidth: 'min(320px, 100%)', display: 'flex', flexDirection: 'column', gap: 16 }}>
              <section className="card" aria-label="DXCC by band" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 8 }}>
                <h2>DXCC by band · {basis.toLowerCase()}</h2>
                {bandRows.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>No entities counted yet.</div> : (
                  <table className="aw-t">
                    <thead><tr><th>Band</th><th>Worked</th><th>Confirmed</th><th>Progress</th></tr></thead>
                    <tbody>
                      {bandRows.map(([b, c]) => (
                        <tr key={b}>
                          <td style={{ fontWeight: 500 }}>{band(b)}</td>
                          <td className="m" style={{ fontWeight: basis === 'Worked' ? 600 : undefined }}>{c.worked}</td>
                          <td className="m" style={{ fontWeight: basis === 'Confirmed' ? 600 : undefined }}>{c.confirmed}</td>
                          <td style={{ width: 110 }}>
                            <div style={{ height: 6, borderRadius: 3, background: '#EEEEF0', overflow: 'hidden' }}>
                              <div style={{ height: '100%', width: `${Math.min(100, ((basis === 'Worked' ? c.worked : c.confirmed) / DXCC_CURRENT) * 100)}%`, background: 'var(--blue)', minWidth: 2 }} />
                            </div>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                )}
              </section>

              <section className="card" aria-label="By rig" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 10 }}>
                <h2>Contacts by rig</h2>
                {rigs.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>No contacts yet.</div> : rigs.map(({ rig, qsos }) => (
                  <div key={rig ?? ''} style={{ display: 'flex', alignItems: 'center', gap: 10, fontSize: 13 }}>
                    <span style={{ width: 84, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', color: rig ? undefined : 'var(--muted)' }} title={rig ?? 'No rig recorded'}>{rig ?? 'Not recorded'}</span>
                    <div style={{ flex: 1, height: 8, borderRadius: 4, background: '#EEEEF0', overflow: 'hidden' }}><div style={{ height: '100%', width: `${Math.max(2, (qsos / maxRig) * 100)}%`, background: 'var(--blue)', borderRadius: 4 }} /></div>
                    <span className="m" style={{ width: 44, textAlign: 'right' }}>{n(qsos)}</span>
                  </div>
                ))}
              </section>
            </div>
          </div>
        </>
      )}
    </>
  );
}
