// Tune & SWR: key a short low-power carrier on the active radio and read its SWR, forward power and ALC, at the
// current frequency or across the band (a sweep). The server (src/features/tune.ts) puts frequency, mode and power
// back afterwards and always unkeys. A tuner (manual or an AH-4) is adjusted while the carrier is on.
import { useEffect, useState } from 'react';
import { useLoad } from '../api';
import { rigsApi, tuneSwr, useRigState } from '../api/rigs';
import { BANDS } from '../bandplan';
import { useNotes } from '../components/ui';
import { Link, useQueryState } from '../router';
import { loadTune, sameBand, swrTone, tuneWords, type Point, type Result } from '../tunechecks';

const post = async (body: unknown): Promise<Result> => {
  const r = await fetch('/api/tune', { method: 'POST', headers: { 'Content-Type': 'application/json', 'X-W1GIV': '1' }, body: JSON.stringify(body) });
  const j = await r.json().catch(() => ({})) as Result & { error?: string };
  if (!r.ok) throw new Error(r.status === 403 ? 'Refused (403): this browser reached the server through an address that may not send commands.' : j.error ?? `HTTP ${r.status}`);
  return j;
};
const realSwr = tuneSwr;
const noRf = (p: Point) => realSwr(p) === null;
const swrWord = (s: number | null, p?: Point) => (s === null ? (p && noRf(p) ? `No reading (${p.fwd ?? 0} W out)` : 'No reading') : s >= 3 ? 'too high: do not transmit' : s >= 2 ? 'high: tune before you transmit' : s >= 1.5 ? 'fine' : 'good');
const mhz = (hz: number) => (hz / 1e6).toFixed(3);

function SwrChart({ r }: { r: Result }) {
  const [hover, setHover] = useState<Point | null>(null);
  const pts = r.points.filter((p) => realSwr(p) !== null).map((p) => ({ ...p, swr: realSwr(p) }));
  if (pts.length < 2) return null;
  const W = 640, H = 220, L = 40, B = 28, T = 10, Rr = 24;
  const lo = r.points[0]!.freq, hi = r.points.at(-1)!.freq;
  const x = (f: number) => L + ((f - lo) / (hi - lo)) * (W - L - Rr);
  const y = (s: number) => T + (1 - (Math.min(4, s) - 1) / 3) * (H - T - B);
  const ticks = [1, 1.5, 2, 3, 4];
  return (
    <div style={{ position: 'relative' }}>
      <svg viewBox={`0 0 ${W} ${H}`} role="group" aria-label={`SWR across ${r.band.toLowerCase()}`} style={{ width: '100%', height: 'auto', display: 'block' }}>
        {ticks.map((t) => <g key={t}><line x1={L} x2={W - Rr} y1={y(t)} y2={y(t)} stroke={t === 2 ? 'color-mix(in srgb, var(--data-orange) 55%, var(--surface))' : t === 3 ? 'color-mix(in srgb, var(--bad-ink) 55%, var(--surface))' : 'var(--line)'} strokeDasharray={t === 2 || t === 3 ? '4 3' : undefined} /><text x={L - 6} y={y(t) + 4} fontSize={11} textAnchor="end" fill="var(--muted)">{t === 4 ? '4+' : t}</text></g>)}
        {r.points.map((p) => <text key={p.freq} x={x(p.freq)} y={H - 8} fontSize={11} textAnchor="middle" fill="var(--muted)" style={{ fontFamily: 'var(--font-mono)' }}>{mhz(p.freq)}</text>)}
        <polyline points={pts.map((p) => `${x(p.freq)},${y(p.swr!)}`).join(' ')} fill="none" stroke="var(--data-blue)" strokeWidth={2} />
        {pts.map((p) => (
          <g key={p.freq} tabIndex={0} role="img" aria-label={`${mhz(p.freq)} MHz, SWR ${p.swr!.toFixed(2)}`} onFocus={() => setHover(p)} onBlur={() => setHover(null)} onMouseEnter={() => setHover(p)} onMouseLeave={() => setHover(null)}>
            <circle cx={x(p.freq)} cy={y(p.swr!)} r={14} fill="transparent" />
            <circle cx={x(p.freq)} cy={y(p.swr!)} r={hover === p ? 6 : 4.5} fill={p.swr! >= 3 ? 'var(--bad-ink)' : p.swr! >= 2 ? 'var(--data-orange)' : 'var(--data-blue)'} stroke="var(--surface)" strokeWidth={2} />
          </g>
        ))}
      </svg>
      {hover && <div className="ss-panel" role="tooltip" style={{ position: 'absolute', left: `${(x(hover.freq) / W) * 100}%`, top: `${(y(hover.swr!) / H) * 100}%`, transform: 'translate(-50%, calc(-100% - 12px))', padding: '6px 9px', fontSize: 12, pointerEvents: 'none', whiteSpace: 'nowrap' }}>
        <div className="m" style={{ fontWeight: 700 }}>{mhz(hover.freq)} MHz</div>
        <div>SWR {hover.swr!.toFixed(2)} · {hover.fwd ?? '–'} W out{hover.alc !== null ? ` · ALC ${Math.round(hover.alc * 100)}%` : ''}</div>
      </div>}
    </div>
  );
}

export default function Tune() {
  const rig = useRigState('active');
  const last = useLoad(loadTune);
  const ants = useLoad(rigsApi.antennas);
  const [want, setWant] = useQueryState('band', '');
  const notes = useNotes();
  const push = (text: string, tone: 'ok' | 'info' | 'tx' | 'warn' | 'bad' = 'info') => notes(text, { tone });
  const [mode, setMode] = useState('RTTY');
  const [watts, setWatts] = useState(10);
  const [seconds, setSeconds] = useState(3);
  const [busy, setBusy] = useState('');
  // auto-tune on a band change (server: src/features/tune.ts)
  const [auto, setAuto] = useState<boolean | null>(null);
  useEffect(() => { fetch('/api/tune/auto').then((r) => r.json()).then((j: { on: boolean }) => setAuto(j.on)).catch(() => {}); }, []);
  const setAutoOn = (on: boolean) => {
    setAuto(on);
    fetch('/api/tune/auto', { method: 'POST', headers: { 'Content-Type': 'application/json', 'X-W1GIV': '1' }, body: JSON.stringify({ on }) })
      .then((r) => { if (!r.ok) throw new Error(`HTTP ${r.status}`); push(on ? 'Tunes by itself on a band change.' : 'No tuning on a band change.', 'ok'); })
      .catch((e: Error) => { setAuto(!on); push(`Not saved: ${e.message}`, 'bad'); });
  };
  const [result, setResult] = useState<Result | null>(null);
  const band = rig?.freq ? BANDS.find((b) => rig.freq! / 1e6 >= b.lo && rig.freq! / 1e6 <= b.hi) : undefined;
  const online = rig?.status === 'online' && !rig.unreachable;
  // US 60 m: 9.1 W from the radio in the segment, and a sweep across the band would leave the channels
  const on60 = band?.adif === '60M';
  const powers = on60 ? [5, 9] : [5, 10, 15, 20, 25];
  const w = powers.includes(watts) ? watts : Math.max(...powers.filter((x) => x <= watts), powers[0]!);
  const [tuned, setTuned] = useState<{ swr: number | null; fwd: number | null; keyed: boolean } | null>(null);
  // the radio's own TUNE button
  const pressTune = async () => {
    setBusy('Tuning'); setTuned(null);
    try {
      const res = await fetch('/api/tune/tuner', { method: 'POST' });
      const r = (await res.json()) as { swr: number | null; fwd: number | null; keyed: boolean; warnings: string[]; error?: string };
      if (!res.ok) throw new Error(r.error ?? `HTTP ${res.status}`);
      setTuned(r);
      if (r.keyed) push(`Tuned${r.swr !== null ? `: SWR ${r.swr.toFixed(1)}` : ''}.`, r.swr !== null && r.swr >= 2 ? 'warn' : 'ok');
      r.warnings.forEach((w) => push(w, 'warn'));
    } catch (e) { push((e as Error).message, 'bad'); } finally { setBusy(''); }
  };
  const run = async (body: Record<string, unknown>, what: string) => {
    setBusy(what);
    push(`${what}: transmitting a ${w} W carrier.`, 'tx');
    try {
      const r = await post(body);
      setResult(r); setWant(''); last.reload();
      const worst = Math.max(0, ...r.points.map((p) => realSwr(p) ?? 0));
      push(`${what} done: ${worst ? `SWR ${worst.toFixed(1)}` : 'no SWR reading'}. Radio put back.`, !worst ? 'warn' : worst >= 3 ? 'bad' : worst >= 2 ? 'warn' : 'ok');
      r.warnings.forEach((w) => push(w, 'warn'));
    } catch (e) { push((e as Error).message, 'bad'); } finally { setBusy(''); }
  };
  const rows = Object.values(last.data ?? {}).sort((a, b) => b.at.localeCompare(a.at));
  // this visit's check, else the band asked for (?band=), else the most recent one stored
  const asked = want ? rows.find((r) => sameBand(r.band, want)) : undefined;
  const shown = result ?? asked ?? (want ? null : rows[0]) ?? null;
  const up = (ants.data ?? []).filter((a) => a.status === 'up');
  const one = shown && shown.points.length === 1 ? shown.points[0]! : null;
  return (
    <>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Tune &amp; SWR</h1><div style={{ flex: 1 }} />
        {rig?.freq ? <span className="ss-tag m">{mhz(rig.freq)} MHz · {rig.mode}{band ? ` · ${band.adif.toLowerCase()}` : ''}</span> : null}
        <span className={online ? 'ss-tag ss-good' : 'ss-tag ss-warn'}>{online ? 'Radio online' : `Radio ${rig?.status ?? 'not reachable'}`}</span>
      </header>
      <div data-shot="tune" style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <section className="ss-panel" style={{ flex: '1 1 100%', padding: '16px 18px', display: 'flex', gap: 16, alignItems: 'center', flexWrap: 'wrap' }}>
          <button className="ss-btn ss-btn-primary" style={{ fontSize: 18, padding: '12px 28px' }} disabled={!online || !!busy || on60} onClick={() => void pressTune()}>{busy === 'Tuning' ? 'Tuning…' : 'Tune'}</button>
          <div style={{ fontSize: 13, color: 'var(--ink-2)' }}>
            {on60 ? 'Not on 60m: the tuner\'s carrier would sit off the channel centre. Use the SWR check below.'
              : tuned ? (tuned.keyed ? <>Tuned on {band?.adif.toLowerCase()}{tuned.swr !== null ? <>: SWR <b className="m">{tuned.swr.toFixed(1)}</b></> : ''}{tuned.fwd !== null ? ` at ${tuned.fwd} W` : ''}.</> : 'The radio did not transmit: check that the tuner is connected and on.')
              : 'Presses the radio\'s TUNE button: the tuner matches the antenna on this frequency. WSJT-X auto TX is turned off first.'}
          </div>
          {auto !== null && <label className="ss-check" style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 13, marginLeft: 'auto' }} title="When WSJT-X changes to another HF or 6m band, press Tune by itself (not 60m, not WSPR)"><input type="checkbox" checked={auto} onChange={(e) => setAutoOn(e.target.checked)} />Tune on band change</label>}
        </section>
        <section className="ss-panel" style={{ flex: '1 1 420px', padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
          <h2>SWR check</h2>
          <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap', alignItems: 'center' }}>
            <label className="ss-label">Mode <select className="ss-input" value={mode} onChange={(e) => setMode(e.target.value)}>{['RTTY', 'FM', 'AM'].map((m) => <option key={m}>{m}</option>)}</select></label>
            <label className="ss-label">Power <select className="ss-input" value={w} onChange={(e) => setWatts(Number(e.target.value))}>{powers.map((x) => <option key={x} value={x}>{x} W</option>)}</select></label>
            <label className="ss-label">Length <select className="ss-input" value={seconds} onChange={(e) => setSeconds(Number(e.target.value))}>{[2, 3, 5, 10].map((s) => <option key={s} value={s}>{s} s</option>)}</select></label>
          </div>
          <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
            <button className="ss-btn ss-btn-primary" disabled={!online || !!busy} onClick={() => void run({ mode, watts: w, seconds }, 'SWR check')}>{busy === 'SWR check' ? 'Transmitting…' : `Check SWR here (${seconds} s)`}</button>
            {!on60 && <button className="ss-btn" disabled={!online || !!busy || !band} onClick={() => band && void run({ mode, watts: w, seconds: Math.min(seconds, 2), lo: band.lo * 1e6, hi: band.hi * 1e6, points: 7 }, `Sweep of ${band.adif.toLowerCase()}`)}>{busy.startsWith('Sweep') ? 'Sweeping…' : `Sweep ${band ? band.adif.toLowerCase() : 'band'} (7 points)`}</button>}
          </div>
          <div style={{ fontSize: 12, color: 'var(--muted)', lineHeight: 1.5 }}>
            Transmits an unmodulated carrier, which is legal anywhere on the band for a short test, on the radio's frequency at the power chosen, then puts the radio's frequency, mode and power back. WSJT-X auto TX is turned off first.
            For a manual tuner: start a 10 s carrier and adjust for the lowest SWR. RTTY gives a steady carrier on the IC-7100; if no power shows, try FM. FM and AM are used only in the phone segments; elsewhere the check keys RTTY.
          </div>
        </section>
        <section className="ss-panel" style={{ flex: '1 1 420px', padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 10, minHeight: 160 }}>
          <h2>Result</h2>
          {shown && !result && <div style={{ fontSize: 12, color: 'var(--muted)' }}>Last check on {shown.band.toLowerCase()}, {shown.at.slice(0, 16).replace('T', ' ')} UTC</div>}
          {!shown ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>{last.error ? `Not loaded: ${last.error}` : want && rows.length ? `No check on ${want.toLowerCase()} yet.` : 'No check run yet.'}</div> : one ? (
            <div style={{ display: 'flex', gap: 24, alignItems: 'baseline', flexWrap: 'wrap' }}>
              <div><div className="ss-label">SWR</div><div className="m" style={{ fontSize: 40, fontWeight: 700 }}>{realSwr(one)?.toFixed(2) ?? '–'}</div><span className={swrTone(realSwr(one))}>{swrWord(realSwr(one), one)}</span></div>
              <div><div className="ss-label">Out</div><div className="m" style={{ fontSize: 22, fontWeight: 600 }}>{one.fwd ?? '–'} W</div></div>
              <div><div className="ss-label">ALC</div><div className="m" style={{ fontSize: 22, fontWeight: 600 }}>{one.alc !== null ? `${Math.round(one.alc * 100)}%` : '–'}</div></div>
              <div style={{ fontSize: 12, color: 'var(--muted)' }}>{mhz(one.freq)} MHz · {shown.mode} · {shown.watts} W set</div>
            </div>
          ) : (
            <>
              <SwrChart r={shown} />
              {(() => {
                const real = shown.points.filter((p) => realSwr(p) !== null);
                if (!real.length) return <span className="ss-tag ss-warn" style={{ alignSelf: 'flex-start' }}>No reading ({shown.points[0]?.fwd ?? 0} W out): no SWR was measured</span>;
                const best = real.reduce((m, p) => (realSwr(p)! < realSwr(m)! ? p : m));
                const missing = shown.points.length - real.length;
                return <div style={{ fontSize: 12, color: 'var(--muted)' }}>Lowest SWR {realSwr(best)!.toFixed(2)} at {mhz(best.freq)} MHz.{missing ? ` ${missing} point${missing > 1 ? 's' : ''} had no reading.` : ''} Dashed lines: 2 (warn) and 3 (WSJT-X transmit stops).</div>;
              })()}
            </>
          )}
          {shown?.warnings.map((w) => <div key={w} style={{ fontSize: 12, color: 'var(--warn-ink)' }}>{w}</div>)}
        </section>
      </div>
      <section className="ss-panel" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 8 }}>
        <h2>Last check per band</h2>
        <div style={{ fontSize: 12, color: 'var(--muted)' }}>Antennas up for each band: follow one to its NanoVNA scans.</div>
        {rows.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>None yet.</div> : (
          <div style={{ overflowX: 'auto' }}><table className="ss-table"><thead><tr><th>Band</th><th>When</th><th>Points</th><th>SWR</th><th>Out</th><th>Antenna</th></tr></thead><tbody>
            {rows.map((r) => {
              const w = tuneWords(r), on = !!shown && shown === r;
              const here = up.filter((a) => a.bands.some((b) => sameBand(b, r.band)));
              return (
                <tr key={r.band} style={on ? { background: 'var(--accent-soft)' } : undefined}>
                  <td style={{ fontWeight: 600 }}><button type="button" className="linkbtn" aria-pressed={on} title="Show this check above" onClick={() => { setResult(null); setWant(r.band); }} style={{ fontWeight: 600 }}>{r.band.toLowerCase() || 'other'}</button></td>
                  <td className="m" style={{ color: 'var(--muted)' }}>{r.at.slice(0, 16).replace('T', ' ')} UTC</td><td>{r.points.length === 1 ? mhz(r.points[0]!.freq) : `${mhz(r.points[0]!.freq)} to ${mhz(r.points.at(-1)!.freq)}`}</td>
                  <td><span className={w.cls}>{w.text}</span></td><td className="m">{r.points[0]?.fwd ?? '–'} W</td>
                  <td>{here.map((a, i) => <span key={a.id}>{i > 0 && ', '}<Link to={`/antenna-lab?antenna=${a.id}`} title="Its NanoVNA scans">{a.name}</Link></span>)}</td>
                </tr>
              );
            })}
          </tbody></table></div>
        )}
      </section>
    </>
  );
}
