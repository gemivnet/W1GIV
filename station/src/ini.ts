// WSJT-X's settings file (WSJT-X.ini, Qt's INI format). WSJT-X reads it once at start and writes it back when it
// closes, so the station app changes it only while WSJT-X is closed, and only the keys the station depends on.
// Every other line is kept byte for byte. The first change keeps a copy beside it (.before-w1giv-station).

// Qt's @Variant encoding of WSJT-X's enum settings, as WSJT-X 3.0 writes them itself.
export const VARIANTS = {
  pttCat: '@Variant(\\0\\0\\0\\x7f\\0\\0\\0\\x1eTransceiverFactory::PTTMethod\\0\\0\\0\\0\\xfPTT_method_CAT\\0)',
  dataModeData: '@Variant(\\0\\0\\0\\x7f\\0\\0\\0\\x18\\x43onfiguration::DataMode\\0\\0\\0\\0\\xf\\x64\\x61ta_mode_data\\0)',
  splitNone: '@Variant(\\0\\0\\0\\x7f\\0\\0\\0\\x1eTransceiverFactory::SplitMode\\0\\0\\0\\0\\x10split_mode_none\\0)',
} as const;

export type IniChanges = Record<string, Record<string, string>>;

/** Apply `changes` ({ section: { key: value } }) to INI text. Returns the new text and the keys that changed. */
export function editIni(text: string, changes: IniChanges): { text: string; changed: string[] } {
  const eol = text.includes('\r\n') ? '\r\n' : '\n';
  const lines = text ? text.split(/\r?\n/) : [];
  if (lines.length && lines[lines.length - 1] === '') lines.pop();
  const changed: string[] = [];
  for (const [section, kv] of Object.entries(changes)) {
    let start = lines.findIndex((l) => l.trim() === `[${section}]`);
    if (start < 0) { if (lines.length) lines.push(''); lines.push(`[${section}]`); start = lines.length - 1; }
    let end = lines.findIndex((l, i) => i > start && /^\[.*\]\s*$/.test(l.trim()));
    if (end < 0) end = lines.length;
    for (const [key, value] of Object.entries(kv)) {
      const i = lines.findIndex((l, j) => j > start && j < end && l.startsWith(`${key}=`));
      if (i >= 0) {
        if (lines[i] === `${key}=${value}`) continue;
        lines[i] = `${key}=${value}`;
      } else {
        // after the section's last key, before its trailing blank lines
        let at = end;
        while (at - 1 > start && lines[at - 1]!.trim() === '') at--;
        lines.splice(at, 0, `${key}=${value}`);
        end++;
      }
      changed.push(`${section}/${key}`);
    }
  }
  return { text: lines.join(eol) + eol, changed };
}

/** Read one key's value, or undefined. */
export function iniValue(text: string, section: string, key: string): string | undefined {
  let inside = false;
  for (const l of text.split(/\r?\n/)) {
    const t = l.trim();
    if (/^\[.*\]$/.test(t)) { inside = t === `[${section}]`; continue; }
    if (inside && l.startsWith(`${key}=`)) return l.slice(key.length + 1);
  }
  return undefined;
}

export interface WsjtxWants {
  call?: string; grid?: string; rigctldPort: number; udpHost?: string; udpPort?: number; soundIn?: string; soundOut?: string;
}

/**
 * What the station needs from WSJT-X: rig control through the local rigctld with PTT over CAT, its UDP link to the
 * server with "Accept UDP requests" on, logging by itself, PSK Reporter left to the server (it spots for WSJT-X), Hold
 * Tx Freq, auto sequence and RR73. Each is why something in the server works; docs/wsjtx.md says which.
 */
export function wantedSettings(w: WsjtxWants): IniChanges {
  const cfg: Record<string, string> = {
    Rig: 'Hamlib NET rigctl', CATNetworkPort: `127.0.0.1:${w.rigctldPort}`, PTTMethod: VARIANTS.pttCat, DataMode: VARIANTS.dataModeData,
    AcceptUDPRequests: 'true', PSKReporter: 'false', AutoLog: 'true', PromptToLog: 'false', AudioInputChannel: 'Mono', AudioOutputChannel: 'Mono',
  };
  if (w.call) cfg.MyCall = w.call;
  if (w.grid) cfg.MyGrid = w.grid;
  if (w.udpHost) cfg.UDPServer = w.udpHost;
  if (w.udpPort) cfg.UDPServerPort = String(w.udpPort);
  if (w.soundIn) cfg.SoundInName = w.soundIn;
  if (w.soundOut) cfg.SoundOutName = w.soundOut;
  return { Configuration: cfg, Common: { AutoSeq: 'true', HoldTxFreq: 'true', RR73: 'true' } };
}
