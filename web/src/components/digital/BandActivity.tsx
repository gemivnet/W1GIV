// Band activity: what WSJT-X decoded in the last four periods, newest first, with our own transmissions in their place.
// A click on a CQ or a call to you answers it, as a double-click in WSJT-X would. Each row is drawn again only when
// something in it changed.
import { memo, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { CallLink, qrzUrl } from '../CallLink';
import { gridPath } from '../../geo';
import { answerDeadline, periodStart, waitsForNext, type WDecode, type WInstance, type WsjtxReply } from '../../api/wsjtx';
import type { DigitalAdvice } from '../../api/digital';
import { ANY_SNR, START_SNR, bare, big, callerDecode, newGrid, passes, seeking, rowAction, rowChips, rowColor, rowCtx, waitingCallers, workedHere, workingNow, type Filters, type RowAction, type RowChip } from './logic';
import { useNow, useWidth } from './useWsjtx';

/** "050915" -> "05:09:15" */
export const fmtUtc = (u: string) => (/^\d{6}$/.test(u) ? `${u.slice(0, 2)}:${u.slice(2, 4)}:${u.slice(4)}` : u);
const GRAY = '#6F757E';
const signed = (n: number) => (n > 0 ? `+${n}` : String(n));

/** A decode's text with the sending call as a link (its history and lookup) (also inside <> for a hashed call); the rest stays text. */
function Message({ d, muted, freq, mode, grid }: { d: WDecode; muted?: boolean; freq?: number; mode?: string; grid: string }) {
  if (!d.call) return <>{d.message}</>;
  return <>{d.message.split(/(\s+)/).map((tok, i) => (tok.replace(/[<>]/g, '') === d.call ? <CallLink key={i} call={d.call!} freq={freq} mode={mode} grid={grid || null} style={{ fontWeight: 'inherit', ...(muted ? { color: 'inherit' } : {}) }} /> : tok))}</>;
}

interface RowProps {
  d: WDecode; period: number; hi: boolean; action: RowAction | null;
  /** Seconds left to answer in the next period; 0 once it is too late. */ left: number;
  /** A click now waits for the slot after this one. */ next: boolean;
  /** In a QSO with someone else: a click queues this station for after it. */ queue: boolean;
  /** This station is the one queued. */ queued: boolean;
  /** The station a second click would drop, when one click has been made. */ armed: string | null;
  /** JSON of { chips, title }: a string, so an unchanged row is not drawn again. */ chips: string;
  name: string; place: string; dist: string; grid: string;
  /** Dial frequency in MHz and the mode, for the panel a click on the call opens. */ freq?: number; mode?: string;
  advanced: boolean; showPlace: boolean; showDist: boolean;
  onPick: (seq: number, key?: boolean) => void;
}
const answerText = (p: RowProps): [string, string, string] => p.queued ? ['queued', '#0058B0', `${p.d.call} is called once your contact is over and they are free. Halt or another click cancels it.`]
  : p.action === 'queue' ? ['call when free', '#0058B0', `${p.d.call} is working someone else: a click calls them once they are free`]
  : p.queue && p.action !== 'rescue' ? ['queue next', '#0058B0', `A click calls ${p.d.call} once your contact is over (and they are free). Your contact goes on.`]
  : p.action === 'tail' ? ['call next', '#5B6470', `${p.d.call} just finished with someone: a click calls them in the next slot`]
  : p.action === 'rescue' ? ['pick up', '#9A3D00', `Your contact with ${p.d.call} stalled: a click answers this message`]
  : p.left > 0 ? [`answer · ${p.left} s`, '#B0001A', 'Time left before your slot starts: click to answer now']
  : p.next ? ['answer next', '#4A525C', 'Too late in this slot to be heard: a click answers in your next one']
  : ['answer', '#4A525C', 'Sends your answer in your slot. Just after it starts, it goes out at once with the start cut off.'];

function Chips({ json }: { json: string }) {
  const { chips, title } = JSON.parse(json) as { chips: RowChip[]; title: string };
  return <div className="dg-chips" title={title || undefined}>{chips.map((c) => <span key={c.text} className={c.cls} style={{ ...(c.color ? { color: c.color } : {}), ...(c.bg ? { background: c.bg } : {}) }}>{c.text}</span>)}</div>;
}

const Row = memo(function Row(p: RowProps) {
  const { d } = p, dim = workedHere(d) && !d.toMe, [label, color, why] = answerText(p);
  const small: React.CSSProperties = { fontSize: 12, color: dim ? GRAY : 'var(--ink2)' };
  return (
    <tr data-seq={d.seq} data-ans={p.action ?? undefined} className={p.action ? 'click' : undefined} title={p.action === 'answer' ? `Answer ${d.call}` : p.action ? why : undefined}
      onClick={p.action ? () => p.onPick(d.seq) : undefined} tabIndex={p.action ? 0 : undefined}
      onKeyDown={p.action ? (e) => { if (e.key === 'Enter' && !e.repeat) { e.preventDefault(); p.onPick(d.seq, true); } } : undefined}
      style={{ background: rowColor(d, p.hi, p.period), opacity: p.action || p.period === 0 || d.toMe ? 1 : 0.85, color: dim ? GRAY : undefined }}>
      {p.advanced && <td className="m" style={{ color: 'var(--muted)' }}>{d.utc}</td>}
      <td className="m">{signed(d.snr)}</td>
      {p.advanced && <><td className="m" style={{ color: 'var(--muted)' }}>{d.dt.toFixed(1)}</td><td className="m">{d.df}</td></>}
      <td className="m" title={d.message} style={{ fontWeight: p.hi ? 600 : 400, color: d.lowConfidence ? 'var(--muted)' : undefined }}><Message d={d} muted={dim} freq={p.freq} mode={p.mode} grid={p.grid} /></td>
      {p.showPlace && <td style={small} title={[p.name, p.place].filter(Boolean).join(', ') || undefined}>{p.name}{p.name && p.place ? ' · ' : ''}{p.place}</td>}
      {p.showDist && <td className="m" style={{ ...small, textAlign: 'right' }} title={p.grid || undefined}>{p.dist}</td>}
      <td><Chips json={p.chips} /></td>
      <td style={{ textAlign: 'right', paddingInline: 6 }}>
        {p.armed ? <span className="chip dg-armed" role="alert">Click again to drop {p.armed}</span>
          : p.action ? <span className="chip m" style={{ color, background: 'rgba(255,255,255,.72)', fontSize: 11.5 }} title={why}>{label}</span> : null}
      </td>
    </tr>
  );
});

/** The same row on a phone: two lines, the whole of it answers, and a small button opens QRZ. */
const Card = memo(function Card(p: RowProps) {
  const { d } = p, dim = workedHere(d) && !d.toMe, [label, color, why] = answerText(p);
  const { chips } = JSON.parse(p.chips) as { chips: RowChip[] };
  const quiet = !p.action && !d.toMe && !p.hi && chips.length === 0;
  return (
    <div className="dg-card" data-seq={d.seq} data-ans={p.action ?? undefined} role={p.action ? 'button' : undefined} tabIndex={p.action ? 0 : undefined} aria-label={p.action ? `${label}: ${d.message}` : undefined} title={p.action ? why : undefined}
      onClick={p.action ? () => p.onPick(d.seq) : undefined} onKeyDown={p.action ? (e) => { if (e.key === 'Enter' && !e.repeat && e.target === e.currentTarget) { e.preventDefault(); p.onPick(d.seq, true); } } : undefined}
      style={{ background: rowColor(d, p.hi, p.period), opacity: p.action || p.period === 0 || d.toMe ? 1 : 0.85, color: dim ? GRAY : undefined, cursor: p.action ? 'pointer' : undefined, minHeight: quiet ? undefined : 58, paddingBlock: quiet ? 4 : undefined }}>
      <div style={{ minWidth: 0 }}>
        <div className="dg-ell m" style={{ fontSize: 13.5 }}><span style={{ display: 'inline-block', width: 34, color: dim ? undefined : 'var(--muted)' }}>{signed(d.snr)}</span><span style={{ fontWeight: p.hi || p.action ? 600 : 400 }}>{d.message}</span></div>
        {!quiet && <div style={{ display: 'flex', gap: 6, alignItems: 'center', minWidth: 0, marginTop: 3 }}>
          <Chips json={p.chips} />
          {chips.length < 2 && <span className="dg-ell" style={{ fontSize: 12, color: dim ? GRAY : 'var(--ink2)', flex: '1 1 40px' }}>{[p.place || p.name, p.dist].filter(Boolean).join(' · ')}</span>}
        </div>}
      </div>
      {p.armed ? <span className="chip dg-armed" role="alert">Tap again to drop {p.armed}</span> : (
        <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
          {p.action && <span className="chip m" style={{ color, background: 'rgba(255,255,255,.75)', fontSize: 11.5 }}>{label}</span>}
          {d.call && !quiet && !p.action && <a className="btn" href={qrzUrl(d.call)} target="_blank" rel="noreferrer" aria-label={`Open ${d.call} on QRZ.com`} onClick={(e) => e.stopPropagation()} style={{ minHeight: 40, padding: '0 8px', fontSize: 11, color: 'var(--muted)' }}>QRZ</a>}
        </div>
      )}
    </div>
  );
});

const FILTER_KEYS: Record<keyof Filters, string> = { highlight: 'digital.highlight', cqOnly: 'digital.cqOnly', needOnly: 'digital.needOnly', hearMe: 'digital.hearMe', gridOnly: 'digital.gridOnly', gridBand: 'digital.gridBand', minSnr: 'digital.minSnr' };
/** Set the filters to look for new grids; the Digital page takes them when it opens. */
export function lookForGrids(thisBand: boolean): void {
  localStorage.setItem(FILTER_KEYS.gridOnly, thisBand ? '0' : '1'); localStorage.setItem(FILTER_KEYS.gridBand, thisBand ? '1' : '0');
  localStorage.setItem(FILTER_KEYS.needOnly, '0'); localStorage.setItem(FILTER_KEYS.hearMe, '0');
}
const storedSnr = () => { const v = localStorage.getItem(FILTER_KEYS.minSnr), n = Number(v); return v && n >= ANY_SNR && n <= 0 ? n : START_SNR; };
/** Remembered in this browser, so leaving the page and coming back keeps them. */
export function useFilters(): [Filters, (k: keyof Filters, v: boolean | number) => void] {
  const [f, setF] = useState<Filters>(() => ({ highlight: localStorage.getItem(FILTER_KEYS.highlight) !== '0', cqOnly: localStorage.getItem(FILTER_KEYS.cqOnly) === '1', needOnly: localStorage.getItem(FILTER_KEYS.needOnly) === '1', hearMe: localStorage.getItem(FILTER_KEYS.hearMe) === '1', gridOnly: localStorage.getItem(FILTER_KEYS.gridOnly) === '1', gridBand: localStorage.getItem(FILTER_KEYS.gridBand) === '1', minSnr: storedSnr() }));
  return [f, (k, v) => { localStorage.setItem(FILTER_KEYS[k], typeof v === 'number' ? String(v) : v ? '1' : '0'); setF((x) => ({ ...x, [k]: v })); }];
}

/** The last four periods on this band, ours (we transmitted, so decoded nothing) included, oldest first. */
export function recentPeriods(inst: WInstance): { periods: string[]; recent: WDecode[]; sent: NonNullable<WInstance['sent']> } {
  const since = inst.bandSince ? Date.parse(inst.bandSince) : 0; // a band change starts the list afresh
  const on = inst.decodes.filter((d) => !since || Date.parse(d.at) >= since);
  const sent = (inst.sent ?? []).filter((x) => !since || x.at === undefined || Date.parse(x.at) >= since);
  const periods = [...new Set([...on.map((d) => d.utc), ...sent.map((x) => x.utc)])].sort((a, b) => periodStart(a) - periodStart(b)).slice(-4);
  return { periods, recent: on.filter((d) => periods.includes(d.utc)), sent: sent.filter((x) => periods.includes(x.utc)) };
}

export function BandActivity({ inst, advice, awards, busy, stalled, armed, advanced, narrow, radioDown, filters, onPick, onMoved }: {
  inst: WInstance; advice: DigitalAdvice | null; awards: WsjtxReply['awards']; busy: string | null; stalled: string | null;
  armed: { target: string; drop: string } | null; advanced: boolean; narrow: boolean; radioDown: boolean; filters: ReturnType<typeof useFilters>;
  onPick: (seq: number) => void; /** A click came right after the rows moved, and was ignored. */ onMoved: () => void;
}) {
  const [f, setF] = filters;
  const now = useNow(500);
  const [filtersOn, setFiltersOn] = useState(false);
  const [box, width] = useWidth<HTMLDivElement>();
  const st = inst.status;
  const pS = inst.periodS ?? (st?.mode === 'FT4' ? 7.5 : 15);
  const view = useMemo(() => recentPeriods(inst), [inst.decodes, inst.sent, inst.bandSince]); // eslint-disable-line react-hooks/exhaustive-deps
  const ctx = useMemo(() => rowCtx(inst, now, stalled), [inst.decodes, inst.logged, inst.online, st?.deCall, now, stalled]); // eslint-disable-line react-hooks/exhaustive-deps
  // the last grid each station sent: reports, RR73 and 73 carry none, so the distance would go blank mid-QSO
  const gridOf = useMemo(() => { const m = new Map<string, string>(); for (const d of inst.decodes) if (d.call && d.grid) m.set(d.call, d.grid); return m; }, [inst.decodes]);
  const wanted = (d: WDecode) => passes(d, f, { inst, awards, advice });
  const newest = [...view.periods].reverse();
  const hidden = view.recent.filter((d) => !wanted(d)).length;

  const groups = newest.map((u, p) => {
    const all = view.recent.filter((d) => d.utc === u);
    const ds = all.filter(wanted).sort((a, b) => Number(!!b.toMe) - Number(!!a.toMe) || a.df - b.df); // what is for him first, then WSJT-X's own order
    const mine = view.sent.filter((x) => x.utc === u);
    const age = now - periodStart(u, now);
    // "latest" only when it is: decodes WSJT-X sent again after a restart are old news
    const replayed = !mine.length && all.length > 0 && all.every((d) => d.isNew === false);
    const live = p === 0 && !replayed && age < 3 * pS * 1000 + 5000;
    return { u, p, ds, mine, live, all: all.length, when: live ? 'latest' : replayed ? `from before${age > 90_000 ? `, ${agoText(age)}` : ''}` : age > 4 * pS * 1000 && p === 0 ? agoText(age) : '' };
  }).filter((g) => g.ds.length || g.mine.length);

  const wide = width - 46 - 122 - 240 - (advanced ? 162 : 0);
  const showDist = wide > 190 + 104, showPlace = wide > 190 + (showDist ? 104 : 0) + 110;
  // the message keeps at least 190 px, however narrow that leaves the name and place
  const rest = wide - (showDist ? 104 : 0), placeW = Math.max(110, Math.min(rest - 190, rest / 2));
  const pick = useRef({ onPick, onMoved });
  pick.current = { onPick, onMoved };

  // A period arriving moves every row: a click already on its way must not land on whoever slid under the pointer
  const pointer = useRef<{ x: number; y: number; seq: string | null } | null>(null);
  const movedAt = useRef(0), shiftedAt = useRef(0), touch = useRef(false);
  const seqAt = (x: number, y: number) => (document.elementFromPoint(x, y)?.closest('[data-seq]') as HTMLElement | null)?.dataset.seq ?? null;
  // (the radio line at the top of the page coming or going moves them too)
  const sig = `${radioDown}|` + groups.map((g) => `${g.u}:${g.mine.length}:${g.ds.map((d) => d.seq).join(',')}`).join('|');
  const lastSig = useRef(sig);
  useLayoutEffect(() => {
    if (lastSig.current === sig) return;
    lastSig.current = sig;
    shiftedAt.current = performance.now();
    // a row that had the keyboard and was pushed out of view gives it up: Enter must not call a station nobody sees
    const held = document.activeElement as HTMLElement | null;
    if (held?.dataset?.seq) { const r = held.getBoundingClientRect(); if (r.top >= innerHeight - 10 || r.bottom <= 10) held.blur(); }
    const at = pointer.current;
    if (!at) return;
    const seq = seqAt(at.x, at.y);
    if (seq !== at.seq) movedAt.current = performance.now();
    at.seq = seq;
  }, [sig]);
  const onRow = useRef((seq: number, key?: boolean) => {
    if (!key && performance.now() - (touch.current ? shiftedAt : movedAt).current < 300) { pick.current.onMoved(); return; }
    pick.current.onPick(seq);
  }).current;
  const track = (e: React.PointerEvent) => { pointer.current = { x: e.clientX, y: e.clientY, seq: (e.target as HTMLElement).closest<HTMLElement>('[data-seq]')?.dataset.seq ?? null }; };

  const propsOf = (d: WDecode, p: number): RowProps => {
    // WSJT-X is answering this station by itself: a click could only send the wrong message
    const running = d.toMe && busy === bare(d.call) && !!(st?.txEnabled || st?.transmitting);
    const action = running ? null : rowAction(d, ctx), w = d.call ? inst.who?.[d.call] : undefined;
    const grid = d.grid ?? gridOf.get(d.call ?? '') ?? '';
    const arm = armed && armed.target === bare(d.call) && action ? armed.drop : null;
    return {
      d, period: p, action, hi: d.toMe || (f.highlight && big(d)), left: action === 'answer' ? Math.max(0, Math.ceil((answerDeadline(d.utc, pS, now) - now) / 1000)) : 0,
      next: action === 'answer' && waitsForNext(d.utc, pS, now), queue: !!busy && busy !== bare(d.call), queued: !!inst.queued && inst.queued.call === bare(d.call), armed: arm,
      chips: JSON.stringify(rowChips(d, { action, working: workingNow(d, ctx), state: w?.state, awards, advice: d.call ? advice?.calls[d.call] : undefined, grid: newGrid(d.call ? advice?.calls[d.call] : undefined, f) })),
      name: w?.name ?? '', place: w?.place ?? '', dist: gridPath(st?.deGrid, grid || null), grid, freq: st?.dialHz ? st.dialHz / 1e6 : undefined, mode: st?.mode, advanced, showPlace, showDist, onPick: onRow,
    };
  };
  const head = (g: (typeof groups)[number]) => `${fmtUtc(g.u)}${g.when ? ` · ${g.when}` : ''} · ${g.mine.length ? 'you transmitted' : `${g.ds.length} decode${g.ds.length === 1 ? '' : 's'}`}`;
  const headStyle = (g: (typeof groups)[number]): React.CSSProperties => ({ background: g.live ? '#EAF2FF' : '#F1F2F4', color: g.live ? '#0058B0' : 'var(--muted)', fontSize: 11, fontWeight: 600, padding: '3px 10px', borderTop: g.p ? '2px solid var(--line)' : undefined });
  const cols = 4 + (advanced ? 3 : 0) + (showPlace ? 1 : 0) + (showDist ? 1 : 0);
  const check = (k: Exclude<keyof Filters, 'minSnr'>, label: string, title?: string, disabled?: boolean) => (
    <label title={title} style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: disabled ? 'var(--muted)' : 'var(--ink2)' }}><input type="checkbox" checked={f[k]} disabled={disabled} onChange={(e) => setF(k, e.target.checked)} />{label}</label>
  );
  const checks = <>
    {check('cqOnly', 'CQ not worked, and calls to me')}
    {check('needOnly', 'New or unconfirmed only', 'Only a new DXCC entity or state, one not yet confirmed on LoTW or QRZ, or a grid not yet confirmed on LoTW or QRZ on this band, plus calls to you. It dings when one you can call shows up, except for an unconfirmed grid alone (Sounds turns that off).')}
    {check('gridOnly', 'New grid', 'Only stations in a grid square you have never contacted, plus calls to you. With "New or unconfirmed only" on too, either one counts. It dings as well.')}
    {check('gridBand', 'New grid on this band', 'Only stations in a grid square you have not contacted on this band, plus calls to you. It dings as well.')}
    {check('hearMe', 'Can hear me', advice ? 'Only stations with evidence that they hear you, plus calls to you. Most stations never report who they hear.' : 'No reports of who hears you yet', !advice)}
    <label title="Hides stations you hear weaker than this, which seldom hear you. Calls to you, the station you are calling, and a new country, zone or state always show. All the way left shows everyone." style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--ink2)' }}>Weakest signal
      <input type="range" min={ANY_SNR} max={0} step={1} aria-label="Weakest signal to list, in dB" aria-valuetext={f.minSnr <= ANY_SNR ? 'any' : `${f.minSnr} dB`} value={f.minSnr} onChange={(e) => setF('minSnr', Number(e.target.value))} style={{ width: 110 }} />
      <span className="m" style={{ width: 44 }}>{f.minSnr <= ANY_SNR ? 'any' : `${f.minSnr} dB`}</span></label>
  </>;
  const active = Number(f.cqOnly) + Number(f.needOnly) + Number(f.gridOnly) + Number(f.gridBand) + Number(f.hearMe && !!advice) + Number(f.minSnr > ANY_SNR);
  const empty = hidden ? (f.hearMe && advice && !f.cqOnly && !seeking(f) && f.minSnr <= ANY_SNR ? `No station in the last four periods is known to hear you. That is not a no: most never report it.` : `${hidden} decode${hidden === 1 ? '' : 's'} hidden by the filters above.`)
    : !inst.online ? 'WSJT-X has not been heard for a minute. Its decodes show here when it is back.'
    : radioDown ? 'Nothing to show while the radio is off.'
    : `No decodes yet. They show here at the end of each period (every ${pS} s for ${st?.mode ?? 'FT8'}). Clearing band activity in WSJT-X empties this list too.`;

  return (
    <section className="card" aria-label="Band activity" style={{ minWidth: 0, overflow: 'hidden' }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: '6px 12px', padding: '10px 14px 8px', flexWrap: 'wrap' }}>
        <h2>Band activity</h2>
        {inst.band ? <span className="chip">{inst.band.toLowerCase()}</span> : st && !radioDown && <span className="chip warn" title="WSJT-X does not know the radio's frequency, so the page cannot tell who you still need on this band">band unknown</span>}
        <div style={{ flex: 1 }} />
        {narrow ? (
          <details style={{ flex: filtersOn ? '1 1 100%' : undefined }} onToggle={(e) => setFiltersOn(e.currentTarget.open)}>
            <summary style={{ fontSize: 13, cursor: 'pointer', padding: '6px 0', textAlign: 'right' }}>Filters{active ? ` (${active} on)` : ''}</summary>
            <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>{checks}{check('highlight', 'Highlight needed')}</div>
          </details>
        ) : checks}
      </div>
      {!narrow && <div style={{ display: 'flex', gap: 10, fontSize: 11, color: 'var(--muted)', alignItems: 'center', padding: '0 14px 8px' }} aria-label="Colors">
        {([['#E8F5EB', 'CQ'], ['#C9E9D2', 'DX CQ'], ['#FAD4D4', 'To you'], ['#E4EEFD', 'Needed'], ['#E6E7EA', 'Worked on this band']] as const).map(([c, t]) => (
          <span key={t} style={{ display: 'flex', gap: 4, alignItems: 'center' }}><span style={{ width: 10, height: 10, borderRadius: 3, background: c, border: '1px solid var(--line)' }} />{t}</span>))}
        <div style={{ flex: 1 }} />{check('highlight', 'Highlight needed')}
      </div>}
      <Callers inst={inst} busy={busy} armed={armed} now={now} find={(call) => callerDecode(inst, call, ctx)} onPick={onRow} onMoved={onMoved} />
      <div ref={box} className="dg-list" onPointerMove={track} onPointerDown={(e) => { touch.current = e.pointerType === 'touch'; if (!touch.current) track(e); }} onPointerLeave={() => { pointer.current = null; }}>
        {groups.length === 0 ? <div className="empty">{empty}</div> : narrow ? groups.map((g) => (
          <div key={g.u}>
            <div className="m" style={headStyle(g)}>{head(g)}</div>
            {g.mine.map((x, k) => <div key={k} className="m dg-ell" style={{ background: '#FFF0F0', color: '#B0001A', fontWeight: 600, fontSize: 13, padding: '7px 10px' }}>TX &nbsp;You: {x.message}</div>)}
            {g.ds.map((d) => <Card key={d.seq} {...propsOf(d, g.p)} />)}
          </div>
        )) : (
          <table>
            <colgroup>{advanced && <col style={{ width: 66 }} />}<col style={{ width: 46 }} />{advanced && <><col style={{ width: 44 }} /><col style={{ width: 52 }} /></>}<col />{showPlace && <col style={{ width: placeW }} />}{showDist && <col style={{ width: 104 }} />}<col style={{ width: 240 }} /><col style={{ width: 122 }} /></colgroup>
            <thead><tr>{advanced && <th>UTC</th>}<th>dB</th>{advanced && <><th>DT</th><th>Hz</th></>}<th>Message</th>{showPlace && <th>Name and place</th>}{showDist && <th style={{ textAlign: 'right' }}>Distance</th>}<th /><th /></tr></thead>
            <tbody>
              {groups.flatMap((g) => [
                <tr key={`p${g.u}`}><td colSpan={cols} className="m" style={headStyle(g)}>{head(g)}</td></tr>,
                ...g.mine.map((x, k) => (
                  <tr key={`s${g.u}${k}`} style={{ background: '#FFF0F0', opacity: g.p === 0 ? 1 : 0.75 }}>
                    {advanced && <td className="m" style={{ color: '#B0001A' }}>{g.u}</td>}
                    <td className="m" style={{ color: '#B0001A', fontWeight: 600 }}>TX</td>
                    {advanced && <><td /><td className="m">{x.df}</td></>}
                    <td className="m" colSpan={cols - 1 - (advanced ? 3 : 0)} style={{ color: '#B0001A', fontWeight: 600 }}>You: {x.message}</td>
                  </tr>
                )),
                ...g.ds.map((d) => <Row key={d.seq} {...propsOf(d, g.p)} />),
              ])}
            </tbody>
          </table>
        )}
      </div>
    </section>
  );
}

const agoText = (ms: number) => (ms < 90_000 ? `${Math.round(ms / 1000)} s ago` : ms < 5_400_000 ? `${Math.round(ms / 60_000)} min ago` : `${Math.round(ms / 3_600_000)} h ago`);

/** Stations that called you on this band in the last 10 minutes: they stay here after the list scrolls on. Always the same height. */
function Callers({ inst, busy, armed, now, find, onPick, onMoved }: { inst: WInstance; busy: string | null; armed: { target: string; drop: string } | null; now: number; find: (call: string) => WDecode | undefined; onPick: (seq: number) => void; onMoved: () => void }) {
  const list = waitingCallers(inst, busy, 600_000, now);
  // a new caller moves the others along: a click already on its way must not answer whoever slid under it
  const sig = list.map((c) => c.call).join(','), moved = useRef({ sig, at: -Infinity });
  useLayoutEffect(() => { if (moved.current.sig !== sig) moved.current = { sig, at: performance.now() }; }, [sig]);
  return (
    <div className={list.length ? 'dg-callers some' : 'dg-callers'} role="group" aria-label="Calling you">
      <span className="lbl">CALLING YOU</span>
      {list.length === 0 && <span className="dim" style={{ fontSize: 12 }}>Nobody in the last 10 minutes</span>}
      {list.map((c) => {
        const d = find(c.call), mins = Math.max(0, Math.round((now - Date.parse(c.at)) / 60_000));
        const label = armed && armed.target === bare(c.call) ? <b>Click again to drop {armed.drop}</b> : <><b>{c.call}</b> <span className="m">{signed(c.snr)} dB</span> <span style={{ color: 'var(--muted)' }}>{mins ? `${mins} min ago` : 'now'}</span></>;
        return d
          ? <button key={c.call} type="button" className="chip dg-caller" title={`${c.message}. Click to answer.`} onClick={() => { if (performance.now() - moved.current.at < 500) onMoved(); else onPick(d.seq); }}>{label}</button>
          : <span key={c.call} className="chip dg-caller" title={`${c.message}. It cannot be answered with a click.`}>{label}</span>;
      })}
    </div>
  );
}
