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

/** The CTCSS tone a net's text gives ("147.120+ · 123.0 Hz", "PL 103.5"), in Hz; null when none is given. */
export function netTone(text: string): number | null {
  const m = /(?:\bPL|CTCSS|tone)\s*:?\s*(\d{2,3}(?:\.\d)?)\b/i.exec(text) ?? /\b(\d{2,3}\.\d)\s*Hz\b/i.exec(text);
  return m ? Number(m[1]) : null;
}

interface MemLike { freq: number; mode: string; tone: number | null; toneMode: string; radios: { rig: number; label: string }[] }
/** FM, AM, SSB, CW or data: a channel holds a net only in the same family. */
const family = (m: string) => {
  const u = m.toUpperCase();
  return /^(FM|NFM|FMN|WFM|DV)$/.test(u) ? 'FM' : /^(AM|AMN|SAM)$/.test(u) ? 'AM' : /^(USB|LSB|SSB)$/.test(u) ? 'SSB' : /^CW/.test(u) ? 'CW' : 'data';
};

/**
 * The channel on `rig` that holds this net: the same receive frequency (within 500 Hz), the same mode family,
 * and the net's tone when it lists one (147.120 with 123.0 Hz is another repeater than 147.120 with 100.0 Hz). Null when
 * no channel fits, or when several do and nothing tells them apart.
 */
export function netChannel(f: NetFreq, memories: MemLike[], rig: number): string | null {
  const tone = netTone(f.text);
  const on = memories.flatMap((m) => {
    if (Math.abs(m.freq - f.mhz * 1e6) > 500 || family(m.mode) !== family(f.mode)) return [];
    const ch = m.radios.find((r) => r.rig === rig);
    if (!ch) return [];
    const mt = m.toneMode === 'Tone' || m.toneMode === 'TSQL' ? m.tone : null;
    return [{ label: ch.label, tone: mt }];
  });
  const fit = tone === null ? on : on.filter((c) => c.tone !== null && Math.abs(c.tone - tone) < 0.05);
  const labels = [...new Set(fit.map((c) => c.label))];
  if (labels.length === 1) return labels[0]!;
  // several channels on the frequency with no tone to choose by: only if they all hold the same thing
  if (tone === null && labels.length > 1 && new Set(fit.map((c) => c.tone)).size === 1) return labels[0]!;
  return null;
}
