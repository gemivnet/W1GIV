// Left navigation from the canvas's Sidebar component, with live log counts and sync state.
import { useApp } from '../app';
import { useEffect, useState } from 'react';
import { useNotifyPermission } from '../api/reminders';
import { rigsApi } from '../api/rigs';
import { Link, useRouter } from '../router';
import { Icon, type IconName } from './Icon';
import { UtcClock } from './UtcClock';
import { TxMeter } from './TxMeter';
import { ago, n } from '../format';
import type { Status } from '../api';

export interface NavItem { key: IconName; label: string; to: string }
export const NAV: { label: string; items: NavItem[] }[] = [
  { label: 'OPERATE', items: [{ key: 'operate', label: 'Operate', to: '/' }, { key: 'digital', label: 'Digital', to: '/digital' }, { key: 'tune', label: 'Tune & SWR', to: '/tune' }, { key: 'contest', label: 'Contest', to: '/contest' }] },
  { label: 'LOG', items: [{ key: 'logbook', label: 'Logbook', to: '/logbook' }, { key: 'qsl', label: 'QSL Cards', to: '/qsl' }, { key: 'awards', label: 'Awards', to: '/awards' }] },
  { label: 'STATION', items: [{ key: 'rigs', label: 'Rigs', to: '/rigs' }, { key: 'memories', label: 'Memories', to: '/memories' }, { key: 'scanner', label: 'Scanner', to: '/scanner' }, { key: 'lab', label: 'Antennas', to: '/antenna-lab' }, { key: 'perf', label: 'Performance', to: '/performance' }, { key: 'stations', label: 'Station Profiles', to: '/stations' }] },
  { label: 'ACTIVITY', items: [{ key: 'spots', label: 'Spots & Propagation', to: '/spots' }, { key: 'sats', label: 'Satellites', to: '/satellites' }, { key: 'nets', label: 'Nets & Skeds', to: '/nets' }] },
];

/**
 * Pages that only make sense once something exists: Memories needs a library entry, Scanner needs a radio on rigctld
 * and memory channels to step through. Hidden until then, back by themselves (checked every minute and on each page
 * change). Unknown (the check failed) counts as usable, so a server hiccup never hides a page.
 */
function useHidden(path: string): Set<IconName> {
  const [hidden, setHidden] = useState<Set<IconName>>(new Set());
  useEffect(() => {
    let live = true;
    const check = () => {
      Promise.all([rigsApi.list(), rigsApi.memories()]).then(([rigs, mems]) => {
        if (!live) return;
        const h = new Set<IconName>();
        if (mems.length === 0) h.add('memories');
        // the range scan works without memories; it only needs a radio it can reach
        if (!rigs.some((r) => r.control === 'rigctld' && r.rigctld.trim())) h.add('scanner');
        setHidden((prev) => (prev.size === h.size && [...h].every((k) => prev.has(k)) ? prev : h));
      }, () => { if (live) setHidden(new Set()); });
    };
    check();
    const t = setInterval(check, 60_000);
    return () => { live = false; clearInterval(t); };
  }, [path]);
  return hidden;
}

/** The nav item for a path, or null for a page that is not in the menu (the 404 page highlights nothing). */
export function activeKey(path: string): IconName | null {
  const p = path.split('?')[0]!.replace(/\/+$/, '') || '/';
  if (p.startsWith('/qso/')) return 'logbook';
  for (const g of NAV) for (const it of g.items) if (p === it.to || (it.to !== '/' && p.startsWith(`${it.to}/`))) return it.key;
  return null;
}

export function Sidebar({ status, open, onNavigate }: { status?: Status; open: boolean; onNavigate: () => void }) {
  const { path } = useRouter();
  const active = activeKey(path);
  const hidden = useHidden(path);
  const total = status?.stations.reduce((a, s) => a + s.total, 0);
  const certs = status && Array.isArray(status.certificates) ? status.certificates : [];
  const cert = certs.find((c) => c.status === 'active') ?? certs[0];
  const sync = status?.lastSync;
  const { down } = useApp();
  return (
    <nav aria-label="Main" className={open ? 'side open' : 'side'}>
      <div className="side-brand" style={{ display: 'flex', alignItems: 'center', gap: 10, padding: '0 8px' }}>
        <div style={{ width: 32, height: 32, borderRadius: 9, background: 'var(--ink)', color: '#fff', display: 'flex', alignItems: 'center', justifyContent: 'center', fontWeight: 700, fontSize: 12, letterSpacing: '-0.02em' }}>W1</div>
        <div><div style={{ fontWeight: 700, fontSize: 15, letterSpacing: '-0.01em' }}>W1GIV</div><div style={{ fontSize: 12, color: 'var(--muted)' }}>Station console</div></div>
      </div>
      <div className="side-clock" style={{ padding: '2px 10px 4px', display: 'flex', flexDirection: 'column', gap: 6 }}><UtcClock size={34} /><TxMeter /></div>
      {NAV.map((g) => (
        <div key={g.label} style={{ display: 'flex', flexDirection: 'column', gap: 1 }}>
          <div style={{ fontSize: 11, fontWeight: 600, color: 'var(--muted)', padding: '0 10px 4px', letterSpacing: '0.02em' }}>{g.label}</div>
          {g.items.filter((it) => it.key === active || !hidden.has(it.key)).map((it) => {
            const on = it.key === active;
            const badge = it.key === 'logbook' && total !== undefined ? n(total) : '';
            return (
              <Link key={it.key} to={it.to} className="nav" aria-current={on ? 'page' : undefined} onClick={onNavigate}>
                <Icon name={it.key} color={on ? 'var(--link)' : 'var(--muted)'} />
                <span style={{ flex: 1 }}>{it.label}</span>
                <span style={{ fontSize: 11, color: 'var(--muted)' }}>{badge}</span>
              </Link>
            );
          })}
          {g.items.some((it) => it.key !== active && hidden.has(it.key)) && (
            <div className="side-more">
              Not in use yet:{' '}
              {g.items.filter((it) => it.key !== active && hidden.has(it.key)).map((it, i) => (
                <span key={it.key}>{i > 0 && ', '}<Link to={it.to} onClick={onNavigate}>{it.label}</Link></span>
              ))}
            </div>
          )}
        </div>
      ))}
      <div style={{ flex: 1 }} />
      <div style={{ background: '#fff', border: '1px solid var(--line)', borderRadius: 10, padding: '10px 12px', display: 'flex', flexDirection: 'column', gap: 5, fontSize: 12 }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 7 }}>
          <span style={{ width: 7, height: 7, borderRadius: '50%', background: down ? '#C8102E' : status ? 'var(--green)' : '#C7C7CC' }} />
          <span style={{ fontWeight: 600 }}>w1giv server</span>
          <span style={{ color: 'var(--muted)', marginLeft: 'auto' }}>{down ? 'not answering' : status ? 'online' : 'connecting'}</span>
        </div>
        <div style={{ color: 'var(--muted)' }}>LoTW {sync ? `${sync.ok ? 'synced' : 'sync failed'} ${ago(sync.finished)}` : 'not synced yet'}</div>
        <div style={{ color: 'var(--muted)' }}>{cert ? `Certificate ${cert.call}: ${cert.status.replace('-', ' ')}` : 'No LoTW certificate'}</div>
        <Notify />
      </div>
    </nav>
  );
}

/** Reminder notifications for this browser: on, off (ask), blocked, or not available. */
function Notify() {
  const [st, ask] = useNotifyPermission();
  if (st === 'unsupported') return <div style={{ color: 'var(--muted)' }}>Reminders: this browser has no notifications</div>;
  if (st === 'granted') return <div style={{ color: 'var(--muted)' }}>Reminders: notifications on</div>;
  if (st === 'denied') return <div style={{ color: 'var(--muted)' }}>Reminders: notifications blocked in browser settings</div>;
  return <div style={{ color: 'var(--muted)' }}>Reminders: <button type="button" onClick={ask} style={{ border: 0, background: 'none', padding: 0, font: 'inherit', color: 'var(--link)', cursor: 'pointer' }}>turn on notifications</button></div>;
}
