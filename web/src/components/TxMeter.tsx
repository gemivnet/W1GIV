// Under the station clock: while the active radio transmits, what it is putting out (from the radio's own meters).
// SWR turns amber at 2 and red at 3, the server's default warn and stop levels.
import { useRigState } from '../api/rigs';

export function TxMeter({ compact = false }: { compact?: boolean }) {
  const s = useRigState('active');
  if (!s || s.status !== 'online' || !s.ptt) return null;
  const swr = s.swr;
  const bg = swr === undefined ? '#B0001A' : swr >= 3 ? '#B0001A' : swr >= 2 ? '#B85C00' : '#0B7A3B';
  const parts = [s.fwd !== undefined ? `${s.fwd} W` : s.power !== undefined ? `${s.power} W set` : null, swr !== undefined ? `SWR ${swr.toFixed(1)}` : null,
    !compact && s.alc !== undefined ? `ALC ${Math.round(s.alc * 100)}%` : null].filter(Boolean);
  return (
    <div role="status" aria-label="Transmitting" style={{ display: 'flex', alignItems: 'center', gap: 6, background: bg, color: '#fff', borderRadius: 8, padding: compact ? '2px 8px' : '5px 10px', fontSize: compact ? 12 : 13, fontWeight: 600, fontFamily: 'var(--mono, monospace)', whiteSpace: 'nowrap' }}>
      <span style={{ width: 8, height: 8, borderRadius: 4, background: '#fff' }} />TX{parts.length ? ` · ${parts.join(' · ')}` : ''}
    </div>
  );
}
