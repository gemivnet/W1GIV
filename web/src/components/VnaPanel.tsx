// NanoVNA on the Antennas page: the analyser on the shack PC driven from here (calibrate, measure, live SWR), each
// scan's numbers and curves, and what changed against the baseline and the previous scan from the same place.
import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import type { Antenna } from '../api/rigs';
import { useConfirm } from './ui';
import { vnaApi, type Analysis, type BandRow, type Job, type LiveFrame, type Profile, type Profiles, type ScanItem, type VnaStatus } from '../api/vna';

const BLUE = 'var(--data-blue)', ORANGE = 'var(--data-orange)', GREEN = 'var(--data-teal)', GRID = 'var(--line)', MUTED = 'var(--muted)';
const ROLE: Record<string, { color: string; label: string; dash?: string }> = {
  now: { color: BLUE, label: 'This scan' }, baseline: { color: ORANGE, label: 'Baseline', dash: '5 4' }, previous: { color: GREEN, label: 'Previous', dash: '2 3' },
};
const PLACES = ['shack', 'junction', 'feedpoint', 'arrestor', 'ground block', 'bench'];
const LEVEL: Record<string, [string, string]> = { ok: ['ss-tag ss-good', 'OK'], watch: ['ss-tag ss-warn', 'Watch'], changed: ['ss-tag ss-bad', 'Changed'] };
const fmtSwr = (s: number) => (s < 10 ? s.toFixed(2) : s < 100 ? s.toFixed(0) : '>99');
const fmtMhz = (m: number) => String(+m.toFixed(3));
const when = (iso: string) => new Date(iso).toLocaleString('en-US', { month: 'short', day: 'numeric', year: 'numeric', hour: 'numeric', minute: '2-digit' });
const ago = (days: number) => (days < 1 / 24 ? 'just now' : days < 1 ? `${Math.round(days * 24)} h ago` : `${Math.round(days)} days ago`);
const zText = (z: { r: number; x: number } | null) => (z ? `${z.r.toFixed(1)} ${z.x >= 0 ? '+' : '-'} j${Math.abs(z.x).toFixed(1)} Ω` : '');
const fld = { display: 'flex', flexDirection: 'column', gap: 4 } as const;

/** An SWR range; past 20 the top is just "20+" (that far out, small errors swing it to infinity). */
const rangeSwr = ([a, b]: [number, number]) => (a >= 20 ? 'over 20' : `${fmtSwr(a)} to ${b >= 20 ? '20+' : fmtSwr(b)}`);
function useWidth(min = 280): [React.RefObject<HTMLDivElement | null>, number] {
  const box = useRef<HTMLDivElement>(null);
  const [w, setW] = useState(600);
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setW(Math.max(min, Math.round(el.clientWidth))));
    ro.observe(el);
    return () => ro.disconnect();
  }, [min]);
  return [box, w];
}

// ---- charts -----------------------------------------------------------------------------------------------------

const SWR_TICKS = [1, 1.5, 2, 3, 5, 10, 20, 50, 100];
const swrTop = (curves: number[][]) => { const worst = Math.max(3, ...curves.flat()); return [3, 5, 10, 20, 50, 100].find((t) => worst <= 0.98 * t) ?? 100; };
interface Curve { f: number[]; swr: number[]; role: string }

function SwrPlot({ curves, lo, hi, bands = [], markers = [], height = 190, title }: { curves: Curve[]; lo: number; hi: number; bands?: { name: string; lo: number; hi: number }[]; markers?: number[]; height?: number; title?: ReactNode }) {
  const [box, w] = useWidth();
  const X0 = 38, X1 = w - 8, Y0 = 18, Y1 = height - 22;
  const top = swrTop(curves.map((c) => c.swr.filter((_, i) => c.f[i]! >= lo && c.f[i]! <= hi)));
  const x = (f: number) => X0 + ((f - lo) / (hi - lo || 1)) * (X1 - X0);
  const y = (s: number) => Y1 - (Math.log(Math.min(Math.max(s, 1), top * 1.4)) / Math.log(top)) * (Y1 - Y0);
  const span = hi - lo, dec = span >= 10 ? 0 : span >= 1 ? 1 : span >= 0.1 ? 2 : 3;
  const nt = w < 460 ? 3 : 6;
  // axis labels at least 13 px apart, always keeping 1 and 2
  const yt: number[] = [];
  for (const t of SWR_TICKS.filter((t) => t <= top)) if (t === 2 ? true : yt.every((u) => Math.abs(y(u) - y(t)) >= 13)) { if (t === 2) { const k = yt.findIndex((u) => Math.abs(y(u) - y(2)) < 13 && u !== 1); if (k >= 0) yt.splice(k, 1); } yt.push(t); }
  const ticks = Array.from({ length: nt }, (_, i) => lo + (span * i) / (nt - 1));
  const now = curves.find((c) => c.role === 'now');
  let best: [number, number] | null = null;
  if (now) now.f.forEach((f, i) => { if (f >= lo && f <= hi && (!best || now.swr[i]! < best[1])) best = [f, now.swr[i]!]; });
  const b = best as [number, number] | null;
  const label = `SWR from ${fmtMhz(lo)} to ${fmtMhz(hi)} MHz${b ? `, best ${fmtSwr(b[1])} at ${fmtMhz(b[0])} MHz` : ''}.`;
  return (
    <div ref={box} style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
      {title && <div style={{ fontSize: 12, fontWeight: 600 }}>{title}</div>}
      <svg viewBox={`0 0 ${w} ${height}`} role="img" aria-label={label} style={{ width: '100%', height, display: 'block' }}>
        {(() => { let end = -1e9; return bands.filter((bd) => bd.hi >= lo && bd.lo <= hi).map((bd) => {
          const cx = (x(Math.max(lo, bd.lo)) + x(Math.min(hi, bd.hi))) / 2, half = bd.name.length * 3.2;
          const show = cx - half > end + 4; if (show) end = cx + half; // a label that would run into the last one is left off
          return (
            <g key={bd.name}>
              <rect x={x(Math.max(lo, bd.lo))} y={Y0} width={Math.max(1, x(Math.min(hi, bd.hi)) - x(Math.max(lo, bd.lo)))} height={Y1 - Y0} fill="var(--sunken)" />
              {show && <text x={cx} y={Y0 - 5} textAnchor="middle" fontSize="10.5" fill={MUTED}>{bd.name}</text>}
            </g>
          ); }); })()}
        <g stroke={GRID} strokeWidth="1"><path d={SWR_TICKS.filter((t) => t <= top).map((t) => `M${X0} ${y(t).toFixed(1)}H${X1}`).join(' ')} /></g>
        <path d={`M${X0} ${y(2).toFixed(1)}H${X1}`} stroke="var(--line-strong)" strokeWidth="1" />
        {markers.filter((m) => m >= lo && m <= hi).map((m) => <path key={m} d={`M${x(m).toFixed(1)} ${Y0}V${Y1}`} stroke="var(--line-strong)" strokeDasharray="3 3" />)}
        <g fontSize="10.5" fill={MUTED} fontFamily="ui-monospace,monospace">
          {yt.map((t) => <text key={t} x="4" y={y(t) + 4}>{t}</text>)}
          {ticks.map((f, i) => <text key={i} x={x(f)} y={height - 6} textAnchor={i === 0 ? 'start' : i === ticks.length - 1 ? 'end' : 'middle'}>{f.toFixed(dec)}</text>)}
        </g>
        {[...curves].reverse().map((c) => {
          const pts = c.f.map((f, i) => [f, c.swr[i]!] as const).filter(([f]) => f >= lo && f <= hi);
          const d = pts.map(([f, s], i) => `${i ? 'L' : 'M'}${x(f).toFixed(1)} ${y(s).toFixed(1)}`).join(' ');
          const r = ROLE[c.role] ?? ROLE.now!;
          return <path key={c.role} d={d} fill="none" stroke={r.color} strokeWidth={c.role === 'now' ? 2 : 1.5} strokeDasharray={r.dash} />;
        })}
        {b && <><circle cx={x(b[0])} cy={y(b[1])} r="3.5" fill={BLUE} /><text x={x(b[0]) > w - 110 ? x(b[0]) - 6 : x(b[0]) + 6} y={Math.max(Y0 + 10, y(b[1]) - 6)} textAnchor={x(b[0]) > w - 110 ? 'end' : 'start'} fontSize="11" fill="var(--info-ink)" fontFamily="ui-monospace,monospace">{fmtSwr(b[1])} @ {fmtMhz(b[0])}</text></>}
      </svg>
    </div>
  );
}

function Smith({ curves, dots }: { curves: { role: string; pts: [number, number][] }[]; dots: { label: string; g: [number, number] }[] }) {
  const S = 260, c = S / 2, R = S / 2 - 14;
  const X = (re: number) => c + re * R, Y = (im: number) => c - im * R;
  return (
    <svg viewBox={`0 0 ${S} ${S}`} role="img" aria-label="Impedance on a Smith chart" style={{ width: '100%', maxWidth: 300, display: 'block' }}>
      <defs><clipPath id="smith-clip"><circle cx={c} cy={c} r={R} /></clipPath></defs>
      <g fill="none" stroke={GRID}>
        {[0.2, 0.5, 1, 2, 5].map((r) => <circle key={`r${r}`} cx={X(r / (1 + r))} cy={c} r={R / (1 + r)} />)}
        <g clipPath="url(#smith-clip)">{[0.2, 0.5, 1, 2, 5].flatMap((x) => [1, -1].map((s) => <circle key={`x${x}${s}`} cx={X(1)} cy={Y(s / x)} r={R / x} />))}</g>
        <path d={`M${X(-1)} ${c}H${X(1)}`} />
      </g>
      <circle cx={c} cy={c} r={R} fill="none" stroke="var(--line-strong)" />
      <circle cx={c} cy={c} r={R / 3} fill="none" stroke="var(--line-strong)" strokeDasharray="3 3" />
      <text x={c + R / 3 * 0.75} y={c - R / 3 * 0.75} fontSize="10.5" fill={MUTED}>SWR 2</text>
      <text x={c} y={11} textAnchor="middle" fontSize="10.5" fill={MUTED}>inductive (+jX)</text>
      <text x={c} y={S - 3} textAnchor="middle" fontSize="10.5" fill={MUTED}>capacitive (-jX)</text>
      {[...curves].reverse().map((k) => {
        const r = ROLE[k.role] ?? ROLE.now!;
        return <path key={k.role} d={k.pts.map(([re, im], i) => `${i ? 'L' : 'M'}${X(re).toFixed(1)} ${Y(im).toFixed(1)}`).join(' ')} fill="none" stroke={r.color} strokeWidth={k.role === 'now' ? 1.6 : 1.2} strokeDasharray={r.dash} />;
      })}
      {dots.map((d) => <g key={d.label}><circle cx={X(d.g[0])} cy={Y(d.g[1])} r="3.2" fill={BLUE} stroke="var(--surface)" /><text x={X(d.g[0]) + 5} y={Y(d.g[1]) - 4} fontSize="10.5" fill="var(--ink)">{d.label}</text></g>)}
    </svg>
  );
}
const gammaOf = (z: { r: number; x: number }, z0: number): [number, number] => { const ar = z.r - z0, br = z.r + z0, den = br * br + z.x * z.x; return [(ar * br + z.x * z.x) / den, (z.x * br - ar * z.x) / den]; };

function Dtf({ dtf }: { dtf: NonNullable<Analysis['dtf']> }) {
  const [box, w] = useWidth();
  const H = 180, X0 = 38, X1 = w - 8, Y0 = 10, Y1 = H - 22;
  const max = dtf.ft[dtf.ft.length - 1] ?? 1;
  const x = (ft: number) => X0 + (ft / max) * (X1 - X0), y = (db: number) => Y0 + (-Math.max(-60, Math.min(0, db)) / 60) * (Y1 - Y0);
  const nt = w < 460 ? 4 : 7, ticks = Array.from({ length: nt }, (_, i) => (max * i) / (nt - 1));
  const shown = [...dtf.peaks].filter((p) => p.ft <= max).sort((a, b) => b.db - a.db).slice(0, 5);
  return (
    <div ref={box}>
      <svg viewBox={`0 0 ${w} ${H}`} role="img" aria-label={`Reflections along the coax; the far end at ${dtf.farEndFt?.toFixed(1) ?? '?'} ft`} style={{ width: '100%', height: H, display: 'block' }}>
        <g stroke={GRID}><path d={[0, -10, -20, -30, -40, -50, -60].map((d) => `M${X0} ${y(d).toFixed(1)}H${X1}`).join(' ')} /></g>
        <g fontSize="10.5" fill={MUTED} fontFamily="ui-monospace,monospace">
          {[0, -20, -40, -60].map((d) => <text key={d} x="4" y={y(d) + 4}>{d}</text>)}
          {ticks.map((t, i) => <text key={i} x={x(t)} y={H - 6} textAnchor={i === 0 ? 'start' : i === ticks.length - 1 ? 'end' : 'middle'}>{t.toFixed(0)} ft</text>)}
        </g>
        <path d={dtf.ft.map((f, i) => `${i ? 'L' : 'M'}${x(f).toFixed(1)} ${y(dtf.db[i]!).toFixed(1)}`).join(' ')} fill="none" stroke={BLUE} strokeWidth="1.6" />
        {shown.map((p) => <g key={p.ft}><circle cx={x(p.ft)} cy={y(p.db)} r="3" fill={BLUE} /><text x={x(p.ft)} y={y(p.db) - 6} textAnchor="middle" fontSize="10.5" fill="var(--ink)">{p.ft.toFixed(1)} ft</text></g>)}
      </svg>
    </div>
  );
}

// ---- the panel --------------------------------------------------------------------------------------------------

type Mode = null | 'calibrate' | 'measure' | 'live' | 'settings';

/** The scan to open on: the antenna at the shack end, not a check of an arrestor or the bench, whichever came last. */
export const opening = (l: ScanItem[]): number | null => (l.filter((s) => s.location === 'shack').at(-1) ?? l.filter((s) => s.location === 'junction' || s.location === 'feedpoint').at(-1) ?? l.at(-1))?.id ?? null;
const OLD_DAYS = 60;
/** What every scan of this antenna has against it, in words; '' when at least one is good. */
function trust(scans: ScanItem[]): string {
  if (!scans.length) return '';
  const last = scans.at(-1)!, days = (Date.now() - Date.parse(last.taken)) / 86400_000;
  const out: string[] = [];
  if (scans.every((s) => s.changedSince)) out.push(`Every scan is from before the antenna was changed on ${when(last.changedSince!).replace(/,[^,]*$/, '')}`);
  if (scans.every((s) => s.cal === 'none')) out.push('no scan here is known to be calibrated, so the figures can be off');
  else if (scans.every((s) => s.cal !== 'fresh')) out.push('no scan here was calibrated the day it was taken, so the figures can be off');
  if (days > OLD_DAYS) out.push(`the newest is ${Math.round(days)} days old`);
  if (!out.length) return '';
  const t = out.join('; ');
  return `${t[0]!.toUpperCase()}${t.slice(1)}. Calibrate and measure again for current figures.`;
}

export default function VnaPanel({ antenna, onNote, onScan }: { antenna: Antenna; onNote: (s: string) => void; /** The scan on screen, for the page around it. */ onScan?: (a: Analysis | null) => void }) {
  const [st, setSt] = useState<VnaStatus | null>(null);
  const [profs, setProfs] = useState<Profiles | null>(null);
  const [scans, setScans] = useState<ScanItem[]>([]);
  const [sel, setSel] = useState<number | null>(null);
  const [an, setAn] = useState<Analysis | null>(null);
  const [mode, setMode] = useState<Mode>(null);
  const [err, setErr] = useState('');
  const file = useRef<HTMLInputElement>(null);
  const profile = profs?.profiles.find((p) => p.antennaId === antenna.id)?.profile ?? null;
  const busy = !!st?.job && !st.job.finished;

  const loadStatus = () => vnaApi.status().then(setSt, () => {});
  const loadScans = (pick?: number) => vnaApi.scans(antenna.id).then((l) => { setScans(l); setSel(pick ?? opening(l)); }, (e: Error) => setErr(e.message));
  useEffect(() => { void loadStatus(); vnaApi.profiles().then(setProfs, (e: Error) => setErr(e.message)); }, []);
  useEffect(() => { setMode(null); setAn(null); void loadScans(); }, [antenna.id]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => { if (sel === null) { setAn(null); return; } vnaApi.scan(sel).then(setAn, (e: Error) => setErr(e.message)); }, [sel]);
  useEffect(() => { onScan?.(an); }, [an]); // eslint-disable-line react-hooks/exhaustive-deps
  // status: every 10 s, every second while a job runs
  useEffect(() => { const t = setInterval(() => { void loadStatus(); }, busy ? 1000 : 10_000); return () => clearInterval(t); }, [busy]);

  async function act(fn: () => Promise<unknown>) { setErr(''); try { await fn(); } catch (e) { setErr((e as Error).message); } }
  async function waitJob(): Promise<Job | null> {
    for (;;) {
      await new Promise((r) => setTimeout(r, 700));
      const s = await vnaApi.status(); setSt(s);
      if (!s.job || s.job.finished) return s.job;
    }
  }

  const calAge = st?.calibration.length ? Math.min(...st.calibration.map((c) => c.ageDays)) : null;
  const agentChip = !st ? null : !st.agent.online ? <span className="ss-tag ss-bad">PC helper not running</span>
    : !st.agent.present ? <span className="ss-tag ss-warn">NanoVNA not plugged in</span>
    : <span className="ss-tag ss-good">NanoVNA on {st.agent.port}{st.device ? ` · ${st.device.firmware}` : ''}</span>;

  async function importFile(f: File) {
    const text = await f.text();
    if (file.current) file.current.value = '';
    await act(async () => {
      const r = await vnaApi.importFile(antenna.id, f.name, text, '');
      onNote(r.duplicate ? `${f.name} was already imported.` : `${f.name} imported.`);
      await loadScans(r.id);
    });
  }

  return (
    <section className="ss-panel" aria-label="NanoVNA" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 14 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
        <h2 style={{ marginRight: 4 }}>NanoVNA · {antenna.name}</h2>
        {agentChip}
        {st && <span className={calAge === null ? 'ss-tag ss-warn' : calAge > 7 ? 'ss-tag ss-warn' : 'ss-tag'}>{calAge === null ? 'Not calibrated' : `Calibrated ${ago(calAge)}`}</span>}
        {st?.txHeld && <span className="ss-tag ss-warn" title={st.txHeld}>Transmit held</span>}
        <div style={{ flex: 1 }} />
        <input ref={file} aria-label="NanoVNA file to import" type="file" accept=".s1p,.s2p,.json" hidden onChange={(e) => e.target.files?.[0] && importFile(e.target.files[0])} />
        {profile && <>
          <button className={mode === 'calibrate' ? 'ss-btn ss-btn-primary' : 'ss-btn'} aria-expanded={mode === 'calibrate'} disabled={busy && mode !== 'calibrate'} onClick={() => setMode(mode === 'calibrate' ? null : 'calibrate')}>Calibrate</button>
          <button className={mode === 'measure' ? 'ss-btn ss-btn-primary' : 'ss-btn'} aria-expanded={mode === 'measure'} disabled={busy && mode !== 'measure'} onClick={() => setMode(mode === 'measure' ? null : 'measure')}>Measure</button>
          <button className={mode === 'live' ? 'ss-btn ss-btn-primary' : 'ss-btn'} aria-expanded={mode === 'live'} disabled={busy} onClick={() => setMode(mode === 'live' ? null : 'live')}>Live SWR</button>
        </>}
        <button className="ss-btn" onClick={() => file.current?.click()}>Import</button>
        {profile && <button className={mode === 'settings' ? 'ss-btn ss-btn-primary' : 'ss-btn'} aria-expanded={mode === 'settings'} onClick={() => setMode(mode === 'settings' ? null : 'settings')}>Settings</button>}
      </div>
      {err && <div className="soft" role="alert" style={{ padding: '8px 12px', fontSize: 13, color: 'var(--bad-ink)' }}>{err}</div>}
      {st?.agent.online && st.agent.error && <div className="soft" style={{ padding: '8px 12px', fontSize: 13 }}>Last problem on the PC: {st.agent.error}</div>}

      {profs && !profile && <SetUp profs={profs} antenna={antenna} done={(p) => { setProfs({ ...profs, profiles: [...profs.profiles, { antennaId: antenna.id, profile: p }] }); setMode(null); }} />}
      {profile && mode === 'calibrate' && <Calibrate st={st} act={act} waitJob={waitJob} />}
      {profile && mode === 'measure' && <Measure profile={profile} st={st} antenna={antenna} act={act} waitJob={waitJob} done={(id) => { setMode(null); void loadScans(id); onNote('Scan saved.'); }} />}
      {profile && mode === 'live' && <Live profile={profile} antenna={antenna} />}
      {profile && profs && mode === 'settings' && <Settings profile={profile} profs={profs} antenna={antenna} act={act} saved={(p) => { setProfs({ ...profs, profiles: profs.profiles.map((x) => (x.antennaId === antenna.id ? { ...x, profile: p } : x)) }); setMode(null); if (sel) vnaApi.scan(sel).then(setAn, () => {}); onNote('Settings saved.'); }} />}

      {busy && mode === null && st?.job && <Progress job={st.job} />}
      {trust(scans) && <div className="soft" role="status" style={{ padding: '10px 14px', fontSize: 13 }}><b>Check these figures.</b> {trust(scans)}</div>}
      {an ? <ScanView an={an} /> : scans.length === 0 && profile ? <div className="ss-empty">No scans of this antenna yet. Calibrate, then Measure; or import a .s1p file.</div> : null}
      {scans.length > 0 && <History scans={scans} sel={sel} pick={setSel} act={act} reload={() => loadScans(sel ?? undefined)} />}
    </section>
  );
}

function SetUp({ profs, antenna, done }: { profs: Profiles; antenna: Antenna; done: (p: Profile) => void }) {
  const [tpl, setTpl] = useState(Object.keys(profs.templates)[0] ?? '');
  const [e, setE] = useState('');
  return (
    <div className="soft" style={{ padding: '12px 14px', display: 'flex', gap: 10, alignItems: 'flex-end', flexWrap: 'wrap' }}>
      <label style={{ ...fld, flex: '1 1 260px' }}><span className="ss-label">What kind of antenna is {antenna.name}?</span>
        <select className="ss-input" value={tpl} onChange={(x) => setTpl(x.target.value)}>{Object.entries(profs.templates).map(([k, l]) => <option key={k} value={k}>{l}</option>)}</select></label>
      <button className="ss-btn ss-btn-primary" onClick={() => vnaApi.saveProfile(antenna.id, { template: tpl }).then((r) => done(r.profile), (x: Error) => setE(x.message))}>Set up the NanoVNA for it</button>
      {e && <span role="alert" style={{ color: 'var(--bad-ink)', fontSize: 13 }}>{e}</span>}
    </div>
  );
}

function Progress({ job }: { job: Job }) {
  const pct = job.total ? Math.round((100 * job.done) / job.total) : 0;
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }} role="status">
      <div style={{ fontSize: 13 }}>{job.label}: {job.text}</div>
      <div style={{ height: 6, background: 'var(--sunken)', borderRadius: 3 }}><div style={{ width: `${pct}%`, height: 6, background: BLUE, borderRadius: 3, transition: 'width .4s' }} /></div>
    </div>
  );
}

const STD_TEXT = { open: 'the OPEN standard', short: 'the SHORT standard', load: 'the LOAD (50 Ω) standard' } as const;
function Calibrate({ st, act, waitJob }: { st: VnaStatus | null; act: (fn: () => Promise<unknown>) => Promise<void>; waitJob: () => Promise<Job | null> }) {
  const [step, setStep] = useState<'open' | 'short' | 'load' | 'done'>(st?.calibrating?.done.includes('short') ? 'load' : st?.calibrating?.done.includes('open') ? 'short' : 'open');
  const [result, setResult] = useState<{ ok: boolean; problems: string[]; loadRlDb?: number; grids?: number } | null>(null);
  const [running, setRunning] = useState(false);
  const job = st?.job && !st.job.finished && st.job.kind === 'calibrate' ? st.job : null;
  const go = (s: 'open' | 'short' | 'load') => act(async () => {
    setRunning(true); setResult(null);
    try {
      await vnaApi.calibrate(s);
      const j = await waitJob();
      if (j?.error) throw new Error(j.error);
      const r = j?.result as { ok?: boolean; problems?: string[]; loadRlDb?: number; grids?: number } | undefined;
      if (s !== 'load') setStep(s === 'open' ? 'short' : 'load');
      else if (r && r.ok === false) { setResult({ ok: false, problems: r.problems ?? [] }); setStep('open'); }
      else { setResult({ ok: true, problems: [], loadRlDb: r?.loadRlDb, grids: r?.grids }); setStep('done'); }
    } finally { setRunning(false); }
  });
  return (
    <div className="soft" style={{ padding: '12px 14px', display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div aria-label="Calibration steps" role="group" style={{ display: 'flex', gap: 6 }}>
        {(['open', 'short', 'load'] as const).map((s, i) => <span key={s} className={step === s ? 'ss-tag ss-info' : (['short', 'load', 'done'].indexOf(step) >= i) ? 'ss-tag ss-good' : 'ss-tag'}>{i + 1} {s.toUpperCase()}</span>)}
      </div>
      {step !== 'done' && <>
        <div style={{ fontSize: 13 }}>Screw {STD_TEXT[step]} onto <b>PORT 1 (S11)</b>, then measure it. One calibration covers every antenna that has NanoVNA settings. Recalibrate each session: the NanoVNA drifts with temperature.</div>
        <div style={{ display: 'flex', gap: 8 }}>
          <button className="ss-btn ss-btn-primary" disabled={running || !!job} onClick={() => go(step)}>Measure {step.toUpperCase()}</button>
          {step !== 'open' && <button className="ss-btn" disabled={running} onClick={() => act(async () => { await vnaApi.cancelCal(); setStep('open'); })}>Start over</button>}
        </div>
      </>}
      {job && <Progress job={job} />}
      {result?.ok && <div role="status" style={{ fontSize: 13 }}>Calibrated {result.grids} sweep{result.grids === 1 ? '' : 's'}. Reading the LOAD again on every sweep gives {result.loadRlDb?.toFixed(0)} dB at worst{(result.loadRlDb ?? 99) < 30 ? ': something moved between readings; check the LOAD is screwed on firmly and calibrate again' : ', so nothing moved while it was taken'} (a repeat check, not a test of the standards themselves). Put your SMA-to-coax adapter on PORT 1 and use the same one every time.</div>}
      {result && !result.ok && <div role="alert" style={{ fontSize: 13, color: 'var(--bad-ink)' }}>Not saved: {result.problems.join('; ')}. Start again with the OPEN.</div>}
    </div>
  );
}

function Measure({ profile, st, antenna, act, waitJob, done }: { profile: Profile; st: VnaStatus | null; antenna: Antenna; act: (fn: () => Promise<unknown>) => Promise<void>; waitJob: () => Promise<Job | null>; done: (id: number) => void }) {
  const [place, setPlace] = useState(profile.location);
  const [note, setNote] = useState('');
  const [running, setRunning] = useState(false);
  const job = st?.job && !st.job.finished && st.job.kind === 'measure' ? st.job : null;
  const go = () => act(async () => {
    setRunning(true);
    try {
      await vnaApi.measure(antenna.id, place, note);
      const j = await waitJob();
      if (j?.error) throw new Error(j.error);
      const id = (j?.result as { scanId?: number } | undefined)?.scanId;
      if (id) done(id);
    } finally { setRunning(false); }
  });
  return (
    <div className="soft" style={{ padding: '12px 14px', display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div style={{ fontSize: 13 }}>{profile.connect} Never connect the NanoVNA to a radio. Transmitting is held while it measures.</div>
      <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap', alignItems: 'flex-end' }}>
        <label style={{ ...fld, flex: '0 1 170px' }}><span className="ss-label">Measured at</span>
          <input className="ss-input" list="vna-places" value={place} onChange={(e) => setPlace(e.target.value)} /></label>
        <datalist id="vna-places">{PLACES.map((p) => <option key={p} value={p} />)}</datalist>
        <label style={{ ...fld, flex: '1 1 240px' }}><span className="ss-label">Note</span>
          <input className="ss-input" value={note} onChange={(e) => setNote(e.target.value)} placeholder="after trimming the ends 6 inches" /></label>
        <button className="ss-btn ss-btn-primary" disabled={running || !!job || !place.trim()} onClick={go}>Measure</button>
      </div>
      <div style={{ fontSize: 12, color: 'var(--muted)' }}>Scans are compared only with scans from the same place. The usual place for this antenna is the {profile.location}.</div>
      {job && <Progress job={job} />}
    </div>
  );
}

function Live({ profile, antenna }: { profile: Profile; antenna: Antenna }) {
  const names = [...profile.sweeps.map((s) => s.name), ...profile.bands];
  const [sweep, setSweep] = useState(profile.bands[0] ?? names[0] ?? '');
  const [on, setOn] = useState(false);
  const [frame, setFrame] = useState<LiveFrame | null>(null);
  const [e, setE] = useState('');
  useEffect(() => {
    if (!on) return;
    let live = true;
    void (async () => {
      while (live) {
        try { const f = await vnaApi.live(antenna.id, sweep); if (live) { setFrame(f); setE(''); } } catch (x) { if (live) { setE((x as Error).message); setOn(false); } return; }
      }
    })();
    return () => { live = false; };
  }, [on, sweep, antenna.id]);
  return (
    <div className="soft" style={{ padding: '12px 14px', display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div style={{ display: 'flex', gap: 10, alignItems: 'flex-end', flexWrap: 'wrap' }}>
        <label style={{ ...fld, flex: '0 1 200px' }}><span className="ss-label">Sweep</span>
          <select className="ss-input" value={sweep} onChange={(x) => setSweep(x.target.value)}>{names.map((n) => <option key={n} value={n}>{n}</option>)}</select></label>
        <button className={on ? 'ss-btn ss-btn-danger' : 'ss-btn ss-btn-primary'} onClick={() => setOn(!on)}>{on ? 'Stop' : 'Start'}</button>
        <span style={{ fontSize: 12, color: 'var(--muted)' }}>For trimming an antenna, or wiggling connectors to find a bad one. Transmitting is held while it runs.</span>
      </div>
      {e && <div role="alert" style={{ fontSize: 13, color: 'var(--bad-ink)' }}>{e}</div>}
      {frame && <>
        <SwrPlot curves={[{ f: frame.f, swr: frame.swr, role: 'now' }]} lo={frame.f[0]!} hi={frame.f[frame.f.length - 1]!} markers={frame.markers} height={220} />
        <div style={{ fontSize: 12, color: 'var(--muted)' }}>{frame.calibrated ? `Calibrated (${frame.calibrated}).` : 'Not calibrated for this range: the NanoVNA\'s raw reading.'}{frame.z0 !== 50 ? ` Against ${frame.z0} Ω.` : ''}</div>
      </>}
    </div>
  );
}

function Settings({ profile, profs, antenna, act, saved }: { profile: Profile; profs: Profiles; antenna: Antenna; act: (fn: () => Promise<unknown>) => Promise<void>; saved: (p: Profile) => void }) {
  const [p, setP] = useState<Profile>(profile);
  const [markers, setMarkers] = useState(profile.markers.join(', '));
  const [tpl, setTpl] = useState('');
  const ham = profs.bands.filter((b) => /m$|cm$/.test(b));
  const toggle = (b: string) => setP({ ...p, bands: p.bands.includes(b) ? p.bands.filter((x) => x !== b) : ham.filter((x) => x === b || p.bands.includes(x)) });
  const save = () => act(async () => {
    const r = await vnaApi.saveProfile(antenna.id, { profile: { ...p, markers: markers.split(/[ ,;]+/).map(Number).filter((m) => m > 0) } });
    saved(r.profile);
  });
  return (
    <div className="soft" style={{ padding: '12px 14px', display: 'flex', flexDirection: 'column', gap: 12 }}>
      <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
        <label style={{ ...fld, flex: '1 1 160px' }}><span className="ss-label">Judged as</span>
          <select className="ss-input" value={p.kind} onChange={(e) => setP({ ...p, kind: e.target.value as Profile['kind'] })}>
            <option value="multiband">Multiband, tuner-fed</option><option value="resonant">Resonant</option><option value="broadband">Broadband (TV)</option></select></label>
        <label style={{ ...fld, flex: '1 1 130px' }}><span className="ss-label">Coax</span>
          <select className="ss-input" value={p.coax.type} onChange={(e) => setP({ ...p, coax: { ...p.coax, type: e.target.value, vf: profs.coax[e.target.value]?.vf ?? p.coax.vf } })}>
            {Object.entries(profs.coax).map(([k, c]) => <option key={k} value={k}>{c.label}</option>)}</select></label>
        <label style={{ ...fld, flex: '0 1 110px' }}><span className="ss-label">Coax length, ft</span>
          <input className="ss-input" inputMode="decimal" value={p.coax.lengthFt ?? ''} placeholder="from the echo" onChange={(e) => setP({ ...p, coax: { ...p.coax, lengthFt: e.target.value === '' ? null : Number(e.target.value) } })} /></label>
        <label style={{ ...fld, flex: '0 1 90px' }}><span className="ss-label">Velocity</span>
          <input className="ss-input" inputMode="decimal" value={p.coax.vf} onChange={(e) => setP({ ...p, coax: { ...p.coax, vf: Number(e.target.value) } })} /></label>
        <label style={{ ...fld, flex: '0 1 80px' }}><span className="ss-label">Z0, Ω</span>
          <input className="ss-input" inputMode="decimal" value={p.z0} onChange={(e) => setP({ ...p, z0: Number(e.target.value) })} /></label>
        <label style={{ ...fld, flex: '0 1 80px' }}><span className="ss-label">Reads</span>
          <input className="ss-input" inputMode="numeric" value={p.average} onChange={(e) => setP({ ...p, average: Number(e.target.value) })} /></label>
        <label style={{ ...fld, flex: '0 1 140px' }}><span className="ss-label">Usual place</span>
          <input className="ss-input" list="vna-places" value={p.location} onChange={(e) => setP({ ...p, location: e.target.value })} /></label>
        <label style={{ ...fld, flex: '1 1 140px' }}><span className="ss-label">Markers, MHz</span>
          <input className="ss-input" value={markers} onChange={(e) => setMarkers(e.target.value)} placeholder="146.52, 446" /></label>
      </div>
      <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
        <span className="ss-label">Bands (each gets its own zoomed sweep)</span>
        <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>{ham.map((b) => <button key={b} type="button" className={p.bands.includes(b) ? 'ss-tag ss-info' : 'ss-tag'} style={{ border: 0, cursor: 'pointer' }} onClick={() => toggle(b)} aria-pressed={p.bands.includes(b)}>{b}</button>)}</div>
      </div>
      <div style={{ fontSize: 12, color: 'var(--muted)' }}>Other sweeps: {p.sweeps.map((s) => `${s.name} (${s.start}-${s.stop} MHz, ${s.points} points)`).join(', ') || 'none'}{p.dtfSweep ? `; distance to fault from ${p.dtfSweep}` : ''}. A new or changed sweep needs a fresh calibration.</div>
      <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>
        <select className="ss-input" aria-label="Template" style={{ width: 'auto' }} value={tpl} onChange={(e) => setTpl(e.target.value)}><option value="">Start from a template...</option>{Object.entries(profs.templates).map(([k, l]) => <option key={k} value={k}>{l}</option>)}</select>
        <button className="ss-btn" disabled={!tpl} onClick={() => act(async () => { const r = await vnaApi.saveProfile(antenna.id, { template: tpl }); setP(r.profile); setMarkers(r.profile.markers.join(', ')); })}>Apply template</button>
        <div style={{ flex: 1 }} />
        <button className="ss-btn ss-btn-primary" onClick={save}>Save</button>
      </div>
    </div>
  );
}

function bandCell(b: BandRow, kind: string) {
  if (kind === 'multiband') return b.tuner;
  if (kind === 'broadband') return `median ${fmtSwr(b.swrMedian)}; under 2:1 across ${b.pctLe2.toFixed(0)}%`;
  const parts: string[] = [];
  if (b.dip) {
    const pct = 100 * (b.dip.f / ((b.lo + b.hi) / 2) - 1);
    parts.push(`resonance ${fmtMhz(b.dip.f)} MHz${Math.abs(pct) >= 1 && b.swrWorst > 2 ? ` (${Math.abs(pct).toFixed(1)}% ${pct < 0 ? 'low: shorten' : 'high: lengthen'})` : ''}`);
  }
  parts.push(b.bw2 ? `2:1 from ${fmtMhz(b.bw2[0])} to ${fmtMhz(b.bw2[1])}` : 'never 2:1 in the band');
  return parts.join('; ');
}

function ScanView({ an }: { an: Analysis }) {
  const kind = an.profile.kind;
  const bandMap = useMemo(() => Object.fromEntries(an.bands.map((b) => [b.band, b])), [an]);
  const overlay = (name: string) => an.overlays.filter((o) => o.name === name).map((o) => ({ f: o.f, swr: o.swr, role: o.role }));
  const zooms = an.sweeps.filter((s) => s.bands.length);
  const wide = an.sweeps.filter((s) => !s.bands.length);
  const shownBands = an.bands.map((b) => ({ name: b.band, lo: b.lo, hi: b.hi }));
  const roles = ['now', ...new Set(an.overlays.map((o) => o.role))];
  const anyAnt = an.bands.some((b) => b.atAntenna);
  const smithSweeps = (zooms.length ? zooms : wide.slice(0, 1));
  const findings = an.comparisons.flatMap((c) => c.findings.filter((f) => f.level !== 'ok').map((f) => ({ ...f, role: c.role })));
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
        <span style={{ fontSize: 14, fontWeight: 600 }}>{when(an.scan.taken)}</span>
        <span className="ss-tag">at the {an.scan.location}</span>
        <span style={{ fontSize: 12, color: 'var(--muted)' }}>{an.scan.sourceLabel}{an.scan.note ? ` · ${an.scan.note}` : ''}</span>
        <div style={{ flex: 1 }} />
        {an.verdict ? <span className={LEVEL[an.verdict]![0]}>{LEVEL[an.verdict]![1]} against earlier scans</span> : <span className="ss-tag">First scan from the {an.scan.location}: the baseline</span>}
        <a className="ss-btn" style={{ height: 26, fontSize: 12 }} href={`/api/vna/scans/${an.scan.id}.s1p`} download={`${an.scan.antenna}-${an.scan.taken.slice(0, 10)}.s1p`}>.s1p</a>
      </div>
      <div style={{ display: 'flex', gap: 14, flexWrap: 'wrap', fontSize: 12, color: 'var(--ink-2)' }}>
        {roles.map((r) => <span key={r} style={{ display: 'flex', alignItems: 'center', gap: 6 }}><span style={{ width: 16, borderTop: `2px ${ROLE[r]!.dash ? 'dashed' : 'solid'} ${ROLE[r]!.color}` }} />{ROLE[r]!.label}{r !== 'now' ? ` ${when(an.comparisons.find((c) => c.role === r)!.scan.taken)}` : ''}</span>)}
      </div>
      {findings.length > 0 && (
        <div className="soft" style={{ padding: '8px 12px', display: 'flex', flexDirection: 'column', gap: 4, fontSize: 13 }}>
          {findings.map((f, i) => <div key={i}><span className={LEVEL[f.level]![0]} style={{ marginRight: 6 }}>{LEVEL[f.level]![1]}</span>{f.item}: {f.before} → {f.now} ({f.change ? `${f.change}, ` : ''}against the {f.role}){f.hint ? `. ${f.hint}` : ''}</div>)}
        </div>
      )}

      {an.bands.length > 0 && (
        <div style={{ overflowX: 'auto' }}>
          <table className="ss-table" style={{ width: '100%', borderCollapse: 'collapse', fontSize: 13 }}>
            <thead><tr><th>Band</th><th>SWR low / mid / high</th><th>Best</th>{anyAnt && <th title="At the band centre, at the far end of the coax">At the coax's far end</th>}{anyAnt && <th title="Share of the power leaving the radio (or tuner) that reaches the far end of the coax; tuner, ladder line and choke losses are not in it">Reaches the far end</th>}<th>{kind === 'multiband' ? 'Tuner' : 'Notes'}</th></tr></thead>
            <tbody>{an.bands.map((b) => (
              <tr key={b.band} style={{ borderTop: '1px solid var(--line)' }}>
                <td style={{ padding: '6px 12px', fontWeight: 600 }}>{b.band}</td>
                <td style={{ padding: '6px 12px', fontFamily: 'ui-monospace,monospace' }}>{fmtSwr(b.swrLo)} / {fmtSwr(b.swrMid)} / {fmtSwr(b.swrHi)}</td>
                <td style={{ padding: '6px 12px', fontFamily: 'ui-monospace,monospace' }} title={zText(b.zBest)}>{fmtSwr(b.swrBest)} @ {fmtMhz(b.fBest)}</td>
                {anyAnt && <td style={{ padding: '6px 12px', fontFamily: 'ui-monospace,monospace' }}>{b.atAntenna ? (b.atAntenna.uncertain ? <span title="Through this much coax loss, or with this big a mismatch, the figure cannot be worked out from the shack">not measurable here</span> : b.atAntenna.swrRange ? <span title={`The far end's own reflection, picked out by its distance, over ${fmtMhz(b.atAntenna.gated!.lo / 1e6)} to ${fmtMhz(b.atAntenna.gated!.hi / 1e6)} MHz; the range is the coax losing 20 % less to 20 % more than its datasheet`}>{rangeSwr(b.atAntenna.swrRange)}</span> : fmtSwr(b.atAntenna.swrAntenna)) : ''}</td>}
                {anyAnt && <td style={{ padding: '6px 12px', fontFamily: 'ui-monospace,monospace' }}>{b.atAntenna ? (b.atAntenna.uncertain ? '' : b.atAntenna.reachRange ? `${b.atAntenna.reachRange[0].toFixed(0)} to ${b.atAntenna.reachRange[1].toFixed(0)}%` : `${b.atAntenna.reachPct.toFixed(0)}%`) : ''}</td>}
                <td style={{ padding: '6px 12px', color: 'var(--ink-2)' }}>{bandCell(b, kind)}</td>
              </tr>
            ))}</tbody>
          </table>
          {anyAnt && (() => { const a = an.bands.find((b) => b.atAntenna)!.atAntenna!; return (
            <div style={{ fontSize: 12, color: 'var(--muted)', padding: '6px 12px' }}>
              Through {a.lengthFt.toFixed(0)} ft of {an.profile.coax.type}{a.lengthFrom === 'echo' ? ' (length from the far-end echo)' : ''}, at each band's centre, with typical datasheet loss. {an.scan.location === 'shack' ? "Worked back from the shack. Where the sweep can pick the far end's own reflection out by its distance (VHF and up), that alone is used and the range covers the coax losing 20 % less to 20 % more than its datasheet. Otherwise every reflection on the line counts as the far end's, and where the coax loses more than 2 dB each way or the mismatch is big the figure is not shown: a scan at the junction or feedpoint measures it directly." : 'Measured at the antenna end of the coax.'}{kind === 'multiband' ? " The tuner's own loss comes on top." : ''}
            </div>); })()}
        </div>
      )}
      {(an.spikes?.length ?? 0) > 0 && <div style={{ fontSize: 12, color: 'var(--muted)' }}>{an.spikes!.length === 1 ? 'One point jumps' : `${an.spikes!.length} points jump`} away from both neighbours, the analyser's own spurs ({an.spikes!.slice(0, 4).map((x) => `${fmtMhz(x.f)} MHz`).join(', ')}{an.spikes!.length > 4 ? ', ...' : ''}): left out of the band figures.</div>}
      {an.markers.length > 0 && <div style={{ fontSize: 13, display: 'flex', gap: 16, flexWrap: 'wrap' }}>{an.markers.map((m) => <span key={m.f}><b>{fmtMhz(m.f)} MHz</b>: SWR {fmtSwr(m.swr)}, return loss {m.rl.toFixed(1)} dB{m.z ? `, ${zText(m.z)}` : ''}</span>)}</div>}

      {zooms.length === 0 && wide.map((s) => <SwrPlot key={s.name} title={`${s.name} · ${fmtMhz(s.start)} to ${fmtMhz(s.stop)} MHz`} curves={[{ f: s.f, swr: s.swr, role: 'now' }, ...overlay(s.name)]} lo={s.start} hi={s.stop} bands={shownBands} height={200} />)}
      {zooms.length > 0 && (
        <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fill, minmax(240px, 1fr))', gap: 14 }}>
          {zooms.map((s) => { const b = bandMap[s.bands[0]!]; return <SwrPlot key={s.name} title={b ? `${b.band} · ${kind === 'multiband' ? `SWR ${fmtSwr(b.swrBest)}-${fmtSwr(b.swrWorst)}` : `best ${fmtSwr(b.swrBest)} @ ${fmtMhz(b.fBest)}`}` : s.name} curves={[{ f: s.f, swr: s.swr, role: 'now' }, ...overlay(s.name)]} lo={s.start} hi={s.stop} bands={b ? [{ name: '', lo: b.lo, hi: b.hi }] : []} height={150} />; })}
        </div>
      )}
      <details>
      <summary style={{ cursor: 'pointer', fontSize: 13, fontWeight: 600 }}>{[zooms.length > 0 && wide.length > 0 ? 'Full sweep' : '', smithSweeps.some((s) => s.smith) ? 'Smith chart' : '', an.dtf ? 'distance to fault' : ''].filter(Boolean).join(', ') || 'More'}</summary>
      <div style={{ marginTop: 10 }}>{zooms.length > 0 && wide.map((s) => <SwrPlot key={s.name} title={`${s.name} · ${fmtMhz(s.start)} to ${fmtMhz(s.stop)} MHz`} curves={[{ f: s.f, swr: s.swr, role: 'now' }, ...overlay(s.name)]} lo={s.start} hi={s.stop} bands={shownBands} height={200} />)}</div>
      <div style={{ display: 'flex', gap: 18, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        {smithSweeps.some((s) => s.smith) && (
          <div style={{ flex: '0 1 300px', minWidth: 220 }}>
            <div style={{ fontSize: 12, fontWeight: 600, marginBottom: 4 }}>Impedance (Smith chart, {an.profile.z0} Ω at the centre)</div>
            <Smith curves={smithSweeps.filter((s) => s.smith).map((s) => ({ role: 'now', pts: s.smith! }))} dots={an.bands.filter((b) => b.zBest).map((b) => ({ label: b.band, g: gammaOf(b.zBest!, an.profile.z0) }))} />
          </div>
        )}
        {an.dtf && (
          <div style={{ flex: '1 1 340px', minWidth: 260 }}>
            <div style={{ fontSize: 12, fontWeight: 600, marginBottom: 4 }}>Distance to fault · each bump is a reflection: connector, joint, damage, the antenna</div>
            <Dtf dtf={an.dtf} />
            <div style={{ fontSize: 12, color: 'var(--muted)' }}>Velocity factor {an.dtf.vf}, resolution about {an.dtf.resFt.toFixed(1)} ft.{an.dtf.farEndFt ? ` The far end shows at ${an.dtf.farEndFt.toFixed(1)} ft.` : ''}</div>
          </div>
        )}
      </div>
      </details>
    </div>
  );
}

function History({ scans, sel, pick, act, reload }: { scans: ScanItem[]; sel: number | null; pick: (id: number) => void; act: (fn: () => Promise<unknown>) => Promise<void>; reload: () => void }) {
  const confirm = useConfirm();
  const remove = async (s: ScanItem) => {
    if (await confirm({ title: 'Delete this scan?', body: `${when(s.taken)}, at the ${s.location}${s.baseline ? '. It is the baseline the others are compared with' : ''}. This cannot be undone.`, action: 'Delete', danger: true })) await act(async () => { await vnaApi.removeScan(s.id); reload(); });
  };
  const [all, setAll] = useState(false);
  const list = [...scans].reverse();
  return (
    <div style={{ display: 'flex', flexDirection: 'column' }}>
      <span className="ss-label" style={{ padding: '4px 0 6px' }}>All scans</span>
      {(all ? list : list.slice(0, 5)).map((s) => (
        <div key={s.id} style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap', minHeight: 34, borderTop: '1px solid var(--line)', fontSize: 12, background: s.id === sel ? 'var(--accent-soft)' : undefined, padding: '0 6px' }}>
          <button type="button" className="linkbtn" aria-current={s.id === sel ? 'true' : undefined} onClick={() => pick(s.id)} style={{ fontWeight: 600, width: 150, color: 'var(--ink)', textAlign: 'left', flex: 'none' }}>{when(s.taken)}</button>
          <span className="ss-tag" style={{ height: 20 }}>{s.location}</span>
          {s.baseline && <span className="ss-tag ss-info" style={{ height: 20 }}>baseline</span>}
          {s.cal !== 'fresh' && <span className="ss-tag ss-warn" title={s.calTaken ? `Calibrated ${when(s.calTaken)}` : undefined} style={{ height: 20 }}>{s.cal === 'old' ? 'old calibration' : 'calibration unknown'}</span>}
          <span style={{ flex: '1 1 180px', minWidth: 'min(180px, 100%)', color: 'var(--muted)' }}>{s.note}</span>
          {!s.baseline && <button className="ss-btn" style={{ height: 24, padding: '0 8px', fontSize: 12 }} onClick={() => act(async () => { await vnaApi.setBaseline(s.id); reload(); })}>Make baseline</button>}
          <button className="ss-btn" style={{ height: 24, padding: '0 8px', fontSize: 12 }} aria-label={`Delete the scan of ${when(s.taken)}`} onClick={() => void remove(s)}>Delete</button>
        </div>
      ))}
      {list.length > 5 && <button type="button" className="linkbtn" style={{ alignSelf: 'flex-start', padding: '8px 6px', fontSize: 12 }} onClick={() => setAll(!all)}>{all ? 'Show fewer' : `Show all ${list.length}`}</button>}
    </div>
  );
}
