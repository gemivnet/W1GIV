// Grid Map: the Maidenhead squares contacted, on every band or one, over a world map that zooms and drags. Squares
// WSJT-X hears now that would be new are marked. "Look for new grids in FT8" opens Digital with its grid filter on.
import { useEffect, useMemo, useRef, useState } from 'react';
import { feature, mesh } from 'topojson-client';
import type { GeometryCollection, Topology } from 'topojson-specification';
import world from 'world-atlas/countries-110m.json';
import { netFetch, useLoad } from '../api';
import { digitalApi } from '../api/digital';
import { usePoll } from '../api/spots';
import { useApp, liveStation } from '../app';
import { CallLink } from '../components/CallLink';
import { lookForGrids } from '../components/digital/BandActivity';
import { Failed, Loading, Seg, useNarrow } from '../components/ui';
import { band as bandName, date, n } from '../format';
import { Link, useQueryState, useRouter } from '../router';

interface Contact { id: number; call: string; band: string; mode: string; at: string; confirmed: boolean }
interface Square { grid: string; confirmed: boolean; contacts: Contact[] }
interface Reply { home: string | null; grids: Square[]; total: number; noGrid: number }
const BANDS = ['160M', '80M', '60M', '40M', '30M', '20M', '17M', '15M', '12M', '10M', '6M', '2M', '1.25M', '70CM', '33CM', '23CM'];
const load = async (station: string): Promise<Reply> => {
  const r = await netFetch(`/api/grids${station ? `?station=${encodeURIComponent(station)}` : ''}`), j = await r.json() as Reply & { error?: string };
  if (!r.ok) throw new Error(j.error ?? `HTTP ${r.status}`);
  return j;
};

// ── the map: degrees, longitude by latitude, drawn a little taller so the middle latitudes look right ──
const K = 1.3;
const Y = (lat: number) => (90 - lat) * K, X = (lon: number) => lon + 180, FULL = { x: 0, y: 8 * K, w: 360, h: 150 * K };
interface View { x: number; y: number; w: number; h: number }
const VIEWS: { value: string; label: string; v: View }[] = [
  { value: 'world', label: 'World', v: FULL },
  { value: 'na', label: 'North America', v: { x: 45, y: Y(62), w: 85, h: 42 * K } },
  { value: 'eu', label: 'Europe', v: { x: 165, y: Y(66), w: 66, h: 34 * K } },
];
const FIELD = 'ABCDEFGHIJKLMNOPQR';
/** South-west corner of a 4-character grid. */
const corner = (g: string) => ({ lon: FIELD.indexOf(g[0]!) * 20 - 180 + Number(g[2]) * 2, lat: FIELD.indexOf(g[1]!) * 10 - 90 + Number(g[3]) });
const COLOR = { confirmed: '#0B7A3B', worked: '#2F7FE0', other: '#C9D2DE', heard: '#F08A00' };

let paths: { land: string; borders: string } | null = null;
function mapPaths() {
  if (paths) return paths;
  const topo = world as unknown as Topology<{ land: GeometryCollection; countries: GeometryCollection }>;
  // a ring that steps over the date line carries on past 180 degrees, and is drawn again one turn over
  const ringPath = (pts: number[][]) => {
    let off = 0;
    const xs = pts.map(([lo], i) => { const step = i ? lo! - pts[i - 1]![0]! : 0; if (step > 180) off -= 360; else if (step < -180) off += 360; return lo! + off; });
    // one that goes all the way round (Antarctica) is closed along the pole
    const round = Math.abs(off) > 180;
    const draw = (by: number) => xs.map((x, i) => `${i ? 'L' : 'M'}${X(x + by).toFixed(2)},${Y(pts[i]![1]!).toFixed(2)}`).join('') + (round ? `V${Y(-90)}H${X(xs[0]! + by)}` : '') + 'Z';
    const lo = Math.min(...xs), hi = Math.max(...xs);
    return draw(0) + (hi > 180.01 ? draw(-360) : '') + (lo < -180.01 ? draw(360) : '');
  };
  const line = (pts: number[][]) => pts.map(([lo, la], i) => `${i && Math.abs(lo! - pts[i - 1]![0]!) < 180 ? 'L' : 'M'}${X(lo!).toFixed(2)},${Y(la!).toFixed(2)}`).join('');
  const fc = feature(topo, topo.objects.land) as unknown as { features: { geometry: { type: string; coordinates: number[][][] | number[][][][] } }[] };
  let land = '';
  for (const f of fc.features) for (const poly of (f.geometry.type === 'Polygon' ? [f.geometry.coordinates] : f.geometry.coordinates) as number[][][][]) for (const ring of poly) land += ringPath(ring);
  const b = mesh(topo, topo.objects.countries, (p, q) => p !== q) as unknown as { coordinates: number[][][] };
  return (paths = { land, borders: b.coordinates.map(line).join('') });
}

const clamp = (v: View): View => {
  const w = Math.min(360, Math.max(12, v.w)), h = v.h * (w / v.w);
  return { w, h, x: Math.max(0, Math.min(360 - w, v.x)), y: Math.max(0, Math.min(Math.max(0, 180 * K - h), v.y)) };
};

interface Mark { grid: string; color: string; title: string; opacity?: number }
function GridSvg({ view, setView, marks, home, picked, onPick }: { view: View; setView: (f: (v: View) => View) => void; marks: Mark[]; home: string | null; picked: string; onPick: (g: string) => void }) {
  const ref = useRef<SVGSVGElement>(null);
  const drag = useRef<{ x: number; y: number; v: View; moved: boolean; id: number } | null>(null);
  const { land, borders } = useMemo(mapPaths, []);
  // the wheel zooms about the pointer (React's own wheel handler cannot stop the page from scrolling)
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const on = (e: WheelEvent) => {
      e.preventDefault();
      const r = el.getBoundingClientRect(), fx = (e.clientX - r.left) / r.width, fy = (e.clientY - r.top) / r.height;
      setView((v) => { const k = Math.exp(Math.max(-0.5, Math.min(0.5, e.deltaY * 0.0015))), w = Math.min(360, Math.max(12, v.w * k)), h = v.h * (w / v.w); return clamp({ x: v.x + fx * (v.w - w), y: v.y + fy * (v.h - h), w, h }); });
    };
    el.addEventListener('wheel', on, { passive: false });
    return () => el.removeEventListener('wheel', on);
  }, [setView]);
  const close = view.w < 100;
  const lons = Array.from({ length: 181 }, (_, i) => i * 2).filter((x) => x % 20 !== 0 && x >= view.x - 2 && x <= view.x + view.w), lats = Array.from({ length: 181 }, (_, i) => i).filter((l) => l % 10 !== 0 && l * K >= view.y - K && l * K <= view.y + view.h);
  const thin = view.w / 1400;
  return (
    <svg ref={ref} viewBox={`${view.x} ${view.y} ${view.w} ${view.h}`} role="img" aria-label={`World map with ${marks.length} grid squares marked`}
      style={{ display: 'block', width: '100%', aspectRatio: `${view.w} / ${view.h}`, background: '#EEF4FB', borderRadius: 10, cursor: 'grab', touchAction: 'none' }}
      onPointerDown={(e) => { drag.current = { x: e.clientX, y: e.clientY, v: view, moved: false, id: e.pointerId }; }}
      onPointerMove={(e) => {
        const d = drag.current, el = ref.current;
        if (!d || !el || d.id !== e.pointerId) return;
        const dx = e.clientX - d.x, dy = e.clientY - d.y;
        if (!d.moved && Math.hypot(dx, dy) < 5) return;
        if (!d.moved) { d.moved = true; el.setPointerCapture(e.pointerId); }
        const r = el.getBoundingClientRect();
        setView(() => clamp({ ...d.v, x: d.v.x - dx / r.width * d.v.w, y: d.v.y - dy / r.height * d.v.h }));
      }}
      onPointerUp={() => { const d = drag.current; setTimeout(() => { if (drag.current === d) drag.current = null; }, 0); }}
      onPointerCancel={() => { drag.current = null; }} onPointerLeave={() => { if (!drag.current?.moved) drag.current = null; }}>
      <path d={land} fill="#FBFAF6" stroke="#A9B3BF" strokeWidth={thin} />
      <path d={borders} fill="none" stroke="#D3D9E0" strokeWidth={thin} />
      {close && <path d={lons.map((x) => `M${x},0V${180 * K}`).join('') + lats.map((l) => `M0,${l * K}H360`).join('')} stroke="#DFE5EC" strokeWidth={thin * 0.8} fill="none" pointerEvents="none" />}
      <path d={Array.from({ length: 19 }, (_, i) => `M${i * 20},0V${180 * K}M0,${i * 10 * K}H360`).join('')} stroke="#BCC6D2" strokeWidth={thin} fill="none" pointerEvents="none" />
      {Array.from({ length: 18 }, (_, i) => Array.from({ length: 18 }, (_, j) => (
        <text key={`${i}${j}`} x={i * 20 + 10} y={Y(j * 10 - 85) + Math.max(1, Math.min(5, view.w * 0.02)) * 0.35} fontSize={Math.max(1, Math.min(5, view.w * 0.02))} fontWeight={600} fill="#7D8896" opacity={0.45} textAnchor="middle" pointerEvents="none">{FIELD[i]}{FIELD[j]}</text>
      )))}
      {marks.map((m) => {
        const c = corner(m.grid), x = X(c.lon), y = Y(c.lat + 1);
        if (x > view.x + view.w || x + 2 < view.x || y > view.y + view.h || y + K < view.y) return null;
        return (
          <g key={m.grid} onClick={() => { if (!drag.current?.moved) onPick(m.grid); }} style={{ cursor: 'pointer' }}>
            <title>{m.title}</title>
            <rect x={x} y={y} width={2} height={K} fill={m.color} fillOpacity={m.opacity ?? 0.85} stroke={picked === m.grid ? '#111' : '#fff'} strokeWidth={picked === m.grid ? thin * 3 : thin} />
            {view.w < 90 && <text x={x + 1} y={y + K / 2 + 0.19} fontSize={0.55} fontWeight={700} fill={m.color === COLOR.other ? '#3D4652' : '#fff'} textAnchor="middle" pointerEvents="none">{m.grid}</text>}
          </g>
        );
      })}
      {home && (() => { const c = corner(home); return <rect x={X(c.lon)} y={Y(c.lat + 1)} width={2} height={K} fill="none" stroke="#D6001C" strokeWidth={Math.max(thin * 2.5, 0.12)} pointerEvents="none" />; })()}
    </svg>
  );
}

const key = (c: string, label: string, box?: React.CSSProperties) => <span style={{ display: 'inline-flex', gap: 6, alignItems: 'center' }}><span style={{ width: 14, height: 10, borderRadius: 2, background: c, boxSizing: 'border-box', ...box }} />{label}</span>;

export default function Grids() {
  const { stations } = useApp();
  const { go } = useRouter();
  const narrow = useNarrow();
  const live = liveStation(stations);
  const [station, setStation] = useQueryState('station', '');
  const [bandQ, setBand] = useQueryState('band', '');
  const [picked, setPicked] = useQueryState('grid', '');
  const q = useLoad(() => load(station), [station]);
  // on the air: who WSJT-X hears, from the advice the Digital page uses (for the live station's log only)
  const air = usePoll(() => digitalApi.advice(), [], 10_000);
  const [view, setView] = useState<View>(FULL);
  const d = q.data;

  const tally = useMemo(() => {
    const t = new Map<string, Set<string>>();
    for (const g of d?.grids ?? []) for (const c of g.contacts) t.set(c.band, (t.get(c.band) ?? new Set()).add(g.grid));
    return [...t].map(([b, s]) => ({ b, n: s.size, q: d!.grids.filter((g) => g.contacts.some((c) => c.band === b && c.confirmed)).length })).sort((x, y) => (BANDS.indexOf(x.b) + 100) % 100 - (BANDS.indexOf(y.b) + 100) % 100);
  }, [d]);
  const band = tally.some((x) => x.b === bandQ) ? bandQ : '';
  const on = (g: Square) => (band ? g.contacts.filter((c) => c.band === band) : g.contacts);
  // heard now and never contacted (with a band picked: not contacted on it, and only while the radio is there)
  const airBand = air.data?.band?.toUpperCase() ?? '';
  const heard = new Map<string, string[]>();
  if (!station && (!band || band === airBand)) for (const [call, a] of Object.entries(air.data?.calls ?? {})) if (a.grid && (a.grid.have === 'no' || (band && a.grid.have === 'other-band'))) heard.set(a.grid.g, [...(heard.get(a.grid.g) ?? []), call]);

  const marks: Mark[] = [];
  for (const g of d?.grids ?? []) {
    const cs = on(g);
    if (heard.has(g.grid)) continue;
    if (cs.length) marks.push({ grid: g.grid, color: cs.some((c) => c.confirmed) ? COLOR.confirmed : COLOR.worked, title: `${g.grid}: ${[...new Set(cs.map((c) => c.call))].slice(0, 6).join(', ')} (${[...new Set(cs.map((c) => bandName(c.band)))].join(', ')})` });
    else marks.push({ grid: g.grid, color: COLOR.other, opacity: 0.7, title: `${g.grid}: contacted, but not on ${bandName(band)}` });
  }
  for (const [grid, calls] of heard) marks.push({ grid, color: COLOR.heard, title: `${grid}: new, heard now: ${calls.join(', ')}` });
  const count = (d?.grids ?? []).filter((g) => on(g).length).length, conf = (d?.grids ?? []).filter((g) => on(g).some((c) => c.confirmed)).length;
  const sel = picked ? { grid: picked, contacts: d?.grids.find((g) => g.grid === picked)?.contacts ?? [], heard: heard.get(picked) ?? [] } : null;
  const zoom = (k: number) => setView((v) => { const w = Math.min(360, Math.max(12, v.w * k)), h = v.h * (w / v.w); return clamp({ x: v.x + (v.w - w) / 2, y: v.y + (v.h - h) / 2, w, h }); });
  const find = () => { lookForGrids(!!band); go('/digital'); };

  return (
    <>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Grid Map</h1>
        <label className="btn" style={{ paddingRight: 6 }}><span style={{ color: 'var(--muted)' }}>Contacts from</span>
          <select aria-label="Station" value={station} onChange={(e) => setStation(e.target.value)} style={{ border: 0, background: 'transparent', font: 'inherit', fontSize: 13, fontWeight: 500, color: 'var(--ink)', maxWidth: 220 }}>
            <option value="">Live station{live ? ` (${live.name})` : ''}</option>
            {stations.filter((s) => s.id !== live?.id).map((s) => <option key={s.id} value={s.id}>{s.name} · {s.grid}</option>)}
            <option value="all">Every station</option>
          </select></label>
        <div style={{ flex: 1 }} />
        <button type="button" className="btn bp" onClick={find} title={band ? 'Opens Digital showing only stations in a grid you have not contacted on the band the radio is on' : 'Opens Digital showing only stations in a grid you have never contacted on any band'}>Look for new grids in FT8</button>
      </header>
      {q.error && !d ? <section className="card"><Failed error={q.error} retry={q.reload} /></section> : !d ? <section className="card"><Loading /></section> : (
        <>
          <section className="card" aria-label="Map" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 12 }}>
            <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }} role="group" aria-label="Band">
              {[{ b: '', n: d.grids.length, q: 0 }, ...tally].map((x) => (
                <button key={x.b} type="button" className={x.b === band ? 'btn bp' : 'btn'} aria-pressed={x.b === band} onClick={() => setBand(x.b)}>{x.b ? bandName(x.b) : 'All bands'} <span className="m" style={{ opacity: 0.75 }}>{n(x.n)}</span></button>
              ))}
            </div>
            <div style={{ display: 'flex', alignItems: 'center', gap: '6px 12px', flexWrap: 'wrap' }}>
              <span><b className="m" style={{ fontSize: 20 }}>{n(count)}</b> <span style={{ fontSize: 13, color: 'var(--muted)' }}>grid{count === 1 ? '' : 's'}{band ? ` on ${bandName(band)}` : ''}, {n(conf)} confirmed</span></span>
              <div style={{ flex: 1 }} />
              <Seg label="Area" value={VIEWS.find((x) => x.v === view)?.value ?? ''} options={VIEWS.map(({ value, label }) => ({ value, label }))} onChange={(v) => setView(VIEWS.find((x) => x.value === v)!.v)} />
              <button type="button" className="btn" aria-label="Zoom in" onClick={() => zoom(0.6)}>+</button>
              <button type="button" className="btn" aria-label="Zoom out" onClick={() => zoom(1 / 0.6)}>−</button>
            </div>
            <GridSvg view={view} setView={setView} marks={marks} home={d.home} picked={picked} onPick={(g) => setPicked(g === picked ? '' : g)} />
            <div style={{ display: 'flex', gap: '6px 16px', flexWrap: 'wrap', fontSize: 12, color: 'var(--ink2)' }}>
              {key(COLOR.confirmed, 'Confirmed (LoTW or QRZ)')}{key(COLOR.worked, 'Contacted, not confirmed')}{band && key(COLOR.other, 'Contacted on other bands only')}{!station && key(COLOR.heard, 'New, heard now')}{key('transparent', 'You', { border: '2px solid #D6001C' })}
              {d.noGrid > 0 && <span style={{ color: 'var(--muted)' }}>{n(d.noGrid)} of {n(d.total)} contacts have no grid in the log, so they are not on the map.</span>}
            </div>
          </section>
          {sel && (
            <section className="card" aria-label={`Grid ${sel.grid}`} style={{ padding: '14px 16px' }}>
              <div style={{ display: 'flex', gap: 10, alignItems: 'center' }}><h2 className="m">{sel.grid}</h2><span style={{ fontSize: 13, color: 'var(--muted)' }}>{sel.contacts.length ? `${n(sel.contacts.length)} contact${sel.contacts.length === 1 ? '' : 's'}` : 'Never contacted'}</span><div style={{ flex: 1 }} /><button type="button" className="btn" onClick={() => setPicked('')}>Close</button></div>
              {sel.heard.length > 0 && <div style={{ fontSize: 13, paddingTop: 6 }}>Heard now on {bandName(airBand)}: {sel.heard.map((c) => <span key={c} style={{ marginRight: 8 }}><CallLink call={c} /></span>)}</div>}
              <div style={{ maxHeight: 300, overflowY: 'auto' }}>{sel.contacts.map((c) => (
                <div key={c.id} style={{ display: 'flex', gap: 12, padding: '6px 0', borderTop: '1px solid var(--line2)', fontSize: 13, flexWrap: 'wrap' }}><CallLink call={c.call} /><span>{bandName(c.band)} {c.mode}</span><Link to={`/qso/${c.id}`}>{date(c.at)}</Link><span className={c.confirmed ? 'chip ok' : 'chip'}>{c.confirmed ? 'Confirmed' : 'Not confirmed'}</span></div>
              ))}</div>
            </section>
          )}
          {!station && heard.size > 0 && (
            <section className="card" aria-label="New grids heard now" style={{ padding: '14px 16px' }}>
              <div style={{ display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap' }}><h2>New grids heard now</h2><span className="chip">{bandName(airBand)}</span></div>
              <div style={{ display: 'grid', gridTemplateColumns: `repeat(auto-fill, minmax(${narrow ? 140 : 180}px, 1fr))`, gap: '4px 16px', paddingTop: 8, fontSize: 13 }}>
                {[...heard].sort(([a], [b]) => a.localeCompare(b)).map(([g, calls]) => <div key={g}><b className="m">{g}</b> {calls.map((c) => <span key={c} style={{ marginLeft: 6 }}><CallLink call={c} /></span>)}</div>)}
              </div>
            </section>
          )}
        </>
      )}
    </>
  );
}
