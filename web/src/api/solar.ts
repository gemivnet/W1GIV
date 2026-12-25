// Client for src/features/solar.ts: N0NBH solar and band conditions (hamqsl.com), refreshed hourly by the server.
import { ApiError, netFetch } from '../api';

export interface SolarBand { band: string; day?: string; night?: string }
export interface SolarVhf { name: string; location: string; value: string }
export interface Solar {
  updated: string | null; updatedText: string; fetchedAt: string; error: string | null;
  /** Why the data is old (N0NBH has not updated for hours), or null. */
  stale?: string | null;
  sfi: number | null; a: number | null; k: number | null; xray: string; sunspots: number | null;
  solarWind: number | null; bz: number | null; protonFlux: number | null; electronFlux: number | null; aurora: number | null;
  geomagField: string; signalNoise: string; muf: string;
  /** "80m-40m" etc. with "Good" / "Fair" / "Poor" by day and night. */
  bands: SolarBand[];
  vhf: SolarVhf[];
  source: string;
}

export const solarApi = {
  /** Rejects with ApiError 503 until the server has fetched the feed once. */
  get: async (): Promise<Solar> => {
    const res = await netFetch('/api/solar');
    const body = await res.json().catch(() => undefined);
    if (!res.ok) throw new ApiError(res.status, (body as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, body);
    return body as Solar;
  },
};

/** Chip class for a band condition: Good = ok, Fair = plain, Poor = warn. */
export const conditionCls = (c?: string) => (c === 'Good' ? 'ss-tag ss-good' : c === 'Poor' ? 'ss-tag ss-warn' : 'ss-tag');

/** "vhf-aurora / northern_hemi" -> "Aurora, northern hemisphere"; "E-Skip / europe_6m" -> "E-skip, Europe 6 m". */
export function vhfLabel(v: SolarVhf): string {
  const name = v.name === 'vhf-aurora' ? 'Aurora' : v.name === 'E-Skip' ? 'E-skip' : v.name;
  const loc = v.location.replace('northern_hemi', 'northern hemisphere').replace('north_america', 'North America')
    .replace('europe', 'Europe').replace(/_(\d)m$/, ' $1 m').replace(/_/g, ' ');
  return `${name}, ${loc}`;
}

/** "80m-40m" -> "80 m to 40 m", the one way every screen writes a band range. */
export const bandRange = (b: string) => b.replace(/(\d)\s*m\b/gi, '$1 m').replace(/\s*-\s*/, ' to ');
