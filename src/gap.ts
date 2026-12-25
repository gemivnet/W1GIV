// Pauses of the log services that tests may shorten: W1GIV_SERVICE_GAP_MS replaces the default pause between requests
// (the QRZ, Club Log, HamQTH and World Radio League syncs), W1GIV_KICK_DELAY_MS the 30 s a new QSO waits before it is
// sent, and W1GIV_SOLAR_EVERY_MS / W1GIV_SOLAR_RETRY_MS the wait between solar fetches (an hour) and after a failed one
// (10 minutes), W1GIV_CONTESTS_CACHE_MS how long a fetched contest calendar is used (6 hours; the copy kept when a fetch
// fails lasts 8 times that). A run that passes its own value (a test, the CLI) keeps it.

const fromEnv = (name: string): number | undefined => {
  const t = process.env[name]?.trim();
  const v = Number(t);
  return t && Number.isFinite(v) && v >= 0 ? v : undefined;
};

/** The pause between requests: W1GIV_SERVICE_GAP_MS, else `dflt`. */
export const gapMs = (dflt: number): number => fromEnv('W1GIV_SERVICE_GAP_MS') ?? dflt;

/** How long a new QSO waits before it goes up: W1GIV_KICK_DELAY_MS, else 30 s. */
export const kickDelayMs = (): number => fromEnv('W1GIV_KICK_DELAY_MS') ?? 30_000;

/** The wait between solar fetches: W1GIV_SOLAR_EVERY_MS, else an hour. */
export const solarEveryMs = (): number => fromEnv('W1GIV_SOLAR_EVERY_MS') ?? 60 * 60_000;

/** The wait after a failed solar fetch: W1GIV_SOLAR_RETRY_MS, else 10 minutes. */
export const solarRetryMs = (): number => fromEnv('W1GIV_SOLAR_RETRY_MS') ?? 10 * 60_000;

/** How long a fetched contest calendar is used: W1GIV_CONTESTS_CACHE_MS, else 6 hours. */
export const contestsCacheMs = (): number => fromEnv('W1GIV_CONTESTS_CACHE_MS') ?? 6 * 3600 * 1000;

/** The wait between looks at which satellite data is due: W1GIV_SATS_EVERY_MS, else 15 minutes. */
export const satsEveryMs = (): number => fromEnv('W1GIV_SATS_EVERY_MS') ?? 15 * 60_000;

/** How old the satellite elements may get: W1GIV_SATS_TLE_EVERY_MS, else 12 hours. */
export const satsTleEveryMs = (): number => fromEnv('W1GIV_SATS_TLE_EVERY_MS') ?? 12 * 3600_000;

/** How old the satellite transmitters may get: W1GIV_SATS_TX_EVERY_MS, else a day. */
export const satsTxEveryMs = (): number => fromEnv('W1GIV_SATS_TX_EVERY_MS') ?? 24 * 3600_000;

/** How soon a failed satellite source is tried again: W1GIV_SATS_RETRY_MS, else an hour. */
export const satsRetryMs = (): number => fromEnv('W1GIV_SATS_RETRY_MS') ?? 3600_000;

/** The first PSK Reporter query after the start: W1GIV_PSK_FIRST_MS, else 5 s. */
export const pskFirstMs = (): number => fromEnv('W1GIV_PSK_FIRST_MS') ?? 5_000;

/** The wait between PSK Reporter queries (their limit is one per 5 minutes): W1GIV_PSK_EVERY_MS, else 5 minutes. */
export const pskEveryMs = (): number => fromEnv('W1GIV_PSK_EVERY_MS') ?? 5 * 60_000;

/** How long a sync route waits for its run before it answers 202: W1GIV_SERVICE_WAIT_MS, else 20 s. */
export const serviceWaitMs = (): number => fromEnv('W1GIV_SERVICE_WAIT_MS') ?? 20_000;
