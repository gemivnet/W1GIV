// Band activity: what WSJT-X decoded in the last four periods, newest first, with our own transmissions in their place.
// A click on a CQ or a call to you answers it, as a double-click in WSJT-X would. Each row is drawn again only when
// something in it changed.
import { memo, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { CallLink, qrzUrl } from '../CallLink';
import { gridPath } from '../../geo';
import { answerDeadline, periodStart, waitsForNext, type WDecode, type WInstance, type WsjtxReply } from '../../api/wsjtx';
import type { DigitalAdvice } from '../../api/digital';
import { FILTER_KEYS, TAIL_COLOR, TIER_RANK, bare, unknownCaller, storedFilters, callerDecode, newGrid, passes, seeking, rowAction, rowChips, rowColor, rowCtx, rowTier, waitingCallers, workingNow, type Filters, type Looking, type RowAction, type RowChip, type RowTier } from './logic';
import { useNow, useWidth } from './useWsjtx';

/** "050915" -> "05:09:15" */
export const fmtUtc = (u: string) => (/^\d{6}$/.test(u) ? `${u.slice(0, 2)}:${u.slice(2, 4)}:${u.slice(4)}` : u);
const GRAY = 'var(--muted)';
const signed = (n: number) => (n > 0 ? `+${n}` : String(n));

/** A decode's text with the sending call as a link (its history and lookup) (also inside <> for a hashed call); the rest stays text. */
function Message({ d, muted, freq, mode, grid }: { d: WDecode; muted?: boolean; freq?: number; mode?: string; grid: string }) {
  if (!d.call) return <>{d.message}</>;
  return <>{d.message.split(/(\s+)/).map((tok, i) => (tok.replace(/[<>]/g, '') === d.call ? <CallLink key={i} call={d.call!} freq={freq} mode={mode} grid={grid || null} style={{ fontWeight: 'inherit', ...(muted ? { color: 'inherit' } : {}) }} /> : tok))}</>;
}

interface RowProps {
  d: WDecode; period: number; tier: RowTier; action: RowAction | null;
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
const answerText = (p: RowProps): [string, string, string] => p.queued ? ['queued', 'var(--info-ink)', `${p.d.call} is called once your contact is over and they are free. Halt or another click cancels it.`]
  : p.action === 'queue' ? ['call when free', 'var(--info-ink)', `${p.d.call} is working someone else: a click calls them once they are free`]
  : p.queue && p.action !== 'rescue' ? ['queue next', 'var(--info-ink)', `A click calls ${p.d.call} once your contact is over (and they are free). Your contact goes on.`]
  : p.action === 'tail' ? ['call next', 'var(--ink-2)', `${p.d.call} just finished with someone: a click calls them in the next slot`]
  : p.action === 'rescue' ? ['pick up', 'var(--warn-ink)', `Your contact with ${p.d.call} stalled: a click answers this message`]
  : p.left > 0 ? [`answer · ${p.left} s`, 'var(--bad-ink)', 'Time left before your slot starts: click to answer now']
  : p.next ? ['answer next', 'var(--ink-2)', 'Too late in this slot to be heard: a click answers in your next one']
  : ['answer', 'var(--ink-2)', 'Sends your answer in your slot. Just after it starts, it goes out at once with the start cut off.'];

function Chips({ json }: { json: string }) {
  const { chips, title } = JSON.parse(json) as { chips: RowChip[]; title: string };
  return <div className="dg-chips" title={title || undefined}>{chips.map((c) => <span key={c.text} className={c.cls} style={{ ...(c.color ? { color: c.color } : {}), ...(c.bg ? { background: c.bg } : {}) }}>{c.text}</span>)}</div>;
}

const Row = memo(function Row(p: RowProps) {
  const { d } = p, dim = p.tier === 'skip', hi = p.tier === 'must' || p.tier === 'you', [label, color, why] = answerText(p);
  const small: React.CSSProperties = { fontSize: 12, color: dim ? GRAY : 'var(--ink-2)' };
  return (
    <tr data-seq={d.seq} data-ans={p.action ?? undefined} className={p.action ? 'click' : undefined} title={p.action === 'answer' ? `Answer ${d.call}` : p.action ? why : undefined}
      onClick={p.action ? () => p.onPick(d.seq) : undefined} tabIndex={p.action ? 0 : undefined}
      onKeyDown={p.action ? (e) => { if (e.key === 'Enter' && !e.repeat) { e.preventDefault(); p.onPick(d.seq, true); } } : undefined}
      style={{ background: rowColor(p.tier, p.period, p.action === 'tail'), opacity: p.action || p.period === 0 || d.toMe ? 1 : 0.85, color: dim ? GRAY : undefined }}>
      {p.advanced && <td className="m" style={{ color: 'var(--muted)' }}>{d.utc}</td>}
      <td className="m">{signed(d.snr)}</td>
      {p.advanced && <><td className="m" style={{ color: 'var(--muted)' }}>{d.dt.toFixed(1)}</td><td className="m">{d.df}</td></>}
      <td className="m" title={d.message} style={{ fontWeight: hi ? 600 : 400, color: d.lowConfidence ? 'var(--muted)' : undefined }}><Message d={d} muted={dim} freq={p.freq} mode={p.mode} grid={p.grid} /></td>
      {p.showPlace && <td style={small} title={[p.name, p.place].filter(Boolean).join(', ') || undefined}>{p.name}{p.name && p.place ? ' · ' : ''}{p.place}</td>}
      {p.showDist && <td className="m" style={{ ...small, textAlign: 'right' }} title={p.grid || undefined}>{p.dist}</td>}
      <td><Chips json={p.chips} /></td>
      <td style={{ textAlign: 'right', paddingInline: 6 }}>
        {/* the label keeps its room under the drop question: a row that shrinks moves the rows under a click */}
        {p.action && <span className="ss-tag m" style={{ color, background: 'color-mix(in srgb, var(--surface) 72%, transparent)', fontSize: 11.5, visibility: p.armed ? 'hidden' : undefined }} title={why}>{label}</span>}
        {p.armed && <span className="ss-tag dg-armed" role="alert">Click again to drop {p.armed}</span>}
      </td>
    </tr>
  );
});

/** The same row on a phone: two lines, the whole of it answers, and a small button opens QRZ. */
const Card = memo(function Card(p: RowProps) {
  const { d } = p, dim = p.tier === 'skip', hi = p.tier === 'must' || p.tier === 'you', [label, color, why] = answerText(p);
  const { chips } = JSON.parse(p.chips) as { chips: RowChip[] };
  const quiet = !p.action && !d.toMe && !hi && chips.length === 0;
  return (
    <div className="dg-card" data-seq={d.seq} data-ans={p.action ?? undefined} role={p.action ? 'button' : undefined} tabIndex={p.action ? 0 : undefined} aria-label={p.action ? `${label}: ${d.message}` : undefined} title={p.action ? why : undefined}
      onClick={p.action ? () => p.onPick(d.seq) : undefined} onKeyDown={p.action ? (e) => { if (e.key === 'Enter' && !e.repeat && e.target === e.currentTarget) { e.preventDefault(); p.onPick(d.seq, true); } } : undefined}
      style={{ background: rowColor(p.tier, p.period, p.action === 'tail'), opacity: p.action || p.period === 0 || d.toMe ? 1 : 0.85, color: dim ? GRAY : undefined, cursor: p.action ? 'pointer' : undefined, minHeight: quiet ? undefined : 58, paddingBlock: quiet ? 4 : undefined }}>
      <div style={{ minWidth: 0 }}>
        <div className="dg-ell m" style={{ fontSize: 13.5 }}><span style={{ display: 'inline-block', width: 34, color: dim ? undefined : 'var(--muted)' }}>{signed(d.snr)}</span><span style={{ fontWeight: hi || p.action ? 600 : 400 }}>{d.message}</span></div>
        {!quiet && <div style={{ display: 'flex', gap: 6, alignItems: 'center', minWidth: 0, marginTop: 3 }}>
          <Chips json={p.chips} />
          {chips.length < 2 && <span className="dg-ell" style={{ fontSize: 12, color: dim ? GRAY : 'var(--ink-2)', flex: '1 1 40px' }}>{[p.place || p.name, p.dist].filter(Boolean).join(' · ')}</span>}
        </div>}
      </div>
      <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
        {p.action && <span className="ss-tag m" style={{ color, background: 'color-mix(in srgb, var(--surface) 75%, transparent)', fontSize: 11.5, visibility: p.armed ? 'hidden' : undefined }}>{label}</span>}
        {d.call && !quiet && !p.action && <a className="ss-btn" href={qrzUrl(d.call)} target="_blank" rel="noreferrer" aria-label={`Open ${d.call} on QRZ.com`} onClick={(e) => e.stopPropagation()} style={{ minHeight: 40, padding: '0 8px', fontSize: 11, color: 'var(--muted)' }}>QRZ</a>}
      </div>
      {p.armed && <span className="ss-tag dg-armed" role="alert">Tap again to drop {p.armed}</span>}
    </div>
  );
});

/** Set the filters to look for new grids; the Digital page takes them when it opens. */
export function lookForGrids(thisBand: boolean): void { localStorage.setItem(FILTER_KEYS.looking, thisBand ? 'gridband' : 'grid'); }
export function useFilters(): [Filters, <K extends keyof Filters>(k: K, v: Filters[K]) => void] {
  const [f, setF] = useState<Filters>(() => storedFilters());
  return [f, (k, v) => { localStorage.setItem(FILTER_KEYS[k], typeof v === 'boolean' ? (v ? '1' : '0') : String(v)); setF((x) => ({ ...x, [k]: v })); }];
}

/** The last four periods on this band, ours (we transmitted, so decoded nothing) included, oldest first. A station
 *  worked from where it is now on this band is never listed, whatever the filters (the operator, 2026-12-17). */
export function recentPeriods(inst: WInstance): { periods: string[]; recent: WDecode[]; sent: NonNullable<WInstance['sent']> } {
  const since = inst.bandSince ? Date.parse(inst.bandSince) : 0; // a band change starts the list afresh
  const on = inst.decodes.filter((d) => !d.dupe && !unknownCaller(d, inst.status?.dxCall) && (!since || Date.parse(d.at) >= since));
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
  // what a click on each row does, and what it is worth (colour and order follow it)
  const acts = new Map<number, RowAction | null>(), tiers = new Map<number, RowTier>();
  const actionOf = (d: WDecode) => {
    if (acts.has(d.seq)) return acts.get(d.seq)!;
    // WSJT-X is answering this station by itself: a click could only send the wrong message
    const running = d.toMe && busy === bare(d.call) && !!(st?.txEnabled || st?.transmitting);
    const a = running ? null : rowAction(d, ctx);
    acts.set(d.seq, a);
    return a;
  };
  const tierOf = (d: WDecode) => { let t = tiers.get(d.seq); if (!t) tiers.set(d.seq, (t = rowTier(d, actionOf(d), d.call ? advice?.calls[d.call] : undefined))); return t; };
  const wanted = (d: WDecode) => passes(d, f, { inst, awards, advice, action: actionOf(d) });
  const newest = [...view.periods].reverse();
  const hidden = view.recent.filter((d) => !wanted(d)).length;
  const pct = (d: WDecode) => (d.call ? advice?.calls[d.call]?.chance?.pct : undefined) ?? -1;

  const groups = newest.map((u, p) => {
    const all = view.recent.filter((d) => d.utc === u);
    // what is for him first, then by worth and the chance of an answer (2026-12-15), then WSJT-X's own order
    const ds = all.filter(wanted).sort((a, b) => TIER_RANK[tierOf(a)] - TIER_RANK[tierOf(b)] || pct(b) - pct(a) || a.df - b.df);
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
    const action = actionOf(d), w = d.call ? inst.who?.[d.call] : undefined;
    const grid = d.grid ?? gridOf.get(d.call ?? '') ?? '';
    const arm = armed && armed.target === bare(d.call) && action ? armed.drop : null;
    return {
      d, period: p, action, tier: tierOf(d), left: action === 'answer' ? Math.max(0, Math.ceil((answerDeadline(d.utc, pS, now) - now) / 1000)) : 0,
      next: action === 'answer' && waitsForNext(d.utc, pS, now), queue: !!busy && busy !== bare(d.call), queued: !!inst.queued && inst.queued.call === bare(d.call), armed: arm,
      chips: JSON.stringify(rowChips(d, { action, working: workingNow(d, ctx), state: w?.state, awards, advice: d.call ? advice?.calls[d.call] : undefined, grid: newGrid(d.call ? advice?.calls[d.call] : undefined, f), newest: !d.call || ctx.latest.get(bare(d.call)) === d.seq })),
      name: w?.name ?? '', place: w?.place ?? '', dist: gridPath(st?.deGrid, grid || null), grid, freq: st?.dialHz ? st.dialHz / 1e6 : undefined, mode: st?.mode, advanced, showPlace, showDist, onPick: onRow,
    };
  };
  const head = (g: (typeof groups)[number]) => `${fmtUtc(g.u)}${g.when ? ` · ${g.when}` : ''} · ${g.mine.length ? 'you transmitted' : `${g.ds.length} decode${g.ds.length === 1 ? '' : 's'}`}`;
  const headStyle = (g: (typeof groups)[number]): React.CSSProperties => ({ background: g.live ? 'var(--info-soft)' : 'var(--sunken)', color: g.live ? 'var(--info-ink)' : 'var(--muted)', fontSize: 11, fontWeight: 600, padding: '3px 10px', borderTop: g.p ? '2px solid var(--line)' : undefined });
  const cols = 4 + (advanced ? 3 : 0) + (showPlace ? 1 : 0) + (showDist ? 1 : 0);
  const box_ = (k: 'cqOnly' | 'longShots' | 'hideTail', label: string, title: string) => (
    <label className="ss-check" title={title} style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--ink-2)' }}><input type="checkbox" checked={f[k]} onChange={(e) => setF(k, e.target.checked)} />{label}</label>
  );
  const checks = <>
    {box_('cqOnly', 'Callable only', 'Only rows a click calls: CQs from stations not worked on this band (not CQs for others), calls to you, tail-ends and contacts to pick back up.')}
    <label title="Only stations that would be new or unconfirmed for an award, plus calls to you. Each step includes the one before. It dings when one you can call shows up, except for an unconfirmed grid alone (Sounds turns that off)." style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--ink-2)', whiteSpace: 'nowrap' }}>Looking for
      <select className="ss-input" aria-label="Looking for" value={f.looking} onChange={(e) => setF('looking', e.target.value as Looking)} style={{ fontSize: 12, minHeight: 28, padding: '0 28px 0 6px', width: 'auto', flex: '0 0 auto' }}>
        <option value="any">Anyone</option>
        <option value="award">New or unconfirmed</option>
        <option value="grid">Plus new grids</option>
        <option value="gridband">Plus new grids on this band</option>
        <option value="gridconfirm">Plus unconfirmed grids on this band</option>
      </select></label>
    {box_('hideTail', 'Hide tailing', 'Hides the 73 and RR73 of contacts between other stations, so you are never offered a station just as it finishes with someone else. Calls to you and the station you are calling always show.')}
    {box_('longShots', 'Hide long shots', 'Hides stations under a 25% chance of answering (with no chance yet: heard weaker than -17 dB). Under 25%, 1 call in 10 was answered. Calls to you, the station you are calling, and a new DXCC, zone or state always show.')}
  </>;
  const active = Number(f.cqOnly) + Number(seeking(f)) + Number(f.longShots) + Number(f.hideTail);
  const empty = hidden ? `${hidden} decode${hidden === 1 ? '' : 's'} hidden by the filters above.`
    : !inst.online ? 'WSJT-X has not been heard for a minute. Its decodes show here when it is back.'
    : radioDown ? 'Nothing to show while the radio is off.'
    : `No decodes yet. They show here at the end of each period (every ${pS} s for ${st?.mode ?? 'FT8'}). Clearing band activity in WSJT-X empties this list too.`;

  return (
    <section className="ss-panel" aria-label="Band activity" style={{ minWidth: 0, overflow: 'hidden' }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: '6px 12px', padding: '10px 14px 8px', flexWrap: 'wrap' }}>
        <h2>Band activity</h2>
        {inst.band ? <span className="ss-tag">{inst.band.toLowerCase()}</span> : st && !radioDown && <span className="ss-tag ss-warn" title="WSJT-X does not know the radio's frequency, so the page cannot tell who you still need on this band">band unknown</span>}
        <div style={{ flex: 1 }} />
        {narrow ? (
          <details style={{ flex: filtersOn ? '1 1 100%' : undefined }} onToggle={(e) => setFiltersOn(e.currentTarget.open)}>
            <summary style={{ fontSize: 13, cursor: 'pointer', padding: '6px 0', textAlign: 'right' }}>Filters{active ? ` (${active} on)` : ''}</summary>
            <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>{checks}</div>
          </details>
        ) : checks}
      </div>
      {!narrow && <div style={{ display: 'flex', gap: 10, fontSize: 11, color: 'var(--muted)', alignItems: 'center', padding: '0 14px 8px' }} aria-label="Colors">
        {([['var(--row-you)', 'To you'], ['var(--row-must)', 'New: work it'], ['var(--row-worth)', 'Worth a try'], [TAIL_COLOR, 'Tail-end'], ['var(--row-skip)', 'Skip']] as const).map(([c, t]) => (
          <span key={t} style={{ display: 'flex', gap: 4, alignItems: 'center' }}><span style={{ width: 10, height: 10, borderRadius: 3, background: c, border: '1px solid var(--line)' }} />{t}</span>))}
        <span style={{ marginLeft: 4 }}>Best first in each period.</span>
      </div>}
      <Callers inst={inst} busy={busy} armed={armed} now={now} find={(call) => callerDecode(inst, call, ctx)} onPick={onRow} onMoved={onMoved} />
      <div ref={box} className="dg-list" onPointerMove={track} onPointerDown={(e) => { touch.current = e.pointerType === 'touch'; if (!touch.current) track(e); }} onPointerLeave={() => { pointer.current = null; }}>
        {groups.length === 0 ? <div className="ss-empty">{empty}</div> : narrow ? groups.map((g) => (
          <div key={g.u}>
            <div className="m" style={headStyle(g)}>{head(g)}</div>
            {g.mine.map((x, k) => <div key={k} className="m dg-ell" style={{ background: 'var(--bad-soft)', color: 'var(--bad-ink)', fontWeight: 600, fontSize: 13, padding: '7px 10px' }}>TX &nbsp;You: {x.message}</div>)}
            {g.ds.map((d) => <Card key={d.seq} {...propsOf(d, g.p)} />)}
          </div>
        )) : (
          <table className="ss-table">
            <colgroup>{advanced && <col style={{ width: 66 }} />}<col style={{ width: 46 }} />{advanced && <><col style={{ width: 44 }} /><col style={{ width: 52 }} /></>}<col />{showPlace && <col style={{ width: placeW }} />}{showDist && <col style={{ width: 104 }} />}<col style={{ width: 240 }} /><col style={{ width: 122 }} /></colgroup>
            <thead><tr>{advanced && <th>UTC</th>}<th>dB</th>{advanced && <><th>DT</th><th>Hz</th></>}<th>Message</th>{showPlace && <th>Name and place</th>}{showDist && <th style={{ textAlign: 'right' }}>Distance</th>}<th /><th /></tr></thead>
            <tbody>
              {groups.flatMap((g) => [
                <tr key={`p${g.u}`}><td colSpan={cols} className="m" style={headStyle(g)}>{head(g)}</td></tr>,
                ...g.mine.map((x, k) => (
                  <tr key={`s${g.u}${k}`} style={{ background: 'var(--bad-soft)', opacity: g.p === 0 ? 1 : 0.75 }}>
                    {advanced && <td className="m" style={{ color: 'var(--bad-ink)' }}>{g.u}</td>}
                    <td className="m" style={{ color: 'var(--bad-ink)', fontWeight: 600 }}>TX</td>
                    {advanced && <><td /><td className="m">{x.df}</td></>}
                    <td className="m" colSpan={cols - 1 - (advanced ? 3 : 0)} style={{ color: 'var(--bad-ink)', fontWeight: 600 }}>You: {x.message}</td>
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
      <span className="ss-label">Calling you</span>
      {list.length === 0 && <span className="ss-muted" style={{ fontSize: 12 }}>Nobody in the last 10 minutes</span>}
      {list.map((c) => {
        const d = find(c.call), mins = Math.max(0, Math.round((now - Date.parse(c.at)) / 60_000));
        const label = armed && armed.target === bare(c.call) ? <b>Click again to drop {armed.drop}</b> : <><b>{c.call}</b> <span className="m">{signed(c.snr)} dB</span> <span style={{ color: 'var(--muted)' }}>{mins ? `${mins} min ago` : 'now'}</span></>;
        return d
          ? <button key={c.call} type="button" className="ss-tag dg-caller" title={`${c.message}. Click to answer.`} onClick={() => { if (performance.now() - moved.current.at < 500) onMoved(); else onPick(d.seq); }}>{label}</button>
          : <span key={c.call} className="ss-tag dg-caller" title={`${c.message}. It cannot be answered with a click.`}>{label}</span>;
      })}
    </div>
  );
}
