// When the active radio drops (rigctld up but no radio, or rigctld gone), the radio pages say so once, in
// one calm line (he often just turned it off), and the parts that need the radio (RadioPart) go grey and inert. Everything else keeps working: Halt TX
// reaches WSJT-X without the radio link, and a half-typed contact must never be lost. The line offers "Restart radio": the PC helper restarts rigctld, tries a CAT power-on and restarts
// WSJT-X (POST /api/wsjtx/restart-rig). A blip shorter than 4 s does not trigger it; a manual rig never does.
import { createContext, useContext, useEffect, useState, type CSSProperties, type ReactNode } from 'react';
import { useRigState, type RigState } from '../api/rigs';

const DOWN_AFTER_MS = 4000;
const Down = createContext(false);
const Rig = createContext<RigState | undefined>(undefined);
/** Is the active radio not answering (for 4 s or more)? */
export const useRadioDown = () => useContext(Down);
/** The active radio's live state, shared: one stream for the whole page, not one per panel. */
export const useGateRig = () => useContext(Rig);

/** The part of a page that is no use without the radio: grey and inert while it is down, otherwise as it was. */
export function RadioPart({ children, style }: { children: ReactNode; style?: CSSProperties }) {
  const down = useContext(Down);
  return <div inert={down} style={{ ...style, ...(down ? { filter: 'grayscale(1)', opacity: 0.4, userSelect: 'none' } : {}) }}>{children}</div>;
}

export function RadioGate({ children }: { children: ReactNode }) {
  const s = useRigState('active');
  const offline = s?.status === 'offline' && !s.unreachable;
  const [since, setSince] = useState<number | null>(null);
  const [now, setNow] = useState(Date.now());
  const [asked, setAsked] = useState<number | null>(null);
  const [err, setErr] = useState('');

  useEffect(() => {
    if (!offline) { setSince(null); setAsked(null); setErr(''); return; }
    setSince((x) => x ?? Date.now());
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, [offline]);

  const down = offline && since !== null && now - since >= DOWN_AFTER_MS;

  const restart = async () => {
    setErr('');
    try {
      const res = await fetch('/api/wsjtx/restart-rig', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{}' });
      const j = await res.json().catch(() => ({})) as { error?: string };
      if (!res.ok) throw new Error(j.error ?? `HTTP ${res.status}`);
      setAsked(Date.now());
    } catch (e) { setErr((e as Error).message); }
  };
  const waited = asked ? Math.round((now - asked) / 1000) : 0;
  const mins = Math.round((now - since!) / 60_000);
  const downFor = mins < 1 ? '' : mins < 90 ? ` for ${mins} min` : ` for ${Math.round(mins / 60)} h`;

  // the children keep the same place in the tree, down or not: a remount would clear what was being typed
  return (
    <>
      {down && (
        <div className="ss-panel" role="status" aria-label="Radio" style={{ padding: '10px 14px', background: 'var(--sunken)', display: 'flex', gap: '6px 12px', alignItems: 'center', flexWrap: 'wrap', fontSize: 13 }}>
          <span title={s?.error}><b>The radio is off or not answering</b>{downFor}.</span>
          <span style={{ color: err ? 'var(--bad-ink)' : 'var(--muted)', fontSize: 12, flex: '1 1 260px' }}>
            {err || (asked ? (waited < 45 ? `Restarting the radio link on the PC, the radio and WSJT-X: ${waited} s, usually about 30.` : 'Still no answer: is the radio on and its USB cable in?') : 'Turn it on and this page picks it up. Restart radio restarts its link, tries to switch it on over USB, and restarts WSJT-X.')}
          </span>
          <button className="ss-btn" onClick={() => void restart()} disabled={!!asked && waited < 45}>{asked && waited < 45 ? 'Restarting…' : 'Restart radio'}</button>
        </div>
      )}
      <Rig.Provider value={s}><Down.Provider value={down}>{children}</Down.Provider></Rig.Provider>
    </>
  );
}
