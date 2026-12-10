// The ADIF record of a satellite contact, from the satellite's transponder.
import type { SatInfo } from '../../api/sats';
import { BANDS } from '../../bandplan';

/** LoTW's own names where they differ from the name operators use. */
const LOTW_SAT: Record<string, string> = { ISS: 'ARISS' };
const bandOf = (hz: number) => BANDS.find((b) => hz / 1e6 >= b.lo && hz / 1e6 <= b.hi)?.adif;
const pad = (n: number) => String(n).padStart(2, '0');

export interface PassEntry { sat: SatInfo; call: string; grid: string; mode: string; /** "HH:MM" UTC; empty for now. */ time: string; sent: string; rcvd: string; now: Date }

/**
 * BAND and FREQ are the uplink, BAND_RX and FREQ_RX the downlink. A linear transponder gives only the bands: the exact
 * frequency is wherever in the passband the contact was. A time later than now is yesterday's.
 */
export function passRecord(x: PassEntry): { rec: Record<string, string> } | { error: string } {
  const up = x.sat.primary?.uplink, down = x.sat.primary?.downlink;
  const band = up && bandOf(up.hz);
  if (!up || !band) return { error: `No uplink frequency is known for ${x.sat.sat}, so the band cannot be filled in. Log it on the log page instead.` };
  const call = x.call.trim().toUpperCase();
  if (!/^[A-Z0-9/]{3,}$/.test(call) || !/\d/.test(call)) return { error: 'Type the call first.' };
  const t = new Date(x.now);
  if (x.time.trim()) {
    const m = /^(\d{1,2}):?(\d{2})$/.exec(x.time.trim());
    if (!m || +m[1]! > 23 || +m[2]! > 59) return { error: 'Type the time as 18:42, in UTC.' };
    t.setUTCHours(+m[1]!, +m[2]!, 0, 0);
    if (t.getTime() > x.now.getTime() + 60_000) t.setUTCDate(t.getUTCDate() - 1);
  }
  if (x.grid && !/^[A-R]{2}\d{2}([A-X]{2}(\d{2})?)?$/i.test(x.grid)) return { error: 'That grid does not look right. It is two letters and two digits, like EN52.' };
  const bandRx = down && bandOf(down.hz), fm = x.sat.kind === 'FM';
  const rec: Record<string, string> = {
    CALL: call, QSO_DATE: `${t.getUTCFullYear()}${pad(t.getUTCMonth() + 1)}${pad(t.getUTCDate())}`, TIME_ON: `${pad(t.getUTCHours())}${pad(t.getUTCMinutes())}${pad(t.getUTCSeconds())}`,
    BAND: band, ...(bandRx ? { BAND_RX: bandRx } : {}),
    ...(fm ? { FREQ: (up.hz / 1e6).toFixed(6), ...(down ? { FREQ_RX: (down.hz / 1e6).toFixed(6) } : {}) } : {}),
    MODE: x.mode, PROP_MODE: 'SAT', SAT_NAME: LOTW_SAT[x.sat.sat] ?? x.sat.sat,
    ...(x.grid ? { GRIDSQUARE: x.grid.toUpperCase() } : {}), ...(x.sent.trim() ? { RST_SENT: x.sent.trim() } : {}), ...(x.rcvd.trim() ? { RST_RCVD: x.rcvd.trim() } : {}),
  };
  return { rec };
}
