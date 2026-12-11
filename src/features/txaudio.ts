// Keeps FT8 audio drive clean without anyone touching a slider. While WSJT-X transmits, the server reads the radio's
// ALC and forward power every second (wsjtx.ts watchSwr). A helper on the computer running WSJT-X
// (desktop/w1giv-tx-audio.ps1) reports the Windows playback level of the radio's USB audio every second and sets
// whatever level the server answers with. Digital modes want ALC at or near zero: ALC action means the radio is
// squeezing the audio, which distorts the signal and spreads it onto neighbours.

/** ALC above this (0..1 of the meter) is too much drive. */
export const ALC_HIGH = 0.3;
/** ALC under this leaves room to raise the drive when the output is short of the power set (the IC-7100 reads 10% or so even with no limiting). */
export const ALC_NONE = 0.15;
export const VOL_MIN = 0.05;

/**
 * The next playback level, or null to leave it. Down hard when ALC is far over, gently when just over; up a little
 * only when there is no ALC and the output is clearly below the power set on the radio (an over-quiet drive).
 */
export function audioStep(volume: number, alc: number | null, fwd: number | null, setW: number | null): number | null {
  if (!(volume >= 0 && volume <= 1) || alc === null) return null;
  const clamp = (v: number) => Math.round(Math.max(VOL_MIN, Math.min(1, v)) * 100) / 100;
  if (alc > ALC_HIGH) {
    const next = clamp(volume * (alc > 0.6 ? 0.7 : 0.85));
    return next < volume ? next : null;
  }
  // nothing at all out (0 W) is not a quiet drive but no load: a tuner set for another band, or no antenna. More audio
  // would not help, so leave it
  if (fwd !== null && fwd < 1) return null;
  if (alc < ALC_NONE && fwd !== null && setW !== null && setW > 0 && fwd < setW * 0.8 && volume < 1) {
    const next = clamp(Math.max(volume * 1.08, volume + 0.02));
    return next > volume ? next : null;
  }
  return null;
}

export interface AudioState { volume: number | null; at: string | null; changedAt: string | null; from: number | null; reason: string | null; /** Hold Tx Freq in WSJT-X, as the helper last saw it (null: it does not say). */ hold?: boolean | null }
