// Sounds and browser notifications for the Digital page: short WebAudio tones, no audio files. Each kind has its own
// switch; repeats are rate limited; the browser needs one click on the page before it will make any sound. The owner
// listens while he works at something else (2026-12-11), so each kind differs in rhythm and register, not just pitch.
export type AlertKind = 'caller' | 'big' | 'small' | 'tick' | 'logged' | 'problem';
export const ALERT_LABEL: Record<AlertKind, string> = { caller: 'Someone calls you', big: 'New DXCC, CQ zone or state', small: 'New grid, or unconfirmed', tick: 'New, but busy with someone else', logged: 'QSO logged', problem: 'TX stopped on a problem' };
/** What each one sounds like, in words. */
export const ALERT_SOUND: Record<AlertKind, string> = { caller: 'Phone ringing', big: 'Rising fanfare', small: 'One bell', tick: 'Soft tick-tick', logged: 'Two falling notes', problem: 'Low buzzer, three times' };
export const ALERT_KINDS = Object.keys(ALERT_LABEL) as AlertKind[];
export interface AlertSettings { on: Record<AlertKind, boolean>; /** 0 to 1 */ volume: number }

const KEY = 'digital.alerts';
export function loadAlerts(): AlertSettings {
  const d: AlertSettings = { on: { caller: true, big: true, small: true, tick: true, logged: true, problem: true }, volume: 0.5 };
  try {
    const s = JSON.parse(localStorage.getItem(KEY) ?? '{}') as { on?: Partial<Record<AlertKind | 'match' | 'needed', boolean>>; volume?: number };
    // the switches these three grew out of, before 2026-12-11
    if (s.on?.match === false) { d.on.small = d.on.tick = false; if (s.on.needed === false) d.on.big = false; }
    for (const k of ALERT_KINDS) { const v = s.on?.[k]; if (typeof v === 'boolean') d.on[k] = v; }
    if (typeof s.volume === 'number' && s.volume >= 0 && s.volume <= 1) d.volume = s.volume;
  } catch { /* the defaults */ }
  return d;
}
export const saveAlerts = (s: AlertSettings) => { try { localStorage.setItem(KEY, JSON.stringify(s)); } catch { /* private window */ } };

/** ms between two alerts of one kind, and before the same station (or message) may alert again. */
const GAP: Record<AlertKind, number> = { caller: 5_000, big: 0, small: 0, tick: 10_000, logged: 1_000, problem: 5_000 };
const AGAIN: Record<AlertKind, number> = { caller: 300_000, big: 1_800_000, small: 1_800_000, tick: 1_800_000, logged: 60_000, problem: 60_000 };
/** Rate limiting. `ask` answers whether to alert now, and remembers it when it does. */
export class AlertGate {
  private kind = new Map<AlertKind, number>();
  private key = new Map<string, number>();
  ask(kind: AlertKind, key: string, now = Date.now()): boolean {
    if (this.told(kind, key, now)) return false;
    // remembered even when the kind is too soon: a second caller in the same breath is the same news
    if (now - (this.kind.get(kind) ?? -Infinity) < GAP[kind]) { if (kind === 'caller' || kind === 'tick') this.tell(kind, key, now); return false; }
    this.kind.set(kind, now); this.tell(kind, key, now);
    if (this.key.size > 500) for (const [k, t] of this.key) if (now - t > 3_600_000) this.key.delete(k);
    return true;
  }
  told(kind: AlertKind, key: string, now = Date.now()): boolean { return now - (this.key.get(`${kind}|${key}`) ?? -Infinity) < AGAIN[kind]; }
  /** Count as said, without a sound. */
  tell(kind: AlertKind, key: string, now = Date.now()): void { this.key.set(`${kind}|${key}`, now); }
}

// ── one page sounds ──
// With the page open twice each alert played twice, a moment apart (2026-12-11). Whichever page gets there first says it.
const CLAIMS = 'digital.alerts.said', CLAIM_MS = 240_000, TAB = Math.random().toString(36).slice(2);
export type Claims = Record<string, { tab: string; at: number }>;
/** Which of these this page may say: those no other page has said in the last four minutes. Notes them in `said`. */
export function claim(said: Claims, ids: string[], tab: string, now: number): string[] {
  for (const k of Object.keys(said)) if (!(now - said[k]!.at < CLAIM_MS)) delete said[k];
  const mine = ids.filter((id) => !said[id] || said[id]!.tab === tab);
  for (const id of mine) said[id] = { tab, at: now };
  return mine;
}
export async function claimAlert(ids: string[]): Promise<boolean> {
  const go = () => {
    try {
      const said = JSON.parse(localStorage.getItem(CLAIMS) ?? '{}') as Claims;
      const mine = claim(said, ids, TAB, Date.now());
      localStorage.setItem(CLAIMS, JSON.stringify(said));
      return mine.length > 0;
    } catch { return true; }
  };
  try { return navigator.locks ? await navigator.locks.request('w1giv.alerts', go) : go(); } catch { return go(); }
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

/** Frequency Hz, start s, length s, and how loud beside the others (1). */
type Note = [number, number, number, number?];
/** One ring of a telephone: two pitches in quick turns. */
const ring = (at: number): Note[] => Array.from({ length: 10 }, (_, i): Note => [i % 2 ? 1320 : 1060, at + i * 0.045, 0.045]);
/** `bell`: each note dies away instead of stopping. */
export const TONES: Record<AlertKind, { wave: OscillatorType; level: number; bell?: boolean; notes: Note[] }> = {
  caller: { wave: 'triangle', level: 1, notes: [...ring(0), ...ring(0.6), ...ring(1.2)] },
  big: { wave: 'triangle', level: 1, notes: [[523, 0, 0.15], [659, 0.15, 0.15], [784, 0.3, 0.15], [1047, 0.45, 0.8, 0.6], [784, 0.45, 0.8, 0.3], [659, 0.45, 0.8, 0.3]] },
  small: { wave: 'sine', level: 0.6, bell: true, notes: [[1319, 0, 1, 0.8], [2637, 0, 0.5, 0.2]] },
  tick: { wave: 'sine', level: 0.3, notes: [[1800, 0, 0.035], [1800, 0.12, 0.035]] },
  logged: { wave: 'triangle', level: 0.6, notes: [[659, 0, 0.18], [440, 0.2, 0.4]] },
  problem: { wave: 'square', level: 0.4, notes: [[165, 0, 0.25], [165, 0.38, 0.25], [165, 0.76, 0.45]] },
};
export const toneLength = (kind: AlertKind) => Math.max(...TONES[kind].notes.map(([, at, len]) => at + len));
/** When the last tone ends: two at once would be neither, so one waits for the other. */
let until = 0;
const MAX_WAIT_S = 4;
/** Play a kind's tone now. False when the browser has not unlocked sound yet. */
export function playTone(kind: AlertKind, volume: number): boolean {
  const c = context();
  if (!c || c.state !== 'running' || volume <= 0) return false;
  const { wave, level, bell, notes } = TONES[kind];
  const peak = volume ** 1.5 * 0.65 * level;
  const from = Math.max(c.currentTime + 0.02, until + 0.25 > c.currentTime ? until + 0.25 : 0);
  if (from - c.currentTime > MAX_WAIT_S) return true; // a pile of them already says it
  until = from + toneLength(kind);
  for (const [f, at, len, loud = 1] of notes) {
    const o = c.createOscillator(), g = c.createGain(), t = from + at, rise = Math.min(0.01, len / 4), p = peak * loud;
    o.type = wave; o.frequency.value = f;
    g.gain.setValueAtTime(0, t);
    g.gain.linearRampToValueAtTime(p, t + rise);
    if (bell) g.gain.exponentialRampToValueAtTime(0.0001, t + len);
    else { g.gain.setValueAtTime(p, t + len - Math.min(0.05, len / 3)); g.gain.linearRampToValueAtTime(0, t + len); }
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
