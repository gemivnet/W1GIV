// Antenna Lab: WSPR A/B tests and NanoVNA sweeps per antenna. Sample data until the WSPR / VNA backend exists; the
// station antenna's name comes from the live station profile.
import { useEffect, useRef, useState } from 'react';
import { liveStation, useApp } from '../app';
import { PageHeader, Sample, Seg } from '../components/ui';
import { ANTENNAS, BANDS, METHODS, STATE_CLS, STATION_ANT_BASE, SWEEPS, TEST, type AbTest, type Antenna, type Sweep } from '../sample/antennaLab';

const tile = { background: '#F5F5F7', borderRadius: 10, padding: '10px 12px' } as const;
const SHORT: Record<string, string> = { cornerV: 'corner V', ew: 'original E–W' };
const BAND_EDGES: [number, number, string][] = [
  [1.8, 2, '160 m'], [3.5, 4, '80 m'], [5.3, 5.41, '60 m'], [7, 7.3, '40 m'], [10.1, 10.15, '30 m'], [14, 14.35, '20 m'], [18.068, 18.168, '17 m'],
  [21, 21.45, '15 m'], [24.89, 24.99, '12 m'], [28, 29.7, '10 m'], [50, 54, '6 m'], [144, 148, '2 m'], [420, 450, '70 cm'], [1240, 1300, '23 cm'],
];
const bandOf = (mhz: number) => BAND_EDGES.find(([lo, hi]) => mhz >= lo - 0.05 && mhz <= hi + 0.05)?.[2];
const today = () => new Date().toLocaleDateString('en-US', { month: 'short', day: '2-digit' });

// SWR chart geometry: the canvas's 160 px plot (labels below) with a non-linear SWR axis (1.0, 1.5, 2.0, 3.0).
const X0 = 40;
const Y_TICKS: [number, number][] = [[1, 140], [1.5, 100], [2, 60], [3, 20]];
function ySwr(s: number) {
  const v = Math.max(1, Math.min(3.2, s));
  for (let i = 1; i < Y_TICKS.length; i++) {
    const [s0, y0] = Y_TICKS[i - 1]!, [s1, y1] = Y_TICKS[i]!;
    if (v <= s1 || i === Y_TICKS.length - 1) return y0 + ((v - s0) / (s1 - s0)) * (y1 - y0);
  }
  return 20;
}
/** Smooth path through the points (Catmull-Rom as cubic Beziers). */
function smooth(p: [number, number][]) {
  if (p.length < 2) return '';
  let d = `M${p[0]![0].toFixed(1)} ${p[0]![1].toFixed(1)}`;
  for (let i = 0; i < p.length - 1; i++) {
    const a = p[i - 1] ?? p[i]!, b = p[i]!, c = p[i + 1]!, e = p[i + 2] ?? c;
    const c1 = [b[0] + (c[0] - a[0]) / 6, b[1] + (c[1] - a[1]) / 6], c2 = [c[0] - (e[0] - b[0]) / 6, c[1] - (e[1] - b[1]) / 6];
    d += ` C${c1[0]!.toFixed(1)} ${c1[1]!.toFixed(1)} ${c2[0]!.toFixed(1)} ${c2[1]!.toFixed(1)} ${c[0].toFixed(1)} ${c[1].toFixed(1)}`;
  }
  return d;
}
const minOf = (s: Sweep) => s.points.reduce((m, p) => (p[1] < m[1] ? p : m));

/** Touchstone .s1p reader: returns [MHz, SWR] points, thinned to about 100. */
function parseS1p(text: string): [number, number][] {
  let unit = 1e3, fmt = 'MA'; // Touchstone defaults: GHz, magnitude-angle
  const out: [number, number][] = [];
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.split('!')[0]!.trim();
    if (!line) continue;
    if (line.startsWith('#')) {
      const t = line.slice(1).trim().toUpperCase().split(/\s+/);
      for (const w of t) {
        if (w === 'HZ') unit = 1e-6; else if (w === 'KHZ') unit = 1e-3; else if (w === 'MHZ') unit = 1; else if (w === 'GHZ') unit = 1e3;
        if (w === 'RI' || w === 'MA' || w === 'DB') fmt = w;
      }
      continue;
    }
    const [f, a, b] = line.split(/\s+/).map(Number);
    if (!Number.isFinite(f) || !Number.isFinite(a) || !Number.isFinite(b)) continue;
    const g = Math.min(0.999, fmt === 'RI' ? Math.hypot(a!, b!) : fmt === 'DB' ? 10 ** (a! / 20) : a!);
    out.push([f! * unit, (1 + g) / (1 - g)]);
  }
  const step = Math.max(1, Math.ceil(out.length / 100));
  return out.filter((_, i) => i % step === 0 || i === out.length - 1);
}

function SwrChart({ main, cmp }: { main: Sweep; cmp?: Sweep }) {
  // Draw at the real pixel width so the curve fills the card without stretching the text.
  const box = useRef<HTMLDivElement>(null);
  const [w, setW] = useState(600);
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setW(Math.max(280, Math.round(el.clientWidth))));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  const x1 = w - 10;
  const lo = main.points[0]![0], hi = main.points[main.points.length - 1]![0];
  const x = (f: number) => X0 + ((f - lo) / (hi - lo || 1)) * (x1 - X0);
  const pts = (s: Sweep) => s.points.filter(([f]) => f >= lo - 1e-9 && f <= hi + 1e-9).map(([f, v]) => [x(f), ySwr(v)] as [number, number]);
  const m = minOf(main), mx = x(m[0]), my = ySwr(m[1]);
  const span = hi - lo, dec = span >= 10 ? 1 : span >= 1 ? 2 : 3;
  const nt = w < 460 ? 3 : 6;
  const ticks = Array.from({ length: nt }, (_, i) => lo + (span * i) / (nt - 1));
  const cm = cmp && minOf(cmp);
  const label = `SWR from ${lo.toFixed(dec)} to ${hi.toFixed(dec)} MHz. ${main.label} minimum ${m[1].toFixed(1)} at ${m[0].toFixed(dec)} MHz${cm ? `; ${cmp.label} minimum ${cm[1].toFixed(1)} at ${cm[0].toFixed(dec)}` : ''}.`;
  const right = mx > w - 120;
  return (
    <div ref={box}>
      <svg viewBox={`0 0 ${w} 172`} role="img" aria-label={label} style={{ width: '100%', height: 172, display: 'block' }}>
        <g stroke="#EEEEF0" strokeWidth="1"><path d={Y_TICKS.map(([, y]) => `M${X0} ${y}H${x1}`).join(' ')} /></g>
        <g fontSize="11" fill="#6E6E73" fontFamily="ui-monospace,monospace">
          {Y_TICKS.map(([s, y]) => <text key={s} x="8" y={y + 4}>{s.toFixed(1)}</text>)}
          {ticks.map((f, i) => <text key={i} x={x(f)} y="168" textAnchor={i === 0 ? 'start' : i === ticks.length - 1 ? 'end' : 'middle'}>{f.toFixed(dec)}</text>)}
        </g>
        {cmp && <path d={smooth(pts(cmp))} fill="none" stroke="#8E8E93" strokeWidth="2" strokeDasharray="5 4" />}
        <path d={smooth(pts(main))} fill="none" stroke="#0071E3" strokeWidth="2.5" />
        <circle cx={mx} cy={my} r="4" fill="#0071E3" />
        <text x={right ? mx - 8 : mx + 8} y={my - 8} textAnchor={right ? 'end' : 'start'} fontSize="11" fill="#0058B0" fontFamily="ui-monospace,monospace">{m[1].toFixed(1)} @ {m[0].toFixed(dec)}</text>
      </svg>
    </div>
  );
}

export default function AntennaLab() {
  const { stations } = useApp();
  const live = liveStation(stations);
  const [selId, setSel] = useState('cornerV');
  const [method, setMethod] = useState(METHODS[0]!.key);
  const [test, setTest] = useState<AbTest>(TEST);
  const [sweeps, setSweeps] = useState<Sweep[]>(SWEEPS);
  const [form, setForm] = useState<{ a: string; b: string; band: string } | null>(null);
  const [note, setNote] = useState('');
  const file = useRef<HTMLInputElement>(null);

  // The G5RV entries are the station antenna: name them after the live station's antenna when the profile has one.
  const base = live?.antenna ?? STATION_ANT_BASE;
  const ants: Antenna[] = ANTENNAS.map((a) => (SHORT[a.id] ? { ...a, n: a.n.replace(STATION_ANT_BASE, base) } : a));
  const nameOf = (id: string) => ants.find((a) => a.id === id)?.n ?? id;
  const shortOf = (id: string) => (SHORT[id] ? `${base} ${SHORT[id]}` : nameOf(id));
  const sel = ants.find((a) => a.id === selId) ?? ants[0]!;

  const inTest = test.a === sel.id || test.b === sel.id;
  const partner = test.a === sel.id ? test.b : test.a;
  const own = sweeps.filter((s) => s.ant === sel.id);
  const main = own[own.length - 1];
  const overlaps = (s: Sweep) => !!main && s.points.some(([f]) => f >= main.points[0]![0] && f <= main.points[main.points.length - 1]![0]);
  // Compare with this antenna's previous sweep over the same range, else the test partner's latest one.
  const cmp = main && ([...own.slice(0, -1)].reverse().find(overlaps) ?? (inTest ? [...sweeps].reverse().find((s) => s.ant === partner && overlaps(s)) : undefined));
  const mainBand = main && bandOf((main.points[0]![0] + main.points[main.points.length - 1]![0]) / 2);

  const delta = test.delta.map((v) => { const h = Math.round(Math.abs(v) * 12); return v >= 0 ? { top: 60 - h, h, c: '#0071E3', v } : { top: 60, h, c: '#E8833A', v }; });
  const methodNote = METHODS.find((x) => x.key === method)!.note;

  function startTest() {
    if (!form || form.a === form.b) return;
    setTest({ a: form.a, b: form.b, band: form.band, day: 1, days: 7, spots: [0, 0], snrDelta: 0, reporters: [0, 0], bestDx: 0, delta: [] });
    if (form.a !== sel.id && form.b !== sel.id) setSel(form.a);
    setForm(null);
    setNote(`A/B test started on ${form.band.toLowerCase()} WSPR. First results after the next two-minute cycle.`);
  }
  async function importSweep(f: File) {
    const points = parseS1p(await f.text());
    if (file.current) file.current.value = '';
    if (points.length < 2) { setNote(`${f.name}: no S11 data found. Expected a Touchstone .s1p file.`); return; }
    const d = today();
    setSweeps((x) => [...x, { id: `s${Date.now()}`, ant: sel.id, date: d, label: d, points }]);
    setNote(`${f.name}: ${points.length} points added to ${sel.n}.`);
  }

  return (
    <>
      <PageHeader title="Antenna Lab" sub="WSPR A/B tests and NanoVNA sweeps, kept per antenna">
        <Sample what="WSPR and NanoVNA data" />
        <input ref={file} type="file" accept=".s1p" hidden onChange={(e) => e.target.files?.[0] && importSweep(e.target.files[0])} />
        <button className="btn" onClick={() => file.current?.click()}>Import sweep (.s1p)</button>
        <button className="btn bp" onClick={() => setForm({ a: sel.id, b: ants.find((a) => a.id !== sel.id)!.id, band: '20 M' })}>New A/B test</button>
      </PageHeader>

      {note && <div className="soft" role="status" style={{ padding: '8px 12px', fontSize: 13 }}>{note}</div>}

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <style>{`@media (max-width: 820px) { .al-ants { flex: 1 1 100% !important; } }`}</style>
        <section className="card al-ants" aria-label="Antennas" style={{ flex: '0 1 260px', minWidth: 'min(230px, 100%)', padding: '12px 14px', display: 'flex', flexDirection: 'column', gap: 2 }}>
          <span className="lbl" style={{ padding: '2px 0 8px' }}>ANTENNAS</span>
          {ants.map((a) => (
            <a key={a.id} href={`#${a.id}`} aria-current={a.id === sel.id ? 'true' : undefined} onClick={(e) => { e.preventDefault(); setSel(a.id); }}
              style={{ display: 'flex', flexDirection: 'column', gap: 2, padding: '9px 10px', borderRadius: 8, textDecoration: 'none', color: 'var(--ink)', background: a.id === sel.id ? '#E3E3E8' : 'transparent' }}>
              <span style={{ display: 'flex', alignItems: 'center', gap: 6 }}><span style={{ fontSize: 13, fontWeight: 600, flex: 1 }}>{a.n}</span><span className={STATE_CLS[a.st]}>{a.st}</span></span>
              <span style={{ fontSize: 12, color: 'var(--muted)' }}>{a.sub}</span>
            </a>
          ))}
        </section>

        <div style={{ flex: '1 1 600px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 16 }}>
          {form && (
            <form className="card" onSubmit={(e) => { e.preventDefault(); startTest(); }} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
              <h2>New A/B test</h2>
              <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap', alignItems: 'flex-end' }}>
                <label style={{ flex: '1 1 180px', display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">ANTENNA A</span>
                  <select className="inp" value={form.a} onChange={(e) => setForm({ ...form, a: e.target.value })}>{ants.map((a) => <option key={a.id} value={a.id}>{a.n}</option>)}</select></label>
                <label style={{ flex: '1 1 180px', display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">ANTENNA B</span>
                  <select className="inp" value={form.b} onChange={(e) => setForm({ ...form, b: e.target.value })}>{ants.map((a) => <option key={a.id} value={a.id}>{a.n}</option>)}</select></label>
                <label style={{ flex: '0 1 110px', display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">BAND</span>
                  <select className="inp" value={form.band} onChange={(e) => setForm({ ...form, band: e.target.value })}>{BANDS.map((b) => <option key={b} value={b}>{b.toLowerCase()}</option>)}</select></label>
              </div>
              <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                <span style={{ fontSize: 12, color: form.a === form.b ? '#B0001A' : 'var(--muted)', flex: 1 }}>{form.a === form.b ? 'Pick two different antennas.' : `${method} method, 7 days. This replaces the running test.`}</span>
                <button type="button" className="btn" onClick={() => setForm(null)}>Cancel</button>
                <button type="submit" className="btn bp" disabled={form.a === form.b}>Start test</button>
              </div>
            </form>
          )}

          {inTest ? (
            <section className="card" aria-label="A/B test" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 14 }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
                <div>
                  <div className="lbl">A/B TEST · {test.band} WSPR · DAY {test.day} OF {test.days}</div>
                  <div style={{ fontSize: 18, fontWeight: 700, marginTop: 2 }}>{shortOf(test.a)} <span style={{ color: 'var(--muted)', fontWeight: 500 }}>vs</span> {shortOf(test.b)}</div>
                </div>
                <div style={{ flex: 1 }} />
                <Seg label="Method" value={method} options={METHODS.map((m) => m.key)} onChange={setMethod} />
              </div>
              <div style={{ fontSize: 12, color: 'var(--muted)', marginTop: -6 }}>{methodNote}</div>
              <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit,minmax(130px,1fr))', gap: 10 }}>
                <div style={tile}><div className="lbl">SPOTS A / B</div><div className="m" style={{ fontSize: 20, fontWeight: 600 }}>{test.spots[0]} <span style={{ color: 'var(--muted)', fontWeight: 500 }}>/ {test.spots[1]}</span></div></div>
                <div style={tile}><div className="lbl">MEDIAN SNR Δ</div><div className="m" style={{ fontSize: 20, fontWeight: 600, color: test.snrDelta >= 0 ? '#0058B0' : '#9A3D00' }}>{test.delta.length ? `${test.snrDelta >= 0 ? '+' : '−'}${Math.abs(test.snrDelta).toFixed(1)} dB ${test.snrDelta >= 0 ? 'A' : 'B'}` : 'No data'}</div></div>
                <div style={tile}><div className="lbl">UNIQUE REPORTERS</div><div className="m" style={{ fontSize: 20, fontWeight: 600 }}>{test.reporters[0]} <span style={{ color: 'var(--muted)', fontWeight: 500 }}>/ {test.reporters[1]}</span></div></div>
                <div style={tile}><div className="lbl">BEST DX</div><div className="m" style={{ fontSize: 20, fontWeight: 600 }}>{test.bestDx ? `${test.bestDx.toLocaleString('en-US')} km` : 'No data'}</div></div>
              </div>
              <div>
                <div style={{ display: 'flex', alignItems: 'center', gap: 14, fontSize: 12, color: 'var(--ink2)', marginBottom: 8, flexWrap: 'wrap' }}>
                  <span className="lbl" style={{ flex: 1 }}>SNR DIFFERENCE BY HOUR (A − B), COMMON REPORTERS</span>
                  <span style={{ display: 'flex', alignItems: 'center', gap: 5 }}><span style={{ width: 10, height: 10, borderRadius: 2, background: '#0071E3' }} />A better</span>
                  <span style={{ display: 'flex', alignItems: 'center', gap: 5 }}><span style={{ width: 10, height: 10, borderRadius: 2, background: '#E8833A' }} />B better</span>
                </div>
                {delta.length ? (
                  <div role="img" aria-label={`Hourly SNR difference, A minus B: ${test.delta.map((v, i) => `${String(i).padStart(2, '0')}Z ${v > 0 ? '+' : ''}${v} dB`).join(', ')}`}
                    style={{ position: 'relative', height: 120, display: 'flex', alignItems: 'center', gap: 4 }}>
                    <div style={{ position: 'absolute', left: 0, right: 0, top: 60, height: 1, background: 'var(--field)' }} />
                    {delta.map((d, i) => (
                      <div key={i} title={`${String(i).padStart(2, '0')}Z: ${d.v > 0 ? '+' : ''}${d.v} dB`} style={{ flex: 1, height: 120, position: 'relative' }}>
                        <div style={{ position: 'absolute', left: 0, right: 0, top: d.top, height: d.h, background: d.c, borderRadius: 2 }} />
                      </div>
                    ))}
                  </div>
                ) : <div className="soft" style={{ height: 120, display: 'flex', alignItems: 'center', justifyContent: 'center', fontSize: 13, color: 'var(--muted)' }}>Collecting spots. The chart fills in as reporters hear both antennas.</div>}
                <div className="m" style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11, color: 'var(--muted)', marginTop: 4 }}><span>00Z</span><span>06Z</span><span>12Z</span><span>18Z</span><span>23Z</span></div>
              </div>
            </section>
          ) : (
            <section className="card" aria-label="A/B test" style={{ padding: '16px 18px', display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
              <div style={{ flex: 1, minWidth: 200 }}><h2>No A/B test for {sel.n}</h2><div style={{ fontSize: 13, color: 'var(--muted)', marginTop: 2 }}>The running test compares {shortOf(test.a)} and {shortOf(test.b)}.</div></div>
              <button className="btn" onClick={() => setForm({ a: sel.id, b: test.a === sel.id ? test.b : test.a, band: test.band })}>Test this antenna</button>
            </section>
          )}

          <section className="card" aria-label="NanoVNA sweep" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
              <h2>NanoVNA · {main ? shortOf(sel.id) : sel.n}</h2>
              {main && <span className="chip">SWR{mainBand ? ` · ${mainBand}` : ''}</span>}
              <div style={{ flex: 1 }} />
              {main && <span style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--ink2)' }}><span style={{ width: 16, height: 2, background: '#0071E3' }} />{main.label}</span>}
              {cmp && <span style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--ink2)' }}><span style={{ width: 16, height: 0, borderTop: '2px dashed #8E8E93' }} />{cmp.label}</span>}
            </div>
            {main ? <SwrChart main={main} cmp={cmp} /> : (
              <div className="empty">No sweeps for this antenna yet. Import a .s1p file from the NanoVNA.</div>
            )}
          </section>
        </div>
      </div>
    </>
  );
}
