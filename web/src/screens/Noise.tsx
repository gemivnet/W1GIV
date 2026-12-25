// Noise: how loud each band is with nobody on it. A scan of all HF that the operator starts (src/features/noise.ts
// steps the radio, receive only, and puts it back), and the log kept while WSJT-X runs FT8 or FT4.
import { useEffect, useMemo, useState } from 'react';
import { useRigState } from '../api/rigs';
import { dbm, noiseApi, sMeter, type AudioLive, type BandFloor, type QuickView, type NoiseView, type ScanDetail, type ScanState } from '../api/noise';
import { Failed, Loading, PageHeader, useConfirm, useNotes } from '../components/ui';
import { useQueryState } from '../router';

const mhz = (hz: number) => (hz / 1e6).toFixed(3);
const when = (iso: string) => new Date(iso).toLocaleString([], { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
const band = (b: string) => b.toLowerCase();
/** Seconds per step, as measured on the radio (about 20 ms a command, 200 ms for the meter to settle). */
const STEP_S = 0.36;

function diffWords(d: number): string {
  const r = Math.round(d);
  return r === 0 ? 'about the same' : r > 0 ? `${r} dB louder` : `${-r} dB quieter`;
}
const diffTone = (d: number) => (d >= 10 ? 'var(--bad-ink)' : d >= 4 ? 'var(--warn-ink)' : 'var(--good-ink)');
const adb = (v: number) => `${v.toFixed(1)} dB`;

/** The receive audio across the same scan: every step and the floor per 500 kHz, on its own scale (dB of full scale). */
function AudioScanChart({ d }: { d: ScanDetail }) {
  const W = 900, H = 200, L = 52, R = 128, T = 12, B = 30;
  const lo = 1.8e6, hi = 30e6;
  const pts = d.points.filter((p) => p.audio !== null && p.audio !== undefined) as { hz: number; db: number; audio: number }[];
  const segs = d.audio?.segments ?? [];
  const [hover, setHover] = useState<(typeof pts)[number] | null>(null);
  if (pts.length < 2) return null;
  const vs = pts.map((p) => p.audio);
  const yLo = Math.floor(Math.min(...vs) / 5) * 5 - 5, yHi = Math.ceil(Math.max(...vs) / 5) * 5 + 5;
  const x = (hz: number) => L + ((hz - lo) / (hi - lo)) * (W - L - R);
  const y = (v: number) => T + ((yHi - v) / (yHi - yLo)) * (H - T - B);
  const step = yHi - yLo > 40 ? 10 : 5;
  const ticks = Array.from({ length: Math.floor((yHi - yLo) / step) + 1 }, (_, i) => yLo + i * step);
  const floorPath = segs.map((g, i) => `${i ? 'L' : 'M'}${x(Math.max(lo, g.from)).toFixed(1)},${y(g.floor).toFixed(1)}H${x(Math.min(hi, g.to)).toFixed(1)}`).join('');
  return (
    <div>
      <div style={{ fontSize: 13, fontWeight: 600, margin: '4px 0 2px' }}>The same scan, by the radio's receive audio</div>
      <div style={{ overflowX: 'auto' }}><div style={{ position: 'relative', minWidth: 720 }}>
        <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label="Receive audio noise across HF; the table below has the floor per band" style={{ width: '100%', height: 'auto', display: 'block' }}>
          {d.bands.map((b) => <rect key={b.band} x={x(b.from)} y={T} width={Math.max(2, x(b.to) - x(b.from))} height={H - T - B} fill="var(--sunken)" />)}
          {ticks.map((t) => <g key={t}><line x1={L} x2={W - R} y1={y(t)} y2={y(t)} stroke="var(--line)" /><text x={L - 6} y={y(t) + 4} fontSize={11} textAnchor="end" fill="var(--muted)">{t}</text></g>)}
          {[2, 5, 10, 15, 20, 25, 30].map((m) => <text key={m} x={x(m * 1e6)} y={H - 10} fontSize={11} textAnchor="middle" fill="var(--muted)">{m} MHz</text>)}
          <polyline points={pts.map((p) => `${x(p.hz).toFixed(1)},${y(p.audio).toFixed(1)}`).join(' ')} fill="none" stroke="color-mix(in srgb, var(--data-violet) 45%, var(--surface))" strokeWidth={1} />
          <path d={floorPath} fill="none" stroke="var(--data-violet)" strokeWidth={2} />
          {segs.length > 0 && <text x={W - R + 6} y={y(segs[segs.length - 1]!.floor) + 4} fontSize={11} fontWeight={600} fill="var(--ink)">Audio floor</text>}
          {hover && <g pointerEvents="none"><line x1={x(hover.hz)} x2={x(hover.hz)} y1={T} y2={H - B} stroke="var(--line-strong)" /><circle cx={x(hover.hz)} cy={y(hover.audio)} r={4.5} fill="var(--data-violet)" stroke="var(--surface)" strokeWidth={2} /></g>}
          <rect x={L} y={T} width={W - L - R} height={H - T - B} fill="transparent" onMouseLeave={() => setHover(null)} onMouseMove={(e) => {
            const box = e.currentTarget.ownerSVGElement!.getBoundingClientRect();
            const hz = lo + (((e.clientX - box.left) / box.width) * W - L) / (W - L - R) * (hi - lo);
            let best = pts[0]!; for (const p of pts) if (Math.abs(p.hz - hz) < Math.abs(best.hz - hz)) best = p;
            setHover(best);
          }} />
        </svg>
        {hover && <div className="ss-panel" role="tooltip" style={{ position: 'absolute', left: `${(x(hover.hz) / W) * 100}%`, top: 8, transform: x(hover.hz) > W * 0.7 ? 'translateX(calc(-100% - 10px))' : 'translateX(10px)', padding: '6px 9px', fontSize: 12, pointerEvents: 'none', whiteSpace: 'nowrap' }}>
          <div className="m" style={{ fontWeight: 700 }}>{mhz(hover.hz)} MHz</div>
          <div>Audio {adb(hover.audio)}</div>
          <div style={{ color: 'var(--muted)' }}>S-meter {sMeter(hover.db)}</div>
        </div>}
      </div></div>
      <div style={{ display: 'flex', gap: 18, flexWrap: 'wrap', fontSize: 12, color: 'var(--ink-2)', marginTop: 6 }}>
        <span><svg width="22" height="8" aria-hidden="true"><line x1="0" x2="22" y1="4" y2="4" stroke="color-mix(in srgb, var(--data-violet) 45%, var(--surface))" strokeWidth="1.5" /></svg> Every step</span>
        <span><svg width="22" height="8" aria-hidden="true"><line x1="0" x2="22" y1="4" y2="4" stroke="var(--data-violet)" strokeWidth="2" /></svg> Audio floor, per 500 kHz</span>
      </div>
    </div>
  );
}

/** What the receive audio hears right now, a value a second for the last 10 minutes: for switching things off one by one. */
function ListenCard({ freq }: { freq: number | null }) {
  const [a, setA] = useState<AudioLive>();
  const [hover, setHover] = useState<AudioLive['series'][number] | null>(null);
  useEffect(() => {
    let on = true;
    const load = () => noiseApi.live(10).then((x) => { if (on) setA(x); }, () => {});
    void load();
    const t = setInterval(load, 2000);
    return () => { on = false; clearInterval(t); };
  }, []);
  const W = 900, H = 180, L = 52, R = 20, T = 12, B = 28;
  const pts = (a?.series ?? []).filter((p) => !p.tx);
  const now = Date.now(), t0 = now - 10 * 60_000;
  const vs = pts.map((p) => p.db);
  const yLo = vs.length ? Math.floor(Math.min(...vs) / 5) * 5 - 5 : -80, yHi = vs.length ? Math.ceil(Math.max(...vs) / 5) * 5 + 5 : -40;
  const x = (t: number) => L + ((t - t0) / (now - t0)) * (W - L - R);
  const y = (v: number) => T + ((yHi - v) / (yHi - yLo)) * (H - T - B);
  const step = yHi - yLo > 40 ? 10 : 5;
  const ticks = Array.from({ length: Math.floor((yHi - yLo) / step) + 1 }, (_, i) => yLo + i * step);
  let path = '';
  pts.forEach((p, i) => { path += `${i && p.t - pts[i - 1]!.t <= 2000 ? 'L' : 'M'}${x(p.t).toFixed(1)},${y(p.db).toFixed(1)}`; });
  return (
    <section className="ss-panel" aria-label="Listening now" style={{ padding: '18px 20px', display: 'flex', flexDirection: 'column', gap: 12 }}>
      <div style={{ display: 'flex', alignItems: 'baseline', gap: 10, flexWrap: 'wrap' }}>
        <h2 style={{ margin: 0 }}>Listening now</h2>
        {freq ? <span style={{ fontSize: 13, color: 'var(--muted)' }}>{mhz(freq)} MHz, receive audio</span> : null}
        <div style={{ flex: 1 }} />
        {a?.now !== null && a?.now !== undefined && <span className="m" style={{ fontSize: 22, fontWeight: 700 }}>{adb(a.now)}</span>}
      </div>
      {!a ? <Loading /> : a.helper === 'never' || a.helper === 'silent' ? <p style={{ margin: 0, color: 'var(--muted)' }}>The PC beside the radio is not sending audio levels{a.lastAt ? ` (last at ${when(a.lastAt)})` : ''}. Its task w1giv noise audio has to be running.</p>
        : a.helper === 'error' ? <p style={{ margin: 0, color: 'var(--bad-ink)' }}>The PC cannot listen to the radio: {a.error}</p>
        : <>
          <p style={{ margin: 0, fontSize: 13, color: 'var(--ink-2)' }}>The noise in the radio's receive audio, under any signals, once a second. Switch one thing off at a time and watch for a drop: 3 dB is half the noise power. Seconds while you transmit are left out.</p>
          {pts.length > 1 && <div style={{ overflowX: 'auto' }}><div style={{ position: 'relative', minWidth: 600 }}>
            <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label="Receive audio noise over the last 10 minutes" style={{ width: '100%', height: 'auto', display: 'block' }}>
              {ticks.map((t) => <g key={t}><line x1={L} x2={W - R} y1={y(t)} y2={y(t)} stroke="var(--line)" /><text x={L - 6} y={y(t) + 4} fontSize={11} textAnchor="end" fill="var(--muted)">{t}</text></g>)}
              {[10, 8, 6, 4, 2, 0].map((m) => <text key={m} x={x(now - m * 60_000)} y={H - 8} fontSize={11} textAnchor="middle" fill="var(--muted)">{m ? `${m} min ago` : 'now'}</text>)}
              <path d={path} fill="none" stroke="var(--data-violet)" strokeWidth={2} />
              {hover && <circle cx={x(hover.t)} cy={y(hover.db)} r={4.5} fill="var(--data-violet)" stroke="var(--surface)" strokeWidth={2} pointerEvents="none" />}
              <rect x={L} y={T} width={W - L - R} height={H - T - B} fill="transparent" onMouseLeave={() => setHover(null)} onMouseMove={(e) => {
                const box = e.currentTarget.ownerSVGElement!.getBoundingClientRect();
                const t = t0 + ((((e.clientX - box.left) / box.width) * W - L) / (W - L - R)) * (now - t0);
                let best = pts[0]!; for (const p of pts) if (Math.abs(p.t - t) < Math.abs(best.t - t)) best = p;
                setHover(best);
              }} />
            </svg>
            {hover && <div className="ss-panel" role="tooltip" style={{ position: 'absolute', left: `${(x(hover.t) / W) * 100}%`, top: 8, transform: x(hover.t) > W * 0.7 ? 'translateX(calc(-100% - 10px))' : 'translateX(10px)', padding: '6px 9px', fontSize: 12, pointerEvents: 'none', whiteSpace: 'nowrap' }}>
              <div style={{ fontWeight: 700 }}>{new Date(hover.t).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit', second: '2-digit' })}</div>
              <div>{adb(hover.db)}{hover.clipped ? ', too loud for the audio (clipped)' : ''}</div>
            </div>}
          </div></div>}
        </>}
    </section>
  );
}

/** Noise across 1.8 to 30 MHz: every reading, the floor, and typical levels for a house and for quiet countryside. */
function ScanChart({ d }: { d: ScanDetail }) {
  const W = 900, H = 280, L = 52, R = 128, T = 22, B = 30;
  const lo = 1.8e6, hi = 30e6;
  const pts = d.points;
  const refAt = (hz: number, c: number, k: number) => -174 + 10 * Math.log10(3000) + (c - k * Math.log10(hz / 1e6)) + 73;
  const refs = [{ label: 'Typical house', c: 72.5, k: 27.7, color: 'var(--data-neutral)' }, { label: 'Quiet countryside', c: 53.6, k: 28.6, color: 'var(--line-strong)' }];
  const ys = [...pts.map((p) => p.db), refAt(hi, 53.6, 28.6)];
  const yLo = Math.max(-60, Math.floor(Math.min(...ys) / 6) * 6 - 6), yHi = Math.min(60, Math.ceil(Math.max(...ys) / 6) * 6 + 6);
  const x = (hz: number) => L + ((hz - lo) / (hi - lo)) * (W - L - R);
  const y = (v: number) => T + ((yHi - Math.max(yLo, Math.min(yHi, v))) / (yHi - yLo)) * (H - T - B);
  const ticks = [-48, -36, -24, -12, 0, 20, 40].filter((t) => t >= yLo && t <= yHi);
  const [hover, setHover] = useState<{ hz: number; db: number } | null>(null);
  const floorAt = (hz: number) => d.segments.find((s) => hz >= s.from && hz < s.to)?.floor;
  const move = (e: React.MouseEvent<SVGRectElement>) => {
    const box = e.currentTarget.ownerSVGElement!.getBoundingClientRect();
    const hz = lo + (((e.clientX - box.left) / box.width) * W - L) / (W - L - R) * (hi - lo);
    let best = pts[0]!;
    for (const p of pts) if (Math.abs(p.hz - hz) < Math.abs(best.hz - hz)) best = p;
    setHover(best);
  };
  const refPath = (c: number, k: number) => Array.from({ length: 57 }, (_, i) => lo + (i / 56) * (hi - lo)).map((hz, i) => `${i ? 'L' : 'M'}${x(hz).toFixed(1)},${y(refAt(hz, c, k)).toFixed(1)}`).join('');
  // the labels at the right end, pushed apart so none sits on another
  const ends = [...refs.map((r) => ({ label: r.label, y: y(refAt(hi, r.c, r.k)), bold: false })), ...(d.segments.length ? [{ label: 'Your floor', y: y(d.segments[d.segments.length - 1]!.floor), bold: true }] : [])].sort((a, b) => a.y - b.y);
  for (let i = 1; i < ends.length; i++) ends[i]!.y = Math.max(ends[i]!.y, ends[i - 1]!.y + 14);
  const floorPath = d.segments.map((s, i) => `${i ? 'L' : 'M'}${x(Math.max(lo, s.from)).toFixed(1)},${y(s.floor).toFixed(1)}H${x(Math.min(hi, s.to)).toFixed(1)}`).join('');
  return (
    <div>
      <div style={{ overflowX: 'auto' }}><div style={{ position: 'relative', minWidth: 720 }}>
      <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label="Noise across HF; the table below has the same numbers per band" style={{ width: '100%', height: 'auto', display: 'block' }}>
        {d.bands.map((b) => <g key={b.band}>
          <rect x={x(b.from)} y={T} width={Math.max(2, x(b.to) - x(b.from))} height={H - T - B} fill="var(--sunken)" />
          <text x={(x(b.from) + x(b.to)) / 2} y={T - 7} fontSize={10} textAnchor="middle" fill="var(--muted)">{band(b.band)}</text>
        </g>)}
        {ticks.map((t) => <g key={t}><line x1={L} x2={W - R} y1={y(t)} y2={y(t)} stroke="var(--line)" /><text x={L - 6} y={y(t) + 4} fontSize={11} textAnchor="end" fill="var(--muted)">{sMeter(t)}</text></g>)}
        {[2, 5, 10, 15, 20, 25, 30].map((m) => <text key={m} x={x(m * 1e6)} y={H - 10} fontSize={11} textAnchor="middle" fill="var(--muted)">{m} MHz</text>)}
        {refs.map((r) => <path key={r.label} d={refPath(r.c, r.k)} fill="none" stroke={r.color} strokeWidth={1.5} strokeDasharray="5 4" />)}
        {ends.map((e) => <text key={e.label} x={W - R + 6} y={e.y + 4} fontSize={11} fontWeight={e.bold ? 600 : 400} fill={e.bold ? 'var(--ink)' : 'var(--ink-2)'}>{e.label}</text>)}
        <polyline points={pts.map((p) => `${x(p.hz).toFixed(1)},${y(p.db).toFixed(1)}`).join(' ')} fill="none" stroke="color-mix(in srgb, var(--data-blue) 45%, var(--surface))" strokeWidth={1} />
        <path d={floorPath} fill="none" stroke="var(--data-blue)" strokeWidth={2} />
        {hover && <g pointerEvents="none"><line x1={x(hover.hz)} x2={x(hover.hz)} y1={T} y2={H - B} stroke="var(--line-strong)" /><circle cx={x(hover.hz)} cy={y(hover.db)} r={4.5} fill="var(--data-blue)" stroke="var(--surface)" strokeWidth={2} /></g>}
        <rect x={L} y={T} width={W - L - R} height={H - T - B} fill="transparent" onMouseMove={move} onMouseLeave={() => setHover(null)} />
      </svg>
      {hover && <div className="ss-panel" role="tooltip" style={{ position: 'absolute', left: `${(x(hover.hz) / W) * 100}%`, top: 8, transform: x(hover.hz) > W * 0.7 ? 'translateX(calc(-100% - 10px))' : 'translateX(10px)', padding: '6px 9px', fontSize: 12, pointerEvents: 'none', whiteSpace: 'nowrap' }}>
        <div className="m" style={{ fontWeight: 700 }}>{mhz(hover.hz)} MHz</div>
        <div>{sMeter(hover.db)}, about {dbm(hover.db)} dBm</div>
        {floorAt(hover.hz) !== undefined && <div style={{ color: 'var(--muted)' }}>Floor here {sMeter(floorAt(hover.hz)!)}</div>}
      </div>}
      </div></div>
      <div style={{ display: 'flex', gap: 18, flexWrap: 'wrap', fontSize: 12, color: 'var(--ink-2)', marginTop: 6 }}>
        <span><svg width="22" height="8" aria-hidden="true"><line x1="0" x2="22" y1="4" y2="4" stroke="color-mix(in srgb, var(--data-blue) 45%, var(--surface))" strokeWidth="1.5" /></svg> Every reading (stations and broadcasters stick up)</span>
        <span><svg width="22" height="8" aria-hidden="true"><line x1="0" x2="22" y1="4" y2="4" stroke="var(--data-blue)" strokeWidth="2" /></svg> Your floor, per 500 kHz</span>
        <span><svg width="22" height="8" aria-hidden="true"><line x1="0" x2="22" y1="4" y2="4" stroke="var(--data-neutral)" strokeWidth="1.5" strokeDasharray="5 4" /></svg> Typical levels (ITU-R P.372)</span>
      </div>
    </div>
  );
}

function BandTable({ bands }: { bands: BandFloor[] }) {
  const audio = bands.some((b) => b.audioFloor !== null && b.audioFloor !== undefined);
  return (
    <div style={{ overflowX: 'auto' }}><table className="ss-table">
      <thead><tr><th>Band</th><th>Noise floor</th><th>Estimated power</th><th>Typical house</th><th>Compared with a typical house</th>{audio && <th>Audio floor</th>}</tr></thead>
      <tbody>{bands.filter((b) => b.floor !== null).map((b) => {
        const d = b.floor! - b.refs.residential;
        return <tr key={b.band}>
          <td>{band(b.band)}</td><td className="m">{sMeter(b.floor!)}</td><td className="m">{dbm(b.floor!)} dBm</td><td className="m">{sMeter(b.refs.residential)}</td>
          <td style={{ color: diffTone(d), fontWeight: 600 }}>{diffWords(d)}</td>
          {audio && <td className="m">{b.audioFloor !== null && b.audioFloor !== undefined ? adb(b.audioFloor) : 'none'}</td>}
        </tr>;
      })}</tbody>
    </table></div>
  );
}

/** Switch one thing off, check: the hot spots of the house noise read again in about 10 seconds. */
function QuickCard({ v, rigOnline, onChange }: { v: NoiseView; rigOnline: boolean; onChange: () => void }) {
  const q: QuickView | undefined = v.quick;
  const [label, setLabel] = useState('');
  const notes = useNotes();
  const live = v.scan?.status === 'scanning' ? v.scan : null;
  const mine = live?.kind === 'quick' ? live : null;
  const fmtDiff = (x: number) => (Math.round(x) <= 0 ? 'at the quiet level' : `${Math.round(x)} dB above quiet`);
  const verdict = (share: number | null) => share === null ? null : share < 0.2 ? { w: 'Quiet', c: 'var(--good-ink)' } : share > 0.7 ? { w: 'Noisy', c: 'var(--bad-ink)' } : { w: 'Partly quieter', c: 'var(--warn-ink)' };
  const go = async () => {
    try { await noiseApi.quick(label); onChange(); } catch (e) { notes((e as Error).message, { tone: 'bad' }); }
  };
  if (!q) return null;
  const ref = q.references, quiet = ref && v.scans.find((x) => x.id === ref.quiet), loud = ref && v.scans.find((x) => x.id === ref.loud);
  return (
    <section className="ss-panel" aria-label="Quick check" style={{ padding: '18px 20px', display: 'flex', flexDirection: 'column', gap: 12 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <h2 style={{ margin: 0 }}>Quick check</h2>
        <span style={{ fontSize: 13, color: 'var(--muted)' }}>about 10 seconds</span>
      </div>
      {!ref || !q.spots.length ? <p style={{ margin: 0, color: 'var(--muted)' }}>It needs two full scans to compare: one with the noise and one without it (with the breakers off, say). Then it reads just the frequencies where they differ most.</p> : <>
        <p style={{ margin: 0, fontSize: 13, color: 'var(--ink-2)' }}>Reads the {q.spots.length} frequencies where the scan of {loud ? when(loud.started) : '?'} was loudest above the quiet scan of {quiet ? when(quiet.started) : '?'} ({q.spots.map((x) => mhz(x.hz)).join(', ')} MHz), three times each. Switch one thing off or on, name it, and check. WSJT-X transmit is held during the check.</p>
        <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>
          <input aria-label="What you switched" placeholder="What you switched (breaker 7 off, purifier on)" value={label} onChange={(e) => setLabel(e.target.value)} onKeyDown={(e) => { if (e.key === 'Enter' && !live && rigOnline) void go(); }} style={{ flex: '1 1 260px', height: 32 }} />
          <button className="ss-btn ss-btn-primary" type="button" disabled={!!live || !rigOnline} title={live ? 'A scan is running' : rigOnline ? 'Reads the hot spots, receive only, then puts the radio back' : 'The radio is not reachable'} onClick={() => void go()}>{mine ? `Checking ${mine.done} of ${mine.total}` : 'Check now'}</button>
        </div>
        {q.checks.length > 0 && <div style={{ overflowX: 'auto' }}><table className="ss-table">
          <thead><tr><th>When</th><th>What you switched</th><th>Result</th><th>Noise at the hot spots</th><th>Share of the house noise</th></tr></thead>
          <tbody>{q.checks.map((c) => {
            const vd = c.status === 'done' ? verdict(c.share) : null;
            return <tr key={c.id}>
              <td className="m">{new Date(c.started).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit', second: '2-digit' })}</td>
              <td>{c.label ?? 'none given'}</td>
              <td style={{ fontWeight: 600, color: vd?.c }}>{vd ? vd.w : c.status === 'scanning' ? 'Checking' : c.status === 'error' ? `Failed: ${c.error ?? ''}` : 'Stopped'}</td>
              <td className="m">{c.above !== null ? fmtDiff(c.above) : 'none'}</td>
              <td className="m">{c.share !== null ? `${Math.round(c.share * 100)}%` : 'none'}</td>
            </tr>;
          })}</tbody>
        </table></div>}
      </>}
    </section>
  );
}

function ScanCard({ v, rigOnline, onChange }: { v: NoiseView; rigOnline: boolean; onChange: () => void }) {
  const live = v.scan?.status === 'scanning' && v.scan.kind !== 'quick' ? v.scan : null;
  const [pick, setPick] = useQueryState('scan', '');
  const shown = Number(pick) || live?.id || v.scans.find((s) => s.done > 0)?.id || 0;
  const [d, setD] = useState<ScanDetail>();
  const [err, setErr] = useState('');
  const notes = useNotes(), confirm = useConfirm();
  useEffect(() => {
    if (!shown) { setD(undefined); return; }
    let on = true;
    const load = () => noiseApi.scan(shown).then((x) => { if (on) { setD(x); setErr(''); } }, (e: Error) => { if (on) setErr(e.message); });
    void load();
    const t = live && live.id === shown ? setInterval(load, 3000) : undefined;
    return () => { on = false; if (t) clearInterval(t); };
  }, [shown, live?.id, live?.status]);
  const start = async () => {
    const mins = Math.round((v.steps * STEP_S) / 60);
    if (!(await confirm({ title: 'Scan all of HF?', action: 'Scan', body: `The radio leaves your frequency for about ${mins} minutes and steps from 1.8 to 30 MHz. It only listens. WSJT-X transmit is stopped and held until the scan ends, so you click again afterwards. The tuner is in bypass, and the preamp and attenuator are off, during the scan. All of them are put back after it, with the frequency and mode.` }))) return;
    try { await noiseApi.start(); setPick(''); onChange(); } catch (e) { notes((e as Error).message, { tone: 'bad' }); }
  };
  const stop = async () => { try { await noiseApi.stop(); onChange(); } catch (e) { notes((e as Error).message, { tone: 'bad' }); } };
  const s = d?.scan;
  return (
    <section className="ss-panel" aria-label="Scan" style={{ padding: '18px 20px', display: 'flex', flexDirection: 'column', gap: 14 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <h2 style={{ margin: 0 }}>Across HF</h2>
        {s && <span style={{ fontSize: 13, color: 'var(--muted)' }}>{live?.id === s.id ? 'Scanning now' : `Scan of ${when(s.started)}`}</span>}
        <div style={{ flex: 1 }} />
        {v.scans.length > 1 && <select aria-label="Show an earlier scan" value={shown} onChange={(e) => setPick(e.target.value)} style={{ height: 30 }}>
          {v.scans.map((x) => <option key={x.id} value={x.id}>{when(x.started)}{x.label ? `, ${x.label}` : ''}{x.status === 'stopped' ? ' (stopped)' : x.status === 'error' ? ' (failed)' : ''}</option>)}
        </select>}
        {live ? <button className="ss-btn ss-btn-primary" type="button" onClick={() => void stop()}>Stop the scan</button>
          : <button className="ss-btn ss-btn-primary" type="button" disabled={!rigOnline} title={rigOnline ? 'Steps the radio across 1.8 to 30 MHz, receive only, then puts it back' : 'The radio is not reachable'} onClick={() => void start()}>Scan HF</button>}
      </div>
      {live && <Progress s={live} />}
      {err && <Failed error={err} />}
      {!shown && !live && <p style={{ margin: 0, color: 'var(--muted)' }}>No scans yet. Scan HF steps the radio from 1.8 to 30 MHz, listening only, and shows how loud the noise is on every band.</p>}
      {d && d.points.length > 1 && <ScanChart d={d} />}
      {d && <AudioScanChart d={d} />}
      {d && d.bands.length > 0 && <BandTable bands={d.bands} />}
      {s && <p style={{ margin: 0, fontSize: 12, color: 'var(--muted)' }}>
        {s.done} of {s.total} steps, PKTUSB at {s.passband} Hz, {s.bypassed ? 'tuner in bypass, ' : ''}preamp and attenuator off{s.preampBefore ? ` (the preamp was on at ${s.preampBefore} dB and was put back)` : ''}{s.nb === '1' ? ', noise blanker on' : ''}.
        {s.bypassed !== true && <strong style={{ color: 'var(--ink-2)', fontWeight: 600 }}>{s.bypassed === false ? ' The tuner could not be put in bypass,' : ' The tuner was not in bypass for this scan,'} so bands other than the one it was tuned for may read wrong. </strong>}
        {s.error ? ` Stopped: ${s.error}.` : ''}{s.restore && !s.restore.ok ? ` Putting the radio back: ${s.restore.warnings.join('; ')}.` : ''}
        {' '}{live?.id !== s.id && <button className="ss-btn" type="button" style={{ height: 24, fontSize: 12, padding: '0 8px', marginLeft: 6 }} onClick={() => void confirm({ title: 'Delete this scan?', body: `The scan of ${when(s.started)} will be forgotten.`, action: 'Delete', danger: true }).then(async (yes) => { if (yes) { await noiseApi.remove(s.id); setPick(''); onChange(); } })}>Delete</button>}
      </p>}
    </section>
  );
}

function Progress({ s }: { s: ScanState }) {
  const left = Math.max(0, Math.round(((s.total - s.done) * STEP_S) / 60));
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
      <div style={{ height: 6, background: 'var(--line)', borderRadius: 3, overflow: 'hidden' }}><div style={{ width: `${(s.done / Math.max(1, s.total)) * 100}%`, height: '100%', background: 'var(--data-blue)' }} /></div>
      <div style={{ fontSize: 13, color: 'var(--ink-2)' }}>
        {s.tx ? (s.tx === 'unknown' ? 'The radio does not say whether it is transmitting, so the scan waits and does not retune.' : 'The radio is transmitting: the scan waits and does not retune.') : <>At <span className="m">{s.hz ? mhz(s.hz) : '...'}</span> MHz{s.db !== null ? `, ${sMeter(s.db)}` : ''}. {s.done} of {s.total} steps, about {left} min left.</>}
        {s.before && ` Afterwards the radio goes back to ${mhz(s.before.freq)} MHz ${s.before.mode ?? ''}.`}
      </div>
    </div>
  );
}

/** The log for one band over the days shown: one dot per reading, the typical house level dashed. */
function LogChart({ series, refDb }: { series: NonNullable<NoiseView['log']['series']>; refDb: number }) {
  const W = 900, H = 200, L = 52, R = 110, T = 12, B = 30;
  const [hover, setHover] = useState<(typeof series)[number] | null>(null);
  const pts = series.filter((p) => !p.preamp && !p.att);
  if (pts.length < 2) return null;
  const t0 = pts[0]!.at, t1 = pts[pts.length - 1]!.at;
  const ys = [...pts.map((p) => p.db), refDb];
  const yLo = Math.floor(Math.min(...ys) / 6) * 6 - 6, yHi = Math.ceil(Math.max(...ys) / 6) * 6 + 6;
  const x = (t: number) => L + ((t - t0) / Math.max(1, t1 - t0)) * (W - L - R);
  const y = (v: number) => T + ((yHi - v) / (yHi - yLo)) * (H - T - B);
  const ticks = [-48, -36, -24, -12, 0, 20, 40].filter((t) => t >= yLo && t <= yHi);
  const changes = pts.filter((p, i) => i > 0 && p.setup !== pts[i - 1]!.setup);
  const days = Array.from({ length: 8 }, (_, i) => t0 + (i / 7) * (t1 - t0));
  return (
    <div style={{ overflowX: 'auto' }}><div style={{ position: 'relative', minWidth: 720 }}>
      <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label="Noise readings over time on this band" style={{ width: '100%', height: 'auto', display: 'block' }}>
        {ticks.map((t) => <g key={t}><line x1={L} x2={W - R} y1={y(t)} y2={y(t)} stroke="var(--line)" /><text x={L - 6} y={y(t) + 4} fontSize={11} textAnchor="end" fill="var(--muted)">{sMeter(t)}</text></g>)}
        {days.map((t, i) => <text key={i} x={x(t)} y={H - 10} fontSize={11} textAnchor="middle" fill="var(--muted)">{new Date(t).toLocaleString([], t1 - t0 > 2 * 86_400_000 ? { month: 'short', day: 'numeric' } : { hour: 'numeric', minute: '2-digit' })}</text>)}
        <line x1={L} x2={W - R} y1={y(refDb)} y2={y(refDb)} stroke="var(--data-neutral)" strokeWidth={1.5} strokeDasharray="5 4" />
        <text x={W - R + 6} y={y(refDb) + 4} fontSize={11} fill="var(--ink-2)">Typical house</text>
        {changes.map((p) => <g key={p.at}><line x1={x(p.at)} x2={x(p.at)} y1={T} y2={H - B} stroke="var(--data-orange)" strokeDasharray="3 3" /><text x={x(p.at) + 4} y={T + 10} fontSize={10} fill="var(--warn-ink)">{p.setup}</text></g>)}
        {pts.map((p) => <circle key={p.at} cx={x(p.at)} cy={y(p.db)} r={hover === p ? 4.5 : 2.5} fill="var(--data-blue)" stroke={hover === p ? 'var(--surface)' : 'none'} strokeWidth={2} />)}
        <rect x={L} y={T} width={W - L - R} height={H - T - B} fill="transparent" onMouseLeave={() => setHover(null)} onMouseMove={(e) => {
          const box = e.currentTarget.ownerSVGElement!.getBoundingClientRect();
          const t = t0 + ((((e.clientX - box.left) / box.width) * W - L) / (W - L - R)) * (t1 - t0);
          let best = pts[0]!; for (const p of pts) if (Math.abs(p.at - t) < Math.abs(best.at - t)) best = p;
          setHover(best);
        }} />
      </svg>
      {hover && <div className="ss-panel" role="tooltip" style={{ position: 'absolute', left: `${(x(hover.at) / W) * 100}%`, top: 8, transform: x(hover.at) > W * 0.7 ? 'translateX(calc(-100% - 10px))' : 'translateX(10px)', padding: '6px 9px', fontSize: 12, pointerEvents: 'none', whiteSpace: 'nowrap' }}>
        <div style={{ fontWeight: 700 }}>{new Date(hover.at).toLocaleString([], { weekday: 'short', hour: 'numeric', minute: '2-digit' })}</div>
        <div>{sMeter(hover.db)}, about {dbm(hover.db)} dBm</div>
        {hover.setup && <div style={{ color: 'var(--muted)' }}>{hover.setup}</div>}
      </div>}
    </div></div>
  );
}

function LogCard({ v, pick, setPick }: { v: NoiseView; pick: string; setPick: (b: string) => void }) {
  const l = v.log;
  const sel = l.bands.find((b) => b.band === pick);
  return (
    <section className="ss-panel" aria-label="While you operate" style={{ padding: '18px 20px', display: 'flex', flexDirection: 'column', gap: 14 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <h2 style={{ margin: 0 }}>While you operate</h2>
        <span style={{ fontSize: 13, color: 'var(--muted)' }}>last {l.days} days, {l.count} reading{l.count === 1 ? '' : 's'}</span>
      </div>
      <p style={{ margin: 0, fontSize: 13, color: 'var(--ink-2)' }}>Once a minute while WSJT-X runs FT8 or FT4, the S-meter and the receive audio are read in the last second of a period, after the signals stop. Nothing is retuned.{l.skipped ? ` ${l.skipped} reading${l.skipped === 1 ? '' : 's'} with the preamp or attenuator on are left out.` : ''}</p>
      {l.bands.length === 0 ? <p style={{ margin: 0, color: 'var(--muted)' }}>No readings yet. They start the next time WSJT-X runs FT8 or FT4 with the radio in PKTUSB at 3 kHz.</p> : <>
        <div style={{ overflowX: 'auto' }}><table className="ss-table">
          <thead><tr><th>Band</th><th>Noise floor</th><th>Compared with a typical house</th><th>Audio</th><th>By antenna setup</th><th>Readings</th></tr></thead>
          <tbody>{l.bands.map((b) => {
            const d = b.median! - b.refs.residential;
            return <tr key={b.band} className="click" tabIndex={0} onKeyDown={(e) => { if (e.key === 'Enter') setPick(b.band); }} style={{ background: b.band === pick ? 'var(--sunken)' : undefined }} onClick={() => setPick(b.band)}>
              <td>{band(b.band)}</td><td className="m">{sMeter(b.median!)} <span style={{ color: 'var(--muted)' }}>({dbm(b.median!)} dBm)</span></td>
              <td style={{ color: diffTone(d), fontWeight: 600 }}>{diffWords(d)}</td>
              <td className="m">{b.audio !== null && b.audio !== undefined ? adb(b.audio) : 'none'}</td>
              <td style={{ fontSize: 12 }}>{b.setups.map((s) => <div key={s.id}>{s.name}: <span className="m">{s.median !== null ? sMeter(s.median) : 'none'}</span> <span style={{ color: 'var(--muted)' }}>({s.n})</span></div>)}</td>
              <td className="m">{b.n}</td>
            </tr>;
          })}</tbody>
        </table></div>
        {sel && l.series && <><div style={{ fontSize: 13, fontWeight: 600 }}>{band(sel.band)} over time</div><LogChart series={l.series} refDb={sel.refs.residential} /></>}
      </>}
    </section>
  );
}

export default function Noise() {
  const rig = useRigState('active');
  const [pick, setPick] = useQueryState('band', '');
  const [v, setV] = useState<NoiseView>();
  const [err, setErr] = useState('');
  const [tick, setTick] = useState(0);
  const live = v?.scan?.status === 'scanning';
  const busiest = useMemo(() => [...(v?.log.bands ?? [])].sort((a, b) => b.n - a.n)[0]?.band ?? '', [v?.log.bands]);
  const bandShown = pick || busiest;
  useEffect(() => {
    let on = true;
    const load = () => noiseApi.get(bandShown || undefined).then((x) => { if (on) { setV(x); setErr(''); } }, (e: Error) => { if (on) setErr(e.message); });
    void load();
    const t = setInterval(load, live ? 2000 : 30_000);
    return () => { on = false; clearInterval(t); };
  }, [bandShown, live, tick]);
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 18 }}>
      <PageHeader title="Noise" sub="How loud your bands are with nobody on them" />
      <p style={{ margin: 0, fontSize: 13, color: 'var(--muted)', maxWidth: 820 }}>Levels come from the radio's S-meter, taking S9 as -73 dBm and 6 dB per S-unit, so the dBm figures are estimates. Comparing bands, hours and antenna setups with each other is the reliable part. Typical levels are the ITU-R P.372 medians for a residential area and for quiet countryside, in the same 3 kHz filter.</p>
      <p style={{ margin: 0, fontSize: 13, color: 'var(--muted)', maxWidth: 820 }}>The receive audio is a second meter, in dB of the audio's full scale. It moves in tenths of a dB and keeps going where the S-meter shows S0, but the radio's AGC (which cannot be switched off over CAT) holds it back once the noise is loud, where the S-meter is the better guide. Compare audio readings only with each other, at the same RF gain.</p>
      {err && !v ? <div className="ss-panel"><Failed error={err} retry={() => setTick(tick + 1)} /></div> : !v ? <div className="ss-panel"><Loading /></div> : <>
        <ListenCard freq={rig?.status === 'online' ? rig.freq ?? null : null} />
        <QuickCard v={v} rigOnline={rig?.status === 'online'} onChange={() => setTick(tick + 1)} />
        <ScanCard v={v} rigOnline={rig?.status === 'online'} onChange={() => setTick(tick + 1)} />
        <LogCard v={v} pick={bandShown} setPick={setPick} />
      </>}
    </div>
  );
}
