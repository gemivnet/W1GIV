// A net's frequency as the directory writes it ("146.940 - PL 103.5", "3.860 LSB") to something a radio can be set to.
import { BANDS } from '../../bandplan';

export interface NetFreq { mhz: number; mode: string; /** A repeater or tone to set by hand: the radio is only put on the listening frequency. */ byHand: boolean; text: string }

const MODE: Record<string, string> = { SSB: '', PHONE: '', VOICE: '', USB: 'USB', LSB: 'LSB', CW: 'CW', FM: 'FM', NFM: 'FM', AM: 'AM', FT8: 'PKTUSB', FT4: 'PKTUSB', DIGITAL: 'PKTUSB', DATA: 'PKTUSB' };

/** The first frequency in an amateur band in the text; null when there is none (a link node, a web address). */
export function parseNetFreq(text: string, mode = ''): NetFreq | null {
  for (const m of text.matchAll(/\d{1,4}(?:\.\d+)?/g)) {
    let mhz = Number(m[0]);
    if (!m[0].includes('.') && mhz >= 1800 && mhz <= 9999) mhz /= 1000; // 3860 kHz
    const b = BANDS.find((x) => mhz >= x.lo && mhz <= x.hi);
    // a bare whole number is a date, a channel or a node unless it was kHz
    if (!b || (!m[0].includes('.') && Number(m[0]) < 1800)) continue;
    const said = (mode || /\b(USB|LSB|SSB|CW|FM|AM)\b/i.exec(text)?.[1] || '').trim().toUpperCase().split(/[\s/,]/)[0]!;
    const vhfFm = mhz >= 29.5 && !(mhz >= 50 && mhz < 50.6) && !(mhz >= 144 && mhz < 144.4) && !(mhz >= 432 && mhz < 432.5);
    const side = mhz >= 10 ? 'USB' : mhz >= 5.25 && mhz <= 5.45 ? 'USB' : 'LSB';
    const set = said in MODE ? MODE[said] || side : vhfFm ? 'FM' : side;
    return { mhz, mode: set, byHand: set === 'FM', text };
  }
  return null;
}

/** What to tell the log form: SSB rather than a sideband's radio name; nothing for data, which could be any mode. */
export const logMode = (f: NetFreq) => (f.mode === 'USB' || f.mode === 'LSB' ? 'SSB' : f.mode === 'PKTUSB' ? '' : f.mode);
