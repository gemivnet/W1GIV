// Map: what was contacted and what was heard, by grid square, DXCC entity, CQ zone, ITU zone, or US state and Canadian
// province, on every band or one, over a world map that zooms and drags. Heard comes in two layers, stations WSJT-X
// decoded here and stations that heard us (PSK Reporter, WSPRnet), over a span from a day to everything kept; places
// heard but never worked stand out. On the grid map, squares WSJT-X hears now that would be new are marked too, and
// "Look for new grids in FT8" opens Digital with its grid filter on.
import { useEffect, useMemo, useRef, useState } from 'react';
import { feature, mesh } from 'topojson-client';
import type { GeometryCollection, Topology } from 'topojson-specification';
import world from 'world-atlas/countries-110m.json';
import { netFetch, useLoad } from '../api';
import { digitalApi } from '../api/digital';
import type { Via } from '../api/awards';
import { usePoll } from '../api/spots';
import { useApp, liveStation } from '../app';
import { CallLink } from '../components/CallLink';
import { lookForGrids } from '../components/digital/BandActivity';
import { Failed, Loading, Seg, useNarrow } from '../components/ui';
import { ago, band as bandName, date, n } from '../format';
import { Link, useQueryState, useRouter } from '../router';

type Kind = 'grid' | 'dxcc' | 'cq' | 'itu' | 'state';
type Src = 'rx' | 'tx';
/** `lotw`, `qrz`: confirmed by each, on this map. */
interface Contact { id: number; call: string; band: string; mode: string; at: string; confirmed: boolean; lotw: boolean; qrz: boolean; clublog: boolean }
interface HeardCall { call: string; bands: string[]; last: number; best: number | null; n: number }
interface Region { id: string; contacts: Contact[]; heard: Partial<Record<Src, { n: number; calls: HeardCall[] }>>; at?: [number, number] }
interface Reply { kind: Kind; home: string | null; regions: Region[]; names: Record<string, string>; unplaced: number; total: number; heard: Src[]; span: string }
interface Outlines { labels: Record<string, [number, number]>; regions: Record<string, number[][]> }

const KINDS: { value: Kind; label: string; one: string; many: string }[] = [
  { value: 'grid', label: 'Grid squares', one: 'grid', many: 'grids' },
  { value: 'dxcc', label: 'DXCC', one: 'entity', many: 'entities' },
  { value: 'cq', label: 'CQ zones', one: 'CQ zone', many: 'CQ zones' },
  { value: 'itu', label: 'ITU zones', one: 'ITU zone', many: 'ITU zones' },
  { value: 'state', label: 'States and provinces', one: 'state or province', many: 'states and provinces' },
];
const SPANS = [{ value: '1d', label: '24 h' }, { value: '7d', label: '7 days' }, { value: '90d', label: '90 days' }, { value: 'all', label: 'All' }];
const BANDS = ['160M', '80M', '60M', '40M', '30M', '20M', '17M', '15M', '12M', '10M', '6M', '2M', '1.25M', '70CM', '33CM', '23CM'];
/**
 * Whose confirmations count on the map, remembered in this browser (2026-12-14: "select only QRZ or LoTW"). The Both
 * choice was taken off on 2026-12-21 (the owner); a browser that remembered it shows Either. The API still takes via=all.
 */
type MapVia = Via | 'clublog';
const VIA: { value: MapVia; label: string }[] = [{ value: 'both', label: 'Either' }, { value: 'lotw', label: 'LoTW' }, { value: 'qrz', label: 'QRZ' }, { value: 'clublog', label: 'Club Log' }];
const VIA_KEY = 'map.via';
const VIA_NAME: Record<MapVia, string> = { both: 'LoTW or QRZ', lotw: 'LoTW', qrz: 'QRZ', clublog: 'Club Log match' };
/** A region's contacts confirm it when one of them is confirmed by the choice. */
const confirms = (cs: Contact[]) => cs.some((c) => c.confirmed);
const load = async (kind: Kind, station: string, band: string, span: string, heard: string, via: MapVia): Promise<Reply> => {
  const q = new URLSearchParams({ kind, span, heard, via, ...(station ? { station } : {}), ...(band ? { band } : {}) });
  const r = await netFetch(`/api/maps?${q}`), j = await r.json() as Reply & { error?: string };
  if (!r.ok) throw new Error(j.error ?? `HTTP ${r.status}`);
  return j;
};
const outlineCache = new Map<string, Promise<Outlines>>();
const outlines = (kind: Exclude<Kind, 'grid'>) => {
  const name = kind === 'state' ? 'states' : kind;
  let p = outlineCache.get(name);
  if (!p) { p = netFetch(`/maps/${name}.json`).then((r) => { if (!r.ok) throw new Error(`HTTP ${r.status}`); return r.json() as Promise<Outlines>; }); outlineCache.set(name, p); p.catch(() => outlineCache.delete(name)); }
  return p;
};
const regionName = (kind: Kind, id: string, names: Record<string, string>) => (kind === 'cq' ? `CQ zone ${id}` : kind === 'itu' ? `ITU zone ${id}` : names[id] ?? id);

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
const COLOR = { confirmed: 'var(--map-confirmed)', worked: 'var(--map-worked)', other: 'var(--map-other)', rx: 'var(--map-rx)', tx: 'var(--map-tx)', now: 'var(--map-now)' };

// a ring that steps over the date line carries on past 180 degrees, and is drawn again one turn over
function ringPath(pts: number[][]): string {
  let off = 0;
  const xs = pts.map(([lo], i) => { const step = i ? lo! - pts[i - 1]![0]! : 0; if (step > 180) off -= 360; else if (step < -180) off += 360; return lo! + off; });
  // one that goes all the way round (Antarctica) is closed along the pole
  const round = Math.abs(off) > 180;
  const draw = (by: number) => xs.map((x, i) => `${i ? 'L' : 'M'}${X(x + by).toFixed(2)},${Y(pts[i]![1]!).toFixed(2)}`).join('') + (round ? `V${Y(-90)}H${X(xs[0]! + by)}` : '') + 'Z';
  const lo = Math.min(...xs), hi = Math.max(...xs);
  return draw(0) + (hi > 180.01 ? draw(-360) : '') + (lo < -180.01 ? draw(360) : '');
}
/** An outline file's rings (whole hundredths of a degree, lon, lat...) as one path per region. */
const pathCache = new WeakMap<Outlines, Map<string, string>>();
function regionPaths(o: Outlines): Map<string, string> {
  let m = pathCache.get(o);
  if (!m) {
    m = new Map();
    for (const [id, rings] of Object.entries(o.regions)) m.set(id, rings.map((r) => ringPath(Array.from({ length: r.length / 2 }, (_, i) => [r[2 * i]! / 100, r[2 * i + 1]! / 100]))).join(''));
    pathCache.set(o, m);
  }
  return m;
}

let paths: { land: string; borders: string } | null = null;
function mapPaths() {
  if (paths) return paths;
  const topo = world as unknown as Topology<{ land: GeometryCollection; countries: GeometryCollection }>;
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

interface Mark { id: string; color: string; title: string; opacity?: number }
function MapSvg({ kind, shapes, view, setView, marks, home, picked, onPick, label }: {
  kind: Kind; shapes: Outlines | null; view: View; setView: (f: (v: View) => View) => void; marks: (Mark & { at?: [number, number] })[]; home: string | null; picked: string; onPick: (id: string) => void; label: string;
}) {
  const ref = useRef<SVGSVGElement>(null);
  const drag = useRef<{ x: number; y: number; v: View; moved: boolean; id: number } | null>(null);
  const { land, borders } = useMemo(mapPaths, []);
  const rp = useMemo(() => (shapes ? regionPaths(shapes) : null), [shapes]);
  // zones and states show all their boundaries; DXCC entities are the countries the base map already outlines
  const lines = useMemo(() => (rp && kind !== 'dxcc' ? [...rp.values()].join('') : ''), [rp, kind]);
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
  const thin = view.w / 1400, font = Math.max(1, Math.min(5, view.w * 0.02));
  const pick = (id: string) => { if (!drag.current?.moved) onPick(id); };
  return (
    <svg ref={ref} viewBox={`${view.x} ${view.y} ${view.w} ${view.h}`} role="img" aria-label={label}
      style={{ display: 'block', width: '100%', aspectRatio: `${view.w} / ${view.h}`, background: 'var(--map-sea)', borderRadius: 'var(--radius-lg)', cursor: 'grab', touchAction: 'none' }}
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
      <path d={land} fill="var(--map-land)" stroke="var(--map-coast)" strokeWidth={thin} />
      <path d={borders} fill="none" stroke="var(--map-border)" strokeWidth={thin} />
      {kind === 'grid' && <>
        {close && <path d={lons.map((x) => `M${x},0V${180 * K}`).join('') + lats.map((l) => `M0,${l * K}H360`).join('')} stroke="var(--map-grid)" strokeWidth={thin * 0.8} fill="none" pointerEvents="none" />}
        <path d={Array.from({ length: 19 }, (_, i) => `M${i * 20},0V${180 * K}M0,${i * 10 * K}H360`).join('')} stroke="var(--map-grid-major)" strokeWidth={thin} fill="none" pointerEvents="none" />
        {Array.from({ length: 18 }, (_, i) => Array.from({ length: 18 }, (_, j) => (
          <text key={`${i}${j}`} x={i * 20 + 10} y={Y(j * 10 - 85) + font * 0.35} fontSize={font} fontWeight={600} fill="var(--map-text)" opacity={0.45} textAnchor="middle" pointerEvents="none">{FIELD[i]}{FIELD[j]}</text>
        )))}
        {marks.map((m) => {
          const c = corner(m.id), x = X(c.lon), y = Y(c.lat + 1);
          if (x > view.x + view.w || x + 2 < view.x || y > view.y + view.h || y + K < view.y) return null;
          return (
            <g key={m.id} onClick={() => pick(m.id)} style={{ cursor: 'pointer' }}>
              <title>{m.title}</title>
              <rect x={x} y={y} width={2} height={K} fill={m.color} fillOpacity={m.opacity ?? 0.85} stroke={picked === m.id ? 'var(--ink)' : 'var(--map-edge)'} strokeWidth={picked === m.id ? thin * 3 : thin} />
              {view.w < 90 && <text x={x + 1} y={y + K / 2 + 0.19} fontSize={0.55} fontWeight={700} fill={m.color === COLOR.other ? 'var(--map-strong)' : 'var(--map-on-fill)'} textAnchor="middle" pointerEvents="none">{m.id}</text>}
            </g>
          );
        })}
        {home && (() => { const c = corner(home); return <rect x={X(c.lon)} y={Y(c.lat + 1)} width={2} height={K} fill="none" stroke="var(--map-home)" strokeWidth={Math.max(thin * 2.5, 0.12)} pointerEvents="none" />; })()}
      </>}
      {kind !== 'grid' && rp && <>
        {marks.map((m) => {
          const d = rp.get(m.id);
          if (d) return <path key={m.id} d={d} fill={m.color} fillOpacity={m.opacity ?? 0.75} stroke={picked === m.id ? 'var(--ink)' : 'var(--map-edge)'} strokeWidth={picked === m.id ? thin * 3 : thin} onClick={() => pick(m.id)} style={{ cursor: 'pointer' }}><title>{m.title}</title></path>;
          // an entity too small for an outline: a dot where the country file puts it
          if (!m.at) return null;
          return <circle key={m.id} cx={X(m.at[0])} cy={Y(m.at[1])} r={Math.max(view.w / 260, 0.25)} fill={m.color} stroke={picked === m.id ? 'var(--ink)' : 'var(--map-edge)'} strokeWidth={thin * 1.5} onClick={() => pick(m.id)} style={{ cursor: 'pointer' }}><title>{m.title}</title></circle>;
        })}
        {lines && <path d={lines} fill="none" stroke={kind === 'state' ? 'var(--map-region)' : 'var(--map-zone)'} strokeWidth={thin * (kind === 'state' ? 1 : 1.3)} pointerEvents="none" />}
        {(kind === 'cq' || kind === 'itu' || (kind === 'state' && close)) && Object.entries(shapes!.labels).map(([id, [lon, lat]]) => (
          <text key={id} x={X(lon)} y={Y(lat) + font * 0.35} fontSize={kind === 'state' ? font * 0.6 : font} fontWeight={700} fill="var(--map-strong)" opacity={0.6} textAnchor="middle" pointerEvents="none">{kind === 'state' ? id.slice(3) : id}</text>
        ))}
        {home && rp.get(home) && <path d={rp.get(home)} fill="none" stroke="var(--map-home)" strokeWidth={Math.max(thin * 2.5, 0.12)} pointerEvents="none" />}
      </>}
    </svg>
  );
}

const key = (c: string, label: string, box?: React.CSSProperties) => <span style={{ display: 'inline-flex', gap: 6, alignItems: 'center' }}><span style={{ width: 14, height: 10, borderRadius: 2, background: c, boxSizing: 'border-box', ...box }} />{label}</span>;
const heardLine = (h: HeardCall) => `${h.bands.map(bandName).join(', ')}, ${ago(new Date(h.last).toISOString())}${h.best !== null ? `, best ${h.best > 0 ? '+' : ''}${h.best} dB` : ''}`;

export default function Grids() {
  const { stations } = useApp();
  const { go } = useRouter();
  const narrow = useNarrow();
  const live = liveStation(stations);
  const [kindQ, setKind] = useQueryState('map', 'grid');
  const kind = (KINDS.some((k) => k.value === kindQ) ? kindQ : 'grid') as Kind;
  const meta = KINDS.find((k) => k.value === kind)!;
  const [station, setStation] = useQueryState('station', '');
  const [bandQ, setBand] = useQueryState('band', '');
  const [picked, setPicked] = useQueryState('grid', '');
  // heard layers start off (2026-12-14); a click on By me or Heard me turns one on
  const [heardQ, setHeard] = useQueryState('heard', '');
  const [spanQ, setSpan] = useQueryState('span', '7d');
  const span = SPANS.some((s) => s.value === spanQ) ? spanQ : '7d';
  const layers = heardQ.split(',').filter((s): s is Src => s === 'rx' || s === 'tx');
  const toggle = (s: Src) => setHeard(layers.includes(s) ? layers.filter((x) => x !== s).join(',') : [...layers, s].join(','));
  const band = BANDS.includes(bandQ) ? bandQ : '';
  const [via, setVia] = useState<MapVia>(() => VIA.find((x) => x.value === localStorage.getItem(VIA_KEY))?.value ?? 'both');
  const pickVia = (v: string) => { setVia(v as MapVia); localStorage.setItem(VIA_KEY, v); };
  const q = useLoad(() => load(kind, station, band, span, layers.join(','), via), [kind, station, band, span, layers.join(','), via]);
  const sq = useLoad(() => (kind === 'grid' ? Promise.resolve(null) : outlines(kind)), [kind]);
  // on the air: who WSJT-X hears, from the advice the Digital page uses (for the live station's log only)
  const air = usePoll(() => digitalApi.advice(), [], 10_000);
  // states and provinces are all in North America: that map opens there
  const [view, setView] = useState<View>(() => (kind === 'state' ? VIEWS[1]!.v : FULL));
  const d = q.data?.kind === kind ? q.data : undefined;
  const shapes = kind === 'grid' ? null : sq.data ?? null;

  const tally = useMemo(() => {
    const t = new Map<string, { w: Set<string>; c: Set<string> }>();
    for (const r of d?.regions ?? []) for (const c of r.contacts) { const x = t.get(c.band) ?? { w: new Set(), c: new Set() }; x.w.add(r.id); if (c.confirmed) x.c.add(r.id); t.set(c.band, x); }
    return [...t].map(([b, x]) => ({ b, n: x.w.size })).sort((x, y) => (BANDS.indexOf(x.b) + 100) % 100 - (BANDS.indexOf(y.b) + 100) % 100);
  }, [d]);
  const on = (r: Region) => (band ? r.contacts.filter((c) => c.band === band) : r.contacts);
  // heard now and never contacted (grid map, with a band picked: not contacted on it, and only while the radio is there)
  const airBand = air.data?.band?.toUpperCase() ?? '';
  const now = new Map<string, string[]>();
  if (kind === 'grid' && !station && (!band || band === airBand)) for (const [call, a] of Object.entries(air.data?.calls ?? {})) if (a.grid && (a.grid.have === 'no' || (band && a.grid.have === 'other-band'))) now.set(a.grid.g, [...(now.get(a.grid.g) ?? []), call]);

  const names = d?.names ?? {};
  const marks: (Mark & { at?: [number, number] })[] = [];
  let heardNew = 0;
  for (const r of d?.regions ?? []) {
    const cs = on(r), name = regionName(kind, r.id, names);
    const rx = r.heard.rx, tx = r.heard.tx;
    const heardText = [rx && `heard here: ${rx.calls.slice(0, 5).map((h) => h.call).join(', ')}${rx.n > 5 ? ` and ${rx.n - 5} more` : ''}`, tx && `heard you: ${tx.calls.slice(0, 5).map((h) => h.call).join(', ')}${tx.n > 5 ? ` and ${tx.n - 5} more` : ''}`].filter(Boolean).join('; ');
    if (kind === 'grid' && now.has(r.id) && !cs.length) continue;
    if (cs.length) marks.push({ id: r.id, at: r.at, color: confirms(cs) ? COLOR.confirmed : COLOR.worked, title: `${name}: ${[...new Set(cs.map((c) => c.call))].slice(0, 6).join(', ')} (${[...new Set(cs.map((c) => bandName(c.band)))].join(', ')})${heardText ? `; ${heardText}` : ''}` });
    else if (rx || tx) { heardNew++; marks.push({ id: r.id, at: r.at, color: rx ? COLOR.rx : COLOR.tx, title: `${name}: ${band ? `not contacted on ${bandName(band)}` : 'never contacted'}; ${heardText}` }); }
    else if (r.contacts.length) marks.push({ id: r.id, at: r.at, color: COLOR.other, opacity: 0.7, title: `${name}: contacted, but not on ${bandName(band)}` });
  }
  for (const [grid, calls] of now) marks.push({ id: grid, color: COLOR.now, title: `${grid}: new, heard now: ${calls.join(', ')}` });
  const count = (d?.regions ?? []).filter((r) => on(r).length).length, conf = (d?.regions ?? []).filter((r) => confirms(on(r))).length;
  const selR = picked ? d?.regions.find((r) => r.id === picked) : undefined;
  const sel = picked ? { id: picked, name: regionName(kind, picked, names), contacts: selR?.contacts ?? [], heard: selR?.heard ?? {}, now: now.get(picked) ?? [] } : null;
  const zoom = (k: number) => setView((v) => { const w = Math.min(360, Math.max(12, v.w * k)), h = v.h * (w / v.w); return clamp({ x: v.x + (v.w - w) / 2, y: v.y + (v.h - h) / 2, w, h }); });
  const find = () => { lookForGrids(!!band); go('/digital'); };
  const heardOn = !station && layers.length > 0;

  return (
    <>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Map</h1>
        <label className="ss-btn" style={{ paddingRight: 6 }}><span style={{ color: 'var(--muted)' }}>Contacts from</span>
          <select aria-label="Station" value={station} onChange={(e) => setStation(e.target.value)} style={{ border: 0, background: 'transparent', font: 'inherit', fontSize: 13, fontWeight: 500, color: 'var(--ink)', maxWidth: 220 }}>
            <option value="">Live station{live ? ` (${live.name})` : ''}</option>
            {stations.filter((s) => s.id !== live?.id).map((s) => <option key={s.id} value={s.id}>{s.name} · {s.grid}</option>)}
            <option value="all">Every station</option>
          </select></label>
        <div style={{ flex: 1 }} />
        {kind === 'grid' && <button type="button" className="ss-btn ss-btn-primary" onClick={find} title={band ? 'Opens Digital showing only stations in a grid you have not contacted on the band the radio is on' : 'Opens Digital showing only stations in a grid you have never contacted on any band'}>Look for new grids in FT8</button>}
      </header>
      <section className="ss-panel" aria-label="Map" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 12 }}>
        <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>
          <Seg label="Map" value={kind} options={KINDS.map(({ value, label }) => ({ value, label }))} onChange={(v) => { setKind(v); setPicked(''); if (v === 'state' && view === FULL) setView(VIEWS[1]!.v); else if (v !== 'state' && view === VIEWS[1]!.v) setView(FULL); }} />
          <span style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 13, color: 'var(--muted)' }} title="Whose confirmations count as confirmed on this map. Either: LoTW or QRZ is enough.">Confirmed by <Seg label="Confirmed by" value={via} options={VIA} onChange={pickVia} /></span>
          <div style={{ flex: 1 }} />
          {!station && <>
            <span style={{ fontSize: 13, color: 'var(--muted)' }}>Heard</span>
            <button type="button" className={layers.includes('rx') ? 'ss-btn ss-btn-primary' : 'ss-btn'} aria-pressed={layers.includes('rx')} onClick={() => toggle('rx')} title="Stations WSJT-X decoded here">By me</button>
            <button type="button" className={layers.includes('tx') ? 'ss-btn ss-btn-primary' : 'ss-btn'} aria-pressed={layers.includes('tx')} onClick={() => toggle('tx')} title="Stations that reported hearing you to PSK Reporter or WSPRnet">Heard me</button>
            {layers.length > 0 && <Seg label="Heard in the last" value={span} options={SPANS} onChange={setSpan} />}
          </>}
        </div>
        {q.error && !d ? <Failed error={q.error} retry={q.reload} /> : sq.error && kind !== 'grid' ? <Failed error={`Map outlines: ${sq.error}`} retry={sq.reload} /> : !d || (kind !== 'grid' && !shapes) ? <Loading /> : (
          <>
            <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }} role="group" aria-label="Band">
              {[{ b: '', n: d.regions.filter((r) => r.contacts.length).length }, ...tally].map((x) => (
                <button key={x.b} type="button" className={x.b === band ? 'ss-btn ss-btn-primary' : 'ss-btn'} aria-pressed={x.b === band} onClick={() => setBand(x.b)}>{x.b ? bandName(x.b) : 'All bands'} <span className="m">{n(x.n)}</span></button>
              ))}
            </div>
            <div style={{ display: 'flex', alignItems: 'center', gap: '6px 12px', flexWrap: 'wrap' }}>
              <span><b className="m" style={{ fontSize: 20 }}>{n(count)}</b> <span style={{ fontSize: 13, color: 'var(--muted)' }}>{count === 1 ? meta.one : meta.many}{band ? ` on ${bandName(band)}` : ''}, {n(conf)} confirmed{heardOn ? `, ${n(heardNew)} heard but ${band ? `not contacted on ${bandName(band)}` : 'never contacted'}` : ''}</span></span>
              <div style={{ flex: 1 }} />
              <Seg label="Area" value={VIEWS.find((x) => x.v === view)?.value ?? ''} options={VIEWS.map(({ value, label }) => ({ value, label }))} onChange={(v) => setView(VIEWS.find((x) => x.value === v)!.v)} />
              <button type="button" className="ss-btn" aria-label="Zoom in" onClick={() => zoom(0.6)}>+</button>
              <button type="button" className="ss-btn" aria-label="Zoom out" onClick={() => zoom(1 / 0.6)}>−</button>
            </div>
            <MapSvg kind={kind} shapes={shapes} view={view} setView={setView} marks={marks} home={d.home} picked={picked} onPick={(id) => setPicked(id === picked ? '' : id)} label={`World map of ${meta.many}: ${count} contacted${heardOn ? `, ${heardNew} heard and not contacted` : ''}`} />
            <div style={{ display: 'flex', gap: '6px 16px', flexWrap: 'wrap', fontSize: 12, color: 'var(--ink-2)' }}>
              {key(COLOR.confirmed, `Confirmed (${VIA_NAME[via]})`)}{key(COLOR.worked, 'Contacted, not confirmed')}{band && key(COLOR.other, 'Contacted on other bands only')}
              {heardOn && layers.includes('rx') && key(COLOR.rx, 'Heard here, not contacted')}{heardOn && layers.includes('tx') && key(COLOR.tx, layers.includes('rx') ? 'Only heard you, not contacted' : 'Heard you, not contacted')}
              {kind === 'grid' && !station && key(COLOR.now, 'New, heard now')}{key('transparent', 'You', { border: '2px solid var(--map-home)' })}
              {d.unplaced > 0 && <span style={{ color: 'var(--muted)' }}>{n(d.unplaced)} of {n(d.total)} contacts {kind === 'grid' ? 'have no grid in the log' : `could not be placed in a ${meta.one}`}, so they are not on the map.</span>}
            </div>
            {station && <div style={{ fontSize: 12, color: 'var(--muted)' }}>Heard stations show on the live station's map only: they were heard from where the station is now.</div>}
            {heardOn && kind !== 'grid' && kind !== 'dxcc' && <div style={{ fontSize: 12, color: 'var(--muted)' }}>Heard stations are placed by the grid square they sent, else by callsign. A square near a border can land in the neighbouring {meta.one}.</div>}
          </>
        )}
      </section>
      {sel && d && (
        <section className="ss-panel" aria-label={sel.name} style={{ padding: '14px 16px' }}>
          <div style={{ display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap' }}><h2 className={kind === 'grid' ? 'm' : undefined}>{sel.name}</h2><span style={{ fontSize: 13, color: 'var(--muted)' }}>{sel.contacts.length ? `${n(sel.contacts.length)} contact${sel.contacts.length === 1 ? '' : 's'}` : 'Never contacted'}</span><div style={{ flex: 1 }} /><button type="button" className="ss-btn" onClick={() => setPicked('')}>Close</button></div>
          {sel.now.length > 0 && <div style={{ fontSize: 13, paddingTop: 6 }}>Heard now on {bandName(airBand)}: {sel.now.map((c) => <span key={c} style={{ marginRight: 8 }}><CallLink call={c} /></span>)}</div>}
          {(['rx', 'tx'] as const).map((s) => {
            const h = sel.heard[s];
            if (!h) return null;
            return (
              <div key={s} style={{ paddingTop: 8 }}>
                <div style={{ fontSize: 12, fontWeight: 600, color: s === 'rx' ? COLOR.rx : COLOR.tx }}>{s === 'rx' ? 'Heard here' : 'Heard you'} in the {SPANS.find((x) => x.value === d.span)?.label === 'All' ? 'whole log' : `last ${SPANS.find((x) => x.value === d.span)?.label}`}{band ? ` on ${bandName(band)}` : ''}: {n(h.n)} station{h.n === 1 ? '' : 's'}{h.n > h.calls.length ? `, the ${h.calls.length} heard last` : ''}</div>
                <div style={{ display: 'grid', gridTemplateColumns: `repeat(auto-fill, minmax(${narrow ? 160 : 230}px, 1fr))`, gap: '2px 16px', paddingTop: 4, fontSize: 13 }}>
                  {h.calls.map((c) => <div key={c.call}><CallLink call={c.call} /> <span style={{ color: 'var(--muted)', fontSize: 12 }}>{heardLine(c)}</span></div>)}
                </div>
              </div>
            );
          })}
          <div style={{ maxHeight: 300, overflowY: 'auto', paddingTop: 6 }}>{sel.contacts.map((c) => (
            <div key={c.id} style={{ display: 'flex', gap: 12, padding: '6px 0', borderTop: '1px solid var(--line)', fontSize: 13, flexWrap: 'wrap' }}><CallLink call={c.call} /><span>{bandName(c.band)} {c.mode}</span><Link to={`/qso/${c.id}`}>{date(c.at)}</Link><span className={c.confirmed ? 'ss-tag ss-good' : 'ss-tag'}>{c.lotw || c.qrz || c.clublog ? `Confirmed: ${[c.lotw && 'LoTW', c.qrz && 'QRZ', c.clublog && 'Club Log'].filter(Boolean).join(', ')}` : 'Not confirmed'}</span></div>
          ))}</div>
        </section>
      )}
      {kind === 'grid' && !station && now.size > 0 && (
        <section className="ss-panel" aria-label="New grids heard now" style={{ padding: '14px 16px' }}>
          <div style={{ display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap' }}><h2>New grids heard now</h2><span className="ss-tag">{bandName(airBand)}</span></div>
          <div style={{ display: 'grid', gridTemplateColumns: `repeat(auto-fill, minmax(${narrow ? 140 : 180}px, 1fr))`, gap: '4px 16px', paddingTop: 8, fontSize: 13 }}>
            {[...now].sort(([a], [b]) => a.localeCompare(b)).map(([g, calls]) => <div key={g}><b className="m">{g}</b> {calls.map((c) => <span key={c} style={{ marginLeft: 6 }}><CallLink call={c} /></span>)}</div>)}
          </div>
        </section>
      )}
    </>
  );
}
