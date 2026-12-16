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
  const refresh = () => { api.status().then((s) => { setStatus(s); setDown(false); }, () => setDown(true)); api.stations().then(setStations, () => {}); };
  useEffect(() => {
    refresh();
    const t = setInterval(refresh, down ? 5_000 : 60_000);
    return () => clearInterval(t);
  }, [down]);
  usePresence();
  return <Ctx.Provider value={{ status, down, stations, refresh }}>{children}</Ctx.Provider>;
}

/** How long after the last touch, key or scroll the operator still counts as at the page. */
export const PRESENT_MS = 10 * 60_000;

/**
 * Tells the server someone is at this page: it is visible and was used in the last 10 minutes. Calling CQ again
 * stops without it (src/features/wsjtx.ts, pageAt). A tab left open in the background, or a screen nobody touches,
 * does not count.
 */
function usePresence() {
  useEffect(() => {
    let lastUse = Date.now(), lastSent = 0;
    const present = () => document.visibilityState === 'visible' && Date.now() - lastUse < PRESENT_MS;
    const send = () => { if (present()) { lastSent = Date.now(); wsjtxApi.watching().catch(() => {}); } };
    const used = () => { lastUse = Date.now(); if (Date.now() - lastSent > 20_000) send(); };
    const events = ['pointerdown', 'keydown', 'wheel', 'touchstart'] as const;
    for (const e of events) window.addEventListener(e, used, { passive: true });
    document.addEventListener('visibilitychange', send);
    send();
    const t = setInterval(send, 30_000);
    return () => { clearInterval(t); for (const e of events) window.removeEventListener(e, used); document.removeEventListener('visibilitychange', send); };
  }, []);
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
