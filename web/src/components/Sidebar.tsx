// Left navigation from the canvas's Sidebar component, with live log counts and search. The status card is on the Logbook
// page; here only a line when the server stops answering, since every page needs to know that.
import { useEffect, useState } from 'react';
import { rigsApi } from '../api/rigs';
import { Link, useRouter } from '../router';
import { Icon, type IconName } from './Icon';
import { UtcClock } from './UtcClock';
import { TxMeter } from './TxMeter';
import { n } from '../format';
import type { Status } from '../api';
import { useApp } from '../app';
import { setupApi } from '../api/setup';
import { CLIENT_VERSION } from '../version';

export interface NavItem { key: IconName; label: string; to: string }
export const NAV: { label: string; items: NavItem[] }[] = [
  { label: 'Operate', items: [{ key: 'operate', label: 'Operate', to: '/' }, { key: 'digital', label: 'Digital', to: '/digital' }, { key: 'tune', label: 'Tune & SWR', to: '/tune' }, { key: 'contest', label: 'Contest', to: '/contest' }] },
  { label: 'Log', items: [{ key: 'logbook', label: 'Logbook', to: '/logbook' }, { key: 'qsl', label: 'QSL Cards', to: '/qsl' }, { key: 'awards', label: 'Awards', to: '/awards' }, { key: 'grids', label: 'Map', to: '/grids' }] },
  { label: 'Station', items: [{ key: 'rigs', label: 'Rigs', to: '/rigs' }, { key: 'memories', label: 'Memories', to: '/memories' }, { key: 'scanner', label: 'Scanner', to: '/scanner' }, { key: 'noise', label: 'Noise', to: '/noise' }, { key: 'lab', label: 'Antennas', to: '/antenna-lab' }, { key: 'perf', label: 'Performance', to: '/performance' }, { key: 'stations', label: 'Station Profiles', to: '/stations' }, { key: 'computer', label: 'Station Computer', to: '/station' }, { key: 'settings', label: 'Settings', to: '/settings' }] },
  { label: 'Activity', items: [{ key: 'spots', label: 'Spots & Propagation', to: '/spots' }, { key: 'sats', label: 'Satellites', to: '/satellites' }, { key: 'nets', label: 'Nets & Skeds', to: '/nets' }, { key: 'rules', label: 'Part 97', to: '/rules' }] },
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
        if (!rigs.some((r) => r.control === 'rigctld' && r.rigctld.trim())) { h.add('scanner'); h.add('noise'); }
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

type Versions = Awaited<ReturnType<typeof setupApi.version>>;

/** One line of the versions block, and its colour, hover text and reload offer. */
export interface VersionLine { text: string; title: string; behind: boolean; reloadFor?: string }

/**
 * The three versions in play (the owner, 2026-12-16): this page (client), the server, and each paired station app
 * (host). A page older than the server offers a reload; a host behind the server updates by itself once the station
 * has been idle for 30 minutes. Before the server has answered, its version is "…".
 */
export function versionLines(v: Versions | null, client = CLIENT_VERSION): VersionLine[] {
  const server = v?.version;
  const stale = !!server && client !== 'dev' && client !== server;
  const hosts = v?.stations ?? [];
  return [
    { text: `Client ${client}`, title: 'The version of this page in your browser', behind: stale, ...(stale ? { reloadFor: server } : {}) },
    { text: `Server ${server ?? '…'}`, title: 'The version the W1GIV server runs', behind: false },
    ...hosts.map((h) => {
      const behind = !!server && !!h.version && h.version !== server;
      return {
        text: `Host${hosts.length > 1 ? ` ${h.name}` : ''} ${h.version ?? 'unknown'}${h.online ? '' : ' · offline'}`,
        title: `The station app on ${h.name}${behind ? `: it updates to ${server} by itself once the station has been idle for 30 minutes` : ''}${h.online ? '' : ' (not heard from in the last 2 minutes)'}`,
        behind,
      };
    }),
  ];
}

function VersionLines({ v }: { v: Versions | null }) {
  return (
    <div className="side-versions" style={{ fontSize: 11, color: 'var(--muted)', padding: '4px 10px 0', display: 'flex', flexDirection: 'column', gap: 1, fontVariantNumeric: 'tabular-nums' }}>
      {versionLines(v).map((l, i) => (
        <span key={i} title={l.title} style={l.behind ? { color: 'var(--warn-ink)' } : undefined}>
          {l.text}{l.reloadFor && <> · <button type="button" onClick={() => location.reload()} style={{ border: 0, background: 'none', padding: 0, color: 'var(--accent-ink)', font: 'inherit', cursor: 'pointer' }}>reload for {l.reloadFor}</button></>}
        </span>
      ))}
    </div>
  );
}

function useVersions(): Versions | null {
  const [v, setV] = useState<Versions | null>(null);
  useEffect(() => {
    let live = true;
    const get = () => setupApi.version().then((x) => { if (live) setV(x); }, () => {});
    get();
    const t = setInterval(get, 60_000);
    return () => { live = false; clearInterval(t); };
  }, []);
  return v;
}

export function Sidebar({ status, open, onNavigate, onSearch }: { status?: Status; open: boolean; onNavigate: () => void; onSearch: () => void }) {
  const { path } = useRouter();
  const active = activeKey(path);
  const hidden = useHidden(path);
  const versions = useVersions();
  // the live stations' contacts: an archived station never counts
  const { stations, down } = useApp();
  const total = stations.length ? status?.stations.filter((s) => !stations.some((x) => x.id === s.station && x.archive)).reduce((a, s) => a + s.total, 0) : undefined;
  return (
    <nav aria-label="Main" className={open ? 'ss-side side open' : 'ss-side side'}>
      <style>{`
        .side-status { position: sticky; bottom: -12px; padding: 6px 0 12px; margin-bottom: -12px; background: var(--surface); }
        @media (min-width: 821px) and (max-height: 1000px) { .ss-side.side { gap: 4px; padding-block: 8px; } .side .ss-nav a { height: 24px; } .side .ss-btn.side-search { min-height: 28px; } .side .side-more { padding-top: 1px; } }
      `}</style>
      <div className="ss-brand side-brand" style={{ gap: 10 }}>
        <div style={{ width: 32, height: 32, borderRadius: 'var(--radius-sm)', background: 'var(--ink)', color: 'var(--ground)', display: 'flex', alignItems: 'center', justifyContent: 'center', fontWeight: 700, fontSize: 12, letterSpacing: '-0.02em' }}>W1</div>
        <div><div style={{ fontWeight: 700, fontSize: 15, letterSpacing: '-0.01em' }}>W1GIV</div><div style={{ fontSize: 12, fontWeight: 400, color: 'var(--muted)' }}>Station console</div></div>
      </div>
      <div className="side-clock" style={{ padding: '2px 10px 4px', display: 'flex', flexDirection: 'column', gap: 6 }}><UtcClock size={30} /><TxMeter /></div>
      <button type="button" className="ss-btn side-search" onClick={onSearch} aria-keyshortcuts="Control+K /"><Icon name="search" color="var(--muted)" /><span style={{ flex: 1, textAlign: 'left' }}>Search</span><kbd>Ctrl K</kbd></button>
      {NAV.map((g) => (
        <div key={g.label} style={{ display: 'flex', flexDirection: 'column', gap: 1 }}>
          <div style={{ fontSize: 12, fontWeight: 600, color: 'var(--muted)', padding: '0 10px 4px' }}>{g.label}</div>
          <div className="ss-nav">{g.items.filter((it) => it.key === active || !hidden.has(it.key)).map((it) => {
            const on = it.key === active;
            const badge = it.key === 'logbook' && total !== undefined ? n(total) : '';
            return (
              <Link key={it.key} to={it.to} aria-current={on ? 'page' : undefined} onClick={onNavigate}>
                <Icon name={it.key} color={on ? 'var(--accent-ink)' : 'var(--muted)'} />
                <span style={{ flex: 1 }}>{it.label}</span>
                <span style={{ fontSize: 11, color: 'var(--muted)' }}>{badge}</span>
              </Link>
            );
          })}</div>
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
      <VersionLines v={versions} />
      {down && <div className="side-status" role="status"><div style={{ background: 'var(--surface)', boxShadow: 'var(--shadow-card)', borderRadius: 'var(--radius-lg)', padding: '8px 10px', fontSize: 12, fontWeight: 600, display: 'flex', gap: 7, alignItems: 'baseline' }}><span aria-hidden="true" style={{ width: 7, height: 7, borderRadius: '50%', flex: 'none', background: 'var(--bad-ink)' }} />Server not answering</div></div>}
    </nav>
  );
}
