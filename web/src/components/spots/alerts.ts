// Which spots to notify about: a new DXCC entity or a new state that one of the radios can work. One per call and band
// per hour, whatever tab it was shown in.
import { rigCanWork, type Rig } from '../../api/rigs';
import type { Spot } from '../../api/spots';

/** Spots older than this are not worth a notification. */
export const ALERT_MAX_AGE_MIN = 15;
export const ALERT_EVERY_MS = 3600_000;
/** More than this at once becomes one notification with the count. */
export const ALERT_MAX_AT_ONCE = 3;

export interface SpotAlert { key: string; title: string; body: string }

/** The notifications to show now, and the updated record of what was shown (call and band to the time, an hour kept). */
export function neededAlerts(spots: Spot[], rigs: Pick<Rig, 'kind' | 'bands' | 'modes'>[], shown: Record<string, number>, now: number): { alerts: SpotAlert[]; shown: Record<string, number> } {
  const next = Object.fromEntries(Object.entries(shown).filter(([, at]) => now - at < ALERT_EVERY_MS));
  const alerts: SpotAlert[] = [];
  for (const s of spots) {
    const need = (s.awards ?? []).find((n) => n.status === 'new' && !n.band && (n.award === 'DXCC' || n.award === 'WAS'));
    if (!need || now - Date.parse(s.time) > ALERT_MAX_AGE_MIN * 60_000) continue;
    if (!rigs.some((r) => rigCanWork(r, s.band, s.mode))) continue;
    const key = `${s.call}|${s.band}`;
    if (next[key] !== undefined) continue;
    next[key] = now;
    alerts.push({
      key, title: `${s.call}: ${need.award === 'DXCC' ? `new DXCC, ${need.name}` : `new state, ${need.name}`}`,
      body: `${(s.freq / 1000).toFixed(3)} MHz ${s.mode}`.trim(),
    });
  }
  if (alerts.length <= ALERT_MAX_AT_ONCE) return { alerts, shown: next };
  return { alerts: [{ key: 'many', title: `${alerts.length} needed stations on the air`, body: alerts.map((a) => a.title.split(':')[0]).slice(0, 6).join(', ') }], shown: next };
}
