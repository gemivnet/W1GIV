// Under the station clock: while the active radio transmits, its own meters as three bars. Power out of the radio's
// maximum (from its power setting, watts over level), SWR from 1 to 3+ (amber at 2, red at 3: the server's default
// warn and stop), ALC 0 to 100%. The phone top bar gets one compact line.
import { useRigState } from '../api/rigs';

function Bar({ label, value, frac, color }: { label: string; value: string; frac: number; color: string }) {
  return (
    <div style={{ display: 'grid', gridTemplateColumns: '34px 1fr auto', gap: 6, alignItems: 'center', fontSize: 11.5 }}>
      <span style={{ fontWeight: 700, color: 'var(--tx-ink)', opacity: 0.85 }}>{label}</span>
      <div style={{ height: 6, borderRadius: 3, background: 'var(--tx-track)', overflow: 'hidden' }}>
        <div style={{ height: '100%', width: `${Math.max(2, Math.min(100, frac * 100))}%`, background: color, borderRadius: 3 }} />
      </div>
      <span style={{ fontFamily: 'var(--font-mono)', fontWeight: 600, color: 'var(--tx-ink)', minWidth: 62, textAlign: 'right' }}>{value}</span>
    </div>
  );
}

export function TxMeter({ compact = false }: { compact?: boolean }) {
  const s = useRigState('active');
  if (!s || s.status !== 'online' || !s.ptt) return null;
  const swr = s.swr;
  const swrColor = swr === undefined ? 'var(--tx-ink)' : swr >= 3 ? 'var(--tx-bad)' : swr >= 2 ? 'var(--tx-warn)' : 'var(--tx-ok)';
  const max = s.power && s.powerLevel ? Math.round(s.power / s.powerLevel) : undefined;
  const out = s.fwd ?? s.power;
  if (compact) {
    return (
      <div role="status" aria-label="Transmitting" style={{ background: 'var(--tx-box)', color: 'var(--tx-ink)', borderRadius: 'var(--radius-md)', padding: '2px 8px', fontSize: 12, fontWeight: 600, fontFamily: 'var(--font-mono)', whiteSpace: 'nowrap' }}>
        TX{out !== undefined ? ` ${out} W` : ''}{swr !== undefined ? ` · SWR ${swr.toFixed(1)}` : ''}
      </div>
    );
  }
  return (
    <div role="status" aria-label="Transmitting" style={{ background: 'var(--tx-box)', borderRadius: 'var(--radius-lg)', padding: '7px 10px', display: 'flex', flexDirection: 'column', gap: 4 }}>
      <div style={{ color: 'var(--tx-ink)', fontSize: 12, fontWeight: 700, letterSpacing: 1 }}>● Transmitting</div>
      <Bar label="PWR" value={out !== undefined ? `${out}${max ? ` / ${max}` : ''} W` : '–'} frac={out !== undefined && max ? out / max : 0} color="var(--tx-ink)" />
      <Bar label="SWR" value={swr !== undefined ? swr.toFixed(1) : '–'} frac={swr !== undefined ? (swr - 1) / 2 : 0} color={swrColor} />
      <Bar label="ALC" value={s.alc !== undefined ? `${Math.round(s.alc * 100)}%` : '–'} frac={s.alc ?? 0} color="var(--tx-ink)" />
    </div>
  );
}
