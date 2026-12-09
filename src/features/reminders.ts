// Reminders: what is coming up that the owner asked to be reminded of. The browser shows the notifications (the
// web app schedules them from GET /api/reminders while a tab is open); the server only keeps the choices.
//   - his own nets and skeds: nets_mine.reminder_min
//   - followed directory nets: reminders_nets (lead minutes per directory key)
//   - satellite passes he picked: reminders_sats
import type { Log } from '../db.js';
import { clock } from '../extras.js';
import { calendar, calendarZone } from './nets.js';
import { localDate } from './nets/parse.js';
import { Reply, type Feature } from './types.js';

export interface Reminder { id: string; kind: 'net' | 'sked' | 'sat'; title: string; at: string; leadMin: number; detail: string; link: string }
export interface SatReminder { id: number; norad: number; sat: string; aos: string; los: string; leadMin: number }

const lead = (v: unknown, def: number): number | null => {
  if (v === null) return null;
  const n = v === undefined ? def : Number(v);
  return Number.isInteger(n) && n >= 0 && n <= 24 * 60 ? n : NaN;
};

export function satReminders(log: Log, from = clock()): SatReminder[] {
  return (log.db.prepare('SELECT id, norad, sat, aos, los, lead_min FROM reminders_sats WHERE los >= ? ORDER BY aos').all(from.toISOString()) as
    { id: number; norad: number; sat: string; aos: string; los: string; lead_min: number }[])
    .map((r) => ({ id: r.id, norad: r.norad, sat: r.sat, aos: r.aos, los: r.los, leadMin: r.lead_min }));
}

/** Everything with a reminder that starts in the next `hours` (default 36), soonest first. */
export async function upcoming(log: Log, hours = 36): Promise<Reminder[]> {
  const now = clock();
  const end = now.getTime() + hours * 3600_000;
  const zone = calendarZone();
  const today = localDate(now.getTime(), zone);
  const cal = await calendar(log, { from: today, to: localDate(end, zone), contestFeed: async () => [] });
  const netLead = new Map((log.db.prepare('SELECT key, lead_min FROM reminders_nets').all() as { key: string; lead_min: number }[]).map((r) => [r.key, r.lead_min]));
  const out: Reminder[] = [];
  for (const e of cal.events) {
    if (!e.start || (e.kind !== 'net' && e.kind !== 'sked')) continue;
    const t = Date.parse(e.start);
    if (t < now.getTime() || t > end) continue;
    const m = e.source === 'mine' ? e.reminderMin : netLead.get(e.ref);
    if (m === undefined || m === null) continue;
    out.push({ id: `${e.source}:${e.ref}:${e.occurrence}`, kind: e.kind, title: e.title, at: e.start, leadMin: m,
      detail: [e.freq, e.mode, e.tone].filter(Boolean).join(' '), link: '/nets' });
  }
  for (const s of satReminders(log, now)) {
    if (Date.parse(s.aos) > end) continue;
    out.push({ id: `sat:${s.norad}:${s.aos}`, kind: 'sat', title: `${s.sat} pass`, at: s.aos, leadMin: s.leadMin, detail: `until ${s.los.slice(11, 16)} UTC`, link: '/satellites' });
  }
  return out.sort((a, b) => a.at.localeCompare(b.at));
}

export const reminders: Feature = {
  name: 'reminders',
  schema: `
CREATE TABLE IF NOT EXISTS reminders_nets (key TEXT PRIMARY KEY, lead_min INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS reminders_sats (
  id INTEGER PRIMARY KEY, norad INTEGER NOT NULL, sat TEXT NOT NULL, aos TEXT NOT NULL, los TEXT NOT NULL,
  lead_min INTEGER NOT NULL, created_at TEXT NOT NULL, UNIQUE (norad, aos)
);`,
  routes: [
    { method: 'GET', path: '/api/reminders', handle: ({ log, url }) => upcoming(log, Math.min(Number(url.searchParams.get('hours')) || 36, 24 * 14)) },
    {
      method: 'GET', path: '/api/reminders/settings', handle: ({ log }) => ({
        nets: Object.fromEntries((log.db.prepare('SELECT key, lead_min FROM reminders_nets').all() as { key: string; lead_min: number }[]).map((r) => [r.key, r.lead_min])),
        sats: satReminders(log),
      }),
    },
    {
      // A followed directory net's reminder: { leadMin } minutes before, or null for none
      method: 'PUT', path: /^\/api\/reminders\/nets\/(?<key>[\w-]+)$/, handle: async ({ log, params, body }) => {
        const b = (await body()) as { leadMin?: unknown };
        const m = lead(b.leadMin, 10);
        if (Number.isNaN(m)) return new Reply(422, { error: 'leadMin must be whole minutes, 0 to 1440, or null' });
        if (m === null) log.db.prepare('DELETE FROM reminders_nets WHERE key = ?').run(params.key!);
        else log.db.prepare('INSERT INTO reminders_nets (key, lead_min) VALUES (?, ?) ON CONFLICT (key) DO UPDATE SET lead_min = excluded.lead_min').run(params.key!, m);
        return { key: params.key, leadMin: m };
      },
    },
    {
      method: 'POST', path: '/api/reminders/sats', handle: async ({ log, body }) => {
        const b = (await body()) as { norad?: unknown; sat?: unknown; aos?: unknown; los?: unknown; leadMin?: unknown };
        const m = lead(b.leadMin, 5);
        const norad = Number(b.norad), aos = String(b.aos ?? ''), los = String(b.los ?? '');
        if (!Number.isInteger(norad) || Number.isNaN(Date.parse(aos)) || Number.isNaN(Date.parse(los)) || m === null || Number.isNaN(m) || typeof b.sat !== 'string' || !b.sat)
          return new Reply(422, { error: 'need norad, sat, aos, los (ISO) and leadMin' });
        // the same pass predicted from newer elements (AOS a few seconds off) replaces the old reminder
        const iAos = new Date(aos).toISOString();
        for (const r of log.db.prepare('SELECT id, aos FROM reminders_sats WHERE norad = ?').all(norad) as { id: number; aos: string }[]) {
          if (r.aos !== iAos && Math.abs(Date.parse(r.aos) - Date.parse(iAos)) < 120_000) log.db.prepare('DELETE FROM reminders_sats WHERE id = ?').run(r.id);
        }
        log.db.prepare(`INSERT INTO reminders_sats (norad, sat, aos, los, lead_min, created_at) VALUES (?, ?, ?, ?, ?, ?)
          ON CONFLICT (norad, aos) DO UPDATE SET lead_min = excluded.lead_min`).run(norad, b.sat.slice(0, 60), new Date(aos).toISOString(), new Date(los).toISOString(), m, new Date().toISOString());
        return satReminders(log).find((s) => s.norad === norad && s.aos === new Date(aos).toISOString()) ?? null;
      },
    },
    {
      method: 'DELETE', path: /^\/api\/reminders\/sats\/(?<id>\d+)$/, handle: ({ log, params }) => {
        log.db.prepare('DELETE FROM reminders_sats WHERE id = ?').run(Number(params.id));
        return { deleted: Number(params.id) };
      },
    },
  ],
};
