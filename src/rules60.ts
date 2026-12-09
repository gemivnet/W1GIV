// US 60 m rules, enforced wherever the server can make the radio transmit (47 CFR 97.303(h), as amended effective
// 2026-02-13; ARRL "60 Meter FAQ", the owner's source, 2026-12-09):
//   - the segment 5351.5 to 5366.5 kHz: any Part 97 mode up to 2.8 kHz wide, at most 9.15 W ERP (15 W EIRP);
//   - the channels centred on 5332, 5348, 5373 and 5405 kHz: 2.8 kHz wide, USB voice, CW and data, 100 W PEP ERP,
//     every signal centred on the channel centre (the FAQ: digital centred on the channel centre, CW carrier on it):
//     here the signal's middle within CENTRE_TOL_HZ of the centre, so USB voice and data at dial = centre - 1.5 kHz;
//   - nothing else on 60 m.
// ERP to radio watts: W1GIV_60M_GAIN_DBD is the antenna's gain over a dipole (default 0). Feed line loss is ignored,
// which errs on the safe side (the real ERP is lower than the radio's output).

export const SEGMENT_60 = { lo: 5_351_500, hi: 5_366_500, erpW: 9.15 } as const;
export const CHANNELS_60 = [5_332_000, 5_348_000, 5_373_000, 5_405_000] as const;
export const CHANNEL_HALF_HZ = 1_400;
/** How far a channel signal's middle may sit from the channel centre. */
export const CENTRE_TOL_HZ = 50;
/** The USB dial for each channel (1.5 kHz below its centre). */
export const CHANNEL_DIALS_60 = CHANNELS_60.map((c) => c - 1_500);
export const CHANNEL_ERP_W = 100;
export const is60m = (hz: number) => hz >= 5_250_000 && hz <= 5_450_000;

/** The most the radio may put out for an ERP limit, rounded down to 0.1 W. */
export function radioWatts(erpW: number, gainDbd = Number(process.env.W1GIV_60M_GAIN_DBD ?? 0)): number {
  const g = Number.isFinite(gainDbd) ? gainDbd : 0;
  return Math.floor((erpW / 10 ** (g / 10)) * 10) / 10;
}

/** Where a signal occupying lo..hi Hz sits: the segment, a channel, or nowhere legal. */
export function where60(lo: number, hi: number): { kind: 'segment' | 'channel'; maxW: number; channel?: number } | null {
  if (lo >= SEGMENT_60.lo && hi <= SEGMENT_60.hi) return { kind: 'segment', maxW: radioWatts(SEGMENT_60.erpW) };
  const c = CHANNELS_60.find((x) => lo >= x - CHANNEL_HALF_HZ && hi <= x + CHANNEL_HALF_HZ);
  return c ? { kind: 'channel', maxW: radioWatts(CHANNEL_ERP_W), channel: c } : null;
}

/** The spectrum a hamlib mode occupies with the dial at `dial` (audio from 300 Hz to 2.7 kHz for sideband). */
export function spanOf(dial: number, mode: string): [number, number] | null {
  const m = mode.toUpperCase();
  if (m === 'CW' || m === 'CWR' || m === 'RTTY' || m === 'RTTYR') return [dial - 150, dial + 150];
  if (m === 'USB' || m === 'PKTUSB') return [dial + 300, dial + 2_700];
  if (m === 'LSB' || m === 'PKTLSB') return [dial - 2_700, dial - 300];
  return null; // AM, FM and the rest: wider than 2.8 kHz or not allowed
}

const kHz = (hz: number) => (hz / 1000).toFixed(1);
export const RULE_60 = 'US 60 m: the 5351.5 to 5366.5 kHz segment (9.15 W ERP, up to 2.8 kHz wide) or the channels at 5332, 5348, 5373 and 5405 kHz (USB voice, CW, data; 100 W ERP)';

/**
 * Why a transmission would break the 60 m rules, or null when it is fine (or not on 60 m). `lo`..`hi` is the signal;
 * `watts` the radio's output when known.
 */
export function check60(lo: number, hi: number, mode: string, watts: number | null): string | null {
  if (!is60m(lo) && !is60m(hi)) return null;
  const m = mode.toUpperCase();
  if (/^(AM|FM|WFM|AMS|PKTFM|PKTAM|FMN)$/.test(m)) return `${m} is not allowed on 60 m (${RULE_60}).`;
  const w = where60(lo, hi);
  if (!w) return `${kHz(lo)} to ${kHz(hi)} kHz is outside the 60 m allocation (${RULE_60}).`;
  if (w.kind === 'channel' && /LSB/.test(m)) return `LSB is not allowed in the 60 m channels: USB voice, CW and data only.`;
  if (w.kind === 'channel' && Math.abs((lo + hi) / 2 - w.channel!) > CENTRE_TOL_HZ) {
    const c = w.channel!;
    const how = /^CW/.test(m) ? `put the CW carrier on ${kHz(c)} kHz` : /^RTTY/.test(m) ? `centre the signal on ${kHz(c)} kHz` : `set the USB dial to ${kHz(c - 1_500)} kHz${/PKT/.test(m) ? ' with the audio centred on 1500 Hz' : ''}`;
    return `In the 60 m channels the signal must be centred on the channel centre (${kHz(c)} kHz): ${how}.`;
  }
  if (watts !== null && watts > w.maxW + 0.05) return `${watts} W is over the 60 m ${w.kind} limit of ${w.maxW} W from the radio (${w.kind === 'segment' ? '9.15' : '100'} W ERP).`;
  return null;
}

/** The radio power limit at a dial frequency for a mode, or null when not on 60 m or not legal there at all. */
export function limit60(dial: number, mode: string): number | null {
  if (!is60m(dial)) return null;
  const s = spanOf(dial, mode);
  if (!s || check60(s[0], s[1], mode, null)) return null;
  return where60(s[0], s[1])?.maxW ?? null;
}
