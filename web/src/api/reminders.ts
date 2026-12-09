// Reminders: the server keeps what to be reminded of; this tab shows browser notifications for them.
import { useEffect, useState } from 'react';
import { ApiError, netFetch } from '../api';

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
    return () => { clearInterval(t); timers.forEach(clearTimeout); };
  }, [navigate]);
}
