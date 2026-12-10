// Sounds and browser notifications for the Digital page: short WebAudio tones, no audio files. Each kind has its own
// switch; repeats are rate limited; the browser needs one click on the page before it will make any sound.
export type AlertKind = 'caller' | 'match' | 'needed' | 'logged' | 'problem';
export const ALERT_LABEL: Record<AlertKind, string> = { caller: 'Someone calls you', match: 'New or unconfirmed station (with that filter on)', needed: 'A needed station that can hear you', logged: 'QSO logged', problem: 'TX stopped on a problem' };
export const ALERT_KINDS = Object.keys(ALERT_LABEL) as AlertKind[];
export interface AlertSettings { on: Record<AlertKind, boolean>; /** 0 to 1 */ volume: number }

const KEY = 'digital.alerts';
export function loadAlerts(): AlertSettings {
  const d: AlertSettings = { on: { caller: true, match: true, needed: true, logged: true, problem: true }, volume: 0.5 };
  try {
    const s = JSON.parse(localStorage.getItem(KEY) ?? '{}') as Partial<AlertSettings>;
    for (const k of ALERT_KINDS) if (typeof s.on?.[k] === 'boolean') d.on[k] = s.on[k];
    if (typeof s.volume === 'number' && s.volume >= 0 && s.volume <= 1) d.volume = s.volume;
  } catch { /* the defaults */ }
  return d;
}
export const saveAlerts = (s: AlertSettings) => { try { localStorage.setItem(KEY, JSON.stringify(s)); } catch { /* private window */ } };

/** ms between two alerts of one kind, and before the same station (or message) may alert again. */
const GAP: Record<AlertKind, number> = { caller: 5_000, match: 0, needed: 30_000, logged: 1_000, problem: 5_000 };
const AGAIN: Record<AlertKind, number> = { caller: 300_000, match: 1_800_000, needed: 1_800_000, logged: 60_000, problem: 60_000 };
/** Rate limiting. `ask` answers whether to alert now, and remembers it when it does. */
export class AlertGate {
  private kind = new Map<AlertKind, number>();
  private key = new Map<string, number>();
  ask(kind: AlertKind, key: string, now = Date.now()): boolean {
    const id = `${kind}|${key}`;
    if (now - (this.key.get(id) ?? -Infinity) < AGAIN[kind]) return false;
    // remembered even when the kind is too soon: a second caller in the same breath is the same news
    if (now - (this.kind.get(kind) ?? -Infinity) < GAP[kind]) { if (kind === 'caller') this.key.set(id, now); return false; }
    this.kind.set(kind, now); this.key.set(id, now);
    if (this.key.size > 500) for (const [k, t] of this.key) if (now - t > 3_600_000) this.key.delete(k);
    return true;
  }
}

// ── sound ──
let ctx: AudioContext | null = null;
const listeners = new Set<() => void>();
const changed = () => { for (const f of listeners) f(); };
export type AudioReady = 'ready' | 'locked' | 'none';
export const audioState = (): AudioReady => (typeof AudioContext === 'undefined' ? 'none' : ctx?.state === 'running' ? 'ready' : 'locked');
export const onAudioState = (f: () => void) => { listeners.add(f); return () => { listeners.delete(f); }; };
function context(): AudioContext | null {
  if (typeof AudioContext === 'undefined') return null;
  if (!ctx) { ctx = new AudioContext(); ctx.onstatechange = changed; }
  return ctx;
}
/** Call from a click or key press: the browser lets sound start only then. */
export function unlockAudio(): void { const c = context(); if (c && c.state !== 'running') void c.resume().then(changed, () => {}); }

/** [frequency Hz, start s, length s] */
const TONES: Record<AlertKind, { wave: OscillatorType; notes: [number, number, number][] }> = {
  caller: { wave: 'sine', notes: [[880, 0, 0.12], [1175, 0.15, 0.12], [880, 0.36, 0.12], [1175, 0.51, 0.18]] },
  match: { wave: 'sine', notes: [[1319, 0, 0.14], [1760, 0.16, 0.5]] },
  needed: { wave: 'triangle', notes: [[523, 0, 0.12], [659, 0.14, 0.12], [784, 0.28, 0.24]] },
  logged: { wave: 'sine', notes: [[784, 0, 0.1], [1047, 0.11, 0.3]] },
  problem: { wave: 'square', notes: [[233, 0, 0.22], [196, 0.3, 0.4]] },
};
/** Play a kind's tone now. False when the browser has not unlocked sound yet. */
export function playTone(kind: AlertKind, volume: number): boolean {
  const c = context();
  if (!c || c.state !== 'running' || volume <= 0) return false;
  const { wave, notes } = TONES[kind];
  const peak = volume * volume * (wave === 'square' ? 0.15 : 0.5);
  for (const [f, at, len] of notes) {
    const o = c.createOscillator(), g = c.createGain(), t = c.currentTime + 0.02 + at;
    o.type = wave; o.frequency.value = f;
    g.gain.setValueAtTime(0, t);
    g.gain.linearRampToValueAtTime(peak, t + 0.012);
    g.gain.setValueAtTime(peak, t + Math.max(0.02, len - 0.05));
    g.gain.linearRampToValueAtTime(0, t + len);
    o.connect(g).connect(c.destination);
    o.start(t); o.stop(t + len + 0.02);
  }
  return true;
}

/** A browser notification, only while this tab is out of sight and the browser allows it. */
export function notifyHidden(title: string, body: string, tag: string): void {
  if (!document.hidden || typeof Notification === 'undefined' || Notification.permission !== 'granted') return;
  try { const n = new Notification(title, { body, tag }); n.onclick = () => { window.focus(); n.close(); }; } catch { /* phones only allow them from a service worker */ }
}
