// Antenna Lab: the real antenna inventory, NanoVNA .s1p sweeps stored per antenna, and WSPR A/B tests computed from
// the station's own spots on wspr.live (the backend queries and caches them).
import { useEffect, useRef, useState, type FormEvent } from 'react';
import { useLoad } from '../api';
import { PageHeader, Seg, Loading, Failed } from '../components/ui';
import { rigsApi, type Antenna, type AntStatus, type AbTest, type Sweep } from '../api/rigs';

const tile = { background: '#F5F5F7', borderRadius: 10, padding: '10px 12px' } as const;
const fld = { display: 'flex', flexDirection: 'column', gap: 4 } as const;
const STATE_CLS: Record<AntStatus, string> = { up: 'chip ok', retired: 'chip', planned: 'chip info', stored: 'chip' };
const STATE_LABEL: Record<AntStatus, string> = { up: 'Up', retired: 'Retired', planned: 'Planned', stored: 'Stored' };
const BANDS = ['160 M', '80 M', '60 M', '40 M', '30 M', '20 M', '17 M', '15 M', '12 M', '10 M', '6 M', '2 M'];
const METHODS: { key: AbTest['method']; label: string; note: string }[] = [
  { key: 'sequential', label: 'Sequential', note: 'One antenna up at a time, swapped every UTC day (A on day 1, B on day 2). Only reporters who heard both count, with SNR normalised by your reported power, so different days compare fairly.' },
  { key: 'alternating', label: 'Alternating', note: 'Both antennas up, switched every 10 minutes of the UTC clock (A on :00 to :09, B on :10 to :19, and so on). Most accurate.' },
];
const BAND_EDGES: [number, number, string][] = [
  [1.8, 2, '160 m'], [3.5, 4, '80 m'], [5.3, 5.41, '60 m'], [7, 7.3, '40 m'], [10.1, 10.15, '30 m'], [14, 14.35, '20 m'], [18.068, 18.168, '17 m'],
  [21, 21.45, '15 m'], [24.89, 24.99, '12 m'], [28, 29.7, '10 m'], [50, 54, '6 m'], [144, 148, '2 m'], [420, 450, '70 cm'], [1240, 1300, '23 cm'],
];
const bandOf = (mhz: number) => BAND_EDGES.find(([lo, hi]) => mhz >= lo - 0.05 && mhz <= hi + 0.05)?.[2];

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

function AbPanel({ test, nameOf, onDelete }: { test: AbTest; nameOf: (id: number) => string; onDelete: () => void }) {
  const res = useLoad(() => rigsApi.abResult(test.id), [test.id]);
  // Refresh while the test runs (the server caches wspr.live for 10 minutes).
  useEffect(() => {
    if (res.data?.finished) return;
    const t = setInterval(res.reload, 10 * 60_000);
    return () => clearInterval(t);
  }, [res.data?.finished, res.reload]);
  const o = res.data, r = o?.result;
  const method = METHODS.find((m) => m.key === test.method)!;
  const hourly = r?.hourly ?? [];
  const has = hourly.some((v) => v !== null);
  const bars = hourly.map((v) => {
    if (v === null) return null;
    const h = Math.min(60, Math.round(Math.abs(v) * 12));
    return v >= 0 ? { top: 60 - h, h, c: '#0071E3', v } : { top: 60, h, c: '#E8833A', v };
  });
  const startsIn = Date.parse(test.start) > Date.now();
  const best = r ? Math.max(r.bestDx[0], r.bestDx[1]) : 0;
  return (
    <section className="card" aria-label="A/B test" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 14 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <div>
          <div className="lbl">A/B TEST · {test.band} WSPR · {o?.finished ? `FINISHED · ${test.days} DAYS` : `DAY ${Math.max(1, o?.day ?? 1)} OF ${test.days}`} · {test.callsign}</div>
          <div style={{ fontSize: 18, fontWeight: 700, marginTop: 2 }}>{nameOf(test.a)} <span style={{ color: 'var(--muted)', fontWeight: 500 }}>vs</span> {nameOf(test.b)}</div>
        </div>
        <div style={{ flex: 1 }} />
        <span className="chip">{method.label}</span>
        <button className="btn br" style={{ height: 28 }} onClick={onDelete}>Delete test</button>
      </div>
      <div style={{ fontSize: 12, color: 'var(--muted)', marginTop: -6 }}>{method.note}</div>
      {res.error && <div role="alert" style={{ fontSize: 13, color: '#B0001A' }}>Could not load the result: {res.error}</div>}
      {o?.error && <div role="alert" style={{ fontSize: 13, color: '#9A3D00' }}>{o.error}. Showing the last result we have.</div>}
      <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit,minmax(130px,1fr))', gap: 10 }}>
        <div style={tile}><div className="lbl">SPOTS A / B</div><div className="m" style={{ fontSize: 20, fontWeight: 600 }}>{r ? <>{r.spots[0]} <span style={{ color: 'var(--muted)', fontWeight: 500 }}>/ {r.spots[1]}</span></> : '…'}</div></div>
        <div style={tile}><div className="lbl">MEDIAN SNR Δ</div><div className="m" style={{ fontSize: 20, fontWeight: 600, color: !r || r.snrDelta === null ? undefined : r.snrDelta >= 0 ? '#0058B0' : '#9A3D00' }}>{!r ? '…' : r.snrDelta === null ? 'No data' : `${r.snrDelta >= 0 ? '+' : '−'}${Math.abs(r.snrDelta).toFixed(1)} dB ${r.snrDelta >= 0 ? 'A' : 'B'}`}</div></div>
        <div style={tile}><div className="lbl">UNIQUE REPORTERS</div><div className="m" style={{ fontSize: 20, fontWeight: 600 }}>{r ? <>{r.reporters[0]} <span style={{ color: 'var(--muted)', fontWeight: 500 }}>/ {r.reporters[1]}</span></> : '…'}</div></div>
        <div style={tile}><div className="lbl">BEST DX</div><div className="m" style={{ fontSize: 20, fontWeight: 600 }}>{!r ? '…' : best ? `${best.toLocaleString('en-US')} km` : 'No data'}</div></div>
      </div>
      <div>
        <div style={{ display: 'flex', alignItems: 'center', gap: 14, fontSize: 12, color: 'var(--ink2)', marginBottom: 8, flexWrap: 'wrap' }}>
          <span className="lbl" style={{ flex: 1 }}>SNR DIFFERENCE BY HOUR (A − B), COMMON REPORTERS</span>
          <span style={{ display: 'flex', alignItems: 'center', gap: 5 }}><span style={{ width: 10, height: 10, borderRadius: 2, background: '#0071E3' }} />A better</span>
          <span style={{ display: 'flex', alignItems: 'center', gap: 5 }}><span style={{ width: 10, height: 10, borderRadius: 2, background: '#E8833A' }} />B better</span>
        </div>
        {has ? (
          <div role="img" aria-label={`Hourly SNR difference, A minus B: ${hourly.map((v, i) => `${String(i).padStart(2, '0')}Z ${v === null ? 'no data' : `${v > 0 ? '+' : ''}${v} dB`}`).join(', ')}`}
            style={{ position: 'relative', height: 120, display: 'flex', alignItems: 'center', gap: 4 }}>
            <div style={{ position: 'absolute', left: 0, right: 0, top: 60, height: 1, background: 'var(--field)' }} />
            {bars.map((d, i) => (
              <div key={i} title={`${String(i).padStart(2, '0')}Z: ${d ? `${d.v > 0 ? '+' : ''}${d.v} dB` : 'no common reporters'}`} style={{ flex: 1, height: 120, position: 'relative' }}>
                {d && <div style={{ position: 'absolute', left: 0, right: 0, top: d.top, height: d.h, background: d.c, borderRadius: 2 }} />}
              </div>
            ))}
          </div>
        ) : (
          <div className="soft" style={{ height: 120, display: 'flex', alignItems: 'center', justifyContent: 'center', fontSize: 13, color: 'var(--muted)', textAlign: 'center', padding: '0 12px' }}>
            {res.loading && !o ? 'Loading spots from wspr.live…' : startsIn ? 'The test has not started yet.' : 'Collecting spots. The chart fills in as reporters hear both antennas.'}
          </div>
        )}
        <div className="m" style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11, color: 'var(--muted)', marginTop: 4 }}><span>00Z</span><span>06Z</span><span>12Z</span><span>18Z</span><span>23Z</span></div>
      </div>
      {o?.fetchedAt && <div style={{ fontSize: 11, color: 'var(--muted)' }}>From wspr.live, fetched {new Date(o.fetchedAt).toLocaleString('en-US', { month: 'short', day: '2-digit', hour: '2-digit', minute: '2-digit' })}.</div>}
    </section>
  );
}

interface AntDraft { name: string; type: string; bands: string; status: AntStatus; notes: string }
const blankAnt: AntDraft = { name: '', type: '', bands: '', status: 'up', notes: '' };

export default function AntennaLab() {
  const ants = useLoad(rigsApi.antennas);
  const sweepsQ = useLoad(() => rigsApi.sweeps());
  const tests = useLoad(rigsApi.abTests);
  const [selId, setSel] = useState<number | null>(null);
  const [form, setForm] = useState<{ a: number; b: number; band: string; method: AbTest['method']; days: string } | null>(null);
  const [antForm, setAntForm] = useState<{ id: number | null; d: AntDraft } | null>(null);
  const [note, setNote] = useState('');
  const file = useRef<HTMLInputElement>(null);

  if (ants.error) return <><PageHeader title="Antenna Lab" /><Failed error={ants.error} retry={ants.reload} /></>;
  if (!ants.data) return <><PageHeader title="Antenna Lab" /><Loading /></>;
  const list: Antenna[] = ants.data;
  const sweeps = sweepsQ.data ?? [];
  const sel = list.find((a) => a.id === selId) ?? list.find((a) => a.status === 'up') ?? list[0];
  const nameOf = (id: number) => list.find((a) => a.id === id)?.name ?? `#${id}`;
  const allTests = tests.data?.tests ?? [];
  const test = sel ? allTests.find((t) => t.a === sel.id || t.b === sel.id) : undefined;
  const latest = allTests[0];

  const own = sel ? sweeps.filter((s) => s.antennaId === sel.id) : [];
  const main = own[own.length - 1];
  const overlaps = (s: Sweep) => !!main && s.points.some(([f]) => f >= main.points[0]![0] && f <= main.points[main.points.length - 1]![0]);
  const partner = test && sel ? (test.a === sel.id ? test.b : test.a) : undefined;
  // Compare with this antenna's previous sweep over the same range, else the test partner's latest one.
  const cmp = main && ([...own.slice(0, -1)].reverse().find(overlaps) ?? (partner ? [...sweeps].reverse().find((s) => s.antennaId === partner && overlaps(s)) : undefined));
  const cmpLabel = cmp && (cmp.antennaId !== sel?.id ? `${cmp.label} (${nameOf(cmp.antennaId)})` : cmp.label);
  const mainBand = main && bandOf((main.points[0]![0] + main.points[main.points.length - 1]![0]) / 2);

  async function act(fn: () => Promise<unknown>, done?: string) {
    try { await fn(); if (done !== undefined) setNote(done); } catch (e) { setNote((e as Error).message); }
  }
  async function startTest(e: FormEvent) {
    e.preventDefault();
    if (!form || form.a === form.b) return;
    await act(async () => {
      await rigsApi.createAbTest({ a: form.a, b: form.b, band: form.band, method: form.method, days: Number(form.days) || 7 });
      if (sel && form.a !== sel.id && form.b !== sel.id) setSel(form.a);
      setForm(null); tests.reload();
    }, `A/B test started on ${form.band.toLowerCase()} WSPR. Results come from wspr.live as reporters upload spots.`);
  }
  async function importSweep(f: File) {
    const text = await f.text();
    if (file.current) file.current.value = '';
    if (!sel) return;
    await act(async () => {
      const s = await rigsApi.addSweep(sel.id, text, f.name);
      setNote(`${f.name}: ${s.points.length} points added to ${sel.name}.`);
      sweepsQ.reload(); ants.reload();
    });
  }
  async function saveAnt(e: FormEvent) {
    e.preventDefault();
    if (!antForm) return;
    const body = { ...antForm.d, bands: antForm.d.bands.split(',').map((s) => s.trim()).filter(Boolean) };
    await act(async () => {
      const a = antForm.id ? await rigsApi.updateAntenna(antForm.id, body) : await rigsApi.createAntenna(body);
      setSel(a.id); setAntForm(null); ants.reload();
    }, '');
  }
  async function removeAnt(a: Antenna) {
    if (!window.confirm(`Delete ${a.name}? Its sweeps and A/B tests go with it, and rigs using it as a preset lose the preset.`)) return;
    await act(async () => { await rigsApi.removeAntenna(a.id); setSel(null); ants.reload(); sweepsQ.reload(); tests.reload(); }, `${a.name} deleted.`);
  }

  const sub = (a: Antenna) => [a.type, a.bands.join(' ')].filter(Boolean).join(' · ') || a.notes || ' ';
  const setA = (k: keyof AntDraft) => (e: { target: { value: string } }) => antForm && setAntForm({ ...antForm, d: { ...antForm.d, [k]: e.target.value } });

  return (
    <>
      <PageHeader title="Antenna Lab" sub="WSPR A/B tests and NanoVNA sweeps, kept per antenna">
        <input ref={file} type="file" accept=".s1p" hidden onChange={(e) => e.target.files?.[0] && importSweep(e.target.files[0])} />
        <button className="btn" disabled={!sel} onClick={() => file.current?.click()}>Import sweep (.s1p)</button>
        {list.length < 2 && <span style={{ fontSize: 12, color: 'var(--muted)' }}>An A/B test needs two antennas</span>}
        <button className="btn bp" disabled={list.length < 2} title={list.length < 2 ? 'An A/B test needs two antennas' : undefined} onClick={() => sel && setForm({ a: sel.id, b: list.find((a) => a.id !== sel.id)!.id, band: '20 M', method: 'sequential', days: '7' })}>New A/B test</button>
      </PageHeader>

      {note && <div className="soft" role="status" style={{ padding: '8px 12px', fontSize: 13 }}>{note}</div>}

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <style>{`@media (max-width: 820px) { .al-ants { flex: 1 1 100% !important; } }`}</style>
        <section className="card al-ants" aria-label="Antennas" style={{ flex: '0 1 260px', minWidth: 'min(230px, 100%)', padding: '12px 14px', display: 'flex', flexDirection: 'column', gap: 2 }}>
          <span className="lbl" style={{ padding: '2px 0 8px' }}>ANTENNAS</span>
          {list.length === 0 && <div style={{ fontSize: 13, color: 'var(--muted)', padding: '4px 0 8px' }}>No antennas yet.</div>}
          {list.map((a) => (
            <a key={a.id} href={`#ant-${a.id}`} aria-current={a.id === sel?.id ? 'true' : undefined} onClick={(e) => { e.preventDefault(); setSel(a.id); setAntForm(null); }}
              style={{ display: 'flex', flexDirection: 'column', gap: 2, padding: '9px 10px', borderRadius: 8, textDecoration: 'none', color: 'var(--ink)', background: a.id === sel?.id ? '#E3E3E8' : 'transparent' }}>
              <span style={{ display: 'flex', alignItems: 'center', gap: 6 }}><span style={{ fontSize: 13, fontWeight: 600, flex: 1 }}>{a.name}</span><span className={STATE_CLS[a.status]}>{STATE_LABEL[a.status]}</span></span>
              <span style={{ fontSize: 12, color: 'var(--muted)' }}>{sub(a)}</span>
            </a>
          ))}
          <div style={{ display: 'flex', gap: 6, paddingTop: 8 }}>
            <button className="btn" style={{ flex: 1, justifyContent: 'center', height: 28 }} onClick={() => setAntForm({ id: null, d: blankAnt })}>Add antenna</button>
            {sel && <button className="btn" style={{ height: 28 }} onClick={() => setAntForm({ id: sel.id, d: { name: sel.name, type: sel.type, bands: sel.bands.join(', '), status: sel.status, notes: sel.notes } })}>Edit</button>}
          </div>
        </section>

        <div style={{ flex: '1 1 600px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 16 }}>
          {antForm && (
            <form className="card" onSubmit={saveAnt} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
              <h2>{antForm.id ? `Edit ${nameOf(antForm.id)}` : 'Add antenna'}</h2>
              <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
                <label style={{ ...fld, flex: '2 1 180px' }}><span className="lbl">NAME</span><input className="inp" autoFocus value={antForm.d.name} onChange={setA('name')} placeholder="Ladder line doublet" /></label>
                <label style={{ ...fld, flex: '1 1 140px' }}><span className="lbl">TYPE</span><input className="inp" value={antForm.d.type} onChange={setA('type')} placeholder="Doublet" /></label>
                <label style={{ ...fld, flex: '0 1 120px' }}><span className="lbl">STATUS</span>
                  <select className="inp" value={antForm.d.status} onChange={setA('status')}>{(Object.keys(STATE_LABEL) as AntStatus[]).map((s) => <option key={s} value={s}>{STATE_LABEL[s]}</option>)}</select></label>
              </div>
              <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
                <label style={{ ...fld, flex: '1 1 180px' }}><span className="lbl">BANDS</span><input className="inp" value={antForm.d.bands} onChange={setA('bands')} placeholder="40m, 20m, 10m" /></label>
                <label style={{ ...fld, flex: '2 1 220px' }}><span className="lbl">NOTES</span><input className="inp" value={antForm.d.notes} onChange={setA('notes')} /></label>
              </div>
              <div style={{ display: 'flex', gap: 8, justifyContent: 'flex-end' }}>
                {antForm.id && <button type="button" className="btn br" style={{ marginRight: 'auto' }} onClick={() => sel && removeAnt(sel)}>Delete</button>}
                <button type="button" className="btn" onClick={() => setAntForm(null)}>Cancel</button>
                <button type="submit" className="btn bp" disabled={!antForm.d.name.trim()}>Save</button>
              </div>
            </form>
          )}

          {form && (
            <form className="card" onSubmit={startTest} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
              <h2>New A/B test</h2>
              <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap', alignItems: 'flex-end' }}>
                <label style={{ ...fld, flex: '1 1 180px' }}><span className="lbl">ANTENNA A</span>
                  <select className="inp" value={form.a} onChange={(e) => setForm({ ...form, a: Number(e.target.value) })}>{list.map((a) => <option key={a.id} value={a.id}>{a.name}</option>)}</select></label>
                <label style={{ ...fld, flex: '1 1 180px' }}><span className="lbl">ANTENNA B</span>
                  <select className="inp" value={form.b} onChange={(e) => setForm({ ...form, b: Number(e.target.value) })}>{list.map((a) => <option key={a.id} value={a.id}>{a.name}</option>)}</select></label>
                <label style={{ ...fld, flex: '0 1 100px' }}><span className="lbl">BAND</span>
                  <select className="inp" value={form.band} onChange={(e) => setForm({ ...form, band: e.target.value })}>{BANDS.map((b) => <option key={b} value={b}>{b.toLowerCase()}</option>)}</select></label>
                <label style={{ ...fld, flex: '0 1 80px' }}><span className="lbl">DAYS</span><input className="inp m" inputMode="numeric" value={form.days} onChange={(e) => setForm({ ...form, days: e.target.value })} /></label>
              </div>
              <Seg label="Method" value={form.method} options={METHODS.map((m) => ({ value: m.key, label: m.label }))} onChange={(v) => setForm({ ...form, method: v })} />
              <div style={{ fontSize: 12, color: 'var(--muted)' }}>{METHODS.find((m) => m.key === form.method)!.note}</div>
              <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                <span style={{ fontSize: 12, color: form.a === form.b ? '#B0001A' : 'var(--muted)', flex: 1 }}>{form.a === form.b ? 'Pick two different antennas.' : `Starts at the top of this hour. Spots for ${tests.data?.callsign || 'your call'} come from wspr.live.`}</span>
                <button type="button" className="btn" onClick={() => setForm(null)}>Cancel</button>
                <button type="submit" className="btn bp" disabled={form.a === form.b}>Start test</button>
              </div>
            </form>
          )}

          {!sel ? <div className="card empty">Add an antenna to keep sweeps and A/B tests for it.</div> : (
            <>
              {test ? <AbPanel key={test.id} test={test} nameOf={nameOf} onDelete={() => {
                if (window.confirm('Delete this A/B test? The spots stay on wspr.live.')) void act(async () => { await rigsApi.removeAbTest(test.id); tests.reload(); }, 'A/B test deleted.');
              }} /> : (
                <section className="card" aria-label="A/B test" style={{ padding: '16px 18px', display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
                  <div style={{ flex: 1, minWidth: 200 }}><h2>No A/B test for {sel.name}</h2>
                    <div style={{ fontSize: 13, color: 'var(--muted)', marginTop: 2 }}>{latest ? `The latest test compares ${nameOf(latest.a)} and ${nameOf(latest.b)}.` : 'Run WSPR on two antennas and compare them from your own spots.'}</div></div>
                  {list.length > 1 && <button className="btn" onClick={() => setForm({ a: sel.id, b: list.find((a) => a.id !== sel.id)!.id, band: '20 M', method: 'sequential', days: '7' })}>Test this antenna</button>}
                </section>
              )}

              <section className="card" aria-label="NanoVNA sweep" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
                  <h2>NanoVNA · {sel.name}</h2>
                  {main && <span className="chip">SWR{mainBand ? ` · ${mainBand}` : ''}</span>}
                  <div style={{ flex: 1 }} />
                  {main && <span style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--ink2)' }}><span style={{ width: 16, height: 2, background: '#0071E3' }} />{main.label}</span>}
                  {cmp && <span style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--ink2)' }}><span style={{ width: 16, height: 0, borderTop: '2px dashed #8E8E93' }} />{cmpLabel}</span>}
                </div>
                {main ? <SwrChart main={main} cmp={cmp} /> : (
                  <div className="empty">No sweeps for this antenna yet. Import a .s1p file from the NanoVNA.</div>
                )}
                {own.length > 0 && (
                  <div style={{ display: 'flex', flexDirection: 'column' }}>
                    {[...own].reverse().map((s) => (
                      <div key={s.id} style={{ display: 'flex', alignItems: 'center', gap: 10, height: 32, borderTop: '1px solid var(--line2)', fontSize: 12 }}>
                        <span style={{ fontWeight: 600, width: 60 }}>{s.label}</span>
                        <span style={{ flex: 1, color: 'var(--muted)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{s.filename || 'sweep'} · {s.points.length} points · min {minOf(s)[1].toFixed(2)} at {minOf(s)[0].toFixed(3)} MHz</span>
                        <a href={`/api/rigs/sweeps/${s.id}.s1p`} download={s.filename || `sweep-${s.id}.s1p`}>Download</a>
                        <button className="btn" style={{ height: 24, padding: '0 8px', fontSize: 12 }} onClick={() => act(async () => { await rigsApi.removeSweep(s.id); sweepsQ.reload(); }, 'Sweep deleted.')}>Delete</button>
                      </div>
                    ))}
                  </div>
                )}
              </section>
            </>
          )}
        </div>
      </div>
    </>
  );
}
