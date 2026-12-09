// Tune & SWR: key a short low-power carrier on the active radio and read its SWR, forward power and ALC, at the
// current frequency or across the band (a sweep). The server (src/features/tune.ts) puts frequency, mode and power
// back afterwards and always unkeys. A tuner (manual or an AH-4) is adjusted while the carrier is on.
import { useState } from 'react';
import { useLoad } from '../api';
import { useRigState } from '../api/rigs';
import { BANDS } from '../bandplan';
import { useToasts } from '../components/Toasts';

interface Point { freq: number; swr: number | null; fwd: number | null; alc: number | null }
interface Result { at: string; band: string; mode: string; watts: number; points: Point[]; warnings: string[] }

const post = async (body: unknown): Promise<Result> => {
  const r = await fetch('/api/tune', { method: 'POST', headers: { 'Content-Type': 'application/json', 'X-W1GIV': '1' }, body: JSON.stringify(body) });
  const j = await r.json().catch(() => ({})) as Result & { error?: string };
  if (!r.ok) throw new Error(r.status === 403 ? 'Refused (403): this browser reached the server through an address that may not send commands.' : j.error ?? `HTTP ${r.status}`);
  return j;
};
const swrTone = (s: number | null) => (s === null ? 'chip' : s >= 3 ? 'chip bad' : s >= 2 ? 'chip warn' : 'chip ok');
const swrWord = (s: number | null) => (s === null ? 'no reading' : s >= 3 ? 'too high: do not transmit' : s >= 2 ? 'high: tune before you transmit' : s >= 1.5 ? 'fine' : 'good');
const mhz = (hz: number) => (hz / 1e6).toFixed(3);

function SwrChart({ r }: { r: Result }) {
  const [hover, setHover] = useState<Point | null>(null);
  const pts = r.points.filter((p) => p.swr !== null);
  if (pts.length < 2) return null;
  const W = 640, H = 220, L = 40, B = 28, T = 10, Rr = 12;
  const lo = r.points[0]!.freq, hi = r.points.at(-1)!.freq;
  const x = (f: number) => L + ((f - lo) / (hi - lo)) * (W - L - Rr);
  const y = (s: number) => T + (1 - (Math.min(4, s) - 1) / 3) * (H - T - B);
  const ticks = [1, 1.5, 2, 3, 4];
  return (
    <div style={{ position: 'relative' }}>
      <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label={`SWR across ${r.band.toLowerCase()}`} style={{ width: '100%', height: 'auto', display: 'block' }}>
        {ticks.map((t) => <g key={t}><line x1={L} x2={W - Rr} y1={y(t)} y2={y(t)} stroke={t === 2 ? '#F0B866' : t === 3 ? '#F08A8A' : '#ECEEF1'} strokeDasharray={t === 2 || t === 3 ? '4 3' : undefined} /><text x={L - 6} y={y(t) + 4} fontSize={11} textAnchor="end" fill="#8A93A0">{t === 4 ? '4+' : t}</text></g>)}
        {r.points.map((p) => <text key={p.freq} x={x(p.freq)} y={H - 8} fontSize={11} textAnchor="middle" fill="#8A93A0" style={{ fontFamily: 'var(--mono, monospace)' }}>{mhz(p.freq)}</text>)}
        <polyline points={pts.map((p) => `${x(p.freq)},${y(p.swr!)}`).join(' ')} fill="none" stroke="#1764C4" strokeWidth={2} />
        {pts.map((p) => (
          <g key={p.freq} onMouseEnter={() => setHover(p)} onMouseLeave={() => setHover(null)}>
            <circle cx={x(p.freq)} cy={y(p.swr!)} r={14} fill="transparent" />
            <circle cx={x(p.freq)} cy={y(p.swr!)} r={hover === p ? 6 : 4.5} fill={p.swr! >= 3 ? '#C8102E' : p.swr! >= 2 ? '#C77700' : '#1764C4'} stroke="#fff" strokeWidth={2} />
          </g>
        ))}
      </svg>
      {hover && <div className="card" role="tooltip" style={{ position: 'absolute', left: `${(x(hover.freq) / W) * 100}%`, top: `${(y(hover.swr!) / H) * 100}%`, transform: 'translate(-50%, calc(-100% - 12px))', padding: '6px 9px', fontSize: 12, pointerEvents: 'none', whiteSpace: 'nowrap' }}>
        <div className="m" style={{ fontWeight: 700 }}>{mhz(hover.freq)} MHz</div>
        <div>SWR {hover.swr!.toFixed(2)} · {hover.fwd ?? '–'} W out{hover.alc !== null ? ` · ALC ${Math.round(hover.alc * 100)}%` : ''}</div>
      </div>}
    </div>
  );
}

export default function Tune() {
  const rig = useRigState('active');
  const last = useLoad(() => fetch('/api/tune').then((r) => r.json() as Promise<Record<string, Result>>), []);
  const toasts = useToasts();
  const [mode, setMode] = useState('RTTY');
  const [watts, setWatts] = useState(10);
  const [seconds, setSeconds] = useState(3);
  const [busy, setBusy] = useState('');
  const [result, setResult] = useState<Result | null>(null);
  const band = rig?.freq ? BANDS.find((b) => rig.freq! / 1e6 >= b.lo && rig.freq! / 1e6 <= b.hi) : undefined;
  const online = rig?.status === 'online';
  const run = async (body: Record<string, unknown>, what: string) => {
    setBusy(what);
    toasts.push(`${what}: transmitting a ${watts} W carrier.`, 'tx');
    try {
      const r = await post(body);
      setResult(r); last.reload();
      const worst = Math.max(...r.points.map((p) => p.swr ?? 0));
      toasts.push(`${what} done: SWR ${worst ? worst.toFixed(1) : 'not read'}. Radio put back.`, worst >= 3 ? 'bad' : worst >= 2 ? 'warn' : 'ok');
      r.warnings.forEach((w) => toasts.push(w, 'warn'));
    } catch (e) { toasts.push((e as Error).message, 'bad'); } finally { setBusy(''); }
  };
  const rows = Object.values(last.data ?? {}).sort((a, b) => b.at.localeCompare(a.at));
  // this visit's check, else the most recent one stored
  const shown = result ?? rows[0] ?? null;
  const one = shown && shown.points.length === 1 ? shown.points[0]! : null;
  return (
    <>
      {toasts.view}
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Tune &amp; SWR</h1><div style={{ flex: 1 }} />
        {rig?.freq ? <span className="chip m">{mhz(rig.freq)} MHz · {rig.mode}{band ? ` · ${band.adif.toLowerCase()}` : ''}</span> : null}
        <span className={online ? 'chip ok' : 'chip warn'}>{online ? 'Radio online' : `Radio ${rig?.status ?? 'not reachable'}`}</span>
      </header>
      <div data-shot="tune" style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <section className="card" style={{ flex: '1 1 420px', padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
          <h2>Carrier</h2>
          <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap', alignItems: 'center' }}>
            <label className="lbl">MODE <select className="inp" value={mode} onChange={(e) => setMode(e.target.value)}>{['RTTY', 'FM', 'AM'].map((m) => <option key={m}>{m}</option>)}</select></label>
            <label className="lbl">POWER <select className="inp" value={watts} onChange={(e) => setWatts(Number(e.target.value))}>{[5, 10, 15, 20, 25].map((w) => <option key={w} value={w}>{w} W</option>)}</select></label>
            <label className="lbl">LENGTH <select className="inp" value={seconds} onChange={(e) => setSeconds(Number(e.target.value))}>{[2, 3, 5, 10].map((s) => <option key={s} value={s}>{s} s</option>)}</select></label>
          </div>
          <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
            <button className="btn bp" disabled={!online || !!busy} onClick={() => void run({ mode, watts, seconds }, 'SWR check')}>{busy === 'SWR check' ? 'Transmitting…' : `Check SWR here (${seconds} s)`}</button>
            <button className="btn" disabled={!online || !!busy || !band} onClick={() => band && void run({ mode, watts, seconds: Math.min(seconds, 2), lo: band.lo * 1e6, hi: band.hi * 1e6, points: 7 }, `Sweep of ${band.adif.toLowerCase()}`)}>{busy.startsWith('Sweep') ? 'Sweeping…' : `Sweep ${band ? band.adif.toLowerCase() : 'band'} (7 points)`}</button>
          </div>
          <div style={{ fontSize: 12, color: 'var(--muted)', lineHeight: 1.5 }}>
            Transmits an unmodulated carrier on the radio's frequency at the power chosen, then puts the radio's frequency, mode and power back. WSJT-X auto TX is turned off first.
            For a manual tuner: start a 10 s carrier and adjust for the lowest SWR. RTTY gives a steady carrier on the IC-7100; if no power shows, try FM.
          </div>
        </section>
        <section className="card" style={{ flex: '1 1 420px', padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 10, minHeight: 160 }}>
          <h2>Result</h2>
          {shown && !result && <div style={{ fontSize: 12, color: 'var(--muted)' }}>Last check, {shown.band.toLowerCase()}, {shown.at.slice(0, 16).replace('T', ' ')} UTC</div>}
          {!shown ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>No check run yet.</div> : one ? (
            <div style={{ display: 'flex', gap: 24, alignItems: 'baseline', flexWrap: 'wrap' }}>
              <div><div className="lbl">SWR</div><div className="m" style={{ fontSize: 40, fontWeight: 700 }}>{one.swr?.toFixed(2) ?? '–'}</div><span className={swrTone(one.swr)}>{swrWord(one.swr)}</span></div>
              <div><div className="lbl">OUT</div><div className="m" style={{ fontSize: 22, fontWeight: 600 }}>{one.fwd ?? '–'} W</div></div>
              <div><div className="lbl">ALC</div><div className="m" style={{ fontSize: 22, fontWeight: 600 }}>{one.alc !== null ? `${Math.round(one.alc * 100)}%` : '–'}</div></div>
              <div style={{ fontSize: 12, color: 'var(--muted)' }}>{mhz(one.freq)} MHz · {shown.mode} · {shown.watts} W set</div>
            </div>
          ) : (
            <>
              <SwrChart r={shown} />
              <div style={{ fontSize: 12, color: 'var(--muted)' }}>Lowest SWR {Math.min(...shown.points.map((p) => p.swr ?? 99)).toFixed(2)} at {mhz(shown.points.reduce((m, p) => ((p.swr ?? 99) < (m.swr ?? 99) ? p : m)).freq)} MHz. Dashed lines: 2 (warn) and 3 (WSJT-X transmit stops).</div>
            </>
          )}
          {shown?.warnings.map((w) => <div key={w} style={{ fontSize: 12, color: '#9A3D00' }}>{w}</div>)}
        </section>
      </div>
      <section className="card" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 8 }}>
        <h2>Last check per band</h2>
        {rows.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>None yet.</div> : (
          <table className="tbl"><thead><tr><th>Band</th><th>When</th><th>Points</th><th>SWR</th><th>Out</th></tr></thead><tbody>
            {rows.map((r) => { const s = r.points.map((p) => p.swr).filter((x): x is number => x !== null); const lo = s.length ? Math.min(...s) : null, hi = s.length ? Math.max(...s) : null; return (
              <tr key={r.band}><td style={{ fontWeight: 600 }}>{r.band.toLowerCase()}</td><td className="m" style={{ color: 'var(--muted)' }}>{r.at.slice(0, 16).replace('T', ' ')} UTC</td><td>{r.points.length === 1 ? mhz(r.points[0]!.freq) : `${mhz(r.points[0]!.freq)} to ${mhz(r.points.at(-1)!.freq)}`}</td>
                <td><span className={swrTone(hi)}>{lo === null ? '–' : lo === hi ? lo.toFixed(2) : `${lo.toFixed(2)} to ${hi!.toFixed(2)}`}</span></td><td className="m">{r.points[0]?.fwd ?? '–'} W</td></tr>); })}
          </tbody></table>
        )}
      </section>
    </>
  );
}
