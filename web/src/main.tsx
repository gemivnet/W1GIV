import { createRoot } from 'react-dom/client';
import { useState, type ComponentType } from 'react';
import { RouterProvider, useRouter } from './router';
import { AppProvider, useApp } from './app';
import { useReminderScheduler } from './api/reminders';
import { Sidebar, NAV, activeKey } from './components/Sidebar';
import { Icon } from './components/Icon';
import Operate from './screens/Operate';
import Digital from './screens/Digital';
import Contest from './screens/Contest';
import Logbook from './screens/Logbook';
import QsoDetail from './screens/QsoDetail';
import Qsl from './screens/Qsl';
import Awards from './screens/Awards';
import Rigs from './screens/Rigs';
import Memories from './screens/Memories';
import Scanner from './screens/Scanner';
import AntennaLab from './screens/AntennaLab';
import Stations from './screens/Stations';
import Spots from './screens/Spots';
import Satellites from './screens/Satellites';
import Nets from './screens/Nets';

const ROUTES: Record<string, ComponentType> = {
  '/': Operate, '/digital': Digital, '/contest': Contest, '/logbook': Logbook, '/qsl': Qsl, '/awards': Awards,
  '/rigs': Rigs, '/memories': Memories, '/scanner': Scanner, '/antenna-lab': AntennaLab, '/stations': Stations,
  '/spots': Spots, '/satellites': Satellites, '/nets': Nets,
};

function Page() {
  const { path } = useRouter();
  const p = path.split('?')[0]!.replace(/\/+$/, '') || '/';
  const qso = p.match(/^\/qso\/(\d+)$/);
  if (qso) return <QsoDetail id={Number(qso[1])} />;
  const Screen = ROUTES[p];
  if (!Screen) return <div className="empty">Nothing here. <a href="/">Back to Operate</a></div>;
  return <Screen />;
}

function Shell() {
  const { status } = useApp();
  const { path, go } = useRouter();
  const [open, setOpen] = useState(false);
  useReminderScheduler(go);
  const current = NAV.flatMap((g) => g.items).find((i) => i.key === activeKey(path));
  return (
    <div className="app">
      <div className="topbar">
        <button className="btn" aria-label={open ? 'Close menu' : 'Open menu'} aria-expanded={open} onClick={() => setOpen(!open)} style={{ padding: '0 8px' }}><Icon name="menu" /></button>
        <span style={{ fontWeight: 700 }}>W1GIV</span>
        <span className="dim" style={{ fontSize: 13 }}>{current?.label}</span>
      </div>
      <Sidebar status={status} open={open} onNavigate={() => setOpen(false)} />
      <main className="page"><Page /></main>
    </div>
  );
}

createRoot(document.getElementById('root')!).render(
  <RouterProvider><AppProvider><Shell /></AppProvider></RouterProvider>,
);
