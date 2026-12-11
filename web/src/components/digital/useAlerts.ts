// Watches WSJT-X's state and the advice for the things worth a sound, and puts waiting callers in the tab's title.
// Never for what was already there when the page opened, nor for decodes WSJT-X sent again.
import { useEffect, useRef, useState } from 'react';
import { AlertGate, audioState, claimAlert, loadAlerts, notifyHidden, onAudioState, playTone, saveAlerts, unlockAudio, type AlertKind, type AlertSettings, type AudioReady } from '../../alerts';
import { opensQso, type WInstance, type WsjtxReply } from '../../api/wsjtx';
import type { DigitalAdvice } from '../../api/digital';
import { bare, waitingCallers, type Filters } from './logic';
import { newStations } from './newStations';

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

/** A sound that was made, and what for. */
export interface Said { kind: AlertKind; text: string; at: number }
interface Seen { key: string; callers: Map<string, string>; logged: string; notice: string; watchdog: boolean; down: boolean; busy: string | null }

export function useAlerts(o: { inst: WInstance | undefined; boot?: string; advice: DigitalAdvice | null; busy: string | null; stalled: string | null; down: boolean; filters: Filters; awards?: WsjtxReply['awards'] }): { settings: AlertSettings; set: (s: AlertSettings) => void; /** The newest first. */ said: Said[] } {
  const [settings, setSettings] = useState(loadAlerts);
  const [said, setSaid] = useState<Said[]>([]);
  const gate = useRef(new AlertGate());
  const seen = useRef<Seen | null>(null);
  const [opened] = useState(Date.now);
  // sound still locked and the tab in view: nothing could be noticed, so it does not count as said
  const ready = (kind: AlertKind) => settings.on[kind] && (audioState() !== 'locked' || document.hidden);
  const say = (kind: AlertKind, keys: string[], title: string, body: string) => {
    const note = () => { if (kind !== 'tick') notifyHidden(title, body, `w1giv-${kind}`); };
    if (audioState() !== 'ready') { note(); return; } // another page of ours that can make sound must still make it
    const volume = settings.volume;
    void claimAlert(keys.map((k) => `${kind}|${k}`)).then((mine) => {
      if (!mine) return;
      if (playTone(kind, volume)) setSaid((l) => [{ kind, text: title, at: Date.now() }, ...l].slice(0, 6));
      note();
    });
  };
  const fire = (kind: AlertKind, key: string, title: string, body: string) => { if (ready(kind) && gate.current.ask(kind, key)) say(kind, [key], title, body); };
  useEffect(() => {
    const i = o.inst;
    if (!i) return;
    const st = i.status;
    const last = i.logged[0];
    const now: Seen = {
      key: `${i.id}|${o.boot ?? ''}|${i.band ?? ""}`,
      callers: new Map((i.callers ?? []).map((c) => [bare(c.call), c.at])),
      logged: last ? `${last.at}|${last.call}|${last.id}` : '', notice: i.notice ? i.notice.at : '', watchdog: !!st?.txWatchdog, down: o.down, busy: o.busy,
    };
    const was = seen.current;
    seen.current = now;
    if (!was || was.key !== now.key) return; // the page (or the server) just started: what is there is not news
    for (const c of i.callers ?? []) {
      const call = bare(c.call);
      const before = was.callers.get(call);
      // already in the contact it belongs to: no news. One the server has just answered by itself still is.
      if ((before === undefined || c.at > before) && Date.now() - Date.parse(c.at) < 60_000 && call !== was.busy
        && (opensQso(c.message) || (call === bare(st?.dxCall) && !/\b73$/.test(c.message.trim())))) fire('caller', call, `${c.call} is calling you`, c.message);
    }
    if (last?.id && now.logged !== was.logged) fire('logged', now.logged, `Logged ${last.call}`, `${last.band.toLowerCase()} ${last.mode}`);
    if (i.notice?.level === 'bad' && now.notice !== was.notice) fire('problem', i.notice.text, 'TX stopped', i.notice.text);
    if (now.watchdog && !was.watchdog) fire('problem', 'watchdog', 'TX stopped', "WSJT-X's TX watchdog stopped transmitting.");
    if (now.down && !was.down && o.busy) fire('problem', 'radio', 'The radio stopped answering', `The contact with ${o.busy} is cut off.`);
  }); // eslint-disable-line react-hooks/exhaustive-deps

  // new stations: those that come in together make one sound, the most important one's
  useEffect(() => {
    const i = o.inst, g = gate.current;
    if (!i || o.down) return;
    // he picked this one himself: it is no news when the call comes to nothing
    if (o.busy) for (const k of ['big', 'small', 'tick'] as const) g.tell(k, `${o.busy}|${i.band ?? ''}`);
    const found = newStations(i, { filters: o.filters, awards: o.awards, advice: o.advice, busy: o.busy, stalled: o.stalled, opened, now: Date.now(), hidden: document.hidden });
    const news = found.filter((n) => ready(n.kind) && !(n.kind === 'tick' && (g.told('big', n.key) || g.told('small', n.key))) && g.ask(n.kind, n.key));
    const kind = (['big', 'small', 'tick'] as const).find((k) => news.some((n) => n.kind === k));
    if (!kind) return;
    const of = news.filter((n) => n.kind === kind), first = of[0]!;
    say(kind, of.map((n) => n.key), `${first.call}: ${first.why}${kind === 'tick' ? ', busy for now' : ''}${of.length > 1 ? `, and ${of.length - 1} more` : ''}`, of.map((n) => `${n.call}: ${n.why}`).join('\n'));
  }, [o.advice, o.inst?.lastSeq, o.busy, o.down]); // eslint-disable-line react-hooks/exhaustive-deps

  // the tab's title says who is waiting
  const waiting = o.inst ? waitingCallers(o.inst, o.busy, 180_000).filter((c) => opensQso(c.message)).map((c) => c.call) : [];
  const title = waiting.length ? `(${waiting.length}) ${waiting[0]} calling${waiting.length > 1 ? ` and ${waiting.length - 1} more` : ''} · W1GIV` : '';
  useEffect(() => {
    if (!title) return;
    document.title = title;
    // put back only while it is still ours: on the way out the next page has already set its own
    return () => { if (document.title === title) document.title = 'Digital · W1GIV'; };
  }, [title]);

  return { settings, set: (s) => { setSettings(s); saveAlerts(s); }, said };
}
