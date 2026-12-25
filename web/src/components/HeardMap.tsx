// Who heard us, on an azimuthal equidistant map centred on the station: every point sits at its true distance and
// beam heading, so the map answers "which way did my signal go, and how far". Land from Natural Earth via world-atlas
// (110 m, ISC licence); SNR as one blue scale, weak light to strong dark; hover for the detail.
import { useMemo, useState } from 'react';
import { feature } from 'topojson-client';
import type { Topology, GeometryCollection } from 'topojson-specification';
import land110 from 'world-atlas/land-110m.json';
import { fmtSnr, snrColor, SNR_STEPS, type PskReceiver } from '../api/psk';
import { miles } from '../geo';

const R = Math.PI / 180;
type Pt = [number, number];

/** Azimuthal equidistant: (lon, lat) to unit-free (x, y) in km from the centre, y up. */
function project(lat0: number, lon0: number, lat: number, lon: number): Pt {
  const f0 = lat0 * R, f = lat * R, dl = (lon - lon0) * R;
  const cosc = Math.sin(f0) * Math.sin(f) + Math.cos(f0) * Math.cos(f) * Math.cos(dl);
  const c = Math.acos(Math.max(-1, Math.min(1, cosc)));
  const k = c < 1e-9 ? 1 : c / Math.sin(c);
  return [6371 * k * Math.cos(f) * Math.sin(dl), 6371 * k * (Math.cos(f0) * Math.sin(f) - Math.sin(f0) * Math.cos(f) * Math.cos(dl))];
}

let landRings: Pt[][] | null = null;
function rings(): Pt[][] {
  if (landRings) return landRings;
  const topo = land110 as unknown as Topology<{ land: GeometryCollection }>;
  const fc = feature(topo, topo.objects.land) as unknown as { features: { geometry: { type: string; coordinates: number[][][] | number[][][][] } }[] };
  const out: Pt[][] = [];
  for (const f of fc.features) {
    const g = f.geometry;
    const polys = (g.type === 'Polygon' ? [g.coordinates] : g.coordinates) as number[][][][];
    for (const p of polys) for (const ring of p) out.push(ring.map(([lon, lat]) => [lon!, lat!] as Pt));
  }
  return (landRings = out);
}

const MI = 1.609344;
/** Ring spacing in km, a round number of miles. */
const niceRing = (km: number) => ([500, 1000, 2000, 2500, 5000].reverse().find((m) => km / (m * MI) >= 2) ?? 250) * MI;

export function HeardMap({ lat, lon, receivers, size = 420, label }: { lat: number; lon: number; receivers: PskReceiver[]; size?: number; label?: string }) {
  const [hover, setHover] = useState<PskReceiver | null>(null);
  const pts = receivers.filter((r) => r.lat !== null && r.lon !== null);
  const far = Math.max(0, ...pts.map((r) => r.km ?? 0));
  const maxKm = Math.min(20000, Math.max(2500, far * 1.15));
  const half = size / 2, s = (half - 14) / maxKm;
  const xy = (la: number, lo: number): Pt => { const [x, y] = project(lat, lon, la, lo); return [half + x * s, half - y * s]; };
  const land = useMemo(() => rings().map((ring) => {
    let d = '', prevFar = true;
    for (const [lo, la] of ring) {
      const [x, y] = project(lat, lon, la, lo);
      const dist = Math.hypot(x, y);
      // break the outline where it runs past the edge, so no chord is drawn across the disc
      const farNow = dist > maxKm * 1.6;
      const px = half + x * s, py = half - y * s;
      d += `${prevFar || farNow ? 'M' : 'L'}${px.toFixed(1)},${py.toFixed(1)}`;
      prevFar = farNow;
    }
    return d;
  }).join(''), [lat, lon, maxKm, size]);
  const step = niceRing(maxKm);
  const ringKms = Array.from({ length: Math.floor(maxKm / step) }, (_, i) => (i + 1) * step);
  const id = `clip${size}`;
  const sorted = [...pts].sort((a, b) => (a.best ?? -99) - (b.best ?? -99)); // strongest drawn last, on top
  return (
    <div style={{ position: 'relative', width: '100%', maxWidth: size }}>
      <svg viewBox={`0 0 ${size} ${size}`} role="img" aria-label={label ?? `Map of ${pts.length} stations that heard us`} style={{ width: '100%', height: 'auto', display: 'block' }}>
        <defs><clipPath id={id}><circle cx={half} cy={half} r={half - 14} /></clipPath></defs>
        <circle cx={half} cy={half} r={half - 14} fill="var(--map-sea)" stroke="var(--map-grid-major)" />
        <g clipPath={`url(#${id})`}>
          <path d={land} fill="none" stroke="var(--map-coast)" strokeWidth={0.8} />
          {ringKms.map((k) => <circle key={k} cx={half} cy={half} r={k * s} fill="none" stroke="var(--map-grid-major)" strokeDasharray="3 3" />)}
          {[0, 45, 90, 135].map((a) => { const t = a * R, r = half - 14; return <line key={a} x1={half - r * Math.sin(t)} y1={half + r * Math.cos(t)} x2={half + r * Math.sin(t)} y2={half - r * Math.cos(t)} stroke="var(--map-grid)" />; })}
          {sorted.map((r) => {
            const [x, y] = xy(r.lat!, r.lon!);
            return <circle key={`${r.call}|${r.band}`} cx={x} cy={y} r={hover === r ? 7 : 5} fill={snrColor(r.best)} stroke="var(--map-edge)" strokeWidth={2}
              onMouseEnter={() => setHover(r)} onMouseLeave={() => setHover(null)} onFocus={() => setHover(r)} onBlur={() => setHover(null)} tabIndex={0} aria-label={`${r.call} ${r.km !== null ? miles(r.km) : 'distance unknown'}, best ${fmtSnr(r.best)}`} style={{ cursor: 'default' }} />;
          })}
        </g>
        {ringKms.map((k) => <text key={k} x={half + 3} y={half - k * s - 3} fontSize={9} fill="var(--map-text)" style={{ fontFamily: 'var(--font-mono)' }}>{`${Math.round(k / MI).toLocaleString('en-US')} mi`}</text>)}
        {(['N', 'E', 'S', 'W'] as const).map((c, i) => { const t = i * 90 * R, r = half - 5; return <text key={c} x={half + r * Math.sin(t)} y={half - r * Math.cos(t) + 3.5} fontSize={10} fontWeight={600} fill="var(--muted)" textAnchor="middle">{c}</text>; })}
        <circle cx={half} cy={half} r={5} fill="var(--map-home)" stroke="var(--map-edge)" strokeWidth={2} />
      </svg>
      {hover && (() => {
        const [x, y] = xy(hover.lat!, hover.lon!);
        const left = (x / size) * 100, top = (y / size) * 100;
        return (
          <div role="tooltip" className="ss-panel" style={{ position: 'absolute', left: `${left}%`, top: `${top}%`, transform: `translate(${left > 60 ? 'calc(-100% - 10px)' : '10px'}, -50%)`, padding: '6px 9px', fontSize: 12, lineHeight: 1.45, pointerEvents: 'none', whiteSpace: 'nowrap', zIndex: 2 }}>
            <div style={{ fontWeight: 700 }} className="m">{hover.call} <span style={{ fontWeight: 400, color: 'var(--muted)' }}>{hover.grid}</span></div>
            <div>{hover.km !== null ? `${miles(hover.km)} at ${hover.bearing}°` : 'no grid'} · {hover.country}</div>
            <div className="m">best {fmtSnr(hover.best)} · last {fmtSnr(hover.snr)} · {hover.reports}×</div>
            <div style={{ color: 'var(--muted)' }}>{hover.band.toLowerCase()} {hover.mode} · {new Date(hover.at).toISOString().slice(11, 16)} UTC</div>
          </div>
        );
      })()}
    </div>
  );
}

/** The SNR scale under a map. */
export function SnrLegend() {
  return (
    <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap', fontSize: 11, color: 'var(--muted)', alignItems: 'center' }}>
      <span>Best SNR at their end</span>
      {SNR_STEPS.map(([lo, c, t]) => <span key={lo} style={{ display: 'flex', gap: 4, alignItems: 'center' }}><span style={{ width: 10, height: 10, borderRadius: 5, background: c }} />{t}</span>)}
      <span style={{ display: 'flex', gap: 4, alignItems: 'center' }}><span style={{ width: 10, height: 10, borderRadius: 5, background: 'var(--map-home)' }} />you</span>
    </div>
  );
}
