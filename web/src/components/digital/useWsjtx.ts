// The page's live data: WSJT-X's state twice a second, and the server's advice every two seconds. Both keep the last
// good answer when a poll fails.
import { useCallback, useEffect, useRef, useState } from 'react';
import { wsjtxApi, type WDecode, type WsjtxReply } from '../../api/wsjtx';
import { digitalApi, type DigitalAdvice } from '../../api/digital';

/** Date.now(), refreshed every `ms`. */
export function useNow(ms: number): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => { const t = setInterval(() => setNow(Date.now()), ms); return () => clearInterval(t); }, [ms]);
  return now;
}

/**
 * Calls `f` every second while the tab is hidden: a browser slows a hidden page's own timers, to as little as one a
 * minute, but not a worker's. (The radio's stream used to do this, until it was closed in hidden tabs.)
 */
function useHiddenTick(f: () => void): void {
  useEffect(() => {
    let w: Worker | undefined;
    const see = () => {
      if (!document.hidden) { w?.terminate(); w = undefined; return; }
      if (w || typeof Worker === 'undefined') return;
      try { w = new Worker('/tick.js'); w.onmessage = f; } catch { /* the page's own timers, slowly */ }
    };
    see();
    document.addEventListener('visibilitychange', see);
    return () => { document.removeEventListener('visibilitychange', see); w?.terminate(); };
  }, [f]);
}

/** The width of an element, kept current. */
export function useWidth<T extends HTMLElement>(): [React.RefObject<T | null>, number] {
  const ref = useRef<T>(null);
  const [w, setW] = useState(0);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const o = new ResizeObserver(() => setW(Math.round(el.clientWidth)));
    o.observe(el); setW(el.clientWidth);
    return () => o.disconnect();
  }, []);
  return [ref, w];
}

/**
 * Poll with `since`: only new decodes come back, merged here; a server restart (a new boot) fetches everything again.
 */
export function useWsjtx(): { data: WsjtxReply | null; err: string; awards: WsjtxReply['awards'] } {
  const [data, setData] = useState<WsjtxReply | null>(null);
  const [err, setErr] = useState('');
  const [awards, setAwards] = useState<WsjtxReply['awards']>();
  const held = useRef<{ boot?: string; since: number; decodes: Map<string, WDecode[]>; raw: string }>({ since: 0, decodes: new Map(), raw: '' });
  const at = useRef(0), busy = useRef(false), alive = useRef(true);
  const load = useCallback(() => {
    if (busy.current && Date.now() - at.current < 5000) return; // one at a time, unless the last one hangs
    busy.current = true; at.current = Date.now();
    const h = held.current;
    wsjtxApi.get(h.since).then((d) => {
      busy.current = false;
      if (!alive.current || held.current !== h) return;
      if (h.since && d.boot !== h.boot) { held.current = { since: 0, decodes: new Map(), raw: '' }; return; }
      setErr('');
      if (d.awards) setAwards(d.awards);
      const raw = JSON.stringify(d);
      if (raw === h.raw) return; // nothing new: nothing to draw
      const decodes = new Map<string, WDecode[]>();
      const instances = d.instances.map((i) => {
        const before = h.since ? h.decodes.get(i.id) ?? [] : [];
        const first = i.firstSeq ?? Infinity;
        // the same array while nothing came or went, so what is worked out from it is not worked out again
        const all = !i.decodes.length && before.length && before[0]!.seq >= first ? before
          : [...before, ...i.decodes].filter((x) => x.seq >= first).slice(-400);
        decodes.set(i.id, all);
        return { ...i, decodes: all };
      });
      held.current = { boot: d.boot, since: Math.max(h.since, ...d.instances.map((i) => i.lastSeq)), decodes, raw };
      setData({ ...d, instances });
    }, (e: Error) => { busy.current = false; if (alive.current) setErr(e.message); });
  }, []);
  useEffect(() => {
    alive.current = true;
    load();
    const t = setInterval(load, 500); // fast: an answer has about 2 s between the end of decoding and our next period
    return () => { alive.current = false; clearInterval(t); };
  }, [load]);
  useHiddenTick(load);
  return { data, err, awards };
}

/** The server's advice; null while there is none (an older server, or it stopped answering). `kick` changing asks again now. */
export function useAdvice(instance: string | undefined, kick: unknown, /** Suggest only these: award, grid, gridband. */ need = ''): DigitalAdvice | null {
  const [a, setA] = useState<DigitalAdvice | null>(null);
  const at = useRef(0), next = useRef(0), inst = useRef(instance), only = useRef(need);
  only.current = need;
  const load = useCallback(() => {
    if (!inst.current || Date.now() < next.current) return;
    next.current = Date.now() + 8000; // until this one answers
    const asked = inst.current;
    digitalApi.advice(asked, only.current).then((x) => {
      next.current = Date.now() + (document.hidden ? 5000 : 1900);
      if (asked !== inst.current) return;
      at.current = Date.now(); setA(x && typeof x.calls === 'object' ? x : null);
    }, (e: Error) => {
      next.current = Date.now() + (/404|not found|no route/i.test(e.message) ? 60_000 : 5000);
      if (Date.now() - at.current > 15_000) setA(null);
    });
  }, []);
  useEffect(() => { if (inst.current !== instance) { inst.current = instance; setA(null); next.current = 0; } load(); const t = setInterval(load, 1000); return () => clearInterval(t); }, [instance, load]);
  useHiddenTick(load);
  // something changed (a new message, TX on or off): ask sooner, but never against a server that has no advice
  useEffect(() => { if (at.current && Date.now() - at.current < 10_000) { next.current = Math.min(next.current, at.current + 600); load(); } }, [kick, load]);
  return a;
}
