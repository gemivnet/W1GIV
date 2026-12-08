// Shared app state: backend status (refreshed every minute) and the station list.
import { createContext, useContext, useEffect, useState } from 'react';
import { api, type Station, type Status } from './api';

interface AppState { status?: Status; stations: Station[]; refresh: () => void }
const Ctx = createContext<AppState>({ stations: [], refresh: () => {} });

export function AppProvider({ children }: { children: React.ReactNode }) {
  const [status, setStatus] = useState<Status>();
  const [stations, setStations] = useState<Station[]>([]);
  const refresh = () => { api.status().then(setStatus, () => {}); api.stations().then(setStations, () => {}); };
  useEffect(() => {
    refresh();
    const t = setInterval(refresh, 60_000);
    return () => clearInterval(t);
  }, []);
  return <Ctx.Provider value={{ status, stations, refresh }}>{children}</Ctx.Provider>;
}

export const useApp = () => useContext(Ctx);

/** The station new QSOs go to today: not an archive, dates cover today; a dated outing wins over the home station
 * (the same rule as src/stations.ts). */
export function liveStation(stations: Station[], today = new Date().toISOString().slice(0, 10)): Station | undefined {
  const on = stations.filter((s) => !s.archive && (!s.from || s.from <= today) && (!s.to || s.to >= today));
  return on.find((s) => s.kind !== 'fixed' && (s.from || s.to)) ?? on[0] ?? stations.find((s) => !s.archive);
}
