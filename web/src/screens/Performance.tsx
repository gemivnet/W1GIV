// Station Performance: is the station getting better? Everything here is collected by the server around the clock
// (src/features/perf.ts). The owner's rule: judge against similar stations at the same moment, never across days,
// since propagation changes. So the headline numbers are "you minus your neighbors" (stations in the same grid
// square, heard by the same receivers in the same minutes); raw figures are context only. The server decides every
// word (ahead, behind, even, unclear) with one rule; this page only shows them, with the evidence next to each number.
import { useState, type FormEvent, type ReactNode } from 'react';
import { useLoad } from '../api';
import { PageHeader, Loading, Failed, useNarrow, useNotes } from '../components/ui';
import { Link, useQueryState } from '../router';
import { rigsApi } from '../api/rigs';
import { perfApi, evidence, notEnough, sdb, standing, verdict, type Change, type Compare, type Day, type Judged, type Scorecard, type Source, type Variant, type VariantIn, type Word } from '../api/perf';

const AHEAD = 'var(--data-blue)', BEHIND = 'var(--data-orange)', MID = 'var(--line-strong)', MUTED = 'var(--muted)', INK = 'var(--ink)';
const A_COL = MUTED, B_COL = AHEAD;
const tile = { background: 'var(--sunken)', borderRadius: 10, padding: '10px 12px' } as const;
const scroll = { overflowX: 'auto', maxWidth: '100%' } as const;
const fmtDay = (iso: string) => new Date(iso).toLocaleString('en-US', { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
const dayStr = (d: Date) => d.toLocaleDateString('en-CA');
/** A station day runs from noon to noon (the server's rule too), so an evening's operating stays in one day. */
const stationDay = (ms: number) => { const d = new Date(ms); if (d.getHours() < 12) d.setDate(d.getDate() - 1); return dayStr(d); };
const srcName = (s: Source) => (s === 'wspr' ? 'WSPR, both powers as declared' : 'PSK Reporter, your antenna at 100 W vs theirs as run');
const wordColor = (w: Word | null) => (w === 'ahead' ? AHEAD : w === 'behind' ? BEHIND : w === 'even' ? INK : MUTED);
const Note = ({ children }: { children: ReactNode }) => <div style={{ fontSize: 12, color: 'var(--muted)' }}>{children}</div>;
const How = ({ children }: { children: ReactNode }) => (
  <details><summary style={{ cursor: 'pointer', fontSize: 12, color: 'var(--muted)' }}>How this is worked out</summary><div style={{ fontSize: 12, color: 'var(--muted)', marginTop: 4, display: 'flex', flexDirection: 'column', gap: 4 }}>{children}</div></details>
);
/** A figure in a table cell: the dB and the percentage when there is enough, else how many comparisons so far. */
const cellText = (j: Judged) => (j.ok && j.pct !== null ? `${sdb(j.db)} (${j.pct}%)` : j.pairs ? `${j.pairs} so far` : '–');

/** Period choices: every variant, then station days (noon to noon) and weeks. */
function periodOptions(variants: Variant[]) {
  const now = Date.now();
  const iso = (ms: number) => new Date(ms).toISOString();
  return [
    ...variants.map((v) => ({ value: `v:${v.id}`, label: `${v.current ? 'Now: ' : ''}${v.name} (from ${new Date(v.effective).toLocaleDateString('en-US', { month: 'short', day: 'numeric' })})` })),
    { value: `d:${stationDay(now)}`, label: 'Today (from noon)' },
    { value: `d:${stationDay(now - 86400_000)}`, label: 'Yesterday (noon to noon)' },
    { value: `r:${iso(now - 7 * 86400_000)},${iso(now)}`, label: 'Last 7 days' },
    { value: `r:${iso(now - 14 * 86400_000)},${iso(now - 7 * 86400_000)}`, label: 'The 7 days before' },
    { value: 'pick', label: 'Pick a day…' },
  ];
}

function PeriodPick({ label, value, onChange, variants }: { label: string; value: string; onChange: (v: string) => void; variants: Variant[] }) {
  const opts = periodOptions(variants);
  const picking = value.startsWith('d:') && !opts.some((o) => o.value === value);
  return (
    <label style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0, flex: '1 1 200px' }}>
      <span className="ss-label">{label}</span>
      <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
        <select className="ss-input" value={picking ? 'pick' : value} onChange={(e) => onChange(e.target.value === 'pick' ? `d:${stationDay(Date.now() - 2 * 86400_000)}` : e.target.value)} style={{ flex: '1 1 160px', minWidth: 0 }}>
          {opts.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
        </select>
        {picking && <input className="ss-input" type="date" title="A day runs from noon to noon" value={value.slice(2)} onChange={(e) => e.target.value && onChange(`d:${e.target.value}`)} style={{ flex: '1 1 140px', minWidth: 0 }} />}
      </div>
    </label>
  );
}

function VerdictLine({ s }: { s: Change }) {
  const v = verdict(s);
  const c = v.tone === 'good' ? AHEAD : v.tone === 'bad' ? BEHIND : 'var(--muted)';
  return <div style={{ fontSize: 13, fontWeight: 600, color: c }}>{v.tone === 'good' ? '▲ ' : v.tone === 'bad' ? '▼ ' : ''}{v.text}</div>;
}

// ── Scorecard ────────────────────────────────────────────────────────────────────────────────────────────────

function ScoreTile({ title, j, sub, extra }: { title: string; j: Judged; sub: string; extra?: ReactNode }) {
  return (
    <div style={{ ...tile, flex: '1 1 240px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 4 }}>
      <div style={{ fontWeight: 600 }}>{title}</div>
      <Note>{sub}</Note>
      {!j.ok || j.pct === null ? <div style={{ fontSize: 13, color: 'var(--muted)', padding: '6px 0' }}>{notEnough(j)}</div> : <>
        <div style={{ display: 'flex', alignItems: 'baseline', flexWrap: 'wrap', columnGap: 10 }}>
          <span className="m" style={{ whiteSpace: 'nowrap', fontSize: 40, fontWeight: 700, lineHeight: 1.1, color: wordColor(j.word) }}>{sdb(j.db)}</span>
          <span className="m" style={{ fontSize: 15, color: 'var(--ink-2)' }}>{j.pct}%</span>
        </div>
        <div style={{ fontSize: 13 }}>{standing(j.word)} (95% range {sdb(j.lo)} to {sdb(j.hi)})</div>
      </>}
      {extra}
      {j.pairs > 0 && <Note>{evidence(j)}</Note>}
    </div>
  );
}

/** Eight compass wedges, each your standing against the neighbors toward that direction (same rule as the tiles). */
function Rose({ sc, side }: { sc: Scorecard; side: 'tx' | 'rx' }) {
  const R = 100, C = 110;
  const pt = (deg: number, r: number) => [C + r * Math.sin((deg * Math.PI) / 180), C - r * Math.cos((deg * Math.PI) / 180)] as const;
  const fill = (j: Judged) => (!j.ok ? 'var(--sunken)' : j.word === 'ahead' ? 'color-mix(in srgb, var(--data-blue) 55%, transparent)' : j.word === 'behind' ? 'color-mix(in srgb, var(--data-orange) 55%, transparent)' : 'var(--map-other)');
  const label = sc.sectors.map((x) => `${x.sector} ${x[side].ok ? sdb(x[side].db) : 'not enough'}`).join(', ');
  return (
    <svg viewBox="0 0 220 220" width="220" height="220" role="img" aria-label={`${side === 'tx' ? 'Transmit' : 'Receive'} by direction: ${label}`} style={{ flexShrink: 0, maxWidth: '100%' }}>
      {sc.sectors.map((x, i) => {
        const v = x[side], mid = i * 45;
        const [x1, y1] = pt(mid - 22.5, R), [x2, y2] = pt(mid + 22.5, R), [tx, ty] = pt(mid, R * 0.64), [lx, ly] = [tx, ty + 15];
        return (
          <g key={x.sector}>
            <title>{`${x.sector}: ${v.ok ? `${sdb(v.db)} (${v.pct}%), ${standing(v.word).toLowerCase()}, ${evidence(v)}` : notEnough(v)}`}</title>
            <path d={`M${C},${C} L${x1},${y1} A${R},${R} 0 0 1 ${x2},${y2} Z`} fill={fill(v)} stroke="var(--surface)" strokeWidth="2" />
            <text x={tx} y={ty} textAnchor="middle" dominantBaseline="middle" fontSize="13" fontWeight="700" fill={INK}>{v.ok ? sdb(v.db, '') : '–'}</text>
            <text x={lx} y={ly} textAnchor="middle" dominantBaseline="middle" fontSize="11" fill={INK}>{x.sector}</text>
          </g>
        );
      })}
      <circle cx={C} cy={C} r="3" fill={INK} />
    </svg>
  );
}

function ScoreCard({ sc, p, setP, band, setBand, variants, loading }: { sc: Scorecard | null; p: string; setP: (v: string) => void; band: string; setBand: (b: string) => void; variants: Variant[]; loading: ReactNode }) {
  const [side, setSide] = useState<'tx' | 'rx'>('tx');
  const any = !!sc && (sc.psk.pairs + sc.wspr.pairs + sc.rx.pairs) > 0;
  const other: Judged | null = sc ? (sc.source === 'wspr' ? sc.psk : sc.wspr) : null;
  return (
    <section className="ss-panel" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 12, minWidth: 0 }}>
      <h2>Scorecard</h2>
      <div style={{ display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'flex-end' }}>
        <PeriodPick label="Period" value={p} onChange={setP} variants={variants} />
        <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
          <span className="ss-label">Band</span>
          <select className="ss-input" value={band} onChange={(e) => setBand(e.target.value)}>
            <option value="">All bands</option>
            {(sc?.bands ?? []).map((b) => <option key={b.band} value={b.band}>{b.band.toLowerCase()}</option>)}
            {band && !(sc?.bands ?? []).some((b) => b.band === band) && <option value={band}>{band.toLowerCase()}</option>}
          </select>
        </label>
      </div>
      {!sc ? loading : !any ? (
        <div style={{ fontSize: 13, color: 'var(--muted)' }}>No comparisons with your neighbors in this period yet. They build up while you are on the air.</div>
      ) : <>
        <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
          <ScoreTile title="Transmit" j={sc.tx} sub={srcName(sc.source)}
            extra={other && other.pairs > 0 ? <Note>{sc.source === 'wspr' ? 'PSK Reporter' : 'WSPR'}: {other.ok ? `${sdb(other.db)} (${other.pct}%), ${standing(other.word).toLowerCase()}` : notEnough(other)}</Note> : undefined} />
          <ScoreTile title="Receive" j={sc.rx} sub="WSJT-X decodes against a neighbor receiver, same sender and mode" />
        </div>
        <Note>Only receivers that heard you are in the transmit figure: a receiver that heard a neighbor and not you is not counted against you.</Note>
        {sc.source === 'psk' && (sc.power.setOnly > 0 || sc.power.none > 0) && (
          <Note>{sc.power.setOnly ? `${sc.power.setOnly} reports used the power set on the radio, as there was no meter reading. ` : ''}{sc.power.none ? `${sc.power.none} reports had no power at all and are left out.` : ''}</Note>
        )}
        {sc.previous && (
          <div style={{ ...tile, display: 'flex', flexDirection: 'column', gap: 4 }}>
            <div style={{ fontWeight: 600 }}>Against the setup before: {sc.previous.label}</div>
            <div style={{ display: 'grid', gridTemplateColumns: 'auto 1fr', gap: '2px 12px', alignItems: 'baseline', fontSize: 13 }}>
              <span>Transmit</span><VerdictLine s={sc.previous.tx} />
              <span>Near</span><VerdictLine s={sc.previous.near} />
              <span>Far</span><VerdictLine s={sc.previous.far} />
              <span>Receive</span><VerdictLine s={sc.previous.rx} />
            </div>
            <Note>Each neighbor heard in both periods is compared with itself on each band, and counts once. Transmit uses {sc.previous.source === 'wspr' ? 'WSPR' : 'PSK Reporter'}.</Note>
          </div>
        )}
        <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'center' }}>
          <div style={{ display: 'flex', flexDirection: 'column', gap: 8, alignItems: 'center', minWidth: 0 }}>
            <div role="group" aria-label="Direction chart side" style={{ display: 'flex', gap: 4 }}>
              {(['tx', 'rx'] as const).map((k) => (
                <button key={k} type="button" className={side === k ? 'ss-btn ss-btn-primary' : 'ss-btn'} aria-pressed={side === k} onClick={() => setSide(k)}>{k === 'tx' ? 'Transmit' : 'Receive'}</button>
              ))}
            </div>
            <Rose sc={sc} side={side} />
          </div>
          <div style={{ flex: '1 1 260px', minWidth: 0 }}>
            <Note>By direction from you, in dB ({side === 'tx' ? 'where the receivers are' : 'where the senders are'}). Blue is ahead, orange behind, gray even or not enough.{sc.unplaced[side] ? ` ${sc.unplaced[side]} comparisons have no known location.` : ''}</Note>
            <div style={scroll}>
              <table className="ss-table" style={{ width: '100%', fontSize: 12, margin: '6px 0 10px' }}>
                <thead><tr><th>Distance</th><th style={{ textAlign: 'right' }}>Transmit</th><th style={{ textAlign: 'right' }}>Receive</th></tr></thead>
                <tbody>{sc.distance.map((d) => (
                  <tr key={d.key}><td>{d.label}</td>{[d.tx, d.rx].map((v, i) => <td key={i} className="m" title={v.pairs ? evidence(v) : ''} style={{ textAlign: 'right', color: wordColor(v.ok ? v.word : null) }}>{cellText(v)}</td>)}</tr>
                ))}</tbody>
              </table>
            </div>
            {!band && sc.bands.length > 0 && (
              <div style={scroll}>
                <table className="ss-table" style={{ width: '100%', fontSize: 12 }}>
                  <thead><tr><th>Band</th><th style={{ textAlign: 'right' }}>Transmit</th><th style={{ textAlign: 'right' }}>Receive</th></tr></thead>
                  <tbody>{sc.bands.map((b) => (
                    <tr key={b.band}>
                      <td><button type="button" className="linkbtn" onClick={() => setBand(b.band)} title={`Show ${b.band.toLowerCase()} only`}>{b.band.toLowerCase()}</button>{b.tx.pairs ? <span style={{ color: 'var(--muted)' }}> {b.source === 'wspr' ? 'WSPR' : 'PSK'}</span> : null}</td>
                      {[b.tx, b.rx].map((s, i) => <td key={i} className="m" title={s.pairs ? evidence(s) : ''} style={{ textAlign: 'right', color: wordColor(s.ok ? s.word : null) }}>{cellText(s)}</td>)}
                    </tr>
                  ))}</tbody>
                </table>
              </div>
            )}
          </div>
        </div>
      </>}
      <How>
        <span>Your signal next to your neighbors' (stations in your grid square, same receiver or same sender, same minutes, same mode). 0 dB (100%) is even, -3 dB is half their signal power (50%), +3 dB is twice (200%). Receivers that heard only them, or only you, cannot be compared and are left out.</span>
        <span>Transmit uses WSPR when it has enough: both powers are as each station declares them. Otherwise PSK Reporter, with your signal as if 100 W reached the feed line (from the measured forward power less what the SWR reflects) and the neighbors as they run, so it is your antenna and power assumption against their whole station.</span>
        <span>A figure needs at least 6 neighbors, 20 comparisons and 3 different hours. Each neighbor counts once, and the 95% range comes from how much the neighbors and the hours disagree, since one neighbor or one hour gives many values that move together. Ahead or behind only when that range is clear of zero and the difference is 1 dB or more.</span>
      </How>
    </section>
  );
}

// ── Compare two periods ──────────────────────────────────────────────────────────────────────────────────────

function BenchTile({ title, how, a, b, change }: { title: string; how: string; a: Judged; b: Judged; change: Change }) {
  const row = (lbl: string, col: string, j: Judged) => (
    <>
      <span style={{ color: col, fontWeight: 600 }}>{lbl}</span>
      <span className="m">{j.ok ? `${sdb(j.db)} (${j.pct}%)` : `${j.pairs} so far`}</span>
      <span style={{ fontSize: 11, color: 'var(--muted)' }}>{j.neighbors.length} nbrs · {j.hours} h</span>
    </>
  );
  return (
    <div style={{ ...tile, display: 'flex', flexDirection: 'column', gap: 6, flex: '1 1 240px', minWidth: 0 }}>
      <div style={{ fontWeight: 600 }}>{title}</div>
      <Note>{how}</Note>
      {!a.pairs && !b.pairs ? <Note>No neighbor data in these periods yet.</Note> : <>
        <div style={{ display: 'grid', gridTemplateColumns: 'auto 1fr auto', gap: '2px 10px', fontSize: 13, alignItems: 'baseline' }}>{row('A', A_COL, a)}{row('B', B_COL, b)}</div>
        <VerdictLine s={change} />
      </>}
    </div>
  );
}

function ContextTable({ c, band }: { c: Compare; band: Compare['bands'][number] }) {
  const { a, b } = band;
  const n = (x: number | null | undefined, u = '') => (x === null || x === undefined ? '–' : `${x.toLocaleString('en-US')}${u}`);
  const rows: [string, string, string][] = [
    ['Transmit time', n(a.tx.minutes, ' min'), n(b.tx.minutes, ' min')],
    ['Forward power (median)', n(a.tx.fwd, ' W'), n(b.tx.fwd, ' W')],
    ['Power set (median)', n(a.tx.watts, ' W'), n(b.tx.watts, ' W')],
    ['SWR on air (median / peak)', a.tx.swr === null ? '–' : `${a.tx.swr} / ${a.tx.swrPeak}`, b.tx.swr === null ? '–' : `${b.tx.swr} / ${b.tx.swrPeak}`],
    ['Heard you (PSK Reporter)', `${a.psk_.stations}`, `${b.psk_.stations}`],
    ['  median SNR, as if 100 W', sdb(a.psk_.medianSnr100W), sdb(b.psk_.medianSnr100W)],
    ['Heard you (WSPR / RBN)', `${a.wspr_.stations} / ${a.rbn.stations}`, `${b.wspr_.stations} / ${b.rbn.stations}`],
    ['You heard (WSJT-X)', `${a.rx_.stations}`, `${b.rx_.stations}`],
    ['QSOs', n(a.qsos), n(b.qsos)],
    ['Solar flux / K max', `${n(c.a.solar.sfi)} / ${n(c.a.solar.kMax)}`, `${n(c.b.solar.sfi)} / ${n(c.b.solar.kMax)}`],
  ];
  return (
    <details>
      <summary style={{ cursor: 'pointer', fontSize: 13, fontWeight: 600 }}>Raw numbers (context only, they move with propagation)</summary>
      {band.sameHours !== null && <Note>{band.sameHours}% of the active time falls in the same hours of the UTC day in both periods.</Note>}
      <div style={scroll}>
        <table className="ss-table" style={{ fontSize: 12, borderCollapse: 'collapse', width: '100%', maxWidth: 620 }}>
          <thead><tr><th style={{ textAlign: 'left' }} /><th className="ss-label" style={{ textAlign: 'right' }}>A</th><th className="ss-label" style={{ textAlign: 'right' }}>B</th></tr></thead>
          <tbody>{rows.map(([k, x, y]) => <tr key={k} style={{ borderTop: '1px solid var(--line)' }}><td style={{ padding: '4px 0', whiteSpace: 'pre' }}>{k}</td><td className="m" style={{ textAlign: 'right' }}>{x}</td><td className="m" style={{ textAlign: 'right' }}>{y}</td></tr>)}</tbody>
        </table>
      </div>
    </details>
  );
}

const anyPairs = (bd: Compare['bands'][number]) => [bd.a, bd.b].some((x) => x.psk.pairs || x.rx.pairs || x.wspr.pairs);

function CompareBody({ variants }: { variants: Variant[] }) {
  const cur = variants.find((v) => v.current), prev = cur ? variants.find((v) => v.until === cur.effective) : undefined;
  const opts = periodOptions(variants);
  const [a, setA] = useState(prev && cur ? `v:${prev.id}` : opts.find((o) => o.label.startsWith('Yesterday'))!.value);
  const [b, setB] = useState(prev && cur ? `v:${cur.id}` : opts.find((o) => o.label.startsWith('Today'))!.value);
  const res = useLoad(() => perfApi.compare(a, b), [a, b]);
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
      <Note>Each figure is you minus your neighbors at the same moment; the change compares each neighbor with itself, so the band's mood and a different mix of neighbors cancel out.</Note>
      <div style={{ display: 'flex', gap: 12, flexWrap: 'wrap' }}>
        <PeriodPick label="A (before)" value={a} onChange={setA} variants={variants} />
        <PeriodPick label="B (after)" value={b} onChange={setB} variants={variants} />
      </div>
      {res.error ? <Failed error={res.error} retry={res.reload} /> : !res.data ? <Loading /> : res.data.bands.length === 0 ? <Note>No activity recorded in these periods.</Note> : res.data.bands.filter(anyPairs).map((bd) => {
        return (
          <div key={bd.band} style={{ borderTop: '1px solid var(--line)', paddingTop: 12, display: 'flex', flexDirection: 'column', gap: 10 }}>
            <div style={{ display: 'flex', alignItems: 'baseline', gap: 10, flexWrap: 'wrap' }}>
              <span style={{ fontWeight: 700, fontSize: 15 }}>{bd.band.toLowerCase()}</span>
            </div>
            {(
              <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
                <BenchTile title="Transmit, WSPR" how="Same receiver, same 2-minute slot, both powers as declared" a={bd.a.wspr} b={bd.b.wspr} change={bd.change.wspr} />
                <BenchTile title="Transmit, PSK Reporter" how="Same receiver within 5 minutes, yours as if 100 W, theirs as run" a={bd.a.psk} b={bd.b.psk} change={bd.change.psk} />
                <BenchTile title="Receive, WSJT-X" how="Same sender and mode, a neighbor receiver, within 30 seconds" a={bd.a.rx} b={bd.b.rx} change={bd.change.rx} />
              </div>
            )}
            <ContextTable c={res.data!} band={bd} />
          </div>
        );
      })}
      {res.data && res.data.bands.some((x) => !anyPairs(x)) && (
        <details>
          <summary style={{ cursor: 'pointer', fontSize: 13, color: 'var(--muted)' }}>No neighbor comparisons on {res.data.bands.filter((x) => !anyPairs(x)).map((x) => x.band.toLowerCase()).join(', ')}</summary>
          {res.data.bands.filter((x) => !anyPairs(x)).map((bd) => <div key={bd.band} style={{ marginTop: 8 }}><div style={{ fontWeight: 600, fontSize: 13 }}>{bd.band.toLowerCase()}</div><ContextTable c={res.data!} band={bd} /></div>)}
        </details>
      )}
    </div>
  );
}

// ── Day by day ───────────────────────────────────────────────────────────────────────────────────────────────

function TrendBody({ variants }: { variants: Variant[] }) {
  const [band, setBand] = useState('40M');
  const res = useLoad(() => perfApi.daily(band, 90), [band]);
  const [hover, setHover] = useState<Day | null>(null);
  const days = res.data?.days ?? [];
  const pts = days.filter((d) => d.tx.ok || d.rx.ok);
  const W = useNarrow() ? 340 : 1000, H = 200, L = 36, R = 24, T = 10, B = 26;
  const vals = pts.flatMap((d) => [d.tx.ok ? d.tx.db : null, d.rx.ok ? d.rx.db : null]).filter((x): x is number => x !== null);
  const span = Math.max(4, ...vals.map(Math.abs));
  const t0 = days.length ? Date.parse(days[0]!.day) : 0, t1 = days.length ? Date.parse(days[days.length - 1]!.day) : 1;
  const x = (day: string) => L + ((Date.parse(day) - t0) / Math.max(1, t1 - t0)) * (W - L - R);
  const y = (v: number) => T + (1 - (v + span) / (2 * span)) * (H - T - B);
  const marks = variants.filter((v) => days.length && Date.parse(v.effective) >= t0 && Date.parse(v.effective) <= t1 + 86400_000);
  /** A setup's name beside its line, on the side with room, cut to fit there. */
  const markText = (name: string, mx: number) => {
    const right = W - R - mx, left = mx - L, end = left > right, n = Math.floor((Math.max(left, right) - 6) / 6);
    return <text x={end ? mx - 4 : mx + 4} y={T + 9} fontSize={11} textAnchor={end ? 'end' : 'start'} fill={MUTED}>{name.length > n ? `${name.slice(0, Math.max(1, n - 1))}…` : name}</text>;
  };
  // day labels at least 44 px apart, always the last one
  const dayLabels: Day[] = [];
  for (const d of [...pts].reverse()) if (dayLabels.every((q) => Math.abs(x(q.day) - x(d.day)) >= 44)) dayLabels.push(d);
  const dot = (d: Day, k: 'tx' | 'rx', col: string) => (d[k].ok && d[k].db !== null ? <circle cx={x(d.day)} cy={y(d[k].db!)} r={4} fill={col} stroke="var(--surface)" strokeWidth={2} /> : null);
  const cellOf = (j: Judged) => (j.ok ? `${sdb(j.db)} (${j.pct}%)` : j.pairs ? `${j.pairs} so far` : '–');
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <Note>A day runs from noon to noon, judged like the scorecard. A day shows only with 6 neighbors, 20 comparisons and 3 hours.</Note><div style={{ flex: 1 }} />
        <select className="ss-input" value={band} onChange={(e) => setBand(e.target.value)} aria-label="Band" style={{ width: 'auto' }}>{['160M', '80M', '60M', '40M', '30M', '20M', '17M', '15M', '12M', '10M', '6M'].map((b) => <option key={b} value={b}>{b.toLowerCase()}</option>)}</select>
      </div>
      {res.error ? <Failed error={res.error} retry={res.reload} /> : !res.data ? <Loading /> : <>
        {pts.length === 0 ? <Note>No day on {band.toLowerCase()} has enough neighbor comparisons yet.</Note> : <>
          <svg viewBox={`0 0 ${W} ${H}`} style={{ width: '100%' }} role="img" aria-label={`Daily standing against the neighbors on ${band}`}>
            {[-span, 0, span].map((v) => <g key={v}><line x1={L} x2={W - R} y1={y(v)} y2={y(v)} stroke={v === 0 ? MID : 'var(--sunken)'} /><text x={L - 4} y={y(v) + 3} fontSize={11} textAnchor="end" fill={MUTED}>{sdb(Math.round(v), '')}</text></g>)}
            {marks.map((v) => { const mx = x(stationDay(Date.parse(v.effective))); return <g key={v.id}><line x1={mx} x2={mx} y1={T} y2={H - B} stroke={MUTED} strokeDasharray="3 3" /><title>{v.name}</title>{markText(v.name, mx)}</g>; })}
            {pts.map((d) => (
              <g key={d.day} onMouseEnter={() => setHover(d)} onMouseLeave={() => setHover(null)}>
                <rect x={x(d.day) - 8} y={T} width={16} height={H - T - B} fill="transparent" />
                {dot(d, 'tx', AHEAD)}{dot(d, 'rx', 'var(--data-teal)')}
              </g>
            ))}
            {dayLabels.map((d) => <text key={d.day} x={Math.min(W - 18, Math.max(18, x(d.day)))} y={H - 8} fontSize={11} textAnchor="middle" fill={MUTED}>{d.day.slice(5)}</text>)}
          </svg>
          <div style={{ display: 'flex', gap: 14, fontSize: 12, flexWrap: 'wrap', alignItems: 'center' }}>
            <span><span style={{ display: 'inline-block', width: 10, height: 10, borderRadius: 5, background: AHEAD, marginRight: 4 }} />Transmit</span>
            <span><span style={{ display: 'inline-block', width: 10, height: 10, borderRadius: 5, background: 'var(--data-teal)', marginRight: 4 }} />Receive</span>
            <span style={{ color: 'var(--muted)' }}>{hover ? `${hover.day}: transmit ${cellOf(hover.tx)} (${hover.source === 'wspr' ? 'WSPR' : 'PSK'}), receive ${cellOf(hover.rx)}, ${hover.txMinutes} min on the air` : 'Hover a day for its numbers. Dashed lines: variant changes.'}</span>
          </div>
        </>}
        {days.length > 0 && (
          <details>
            <summary style={{ cursor: 'pointer', fontSize: 12 }}>Table</summary>
            <div style={scroll}>
              <table className="ss-table" style={{ fontSize: 12, borderCollapse: 'collapse', width: '100%' }}>
                <thead><tr>{['Day', 'TX vs nbrs', 'from', 'nbrs', 'h', 'RX vs nbrs', 'nbrs', 'h', 'TX min', 'W', 'SWR', 'heard by', 'QSOs', 'SFI', 'K'].map((h, i) => <th key={i} className="ss-label" style={{ textAlign: 'right', whiteSpace: 'nowrap' }}>{h}</th>)}</tr></thead>
                <tbody>{days.map((d) => <tr key={d.day} style={{ borderTop: '1px solid var(--line)' }}>{[d.day, cellOf(d.tx), d.tx.pairs ? (d.source === 'wspr' ? 'WSPR' : 'PSK') : '–', d.tx.neighbors.length, d.tx.hours, cellOf(d.rx), d.rx.neighbors.length, d.rx.hours, d.txMinutes, d.watts ?? '–', d.swr ?? '–', d.heardBy, d.qsos, d.sfi ?? '–', d.kMax ?? '–'].map((v, i) => <td key={i} className="m" style={{ textAlign: 'right', padding: '3px 4px', whiteSpace: 'nowrap' }}>{v}</td>)}</tr>)}</tbody>
              </table>
            </div>
          </details>
        )}
      </>}
    </div>
  );
}

// ── Variants and collection ──────────────────────────────────────────────────────────────────────────────────

const emptyForm = (): VariantIn => ({ name: '', details: '', effective: new Date(Date.now() - new Date().getTimezoneOffset() * 60_000).toISOString().slice(0, 16), antennaId: null, bands: [], notes: '' });

function VariantsBody({ variants, reload, add, onAdded }: { variants: Variant[]; reload: () => void; /** start a new one for this antenna */ add: number | null; onAdded: () => void }) {
  const say = useNotes();
  const ants = useLoad(() => rigsApi.antennas(), []);
  const [form, setForm] = useState<VariantIn | null>(add ? { ...emptyForm(), antennaId: add } : null);
  const [editing, setEditing] = useState<number | null>(null);
  const save = async (e: FormEvent) => {
    e.preventDefault();
    if (!form) return;
    const body = { ...form, effective: new Date(form.effective).toISOString() };
    try {
      if (editing) await perfApi.saveVariant(editing, body); else await perfApi.addVariant(body);
      say(editing ? 'Variant saved.' : 'New variant: data from its effective date on counts toward it.', { tone: 'ok' });
      setForm(null); setEditing(null); reload(); onAdded();
    } catch (err) { say((err as Error).message, { tone: 'bad' }); }
  };
  const edit = (v: Variant) => {
    setEditing(v.id);
    setForm({ name: v.name, details: v.details, effective: new Date(Date.parse(v.effective) - new Date().getTimezoneOffset() * 60_000).toISOString().slice(0, 16), antennaId: v.antennaId, bands: v.bands, notes: v.notes });
  };
  const remove = async (v: Variant) => {
    try { await perfApi.deleteVariant(v.id); } catch (e) { say((e as Error).message, { tone: 'bad' }); return; }
    reload();
    say(`"${v.name}" deleted. Its data now counts toward the variant before it.`, { undo: async () => {
      await perfApi.addVariant({ name: v.name, details: v.details, effective: v.effective, antennaId: v.antennaId, bands: v.bands, notes: v.notes });
      reload();
      return `"${v.name}" is back.`;
    } });
  };
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
        <Note>One entry per change to the antenna. Each runs from its date until the next one for the same bands.</Note><div style={{ flex: 1 }} />
        {!form && <button className="ss-btn" type="button" onClick={() => { setEditing(null); setForm(emptyForm()); }}>New variant</button>}
      </div>
      {form && (
        <form onSubmit={(e) => void save(e)} style={{ ...tile, display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(200px, 1fr))', gap: 10 }}>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4, gridColumn: '1 / -1' }}><span className="ss-label">What it is</span><input className="ss-input" required value={form.name} placeholder="Dipole, flat top at 25 ft" onChange={(e) => setForm({ ...form, name: e.target.value })} /></label>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}><span className="ss-label">Effective from</span><input className="ss-input" type="datetime-local" required value={form.effective} onChange={(e) => setForm({ ...form, effective: e.target.value })} /></label>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}><span className="ss-label">Antenna</span>
            <select className="ss-input" value={form.antennaId ?? ''} onChange={(e) => setForm({ ...form, antennaId: e.target.value ? Number(e.target.value) : null })}>
              <option value="">(not set)</option>{(ants.data ?? []).map((a) => <option key={a.id} value={a.id}>{a.name}</option>)}
            </select></label>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}><span className="ss-label">BANDS (EMPTY = ALL)</span><input className="ss-input" value={form.bands.join(', ')} placeholder="40m, 20m" onChange={(e) => setForm({ ...form, bands: e.target.value.split(/[,\s]+/).filter(Boolean) })} /></label>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4, gridColumn: '1 / -1' }}><span className="ss-label">Details</span><textarea className="ss-input" rows={3} value={form.details} placeholder="Height, shape, feed line, tuner, where it runs" onChange={(e) => setForm({ ...form, details: e.target.value })} /></label>
          <div style={{ display: 'flex', gap: 8, gridColumn: '1 / -1' }}><button className="ss-btn ss-btn-primary" type="submit">{editing ? 'Save' : 'Add variant'}</button><button className="ss-btn" type="button" onClick={() => { setForm(null); setEditing(null); onAdded(); }}>Cancel</button></div>
        </form>
      )}
      {variants.length === 0 ? <Note>No variants yet. Add the antenna as it is now.</Note> : variants.map((v) => (
        <div key={v.id} style={{ ...tile, display: 'flex', gap: 10, alignItems: 'flex-start', flexWrap: 'wrap' }}>
          <div style={{ flex: '1 1 220px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 3 }}>
            <div style={{ fontWeight: 600 }}>{v.name} {v.current && <span className="ss-tag ss-good" style={{ marginLeft: 6 }}>In use</span>}</div>
            <Note>{fmtDay(v.effective)} to {v.until ? fmtDay(v.until) : 'now'}{v.bands.length ? ` · ${v.bands.join(', ').toLowerCase()}` : ''}</Note>
            {v.details && <div style={{ fontSize: 13 }}>{v.details}</div>}
          </div>
          {v.antennaId !== null && <Link className="ss-btn" style={{ height: 28 }} to={`/antenna-lab?antenna=${v.antennaId}`}>NanoVNA scans</Link>}
          <button className="ss-btn" type="button" style={{ height: 28 }} aria-label={`Edit ${v.name}`} onClick={() => edit(v)}>Edit</button>
          <button className="ss-btn" type="button" style={{ height: 28 }} aria-label={`Delete ${v.name}`} onClick={() => void remove(v)}>Delete</button>
        </div>
      ))}
    </div>
  );
}

function CollectingBody() {
  const res = useLoad(() => perfApi.status(), []);
  return res.error ? <Failed error={res.error} retry={res.reload} /> : !res.data ? <Loading /> : (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
      <div style={scroll}>
        <table className="ss-table" style={{ fontSize: 12, borderCollapse: 'collapse', width: '100%' }}>
          <thead><tr><th className="ss-label" style={{ textAlign: 'left' }}>Source</th><th className="ss-label" style={{ textAlign: 'right' }}>Rows</th><th className="ss-label" style={{ textAlign: 'right' }}>Latest</th></tr></thead>
          <tbody>{res.data.sources.map((s) => (
            <tr key={s.source} style={{ borderTop: '1px solid var(--line)' }}><td style={{ padding: '4px 8px 4px 0', overflowWrap: 'anywhere' }}>{s.source}</td><td className="m" style={{ textAlign: 'right' }}>{s.rows.toLocaleString('en-US')}</td><td style={{ textAlign: 'right', paddingLeft: 8, color: 'var(--muted)', whiteSpace: 'nowrap' }}>{s.last ? new Date(s.last).toLocaleString('en-US', { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' }) : '–'}</td></tr>
          ))}</tbody>
        </table>
      </div>
      <Note>Kept for good. Neighbors come from PSK Reporter while you are on the air (it only answers with the last few minutes) and from wspr.live when you run WSPR.</Note>
    </div>
  );
}

/** A section that folds to one line; open by default once there is something to show. */
function Fold({ title, open, children }: { title: string; open: boolean; children: ReactNode }) {
  return (
    <details key={String(open)} open={open} className="ss-panel" style={{ padding: '12px 16px', minWidth: 0 }}>
      <summary style={{ cursor: 'pointer', fontWeight: 600, fontSize: 15 }}>{title}</summary>
      <div style={{ marginTop: 10 }}>{children}</div>
    </details>
  );
}

export default function Performance() {
  const vs = useLoad(() => perfApi.variants(), []);
  const variants = vs.data?.variants ?? [];
  const cur = variants.find((v) => v.current);
  const [p, setP] = useQueryState('period', '');
  const [band, setBand] = useQueryState('band', '');
  const [add, setAdd] = useQueryState('add', '');
  // a variant that has since been deleted is no period
  const gone = p.startsWith('v:') && !!vs.data && !variants.some((v) => `v:${v.id}` === p);
  const period = (gone ? '' : p) || (cur ? `v:${cur.id}` : periodOptions(variants).find((o) => o.label === 'Last 7 days')!.value);
  const score = useLoad(() => (vs.data ? perfApi.score(period, band) : Promise.resolve(null)), [period, band, !!vs.data]);
  const sc = score.data ?? null;
  // the folds open once there is a figure to show in them
  const has = !!sc && (sc.tx.ok || sc.rx.ok);
  return (
    <>
      <PageHeader title="Station Performance" sub="Judged against your neighbors at the same moment, never across days." />
      {vs.error ? <Failed error={vs.error} retry={vs.reload} /> : !vs.data ? <Loading /> : (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 12, minWidth: 0 }}>
          <ScoreCard sc={sc} p={period} setP={setP} band={band} setBand={setBand} variants={variants} loading={score.error ? <Failed error={score.error} retry={score.reload} /> : <Loading />} />
          <Fold title="Compare two periods" open={has}><CompareBody variants={variants} /></Fold>
          <Fold title="Day by day" open={has}><TrendBody variants={variants} /></Fold>
          <Fold title={`Antenna variants (${variants.length})`} open={!!Number(add)}><VariantsBody variants={variants} reload={vs.reload} add={Number(add) || null} onAdded={() => setAdd('')} /></Fold>
          <Fold title="Always collecting" open={false}><CollectingBody /></Fold>
        </div>
      )}
    </>
  );
}
