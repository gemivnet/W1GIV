// Tune and Log buttons for a net or sked. The radio moves only on a click.
import { useState } from 'react';
import { useLoad } from '../../api';
import { rigControlWhy, rigsApi, setActiveRig } from '../../api/rigs';
import { useRouter } from '../../router';
import { logFormUrl } from '../spots/links';
import { logMode, parseNetFreq } from './netFreq';

export function TuneLog({ freqs, mode, call, name, note }: { freqs: string[]; mode?: string; /** Log this station. */ call?: string; name: string; note: (s: string) => void }) {
  const { go } = useRouter();
  const rigs = useLoad(() => rigsApi.list(), []);
  const [busy, setBusy] = useState(false);
  const noCtl = rigs.data ? rigControlWhy(rigs.data.find((r) => r.active)) : '';
  const list = freqs.map((f) => parseNetFreq(f, mode)).filter((f) => f !== null).filter((f, i, a) => a.findIndex((x) => x.mhz === f.mhz) === i).slice(0, 4);
  const tune = (f: (typeof list)[number]) => {
    setBusy(true);
    setActiveRig({ freq: Math.round(f.mhz * 1e6), mode: f.mode })
      .then(() => note(`Tuned to ${f.mhz.toFixed(3)} MHz ${f.mode} for ${name}.${f.byHand ? ' For a repeater, set the offset and tone on the radio.' : ''}`), (e: Error) => note(`Not tuned: ${e.message}`))
      .finally(() => setBusy(false));
  };
  const first = list[0];
  return (
    <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>
      {list.map((f) => <button key={f.mhz} type="button" className="btn" disabled={busy || !!noCtl} title={noCtl || `Set the active rig to ${f.mhz.toFixed(3)} MHz ${f.mode}`} onClick={() => tune(f)}>Tune {f.mhz.toFixed(3)}</button>)}
      <button type="button" className="btn" title="Open the log form" onClick={() => go(logFormUrl({ call, hz: first && first.mhz * 1e6, mode: first && logMode(first) }))}>Log{call ? ` ${call}` : ' a contact'}</button>
      {!first && freqs.length > 0 && <span style={{ fontSize: 12, color: 'var(--muted)' }}>No radio frequency is listed, so there is nothing to tune.</span>}
      {first && noCtl && <span style={{ fontSize: 12, color: 'var(--muted)' }}>{noCtl}</span>}
    </div>
  );
}
