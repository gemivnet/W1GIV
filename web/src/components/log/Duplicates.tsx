// "You may already have this one": the QSOs in the log that look like the one about to be saved.
import type { Qso } from '../../api';
import { Link } from '../../router';
import { date, mode, utc } from '../../format';
import { bandName as band } from './list';

export function Duplicates({ list, children }: { list: Qso[]; children?: React.ReactNode }) {
  if (!list.length) return null;
  return (
    <div role="status" className="ss-warn" style={{ borderRadius: 'var(--radius-lg)', padding: '8px 12px', fontSize: 13, display: 'flex', flexDirection: 'column', gap: 6 }}>
      <span style={{ fontWeight: 600 }}>Probably already in the log</span>
      {list.slice(0, 3).map((q) => (
        <span key={q.id}>{q.call}, {band(q.band)} {mode(q)}, {date(q.time)} {utc(q.time)} UTC{q.fields.APP_W1GIV_BUSTED === 'Y' ? ', marked busted' : q.lotw.status === 'in_lotw' || q.lotw.sent ? ', already in LoTW' : ''}. <Link to={`/qso/${q.id}`}>Open it</Link></span>
      ))}
      {children && <span style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>{children}</span>}
    </div>
  );
}
