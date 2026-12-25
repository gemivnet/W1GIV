// A QSO's state at LoTW, QRZ, Club Log, HamQTH or World Radio League as one icon in the lists (the owner, 2026-12-19: icons instead of the
// repeated words). Each state has its own shape as well as its color; the words are in the tooltip, the accessible name
// and the key under the list. The QSO page keeps the words.
import type { ServiceState, StateKind } from '../format';

const PATHS: Record<StateKind, string> = {
  confirmed: 'M5 12.5l4.5 4.5L19 7.5',
  // two overlapping logs: the other station's log has it too, which is not a confirmation
  matched: 'M9 6.5a5.5 5.5 0 1 0 .01 0 M15 6.5a5.5 5.5 0 1 0 .01 0',
  there: 'M7 18.5h10a4 4 0 0 0 .6-7.95A6 6 0 0 0 6.1 9.8 4.4 4.4 0 0 0 7 18.5z',
  sent: 'M12 19V5 M6 11l6-6 6 6',
  waiting: 'M12 4a8 8 0 1 0 .01 0 M12 8v4.5l3 2',
  off: 'M6 12h12',
  problem: 'M12 5v8.5 M12 18.5h.01',
};
const CLS: Record<StateKind, string> = { confirmed: 'ss-good', matched: 'ss-info', there: 'ss-info', sent: 'ss-info', waiting: 'ss-warn', off: '', problem: 'ss-bad' };

const Box = ({ kind }: { kind: StateKind }) => (
  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={kind === 'confirmed' || kind === 'problem' ? 3 : 2.2} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d={PATHS[kind]} /></svg>
);
const box = { width: 24, height: 22, padding: 0, justifyContent: 'center' } as const;

export function StatusIcon({ service, state }: { service: string; state: ServiceState | null }) {
  if (!state) return null;
  return <span role="img" className={`ss-tag ${CLS[state.kind]}`} style={box} aria-label={`${service}: ${state.label}`} title={`${service}: ${state.label}. ${state.title}`}><Box kind={state.kind} /></span>;
}

const KEY: [StateKind, string][] = [['confirmed', 'Confirmed'], ['matched', 'In their log too, not a confirmation'], ['there', 'Uploaded, nothing from them yet'], ['sent', 'Sent to LoTW, not seen there yet'], ['waiting', 'To upload'], ['off', 'Stays off'], ['problem', 'Problem']];
/** What the icons mean: a phone has no tooltip. */
export function StatusKey({ matches }: { matches: boolean }) {
  return (
    <div style={{ display: 'flex', flexWrap: 'wrap', gap: '6px 14px', padding: '10px 14px 0', fontSize: 12, color: 'var(--muted)' }}>
      {KEY.filter(([k]) => k !== 'matched' || matches).map(([k, text]) => <span key={k} style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}><span className={`ss-tag ${CLS[k]}`} style={box}><Box kind={k} /></span>{text}</span>)}
    </div>
  );
}
