import { createRoot } from 'react-dom/client';

// Every change to the server carries X-W1GIV: 1 (src/server.ts guard): another web page cannot send that header
// without a CORS preflight the server never answers, so it cannot make the radio transmit or write the log.
{
  const raw = window.fetch.bind(window);
  window.fetch = (input: RequestInfo | URL, init?: RequestInit) => {
    const method = (init?.method ?? (input instanceof Request ? input.method : 'GET')).toUpperCase();
    const url = new URL(input instanceof Request ? input.url : String(input), location.href);
    if (method === 'GET' || method === 'HEAD' || url.origin !== location.origin) return raw(input, init);
    const headers = new Headers(init?.headers ?? (input instanceof Request ? input.headers : undefined));
    headers.set('X-W1GIV', '1');
    return raw(input, { ...init, headers });
  };
}
import { useEffect, useLayoutEffect, useRef, useState, type ComponentType } from 'react';
import { Link, RouterProvider, useRouter } from './router';
import { AppProvider, useApp } from './app';
import { useReminderScheduler } from './api/reminders';
import { Sidebar, NAV, activeKey } from './components/Sidebar';
import { Icon } from './components/Icon';
import { CallPanel, useCallPanel } from './components/CallPanel';
import { Palette, usePaletteKeys } from './components/Palette';
import { Notes } from './components/ui';
import { Boundary } from './components/Boundary';
import Operate from './screens/Operate';
import Digital from './screens/Digital';
import Tune from './screens/Tune';
import Contest from './screens/Contest';
import Logbook from './screens/Logbook';
import QsoDetail from './screens/QsoDetail';
import Qsl from './screens/Qsl';
import Grids from './screens/Grids';
import Awards from './screens/Awards';
import Rigs from './screens/Rigs';
import Memories from './screens/Memories';
import Scanner from './screens/Scanner';
import Noise from './screens/Noise';
import AntennaLab from './screens/AntennaLab';
import Performance from './screens/Performance';
import Stations from './screens/Stations';
import Spots from './screens/Spots';
import Satellites from './screens/Satellites';
import { UtcClock } from './components/UtcClock';
import { TxMeter } from './components/TxMeter';
import { SyncBanner } from './components/SyncBanner';
import { RadioGate, RadioPart } from './components/RadioGate';
import Nets from './screens/Nets';
import Rules from './screens/Rules';
import Setup from './screens/Setup';
import Settings from './screens/Settings';
import Station from './screens/Station';
import { setupApi } from './api/setup';

/** Pages that show the LoTW failure banner: where new QSOs are made and where their upload state is read. */
const SYNC_BANNER = new Set(['/', '/logbook']);
/** Pages that drive the radio: grey and inert, with a Restart radio card, while it is not answering. */
const RADIO_PAGES = new Set(['/', '/digital', '/tune', '/scanner']);

const ROUTES: Record<string, ComponentType> = {
  '/': Operate, '/digital': Digital, '/tune': Tune, '/contest': Contest, '/logbook': Logbook, '/qsl': Qsl, '/awards': Awards, '/grids': Grids,
  '/rigs': Rigs, '/memories': Memories, '/scanner': Scanner, '/noise': Noise, '/antenna-lab': AntennaLab, '/performance': Performance, '/stations': Stations,
  '/spots': Spots, '/satellites': Satellites, '/nets': Nets, '/rules': Rules, '/setup': Setup, '/settings': Settings, '/station': Station,
};

function Page() {
  const { path } = useRouter();
  const p = path.split('?')[0]!.replace(/\/+$/, '') || '/';
  const qso = p.match(/^\/qso\/(\d+)$/);
  if (qso) return <QsoDetail id={Number(qso[1])} />;
  const Screen = ROUTES[p];
  if (!Screen) return <div className="empty">Nothing here. <Link to="/">Back to Operate</Link></div>;
  return <Screen />;
}

function Shell() {
  const { status } = useApp();
  const { path, go } = useRouter();
  const [open, setOpen] = useState(false);
  const [search, setSearch] = useState(false);
  const panel = useCallPanel();
  const menu = useRef<HTMLButtonElement>(null);
  usePaletteKeys(() => { setOpen(false); setSearch(true); });
  useReminderScheduler(go);
  const current = NAV.flatMap((g) => g.items).find((i) => i.key === activeKey(path));
  const route = path.split('?')[0]!.replace(/\/+$/, '') || '/';
  const name = route.startsWith('/qso/') ? 'Contact' : route === '/setup' ? 'Setup' : current?.label ?? 'Not found';
  // a server with no station profile at all has not been set up: open the setup steps once
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => { setupApi.state().then((s) => { if (s.needed && location.pathname !== '/setup') go('/setup'); }, () => {}); }, []);
  // before the page's own effects, so a page that puts something in the title (Digital's callers) has the last word
  useLayoutEffect(() => { document.title = `${name} · W1GIV`; }, [route, name]);
  // Escape closes the phone menu and puts the focus back on its button
  useEffect(() => {
    if (!open) return;
    const on = (e: KeyboardEvent) => { if (e.key === 'Escape') { setOpen(false); menu.current?.focus(); } };
    addEventListener('keydown', on);
    return () => removeEventListener('keydown', on);
  }, [open]);
  return (
    <div className={panel ? 'app with-call' : 'app'}>
      <a className="skip" href="#main" onClick={(e) => { e.preventDefault(); setOpen(false); document.getElementById('main')?.focus(); }}>Skip to content</a>
      <div className="topbar">
        <button ref={menu} className="btn" aria-label={open ? 'Close menu' : 'Open menu'} aria-expanded={open} onClick={() => setOpen(!open)} style={{ padding: '0 8px' }}><Icon name="menu" /></button>
        <span className="brand" style={{ fontWeight: 700 }}>W1GIV</span>
        <span style={{ fontSize: 15, fontWeight: 600, minWidth: 0, flex: '0 1 auto', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{current?.label}</span>
        <div style={{ marginLeft: 'auto', display: 'flex', gap: 8, alignItems: 'center', flexShrink: 0 }}><TxMeter compact /><UtcClock size={18} label={false} /><button className="btn" aria-label="Search" onClick={() => { setOpen(false); setSearch(true); }} style={{ padding: '0 8px' }}><Icon name="search" /></button></div>
      </div>
      <Sidebar status={status} open={open} onNavigate={() => setOpen(false)} onSearch={() => { setOpen(false); setSearch(true); }} />
      <Boundary name={route}><CallPanel /></Boundary>
      <main className="page" id="main" tabIndex={-1}><Boundary name={route}>{SYNC_BANNER.has(route) && <SyncBanner />}{RADIO_PAGES.has(route) ? <RadioGate>{route === '/scanner' || route === '/tune' ? <RadioPart style={{ display: 'flex', flexDirection: 'column', gap: 18 }}><Page /></RadioPart> : <Page />}</RadioGate> : <Page />}</Boundary></main>
      <Palette open={search} onClose={() => setSearch(false)} />
      <Notes />
      {/* says the new page's name to a screen reader */}
      <div className="sr" role="status">{name}</div>
    </div>
  );
}

createRoot(document.getElementById('root')!).render(
  <RouterProvider><AppProvider><Shell /></AppProvider></RouterProvider>,
);
