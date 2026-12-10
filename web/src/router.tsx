// Tiny pathname router: links push history, the server answers every path with index.html. Filters that should survive
// Back and a reload live in the query string (useQueryState); Back and Forward return to where the page was scrolled.
import { createContext, useCallback, useContext, useEffect, useRef, useState, type AnchorHTMLAttributes, type MouseEvent } from 'react';
import { withQuery } from './query';

const Ctx = createContext<{ path: string; go: (to: string) => void; replace: (to: string) => void }>({ path: '/', go: () => {}, replace: () => {} });

// ── scroll positions, one per history entry (its key is in history.state.k, so a reload keeps it too) ──
const SCROLL = 'w1giv-scroll';
const seen: Record<string, number> = (() => { try { return JSON.parse(sessionStorage.getItem(SCROLL) ?? '{}') as Record<string, number>; } catch { return {}; } })();
const newKey = () => Math.random().toString(36).slice(2, 10);
const entryKey = () => (history.state as { k?: string } | null)?.k;
let stopRestore: (() => void) | null = null;

/** Scroll to `y` once the page is tall enough (its data may still be loading). The operator scrolling first wins. */
function restore(y: number) {
  stopRestore?.();
  const until = performance.now() + 3000;
  const events = ['wheel', 'touchstart', 'keydown', 'pointerdown'] as const;
  let frame = 0;
  const stop = () => { cancelAnimationFrame(frame); for (const e of events) removeEventListener(e, stop); stopRestore = null; };
  for (const e of events) addEventListener(e, stop, { passive: true });
  const step = () => {
    const room = document.documentElement.scrollHeight - innerHeight;
    scrollTo(0, Math.min(y, room));
    if (room >= y || performance.now() > until) { frame = requestAnimationFrame(stop); return; }
    frame = requestAnimationFrame(step);
  };
  stopRestore = stop;
  frame = requestAnimationFrame(step);
}

export function RouterProvider({ children }: { children: React.ReactNode }) {
  const [path, setPath] = useState(location.pathname + location.search);
  useEffect(() => {
    history.scrollRestoration = 'manual';
    let current = entryKey();
    if (!current) { current = newKey(); history.replaceState({ k: current }, ''); } else if (seen[current]) restore(seen[current]!);
    // while a page is being put back its height changes under us: those scroll events are not the operator's
    const onScroll = () => { const k = entryKey(); if (k && !stopRestore) seen[k] = scrollY; };
    const onPop = () => {
      stopRestore?.();
      if (!entryKey()) history.replaceState({ k: newKey() }, '');
      setPath(location.pathname + location.search);
      restore(seen[entryKey()!] ?? 0);
    };
    const onHide = () => { try { sessionStorage.setItem(SCROLL, JSON.stringify(Object.fromEntries(Object.entries(seen).slice(-100)))); } catch { /* storage off */ } };
    addEventListener('scroll', onScroll, { passive: true });
    addEventListener('popstate', onPop);
    addEventListener('pagehide', onHide);
    return () => { removeEventListener('scroll', onScroll); removeEventListener('popstate', onPop); removeEventListener('pagehide', onHide); };
  }, []);
  const go = useCallback((to: string) => {
    if (to === location.pathname + location.search) return;
    stopRestore?.();
    const k = entryKey();
    if (k) seen[k] = scrollY;
    history.pushState({ k: newKey() }, '', to);
    setPath(to);
    scrollTo(0, 0);
  }, []);
  const replace = useCallback((to: string) => {
    if (to === location.pathname + location.search) return;
    // a browser that limits replaceState calls throws: the page still works, the address catches up on the next one
    try { history.replaceState(history.state, '', to); } catch { /* too many in a few seconds */ }
    setPath(to);
  }, []);
  return <Ctx.Provider value={{ path, go, replace }}>{children}</Ctx.Provider>;
}

export const useRouter = () => useContext(Ctx);

/**
 * useState kept in the query string (?key=value), so Back, a reload and a shared link bring it back. Setting it replaces
 * the current history entry; the key disappears when the value is `initial`. Several keys on one page are independent.
 */
export function useQueryState(key: string, initial: string): [string, (v: string) => void] {
  const { path, replace } = useRouter();
  const [pathname = '/', search = ''] = path.split('?');
  const page = useRef(pathname);
  page.current = pathname;
  const value = new URLSearchParams(search).get(key) ?? initial;
  const set = useCallback((v: string) => {
    // a late answer from a page already left must not write on the next page's address
    if (location.pathname !== page.current) return;
    replace(location.pathname + withQuery(location.search, key, v, initial));
  }, [key, initial, replace]);
  return [value, set];
}

export function Link({ to, onClick, ...rest }: AnchorHTMLAttributes<HTMLAnchorElement> & { to: string }) {
  const { go } = useRouter();
  return (
    <a
      href={to}
      onClick={(e: MouseEvent<HTMLAnchorElement>) => {
        onClick?.(e);
        if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0) return;
        e.preventDefault();
        go(to);
      }}
      {...rest}
    />
  );
}
