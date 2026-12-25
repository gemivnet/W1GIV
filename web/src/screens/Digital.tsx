// Digital: WSJT-X (or JTDX) next to the radio, over its UDP link through the server. He operates FT8 from this page
// alone and reads the band activity list, so what matters sits right above it: the contact under way, or who to call
// next. Clicking a CQ or a call to you answers it, as a double-click in WSJT-X would. Nothing here transmits without a
// click. The pieces are in components/digital/; what they decide is in components/digital/logic.ts.
import { CQ_ACK_KEY, CQ_PROMISE } from '../legal/texts';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { confirmAsk, Seg, useNarrow } from '../components/ui';
import { HeardCard } from '../components/HeardCard';
import { ModeCard, WsjtxStatus } from '../components/WsjtxPanel';
import { useGateRig, useRadioDown } from '../components/RadioGate';
import { useChange, useToasts, type Tone } from '../components/Toasts';
import { waitsForNext, wsjtxApi, type WDecode, type WInstance, type WPending } from '../api/wsjtx';
import { digitalApi, type QsoStrip } from '../api/digital';
import { ALERT_SOUND } from '../alerts';
import { ActionBar, type Act } from '../components/digital/ActionBar';
import { BandActivity, useFilters } from '../components/digital/BandActivity';
import { DIGITAL_CSS } from '../components/digital/css';
import { Held, Setup, StartWsjtx } from '../components/digital/Held';
import { bare, busyWith, cqText, txEnabledText, forAbout, localQso, pickQso, rowAction, rowCtx, suggestOnly, tryText, unfinished } from '../components/digital/logic';
import { Passband } from '../components/digital/Passband';
import { HelpButton, SoundsButton } from '../components/digital/Popovers';
import { QsoCard } from '../components/digital/QsoCard';
import { RecentContacts } from '../components/digital/RecentContacts';
import { HistoryCard, SessionCard } from '../components/digital/SessionCard';
import { Strip } from '../components/digital/Strip';
import { useAlerts, useAudio } from '../components/digital/useAlerts';
import { useAdvice, useNow, useWsjtx } from '../components/digital/useWsjtx';
import { SstvOnBanner, SstvTab } from '../components/digital/Sstv';

/** A click during a contact arms; a second one within this does it. Closer together than the double-click it is a slip. */
const ARM_MS = 4000, DOUBLE_CLICK_MS = 400;
interface Armed { target: string; drop: string; at: number }

export default function Digital() {
  const rig = useGateRig(), radioDown = useRadioDown(), narrow = useNarrow();
  const { data, err, awards } = useWsjtx();
  const now = useNow(1000);
  const toasts = useToasts();
  const [pick, setPick] = useState<string | null>(null);
  // Simple: click a CQ and let it run. Advanced: every WSJT-X control. Remembered in this browser.
  const [advanced, setAdvanced] = useState(() => localStorage.getItem('digital.advanced') === '1');
  const toggleAdvanced = (v: boolean) => { setAdvanced(v); localStorage.setItem('digital.advanced', v ? '1' : '0'); };
  const [pop, setPop] = useState<'sounds' | 'help' | null>(null);
  // the mode tab: FT8 and FT4 through WSJT-X, or SSTV (#sstv, so a link or a reload opens it)
  const [tab, setTabState] = useState<'wsjtx' | 'sstv'>(() => (location.hash === '#sstv' ? 'sstv' : 'wsjtx'));
  const setTab = (t: 'wsjtx' | 'sstv') => { setTabState(t); history.replaceState(null, '', t === 'sstv' ? '#sstv' : location.pathname + location.search); };
  // the first WSJT-X shown stays shown while it is online, whichever was heard from last
  const shownId = useRef<string | null>(null);
  const inst: WInstance | undefined = data?.instances.find((i) => i.id === pick) ?? data?.instances.find((i) => i.id === shownId.current && i.online) ?? data?.instances[0];
  shownId.current = inst?.id ?? null;
  const st = inst?.status ?? null;
  const filters = useFilters();
  const only = suggestOnly(filters[0]);
  const advice = useAdvice(inst?.id, `${only}|${st?.txEnabled}|${st?.transmitting}|${st?.dxCall}|${inst?.lastSeq}`, only);

  const act: Act = (p, ok) => p.then(() => toasts.push(typeof ok === 'function' ? ok() : ok), (e: Error & { status?: number }) => toasts.push(
    e.status === 403 || /\b403\b|forbidden/i.test(e.message)
      ? 'Refused (403): the server takes changes only from the home network, and this browser is coming in through Tailscale (the Pi), so nothing was sent.'
      : e instanceof TypeError ? 'Could not reach the server, so nothing was sent.' : e.message, 'warn'));

  // ── the contact under way ──
  const [dismissed, setDismissed] = useState('');
  const qsoKey = (q: QsoStrip) => `${q.call}|${q.rescue?.seq ?? ''}`;
  const local = inst ? localQso(inst, data!.triesLimit, now, data!.firstTries) : null;
  const picked = inst ? pickQso(local, advice?.qso) : null;
  // they still ask: the contact is not over, whatever the log says
  const unf = inst ? unfinished(inst, now) : null;
  const ask = unf?.again && !st?.txEnabled && !st?.transmitting ? unf.again : null;
  const shownQso: QsoStrip | null = ask && inst ? { ...(picked && bare(picked.call) === unf!.call ? picked : { step: 4, tries: 0, triesLimit: 0, sinceMs: 0, hears: null, canLog: false }), instance: inst.id, call: unf!.call, stage: 'stalled',
    now: `${unf!.call} still needs your RR73`, next: `They sent ${ask.message.trim().split(/\s+/).at(-1)} again. "Pick it back up" sends it`, rescue: { seq: ask.seq, message: ask.message.trim() } } : picked;
  const qso = shownQso && (shownQso.stage === 'stalled' || shownQso.stage === 'done') && !st?.txEnabled && qsoKey(shownQso) === dismissed ? null : shownQso;
  const left = unf && !unf.movedOn && !(unf.again && `${unf.call}|${unf.again.seq}` === dismissed) ? unf.call : null;
  const busy = busyWith(inst, qso, now) ?? left;
  const stalled = qso?.stage === 'stalled' ? bare(qso.call) : null;
  const ctx = useMemo(() => (inst ? rowCtx(inst, now, stalled) : null), [inst, now, stalled]);

  // ── answering, with the guard against dropping a contact by a slip ──
  const [armed, setArmed] = useState<Armed | null>(null);
  const armedNow = armed && now - armed.at < ARM_MS && busy === armed.drop ? armed : null;
  useEffect(() => { if (!armed) return; const t = setTimeout(() => setArmed(null), ARM_MS); return () => clearTimeout(t); }, [armed]);
  const guarded = (target: string): boolean => {
    if (!busy || busy === target) return true;
    const t = Date.now();
    if (armed && armed.target === target && armed.drop === busy && t - armed.at < ARM_MS) {
      if (t - armed.at < DOUBLE_CLICK_MS) return false;
      setArmed(null);
      return true;
    }
    setArmed({ target, drop: busy, at: t });
    if (busy === left) toasts.push(`Not sent: ${unf?.again ? `${busy} is still asking for your RR73` : `${busy} may not have your RR73 yet`}. Click again to ${target === 'CQ' ? 'call CQ' : `call ${target}`} anyway.`, 'warn');
    return false;
  };
  const lastSent = useRef({ seq: -1, at: 0 });
  const reply = (d: Pick<WDecode, 'seq' | 'call' | 'utc' | 'message'>, said: string) => {
    if (!inst || (lastSent.current.seq === d.seq && Date.now() - lastSent.current.at < 1500)) return; // a double-click is one answer
    lastSent.current = { seq: d.seq, at: Date.now() };
    setDismissed('');
    // the server queues it when our contact is still going on, which this page may not know yet
    let q = false;
    void act(wsjtxApi.reply(inst.id, d.seq, d.message).then((r) => { q = !!r.queued; }), () => q ? `${d.call} is next: called when your contact is over.` : said);
  };
  const answer = (seq: number) => {
    const d = inst?.decodes.find((x) => x.seq === seq);
    const a = d && inst ? rowAction(d, rowCtx(inst, Date.now(), stalled)) : null;
    if (!d || !a || !inst) return;
    // in a contact with someone else, a click queues this station for after it, and the contact goes on (2026-12-14)
    const queue = !!busy && busy !== bare(d.call) && a !== 'rescue';
    if (queue || a === 'queue') {
      if (lastSent.current.seq === d.seq && Date.now() - lastSent.current.at < 1500) return;
      lastSent.current = { seq: d.seq, at: Date.now() };
      let w: string | null = null;
      void act(wsjtxApi.reply(inst.id, d.seq, d.message, queue).then((r) => { w = r.queued?.with ?? null; }),
        () => queue ? `${d.call} is next: called when your contact with ${busy} is over${w ? ` and ${d.call} is free (working ${w} now)` : ''}.` : `${d.call} is working ${w ?? 'someone'}: called when they are free.`);
      return;
    }
    if (!guarded(bare(d.call))) return;
    const when = waitsForNext(d.utc, inst.periodS ?? 15) ? 'in the next slot' : 'now';
    reply(d, a === 'rescue' ? `Picking the contact with ${d.call} back up.` : a === 'tail' ? `Calling ${d.call} in the next slot.` : `Answering ${d.call} ${when}.`);
  };
  const halt = () => {
    setArmed(null);
    void wsjtxApi.halt(inst?.id ?? '').then(() => toasts.push('Halt TX sent to WSJT-X.'), (e: Error) => toasts.push(`Halt TX did not go through (${e instanceof TypeError ? 'the server cannot be reached' : e.message}). Stop it in WSJT-X or at the radio.`, 'bad'));
  };
  const callCq = async () => {
    const cq = cqText(st?.deCall, st?.deGrid);
    if (!inst?.online || !cq || rig?.status === 'offline' || !guarded('CQ')) return;
    // the first CQ from this browser: calling CQ again is automatic control, so the operator promises to stay
    if (localStorage.getItem(CQ_ACK_KEY) !== '1') {
      if (!(await confirmAsk({ title: 'Before you call CQ', body: <>{CQ_PROMISE} W1GIV stops calling CQ when no page has been used for 10 minutes.</>, action: 'I will stay' }))) return;
      localStorage.setItem(CQ_ACK_KEY, '1');
    }
    let how: string | undefined, df: number | undefined;
    void act(wsjtxApi.freeText(inst.id, cq, true).then((r) => { how = r.enableTx; df = r.txDf; }), () => how === 'click' ? `${cq} is set, but Enable Tx is off in WSJT-X and the PC helper is not running: click Enable Tx there.`
      : `Calling ${cq}${df ? ` on a clear spot (${df.toLocaleString('en-US')} Hz)` : ''}${how === 'helper' ? ' (Enable Tx turned on in WSJT-X)' : ''}. The first station to answer gets a report, and after the contact it calls CQ again. Stop CQ ends it.`);
  };
  const stopCq = () => {
    let who: string | null = null;
    void act(wsjtxApi.stopCq(inst?.id ?? '').then((r) => { who = r.contact; }), () => `CQ stopped.${who ? ` Your contact with ${who} goes on.` : ''}`);
  };
  const logIt = (call: string) => void act(digitalApi.logNow(call), `${call} logged.`);

  // the newest closures, for handlers that must not change (the rows are drawn again only when they do)
  const fns = useRef({ answer, halt, callCq });
  fns.current = { answer, halt, callCq };
  const onPick = useCallback((seq: number) => fns.current.answer(seq), []);
  const onMoved = useCallback(() => toasts.push('The list moved just as you clicked, so nothing was sent.'), [toasts.push]);

  // ── keyboard ──
  useEffect(() => {
    const on = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey) return;
      const el = e.target as HTMLElement;
      // a held-down Enter clicks a button over and over, which would also confirm its own warning
      if (e.key === 'Enter' && e.repeat && el.closest?.('button')) { e.preventDefault(); return; }
      if (e.key === 'Escape' && !e.repeat && el.closest?.('.dg-bar') && !document.querySelector('dialog[open], .dg-pop')) { fns.current.halt(); return; }
      if (el.closest?.('input:not([type="checkbox"]):not([type="range"]), textarea, select, [contenteditable="true"]')) return;
      if (document.querySelector('dialog[open]')) return; // the search box or a question has the keys
      const pop = document.querySelector('.dg-pop');
      if (e.key === 'Escape' && pop) { setPop(null); return; }
      if (pop && e.key !== '?') return;
      if (e.key === 'Escape') { if (!e.repeat) fns.current.halt(); return; }
      if (e.key === '?') { e.preventDefault(); setPop((p) => (p === 'help' ? null : 'help')); return; }
      // nothing a stray keypress can hit transmits: calling CQ is a click
      if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
      const rows = [...document.querySelectorAll<HTMLElement>('.dg-list [data-ans]')];
      if (!rows.length) return;
      e.preventDefault();
      const i = rows.indexOf(document.activeElement as HTMLElement);
      const next = rows[i < 0 ? (e.key === 'ArrowDown' ? 0 : rows.length - 1) : Math.max(0, Math.min(rows.length - 1, i + (e.key === 'ArrowDown' ? 1 : -1)))]!;
      next.focus({ preventScroll: true });
      next.scrollIntoView({ block: 'nearest' });
    };
    addEventListener('keydown', on);
    return () => removeEventListener('keydown', on);
  }, []);

  // ── sounds ──
  const audio = useAudio();
  const alerts = useAlerts({ inst, boot: data?.boot, advice, busy, stalled, down: radioDown, filters: filters[0], awards: data?.awards });

  const [pending, setPending] = useState<WPending[]>([]);
  const loadPending = useCallback(() => { wsjtxApi.pending().then(setPending, () => {}); }, []);
  const loggedN = inst?.logged[0]?.at ?? '';
  useEffect(() => { loadPending(); const t = setInterval(loadPending, 15_000); return () => clearInterval(t); }, [loadPending, loggedN]);
  const setNote = (t: string, tone?: Tone) => toasts.push(t, tone);

  // ── the line between contacts ──
  // shown for a minute from when the server judged it (a minute after the last call), not from the call itself
  const fail = advice?.tries[0];
  const judged = useRef<{ id: number; at: number } | null>(null);
  if (advice && judged.current?.id !== (fail?.id ?? 0)) judged.current = { id: fail?.id ?? 0, at: judged.current ? now : 0 };
  const notice = inst?.notice;
  const noticeAge = notice ? now - Date.parse(notice.at) : Infinity;
  // a decode in the last three periods says the audio is fine, whatever the decoding flag did
  const lastDecode = inst?.decodes.findLast((d) => d.isNew !== false);
  const quietS = inst?.stalledS && inst.online && !radioDown && rig?.status !== 'offline' && !(lastDecode && now - Date.parse(lastDecode.at) < 3 * (inst.periodS ?? 15) * 1000) ? inst.stalledS : 0;
  const line: { text: string; tone?: 'warn' | 'bad' } | null =
    notice?.level === 'bad' && noticeAge < 600_000 ? { text: notice.text, tone: 'bad' }
    : quietS && inst?.noAudioS ? { text: `No receive audio from the radio's sound card ${forAbout(inst.noAudioS)}: the station app hears nothing either, so restarting WSJT-X will not help. Turn the radio off and on.`, tone: 'warn' }
    : quietS ? { text: `WSJT-X has decoded nothing ${forAbout(quietS)}. Is Monitor on? If it is, its audio has stalled: restart WSJT-X.`, tone: 'warn' }
    : fail && fail.outcome !== 'worked' && now - (judged.current?.at ?? 0) < 60_000 ? { text: tryText(fail) }
    : notice?.level === 'warn' && noticeAge < 60_000 ? { text: notice.text, tone: 'warn' }
    // without the server's advice, its own note of the last try ("Called K1ABC twice: ...")
    : !advice && notice && noticeAge < 60_000 && /^Called /.test(notice.text) ? { text: notice.text } : null;
  const bestRow = advice?.best && inst && ctx ? inst.decodes.find((d) => d.seq === advice.best!.seq) : undefined;
  const best = advice?.best && bestRow && ctx && !radioDown && rowAction(bestRow, ctx) ? advice.best : null;
  const idle = !inst?.online ? 'WSJT-X has not been heard for a minute.' : radioDown ? 'No contact on.' : narrow ? 'No contact on. Tap a row to answer it: in each period calls to you come first, then the blue ones.' : 'No contact on. Click a row to answer it: in each period calls to you come first, then the blue ones.';

  const tabs = <Seg label="Mode" value={tab} options={[{ value: 'wsjtx', label: 'FT8 / FT4' }, { value: 'sstv', label: 'SSTV' }]} onChange={setTab} />;
  if (tab === 'sstv') return (
    <>
      <style>{DIGITAL_CSS}</style>
      <header style={{ display: 'flex', alignItems: 'center', gap: '8px 12px', flexWrap: 'wrap' }}>
        <h1>Digital</h1>
        {tabs}
      </header>
      <SstvTab narrow={narrow} />
    </>
  );

  return (
    <>
      <style>{DIGITAL_CSS}</style>
      <header style={{ display: 'flex', alignItems: 'center', gap: '8px 12px', flexWrap: 'wrap' }}>
        <h1>Digital</h1>
        {tabs}
        {data && data.instances.length > 1 && <Seg label="WSJT-X instance" value={inst!.id} options={data.instances.map((i) => ({ value: i.id, label: i.id }))} onChange={setPick} />}
        <Seg label="Detail" value={advanced ? 'a' : 's'} options={[{ value: 's', label: 'Simple' }, { value: 'a', label: 'Advanced' }]} onChange={(v) => toggleAdvanced(v === 'a')} />
        <div style={{ flex: 1 }} />
        {err ? <span className="ss-tag ss-bad" role="alert" title={err}>Server not answering, this is the last it said</span>
          : inst ? narrow && inst.online ? null : <span className={inst.online ? 'ss-tag ss-good' : 'ss-tag ss-warn'}><span style={{ width: 6, height: 6, borderRadius: '50%', background: inst.online ? 'var(--good-ink)' : 'var(--warn-ink)' }} />{inst.id}{inst.version ? ` ${inst.version}` : ''}{inst.online ? '' : ' · not heard for a minute'}</span>
          : data ? <span className="ss-tag">WSJT-X not linked</span> : null}
        {!narrow && alerts.said[0] && now - alerts.said[0].at < 120_000 && <span className={alerts.said[0].kind === 'problem' ? 'ss-tag ss-bad' : 'ss-tag ss-info'} title={`The last sound: ${ALERT_SOUND[alerts.said[0].kind].toLowerCase()}`} style={{ minWidth: 0, maxWidth: 420, overflow: 'hidden', textOverflow: 'ellipsis' }}>{alerts.said[0].text}</span>}
        <SoundsButton said={alerts.said} settings={alerts.settings} set={alerts.set} audio={audio} open={pop === 'sounds'} setOpen={(v) => setPop(v ? 'sounds' : null)} />
        {!narrow && <HelpButton open={pop === 'help'} setOpen={(v) => setPop(v ? 'help' : null)} />}
      </header>
      <Confirmations inst={inst} push={toasts.push} />
      <SstvOnBanner onOpen={() => setTab('sstv')} />

      <ActionBar inst={inst} rig={rig} bands={advice?.bands ?? []} act={act} narrow={narrow} tries={data?.firstTries} suggest={advice?.power ?? null} onHalt={halt} onCq={callCq} onStopCq={stopCq} cqArmed={armedNow?.target === 'CQ' ? armedNow.drop : null} />

      {data && !inst && <Setup port={data.listening.port} error={data.listening.error} host={data.listening.advertise} lastHeard={data.lastHeard ?? null} helper={!!data.audio?.helper} />}
      {inst && !inst.online && data?.audio?.helper && <section className="ss-panel" role="status" aria-label="WSJT-X not sending" style={{ padding: '10px 14px', display: 'flex', flexDirection: 'column', gap: 6 }}>
        <span style={{ fontSize: 13 }}><b>WSJT-X has not been heard for a minute.</b> It may have quit or hung on the station computer.</span>
        <StartWsjtx />
      </section>}

      {inst && advanced && ctx && <Passband inst={inst} quiet={advice?.quiet ?? []} onPick={onPick} answerable={(d) => !!rowAction(d, ctx)}
        onSetRx={inst.online ? (hz) => void act(wsjtxApi.configure(inst.id, { rxDf: hz }), `Rx offset ${hz} Hz.`) : undefined} />}

      {inst && (
        <div className="dg-cols">
          <div className="dg-main">
            <Strip qso={qso} best={best} idle={idle} note={line} narrow={narrow} transmitting={!!st?.transmitting} txOn={!!st?.txEnabled} armed={armedNow && armedNow.target !== 'CQ' ? armedNow : null}
              onReply={(q) => { if (guarded(bare(q.call))) reply({ seq: q.rescue!.seq, call: q.call, utc: '', message: q.rescue!.message }, `Picking the contact with ${q.call} back up.`); }}
              onLog={logIt} onDismiss={(q) => setDismissed(qsoKey(q))} onCall={(b) => answer(b.seq)} />
            {inst.queued && <div className="ss-panel" role="status" style={{ display: 'flex', alignItems: 'center', gap: 10, padding: '8px 12px', fontSize: 13 }}>
              <span>Next: <b>{inst.queued.call}</b>, {inst.queued.busyWith ? `once they finish with ${inst.queued.busyWith}` : busy ? `after your contact with ${busy}` : 'in their next free slot'}.</span>
              <div style={{ flex: 1 }} />
              <button type="button" className="ss-btn" onClick={() => void act(wsjtxApi.unqueue(inst.id), `${inst.queued!.call} is no longer next.`)}>Cancel</button>
            </div>}
            <BandActivity filters={filters} inst={inst} advice={advice} awards={awards} busy={busy} stalled={stalled} armed={armedNow} advanced={advanced} narrow={narrow} radioDown={radioDown} onPick={onPick} onMoved={onMoved} />
          </div>
          <div className="dg-side">
            {pending.length > 0 && <Held list={pending} reload={loadPending} setNote={setNote} />}
            {advice && <SessionCard advice={advice} onLog={logIt} />}
            <QsoCard inst={inst} data={data!} advanced={advanced} act={act} />
            {advanced && <HistoryCard />}
            <HeardCard band={inst.band} mode={st?.mode} size={290} />
            {advanced && st && <ModeCard mode={st.mode} />}
            {advanced && <section className="ss-panel" aria-label="WSJT-X status" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 8 }}>
              <h2>WSJT-X status</h2>
              <WsjtxStatus inst={inst} />
            </section>}
            <RecentContacts inst={inst} bump={loggedN} />
          </div>
        </div>
      )}
      {!inst && <>{pending.length > 0 && <Held list={pending} reload={loadPending} setNote={setNote} />}<RecentContacts inst={undefined} bump="" /></>}
    </>
  );
}

/** Toasts for what WSJT-X and the server do on their own: TX on and off, each transmission, a QSO logged, notices. */
function Confirmations({ inst, push }: { inst: WInstance | undefined; push: (t: string, tone?: Tone) => void }) {
  const st = inst?.status;
  const msg = st?.txMessage.trim() ?? '';
  // undefined until the first status arrives: a change from undefined is the page loading, not news
  // WSJT-X's Tx message is the one sent last until the next transmission starts (m_currentMessage in its source), and
  // its DX Call box keeps the last station through a CQ ("TX enabled for" a call from much earlier, 2026-12-15): the
  // toast says what the server asked for in the last minute, if anything, and "Transmitting" says the message
  useChange(st ? st.txEnabled : undefined, (a, b) => { if (a === undefined || b === undefined) return; push(b ? txEnabledText(inst?.asked, Date.now()) : 'TX off.'); });
  useChange(st ? st.transmitting : undefined, (a, b) => { if (a !== undefined && b) push(`Transmitting: ${msg}`, 'tx'); });
  const last = inst?.logged[0];
  useChange(inst ? (last ? `${last.at}|${last.call}|${last.id}` : '') : undefined, (a, b) => { if (a !== undefined && b && last) push(last.id ? `Logged ${last.call}, ${last.band.toLowerCase()} ${last.mode}.` : `${last.call} held, not logged: ${last.error ?? ''}`, last.id ? 'ok' : 'warn'); });
  // "Answered K1ABC ..." is the server's record of a click here, which has had its own toast
  useChange(inst ? inst.notice?.at ?? '' : undefined, (a, b) => { if (a !== undefined && b && inst?.notice && !inst.notice.text.startsWith('Answered ')) push(inst.notice.text, inst.notice.level ?? 'info'); });
  return null;
}
