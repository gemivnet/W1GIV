// What is half typed in a form, kept for this tab: leaving the page and coming back finds it again.
import { useEffect, useState, type Dispatch, type SetStateAction } from 'react';

/** useState that remembers in sessionStorage under `key` (no key: plain useState). */
export function useDraft<T>(key: string | undefined, init: () => T): [T, Dispatch<SetStateAction<T>>] {
  const [v, set] = useState<T>(() => {
    try { const s = key && sessionStorage.getItem(`draft.${key}`); if (s) return JSON.parse(s) as T; } catch { /* none kept */ }
    return init();
  });
  useEffect(() => {
    if (!key) return;
    try { if (v === undefined) sessionStorage.removeItem(`draft.${key}`); else sessionStorage.setItem(`draft.${key}`, JSON.stringify(v)); } catch { /* no storage: it lives as long as the page */ }
  }, [key, v]);
  return [v, set];
}
