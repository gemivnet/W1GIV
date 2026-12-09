// Confirmations at the bottom of the screen: what just happened (logged, TX on, transmitting, a button's result).
// Each fades after a few seconds; problems stay longer.
import { useCallback, useEffect, useRef, useState } from 'react';

export type Tone = 'ok' | 'info' | 'tx' | 'warn' | 'bad';
interface Toast { id: number; text: string; tone: Tone }
const COLORS: Record<Tone, [string, string]> = { ok: ['#0B7A3B', '#fff'], info: ['#2B2F36', '#fff'], tx: ['#B0001A', '#fff'], warn: ['#B85C00', '#fff'], bad: ['#9B0013', '#fff'] };

export function useToasts() {
  const [list, setList] = useState<Toast[]>([]);
  const seq = useRef(0);
  const push = useCallback((text: string, tone: Tone = 'info') => {
    const id = ++seq.current;
    setList((l) => [...l.filter((t) => t.text !== text), { id, text, tone }].slice(-4));
    setTimeout(() => setList((l) => l.filter((t) => t.id !== id)), tone === 'bad' ? 15_000 : tone === 'warn' ? 9000 : 5000);
  }, []);
  const view = (
    <div aria-live="polite" style={{ position: 'fixed', left: '50%', bottom: 18, transform: 'translateX(-50%)', display: 'flex', flexDirection: 'column', gap: 6, alignItems: 'center', zIndex: 50, pointerEvents: 'none', width: 'min(560px, calc(100vw - 24px))' }}>
      {list.map((t) => (
        <div key={t.id} role={t.tone === 'bad' ? 'alert' : 'status'} style={{ background: COLORS[t.tone][0], color: COLORS[t.tone][1], borderRadius: 10, padding: '8px 14px', fontSize: 13, fontWeight: 600, boxShadow: '0 6px 20px rgba(0,0,0,.18)', maxWidth: '100%' }}>{t.text}</div>
      ))}
    </div>
  );
  return { push, view };
}

/** Run `fn(prev, next)` whenever `value` changes (skips the first value). */
export function useChange<T>(value: T, fn: (prev: T, next: T) => void) {
  const prev = useRef<T>(value);
  const first = useRef(true);
  useEffect(() => {
    if (first.current) { first.current = false; prev.current = value; return; }
    if (prev.current !== value) { fn(prev.current, value); prev.current = value; }
  });
}
