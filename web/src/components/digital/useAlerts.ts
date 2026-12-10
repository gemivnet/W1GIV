// Watches WSJT-X's state and the advice for the things worth a sound, and puts waiting callers in the tab's title.
// Never for what was already there when the page opened, nor for decodes WSJT-X sent again.
import { useEffect, useRef, useState } from 'react';
import { AlertGate, audioState, loadAlerts, notifyHidden, onAudioState, playTone, saveAlerts, unlockAudio, type AlertKind, type AlertSettings, type AudioReady } from '../../alerts';
import { opensQso, periodStart, type WInstance, type WsjtxReply } from '../../api/wsjtx';
import type { DigitalAdvice } from '../../api/digital';
import { bare, canHear, passes, seeking, rowAction, waitingCallers, type Filters, type RowCtx } from './logic';

export function useAudio(): AudioReady {
  const [s, setS] = useState(audioState);
  useEffect(() => {
    const go = () => { unlockAudio(); };
    const off = onAudioState(() => setS(audioState()));
    // some browsers allow sound at once on a page used often; the rest at the first click or key
    unlockAudio(); setS(audioState());
    addEventListener('pointerdown', go); addEventListener('keydown', go);
    return () => { off(); removeEventListener('pointerdown', go); removeEventListener('keydown', go); };
  }, []);
  return s;
}

interface Seen { key: string; callers: Map<string, string>; logged: string; notice: string; watchdog: boolean; down: boolean }

export function useAlerts(o: { inst: WInstance | undefined; boot?: string; advice: DigitalAdvice | null; busy: string | null; ctx: RowCtx | null; down: boolean; filters: Filters; awards?: WsjtxReply['awards'] }): { settings: AlertSettings; set: (s: AlertSettings) => void } {
  const [settings, setSettings] = useState(loadAlerts);
  const gate = useRef(new AlertGate());
  const seen = useRef<Seen | null>(null);
  const [opened] = useState(Date.now);
  const fire = (kind: AlertKind, key: string, title: string, body: string) => {
    // sound still locked and the tab in view: nothing could be noticed, so it does not count as said
    if (!settings.on[kind] || (audioState() === 'locked' && !document.hidden) || !gate.current.ask(kind, key)) return;
    playTone(kind, settings.volume);
    notifyHidden(title, body, `w1giv-${kind}`);
  };
  useEffect(() => {
    const i = o.inst;
    if (!i) return;
    const st = i.status;
    const last = i.logged[0];
    const now: Seen = {
      key: `${i.id}|${o.boot ?? ''}|${i.band ?? ""}`,
      callers: new Map((i.callers ?? []).map((c) => [bare(c.call), c.at])),
      logged: last ? `${last.at}|${last.call}|${last.id}` : '', notice: i.notice ? i.notice.at : '', watchdog: !!st?.txWatchdog, down: o.down,
    };
    const was = seen.current;
    seen.current = now;
    if (!was || was.key !== now.key) return; // the page (or the server) just started: what is there is not news
    for (const c of i.callers ?? []) {
      const call = bare(c.call);
      const before = was.callers.get(call);
      if ((before === undefined || c.at > before) && Date.now() - Date.parse(c.at) < 60_000 && call !== o.busy
        && (opensQso(c.message) || (call === bare(st?.dxCall) && !/\b73$/.test(c.message.trim())))) fire('caller', call, `${c.call} is calling you`, c.message);
    }
    if (last?.id && now.logged !== was.logged) fire('logged', now.logged, `Logged ${last.call}`, `${last.band.toLowerCase()} ${last.mode}`);
    if (i.notice?.level === 'bad' && now.notice !== was.notice) fire('problem', i.notice.text, 'TX stopped', i.notice.text);
    if (now.watchdog && !was.watchdog) fire('problem', 'watchdog', 'TX stopped', "WSJT-X's TX watchdog stopped transmitting.");
    if (now.down && !was.down && o.busy) fire('problem', 'radio', 'The radio stopped answering', `The contact with ${o.busy} is cut off.`);
  }); // eslint-disable-line react-hooks/exhaustive-deps

  // a needed station that can hear us, decoded in the last period or two, while we are free to call it
  useEffect(() => {
    const i = o.inst, a = o.advice, c = o.ctx;
    if (!i || !a || !c || o.busy || o.down) return;
    // "New or unconfirmed only" is on: anything new that the filters let through and a click would answer. Stations
    // that come in together make one ding; the same one is quiet for half an hour. A hidden tab wakes up rarely, so
    // there they count for longer.
    const fresh = (utc: string) => Date.now() - periodStart(utc) <= (document.hidden ? 90_000 : 2.5 * (i.periodS ?? 15) * 1000);
    if (seeking(o.filters) && settings.on.match && (audioState() !== 'locked' || document.hidden)) {
      const hit = i.decodes.filter((d) => d.call && !d.toMe && d.isNew !== false && Date.parse(d.at) >= opened && fresh(d.utc)
        && passes(d, o.filters, { inst: i, awards: o.awards, advice: a }) && rowAction(d, c) && gate.current.ask('match', `${d.call}|${d.band}`));
      if (hit.length) {
        playTone('match', settings.volume);
        notifyHidden(`${hit[0]!.call} is on${hit.length > 1 ? ` and ${hit.length - 1} more` : ''}`, hit.map((d) => d.message.trim()).join(', '), 'w1giv-match');
        return; // one sound at a time
      }
    }
    for (const d of i.decodes) {
      if (!d.call || d.isNew === false || Date.parse(d.at) < opened || Date.now() - periodStart(d.utc) > 2.5 * (i.periodS ?? 15) * 1000) continue;
      const x = a.calls[d.call];
      if (!x?.hears || !canHear(x.hears) || !x.why.some((w) => w.big) || !rowAction(d, c)) continue;
      fire('needed', `${d.call}|${d.band}`, `${d.call} can hear you`, `${x.why.find((w) => w.big)!.text}. ${x.hears.text}.`);
    }
  }, [o.advice]); // eslint-disable-line react-hooks/exhaustive-deps

  // the tab's title says who is waiting
  const waiting = o.inst ? waitingCallers(o.inst, o.busy, 180_000).filter((c) => opensQso(c.message)).map((c) => c.call) : [];
  const title = waiting.length ? `(${waiting.length}) ${waiting[0]} calling${waiting.length > 1 ? ` and ${waiting.length - 1} more` : ''} · W1GIV` : '';
  useEffect(() => {
    if (!title) return;
    document.title = title;
    // put back only while it is still ours: on the way out the next page has already set its own
    return () => { if (document.title === title) document.title = 'Digital · W1GIV'; };
  }, [title]);

  return { settings, set: (s) => { setSettings(s); saveAlerts(s); } };
}
