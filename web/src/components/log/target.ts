// "Work this station": another page opens Operate with /?call=&freq=&mode=&grid=. Here it becomes a call for the log
// form and a place to tune to. Nothing tunes by itself.
import { modeFamily, spotTune } from '../../api/rigs';
import type { ModeKey } from '../../bandplan';

export interface Target { call: string; grid: string; tune?: { mhz: number; mode?: ModeKey; label: string }; /** FT8, RTTY: which data mode. */ data?: string }

/** A frequency from a link (MHz) as kHz; null when it is not one. */
export function linkKhz(text: string): number | null {
  const v = Number(text.trim().replace(',', '.'));
  if (!text.trim() || !Number.isFinite(v) || v <= 0) return null;
  return Math.round(v * 1e6) / 1e3;
}

/** hamlib mode names to the panel's buttons. */
export const fromHamlib = (m?: string): ModeKey | undefined =>
  !m ? undefined : m === 'USB' || m === 'LSB' || m === 'AM' ? m : m.startsWith('CW') ? 'CW' : m.includes('FM') ? 'FM' : m.startsWith('PKT') || m.startsWith('RTTY') ? 'DATA' : undefined;

/** Where a call on a frequency (kHz) is worked. */
export function targetOf(call: string, khz: number | null, mode: string, grid = ''): Target {
  const m = mode.trim().toUpperCase(), fam = modeFamily(m);
  const t: Target = { call: call.trim().toUpperCase().replace(/[^A-Z0-9/]/g, '').slice(0, 20), grid: grid.trim().slice(0, 8) };
  if (fam === 'DATA') t.data = m;
  if (khz !== null) {
    const at = spotTune(khz, m);
    // a link that names the sideband means it (a satellite, 20 m LSB); 60 m and bare SSB follow the rules
    const side = (m === 'USB' || m === 'LSB') && !(khz >= 5250 && khz <= 5450) ? m : undefined;
    const key = side ?? fromHamlib(at.mode);
    t.tune = { mhz: at.freq / 1e6, mode: key, label: `${(at.freq / 1e6).toFixed(at.freq % 1000 ? 4 : 3)}${key ? ` ${fam === 'DATA' && m !== 'DATA' ? m : key}` : ''}` };
  }
  return t;
}

/** The target in Operate's own URL, or null when there is none. */
export function targetFrom(search: string): Target | null {
  const q = new URLSearchParams(search);
  if (!q.get('call') && !q.get('freq')) return null;
  return targetOf(q.get('call') ?? '', linkKhz(q.get('freq') ?? ''), q.get('mode') ?? '', q.get('grid') ?? '');
}
