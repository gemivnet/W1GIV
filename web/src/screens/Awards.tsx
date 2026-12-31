// Awards: DXCC, WAS, WAZ, VUCC, counted live by /api/awards for one station (the live one until
// another is picked). Each award counts what its rules allow: DXCC and WAZ every profile in the same entity, WAS the
// profiles within 50 miles, VUCC within 124 miles; each tile says which. Confirmed means confirmed in LoTW, QRZ or either, as picked. Every state,
// entity, zone and grid opens what is behind it: the contacts, and who is on the air now that would fill it.
import { useQueryState } from '../router';
import { useState } from 'react';
import { awardsApi, type AwardKind, type Via } from '../api/awards';
import { AwardDetail } from '../components/awards/AwardDetail';
import { nextEndorsement, useLoad } from '../api';
import { dxccApi } from '../api/dxcc';
import { liveStation, useApp } from '../app';
import { Failed, Loading, Seg, useNarrow } from '../components/ui';
import { band, n } from '../format';

const DXCC_CURRENT = 340;
const STATES = 'AL AK AZ AR CA CO CT DE FL GA HI ID IL IN IA KS KY LA ME MD MA MI MN MS MO MT NE NV NH NJ NM NY NC ND OH OK OR PA RI SC SD TN TX UT VT VA WA WV WI WY'.split(' ');
const BANDS = ['2190M', '630M', '160M', '80M', '60M', '40M', '30M', '20M', '17M', '15M', '12M', '10M', '6M', '4M', '2M', '1.25M', '70CM', '33CM', '23CM', '13CM'];
const bandIdx = (b: string) => { const i = BANDS.indexOf(b.toUpperCase()); return i < 0 ? 99 : i; };
const DX_SHOW = [{ value: 'worked', label: 'Worked' }, { value: 'waiting', label: 'Not confirmed' }, { value: 'confirmed', label: 'Confirmed' }, { value: 'missing', label: 'Missing' }];
const VIA: { value: Via; label: string }[] = [{ value: 'lotw', label: 'LoTW' }, { value: 'qrz', label: 'QRZ' }, { value: 'both', label: 'Either' }]; // 'both' is the stored value: a confirmation from either one counts
const VIA_KEY = 'awards.via';
const plural = (x: number, one: string) => `${n(x)} ${one}${x === 1 ? '' : 's'}`;

function Tile({ name, conf, worked, goal, tag, next, scope }: { name: string; conf: number; worked: number; goal: number; tag: React.ReactNode; next: string; scope?: string }) {
  const cp = Math.min(100, (conf / goal) * 100), wp = Math.min(100, (worked / goal) * 100);
  return (
    <div className="ss-panel" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 8, minWidth: 0 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}><span className="ss-label">{name}</span><div style={{ flex: 1 }} />{tag}</div>
      <div style={{ display: 'flex', alignItems: 'baseline', gap: 6, flexWrap: 'wrap' }}>
        <span className="m" style={{ fontSize: 28, fontWeight: 600 }}>{n(conf)}</span>
        <span style={{ fontSize: 13, color: 'var(--muted)' }}>of {n(goal)} · {n(worked)} worked</span>
      </div>
      <div role="img" aria-label={`${conf} confirmed, ${worked} worked, of ${goal}`} style={{ height: 6, borderRadius: 3, background: 'var(--sunken)', position: 'relative', overflow: 'hidden' }}>
        <div style={{ position: 'absolute', left: 0, top: 0, bottom: 0, width: `${wp}%`, background: 'var(--worked)' }} />
        <div style={{ position: 'absolute', left: 0, top: 0, bottom: 0, width: `${cp}%`, background: 'var(--accent-ink)' }} />
      </div>
      <div style={{ fontSize: 12, color: 'var(--muted)' }}>{next}</div>
      {scope && <div style={{ fontSize: 11, color: 'var(--muted)' }}>{scope}</div>}
    </div>
  );
}


const legend = (bg: string, label: string, border?: string) => (
  <span style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--ink-2)' }}>
    <span style={{ width: 10, height: 10, borderRadius: 3, background: bg, border, boxSizing: 'border-box' }} />{label}
  </span>
);

export default function Awards() {
  const { stations } = useApp();
  const live = liveStation(stations);
  // the live station until another is picked: each award then counts the profiles its own rules allow
  const [station, setStation] = useQueryState('station', '');
  // what is open: "state:OH", "dxcc:291", "zone:4", "grid:DM79:6M"
  const [pick, setPick] = useQueryState('pick', '');
  const [dxShow, setDxShow] = useQueryState('dxcc', 'worked');
  const [find, setFind] = useState('');
  const miss = useLoad(() => awardsApi.missing(station || undefined), [station]);
  const narrow = useNarrow();
  // whose confirmations count; the last choice is remembered in this browser
  const [via, setVia] = useState<Via>(() => VIA.find((x) => x.value === localStorage.getItem(VIA_KEY))?.value ?? 'lotw');
  const pickVia = (v: string) => { setVia(v as Via); localStorage.setItem(VIA_KEY, v); };
  const enough = via === 'lotw' ? 'Enough LoTW confirmations to apply' : 'The ARRL awards and WAZ take LoTW confirmations, not QRZ ones: switch to LoTW to see what you can apply with';
  const aw = useLoad(() => dxccApi.awards(station || undefined, via), [station, via]);
  const d = aw.data;

  const dx = d?.dxcc;
  const nextDx = dx ? (dx.confirmed < 100 ? `${100 - dx.confirmed} more confirmed for the DXCC award` : dx.confirmed >= DXCC_CURRENT ? 'Every current entity confirmed' : `${nextEndorsement(dx.confirmed) - dx.confirmed} more confirmed for the ${nextEndorsement(dx.confirmed)} endorsement`) : '';
  const dxWaiting = dx ? dx.worked - dx.confirmed : 0;
  const nameOf = (id: string) => stations.find((s) => s.id === id)?.name ?? id;
  const scopeLine = (k: 'dxcc' | 'was' | 'waz' | 'vucc') => {
    const sc = d?.scope?.[k];
    if (!sc) return undefined;
    return `${sc.rule}: ${sc.stations.map(nameOf).join(', ')}`;
  };
  const derived = new Set((d?.was.states ?? []).filter((s) => s.derived).map((s) => s.state));
  // WAS for one band and/or mode group (ARRL endorsements), from the per band and mode counts
  const [wasBand, setWasBand] = useQueryState('wasband', '');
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
  const missing = dxShow === 'missing';
  const has = (t: string) => t.toLowerCase().includes(find.trim().toLowerCase());
  const entities = (dx?.entities ?? []).filter((e) => (dxShow === 'waiting' ? !e.confirmed : dxShow === 'confirmed' ? e.confirmed : true) && has(`${e.country} ${e.dxcc}`))
    .slice().sort((a, b) => (a.country || '~').localeCompare(b.country || '~'));
  const missList = (miss.data?.entities ?? []).filter((e) => has(`${e.country} ${e.prefix}`));
  const stateBand = new Map<string, { w: Set<string>; c: Set<string> }>();
  for (const [k, list] of Object.entries(combos)) {
    const [b, m] = k.split('|') as [string, string];
    if (m === 'FT8') continue; // already inside the digital group
    const x = stateBand.get(b) ?? { w: new Set<string>(), c: new Set<string>() };
    for (const st of list) if (STATES.includes(st.state)) { x.w.add(st.state); if (st.confirmed) x.c.add(st.state); }
    stateBand.set(b, x);
  }
  // VUCC: the band with the most grids (6m when nothing above it has a grid yet).
  const vuccBand = d ? Object.entries(d.vucc).sort(([a, x], [b, y]) => y.worked - x.worked || bandIdx(a) - bandIdx(b))[0] : undefined;
  const [vuccPick, setVuccPick] = useQueryState('vucc', '');
  const vucc = d?.vucc[vuccPick] ? { band: vuccPick, ...d.vucc[vuccPick]! } : vuccBand ? { band: vuccBand[0], ...vuccBand[1] } : { band: '6M', worked: 0, confirmed: 0, goal: 100, grids: [] };
  const vuccWaiting = vucc.grids.filter((g) => !g.confirmed).length;
  const zConf = new Set(d?.waz.zones.filter((z) => z.confirmed).map((z) => z.zone));
  const zWorked = new Set(d?.waz.zones.map((z) => z.zone));
  const zNeeded = Array.from({ length: 40 }, (_, i) => i + 1).filter((z) => !zWorked.has(z));
  const zWaiting = [...zWorked].filter((z) => !zConf.has(z)).sort((a, b) => a - b);
  const [pk, pkey, pband] = pick.split(':') as [AwardKind, string | undefined, string | undefined];
  const open = pkey && ['dxcc', 'state', 'zone', 'grid'].includes(pk) ? { kind: pk, k: pkey } : undefined;
  const openName = !open ? '' : open.kind === 'dxcc' ? dx?.entities.find((e) => e.dxcc === open.k)?.country || miss.data?.entities.find((e) => e.dxcc === open.k)?.country || `DXCC ${open.k}` : open.kind === 'zone' ? `Zone ${open.k}` : open.k;
  const openBand = !open ? undefined : open.kind === 'grid' ? pband : open.kind === 'state' ? wasBand || undefined : undefined;
  const list = (xs: (string | number)[], max = 6) => `${xs.slice(0, max).join(', ')}${xs.length > max ? ` and ${xs.length - max} more` : ''}`;

  return (
    <>
      <style>{`
        .aw-t th { text-align: right; padding: 6px 10px; } .aw-t td { text-align: right; padding: 6px 10px; }
        .aw-t th:first-child, .aw-t td:first-child { text-align: left; }
        .aw-states { display: grid; grid-template-columns: repeat(10, minmax(0, 1fr)); gap: 6px; }
        @media (max-width: 560px) { .aw-states { grid-template-columns: repeat(6, minmax(0, 1fr)); } }
        .aw-cell { height: 34px; min-width: 0; padding: 0; border-radius: var(--radius-md); font-size: 12px; font-weight: 600; box-sizing: border-box; cursor: pointer; }
        .aw-cell[aria-pressed=true] { outline: 2px solid var(--ink); outline-offset: 1px; }
        .aw-link { border: 0; background: none; padding: 0; font: inherit; font-weight: 500; color: var(--accent-ink); cursor: pointer; text-align: left; }
        .aw-tiles { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 12px; }
        @media (max-width: 1100px) { .aw-tiles { grid-template-columns: repeat(2, minmax(0, 1fr)); } }
        @media (max-width: 560px) { .aw-tiles { grid-template-columns: minmax(0, 1fr); } }
      `}</style>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Awards</h1>
        <label className="ss-btn" style={{ paddingRight: 6 }}>
          <span style={{ color: 'var(--muted)' }}>Counting from</span>
          <select aria-label="Station" value={station} onChange={(e) => setStation(e.target.value)}
            style={{ border: 0, background: 'transparent', font: 'inherit', fontSize: 13, fontWeight: 500, color: 'var(--ink)', cursor: 'pointer', padding: 0, maxWidth: 240 }}>
            <option value="">Live station{live ? ` (${live.name})` : ''}</option>
            {stations.map((s) => <option key={s.id} value={s.id}>{s.name} · {s.grid}</option>)}
          </select>
        </label>
        <span style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 13, color: 'var(--muted)' }} title="Whose confirmations count. Either: one from LoTW or QRZ is enough.">Confirmed by <Seg label="Confirmed by" value={via} options={VIA} onChange={pickVia} /></span>
        <div style={{ flex: 1 }} />
        {d && <span style={{ fontSize: 13, color: 'var(--muted)' }}>{n(d.totals.qsos)} contacts · {n(d.totals.confirmed)} confirmed · {plural(d.totals.bands, 'band')} · {plural(d.totals.modes, 'mode')}</span>}
      </header>

      {aw.error ? <section className="ss-panel"><Failed error={aw.error} retry={aw.reload} /></section> : !d || !dx ? <section className="ss-panel"><Loading /></section> : (
        <>
          <div className="aw-tiles">
            <Tile name="DXCC mixed" conf={dx.confirmed} worked={dx.worked} goal={DXCC_CURRENT}
              tag={dx.confirmed >= 100 ? <span className="ss-tag ss-good" title={enough}>{via === 'lotw' ? 'Qualifies' : 'Goal reached'}</span> : <span className="ss-tag ss-info">In progress</span>} next={`${nextDx}${dxWaiting ? `. ${n(dxWaiting)} worked and waiting for a confirmation` : ''}`} scope={scopeLine('dxcc')} />
            <Tile name="Worked All States" conf={wasConf} worked={wasWorked} goal={50}
              tag={wasConf >= 50 ? <span className="ss-tag ss-good" title={enough}>{via === 'lotw' ? 'Qualifies' : 'Goal reached'}</span> : <span className="ss-tag ss-warn">{50 - wasConf} to go</span>}
              next={needed.length ? `${needed.slice(0, 6).join(', ')}${needed.length > 6 ? ` and ${needed.length - 6} more` : ''} still needed${waiting.length ? `. ${waiting.length} waiting for a confirmation` : ''}` : waiting.length ? `${waiting.join(', ')} worked, waiting for a confirmation` : 'All 50 states confirmed'} scope={scopeLine('was')} />
            <Tile name={`VUCC · ${band(vucc.band).toUpperCase()}`} conf={vucc.confirmed} worked={vucc.worked} goal={vucc.goal}
              tag={vucc.confirmed >= vucc.goal ? <span className="ss-tag ss-good" title={enough}>{via === 'lotw' ? 'Qualifies' : 'Goal reached'}</span> : <span className="ss-tag ss-info">{vucc.goal - vucc.confirmed} to go</span>}
              next={vucc.worked === 0 ? `No grids logged on ${band(vucc.band)} yet` : vuccWaiting ? `${vuccWaiting} ${vuccWaiting === 1 ? 'grid' : 'grids'} waiting for a confirmation` : 'Every worked grid confirmed'} scope={scopeLine('vucc')} />
            <Tile name="WAZ" conf={zConf.size} worked={zWorked.size} goal={40}
              tag={zConf.size >= 40 ? <span className="ss-tag ss-good" title={enough}>{via === 'lotw' ? 'Qualifies' : 'Goal reached'}</span> : <span className="ss-tag ss-warn">{40 - zConf.size} to go</span>}
              next={zNeeded.length ? `${zNeeded.length === 40 ? 'No zones worked yet' : `Zones ${list(zNeeded)} never worked${zWaiting.length ? `. ${n(zWaiting.length)} waiting for a confirmation` : ''}`}` : zWaiting.length ? `Zones ${list(zWaiting)} waiting for a confirmation` : 'All 40 zones confirmed'} scope={scopeLine('waz')} />
          </div>

          {via !== 'lotw' && <div style={{ fontSize: 13, color: 'var(--muted)' }}>{via === 'both' ? 'Counting a contact confirmed by LoTW or QRZ.' : 'Counting only contacts confirmed on QRZ.'} DXCC, WAS, VUCC and WAZ applications take LoTW confirmations, not QRZ ones. QRZ confirmations count for QRZ's own awards.</div>}
          {open ? <AwardDetail kind={open.kind} k={open.k} name={openName} band={openBand} station={station || undefined} via={via} stationName={nameOf(d.station ?? station)} close={() => setPick('')} />
            : <div style={{ fontSize: 13, color: 'var(--muted)' }}>Tap a state, entity, zone or grid to see who is on the air for it now and the contacts behind it.</div>}

          <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
            <div style={{ flex: '1 1 520px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 16 }}>
              <section className="ss-panel" aria-label="Worked All States" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
                  <h2>Worked All States</h2>
                  <select className="ss-input" aria-label="WAS band" style={{ width: 'auto' }} value={wasBand} onChange={(e) => setWasBand(e.target.value)}><option value="">All bands</option>{wasBands.map((b) => <option key={b} value={b}>{b.toLowerCase()}</option>)}</select>
                  <select className="ss-input" aria-label="WAS mode" style={{ width: 'auto' }} value={wasMode} onChange={(e) => setWasMode(e.target.value)}><option value="">All modes</option>{wasModes.map((m) => <option key={m} value={m}>{m === 'DATA' ? 'Digital' : m === 'PHONE' ? 'Phone' : m}</option>)}</select>
                  <div style={{ flex: 1 }} />
                  {legend('var(--accent-ink)', 'Confirmed')}{legend('var(--worked)', 'Worked')}{legend('transparent', 'Needed', '1.5px solid var(--line-strong)')}
                </div>
                <div className="aw-states">
                  {STATES.map((s) => {
                    const st = conf.has(s) ? { background: 'var(--accent-ink)', color: 'var(--surface)', border: '1.5px solid var(--accent-ink)' }
                      : worked.has(s) ? { background: 'var(--worked)', color: 'var(--worked-ink)', border: '1.5px solid var(--worked)' }
                        : { background: 'var(--surface)', color: 'var(--ink-2)', border: '1.5px solid var(--line-strong)' };
                    return <button type="button" key={s} aria-pressed={pick === `state:${s}`} onClick={() => setPick(`state:${s}`)} className="m aw-cell" title={`${s}: ${conf.has(s) ? 'confirmed' : worked.has(s) ? (derived.has(s) ? 'worked; the state comes from the callsign lookup, not the QSO' : 'worked, not confirmed') : 'needed'}`}
                      style={st}>{s}</button>;
                  })}
                </div>
                <div style={{ fontSize: 13, color: 'var(--ink-2)' }}>
                  {derived.size > 0 && <span style={{ color: 'var(--muted)' }}>{[...derived].sort().join(', ')}: the state comes from the callsign lookup, so it counts as worked only.</span>}
                  {!!d.busted && <span style={{ color: 'var(--muted)' }}> {plural(d.busted, 'busted call')} left out.</span>}
                </div>
              </section>

              <section className="ss-panel" aria-label="DXCC entities" style={{ overflow: 'hidden' }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '14px 16px 8px', flexWrap: 'wrap' }}>
                  <h2>DXCC entities</h2>
                  <Seg label="DXCC status" value={DX_SHOW.some((x) => x.value === dxShow) ? dxShow : 'worked'} options={DX_SHOW} onChange={setDxShow} />
                  <input className="ss-input ss-input-sm" aria-label="Find an entity" placeholder="Find" value={find} onChange={(e) => setFind(e.target.value)} style={{ width: 120 }} />
                  <div style={{ flex: 1 }} />
                  <span style={{ fontSize: 12, color: 'var(--muted)' }}>{n(missing ? missList.length : entities.length)} {(missing ? missList.length : entities.length) === 1 ? 'entity' : 'entities'}</span>
                </div>
                {missing ? (
                  miss.error ? <Failed error={miss.error} retry={miss.reload} /> : !miss.data ? <Loading /> : missList.length === 0 ? <div className="ss-empty">{find ? 'No missing entity matches.' : 'Every current entity is worked.'}</div> : (
                    <div style={{ maxHeight: 420, overflowY: 'auto', overflowX: 'auto' }}>
                      <table className="ss-table">
                        <thead><tr><th>Entity</th><th>Prefix</th>{!narrow && <th>Continent</th>}<th>Zone</th></tr></thead>
                        <tbody>{missList.map((e) => (
                          <tr key={e.dxcc}><td style={{ whiteSpace: 'normal' }}><button type="button" className="aw-link" onClick={() => setPick(`dxcc:${e.dxcc}`)}>{e.country}</button></td><td className="m">{e.prefix}</td>{!narrow && <td>{e.cont}</td>}<td className="m">{e.cqz}</td></tr>
                        ))}</tbody>
                      </table>
                    </div>
                  )
                ) : entities.length === 0 ? <div className="ss-empty">{find ? 'No entity matches.' : dxShow === 'waiting' ? 'Every worked entity is confirmed.' : 'No entities for this station yet.'}</div> : (
                  <div style={{ maxHeight: 420, overflowY: 'auto', overflowX: 'auto' }}>
                    <table className="ss-table">
                      <thead><tr><th>Entity</th><th>Bands</th><th>Status</th></tr></thead>
                      <tbody>
                        {entities.map((e) => {
                          const cb = (e as { confirmedBands?: string[] }).confirmedBands ?? [];
                          return (
                            <tr key={e.dxcc}>
                              <td style={{ whiteSpace: 'normal' }}><button type="button" className="aw-link" onClick={() => setPick(`dxcc:${e.dxcc}`)}>{e.country || `DXCC ${e.dxcc}`}</button></td>
                              <td style={{ whiteSpace: 'normal', minWidth: narrow ? 90 : 160 }}>{e.bands.slice().sort((a, b) => bandIdx(a) - bandIdx(b)).map((b, i) => <span key={b} title={cb.includes(b) ? 'Confirmed' : 'Worked, not confirmed'} style={{ color: cb.includes(b) ? 'var(--ink)' : 'var(--warn-ink)' }}>{i ? ', ' : ''}{band(b)}</span>)}</td>
                              <td style={{ whiteSpace: narrow ? 'normal' : 'nowrap' }}><span className={e.confirmed ? 'ss-tag ss-good' : 'ss-tag ss-warn'}>{e.confirmed ? 'Confirmed' : 'Not confirmed'}</span>
                                {!e.confirmed && e.fromCall && <span className="ss-tag" style={{ margin: '2px 0' }} title="No QSO with this entity carries a DXCC field: it comes from the callsign prefix. Check the QSO.">From the call</span>}</td>
                            </tr>
                          );
                        })}
                      </tbody>
                    </table>
                    <div style={{ fontSize: 12, color: 'var(--muted)', padding: '8px 16px' }}>Bands in <span style={{ color: 'var(--warn-ink)' }}>brown</span> are worked, not confirmed.</div>
                  </div>
                )}
              </section>
            </div>

            <div style={{ flex: '0 1 420px', minWidth: 'min(320px, 100%)', display: 'flex', flexDirection: 'column', gap: 16 }}>
              <section className="ss-panel" aria-label="By band" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 8 }}>
                <h2>By band</h2>
                {bandRows.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>Nothing counted yet.</div> : (
                  <table className="ss-table aw-t">
                    <thead><tr><th></th><th colSpan={2} style={{ textAlign: 'center' }}>DXCC</th><th colSpan={2} style={{ textAlign: 'center' }}>States</th></tr>
                      <tr><th>Band</th><th>Worked</th><th>Conf.</th><th>Worked</th><th>Conf.</th></tr></thead>
                    <tbody>
                      {[...new Set([...bandRows.map(([b]) => b.toUpperCase()), ...stateBand.keys()])].sort((a, b) => bandIdx(a) - bandIdx(b)).map((b) => {
                        const c = bandRows.find(([x]) => x.toUpperCase() === b)?.[1], st = stateBand.get(b);
                        return (
                          <tr key={b}>
                            <td style={{ fontWeight: 500, whiteSpace: 'nowrap' }}>{band(b)}</td>
                            <td className="m">{c?.worked ?? 0}</td><td className="m" style={{ fontWeight: 600 }}>{c?.confirmed ?? 0}</td>
                            <td className="m">{st?.w.size ?? 0}</td><td className="m" style={{ fontWeight: 600 }}>{st?.c.size ?? 0}</td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                )}
              </section>

              <section className="ss-panel" aria-label="CQ zones" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 10 }}>
                <h2>CQ zones</h2>
                <div style={{ display: 'grid', gridTemplateColumns: 'repeat(8, minmax(0, 1fr))', gap: 5 }}>
                  {Array.from({ length: 40 }, (_, i) => i + 1).map((z) => (
                    <button key={z} type="button" className="m aw-cell" aria-pressed={pick === `zone:${z}`} onClick={() => setPick(`zone:${z}`)} title={`Zone ${z}: ${zConf.has(z) ? 'confirmed' : zWorked.has(z) ? 'worked, not confirmed' : 'needed'}`}
                      style={zConf.has(z) ? { background: 'var(--accent-ink)', color: 'var(--surface)', border: '1.5px solid var(--accent-ink)' } : zWorked.has(z) ? { background: 'var(--worked)', color: 'var(--worked-ink)', border: '1.5px solid var(--worked)' } : { background: 'var(--surface)', color: 'var(--ink-2)', border: '1.5px solid var(--line-strong)' }}>{z}</button>
                  ))}
                </div>
              </section>

              <section className="ss-panel" aria-label="Grids" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 10 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}><h2>Grids</h2>
                  {Object.keys(d.vucc).length > 1 && <Seg label="VUCC band" value={vucc.band} options={Object.keys(d.vucc).sort((a, b) => bandIdx(a) - bandIdx(b)).map((b) => ({ value: b, label: band(b) }))} onChange={setVuccPick} />}</div>
                {vucc.grids.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>No grids logged on 6m or up yet.</div> : (
                  <div style={{ display: 'flex', flexWrap: 'wrap', gap: 5, maxHeight: 190, overflowY: 'auto', padding: 2 }}>
                    {vucc.grids.map((g) => <button key={g.grid} type="button" className="m aw-cell" aria-pressed={pick === `grid:${g.grid}:${vucc.band}`} onClick={() => setPick(`grid:${g.grid}:${vucc.band}`)} title={g.confirmed ? 'Confirmed' : 'Worked, not confirmed'}
                      style={{ width: 54, height: 30, ...(g.confirmed ? { background: 'var(--accent-ink)', color: 'var(--surface)', border: 0 } : { background: 'var(--worked)', color: 'var(--worked-ink)', border: 0 }) }}>{g.grid}</button>)}
                  </div>
                )}
              </section>
            </div>
          </div>
        </>
      )}
    </>
  );
}
