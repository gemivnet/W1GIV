// The last few QSOs of any mode; a new one slides in and glows for a few seconds. The logbook is one click away.
import { useEffect, useRef, useState } from 'react';
import { api } from '../../api';
import { usePoll } from '../../api/spots';
import type { WInstance } from '../../api/wsjtx';
import { rst } from '../../format';
import { useRouter } from '../../router';
import { CallLink } from '../CallLink';

/** A row that opens a QSO: a div, so the call inside can be its own link. */
function QsoRow({ id, children, style, className }: { id: number; children: React.ReactNode; style: React.CSSProperties; className?: string }) {
  const { go } = useRouter();
  return (
    <div role="link" tabIndex={0} className={className ? `click ${className}` : 'click'} onClick={() => go(`/qso/${id}`)} onKeyDown={(e) => { if (e.key === 'Enter') go(`/qso/${id}`); }}
      style={{ cursor: 'pointer', color: 'var(--ink)', ...style }}>{children}</div>
  );
}

/** `bump` changing loads the list again now (a QSO was just logged), not at the next 15 s poll. */
export function RecentContacts({ inst, bump }: { inst: WInstance | undefined; bump: unknown }) {
  const list = usePoll(() => api.qsos({ limit: 5 }), [], 15_000);
  const { reload } = list;
  const first = useRef(true);
  useEffect(() => { if (first.current) first.current = false; else reload(); }, [bump, reload]);
  const seen = useRef<Set<number> | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const [fresh, setFresh] = useState<Set<number>>(new Set());
  useEffect(() => {
    if (!list.data) return;
    const ids = list.data.rows.map((q) => q.id), prev = seen.current;
    seen.current = new Set(ids);
    const n = prev ? ids.filter((i) => !prev.has(i)) : [];
    if (!n.length) return;
    // the timer lives in a ref, not an effect cleanup: the next poll must not cancel it and leave the glow on
    setFresh(new Set(n));
    clearTimeout(timer.current);
    timer.current = setTimeout(() => setFresh(new Set()), 4000);
  }, [list.data]);
  useEffect(() => () => clearTimeout(timer.current), []);
  const line: React.CSSProperties = { fontSize: 12, color: 'var(--muted)' };
  return (
    <section className="ss-panel" aria-label="Recent contacts" style={{ padding: '10px 14px', display: 'flex', flexDirection: 'column', gap: 2, maxWidth: inst ? undefined : 720 }}>
      <div style={{ display: 'flex', alignItems: 'center' }}><h2 style={{ fontSize: 13, margin: 0 }}>Recent contacts</h2><div style={{ flex: 1 }} /><a href="/logbook" style={{ fontSize: 12 }}>{list.data ? `All ${list.data.total.toLocaleString('en-US')} QSOs` : 'Logbook'}</a></div>
      {inst?.logged.filter((l) => !l.id).map((l, i) => <div key={`held${i}`} style={{ fontSize: 12, color: 'var(--warn-ink)' }}><CallLink call={l.call} /> held, not logged yet: {l.error}</div>)}
      {list.error ? <div style={line}>Could not load: {list.error}</div>
        : !list.data ? <div style={line}>Loading…</div>
        : list.data.rows.length === 0 ? <div style={line}>No contacts in the log yet.</div>
        : list.data.rows.map((q) => {
          const parts = [rst(q), q.fields.TX_PWR ? `${Math.round(Number(q.fields.TX_PWR))} W` : '', q.fields.MY_ANTENNA ?? ''].filter(Boolean);
          const isNew = fresh.has(q.id);
          return (
            <QsoRow key={q.id} id={q.id} className={isNew ? 'qso-new' : undefined} style={{ fontSize: 12, lineHeight: '18px', display: 'flex', justifyContent: 'space-between', gap: 10, padding: '0 6px', borderRadius: 5 }}>
              <span style={{ whiteSpace: 'nowrap' }}><CallLink call={q.call} />{isNew && <span className="ss-tag ss-good" style={{ marginLeft: 6 }}>logged</span>}</span>
              <span className="dg-ell" style={{ color: 'var(--muted)' }}>{[`${q.time.slice(11, 16)} UTC`, q.band.toLowerCase(), q.mode, ...parts].join(' · ')}</span>
            </QsoRow>
          );
        })}
    </section>
  );
}
