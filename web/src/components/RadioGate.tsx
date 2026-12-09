// When the active radio drops (rigctld up but no radio, or rigctld gone), the radio pages go grey and inert under a
// card that says so and offers "Restart radio": the PC helper restarts rigctld, tries a CAT power-on and restarts
// WSJT-X (POST /api/wsjtx/restart-rig). A blip shorter than 4 s does not trigger it; a manual rig never does.
import { useEffect, useState, type ReactNode } from 'react';
import { useRigState } from '../api/rigs';

const DOWN_AFTER_MS = 4000;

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
  if (!down) return <>{children}</>;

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

  return (
    <div style={{ position: 'relative' }}>
      <div aria-hidden="true" inert style={{ filter: 'grayscale(1)', opacity: 0.35, pointerEvents: 'none', userSelect: 'none' }}>{children}</div>
      <div style={{ position: 'absolute', inset: 0, display: 'flex', justifyContent: 'center', alignItems: 'flex-start', paddingTop: 110 }}>
        <div className="card" role="alertdialog" aria-labelledby="radio-down-title" style={{ position: 'sticky', top: 80, maxWidth: 440, padding: '20px 22px', boxShadow: '0 12px 40px rgba(0,0,0,.18)', display: 'flex', flexDirection: 'column', gap: 10 }}>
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
      </div>
    </div>
  );
}
