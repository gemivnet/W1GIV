// The things he reaches for all the time, always on screen: mode, band, period clock, power, Call CQ and Halt TX. At
// the top on a computer, at the bottom on a phone. Halt TX is never disabled: it goes to WSJT-X, not the radio.
import { useEffect, useRef, useState } from 'react';
import { rigsApi, type RigState } from '../../api/rigs';
import type { DigitalAdvice } from '../../api/digital';
import { cqText } from './logic';
import { bandOf, dial, DIAL, WSJTX_MODES, wsjtxApi, type WInstance } from '../../api/wsjtx';

export type Act = (p: Promise<unknown>, ok: string | (() => string)) => Promise<void>;
/** Seconds per T/R period: WSJT-X's own figure when it sends one, else the mode's. */
const PERIOD_S: Record<string, number> = { FT8: 15, FT4: 7.5, JT65: 60, JT9: 60, Q65: 60, FST4: 60, WSPR: 120, MSK144: 15 };

/** Where we are in the current T/R period. Periods start on the UTC minute, so it is the computer's clock modulo the period. */
export function PeriodClock({ mode, periodS, transmitting }: { mode: string; periodS: number | null | undefined; transmitting: boolean }) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => { const t = setInterval(() => setNow(Date.now()), 250); return () => clearInterval(t); }, []);
  const len = (periodS && periodS > 0 ? periodS : PERIOD_S[mode] ?? 15) * 1000;
  const into = now % len, left = Math.ceil((len - into) / 1000), even = Math.floor(now / len) % 2 === 0;
  const color = transmitting ? 'var(--bad-ink)' : 'var(--accent-ink)';
  return (
    <div title={`${mode} period: ${len / 1000} s. This one is ${even ? 'even (1st)' : 'odd (2nd)'}.`} style={{ display: 'flex', alignItems: 'center', gap: 8, flex: '1 1 130px', minWidth: 120, maxWidth: 260 }}>
      <span className="m" style={{ fontSize: 13, fontWeight: 600, color, width: 30, textAlign: 'right' }}>{left}s</span>
      <div style={{ flex: 1, height: 8, background: 'var(--sunken)', borderRadius: 4, overflow: 'hidden', minWidth: 30 }}>
        <div style={{ width: '100%', height: '100%', background: color, transformOrigin: 'left', transform: `scaleX(${into / len})` }} />
      </div>
      <span className="m" style={{ fontSize: 11, color: 'var(--muted)', width: 24 }}>{transmitting ? 'TX' : even ? '1st' : '2nd'}</span>
    </div>
  );
}

function ModeBand({ inst, rigOk, act, bands }: { inst: WInstance; rigOk: boolean; act: Act; bands: DigitalAdvice['bands'] }) {
  const st = inst.status;
  const mode = st?.mode || 'FT8';
  // Hold the picked band until WSJT-X reports the new dial (it polls the rig about once a second)
  const [want, setWant] = useState<{ band: string; at: number } | null>(null);
  const reported = st ? bandOf(st.dialHz) : null;
  const band = want && want.band !== reported && Date.now() - want.at < 8000 ? want.band : reported;
  const dials = DIAL[mode] ?? DIAL.FT8!;
  const tune = (b: string) => {
    const hz = dials[b];
    if (!hz) return;
    setWant({ band: b, at: Date.now() });
    let extra = '';
    void act(rigsApi.set('active', { freq: hz, mode: 'PKTUSB' }).then((s) => { extra = s.notice ? ` ${s.notice}` : ''; }, (e: Error) => { setWant(null); throw e; }), () => `Radio tuned to ${dial(hz)} (${b} ${mode}).${extra}`);
  };
  // "Which band now": what the last hour says about each band, beside its name
  const hint = (b: string) => { const x = bands.find((y) => y.band.toLowerCase() === b.toLowerCase()); return x ? ` · ${x.text || `${x.hearYou} hear you, ${x.youHear} heard`}` : ''; };
  return (
    <>
      <select className="ss-input" aria-label="WSJT-X mode" value={mode} disabled={!inst.online} style={{ fontWeight: 600, width: 86, padding: '0 28px 0 6px' }}
        onChange={(e) => void act(wsjtxApi.configure(inst.id, e.target.value), `WSJT-X switched to ${e.target.value}.`)}>
        {[...new Set([mode, ...WSJTX_MODES])].map((m) => <option key={m}>{m}</option>)}
      </select>
      <select className="ss-input" aria-label="Band" value={band ?? ''} disabled={!rigOk} title={rigOk ? (bands.length ? `The last hour: ${bands.map((b) => `${b.band.toLowerCase()} ${b.text || `${b.hearYou} hear you, ${b.youHear} heard`}`).join('; ')}` : 'Band') : 'The radio is not connected, so the band cannot be changed from here'} style={{ fontWeight: 600, width: 86, padding: '0 28px 0 6px' }} onChange={(e) => tune(e.target.value)}>
        {!band && <option value="">{st?.dialHz ? dial(st.dialHz) : 'Band?'}</option>}
        {Object.keys(dials).map((b) => <option key={b} value={b}>{b}{b === band ? '' : hint(b)}</option>)}
      </select>
    </>
  );
}

export function ActionBar({ inst, rig, bands, act, narrow, tries, suggest, onHalt, onCq, onStopCq, cqArmed }: {
  inst: WInstance | undefined; rig: RigState | undefined; bands: DigitalAdvice['bands']; act: Act; narrow: boolean; /** Calls to a station that has not answered; 0 is no limit. */ tries: number | undefined;
  /** A power to try. */ suggest: DigitalAdvice['power'];
  onHalt: () => void; onCq: () => void; onStopCq: () => void; /** The station Call CQ would drop: one more click does it. */ cqArmed: string | null;
}) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const root = document.documentElement.style, name = narrow ? '--bottom-bar' : '--dg-bar';
    const o = new ResizeObserver(() => root.setProperty(name, `${el.offsetHeight}px`));
    o.observe(el);
    return () => { o.disconnect(); root.removeProperty(name); };
  }, [narrow]);
  const [watts, setWatts] = useState('');
  const [wantTries, setWantTries] = useState<number | null>(null);
  const [asking, setAsking] = useState<number | null>(null), ask = useRef(0);
  const setPower = (w: number, why = '') => {
    const n = ++ask.current;
    let extra = '';
    setAsking(w); setWatts('');
    void act(rigsApi.setPower('active', w).then((s) => { extra = s.notice ? ` ${s.notice}` : ''; }).finally(() => { if (n === ask.current) setAsking(null); }), () => `Power set to ${w} W.${why && ` ${why}`}${extra}`);
  };
  const st = inst?.status;
  const rigOk = rig?.status === 'online' && !rig.unreachable;
  const cq = cqText(st?.deCall, st?.deGrid);
  const clock = st ? <PeriodClock mode={st.mode} periodS={inst!.periodS ?? (st.mode === 'FT4' ? 7.5 : st.trPeriod)} transmitting={st.transmitting} /> : <div style={{ flex: 1 }} />;
  const power = inst && (
    <form className="dg-row" style={{ gap: 6 }} onSubmit={(e) => { e.preventDefault(); const w = Number(watts); if (w) setPower(w); }}>
      <input className="ss-input m" aria-label="Power in watts" inputMode="numeric" placeholder={rigOk && rig?.power !== undefined ? `${rig.power} W` : 'W'} title="Power in watts: type a number and press Enter" value={watts} disabled={!rigOk}
        onChange={(e) => setWatts(e.target.value.replace(/[^0-9]/g, '').slice(0, 4))} style={{ width: 66, padding: '0 8px' }} />
      {suggest && rigOk && !watts && asking === null ? <button className="ss-btn" type="button" title={`${suggest.why} Click to set ${suggest.watts} W.`} onClick={() => setPower(suggest.watts, suggest.why)} style={{ padding: '0 9px', color: 'var(--info-ink)', whiteSpace: 'nowrap' }}>Try {suggest.watts} W</button> :
      <button className="ss-btn" type="submit" disabled={!rigOk || !watts} style={{ padding: '0 9px' }}>Set</button>}
      {asking !== null && st?.transmitting && <span role="status" style={{ fontSize: 12, color: 'var(--muted)', whiteSpace: 'nowrap' }}>{asking} W after TX</span>}
    </form>
  );
  const triesBox = inst && tries !== undefined && (
    <select className="ss-input" aria-label="Tries before giving up on a station" value={wantTries ?? tries} style={{ width: 'auto', padding: '0 28px 0 6px' }} title="How many times a station is called before giving up if it does not answer, the first call included. It does not change Call CQ."
      onChange={(e) => {
        const n = Number(e.target.value);
        setWantTries(n);
        void act(wsjtxApi.setTries(n, true).finally(() => setTimeout(() => setWantTries(null), 2500)), n ? `A station that does not answer is called ${n === 1 ? 'once' : `${n} times`}.` : 'A station is called until you halt.');
      }}>
      {[...new Set([1, 2, 3, 4, 5, 6, 8, 10, tries])].sort((a, b) => (a || 99) - (b || 99)).map((n) => <option key={n} value={n}>{n ? `${n} ${n === 1 ? 'try' : 'tries'}` : 'no limit'}</option>)}
    </select>
  );
  const cqBtn = inst?.run && !cqArmed ? (
    <button className="ss-btn" onClick={onStopCq} style={{ borderColor: 'var(--warn-ink)', color: 'var(--warn-ink)', fontWeight: 600 }} title="Calling CQ again after each contact. This stops it; a contact under way is finished.">Stop CQ</button>
  ) : (
    <button className="ss-btn ss-btn-primary" disabled={!inst?.online || !cq || rig?.status === 'offline'} onClick={onCq} style={cqArmed ? { background: 'var(--warn-ink)', borderColor: 'var(--warn-ink)', color: 'var(--surface)' } : undefined}
      title={rig?.status === 'offline' ? 'The radio is off or not answering' : cqArmed ? `Click again to drop ${cqArmed} and call CQ` : cq ? `Sends "${cq}" from the next period, and again after each contact, until you click Stop CQ` : 'WSJT-X has not said its callsign yet'}>{cqArmed ? `Drop ${cqArmed}?` : 'Call CQ'}</button>
  );
  const halt = <button className="ss-btn ss-btn-delete dg-halt" onClick={onHalt} title="Stop transmitting now (Esc)" style={{ padding: '0 16px' }}>Halt TX</button>;
  return (
    <div ref={ref} className="dg-bar" role="toolbar" aria-label="Operating controls">
      {narrow ? (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          <div className="dg-row">{clock}{triesBox}{power}</div>
          <div className="dg-row">{inst && <ModeBand inst={inst} rigOk={rigOk} act={act} bands={bands} />}<div style={{ flex: 1 }} />{cqBtn}{halt}</div>
        </div>
      ) : (
        <div className="dg-row" style={{ flexWrap: 'wrap' }}>
          {inst && <ModeBand inst={inst} rigOk={rigOk} act={act} bands={bands} />}
          {st && st.dialHz > 0 && <span className="ss-tag m" title="Dial frequency">{dial(st.dialHz)}</span>}
          {clock}{triesBox}{power}<div style={{ flex: 1 }} />
          {cqBtn}{halt}
        </div>
      )}
    </div>
  );
}
