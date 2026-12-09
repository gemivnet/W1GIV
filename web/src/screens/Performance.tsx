// Station Performance: is the station getting better? Everything here is collected by the server around the clock
// (src/features/perf.ts). The owner's rule: judge against similar stations at the same moment, never across days,
// since propagation changes. So the headline numbers are "you minus your neighbours" (stations in the same grid
// square, heard by the same receivers in the same minutes); raw figures are context only.
import { useMemo, useState, type FormEvent } from 'react';
import { useLoad } from '../api';
import { PageHeader, Loading, Failed } from '../components/ui';
import { useToasts } from '../components/Toasts';
import { rigsApi } from '../api/rigs';
import { perfApi, pctOf, sdb, verdict, type Bench, type Compare, type Day, type Score, type Scorecard, type Shift, type Variant, type VariantIn } from '../api/perf';

const AHEAD = '#1764C4', BEHIND = '#C2410C', MID = '#C7CBD1';
const A_COL = '#8A93A0', B_COL = '#1764C4';
const tile = { background: '#F5F5F7', borderRadius: 10, padding: '10px 12px' } as const;
const fmtDay = (iso: string) => new Date(iso).toLocaleString('en-US', { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
const dayStr = (ms: number) => new Date(ms).toLocaleDateString('en-CA');

/** Period choices: every variant, then days and weeks (station-local, as the browser is). */
function periodOptions(variants: Variant[]) {
  const now = Date.now();
  const iso = (ms: number) => new Date(ms).toISOString();
  const midnight = new Date(); midnight.setHours(0, 0, 0, 0);
  const m = midnight.getTime();
  return [
    ...variants.map((v) => ({ value: `v:${v.id}`, label: `${v.current ? 'Now: ' : ''}${v.name} (from ${new Date(v.effective).toLocaleDateString('en-US', { month: 'short', day: 'numeric' })})` })),
    { value: `d:${dayStr(now)}`, label: 'Today' },
    { value: `d:${dayStr(m - 3600_000)}`, label: 'Yesterday' },
    { value: `r:${iso(now - 7 * 86400_000)},${iso(now)}`, label: 'Last 7 days' },
    { value: `r:${iso(now - 14 * 86400_000)},${iso(now - 7 * 86400_000)}`, label: 'The 7 days before' },
    { value: 'pick', label: 'Pick a day…' },
  ];
}

function PeriodPick({ label, value, onChange, variants }: { label: string; value: string; onChange: (v: string) => void; variants: Variant[] }) {
  const opts = periodOptions(variants);
  const picking = value.startsWith('d:') && !opts.some((o) => o.value === value);
  return (
    <label style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 220, flex: '1 1 220px' }}>
      <span className="lbl">{label}</span>
      <div style={{ display: 'flex', gap: 6 }}>
        <select className="inp" value={picking ? 'pick' : value} onChange={(e) => onChange(e.target.value === 'pick' ? `d:${dayStr(Date.now() - 86400_000)}` : e.target.value)} style={{ flex: 1 }}>
          {opts.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
        </select>
        {picking && <input className="inp" type="date" value={value.slice(2)} onChange={(e) => e.target.value && onChange(`d:${e.target.value}`)} />}
      </div>
    </label>
  );
}

function VerdictLine({ s, unit }: { s: Shift; unit?: string }) {
  const v = verdict(s, unit);
  const c = v.tone === 'good' ? AHEAD : v.tone === 'bad' ? BEHIND : 'var(--muted)';
  return <div style={{ fontSize: 13, fontWeight: 600, color: c }}>{v.tone === 'good' ? '▲ ' : v.tone === 'bad' ? '▼ ' : ''}{v.text}</div>;
}

/** One headline: A's and B's standing against the neighbours and the change. */
function BenchTile({ title, how, a, b, change, reachChange, reachWord }: { title: string; how: string; a: Bench; b: Bench; change: Shift; reachChange?: Shift; reachWord?: string }) {
  const none = !a.pairs && !b.pairs;
  return (
    <div style={{ ...tile, display: 'flex', flexDirection: 'column', gap: 6, flex: '1 1 260px' }}>
      <div style={{ fontWeight: 600 }}>{title}</div>
      <div style={{ fontSize: 12, color: 'var(--muted)' }}>{how}</div>
      {none ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>No neighbour data in these periods yet.</div> : (
        <>
          <div style={{ display: 'grid', gridTemplateColumns: 'auto 1fr auto', gap: '2px 10px', fontSize: 13, alignItems: 'baseline' }}>
            <span style={{ color: A_COL, fontWeight: 600 }}>A</span><span className="m" style={{ fontSize: 18 }}>{sdb(a.advantage)}{a.advantage !== null && <span style={{ fontSize: 13, color: 'var(--muted)' }}> ({pctOf(a.advantage)}%)</span>}</span><span style={{ fontSize: 11, color: 'var(--muted)' }}>{a.pairs} pairs · {a.neighbours} neighbours</span>
            <span style={{ color: B_COL, fontWeight: 600 }}>B</span><span className="m" style={{ fontSize: 18 }}>{sdb(b.advantage)}{b.advantage !== null && <span style={{ fontSize: 13, color: 'var(--muted)' }}> ({pctOf(b.advantage)}%)</span>}</span><span style={{ fontSize: 11, color: 'var(--muted)' }}>{b.pairs} pairs · {b.neighbours} neighbours</span>
          </div>
          <VerdictLine s={change} />
          {reachChange && (a.reach !== null || b.reach !== null) && (
            <div style={{ fontSize: 12 }}>{reachWord}: A {a.reach === null ? '–' : `${a.reach}×`}, B {b.reach === null ? '–' : `${b.reach}×`} the typical neighbour <VerdictLine s={reachChange} unit="×" /></div>
          )}
        </>
      )}
    </div>
  );
}

/** Advantage by direction, A and B side by side, diverging from zero (ahead right, behind left). */
function SectorChart({ a, b }: { a: Bench; b: Bench }) {
  const [hover, setHover] = useState<string | null>(null);
  const rows = a.sectors.map((s, i) => ({ sector: s.sector, a: s, b: b.sectors[i]! }));
  if (!rows.some((r) => r.a.pairs || r.b.pairs)) return null;
  const max = Math.max(3, ...rows.flatMap((r) => [Math.abs(r.a.advantage ?? 0), Math.abs(r.b.advantage ?? 0)]));
  const W = 360, mid = 180, rowH = 26, half = 130;
  const bar = (v: number | null, y: number, col: string, key: string, n: number) => {
    if (v === null) return <text key={key} x={mid + 4} y={y + 8} fontSize={9} fill="#8A93A0">no pairs</text>;
    const w = Math.max(2, (Math.abs(v) / max) * half);
    const x = v >= 0 ? mid + 1 : mid - 1 - w;
    return (
      <g key={key}>
        <rect x={x} y={y} width={w} height={9} rx={2} fill={col} onMouseEnter={() => setHover(`${key}: ${sdb(v)} over ${n} pairs`)} onMouseLeave={() => setHover(null)} />
        <text x={v >= 0 ? x + w + 4 : x - 4} y={y + 8} fontSize={9} textAnchor={v >= 0 ? 'start' : 'end'} fill="#3A3F47" style={{ fontFamily: 'var(--mono, monospace)' }}>{sdb(v, '')}</text>
      </g>
    );
  };
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
      <div style={{ fontSize: 12, fontWeight: 600 }}>Transmit, by direction to the receiver (dB against the neighbours)</div>
      <svg viewBox={`0 0 ${W} ${rows.length * rowH + 18}`} style={{ width: '100%', maxWidth: 480 }} role="img" aria-label="Advantage over the neighbours by compass direction, periods A and B">
        <line x1={mid} x2={mid} y1={0} y2={rows.length * rowH} stroke={MID} />
        <text x={mid - 6} y={rows.length * rowH + 13} fontSize={9} textAnchor="end" fill={BEHIND}>◀ behind</text>
        <text x={mid + 6} y={rows.length * rowH + 13} fontSize={9} fill={AHEAD}>ahead ▶</text>
        {rows.map((r, i) => (
          <g key={r.sector}>
            <text x={4} y={i * rowH + 14} fontSize={11} fontWeight={600} fill="#3A3F47">{r.sector}</text>
            {bar(r.a.advantage, i * rowH + 2, A_COL, `A ${r.sector}`, r.a.pairs)}
            {bar(r.b.advantage, i * rowH + 13, B_COL, `B ${r.sector}`, r.b.pairs)}
          </g>
        ))}
      </svg>
      <div style={{ display: 'flex', gap: 12, fontSize: 11, color: 'var(--muted)' }}>
        <span><span style={{ display: 'inline-block', width: 10, height: 10, borderRadius: 2, background: A_COL, marginRight: 4 }} />A</span>
        <span><span style={{ display: 'inline-block', width: 10, height: 10, borderRadius: 2, background: B_COL, marginRight: 4 }} />B</span>
        <span>{hover ?? 'Hover a bar for its pairs.'}</span>
      </div>
    </div>
  );
}

function ContextTable({ c, band }: { c: Compare; band: Compare['bands'][number] }) {
  const { a, b } = band;
  const n = (x: number | null | undefined, u = '') => (x === null || x === undefined ? '–' : `${x.toLocaleString('en-US')}${u}`);
  const rows: [string, string, string][] = [
    ['Transmit time', n(a.tx.minutes, ' min'), n(b.tx.minutes, ' min')],
    ['Power set (median)', n(a.tx.watts, ' W'), n(b.tx.watts, ' W')],
    ['SWR on air (median / peak)', a.tx.swr === null ? '–' : `${a.tx.swr} / ${a.tx.swrPeak}`, b.tx.swr === null ? '–' : `${b.tx.swr} / ${b.tx.swrPeak}`],
    ['ALC (median)', n(a.tx.alc), n(b.tx.alc)],
    ['Heard you (PSK Reporter)', `${a.psk.stations} stations`, `${b.psk.stations} stations`],
    ['  per active 10 min', n(a.psk.perActive10min), n(b.psk.perActive10min)],
    ['  median SNR, as if 100 W', sdb(a.psk.medianSnr100W), sdb(b.psk.medianSnr100W)],
    ['  farthest', a.psk.farthest ? `${a.psk.farthest.call} ${n(a.psk.farthest.km, ' km')}` : '–', b.psk.farthest ? `${b.psk.farthest.call} ${n(b.psk.farthest.km, ' km')}` : '–'],
    ['Heard you (WSPR / RBN)', `${a.wspr.stations} / ${a.rbn.stations}`, `${b.wspr.stations} / ${b.rbn.stations}`],
    ['You heard (WSJT-X)', `${a.rx.stations} stations`, `${b.rx.stations} stations`],
    ['  per active 10 min', n(a.rx.perActive10min), n(b.rx.perActive10min)],
    ['  median SNR', sdb(a.rx.medianSnr), sdb(b.rx.medianSnr)],
    ['QSOs', n(a.qsos), n(b.qsos)],
    ['Solar flux / K max', `${n(c.a.solar.sfi)} / ${n(c.a.solar.kMax)}`, `${n(c.b.solar.sfi)} / ${n(c.b.solar.kMax)}`],
  ];
  return (
    <details>
      <summary style={{ cursor: 'pointer', fontSize: 13, fontWeight: 600 }}>Raw numbers (context only: they move with propagation)</summary>
      <div style={{ fontSize: 12, color: 'var(--muted)', margin: '6px 0' }}>
        {band.sameHours === null ? '' : `${band.sameHours}% of the active time falls in the same hours of the UTC day in both periods. `}
        Compare raw figures only when the hours, power and conditions match; the neighbour figures above already allow for them.
      </div>
      <table style={{ fontSize: 12, borderCollapse: 'collapse', width: '100%', maxWidth: 620 }}>
        <thead><tr><th style={{ textAlign: 'left' }} /><th className="lbl" style={{ textAlign: 'right', color: A_COL }}>A</th><th className="lbl" style={{ textAlign: 'right', color: B_COL }}>B</th></tr></thead>
        <tbody>{rows.map(([k, x, y]) => <tr key={k} style={{ borderTop: '1px solid var(--line2)' }}><td style={{ padding: '4px 0', whiteSpace: 'pre' }}>{k}</td><td className="m" style={{ textAlign: 'right' }}>{x}</td><td className="m" style={{ textAlign: 'right' }}>{y}</td></tr>)}</tbody>
      </table>
    </details>
  );
}

function CompareCard({ variants }: { variants: Variant[] }) {
  const cur = variants.find((v) => v.current), prev = cur ? variants.find((v) => v.until === cur.effective) : undefined;
  const opts = periodOptions(variants);
  // two variants: the one before against the one in use; otherwise yesterday against today (never overlapping)
  const [a, setA] = useState(prev && cur ? `v:${prev.id}` : opts.find((o) => o.label === 'Yesterday')!.value);
  const [b, setB] = useState(prev && cur ? `v:${cur.id}` : opts.find((o) => o.label === 'Today')!.value);
  const res = useLoad(() => perfApi.compare(a, b), [a, b]);
  return (
    <section className="card" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 12 }}>
      <h2>Compare</h2>
      <div style={{ fontSize: 13, color: 'var(--muted)' }}>
        Each figure is you minus your neighbours: stations in your grid square, heard by the same receivers within the same few minutes, so the band's mood cancels out. Your SNR is taken as if sent at 100 W. Positive means you were stronger.
      </div>
      <div style={{ display: 'flex', gap: 12, flexWrap: 'wrap' }}>
        <PeriodPick label="A (before)" value={a} onChange={setA} variants={variants} />
        <PeriodPick label="B (after)" value={b} onChange={setB} variants={variants} />
      </div>
      {res.error ? <Failed error={res.error} retry={res.reload} /> : !res.data ? <Loading /> : res.data.bands.length === 0 ? (
        <div style={{ fontSize: 13, color: 'var(--muted)' }}>No activity recorded in these periods.</div>
      ) : res.data.bands.map((bd) => {
        const any = [bd.a.bench, bd.b.bench].some((x) => x.tx.pairs || x.rx.pairs || x.wspr.pairs);
        return (
        <div key={bd.band} style={{ borderTop: '1px solid var(--line2)', paddingTop: 12, display: 'flex', flexDirection: 'column', gap: 10 }}>
          <div style={{ display: 'flex', alignItems: 'baseline', gap: 10, flexWrap: 'wrap' }}>
            <span style={{ fontWeight: 700, fontSize: 15 }}>{bd.band.toLowerCase()}</span>
            {!any && <span style={{ fontSize: 13, color: 'var(--muted)' }}>No neighbour comparisons in these periods yet.</span>}
          </div>
          {any && <>
          <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
            <BenchTile title="Transmit (PSK Reporter)" how="Same receiver, within 5 minutes" a={bd.a.bench.tx} b={bd.b.bench.tx} change={bd.change.tx} reachChange={bd.change.txReach} reachWord="Receivers reached" />
            <BenchTile title="Receive (WSJT-X)" how="Same sender, same period, a neighbour's receiver" a={bd.a.bench.rx} b={bd.b.bench.rx} change={bd.change.rx} reachChange={bd.change.rxReach} reachWord="Stations decoded" />
            <BenchTile title="WSPR (exact)" how="Same receiver, same 2-minute slot, both powers known" a={bd.a.bench.wspr} b={bd.b.bench.wspr} change={bd.change.wspr} />
          </div>
          <SectorChart a={bd.a.bench.tx} b={bd.b.bench.tx} />
          </>}
          <ContextTable c={res.data!} band={bd} />
        </div>
        );
      })}
    </section>
  );
}

// ── Scorecard: how good the station is next to its neighbours, in one or two numbers ─────────────────────────

const MIN_PAIRS = 3;
const tone = (db: number | null, n: number) => (db === null || n < MIN_PAIRS ? 'var(--muted)' : db >= 0.5 ? AHEAD : db <= -0.5 ? BEHIND : 'var(--ink)');
const shade = (db: number | null, n: number) => {
  if (db === null || n < MIN_PAIRS) return '#EEF0F3';
  const a = 0.15 + 0.7 * Math.min(Math.abs(db) / 6, 1);
  return db >= 0 ? `rgba(23, 100, 196, ${a.toFixed(2)})` : `rgba(194, 65, 12, ${a.toFixed(2)})`;
};

function ScoreTile({ title, s, how, extra }: { title: string; s: Score; how: string; extra?: string }) {
  const ok = s.pct !== null && s.pairs >= MIN_PAIRS;
  return (
    <div style={{ ...tile, flex: '1 1 240px', display: 'flex', flexDirection: 'column', gap: 4 }}>
      <div style={{ fontWeight: 600 }}>{title}</div>
      {!ok ? <div style={{ fontSize: 13, color: 'var(--muted)', padding: '10px 0' }}>{s.pairs ? `Only ${s.pairs} comparison${s.pairs === 1 ? '' : 's'} so far, not enough to score.` : 'No neighbour comparisons in this period yet.'}</div> : <>
        <div style={{ display: 'flex', alignItems: 'baseline', gap: 10 }}>
          <span className="m" style={{ fontSize: 40, fontWeight: 700, lineHeight: 1.1, color: tone(s.db, s.pairs) }}>{s.pct}%</span>
          <span className="m" style={{ fontSize: 15, color: 'var(--ink2)' }}>{sdb(s.db)}</span>
        </div>
        <div style={{ fontSize: 13 }}>{s.pct! >= 105 ? 'Stronger than' : s.pct! <= 95 ? 'Weaker than' : 'Even with'} your neighbours{s.pctLo !== null && s.pctHi !== null ? ` (95% range ${s.pctLo} to ${s.pctHi}%)` : ''}</div>
        {extra && <div style={{ fontSize: 13 }}>{extra}</div>}
        <div style={{ fontSize: 11, color: 'var(--muted)' }}>{how} · {s.pairs} comparisons · {s.neighbours} neighbours{s.receivers ? ` · ${s.receivers} receivers` : ''}</div>
      </>}
    </div>
  );
}

/** Eight compass wedges, each your standing against the neighbours toward that direction. */
function Rose({ sc, side }: { sc: Scorecard; side: 'tx' | 'rx' }) {
  const R = 100, C = 110;
  const pt = (deg: number, r: number) => [C + r * Math.sin((deg * Math.PI) / 180), C - r * Math.cos((deg * Math.PI) / 180)] as const;
  const label = sc.sectors.map((x) => `${x.sector} ${x[side].pairs >= MIN_PAIRS ? `${x[side].pct}%` : 'no data'}`).join(', ');
  return (
    <svg viewBox="0 0 220 220" width="220" height="220" role="img" aria-label={`${side === 'tx' ? 'Transmit' : 'Receive'} by direction: ${label}`} style={{ flexShrink: 0 }}>
      {sc.sectors.map((x, i) => {
        const v = x[side], mid = i * 45;
        const [x1, y1] = pt(mid - 22.5, R), [x2, y2] = pt(mid + 22.5, R), [tx, ty] = pt(mid, R * 0.64), [lx, ly] = pt(mid, R * 0.64 + 15);
        const ok = v.pairs >= MIN_PAIRS && v.pct !== null;
        return (
          <g key={x.sector}>
            <title>{`${x.sector}: ${ok ? `${v.pct}% (${sdb(v.db)}), ${v.pairs} comparisons` : `${v.pairs} comparisons, not enough`}`}</title>
            <path d={`M${C},${C} L${x1},${y1} A${R},${R} 0 0 1 ${x2},${y2} Z`} fill={shade(v.db, v.pairs)} stroke="#fff" strokeWidth="2" />
            <text x={tx} y={ty} textAnchor="middle" dominantBaseline="middle" fontSize="13" fontWeight="700" fill="#1D1D1F">{ok ? `${v.pct}%` : '–'}</text>
            <text x={lx} y={ly} textAnchor="middle" dominantBaseline="middle" fontSize="10" fill="#4A4F57">{x.sector}</text>
          </g>
        );
      })}
      <circle cx={C} cy={C} r="3" fill="#1D1D1F" />
    </svg>
  );
}

function ScoreCard({ variants }: { variants: Variant[] }) {
  const cur = variants.find((v) => v.current);
  const [p, setP] = useState(cur ? `v:${cur.id}` : periodOptions(variants).find((o) => o.label === 'Last 7 days')!.value);
  const [band, setBand] = useState('');
  const [side, setSide] = useState<'tx' | 'rx'>('tx');
  const all = useLoad(() => perfApi.score(p), [p]);
  const one = useLoad(() => (band ? perfApi.score(p, band) : Promise.resolve(null)), [p, band]);
  const sc = band ? one.data : all.data;
  const err = all.error ?? one.error;
  return (
    <section className="card" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 12 }}>
      <h2>Scorecard</h2>
      <div style={{ fontSize: 13, color: 'var(--muted)' }}>
        Your signal as a share of your neighbours' (stations in your grid square, same receivers or senders, same minutes). 100% is even, 50% is half their signal power (3 dB behind), 200% is twice (3 dB ahead). Transmit counts your power as 100 W on PSK Reporter; WSPR is exact.
      </div>
      <div style={{ display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'flex-end' }}>
        <PeriodPick label="Period" value={p} onChange={setP} variants={variants} />
        <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
          <span className="lbl">Band</span>
          <select className="inp" value={band} onChange={(e) => setBand(e.target.value)}>
            <option value="">All bands</option>
            {(all.data?.bands ?? []).map((b) => <option key={b.band} value={b.band}>{b.band.toLowerCase()}</option>)}
          </select>
        </label>
      </div>
      {err ? <Failed error={err} retry={() => { all.reload(); one.reload(); }} /> : !sc ? <Loading /> : <>
        <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
          <ScoreTile title="Transmit" s={sc.tx} how="PSK Reporter and WSPR"
            extra={sc.wspr.pct !== null && sc.wspr.pairs >= MIN_PAIRS ? `WSPR alone, where both powers are known: ${sc.wspr.pct}% (${sdb(sc.wspr.db)}).` : undefined} />
          <ScoreTile title="Receive" s={sc.rx} how="WSJT-X decodes" extra={sc.rx.decodes !== null ? `You decoded ${sc.rx.decodes}% as many stations as the typical neighbour receiver.` : undefined} />
        </div>
        {sc.previous && (
          <div style={{ ...tile, display: 'flex', flexDirection: 'column', gap: 4 }}>
            <div style={{ fontWeight: 600 }}>Against the setup before: {sc.previous.label}</div>
            <div style={{ display: 'grid', gridTemplateColumns: 'auto 1fr', gap: '2px 12px', alignItems: 'baseline', fontSize: 13 }}>
              <span>Transmit</span><VerdictLine s={sc.previous.tx} />
              <span>Receive</span><VerdictLine s={sc.previous.rx} />
              <span>Near</span><VerdictLine s={sc.previous.nearTx} />
              <span>Far</span><VerdictLine s={sc.previous.farTx} />
            </div>
            <div style={{ fontSize: 11, color: 'var(--muted)' }}>Better or worse only once the 95% range is clear of zero; until then it says no clear difference.</div>
          </div>
        )}
        <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'center' }}>
          <div style={{ display: 'flex', flexDirection: 'column', gap: 8, alignItems: 'center' }}>
            <div role="group" aria-label="Direction chart side" style={{ display: 'flex', gap: 4 }}>
              {(['tx', 'rx'] as const).map((k) => (
                <button key={k} type="button" className={side === k ? 'btn bp' : 'btn'} aria-pressed={side === k} onClick={() => setSide(k)}>{k === 'tx' ? 'Transmit' : 'Receive'}</button>
              ))}
            </div>
            <Rose sc={sc} side={side} />
          </div>
          <div style={{ flex: '1 1 260px', minWidth: 0 }}>
            <div style={{ fontSize: 13, color: 'var(--muted)', marginBottom: 6 }}>
              By direction from you ({side === 'tx' ? 'where the receivers are' : 'where the senders are'}). Blue is ahead of the neighbours, orange behind, gray not enough data. Useful when you care about one direction more than the total. Near paths go out at a high angle, far ones low: a higher antenna usually trades near for far.
            </div>
            <table className="tbl" style={{ width: '100%', fontSize: 13, marginBottom: 10 }}>
              <thead><tr><th>Distance</th><th style={{ textAlign: 'right' }}>Transmit</th><th style={{ textAlign: 'right' }}>Receive</th></tr></thead>
              <tbody>
                {sc.distance.map((d) => (
                  <tr key={d.key}>
                    <td>{d.label}</td>
                    {[d.tx, d.rx].map((v, i) => <td key={i} className="m" style={{ textAlign: 'right', color: tone(v.db, v.pairs) }}>{v.pct !== null && v.pairs >= MIN_PAIRS ? `${v.pct}% (${sdb(v.db)})` : v.pairs ? `${v.pairs} so far` : '–'}</td>)}
                  </tr>
                ))}
              </tbody>
            </table>
            {!band && sc.bands.length > 0 && (
              <table className="tbl" style={{ width: '100%', fontSize: 13 }}>
                <thead><tr><th>Band</th><th style={{ textAlign: 'right' }}>Transmit</th><th style={{ textAlign: 'right' }}>Receive</th></tr></thead>
                <tbody>
                  {sc.bands.map((b) => (
                    <tr key={b.band} className="click" onClick={() => setBand(b.band)} title={`Show ${b.band.toLowerCase()} only`}>
                      <td>{b.band.toLowerCase()}</td>
                      {[b.tx, b.rx].map((s, i) => (
                        <td key={i} className="m" style={{ textAlign: 'right', color: tone(s.db, s.pairs) }}>{s.pct !== null && s.pairs >= MIN_PAIRS ? `${s.pct}% (${sdb(s.db)})` : s.pairs ? `${s.pairs} so far` : '–'}</td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </div>
        </div>
      </>}
    </section>
  );
}

/** Day by day standing against the neighbours, with the variant changes marked. */
function TrendCard({ variants }: { variants: Variant[] }) {
  const [band, setBand] = useState('40M');
  const res = useLoad(() => perfApi.daily(band, 90), [band]);
  const [hover, setHover] = useState<Day | null>(null);
  const days = res.data?.days ?? [];
  const pts = days.filter((d) => d.vsTx !== null || d.vsRx !== null);
  const W = 640, H = 200, L = 36, R = 10, T = 10, B = 26;
  const vals = pts.flatMap((d) => [d.vsTx, d.vsRx]).filter((x): x is number => x !== null);
  const span = Math.max(4, ...vals.map(Math.abs));
  const t0 = days.length ? Date.parse(days[0]!.day) : 0, t1 = days.length ? Date.parse(days[days.length - 1]!.day) : 1;
  const x = (day: string) => L + ((Date.parse(day) - t0) / Math.max(1, t1 - t0)) * (W - L - R);
  const y = (v: number) => T + (1 - (v + span) / (2 * span)) * (H - T - B);
  const line = (k: 'vsTx' | 'vsRx') => pts.filter((d) => d[k] !== null).map((d, i) => `${i ? 'L' : 'M'}${x(d.day).toFixed(1)},${y(d[k]!).toFixed(1)}`).join('');
  const marks = useMemo(() => variants.filter((v) => days.length && Date.parse(v.effective) >= t0 && Date.parse(v.effective) <= t1 + 86400_000), [variants, days.length, t0, t1]);
  return (
    <section className="card" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <h2>Against the neighbours, day by day</h2><div style={{ flex: 1 }} />
        <select className="inp" value={band} onChange={(e) => setBand(e.target.value)} aria-label="Band" style={{ width: 'auto' }}>{['160M', '80M', '60M', '40M', '30M', '20M', '17M', '15M', '12M', '10M', '6M'].map((b) => <option key={b} value={b}>{b.toLowerCase()}</option>)}</select>
      </div>
      {res.error ? <Failed error={res.error} retry={res.reload} /> : !res.data ? <Loading /> : pts.length === 0 ? (
        <div style={{ fontSize: 13, color: 'var(--muted)' }}>No neighbour comparisons on {band.toLowerCase()} yet. They build up as you operate: PSK Reporter is asked about your neighbours every 20 minutes while you are on the air.</div>
      ) : (
        <>
          <svg viewBox={`0 0 ${W} ${H}`} style={{ width: '100%' }} role="img" aria-label={`Daily advantage over the neighbours on ${band}`}>
            {[-span, 0, span].map((v) => <g key={v}><line x1={L} x2={W - R} y1={y(v)} y2={y(v)} stroke={v === 0 ? MID : '#EEF0F3'} /><text x={L - 4} y={y(v) + 3} fontSize={9} textAnchor="end" fill="#8A93A0">{sdb(Math.round(v), '')}</text></g>)}
            {marks.map((v) => <g key={v.id}><line x1={x(dayStr(Date.parse(v.effective)))} x2={x(dayStr(Date.parse(v.effective)))} y1={T} y2={H - B} stroke="#8A93A0" strokeDasharray="3 3" /><text x={x(dayStr(Date.parse(v.effective))) + 3} y={T + 9} fontSize={9} fill="#6B7380">{v.name.slice(0, 28)}</text></g>)}
            <path d={line('vsTx')} fill="none" stroke={AHEAD} strokeWidth={2} />
            <path d={line('vsRx')} fill="none" stroke="#0F9D8A" strokeWidth={2} strokeDasharray="5 3" />
            {pts.map((d) => (
              <g key={d.day} onMouseEnter={() => setHover(d)} onMouseLeave={() => setHover(null)}>
                <rect x={x(d.day) - 8} y={T} width={16} height={H - T - B} fill="transparent" />
                {d.vsTx !== null && <circle cx={x(d.day)} cy={y(d.vsTx)} r={4} fill={AHEAD} stroke="#fff" strokeWidth={2} />}
                {d.vsRx !== null && <circle cx={x(d.day)} cy={y(d.vsRx)} r={4} fill="#0F9D8A" stroke="#fff" strokeWidth={2} />}
              </g>
            ))}
            {pts.map((d, i) => (i % Math.ceil(pts.length / 8) === 0 ? <text key={d.day} x={x(d.day)} y={H - 8} fontSize={9} textAnchor="middle" fill="#8A93A0">{d.day.slice(5)}</text> : null))}
          </svg>
          <div style={{ display: 'flex', gap: 14, fontSize: 12, flexWrap: 'wrap', alignItems: 'center' }}>
            <span><span style={{ display: 'inline-block', width: 14, height: 2, background: AHEAD, verticalAlign: 'middle', marginRight: 4 }} />Transmit</span>
            <span><span style={{ display: 'inline-block', width: 14, height: 2, background: '#0F9D8A', verticalAlign: 'middle', marginRight: 4 }} />Receive</span>
            <span style={{ color: 'var(--muted)' }}>{hover ? `${hover.day}: transmit ${sdb(hover.vsTx)}${hover.vsTx === null ? '' : ` = ${pctOf(hover.vsTx)}%`} (${hover.vsTxPairs} pairs), receive ${sdb(hover.vsRx)}${hover.vsRx === null ? '' : ` = ${pctOf(hover.vsRx)}%`} (${hover.vsRxPairs} pairs), ${hover.txMinutes} min on the air, ${hover.qsos} QSOs, SFI ${hover.sfi ?? '–'}` : 'Hover a day for its numbers. Dashed lines: variant changes.'}</span>
          </div>
          <details>
            <summary style={{ cursor: 'pointer', fontSize: 12 }}>Table</summary>
            <table style={{ fontSize: 12, borderCollapse: 'collapse', width: '100%' }}>
              <thead><tr>{['Day', 'TX vs nbrs', 'TX %', 'pairs', 'RX vs nbrs', 'RX %', 'pairs', 'TX min', 'W', 'SWR', 'heard by', 'QSOs', 'SFI', 'K'].map((h) => <th key={h} className="lbl" style={{ textAlign: 'right' }}>{h}</th>)}</tr></thead>
              <tbody>{days.map((d) => <tr key={d.day} style={{ borderTop: '1px solid var(--line2)' }}>{[d.day, sdb(d.vsTx), d.vsTx === null ? '–' : `${pctOf(d.vsTx)}%`, d.vsTxPairs, sdb(d.vsRx), d.vsRx === null ? '–' : `${pctOf(d.vsRx)}%`, d.vsRxPairs, d.txMinutes, d.watts ?? '–', d.swr ?? '–', d.heardBy, d.qsos, d.sfi ?? '–', d.kMax ?? '–'].map((v, i) => <td key={i} className="m" style={{ textAlign: 'right', padding: '3px 4px' }}>{v}</td>)}</tr>)}</tbody>
            </table>
          </details>
        </>
      )}
    </section>
  );
}

const emptyForm = (): VariantIn => ({ name: '', details: '', effective: new Date(Date.now() - new Date().getTimezoneOffset() * 60_000).toISOString().slice(0, 16), antennaId: null, bands: [], notes: '' });

function VariantsCard({ variants, reload }: { variants: Variant[]; reload: () => void }) {
  const toast = useToasts();
  const ants = useLoad(() => rigsApi.antennas(), []);
  const [form, setForm] = useState<VariantIn | null>(null);
  const [editing, setEditing] = useState<number | null>(null);
  const save = async (e: FormEvent) => {
    e.preventDefault();
    if (!form) return;
    const body = { ...form, effective: new Date(form.effective).toISOString() };
    try {
      if (editing) await perfApi.saveVariant(editing, body); else await perfApi.addVariant(body);
      toast.push(editing ? 'Variant saved.' : 'New variant: data from its effective date on counts toward it.');
      setForm(null); setEditing(null); reload();
    } catch (err) { toast.push((err as Error).message, 'bad'); }
  };
  const edit = (v: Variant) => {
    setEditing(v.id);
    setForm({ name: v.name, details: v.details, effective: new Date(Date.parse(v.effective) - new Date().getTimezoneOffset() * 60_000).toISOString().slice(0, 16), antennaId: v.antennaId, bands: v.bands, notes: v.notes });
  };
  const remove = async (v: Variant) => {
    if (!confirm(`Delete the variant "${v.name}"? The data stays; it then counts toward the variant before it.`)) return;
    await perfApi.deleteVariant(v.id); reload();
  };
  return (
    <section className="card" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
      {toast.view}
      <div style={{ display: 'flex', alignItems: 'center' }}><h2>Antenna variants</h2><div style={{ flex: 1 }} />
        {!form && <button className="btn" type="button" onClick={() => { setEditing(null); setForm(emptyForm()); }}>New variant</button>}
      </div>
      <div style={{ fontSize: 13, color: 'var(--muted)' }}>One entry per change to the antenna (height, shape, feed, a new antenna). Each runs from its effective date until the next; every measurement counts toward the one in effect at its time.</div>
      {form && (
        <form onSubmit={(e) => void save(e)} style={{ ...tile, display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(220px, 1fr))', gap: 10 }}>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4, gridColumn: '1 / -1' }}><span className="lbl">WHAT IT IS</span><input className="inp" required value={form.name} placeholder="G5RV Jr, flat top at 30 ft" onChange={(e) => setForm({ ...form, name: e.target.value })} /></label>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">EFFECTIVE FROM</span><input className="inp" type="datetime-local" required value={form.effective} onChange={(e) => setForm({ ...form, effective: e.target.value })} /></label>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">ANTENNA</span>
            <select className="inp" value={form.antennaId ?? ''} onChange={(e) => setForm({ ...form, antennaId: e.target.value ? Number(e.target.value) : null })}>
              <option value="">(not set)</option>{(ants.data ?? []).map((a) => <option key={a.id} value={a.id}>{a.name}</option>)}
            </select></label>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">BANDS (EMPTY = ALL)</span><input className="inp" value={form.bands.join(', ')} placeholder="40m, 20m" onChange={(e) => setForm({ ...form, bands: e.target.value.split(/[,\s]+/).filter(Boolean) })} /></label>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4, gridColumn: '1 / -1' }}><span className="lbl">DETAILS</span><textarea className="inp" rows={3} value={form.details} placeholder="Apex height, leg angle, feed line, tuner, where it runs" onChange={(e) => setForm({ ...form, details: e.target.value })} /></label>
          <div style={{ display: 'flex', gap: 8, gridColumn: '1 / -1' }}><button className="btn primary" type="submit">{editing ? 'Save' : 'Add variant'}</button><button className="btn" type="button" onClick={() => { setForm(null); setEditing(null); }}>Cancel</button></div>
        </form>
      )}
      {variants.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>No variants yet. Add the antenna as it is now.</div> : (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          {variants.map((v) => (
            <div key={v.id} style={{ ...tile, display: 'flex', gap: 10, alignItems: 'flex-start', flexWrap: 'wrap' }}>
              <div style={{ flex: '1 1 300px', display: 'flex', flexDirection: 'column', gap: 3 }}>
                <div style={{ fontWeight: 600 }}>{v.name} {v.current && <span className="chip ok" style={{ marginLeft: 6 }}>In use</span>}</div>
                <div style={{ fontSize: 12, color: 'var(--muted)' }}>{fmtDay(v.effective)} to {v.until ? fmtDay(v.until) : 'now'}{v.bands.length ? ` · ${v.bands.join(', ').toLowerCase()}` : ''}</div>
                {v.details && <div style={{ fontSize: 13 }}>{v.details}</div>}
              </div>
              <button className="btn" type="button" style={{ height: 28 }} onClick={() => edit(v)}>Edit</button>
              <button className="btn" type="button" style={{ height: 28 }} onClick={() => void remove(v)}>Delete</button>
            </div>
          ))}
        </div>
      )}
    </section>
  );
}

function CollectingCard() {
  const res = useLoad(() => perfApi.status(), []);
  return (
    <section className="card" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 8 }}>
      <h2>Always collecting</h2>
      {res.error ? <Failed error={res.error} retry={res.reload} /> : !res.data ? <Loading /> : (
        <table style={{ fontSize: 12, borderCollapse: 'collapse', width: '100%', tableLayout: 'fixed' }}>
          <colgroup><col /><col style={{ width: 56 }} /><col style={{ width: 92 }} /></colgroup>
          <thead><tr><th className="lbl" style={{ textAlign: 'left' }}>SOURCE</th><th className="lbl" style={{ textAlign: 'right' }}>ROWS</th><th className="lbl" style={{ textAlign: 'right' }}>LATEST</th></tr></thead>
          <tbody>{res.data.sources.map((s) => (
            <tr key={s.source} style={{ borderTop: '1px solid var(--line2)' }}><td style={{ padding: '4px 8px 4px 0', whiteSpace: 'normal', overflowWrap: 'anywhere' }}>{s.source}</td><td className="m" style={{ textAlign: 'right' }}>{s.rows.toLocaleString('en-US')}</td><td style={{ textAlign: 'right', paddingLeft: 8, fontSize: 11, color: 'var(--muted)' }}>{s.last ? new Date(s.last).toLocaleString('en-US', { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' }) : '–'}</td></tr>
          ))}</tbody>
        </table>
      )}
      <div style={{ fontSize: 12, color: 'var(--muted)' }}>Kept for good. Neighbours: stations in your grid square, fetched from PSK Reporter every 20 minutes while you are active and from wspr.live when you run WSPR.</div>
    </section>
  );
}

export default function Performance() {
  const vs = useLoad(() => perfApi.variants(), []);
  return (
    <>
      <PageHeader title="Station Performance" sub="Is the station getting better? Judged against your neighbours at the same moment, never across days." />
      {vs.error ? <Failed error={vs.error} retry={vs.reload} /> : !vs.data ? <Loading /> : (
        <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
          <div style={{ flex: '1 1 640px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 16 }}>
            <ScoreCard variants={vs.data.variants} />
            <CompareCard variants={vs.data.variants} />
            <TrendCard variants={vs.data.variants} />
          </div>
          <div style={{ flex: '0 1 380px', minWidth: 'min(300px, 100%)', display: 'flex', flexDirection: 'column', gap: 16 }}>
            <VariantsCard variants={vs.data.variants} reload={vs.reload} />
            <CollectingCard />
          </div>
        </div>
      )}
    </>
  );
}
