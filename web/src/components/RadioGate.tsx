// When the active radio drops (rigctld up but no radio, or rigctld gone), the radio pages show a card that
// says so, and the parts that need the radio (RadioPart) go grey and inert. Everything else keeps working: Halt TX
// reaches WSJT-X without the radio link, and a half-typed contact must never be lost. The card offers "Restart radio": the PC helper restarts rigctld, tries a CAT power-on and restarts
// WSJT-X (POST /api/wsjtx/restart-rig). A blip shorter than 4 s does not trigger it; a manual rig never does.
import { createContext, useContext, useEffect, useState, type CSSProperties, type ReactNode } from 'react';
import { useRigState } from '../api/rigs';

const DOWN_AFTER_MS = 4000;
const Down = createContext(false);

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
  const downFor = Math.round((now - since!) / 1000);

  // the children keep the same place in the tree, down or not: a remount would clear what was being typed
  return (
    <>
      {down && (
        <div className="card" role="alert" aria-labelledby="radio-down-title" style={{ padding: '14px 18px', borderColor: '#E8A0A8', display: 'flex', flexDirection: 'column', gap: 10 }}>
          <div id="radio-down-title" style={{ fontSize: 17, fontWeight: 700 }}>The radio is not answering</div>
          <div style={{ fontSize: 13, color: 'var(--muted)' }}>
            Down for {downFor < 90 ? `${downFor} s` : `${Math.round(downFor / 60)} min`}. {s?.error ?? ''}
          </div>
          <div style={{ fontSize: 13 }}>
            Restart radio restarts the radio link on the PC, tries to switch the radio on over its USB cable, and restarts WSJT-X.
          </div>
          <div style={{ display: 'flex', gap: 10, alignItems: 'center' }}>
            <button className="btn bp" onClick={() => void restart()} disabled={!!asked && waited < 45}>{asked && waited < 45 ? 'Restarting…' : 'Restart radio'}</button>
            {asked && <span style={{ fontSize: 12, color: 'var(--muted)' }}>{waited < 45 ? `${waited} s, usually about 30` : 'Still no answer: is the radio on and its USB cable in?'}</span>}
          </div>
          {err && <div style={{ fontSize: 12, color: '#B0001A' }}>{err}</div>}
        </div>
      )}
      <Down.Provider value={down}>{children}</Down.Provider>
    </>
  );
}
