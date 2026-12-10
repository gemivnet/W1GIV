// Confirmations on Digital: what just happened (logged, TX on, transmitting, a button's result). They are the app's
// notes (components/ui.tsx), so there is one stack at the bottom of the screen; this only gives them a tone.
import { useEffect, useRef } from 'react';
import { say, type NoteTone } from './ui';

export type Tone = NoteTone;
const push = (text: string, tone: Tone = 'info') => say(text, { tone });
const toasts = { push };
export const useToasts = () => toasts;

/** Run `fn(prev, next)` whenever `value` changes (skips the first value). */
export function useChange<T>(value: T, fn: (prev: T, next: T) => void) {
  const prev = useRef<T>(value);
  const first = useRef(true);
  useEffect(() => {
    if (first.current) { first.current = false; prev.current = value; return; }
    if (prev.current !== value) { fn(prev.current, value); prev.current = value; }
  });
}
