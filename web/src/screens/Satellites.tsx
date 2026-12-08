// Satellites: canvas sample passes. The sky plot is inline SVG drawn from each pass's rise, peak and set.
import { useState } from 'react';
import { liveStation, useApp } from '../app';
import { Sample } from '../components/ui';
import { PASSES, SAMPLE_NOW, SATS, type Link, type Pass } from '../sample/satellites';

const MIN_EL = [0, 15, 30] as const;
const MODES = ['FM + linear', 'FM only', 'Linear only', 'All modes'] as const;
type ModeF = (typeof MODES)[number];
const DIRS = ['N', 'NE', 'E', 'SE', 'S', 'SW', 'W', 'NW'];
const dir = (az: number) => DIRS[Math.round(az / 45) % 8];

const secs = (hms: string) => { const [h, m, s = '0'] = hms.split(':'); return Number(h) * 3600 + Number(m) * 60 + Number(s); };
const hhmm = (s: number) => `${String(Math.floor(s / 3600) % 24).padStart(2, '0')}:${String(Math.floor(s / 60) % 60).padStart(2, '0')}`;
function aosIn(p: Pass) {
  const d = secs(p.t) - secs(SAMPLE_NOW);
  if (d <= 0) return 'Now';
  if (d >= 3600) return `${Math.floor(d / 3600)} h ${String(Math.floor(d / 60) % 60).padStart(2, '0')}`;
  return `${String(Math.floor(d / 60)).padStart(2, '0')}:${String(d % 60).padStart(2, '0')}`;
}
const peakAt = (p: Pass) => hhmm(secs(p.t) + Math.round((p.dur * 60) / 2));

/** Shortest signed turn from a to b, in degrees. */
const turn = (a: number, b: number) => ((b - a + 540) % 360) - 180;
/** Sky position (az, el) to plot coordinates: zenith in the middle, horizon on the outer ring, north up. */
function xy(az: number, el: number) {
  const r = (108 * (90 - el)) / 90, a = (az * Math.PI) / 180;
  return [120 + r * Math.sin(a), 120 - r * Math.cos(a)] as const;
}
/** The pass as a smooth arc: rise and set on the horizon, through the peak point halfway between them. */
function track(p: Pass) {
  const half = turn(p.riseAz, p.setAz) / 2;
  const mid = p.riseAz + half;
  const peakAz = Math.abs(turn(mid, p.peakAz)) <= 90 ? mid : mid + 180;
  const [rx, ry] = xy(p.riseAz, 0), [sx, sy] = xy(p.setAz, 0), [px, py] = xy(peakAz, p.el);
  const cx = 2 * px - (rx + sx) / 2, cy = 2 * py - (ry + sy) / 2;
  const pts: (readonly [number, number])[] = [];
  for (let i = 0; i <= 40; i++) {
    const t = i / 40, a = (1 - t) * (1 - t), b = 2 * (1 - t) * t, c = t * t;
    pts.push([a * rx + b * cx + c * sx, a * ry + b * cy + c * sy] as const);
  }
  return pts;
}

function SkyPlot({ p }: { p: Pass }) {
  const pts = track(p);
  const d = pts.map(([x, y], i) => `${i ? 'L' : 'M'}${x.toFixed(1)} ${y.toFixed(1)}`).join(' ');
  const [rx, ry] = pts[0]!, [sx, sy] = pts[pts.length - 1]!, [px, py] = pts[20]!;
  return (
    <svg viewBox="0 0 240 240" role="img" aria-label={`Sky plot: ${p.sat} rises in the ${dir(p.riseAz)}, peaks at ${p.el} degrees, sets in the ${dir(p.setAz)}`} style={{ width: 240, height: 240, flex: 'none', maxWidth: '100%' }}>
      <circle cx="120" cy="120" r="108" fill="#F5F7FA" stroke="#D2D2D7" />
      <circle cx="120" cy="120" r="72" fill="none" stroke="#E5E5EA" />
      <circle cx="120" cy="120" r="36" fill="none" stroke="#E5E5EA" />
      <path d="M120 12V228 M12 120H228" stroke="#E5E5EA" />
      <g fontSize="11" fill="#6E6E73" fontFamily="Inter,system-ui"><text x="116" y="10">N</text><text x="230" y="124">E</text><text x="116" y="239">S</text><text x="0" y="124">W</text></g>
      <path d={d} fill="none" stroke="#0071E3" strokeWidth="3" strokeLinecap="round" strokeLinejoin="round" />
      <circle cx={rx} cy={ry} r="5" fill="#28A745" />
      <circle cx={sx} cy={sy} r="5" fill="#fff" stroke="#6E6E73" strokeWidth="2" />
      <circle cx={px} cy={py} r="4" fill="#0071E3" />
    </svg>
  );
}

function LinkCard({ label, l }: { label: string; l?: Link }) {
  return (
    <section className="card" aria-label={label} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 8 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}><span className="lbl">{label.toUpperCase()}</span><div style={{ flex: 1 }} />{l && <span className="chip ok">{l.rig}</span>}</div>
      <div className="m" style={{ fontSize: 30, fontWeight: 500, letterSpacing: '-0.02em' }}>{l?.now ?? ''}</div>
      <div style={{ fontSize: 12, color: 'var(--muted)' }}>{l ? `Nominal ${l.nominal} · Doppler ${l.doppler} · steps every ${l.step}` : 'No transponder data'}</div>
    </section>
  );
}

export default function Satellites() {
  const { stations } = useApp();
  const live = liveStation(stations);
  const [minEl, setMinEl] = useState<number>(15);
  const [modeF, setModeF] = useState<ModeF>('FM + linear');
  const [selId, setSel] = useState(PASSES[0]!.id);
  const [note, setNote] = useState('');

  const passes = PASSES.filter((p) => p.el >= minEl && (modeF === 'All modes' || (modeF === 'FM + linear' ? p.kind !== 'Other' : modeF === 'FM only' ? p.kind === 'FM' : p.kind === 'Linear')));
  const sel = passes.find((p) => p.id === selId) ?? passes[0];
  const info = sel ? SATS[sel.sat] : undefined;
  const nextMinEl = () => setMinEl(MIN_EL[(MIN_EL.indexOf(minEl as 0) + 1) % MIN_EL.length]!);
  const nextMode = () => setModeF(MODES[(MODES.indexOf(modeF) + 1) % MODES.length]!);

  return (
    <>
      <style>{`@media (max-width: 820px) { .sat-passes { flex: 1 1 100% !important; } }`}</style>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Satellites</h1>
        <span style={{ fontSize: 14, color: 'var(--muted)' }}>Passes over {live?.grid ?? 'your grid'} · elements updated today</span>
        <Sample what="Pass prediction" />
        <div style={{ flex: 1 }} />
        <button className="btn" onClick={nextMinEl} title="Click to change">Min elevation: {minEl}°</button>
        <button className="btn" onClick={nextMode} title="Click to change">{modeF}</button>
      </header>

      {note && <div className="soft" role="status" style={{ padding: '8px 12px', fontSize: 13 }}>{note}</div>}

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <section className="card sat-passes" aria-label="Upcoming passes" style={{ flex: '0 1 330px', minWidth: 'min(280px, 100%)', padding: '12px 14px', display: 'flex', flexDirection: 'column', gap: 2 }}>
          <div style={{ display: 'flex', alignItems: 'center', padding: '2px 2px 8px' }}><h2>Next 12 hours</h2></div>
          {passes.length === 0 && <div className="empty">No passes above {minEl}° for this mode.</div>}
          {passes.map((p) => (
            <button key={p.id} type="button" aria-pressed={p.id === sel?.id} onClick={() => setSel(p.id)}
              style={{ display: 'flex', alignItems: 'center', gap: 12, padding: '9px 10px', borderRadius: 8, border: 0, font: 'inherit', textAlign: 'left', cursor: 'pointer', color: 'var(--ink)', background: p.id === sel?.id ? '#E8F1FC' : 'transparent' }}>
              <div style={{ width: 46 }}><div className="m" style={{ fontSize: 13, fontWeight: 600 }}>{p.t}</div><div style={{ fontSize: 11, color: 'var(--muted)' }}>UTC</div></div>
              <div style={{ flex: 1, minWidth: 0 }}><div style={{ fontSize: 13, fontWeight: 600 }}>{p.sat}</div><div style={{ fontSize: 12, color: 'var(--muted)' }}>{p.mode} · {p.dur} min</div></div>
              <span className="m" style={{ fontSize: 13, fontWeight: 600, color: p.el >= 45 ? '#1E6B34' : p.el >= 25 ? 'var(--ink)' : 'var(--muted)' }}>{p.el}°</span>
            </button>
          ))}
        </section>

        {sel && (
          <div style={{ flex: '1 1 620px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 16 }}>
            <section className="card" aria-label={`${sel.sat} pass`} style={{ padding: '18px 20px', display: 'flex', gap: 24, flexWrap: 'wrap', alignItems: 'center' }}>
              <SkyPlot p={sel} />
              <div style={{ flex: 1, minWidth: 'min(260px, 100%)', display: 'flex', flexDirection: 'column', gap: 12 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}><span style={{ fontSize: 24, fontWeight: 700, letterSpacing: '-0.01em' }}>{sel.sat}</span>{info && <span className="chip">{info.chip}</span>}</div>
                <div style={{ display: 'flex', gap: 24, flexWrap: 'wrap' }}>
                  <div><div className="lbl">AOS IN</div><div className="m" style={{ fontSize: 30, fontWeight: 600 }}>{aosIn(sel)}</div></div>
                  <div><div className="lbl">RISES</div><div className="m" style={{ fontSize: 18, fontWeight: 600, paddingTop: 8 }}>{sel.riseAz}° {dir(sel.riseAz)}</div></div>
                  <div><div className="lbl">PEAK</div><div className="m" style={{ fontSize: 18, fontWeight: 600, paddingTop: 8 }}>{sel.el}° · {peakAt(sel)}</div></div>
                  <div><div className="lbl">LENGTH</div><div className="m" style={{ fontSize: 18, fontWeight: 600, paddingTop: 8 }}>{sel.dur} min</div></div>
                </div>
                <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                  <button className="btn bp" onClick={() => setNote(`Rig control is not connected yet, so Doppler tracking for ${sel.sat} was not armed.`)}>Arm Doppler tracking</button>
                  <button className="btn" onClick={() => setNote('Reminders are not connected yet, so no reminder was set.')}>Remind me 5 min before</button>
                </div>
              </div>
            </section>

            <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit,minmax(min(260px, 100%),1fr))', gap: 16 }}>
              <LinkCard label="Uplink" l={info?.up} />
              <LinkCard label="Downlink" l={info?.down} />
            </div>

            <section className="card" style={{ padding: '14px 18px', display: 'flex', alignItems: 'center', gap: 14, flexWrap: 'wrap' }}>
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="#0066CC" strokeWidth="2" strokeLinecap="round" aria-hidden="true"><path d="M4 5h11a3 3 0 0 1 3 3v12H7a3 3 0 0 1-3-3z M4 16a3 3 0 0 1 3-3h11" /></svg>
              <span style={{ fontSize: 13, flex: '1 1 240px' }}>QSOs logged during the pass get satellite name and SAT propagation mode, so LoTW matches them.</span>
              <span className="chip" style={{ whiteSpace: 'normal', height: 'auto', minHeight: 22, padding: '3px 8px' }}>Both rigs on the CI-V bus: polling alternates every 250 ms</span>
            </section>
          </div>
        )}
      </div>
    </>
  );
}
