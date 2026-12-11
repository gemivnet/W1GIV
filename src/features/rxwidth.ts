// FT8 and FT4 need the whole 3 kHz: the stations are spread over it, and a filter left narrow hides most of them
// (an IC-7100 was found at 1.2 kHz, 2026-12-11). While WSJT-X runs either mode, the radio's receive filter is kept wide.
import { is60m } from '../rules60.js';
import type { Log } from '../db.js';
import { activeRigId, DATA_HZ, rigHolder, setRig, watcher } from './rigs/index.js';
import type { RigState } from './rigs/rigctld.js';
import type { Hub, WStatus } from './wsjtx.js';

/** The radio's filter, Hz, when it is too narrow for what WSJT-X is doing; null when it is fine, or nothing may be changed now. */
export function tooNarrow(st: WStatus | null, s: RigState): number | null {
  if (!st || !/^FT[48]$/.test(st.mode) || st.transmitting || !st.dialHz) return null;
  // 60 m has its own rules, and a mode set there is checked against them
  if (s.status !== 'online' || s.ptt || s.mode !== 'PKTUSB' || !s.freq || Math.abs(s.freq - st.dialHz) > 100 || is60m(s.freq)) return null;
  return s.passband && s.passband < DATA_HZ - 200 ? s.passband : null;
}

/** A radio that will not take it is not asked for ever. */
const TRIES = 3, EVERY_MS = 60_000;
export function keepWide(log: Log, hub: Pick<Hub, 'instances' | 'noteAnswer'>, set = setRig, state = async (id: number): Promise<RigState> => watcher(log, id).touch()): () => Promise<void> {
  let tried = 0, last = -Infinity, busy = false;
  return async () => {
    const inst = [...hub.instances.values()].find((i) => i.status && Date.now() - Date.parse(i.lastSeen) < 15_000), id = activeRigId(log);
    if (busy || !inst || !id || rigHolder(log, id) || Date.now() - last < EVERY_MS) return;
    busy = true;
    try {
      const s = await state(id), hz = tooNarrow(inst.status, s);
      if (hz === null) { if (s.passband && s.passband >= DATA_HZ - 200) tried = 0; return; }
      if (tried >= TRIES) return;
      tried++; last = Date.now();
      await set(log, id, { mode: 'PKTUSB', passband: DATA_HZ });
      hub.noteAnswer(inst, `The radio's receive filter was at ${hz} Hz: set to ${DATA_HZ} Hz for ${inst.status!.mode}.`);
    } catch { /* on the air or busy: next time */ } finally { busy = false; }
  };
}
