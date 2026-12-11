// Shared app state: backend status (refreshed every minute) and the station list.
import { createContext, useContext, useEffect, useState } from 'react';
import { wsjtxApi } from './api/wsjtx';
import { api, type Station, type Status } from './api';

interface AppState { status?: Status; /** The server did not answer the last status poll. */ down: boolean; stations: Station[]; refresh: () => void }
const Ctx = createContext<AppState>({ down: false, stations: [], refresh: () => {} });

export function AppProvider({ children }: { children: React.ReactNode }) {
  const [status, setStatus] = useState<Status>();
  const [stations, setStations] = useState<Station[]>([]);
  const [down, setDown] = useState(false);
  const refresh = () => { wsjtxApi.watching().catch(() => {}); api.status().then((s) => { setStatus(s); setDown(false); }, () => setDown(true)); api.stations().then(setStations, () => {}); };
  useEffect(() => {
    refresh();
    const t = setInterval(refresh, down ? 5_000 : 60_000);
    return () => clearInterval(t);
  }, [down]);
  return <Ctx.Provider value={{ status, down, stations, refresh }}>{children}</Ctx.Provider>;
}

export const useApp = () => useContext(Ctx);

/** Today where the operator is: station dates are local days, and the UTC date is already tomorrow in the evening. */
const localToday = () => new Date().toLocaleDateString('en-CA');

/** The station new QSOs go to today: not an archive, dates cover today; a dated outing wins over the home station
 * (the same rule as src/stations.ts). */
export function liveStation(stations: Station[], today = localToday()): Station | undefined {
  const on = stations.filter((s) => !s.archive && (!s.from || s.from <= today) && (!s.to || s.to >= today));
  return on.find((s) => s.kind !== 'fixed' && (s.from || s.to)) ?? on[0] ?? stations.find((s) => !s.archive);
}
