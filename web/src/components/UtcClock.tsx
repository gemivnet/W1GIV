// The station clock: UTC, HH:MM:SS, big. Logs, FT8 periods and skeds all run on UTC.
import { useEffect, useState } from 'react';

const pad = (n: number) => String(n).padStart(2, '0');

export function UtcClock({ size = 30, label = true }: { size?: number; label?: boolean }) {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    // tick on the second boundary so the display never lags a whole second
    let t: ReturnType<typeof setTimeout>;
    const tick = () => { setNow(new Date()); t = setTimeout(tick, 1000 - (Date.now() % 1000) + 5); };
    tick();
    return () => clearTimeout(t);
  }, []);
  const hms = `${pad(now.getUTCHours())}:${pad(now.getUTCMinutes())}:${pad(now.getUTCSeconds())}`;
  return (
    <div aria-label={`UTC ${hms}`} role="timer" style={{ lineHeight: 1 }}>
      <div className="m" style={{ fontSize: size, fontWeight: 700, letterSpacing: '-0.02em', fontVariantNumeric: 'tabular-nums' }}>{hms}</div>
      {label && <div style={{ fontSize: 11, color: 'var(--muted)', marginTop: 4, letterSpacing: '0.04em' }}>UTC · {now.toISOString().slice(0, 10)}</div>}
    </div>
  );
}
