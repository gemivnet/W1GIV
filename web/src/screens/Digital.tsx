// Digital: WSJT-X (or JTDX) next to the radio, over its UDP link through the server. Band activity, the passband
// map, the QSO in progress and the QSOs WSJT-X logged are all live. Clicking a CQ or a call to you answers it, as a
// double-click in WSJT-X would. "Recent FT8" is from the log.
import { spotMe } from '../api/psk';
import { useEffect, useMemo, useRef, useState } from 'react';
import { api, useLoad } from '../api';
import { useRouter } from '../router';
import { CallLink } from '../components/CallLink';
import { Seg } from '../components/ui';
import { rst } from '../format';
import { rigsApi, useRigState } from '../api/rigs';
import { ModeCard, WsjtxSettings, WsjtxStatus } from '../components/WsjtxPanel';
import { RadioPart } from '../components/RadioGate';
import { HeardCard } from '../components/HeardCard';
import { usePoll } from '../api/spots';
import { gridPath } from '../geo';
import { useChange, useToasts } from '../components/Toasts';
import { answerDeadline, bandOf, dial, periodStart, DIAL, NEEDED_LABEL, opensQso, WSJTX_MODES, wsjtxApi, type WDecode, type WInstance, type WPending, type WsjtxReply } from '../api/wsjtx';

/** "050915" -> "05:09:15" */
const fmtUtc = (u: string) => (/^\d{6}$/.test(u) ? `${u.slice(0, 2)}:${u.slice(2, 4)}:${u.slice(4)}` : u);
/**
 * Row colors, softened (the owner's choices): a call to you strong green, a DX CQ (outside your DXCC entity) mid green, any other CQ light green, a needed DXCC or grid blue, worked on this band gray; otherwise the
 * periods alternate white and grey so each period reads as one block (older ones are also dimmed).
 */
/** Worked this call on this band already (in any mode): the log needs nothing from them here. */
const workedHere = (d: WDecode) => !!d.call && d.band !== '' && (d.needed === null || d.needed === 'mode');
function rowColor(d: WDecode, hi: boolean, period: number): string | undefined {
  if (d.toMe) return '#FAD4D4'; // light red (the owner's call, 2026-12-09: CQs are the greens)
  if (workedHere(d)) return '#E6E7EA';
  if (hi) return '#E4EEFD';
  if (d.cq) return d.dx ? '#C9E9D2' : '#E8F5EB';
  return period % 2 ? '#F7F7F8' : undefined;
}
/** Seconds per T/R period: WSJT-X's own figure when it sends one, else the mode's. */
const PERIOD_S: Record<string, number> = { FT8: 15, FT4: 7.5, JT65: 60, JT9: 60, Q65: 60, FST4: 60, WSPR: 120, MSK144: 15 };

/**
 * The period clock: where we are in the current T/R period, as WSJT-X's progress bar shows it. Periods start on the
 * UTC minute, so it is the computer's clock (which WSJT-X needs within a second anyway) modulo the period.
 */
function PeriodClock({ mode, periodS, transmitting }: { mode: string; periodS: number | null | undefined; transmitting: boolean }) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => { const t = setInterval(() => setNow(Date.now()), 100); return () => clearInterval(t); }, []);
  const len = (periodS && periodS > 0 ? periodS : PERIOD_S[mode] ?? 15) * 1000;
  const into = now % len;
  const left = Math.ceil((len - into) / 1000);
  const even = Math.floor(now / len) % 2 === 0;
  const color = transmitting ? '#D6001C' : '#0070E0';
  return (
    <div title={`${mode} period: ${len / 1000} s. This one is ${even ? 'even (1st)' : 'odd (2nd)'}.`} style={{ display: 'flex', alignItems: 'center', gap: 8, minWidth: 190 }}>
      <span className="m" style={{ fontSize: 13, fontWeight: 600, color, width: 30, textAlign: 'right' }}>{left}s</span>
      <div style={{ flex: 1, height: 8, background: 'var(--soft)', borderRadius: 4, overflow: 'hidden', minWidth: 100 }}>
        <div style={{ width: `${(into / len) * 100}%`, height: '100%', background: color, transition: 'width 100ms linear' }} />
      </div>
      <span className="m" style={{ fontSize: 11, color: 'var(--muted)' }}>{even ? '1st' : '2nd'}{transmitting ? ' · TX' : ''}</span>
    </div>
  );
}
const big = (d: WDecode) => d.needed === 'entity' || d.needed === 'grid';
/** You, then a new DXCC or grid; a new band, call or mode only on a CQ (on every reply it would be noise). */
const tagOf = (d: WDecode): [string, string] | null =>
  d.toMe ? ['You', 'chip ok'] : big(d) ? [NEEDED_LABEL[d.needed!], 'chip info'] : d.needed && d.cq ? [NEEDED_LABEL[d.needed], 'chip'] : null;
/** A decode's text with the sending call as a QRZ link (also inside <> for a hashed call); the rest stays text. */
function Message({ d, muted }: { d: WDecode; muted?: boolean }) {
  if (!d.call) return <>{d.message}</>;
  return <>{d.message.split(/(\s+)/).map((tok, i) => (tok.replace(/[<>]/g, '') === d.call ? <CallLink key={i} call={d.call!} style={{ fontWeight: 'inherit', ...(muted ? { color: 'inherit' } : {}) }} /> : tok))}</>;
}

/** A row that opens a QSO: a div, so the call inside can be its own link. */
function QsoRow({ id, children, style, className }: { id: number; children: React.ReactNode; style: React.CSSProperties; className?: string }) {
  const { go } = useRouter();
  return (
    <div role="link" tabIndex={0} className={className ? `click ${className}` : 'click'} onClick={() => go(`/qso/${id}`)} onKeyDown={(e) => { if (e.key === 'Enter') go(`/qso/${id}`); }}
      style={{ cursor: 'pointer', color: 'var(--ink)', ...style }}>{children}</div>
  );
}

/** A click answers a CQ or a station opening a QSO with you; never a late R-report, RR73 or 73 (that would key the radio for nothing). */
const canAnswer = (d: WDecode) => !!d.call && !d.notForMe && (d.cq || (d.toMe && opensQso(d.message)));

/**
 * Run the station from the page: WSJT-X's mode (a Configure message), the band (the active rig tunes to that mode's
 * standard dial frequency in data mode, and WSJT-X follows the rig), power in watts, and a CQ (free text, sent at the
 * next period). Nothing here needs a click in WSJT-X.
 */
/** Mode and band, in the page header: the two things changed most. */
function ModeBand({ inst, rig, act }: { inst: WInstance; rig: ReturnType<typeof useRigState>; act: (p: Promise<void>, ok: string | (() => string)) => Promise<void> }) {
  const st = inst.status;
  const mode = st?.mode && WSJTX_MODES.includes(st.mode) ? st.mode : (st?.mode ?? 'FT8');
  // Hold the picked band until WSJT-X reports the new dial (it polls the rig about once a second)
  const [want, setWant] = useState<{ band: string; at: number } | null>(null);
  const reported = st ? bandOf(st.dialHz) : null;
  const band = want && want.band !== reported && Date.now() - want.at < 8000 ? want.band : reported;
  const bands = Object.keys(DIAL[mode] ?? DIAL.FT8!);
  const rigOk = rig?.status === 'online';
  const tune = (b: string) => {
    const hz = (DIAL[mode] ?? DIAL.FT8!)[b];
    if (!hz) return;
    setWant({ band: b, at: Date.now() });
    let extra = '';
    void act(rigsApi.set('active', { freq: hz, mode: 'PKTUSB' }).then((st) => { extra = st.notice ? ` ${st.notice}` : ''; }, (e: Error) => { setWant(null); throw e; }), () => `Radio tuned to ${dial(hz)} (${b} ${mode}).${extra}`);
  };
  return (
    <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
        <select className="inp" aria-label="WSJT-X mode" value={mode} disabled={!inst.online} style={{ fontWeight: 600 }}
          onChange={(e) => void act(wsjtxApi.configure(inst.id, e.target.value), `WSJT-X switched to ${e.target.value}.`)}>
          {[...new Set([mode, ...WSJTX_MODES])].map((m) => <option key={m}>{m}</option>)}
        </select>
        <select className="inp" aria-label="Band" value={band ?? ''} disabled={!rigOk} style={{ fontWeight: 600 }} onChange={(e) => tune(e.target.value)}>
          {!band && <option value="">{st ? dial(st.dialHz) : 'Band'}</option>}
          {bands.map((b) => <option key={b} value={b}>{b}</option>)}
        </select>
    </div>
  );
}

function Controls({ inst, rig, watts, setWatts, act }: {
  inst: WInstance; rig: ReturnType<typeof useRigState>; watts: string; setWatts: (v: string) => void;
  act: (p: Promise<void>, ok: string | (() => string)) => Promise<void>;
}) {
  const st = inst.status;
  const rigOk = rig?.status === 'online';
  const myCall = st?.deCall ?? '';
  const cq = myCall ? `CQ ${myCall} ${(st?.deGrid ?? '').slice(0, 4)}`.trim() : '';
  const row: React.CSSProperties = { display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' };
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
      <form style={row} onSubmit={(e) => { e.preventDefault(); const w = Number(watts); void act(rigsApi.set('active', { power: w }).then(() => setWatts('')), `Power set to ${w} W.`); }}>
        <span className="lbl" style={{ width: 52 }}>POWER</span>
        <span className="m" style={{ fontSize: 14, fontWeight: 600, minWidth: 48 }}>{rig?.power !== undefined ? `${rig.power} W` : '–'}</span>
        <input className="inp m" aria-label="Power in watts" inputMode="numeric" placeholder="W" value={watts} disabled={!rigOk}
          onChange={(e) => setWatts(e.target.value.replace(/[^0-9]/g, ''))} style={{ width: 70 }} />
        <button className="btn" type="submit" disabled={!rigOk || !watts}>Set</button>
        {!rigOk && <span style={{ fontSize: 12, color: 'var(--muted)' }}>Radio not reachable: {rig?.error ?? rig?.status ?? 'no active rig'}</span>}
      </form>
      <div style={row}>
        <button className="btn bp" disabled={!inst.online || !cq} title={cq ? `Sends "${cq}" from the next period, until a station answers or you halt` : 'WSJT-X has not said its callsign yet'}
          onClick={() => { let how: string | undefined; void act(wsjtxApi.freeText(inst.id, cq, true).then((r) => { how = r.enableTx; }),
            () => how === 'click' ? `${cq} is set, but Enable Tx is off in WSJT-X and the PC helper is not running: click Enable Tx there.`
              : `Calling ${cq}${how === 'helper' ? ' (Enable Tx turned on in WSJT-X)' : ''}. Answer a caller from the list; Halt TX stops it.`); }}>Call CQ</button>
        <span style={{ fontSize: 12, color: 'var(--muted)' }}>{cq ? `"${cq}"` : ''}</span>
        <button className="btn" disabled={!inst.online || !inst.status} title="Posts one spot of your signal (dial plus audio offset) to the DX cluster: at most once per band every 15 minutes"
          onClick={() => { const s = inst.status!; let msg = ''; void act(spotMe(s.dialHz + s.txDf, s.mode).then((r) => {
            msg = r.result === 'echo' ? `Spotted: ${r.sent.slice(3)}. The cluster shows it.`
              : r.result === 'refused' ? `The cluster refused the spot: ${r.reply.at(-1) ?? ''}`
              : `Sent "${r.sent}"; the cluster did not echo it back${r.reply.length ? ` (it said: ${r.reply.at(-1)})` : ''}.`; }), () => msg); }}>Spot me</button>
      </div>
    </div>
  );
}

export default function Digital() {
  const [data, setData] = useState<WsjtxReply | null>(null);
  const [err, setErr] = useState('');
  const [pick, setPick] = useState<string | null>(null);
  // remembered in the browser, so leaving the page and coming back keeps them
  const [highlight, setHighlightRaw] = useState(() => localStorage.getItem('digital.highlight') !== '0');
  const [cqOnly, setCqOnlyRaw] = useState(() => localStorage.getItem('digital.cqOnly') === '1');
  const setHighlight = (v: boolean) => { setHighlightRaw(v); localStorage.setItem('digital.highlight', v ? '1' : '0'); };
  const setCqOnly = (v: boolean) => { setCqOnlyRaw(v); localStorage.setItem('digital.cqOnly', v ? '1' : '0'); };
  // only stations that would add something: a new or unconfirmed DXCC entity or state (calls to us always show)
  const [needOnly, setNeedOnlyRaw] = useState(() => localStorage.getItem('digital.needOnly') === '1');
  const setNeedOnly = (v: boolean) => { setNeedOnlyRaw(v); localStorage.setItem('digital.needOnly', v ? '1' : '0'); };
  const [note, setNoteRaw] = useState('');
  const toasts = useToasts();
  const setNote = (t: string) => { setNoteRaw(t); if (t) toasts.push(t, /refused|could not|failed|error|not /i.test(t) ? 'warn' : 'info'); };
  const [free, setFree] = useState('');
  const [watts, setWatts] = useState('');
  // Simple: click a CQ and let it run. Advanced: every WSJT-X control. Remembered in this browser.
  const [advanced, setAdvanced] = useState(() => localStorage.getItem('digital.advanced') === '1');
  const toggleAdvanced = (v: boolean) => { setAdvanced(v); localStorage.setItem('digital.advanced', v ? '1' : '0'); };
  const rig = useRigState('active');
  // the last few QSOs of any mode, at the foot of the page; a new one slides in and glows for a few seconds
  const ft8 = usePoll(() => api.qsos({ limit: 5 }), [], 15_000);
  const seenIds = useRef<Set<number> | null>(null);
  const freshTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const [fresh, setFresh] = useState<Set<number>>(new Set());
  useEffect(() => {
    if (!ft8.data) return;
    const ids = ft8.data.rows.map((q) => q.id);
    const prev = seenIds.current;
    seenIds.current = new Set(ids);
    if (!prev) return;
    const n = ids.filter((i) => !prev.has(i));
    if (!n.length) return;
    // the timer lives in a ref, not an effect cleanup: the next poll must not cancel it and leave the glow on
    setFresh(new Set(n));
    clearTimeout(freshTimer.current);
    freshTimer.current = setTimeout(() => setFresh(new Set()), 4000);
  }, [ft8.data]);
  useEffect(() => () => clearTimeout(freshTimer.current), []);
  const [pending, setPending] = useState<WPending[]>([]);
  const loadPending = () => wsjtxApi.pending().then(setPending, () => {});
  useEffect(() => { void loadPending(); const t = setInterval(loadPending, 15_000); return () => clearInterval(t); }, []);

  // Poll with `since`: only new decodes come back, merged here; a server restart (new boot) fetches everything again
  const held = useRef<{ boot?: string; since: number; decodes: Map<string, WDecode[]> }>({ since: 0, decodes: new Map() });
  useEffect(() => {
    let live = true;
    const load = () => {
      const h = held.current;
      return wsjtxApi.get(h.since).then((d) => {
        if (!live) return;
        if (h.since && d.boot !== h.boot) { held.current = { since: 0, decodes: new Map() }; return; }
        const decodes = new Map<string, WDecode[]>();
        const instances = d.instances.map((i) => {
          const first = i.firstSeq ?? Infinity;
          const all = [...(h.since ? h.decodes.get(i.id) ?? [] : []), ...i.decodes].filter((x) => x.seq >= first).slice(-400);
          decodes.set(i.id, all);
          return { ...i, decodes: all };
        });
        held.current = { boot: d.boot, since: Math.max(h.since, ...d.instances.map((i) => i.lastSeq)), decodes };
        setData({ ...d, instances }); setErr('');
      }, (e: Error) => { if (live) setErr(e.message); });
    };
    void load();
    const t = setInterval(load, 500); // fast: an answer has about 2 s between the end of decoding and our next period
    return () => { live = false; clearInterval(t); };
  }, []);

  // the award sets arrive with every full fetch; keep the last ones
  const [awards, setAwards] = useState<WsjtxReply['awards']>();
  useEffect(() => { if (data?.awards) setAwards(data.awards); }, [data]);
  const inst: WInstance | undefined = data?.instances.find((i) => i.id === pick) ?? data?.instances[0];
  // WSJT-X just logged one: show it now, not at the next 15 s poll
  const loggedN = inst?.logged.length ?? 0;
  useEffect(() => { if (loggedN) ft8.reload(); }, [loggedN]); // eslint-disable-line react-hooks/exhaustive-deps
  const st = inst?.status ?? null;
  const act = (p: Promise<void>, ok: string | (() => string)) => p.then(() => setNote(typeof ok === 'function' ? ok() : ok), (e: Error & { status?: number }) => setNote(
    e.status === 403 || /\b403\b|forbidden/i.test(e.message)
      ? 'Refused (403): the server takes changes only from the home network, and this browser is coming in through Tailscale (the Pi), so nothing was sent.'
      : e.message));
  const pS = inst?.periodS ?? (st?.mode === 'FT4' ? 7.5 : 15);
  const [tick, setTick] = useState(() => Date.now());
  useEffect(() => { const t = setInterval(() => setTick(Date.now()), 500); return () => clearInterval(t); }, []);
  /** Seconds left to answer a decode in the next period; 0 once it is too late. */
  const left = (d: WDecode) => Math.max(0, Math.ceil((answerDeadline(d.utc, pS, tick) - tick) / 1000));
  const workingNow = (d: WDecode) => {
    if (!d.cq || !d.call) return null;
    const x = working.get(d.call.toUpperCase());
    return x && x.t > periodStart(d.utc, tick) && x.other !== st?.deCall?.toUpperCase() ? x.other : null;
  };
  // any decode that opens a QSO can be answered: before our slot starts it goes out now, later WSJT-X sends it at the
  // next slot opposite theirs (an older call to us queues for the next cycle)
  const answerable = (d: WDecode) => canAnswer(d) && !workingNow(d);
  // in a QSO with someone (Enable Tx on, a message to them, not a CQ): the countdown for anyone else is noise
  const busyWith = st && (st.txEnabled || st.transmitting) && st.dxCall && !st.txMessage.trim().toUpperCase().startsWith('CQ') ? st.dxCall.replace(/[<>]/g, '').toUpperCase() : null;
  const answer = (d: WDecode) => { if (inst && answerable(d)) void act(wsjtxApi.reply(inst.id, d.seq), left(d) > 0 ? `Answering ${d.call} now.` : `Answering ${d.call} at the next slot.`); };

  // The last four periods, newest first
  const sent = inst?.sent ?? [];
  // the last four periods, ours (we transmitted, so decoded nothing) included, oldest first
  // a band change starts the list afresh (the server notes when the band last changed)
  const bandSince = inst?.bandSince ? Date.parse(inst.bandSince) : 0;
  const onBand = (inst?.decodes ?? []).filter((d) => !bandSince || Date.parse(d.at) >= bandSince);
  const periods = [...new Set([...onBand.map((d) => d.utc), ...sent.filter((x) => !bandSince || x.at === undefined || Date.parse(x.at) >= bandSince).map((x) => x.utc)])]
    .sort((a, b) => periodStart(a) - periodStart(b)).slice(-4);
  const recent = onBand.filter((d) => periods.includes(d.utc));
  // Who each station is working now: its latest report, R-report or grid to another call ("K1XYZ K9ABC -05"), unless
  // it called CQ again after that. A CQ row from before then gets "→ working K1XYZ" and no answer.
  const working = useMemo(() => {
    const out = new Map<string, { other: string; t: number }>();
    const ord = [...recent].sort((a, b) => periodStart(a.utc, tick) - periodStart(b.utc, tick));
    for (const d of ord) {
      const w = d.message.trim().toUpperCase().replace(/[<>]/g, '').split(/\s+/);
      const t = periodStart(d.utc, tick);
      if (w[0] === 'CQ') { const from = d.call?.toUpperCase(); if (from) out.delete(from); continue; }
      if (w.length < 3) continue;
      const last = w.at(-1)!;
      if (last === 'RR73' || !(/^R?[+-]\d{2}$/.test(last) || /^[A-R]{2}\d{2}$/.test(last))) continue;
      out.set(w[1]!, { other: w[0]!, t });
    }
    return out;
  }, [recent, Math.floor(tick / 15000)]);
  // the last grid each station sent: reports, RR73 and 73 carry none, so the distance would go blank mid-QSO
  const gridOf = new Map<string, string>();
  for (const d of inst?.decodes ?? []) if (d.call && d.grid) gridOf.set(d.call, d.grid);
  const periodsNewest = [...periods].reverse();
  // newest period first, each period in WSJT-X's own order (by audio frequency)
  const rows = periodsNewest.flatMap((u) => recent.filter((d) => d.utc === u && (!cqOnly || d.toMe || (d.cq && !workedHere(d) && !d.notForMe))
    && (!needOnly || d.toMe || d.needed === 'entity' || awardChips(d, inst?.who?.[d.call ?? ''], awards).length > 0)).sort((a, b) => a.df - b.df));

  return (
    <>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Digital</h1>
        {data && data.instances.length > 1 && <Seg label="WSJT-X instance" value={inst!.id} options={data.instances.map((i) => ({ value: i.id, label: i.id }))} onChange={setPick} />}
        <Seg label="Detail" value={advanced ? 'a' : 's'} options={[{ value: 's', label: 'Simple' }, { value: 'a', label: 'Advanced' }]} onChange={(v) => toggleAdvanced(v === 'a')} />
        <div style={{ flex: 1 }} />
        {inst ? (
          <>
            <span className={inst.online ? 'chip ok' : 'chip warn'}><span style={{ width: 6, height: 6, borderRadius: '50%', background: inst.online ? 'var(--green)' : '#C77700' }} />{inst.id}{inst.version ? ` ${inst.version}` : ''}{inst.online ? '' : ' · not heard for a minute'}</span>
            {st && <PeriodClock mode={st.mode} periodS={inst.periodS ?? (st.mode === 'FT4' ? 7.5 : st.trPeriod)} transmitting={st.transmitting} />}
            <ModeBand inst={inst} rig={rig} act={act} />
            {st && <span className="chip m">{dial(st.dialHz)}</span>}
            <button className="btn br" disabled={!inst.online} onClick={() => void act(wsjtxApi.halt(inst.id), 'Halt TX sent to WSJT-X.')}>Halt TX</button>
          </>
        ) : <span className="chip">WSJT-X not linked</span>}
      </header>

      {err && <div role="alert" className="soft" style={{ padding: '8px 12px', fontSize: 13 }}>Could not reach the server: {err}</div>}
      {toasts.view}
      <Confirmations inst={inst} push={toasts.push} />

      {pending.length > 0 && <Held list={pending} reload={loadPending} setNote={setNote} />}

      {data && !inst && <Setup port={data.listening.port} error={data.listening.error} host={data.listening.advertise} lastHeard={data.lastHeard ?? null} />}

      {inst && (
        <>
          {advanced && <Passband decodes={recent} sent={sent} periods={periods} rxDf={st?.rxDf} txDf={st?.txDf} onPick={answer} answerable={answerable}
            onSetRx={advanced && inst?.online ? (hz) => void act(wsjtxApi.configure(inst.id, { rxDf: hz }), `Rx offset ${hz} Hz.`) : undefined} />}

          {inst.callers && inst.callers.length > 0 && <Callers inst={inst} answer={answer} answerable={answerable} />}

          <RadioPart style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
            <section className="card" aria-label="Band activity" style={{ flex: '1 1 560px', minWidth: 0, overflow: 'hidden' }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '12px 14px 6px', flexWrap: 'wrap' }}>
                <h2>Band activity</h2>{inst.band && <span className="chip">{inst.band.toLowerCase()}</span>}<div style={{ flex: 1 }} />
                <span style={{ display: 'flex', gap: 10, fontSize: 11, color: 'var(--muted)', alignItems: 'center' }} aria-label="Colors">
                  {([['#E8F5EB', 'CQ'], ['#C9E9D2', 'DX CQ'], ['#FAD4D4', 'To you'], ['#E4EEFD', 'Needed'], ['#E6E7EA', 'Worked on this band']] as const).map(([c, t]) => (
                    <span key={t} style={{ display: 'flex', gap: 4, alignItems: 'center' }}><span style={{ width: 10, height: 10, borderRadius: 3, background: c, border: '1px solid var(--line)' }} />{t}</span>))}
                </span>
                <label style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--ink2)' }}><input type="checkbox" checked={highlight} onChange={(e) => setHighlight(e.target.checked)} />Highlight needed</label>
                <label style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--ink2)' }}><input type="checkbox" checked={cqOnly} onChange={(e) => setCqOnly(e.target.checked)} />CQ not worked, and calls to me</label>
                <label style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--ink2)' }} title="Only a new or LoTW-unconfirmed DXCC entity or state, plus calls to you"><input type="checkbox" checked={needOnly} onChange={(e) => setNeedOnly(e.target.checked)} />New or unconfirmed only</label>
              </div>
              <div style={{ overflowX: 'auto' }}>
                {rows.length === 0 ? <div className="empty">{'No decodes yet. They show here at the end of each period (every 15 s for FT8). Clearing band activity in WSJT-X empties this list too.'}</div> : (
                  <table>
                    <thead><tr><th>UTC</th><th>dB</th>{advanced && <><th>DT</th><th>Hz</th></>}<th style={{ width: '45%' }}>Message</th><th style={{ width: '17%' }}>Name</th><th style={{ width: '38%' }}>Location</th><th style={{ minWidth: 92, textAlign: 'right' }}>Distance</th><th /><th style={{ width: 92, minWidth: 92 }} /></tr></thead>
                    <tbody>
                      {periodsNewest.map((u, p) => {
                        const mine = sent.filter((x) => x.utc === u);
                        const ds = rows.filter((x) => x.utc === u);
                        if (!mine.length && !ds.length) return null;
                        return [
                          <tr key={`p${u}`} aria-hidden="true">
                            <td colSpan={advanced ? 10 : 8} className="m" style={{ background: p === 0 ? '#EAF2FF' : '#F1F2F4', color: p === 0 ? '#0058B0' : 'var(--muted)', fontSize: 11, fontWeight: 600, padding: '3px 10px', borderTop: p ? '2px solid var(--line)' : undefined }}>
                              {fmtUtc(u)}{p === 0 ? ' · latest' : ''} · {mine.length ? 'you transmitted' : `${ds.length} decodes`}
                            </td>
                          </tr>,
                          ...mine.map((x, k) => (
                            <tr key={`s${u}${k}`} style={{ background: '#FFF0F0', opacity: p === 0 ? 1 : 0.62 }}>
                              <td className="m" style={{ color: '#B0001A' }}>{u}</td>
                              <td className="m" style={{ color: '#B0001A', fontWeight: 600 }}>TX</td>
                              {advanced && <><td /><td className="m">{x.df}</td></>}
                              <td className="m" colSpan={6} style={{ color: '#B0001A', fontWeight: 600 }}>You: {x.message}</td>
                            </tr>
                          )),
                          ...ds.map((d) => {
                            const tag = tagOf(d);
                            const hi = d.toMe || (highlight && big(d));
                            const late = canAnswer(d) && left(d) === 0;
                            return (
                          <tr key={d.seq} className={answerable(d) ? 'click' : undefined} title={answerable(d) ? `Answer ${d.call}` : late ? 'Too late to answer this one in the next period' : undefined} onClick={() => answer(d)}
                            tabIndex={answerable(d) ? 0 : undefined} onKeyDown={(e) => { if (e.key === 'Enter') answer(d); }}
                            style={{ background: rowColor(d, hi, p), opacity: late ? 0.4 : p === 0 ? 1 : 0.62, color: workedHere(d) && !d.toMe ? '#8E939B' : undefined }}>
                            <td className="m" style={{ color: 'var(--muted)' }}>{d.utc}</td>
                            <td className="m">{d.snr > 0 ? `+${d.snr}` : d.snr}</td>
                            {advanced && <><td className="m" style={{ color: 'var(--muted)' }}>{d.dt.toFixed(1)}</td>
                            <td className="m">{d.df}</td></>}
                            <td className="m" style={{ fontWeight: hi ? 600 : 400, color: d.lowConfidence ? 'var(--muted)' : undefined }}>{<Message d={d} muted={workedHere(d) && !d.toMe} />}</td>
                            {(() => {
                              const w = d.call ? inst.who?.[d.call] : undefined;
                              const c: React.CSSProperties = { fontSize: 12, color: workedHere(d) && !d.toMe ? '#8E939B' : 'var(--ink2)', whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis', maxWidth: 0 };
                              return <>
                                <td style={c} title={w?.name}>{w?.name ?? ''}</td>
                                <td style={c} title={w?.place}>{w?.place ?? ''}</td>
                                <td className="m" style={{ ...c, maxWidth: undefined, textAlign: 'right' }} title={(d.grid ?? gridOf.get(d.call ?? '')) || undefined}>{gridPath(st?.deGrid, d.grid ?? gridOf.get(d.call ?? '') ?? null)}</td>
                              </>;
                            })()}
                            <td style={{ whiteSpace: 'nowrap' }}><span style={{ display: 'inline-flex', gap: 4 }}>
                              {tag && !(workedHere(d) && !d.toMe) && !(tag[0] === NEEDED_LABEL.entity && awardChips(d, inst.who?.[d.call ?? ''], awards).some(([t]) => t === 'New DXCC')) ? <span className={tag[1]}>{tag[0]}</span> : workedHere(d) && !d.toMe ? <span className="chip" style={{ color: '#A3A8B0' }} title={`You have worked ${d.call} on this band`}>Worked</span> : null}
                              {awardChips(d, inst.who?.[d.call ?? ''], awards).map(([t, c, title]) => <span key={t} className={c} title={title}>{t}</span>)}
                              {d.notForMe && <span className="chip" style={{ color: '#8E939B' }} title={d.notForMe}>not for you</span>}
                              {workingNow(d) && <span className="chip" style={{ color: '#0058B0', background: '#E6F0FB' }} title={`${d.call} is now in a QSO with ${workingNow(d)}`}>→ working {workingNow(d)}</span>}
                            </span></td>
                            <td style={{ width: 92, minWidth: 92, textAlign: 'right', whiteSpace: 'nowrap' }}>
                              {answerable(d) && (!busyWith || busyWith === d.call) && (left(d) > 0
                                ? <span className="chip m" style={{ color: '#B0001A' }} title="Time left before your slot starts: click to answer now">answer · {left(d)} s</span>
                                : <span className="chip m" style={{ color: '#5B6470' }} title="Too late for this slot: a click queues the answer for the next one">answer next</span>)}
                            </td>
                          </tr>
                            );
                          }),
                        ];
                      })}
                    </tbody>
                  </table>
                )}
              </div>
            </section>

            <div style={{ flex: '0 1 380px', minWidth: 300, display: 'flex', flexDirection: 'column', gap: 16 }}>
              <section className="card" aria-label="Current QSO" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                  <h2>In QSO</h2>
                  {st?.dxCall ? <CallLink call={st.dxCall} style={{ fontSize: 15, color: '#0058B0' }} /> : <span style={{ fontSize: 15, fontWeight: 600, color: 'var(--muted)' }}>nobody yet</span>}
                  {st?.dxGrid && <span className="chip m">{st.dxGrid}</span>}<div style={{ flex: 1 }} />
                  {st && <span className={st.transmitting ? 'chip bad' : st.txEnabled ? 'chip warn' : 'chip'}>{st.transmitting ? 'Transmitting' : st.txEnabled ? 'TX enabled' : 'TX off'}</span>}
                </div>
                {st && (
                  <div className="m" style={{ background: 'var(--soft)', borderRadius: 10, padding: '10px 12px', fontSize: 12, lineHeight: 1.7, color: 'var(--ink2)' }}>
                    {advanced ? <div>RX {st.rxDf} Hz · TX {st.txDf} Hz{st.report ? ` · report ${st.report}` : ''}</div> : st.report ? <div>Report {st.report}</div> : null}
                    {st.txMessage && (st.txEnabled || st.transmitting ? <div style={{ color: '#B0001A' }}>Next: {st.txMessage}</div> : <div style={{ color: 'var(--muted)' }}>Queued, TX off: {st.txMessage}</div>)}
                    {st.txWatchdog && <div style={{ color: '#9A3D00' }}>The TX watchdog stopped transmitting.</div>}
                    {advanced && st.config && <div style={{ color: 'var(--muted)' }}>Configuration {st.config}{st.deCall ? <> · <CallLink call={st.deCall} style={{ fontWeight: 400 }} /> {st.deGrid}</> : ''}</div>}
                  </div>
                )}
                {inst.stalledS ? <div role="alert" style={{ fontSize: 12, fontWeight: 600, color: '#9B0013', background: '#FDE4E4', borderRadius: 8, padding: '6px 10px' }}>WSJT-X has not decoded for {inst.stalledS} s. If Monitor is on, its audio from the radio has stalled (waterfall frozen): restart WSJT-X on the computer. If you turned Monitor off, turn it on again.</div> : null}
                {inst.notice && Date.now() - Date.parse(inst.notice.at) < (inst.notice.level === 'bad' ? 600_000 : 120_000) && <div role={inst.notice.level === 'bad' ? 'alert' : 'status'} style={{ fontSize: 12, fontWeight: inst.notice.level === 'bad' ? 600 : 400, color: inst.notice.level === 'bad' ? '#9B0013' : '#9A3D00', background: inst.notice.level === 'bad' ? '#FDE4E4' : '#FFF4E5', borderRadius: 8, padding: '6px 10px' }}>{inst.notice.text}</div>}
                {inst.notices && inst.notices.length > 0 && (
                  <details style={{ fontSize: 12, color: 'var(--ink2)' }}>
                    <summary style={{ cursor: 'pointer', color: 'var(--muted)' }}>What the server did ({inst.notices.length})</summary>
                    <div style={{ display: 'flex', flexDirection: 'column', gap: 3, marginTop: 6 }}>
                      {inst.notices.map((n, i) => <div key={i}><span className="m" style={{ color: 'var(--muted)' }}>{n.at.slice(11, 19)}</span> <span style={{ color: n.level === 'bad' ? '#9B0013' : n.level === 'warn' ? '#9A3D00' : undefined }}>{n.text}</span></div>)}
                    </div>
                  </details>
                )}
                {inst.meter && Date.now() - Date.parse(inst.meter.at) < 300_000 && (inst.meter.swr !== null || inst.meter.fwd !== null) && (() => {
                  const m = inst.meter!, lim = data!.swr, peak = m.peakSwr ?? m.swr;
                  const tone = peak === null ? 'chip' : peak >= lim.stop ? 'chip bad' : peak >= lim.warn ? 'chip warn' : 'chip ok';
                  return (
                    <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap', fontSize: 12 }}>
                      <span className="lbl" style={{ width: 52 }}>{st?.transmitting ? 'TX NOW' : 'LAST TX'}</span>
                      {m.fwd !== null && <span className="chip m">{m.fwd} W out</span>}
                      {peak !== null && <span className={tone + ' m'} title={`Warns at ${lim.warn}, stops TX at ${lim.stop}`}>SWR {(st?.transmitting ? m.swr ?? peak : peak).toFixed(1)}{peak >= lim.warn ? (peak >= lim.stop ? ' stopped' : ' high') : ''}</span>}
                      {m.alc !== null && <span className={m.alc > 0.3 ? 'chip warn m' : 'chip m'} title="ALC: near zero is a clean signal; the drive is set automatically to keep it there">ALC {Math.round(m.alc * 100)}%</span>}
                      {data?.audio?.helper && data.audio.volume !== null
                        ? <span className="chip m" title={data.audio.reason ? `Last change: ${data.audio.reason}` : 'Set automatically from the ALC reading'}>drive {Math.round(data.audio.volume * 100)}% auto</span>
                        : <span className="chip warn" title="The helper on the WSJT-X computer that sets the audio level is not running">drive: helper off</span>}
                    </div>
                  );
                })()}
                <Controls inst={inst} rig={rig} watts={watts} setWatts={setWatts} act={act} />
                {advanced && <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
                  <span className="lbl" style={{ width: 52 }}>CALLS</span>
                  <select className="inp" aria-label="Calls before giving up" value={data?.triesLimit ?? 1} onChange={(e) => void act(wsjtxApi.setTries(Number(e.target.value)), Number(e.target.value) ? `A station that does not answer gets ${e.target.value} call${e.target.value === '1' ? '' : 's'}.` : 'WSJT-X keeps calling until its watchdog.')}>
                    {[1, 2, 3, 4, 6].map((x) => <option key={x} value={x}>{x} then stop</option>)}<option value={0}>keep calling</option>
                  </select>
                  <span style={{ fontSize: 11, color: 'var(--muted)' }}>{inst.tries && inst.tries.n ? `${inst.tries.call}: ${inst.tries.n} sent${inst.tries.stopped ? ', stopped' : ''}` : 'the exchange itself stays automatic'}</span>
                </div>}
                {advanced && <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
                  <span className="lbl" style={{ width: 52 }}>SWR</span>
                  <select className="inp" aria-label="SWR guard" value={`${data!.swr.warn},${data!.swr.stop}`} onChange={(e) => { const [w, x] = e.target.value.split(',').map(Number); void act(wsjtxApi.setSwr(w!, x!), `Warn at SWR ${w}, stop TX at ${x}.`); }}>
                    {[[1.5, 2], [2, 2.5], [2, 3], [2.5, 3], [3, 4]].map(([w, x]) => <option key={`${w},${x}`} value={`${w},${x}`}>warn {w}, stop {x}</option>)}
                  </select>
                  <span style={{ fontSize: 11, color: 'var(--muted)' }}>read from the radio during every transmission</span>
                </div>}
                {advanced && <WsjtxSettings inst={inst} act={act} />}
                <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                  <button className="btn" disabled={!inst.online} onClick={() => void act(wsjtxApi.halt(inst.id, true), 'Auto TX turned off in WSJT-X.')}>Stop auto TX</button>
                  <button className="btn br" disabled={!inst.online} onClick={() => void act(wsjtxApi.halt(inst.id), 'Halt TX sent to WSJT-X.')}>Halt TX now</button>
                </div>
                {advanced && <form style={{ display: 'flex', gap: 6 }} onSubmit={(e) => { e.preventDefault(); const t = free.toUpperCase(); void act(wsjtxApi.freeText(inst.id, t, true).then(() => {}), `Free text "${t}" queued in WSJT-X.`).then(() => setFree('')); }}>
                  <input className="inp m" aria-label="Free text message" maxLength={13} placeholder="Free text, 13 characters" value={free} onChange={(e) => setFree(e.target.value.toUpperCase())} style={{ flex: 1 }} />
                  <button className="btn" type="submit" disabled={!inst.online || !free.trim()}>Send</button>
                </form>}
              </section>

              <HeardCard band={inst.band} mode={st?.mode} />
              {advanced && st && <ModeCard mode={st.mode} />}
              {advanced && <section className="card" aria-label="WSJT-X status" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 8 }}>
                <h2>WSJT-X status</h2>
                <WsjtxStatus inst={inst} />
              </section>}
              {/* the right column has the free space on a busy band: recent contacts (and anything held) at its foot */}
              {RecentFt8()}

            </div>
          </RadioPart>
        </>
      )}

      {!inst && RecentFt8()}
    </>
  );

  function RecentFt8() {
    return (
      <section className="card" aria-label="Recent contacts" style={{ padding: '10px 14px', display: 'flex', flexDirection: 'column', gap: 2, maxWidth: inst ? undefined : 720 }}>
        <div style={{ display: 'flex', alignItems: 'center' }}><h2 style={{ fontSize: 13, margin: 0 }}>Recent contacts</h2><div style={{ flex: 1 }} /><a href="/logbook" style={{ fontSize: 12 }}>{ft8.data ? `All ${ft8.data.total.toLocaleString('en-US')} QSOs` : 'Logbook'}</a></div>
        {inst?.logged.filter((l) => !l.id).map((l, i) => <div key={`held${i}`} style={{ fontSize: 12, color: '#9A3D00' }}><CallLink call={l.call} /> held, not logged yet: {l.error}</div>)}
        {ft8.error ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>Could not load: {ft8.error}</div>
          : !ft8.data ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>Loading…</div>
          : ft8.data.rows.length === 0 ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>No contacts in the log yet.</div>
          : ft8.data.rows.map((q) => {
            const parts = [rst(q), q.fields.TX_PWR ? `${Math.round(Number(q.fields.TX_PWR))} W` : '', q.fields.MY_ANTENNA ?? ''].filter(Boolean);
            return (
              <QsoRow key={q.id} id={q.id} className={fresh.has(q.id) ? 'qso-new' : undefined} style={{ fontSize: 12, lineHeight: '18px', display: 'flex', justifyContent: 'space-between', gap: 10, padding: '0 6px', borderRadius: 5 }}>
                <span><CallLink call={q.call} />{fresh.has(q.id) && <span className="chip ok" style={{ marginLeft: 6 }}>logged</span>}</span>
                <span style={{ color: 'var(--muted)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{[`${q.time.slice(11, 16)} UTC`, q.band.toLowerCase(), q.mode, ...parts].join(' · ')}</span>
              </QsoRow>
            );
          })}
      </section>
    );
  }
}

/** Where the decodes sit in the audio passband, the last four periods top to bottom, with RX and TX markers. */
function Passband({ decodes, sent, periods: oldestFirst, rxDf, txDf, onPick, onSetRx, answerable }: { decodes: WDecode[]; sent: { utc: string; message: string; df: number }[]; periods: string[]; rxDf?: number; txDf?: number; onPick: (d: WDecode) => void; onSetRx?: (hz: number) => void; answerable: (d: WDecode) => boolean }) {
  const periods = [...oldestFirst].reverse();
  const x = (hz: number) => `${Math.max(0, Math.min(98.5, (hz / 3000) * 100))}%`;
  const x0 = (hz: number) => `${Math.max(0, Math.min(80, (hz / 3000) * 100))}%`;
  return (
    <section className="card" aria-label="Passband" style={{ padding: '12px 14px 10px', display: 'flex', flexDirection: 'column', gap: 6 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <span className="lbl">PASSBAND · LAST {periods.length || 4} PERIODS, NEWEST ON TOP</span><div style={{ flex: 1 }} />
        {rxDf !== undefined && <span style={{ fontSize: 12, color: 'var(--muted)' }}>RX <span className="m" style={{ color: '#1E6B34', fontWeight: 600 }}>{rxDf.toLocaleString('en-US')} Hz</span> · TX <span className="m" style={{ color: '#B0001A', fontWeight: 600 }}>{(txDf ?? 0).toLocaleString('en-US')} Hz</span></span>}
      </div>
      <div title={onSetRx ? 'Click an empty spot to move the Rx offset there' : undefined}
        onClick={(e) => { if (!onSetRx || e.target !== e.currentTarget) return; const r = e.currentTarget.getBoundingClientRect(); onSetRx(Math.max(100, Math.min(3000, Math.round(((e.clientX - r.left) / r.width) * 3000 / 10) * 10))); }}
        style={{ position: 'relative', height: 132, borderRadius: 8, overflow: 'hidden', background: '#F4F7FB', border: '1px solid #E5EAF2', cursor: onSetRx ? 'crosshair' : undefined }}>
        {[33, 66, 99].map((y) => <div key={y} style={{ position: 'absolute', left: 0, right: 0, top: y, height: 1, background: '#E5EAF2' }} />)}
        {decodes.map((d) => {
          const row = periods.indexOf(d.utc);
          const strong = d.snr >= -5, weak = d.snr <= -18;
          return (
            <button key={d.seq} type="button" title={`${d.message} · ${d.snr} dB · ${d.df} Hz`} aria-label={d.message} onClick={() => onPick(d)}
              style={{ position: 'absolute', left: x(d.df), top: row * 33 + 6, width: 12, height: 21, padding: 0, borderRadius: 3, border: d.toMe ? '2px solid #C77700' : 'none', cursor: canAnswer(d) ? 'pointer' : 'default',
                opacity: canAnswer(d) && !answerable(d) ? 0.35 : 1,
                background: d.needed === 'entity' || d.needed === 'grid' ? '#0B5FC7' : strong ? '#4C93EA' : weak ? '#C9DDF6' : '#7FB2F0' }} />
          );
        })}
        {sent.filter((x) => periods.includes(x.utc)).map((x) => (
          <div key={`s${x.utc}`} title={`You: ${x.message}`} style={{ position: 'absolute', left: x0(x.df), top: periods.indexOf(x.utc) * 33 + 6, height: 21, display: 'flex', alignItems: 'center', gap: 4, pointerEvents: 'none' }}>
            <span style={{ width: 12, height: 21, borderRadius: 3, background: '#D70015' }} />
            <span className="m" style={{ fontSize: 11, fontWeight: 600, color: '#B0001A', background: 'rgba(255,255,255,.85)', padding: '0 3px', borderRadius: 3, whiteSpace: 'nowrap' }}>You: {x.message}</span>
          </div>
        ))}
        {periods.map((u, r) => <span key={`l${u}`} className="m" style={{ position: 'absolute', right: 4, top: r * 33 + 2, fontSize: 10, color: 'var(--muted)', pointerEvents: 'none' }}>{fmtUtc(u)}</span>)}
        {rxDf !== undefined && <div style={{ position: 'absolute', top: 0, bottom: 0, left: x(rxDf), width: 2, background: 'var(--green)' }} />}
        {txDf !== undefined && <div style={{ position: 'absolute', top: 0, bottom: 0, left: x(txDf), width: 2, background: '#D70015' }} />}
      </div>
      <div className="m" style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11, color: 'var(--muted)' }}>
        <span>0</span><span>500</span><span>1000</span><span>1500</span><span>2000</span><span>2500</span><span>3000 Hz</span>
      </div>
    </section>
  );
}

/**
 * QSOs WSJT-X logged that the server kept back: ones no live station profile took (retried after a profile is fixed),
 * and ones it never heard the station call for (Log anyway or Discard, one at a time).
 */
function Held({ list, reload, setNote }: { list: WPending[]; reload: () => void; setNote: (s: string) => void }) {
  const profile = list.filter((p) => p.kind !== 'unheard'), unheard = list.filter((p) => p.kind === 'unheard');
  const retry = (id?: number) => wsjtxApi.retry(id).then((r) => { setNote(r.logged ? `${r.logged} held QSO${r.logged === 1 ? '' : 's'} logged.` : 'Still no station profile takes them.'); reload(); }, (e: Error) => setNote(e.message));
  const logAnyway = (p: WPending) => wsjtxApi.logAnyway(p.id).then(() => { setNote(`${p.call} logged.`); reload(); }, (e: Error) => setNote(e.message));
  const discard = (p: WPending) => { if (confirm(`Discard the QSO with ${p.call}? It will not be logged.`)) void wsjtxApi.dropPending(p.id).then(() => { setNote(`${p.call} discarded.`); reload(); }, (e: Error) => setNote(e.message)); };
  const when = (p: WPending) => `${p.date.replace(/^(\d{4})(\d{2})(\d{2})$/, '$1-$2-$3')} ${p.time.replace(/^(\d{2})(\d{2}).*/, '$1:$2')} UTC · ${p.band.toLowerCase()} ${p.mode}${p.myGrid ? ` · from ${p.myGrid}` : ''}${p.stationCall ? ` as ${p.stationCall}` : ''}`;
  const small: React.CSSProperties = { height: 24, fontSize: 12, padding: '0 8px' };
  return (
    <section className="card" role="alert" aria-label="Held QSOs" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10, borderColor: '#F3C98B' }}>
      <h2>{list.length} QSO{list.length === 1 ? '' : 's'} from WSJT-X held</h2>
      {unheard.length > 0 && <>
        <div style={{ fontSize: 12, color: 'var(--ink2)' }}>The server never decoded these stations calling you, or was not receiving WSJT-X at the time. WSJT-X may have logged a leftover DX call. Log the real ones and discard the rest.</div>
        {unheard.slice(0, 10).map((p) => (
          <div key={p.id} style={{ display: 'flex', alignItems: 'center', gap: 10, fontSize: 12, flexWrap: 'wrap' }}>
            <CallLink call={p.call} />
            <span className="m" style={{ color: 'var(--muted)' }}>{when(p)}</span>
            <span style={{ color: '#9A3D00', flex: 1, minWidth: 200 }}>{p.reason}</span>
            <button className="btn" style={small} onClick={() => void logAnyway(p)}>Log anyway</button>
            <button className="btn" style={small} onClick={() => discard(p)}>Discard</button>
          </div>
        ))}
        {unheard.length > 10 && <div style={{ fontSize: 12, color: 'var(--muted)' }}>and {unheard.length - 10} more</div>}
      </>}
      {profile.length > 0 && <>
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
          <div style={{ fontSize: 12, color: 'var(--ink2)', flex: 1 }}>No live station profile matched these, so they are not in the log yet. Fix the profile (or the grid and call in WSJT-X), then try again.</div>
          <button className="btn" onClick={() => void retry()}>Try again</button>
        </div>
        {profile.slice(0, 10).map((p) => (
          <div key={p.id} style={{ display: 'flex', alignItems: 'center', gap: 10, fontSize: 12, flexWrap: 'wrap' }}>
            <CallLink call={p.call} />
            <span className="m" style={{ color: 'var(--muted)' }}>{when(p)}</span>
            <span style={{ color: '#9A3D00', flex: 1, minWidth: 200 }}>{p.reason}</span>
            <button className="btn" style={small} onClick={() => void retry(p.id)}>Retry</button>
            <button className="btn" style={small} onClick={() => discard(p)}>Remove</button>
          </div>
        ))}
        {profile.length > 10 && <div style={{ fontSize: 12, color: 'var(--muted)' }}>and {profile.length - 10} more</div>}
      </>}
    </section>
  );
}

/** Stations that called you on this band in the last 10 minutes: they stay here after band activity scrolls on. */
function Callers({ inst, answer, answerable }: { inst: WInstance; answer: (d: WDecode) => void; answerable: (d: WDecode) => boolean }) {
  return (
    <section className="card" aria-label="Calling you" style={{ padding: '10px 14px', display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap', background: '#FFF7F7' }}>
      <span className="lbl">CALLING YOU · LAST 10 MIN</span>
      {inst.callers!.map((c) => {
        const d = [...inst.decodes].reverse().find((x) => x.call === c.call && x.toMe && x.isNew !== false && answerable(x));
        const mins = Math.max(0, Math.round((Date.now() - Date.parse(c.at)) / 60_000));
        const label = <><b>{c.call}</b> <span className="m">{c.snr > 0 ? `+${c.snr}` : c.snr} dB</span> <span style={{ color: 'var(--muted)' }}>{mins ? `${mins} min ago` : 'now'}</span></>;
        return d
          ? <button key={c.call} type="button" className="chip" style={{ background: '#FAD4D4', cursor: 'pointer', border: 'none' }} title={`${c.message}. Click to answer.`} onClick={() => answer(d)}>{label}</button>
          : <span key={c.call} className="chip" style={{ background: '#FAD4D4' }} title={c.message}>{label}</span>;
      })}
    </section>
  );
}

function Setup({ port, error, host, lastHeard }: { port: number; error: string | null; host: string | null; lastHeard: string | null }) {
  if (!error && lastHeard) {
    const today = lastHeard.slice(0, 10) === new Date().toISOString().slice(0, 10);
    return (
      <section className="card" aria-label="WSJT-X not sending" style={{ padding: '18px 20px', display: 'flex', flexDirection: 'column', gap: 8, maxWidth: 720 }}>
        <h2>WSJT-X is not sending right now</h2>
        <div style={{ fontSize: 13, color: 'var(--ink2)', lineHeight: 1.6 }}>
          Last heard {today ? '' : `${lastHeard.slice(0, 10)} `}{lastHeard.slice(11, 16)} UTC. Start WSJT-X on the computer next to the radio; it links again by itself (UDP Server {host ?? "this server's address"}, port {port}).
        </div>
      </section>
    );
  }
  return (
    <section className="card" aria-label="Link WSJT-X" style={{ padding: '18px 20px', display: 'flex', flexDirection: 'column', gap: 10, maxWidth: 720 }}>
      <h2>Link WSJT-X</h2>
      {error ? <div style={{ fontSize: 13, color: '#9A3D00' }}>The server could not listen for WSJT-X on UDP port {port}: {error}</div> : (
        <>
          <div style={{ fontSize: 13, color: 'var(--ink2)', lineHeight: 1.6 }}>
            Nothing has been heard from WSJT-X yet. In WSJT-X (or JTDX) on the computer next to the radio, open File, Settings, Reporting, and set:
          </div>
          <div className="m" style={{ background: 'var(--soft)', borderRadius: 10, padding: '10px 12px', fontSize: 13, lineHeight: 1.8 }}>
            <div>UDP Server: {host ?? "this server's address on the home network"}</div>
            <div>UDP Server port number: {port}</div>
            <div>Accept UDP requests: on</div>
          </div>
          <div style={{ fontSize: 12, color: 'var(--muted)' }}>Decodes show here within one period. Logging a QSO in WSJT-X puts it in the logbook, and clicking a CQ here answers it.</div>
        </>
      )}
    </section>
  );
}

/** Toasts for what WSJT-X and the server do on their own: TX on and off, each transmission, a QSO logged, notices. */
function Confirmations({ inst, push }: { inst: WInstance | undefined; push: (t: string, tone?: 'ok' | 'info' | 'tx' | 'warn' | 'bad') => void }) {
  const st = inst?.status;
  const msg = st?.txMessage.trim() ?? '';
  // undefined until the first status arrives: a change from undefined is the page loading, not news
  useChange(st ? st.txEnabled : undefined, (a, b) => { if (a === undefined || b === undefined) return; push(b ? `TX enabled. Next: ${msg || 'from the next period'}` : 'TX off.'); });
  useChange(st ? st.transmitting : undefined, (a, b) => { if (a !== undefined && b) push(`Transmitting: ${msg}`, 'tx'); });
  const last = inst?.logged[0];
  useChange(inst ? (last ? `${last.at}|${last.call}|${last.id}` : '') : undefined, (a, b) => { if (a !== undefined && b && last) push(last.id ? `Logged ${last.call}, ${last.band.toLowerCase()} ${last.mode}.` : `${last.call} held, not logged: ${last.error ?? ''}`, last.id ? 'ok' : 'warn'); });
  useChange(inst ? inst.notice?.at ?? '' : undefined, (a, b) => { if (a !== undefined && b && inst?.notice) push(inst.notice.text, inst.notice.level ?? 'info'); });
  return null;
}

/**
 * Award flags for a decoded call: its DXCC entity or US state never worked ("New DXCC", "New state OH", blue), or
 * worked but not yet confirmed on LoTW ("DXCC unconfirmed", "OH unconfirmed", outlined). Confirmed ones show nothing.
 */
function awardChips(d: WDecode, who: { state?: string } | undefined, a: WsjtxReply['awards']): [string, string, string][] {
  if (!a || !d.call) return [];
  const out: [string, string, string][] = [];
  if (d.dxcc) {
    const k = String(d.dxcc);
    if (!a.dxcc.worked.includes(k)) out.push(['New DXCC', 'chip info', 'A DXCC entity you have never worked']);
    else if (!a.dxcc.confirmed.includes(k)) out.push(['DXCC unconfirmed', 'chip', 'Worked, but no LoTW confirmation for this entity yet']);
  }
  const st = who?.state;
  if (st) {
    if (!a.states.worked.includes(st)) out.push([`New state ${st}`, 'chip info', `Worked All States: ${st} never worked`]);
    else if (!a.states.confirmed.includes(st)) out.push([`${st} unconfirmed`, 'chip', `Worked All States: ${st} worked, not confirmed on LoTW`]);
  }
  return out;
}
