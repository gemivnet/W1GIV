// Small shared pieces: segmented control, mock-data marker, loading and error states.
import { useEffect, useState, type ReactNode } from 'react';

const PHONE = '(max-width: 820px)';
/** True below 820 px (the phone layout in styles.css), kept current as the window resizes. */
export function useNarrow(): boolean {
  const [narrow, setNarrow] = useState(() => typeof window !== 'undefined' && window.matchMedia(PHONE).matches);
  useEffect(() => {
    const m = window.matchMedia(PHONE);
    const on = () => setNarrow(m.matches);
    on();
    m.addEventListener('change', on);
    return () => m.removeEventListener('change', on);
  }, []);
  return narrow;
}

export function Seg<T extends string>({ value, options, onChange, label, large }: { value: T; options: readonly T[] | { value: T; label: string }[]; onChange: (v: T) => void; label: string; large?: boolean }) {
  const opts = (options as (T | { value: T; label: string })[]).map((o) => (typeof o === 'string' ? { value: o, label: o } : o));
  return (
    <div className={large ? 'seg lg' : 'seg'} role="group" aria-label={label}>
      {opts.map((o) => (
        <button key={o.value} type="button" className={o.value === value ? 'on' : ''} aria-pressed={o.value === value} onClick={() => onChange(o.value)}>{o.label}</button>
      ))}
    </div>
  );
}

/**
 * MOCK MARKER. Every screen or panel that renders data from web/src/mock/ must show this chip in its header, so
 * nobody mistakes invented data for the real log. When the panel switches to a real API, remove the chip and the
 * mock import together (and update web/src/sources.ts).
 */
export function Mock({ what }: { what?: string }) {
  return <span className="mock" title={what ? `${what} is not connected yet: this is mock data` : 'Not connected yet: this is mock data'}>Mock data</span>;
}

export function Loading({ what = 'Loading' }: { what?: string }) {
  return <div className="empty">{what}…</div>;
}

export function Failed({ error, retry }: { error: string; retry?: () => void }) {
  return (
    <div className="empty" role="alert">
      Could not load: {error} {retry && <button className="btn" style={{ marginLeft: 8 }} onClick={retry}>Try again</button>}
    </div>
  );
}

export function PageHeader({ title, sub, children }: { title: string; sub?: ReactNode; children?: ReactNode }) {
  return (
    <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
      <h1>{title}</h1>
      {sub && <span style={{ fontSize: 14, color: 'var(--muted)' }}>{sub}</span>}
      <div style={{ flex: 1 }} />
      {children}
    </header>
  );
}
