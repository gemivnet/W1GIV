// Reminders: the server keeps what to be reminded of; this tab shows browser notifications for them.
import { useEffect, useState } from 'react';
import { ApiError, netFetch } from '../api';
import { neededAlerts } from '../components/spots/alerts';
import { noSpottingHelp } from '../components/spots/contestGuard';
import { rigsApi } from './rigs';
import { spotsApi } from './spots';

export interface Reminder { id: string; kind: 'net' | 'sked' | 'sat'; title: string; at: string; leadMin: number; detail: string; link: string }
export interface SatReminder { id: number; norad: number; sat: string; aos: string; los: string; leadMin: number }
export interface ReminderSettings { nets: Record<string, number>; sats: SatReminder[] }

async function req<T>(path: string, init?: { method?: string; body?: unknown }): Promise<T> {
  const res = await netFetch(path, init?.body === undefined ? { method: init?.method } : {
    method: init.method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(init.body),
  });
  const body = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (body as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, body);
  return body as T;
}

export const remindersApi = {
  upcoming: (hours = 36) => req<Reminder[]>(`/api/reminders?hours=${hours}`),
  settings: () => req<ReminderSettings>('/api/reminders/settings'),
  /** A followed directory net: remind `leadMin` minutes before, or null for no reminder. */
  setNet: (key: string, leadMin: number | null) => req<{ key: string; leadMin: number | null }>(`/api/reminders/nets/${encodeURIComponent(key)}`, { method: 'PUT', body: { leadMin } }),
  addSat: (p: { norad: number; sat: string; aos: string; los: string; leadMin?: number }) => req<SatReminder>('/api/reminders/sats', { method: 'POST', body: { leadMin: 5, ...p } }),
  removeSat: (id: number) => req<{ deleted: number }>(`/api/reminders/sats/${id}`, { method: 'DELETE' }),
};

export type NotifyState = 'unsupported' | 'default' | 'granted' | 'denied';
const notifyState = (): NotifyState => (typeof Notification === 'undefined' ? 'unsupported' : Notification.permission);

/** Browser notification permission, and a function to ask for it (must run from a click). */
export function useNotifyPermission(): [NotifyState, () => void] {
  const [s, setS] = useState<NotifyState>(notifyState);
  const ask = () => { if (typeof Notification !== 'undefined') void Notification.requestPermission().then(() => setS(notifyState())); };
  return [s, ask];
}

const FIRED = 'w1giv.reminders.fired';
const fired = (): Record<string, number> => { try { return JSON.parse(localStorage.getItem(FIRED) ?? '{}') as Record<string, number>; } catch { return {}; } };
/** Mark a reminder shown (shared by every tab of this browser), forgetting ones older than two days. */
function claim(id: string): boolean {
  const f = fired();
  if (f[id]) return false;
  const cut = Date.now() - 2 * 86_400_000;
  for (const k of Object.keys(f)) if (f[k]! < cut) delete f[k];
  f[id] = Date.now();
  localStorage.setItem(FIRED, JSON.stringify(f));
  return true;
}

/** How far ahead the scheduler asks for reminders: the longest lead (24 h) plus its 5 minute refresh. */
export const REMINDER_WINDOW_H = 25;

/** When a reminder is due: `leadMin` before its start. */
export const dueAt = (r: Pick<Reminder, 'at' | 'leadMin'>) => Date.parse(r.at) - r.leadMin * 60_000;

/**
 * Runs in the app shell: fetches upcoming reminders every 5 minutes and shows a notification when each is due.
 * One that came due while no tab was open is shown late only if its event has not started yet.
 */
export function useReminderScheduler(navigate: (to: string) => void): void {
  useEffect(() => {
    let timers: ReturnType<typeof setTimeout>[] = [];
    const show = (r: Reminder) => {
      if (notifyState() !== 'granted' || !claim(r.id)) return;
      const mins = Math.round((Date.parse(r.at) - Date.now()) / 60_000);
      const n = new Notification(r.title, {
        body: [mins > 0 ? `In ${mins} min` : 'Starting now', r.detail].filter(Boolean).join(' · '), tag: r.id,
      });
      n.onclick = () => { window.focus(); navigate(r.link); n.close(); };
    };
    const plan = (list: Reminder[]) => {
      timers.forEach(clearTimeout);
      timers = [];
      const now = Date.now();
      for (const r of list) {
        const wait = dueAt(r) - now;
        if (Date.parse(r.at) <= now) continue;
        if (wait <= 0) show(r);
        else if (wait < 6 * 60_000) timers.push(setTimeout(() => show(r), wait));
      }
    };
    // a day and an hour ahead: a reminder may be set up to 24 h (1440 min) before its event
    const tick = () => { remindersApi.upcoming(REMINDER_WINDOW_H).then(plan, () => {}); };
    tick();
    const t = setInterval(tick, 5 * 60_000);
    // Needed spots: once a minute, and only with the switch on the Spots page turned on
    const spots = () => { if (spotAlertsOn() && notifyState() === 'granted') void alertSpots(navigate).catch(() => {}); };
    spots();
    const ts = setInterval(spots, 60_000);
    return () => { clearInterval(t); clearInterval(ts); timers.forEach(clearTimeout); };
  }, [navigate]);
}

// ── Needed-spot notifications ────────────────────────────────────────────────

const ALERTS = 'w1giv.spotAlerts', ALERTED = 'w1giv.spotAlerts.shown';
/** Off until the operator turns it on (Spots page), per browser. */
export const spotAlertsOn = () => { try { return localStorage.getItem(ALERTS) === '1'; } catch { return false; } };

/** The switch for needed-spot notifications. Turning it on asks for permission, so call it from a click. */
export function useSpotAlerts(): { on: boolean; perm: NotifyState; set: (on: boolean) => void } {
  const [on, setOn] = useState(spotAlertsOn);
  const [perm, ask] = useNotifyPermission();
  return { on, perm, set: (v) => {
    if (v && perm === 'default') ask();
    try { localStorage.setItem(ALERTS, v ? '1' : '0'); } catch { /* private window */ }
    setOn(v);
  } };
}

async function alertSpots(navigate: (to: string) => void): Promise<void> {
  const list = await spotsApi.list({ award: 'DXCC,WAS', status: 'new', limit: 200 });
  if (!list.length) return;
  // silent while a contest log in a "not assisted" category runs: an alert is spotting help
  const [rigs, contest] = await Promise.all([rigsApi.list(), noSpottingHelp()]);
  if (contest) return;
  // Read, decide and write in one go, so two tabs do not both show it
  let shown: Record<string, number> = {};
  try { shown = JSON.parse(localStorage.getItem(ALERTED) ?? '{}') as Record<string, number>; } catch { /* start again */ }
  const r = neededAlerts(list, rigs, shown, Date.now());
  try { localStorage.setItem(ALERTED, JSON.stringify(r.shown)); } catch { return; }
  for (const a of r.alerts) {
    const n = new Notification(a.title, { body: a.body, tag: `spot ${a.key}` });
    n.onclick = () => { window.focus(); navigate('/spots'); n.close(); };
  }
}
