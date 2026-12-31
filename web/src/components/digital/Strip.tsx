// The line he reads, pinned right above the list: the contact under way (who, which step, what next, tries left), and
// between contacts the best station to call next. Its height never changes, so the list below never jumps.
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import type { QsoStrip } from '../../api/digital';

const STEPS = ['Call', 'Report', 'R-report', 'RR73', '73'];
export interface Best { call: string; seq: number; reason: string }

function Steps({ step, short, stalled }: { step: number; short: boolean; stalled: boolean }) {
  return (
    <div className="dg-steps" role="img" aria-label={`Step ${Math.min(step + 1, 5)} of 5: ${STEPS[Math.min(step, 4)]}`}>
      {STEPS.map((s, i) => <span key={s} className={i < step ? 'done' : i === step && !stalled ? 'cur' : ''}><i />{short && i !== Math.min(step, 4) ? '' : s}</span>)}
    </div>
  );
}

export function Strip({ qso, best, idle, note, narrow, transmitting, txOn, armed, onReply, onLog, onDismiss, onCall }: {
  qso: QsoStrip | null; best: Best | null;
  /** The line when nothing is on and nobody stands out. */
  idle: string;
  /** A second line between contacts: why the last try failed, a problem. */
  note: { text: string; tone?: 'warn' | 'bad' } | null;
  narrow: boolean; transmitting: boolean; /** Enable Tx is on: the contact is still being worked, however stalled. */ txOn: boolean; armed: { target: string; drop: string } | null;
  onReply: (q: QsoStrip) => void; onLog: (call: string) => void; onDismiss: (q: QsoStrip) => void; onCall: (b: Best) => void;
}) {
  // the best call changes by itself: not under the pointer, and a click right after a change counts for nothing
  const [hold, setHold] = useState<Best | null>(null);
  const over = useRef(false);
  const changedAt = useRef(0);
  const shown = over.current && hold && best ? hold : best;
  useEffect(() => { if (shown?.seq !== hold?.seq || shown?.call !== hold?.call) { changedAt.current = Date.now(); setHold(shown); } }); // eslint-disable-line react-hooks/exhaustive-deps
  // the buttons swap places when a contact starts or ends (a double-click on "Let it go" must not land on "Call")
  const btns = qso ? `q|${qso.call}|${qso.rescue ? 1 : 0}|${qso.canLog ? 1 : 0}|${qso.stage === 'stalled' && !txOn ? 1 : 0}` : `b|${shown?.call ?? ''}`;
  const swap = useRef({ btns, at: 0 });
  useLayoutEffect(() => { if (swap.current.btns !== btns) swap.current = { btns, at: Date.now() }; }, [btns]);
  const settled = () => Date.now() - swap.current.at > 600;
  const stalled = qso?.stage === 'stalled';
  const bg = !qso ? 'var(--sunken)' : stalled ? 'var(--warn-soft)' : transmitting ? 'var(--bad-soft)' : qso.stage === 'done' ? 'var(--good-soft)' : 'var(--info-soft)';
  const left = qso && qso.triesLimit > 0 && qso.stage === 'calling' ? Math.max(0, qso.triesLimit - qso.tries) : null;
  return (
    <div className="dg-strip">
      <section className="dg-strip-in" aria-label="Contact now" style={{ background: bg, boxShadow: stalled ? 'inset 0 0 0 1.5px var(--warn-ink)' : transmitting && qso ? 'inset 0 0 0 1.5px var(--bad-ink)' : undefined, ...(qso || best ? {} : narrow ? { gridTemplateRows: '1fr 0' } : {}) }}>
        {qso ? (
          <div style={{ minWidth: 0, display: 'flex', flexDirection: 'column', gap: 4, justifyContent: 'center' }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 12, minWidth: 0, flexWrap: narrow ? 'wrap' : 'nowrap', rowGap: 2 }}>
              <span className="m" style={{ fontSize: 17, fontWeight: 700, whiteSpace: 'nowrap' }}>{qso.stage === 'cq' ? 'CQ' : qso.call}</span>
              {qso.stage !== 'cq' && <Steps step={qso.step} short={narrow} stalled={stalled} />}
              {left !== null && <span className="ss-muted" style={{ fontSize: 12, whiteSpace: 'nowrap' }}>{qso.tries === 0 ? `${qso.triesLimit} ${qso.triesLimit === 1 ? 'try' : 'tries'}` : left ? `${left} ${left === 1 ? 'try' : 'tries'} left` : 'last try'}</span>}
              {!narrow && qso.stage === 'calling' && qso.hears && qso.hears.kind !== 'weak' && <span className="ss-tag ss-good dg-ell" title={qso.hears.text}>{qso.hears.text}</span>}
            </div>
            <div className={narrow ? undefined : 'dg-ell'} role="status" style={{ fontSize: 13, ...(narrow ? { overflow: 'hidden', maxHeight: 38 } : {}) }} title={`${qso.now}. ${qso.next}`}>
              <b style={{ fontWeight: 600, color: stalled ? 'var(--warn-ink)' : transmitting ? 'var(--bad-ink)' : undefined }}>{qso.now.replace(/\.$/, '')}.</b>{qso.next && <span className="ss-muted"> {qso.next.replace(/\.$/, '')}.</span>}
            </div>
          </div>
        ) : (
          <div style={{ minWidth: 0, display: 'flex', flexDirection: 'column', gap: 4, justifyContent: 'center' }}>
            <div className={narrow ? undefined : 'dg-ell'} style={{ fontSize: shown ? 14 : 13, ...(narrow ? { overflow: 'hidden', maxHeight: 38 } : {}) }} title={shown ? `${shown.call}: ${shown.reason}` : idle}>
              {shown ? <><span className="ss-muted" style={{ fontSize: 12 }}>Call next </span><b className="m" style={{ fontSize: 15 }}>{shown.call}</b>: {shown.reason}</> : <span className="ss-muted">{idle}</span>}
            </div>
            {note && <div className="dg-ell" role="status" title={note.text} style={{ fontSize: 12, color: note.tone === 'bad' ? 'var(--bad-ink)' : note.tone === 'warn' ? 'var(--warn-ink)' : 'var(--ink-2)' }}>{note.text}</div>}
          </div>
        )}
        <div className="dg-strip-btns" onPointerEnter={() => { over.current = true; }} onPointerLeave={() => { over.current = false; }}>
          {qso && armed && <span className="ss-tag ss-warn" role="alert" style={{ fontWeight: 600 }}>Click again to drop {armed.drop}</span>}
          {qso && qso.rescue && <button className="ss-btn ss-btn-primary" title={`Answers "${qso.rescue.message}"`} onClick={() => { if (settled()) onReply(qso); }}>Pick it back up</button>}
          {qso?.canLog && <button className="ss-btn" title="Both reports went across: put it in the log" onClick={() => onLog(qso.call)}>Log it</button>}
          {qso && (stalled || (qso.stage === 'done' && qso.canLog)) && !txOn && <button className="ss-btn" title="Stop showing this contact" onClick={() => onDismiss(qso)}>Let it go</button>}
          {!qso && shown && <button className="ss-btn ss-btn-primary" onClick={() => { if (settled() && Date.now() - changedAt.current > 400) onCall(shown); }}>Call {shown.call}</button>}
        </div>
      </section>
    </div>
  );
}
