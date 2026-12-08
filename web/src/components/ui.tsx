// Small shared pieces: segmented control, sample-data marker, loading and error states.
import type { ReactNode } from 'react';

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

/** Marks screens or panels that show invented data until the backend for them exists. */
export function Sample({ what }: { what?: string }) {
  return <span className="sample" title={what ? `${what} is not connected yet: this is example data` : 'Not connected yet: this is example data'}>Sample data</span>;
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
