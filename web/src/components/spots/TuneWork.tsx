// "Tune" sets the active radio to a spot; "Work" does that and opens the log form filled in. Both only on a click.
import { ApiError, useLoad } from '../../api';
import { RigApiError, rigControlWhy, rigsApi, setActiveRig, spotTune } from '../../api/rigs';
import { spotFreq, type Spot } from '../../api/spots';
import { useRouter } from '../../router';
import { say } from '../ui';
import { spotLogUrl } from './links';

/** Why a tune did not happen, in words: server unreachable, the rig refused it, or the radio did not answer. */
export function tuneFailed(e: unknown, f: string, call: string): string {
  const msg = e instanceof Error ? e.message : '';
  const real = msg && !/^HTTP \d+$/.test(msg) ? msg : '';
  if (e instanceof ApiError && e.status === 0) return `Could not reach the w1giv server, so ${f} for ${call} was not sent.`;
  // Another job holds the rig ("busy: the scanner is using this rig; stop it first"): its own words.
  if (e instanceof RigApiError && e.status === 422) return real || 'The rig is busy with another job.';
  if (e instanceof RigApiError && e.status === 404) return `No active rig, so ${f} was not sent. Pick one on the Rigs page.`;
  if (e instanceof RigApiError && e.status === 400) return `${f} was not sent: ${real || 'the active rig is not under rig control'}.`;
  return `The radio did not answer${real ? ` (${real})` : ''}, so ${f} for ${call} was not sent.`;
}

type S = Pick<Spot, 'call' | 'freq' | 'mode'>;

/** Tune and Work for spots: the two buttons, and why Tune is off ('' when it works). */
export function useTuneWork() {
  const { go } = useRouter();
  const rigs = useLoad(() => rigsApi.list(), []);
  const noCtl = rigs.data ? rigControlWhy(rigs.data.find((r) => r.active)) : '';
  const send = (s: S) => { const t = spotTune(s.freq, s.mode); return setActiveRig(t).then(() => `Tuned to ${spotFreq(s.freq)}${t.mode ? ` ${t.mode}` : ''} for ${s.call}.`); };
  const tune = (s: S) => { if (!noCtl) send(s).then((t) => say(t, { tone: 'ok' }), (e: unknown) => say(tuneFailed(e, spotFreq(s.freq), s.call), { tone: 'warn' })); };
  const work = (s: S) => {
    const url = spotLogUrl(s);
    if (noCtl) { go(url); return; } // set by hand: the log form still knows the call and frequency
    // the form opens either way: a radio that did not move is said on the page it opens
    send(s).then(() => go(url), (e: unknown) => { go(url); say(tuneFailed(e, spotFreq(s.freq), s.call), { tone: 'warn' }); });
  };
  const small = { height: 28, padding: '0 9px', fontSize: 12 } as const;
  const buttons = (s: S) => (
    <span style={{ display: 'inline-flex', gap: 6 }}>
      <button type="button" className="ss-btn" disabled={!!noCtl} title={noCtl || 'Set the active rig to this frequency'} style={small} onClick={() => tune(s)} aria-label={`Tune to ${s.call}`}>Tune</button>
      <button type="button" className="ss-btn ss-btn-primary" title={noCtl ? 'Open the log form for this station' : 'Tune the rig and open the log form for this station'} style={small} onClick={() => work(s)} aria-label={`Work ${s.call}`}>Work</button>
    </span>
  );
  return { rigs: rigs.data, noCtl, buttons };
}
