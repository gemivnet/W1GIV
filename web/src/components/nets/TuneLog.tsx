// Tune and Log buttons for a net or sked. The radio moves only on a click. When a memory channel on the active rig holds
// the net (same frequency, mode family and tone), Tune selects that channel, so the repeater's shift and tone come too.
import { useEffect, useState } from 'react';
import { useLoad } from '../../api';
import { rigControlWhy, rigsApi, setActiveRig, tuneActiveMemory, type Memory } from '../../api/rigs';
import { useRouter } from '../../router';
import { logFormUrl } from '../spots/links';
import { logMode, netChannel, parseNetFreq } from './netFreq';

// One load of the library for every Tune on the page (the directory shows dozens), kept for 5 minutes.
let memCache: { at: number; p: Promise<Memory[]> } | null = null;
function useMemories(): Memory[] | null {
  const [m, setM] = useState<Memory[] | null>(null);
  useEffect(() => {
    if (!memCache || Date.now() - memCache.at > 300_000) memCache = { at: Date.now(), p: rigsApi.memories().catch(() => { memCache = null; return []; }) };
    let live = true;
    memCache.p.then((x) => { if (live) setM(x); });
    return () => { live = false; };
  }, []);
  return m;
}

export function TuneLog({ freqs, mode, call, name, note }: { freqs: string[]; mode?: string; /** Log this station. */ call?: string; name: string; note: (s: string) => void }) {
  const { go } = useRouter();
  const rigs = useLoad(() => rigsApi.list(), []);
  const mems = useMemories();
  const [busy, setBusy] = useState(false);
  const active = rigs.data?.find((r) => r.active);
  const noCtl = rigs.data ? rigControlWhy(active) : '';
  const list = freqs.map((f) => parseNetFreq(f, mode)).filter((f) => f !== null).filter((f, i, a) => a.findIndex((x) => x.mhz === f.mhz) === i).slice(0, 4)
    .map((f) => ({ ...f, channel: active && mems ? netChannel(f, mems, active.id) : null }));
  const tune = (f: (typeof list)[number]) => {
    setBusy(true);
    const done = f.channel
      ? tuneActiveMemory(f.channel).then(() => note(`On channel ${f.channel} (${f.mhz.toFixed(3)} MHz) for ${name}: its shift and tone came with it.`))
      : setActiveRig({ freq: Math.round(f.mhz * 1e6), mode: f.mode })
        .then(() => note(`Tuned to ${f.mhz.toFixed(3)} MHz ${f.mode} for ${name}.${f.byHand ? ' No memory channel holds it, so set the offset and tone on the radio.' : ''}`));
    done.catch((e: Error) => note(`Not tuned: ${e.message}`)).finally(() => setBusy(false));
  };
  const first = list[0];
  return (
    <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>
      {list.map((f) => (
        <button key={f.mhz} type="button" className="ss-btn" disabled={busy || !!noCtl}
          title={noCtl || (f.channel ? `Select memory channel ${f.channel} (${f.mhz.toFixed(3)} MHz) on the active rig` : `Set the active rig to ${f.mhz.toFixed(3)} MHz ${f.mode}`)}
          onClick={() => tune(f)}>Tune {f.channel ? `${f.channel} · ` : ''}{f.mhz.toFixed(3)}</button>
      ))}
      <button type="button" className="ss-btn" title="Open the log form" onClick={() => go(logFormUrl({ call, hz: first && first.mhz * 1e6, mode: first && logMode(first) }))}>Log{call ? ` ${call}` : ' a contact'}</button>
      {!first && freqs.length > 0 && <span style={{ fontSize: 12, color: 'var(--muted)' }}>No radio frequency is listed, so there is nothing to tune.</span>}
      {first && noCtl && <span style={{ fontSize: 12, color: 'var(--muted)' }}>{noCtl}</span>}
    </div>
  );
}
