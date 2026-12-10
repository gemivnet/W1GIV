// Power boost: when a station has not copied our report and it has to go out again, the radio's power is doubled, up
// to 50 W, before the repeat, and put back when that contact ends (the owner's choice, 2026-12-10). It only changes a
// setting: it never keys anything. HF from 40 m up: on 80 m 30 W already upsets the radio's USB link, and 60 m has
// its own limit. State wsjtx.boost: '0' turns it off; wsjtx.boosted remembers one in force across a restart.
import type { Feature } from './types.js';
import type { Log } from '../db.js';
import { clock } from '../extras.js';
import { is60m } from '../rules60.js';
import { activeRigId, rigHolder, rigHooks, setRig, target, watcher } from './rigs/index.js';
import { bandMaxPower } from './rigs/power.js';
import { bandOf, bare, hubFor, periodS, swrLimits, type Hub, type Instance, type WStatus } from './wsjtx.js';

export const BOOST_BANDS = new Set(['40M', '30M', '20M', '17M', '15M', '12M', '10M']);
export const BOOST_MAX_W = 50;
/** The power for the repeat, or null when there is nothing worth raising. */
export function boostTo(watts: number): number | null {
  const w = Math.min(BOOST_MAX_W, Math.round(watts * 2));
  return watts >= 1 && w >= watts * 1.2 ? w : null;
}
export const boostOn = (log: Log) => log.getState('wsjtx.boost') !== '0';

export interface RadioNow { online: boolean; band: string; hz: number; ptt: boolean; watts: number | null; level: number | null }
/** The radio, so tests can stand in for it. */
export interface BoostIo {
  rig: () => number | undefined;
  read: (rid: number) => Promise<RadioNow>;
  set: (rid: number, watts: number) => Promise<void>;
  /** A share of full power, in watts on the band of `hz`. */
  wattsAt: (rid: number, level: number, hz: number) => number | null;
  busy: (rid: number) => boolean;
}
const realIo = (log: Log): BoostIo => ({
  rig: () => activeRigId(log),
  read: async (rid) => {
    const w = watcher(log, rid);
    await w.refresh();
    const s = w.state;
    return { online: s.status === 'online', hz: s.freq ?? 0, band: bandOf(s.freq ?? 0), ptt: !!s.ptt, watts: s.power ?? null, level: s.powerLevel ?? null };
  },
  set: async (rid, power) => { await setRig(log, rid, { power }); },
  wattsAt: (rid, level, hz) => { const t = target(log, rid), max = t && bandMaxPower(t.model ?? '', t.maxPower, hz); return max ? Math.max(1, Math.round(level * max * 10) / 10) : null; },
  busy: (rid) => !!rigHolder(log, rid),
});

interface Sent { dx: string; band: string; r: boolean; at: number; timer?: NodeJS.Timeout }
interface Active { rid: number; from: number; to: number; /** shares of full power, before and during */ level: number; raised: number; inst: string; dx: string; band: string; at: number; idleAt?: number; end?: boolean }

export class Boost {
  private sent = new Map<string, Sent>();
  active: Active | null = null;
  private busy = false;
  /** The operator set the power himself during this contact: hands off until the next one. */
  private handsOff = '';
  constructor(private log: Log, private hub: Hub, private io: BoostIo = realIo(log)) {
    try { const a = JSON.parse(log.getState('wsjtx.boosted') || 'null') as Active | null; if (a) this.active = { ...a, end: true }; } catch { /* nothing to put back */ }
  }
  view() { return { on: boostOn(this.log), active: this.active ? { call: this.active.dx, from: this.active.from, to: this.active.to } : null }; }

  private save(): void { this.log.setState('wsjtx.boosted', this.active ? JSON.stringify(this.active) : ''); }

  /** Every WSJT-X status: notes our reports as they go out. */
  onStatus(inst: Instance, prev: WStatus | null, st: WStatus): void {
    if (st.transmitting && !prev?.transmitting) {
      this.forget(inst.id);
      const w = st.txMessage.trim().toUpperCase().split(/\s+/), dx = bare(st.dxCall), m = /^(R?)[+-]\d{2}$/.exec(w.at(-1) ?? '');
      if (!dx || w.length !== 3 || bare(w[0]) !== dx || !m) return;
      const pm = periodS(st) * 1000, now = clock().getTime();
      // started late: not hearing half a report says nothing about our power
      if (now % pm > pm / 6) return;
      const s: Sent = { dx, band: bandOf(st.dialHz), r: m[1] === 'R', at: now };
      // the last moment before our next slot: their period is decoded, and the radio needs a moment to take the power
      s.timer = setTimeout(() => { void this.raise(inst); }, Math.floor(now / pm) * pm + 2 * pm - 900 - now);
      s.timer.unref?.();
      this.sent.set(inst.id, s);
    } else if (!st.transmitting && st.txEnabled && prev && !prev.txEnabled) void this.raise(inst); // Enable Tx on again by hand
  }
  private forget(id: string): void { const s = this.sent.get(id); if (s?.timer) clearTimeout(s.timer); this.sent.delete(id); }

  /** Their last message, if it came after our report, shows they copied it. */
  private copied(inst: Instance, s: Sent): boolean {
    const a = inst.addressed.get(`${s.dx}|${s.band}`);
    if (!a || a.at < s.at) return false;
    const last = a.message.toUpperCase().split(/\s+/).at(-1) ?? '';
    return /^(RR73|RRR|73)$/.test(last) || (!s.r && /^R[+-]\d{2}$/.test(last));
  }

  /** Raise the power if the report now has to go out again. `replying`: the server is about to send it itself. */
  async raise(inst: Instance, replying = false): Promise<boolean> {
    const s = this.sent.get(inst.id), st = inst.status;
    if (!s || !st || this.busy || this.active || !boostOn(this.log) || !BOOST_BANDS.has(s.band)) return false;
    const due = () => {
      const t = inst.status;
      return !!t && this.sent.get(inst.id) === s && !t.transmitting && (replying || t.txEnabled) && bare(t.dxCall) === s.dx && bandOf(t.dialHz) === s.band
        && clock().getTime() - s.at < 180_000 && this.handsOff !== `${s.dx}|${s.band}` && !this.hub.heldReason() && !this.copied(inst, s);
    };
    // a mismatch is no place for more power
    if (!due() || (inst.meter?.band?.toUpperCase() === s.band && (inst.meter.peakSwr ?? 0) >= swrLimits(this.log).warn)) return false;
    const rid = this.io.rig();
    if (!rid || this.io.busy(rid)) return false;
    this.busy = true;
    try {
      const now = await this.io.read(rid);
      if (!now.online || now.ptt || now.band !== s.band || now.watts === null || !now.level || !due()) return false;
      const to = boostTo(now.watts);
      if (!to) return false;
      const a: Active = { rid, from: now.watts, to, level: now.level, raised: now.level * (to / now.watts), inst: inst.id, dx: s.dx, band: s.band, at: clock().getTime() };
      // written down first: whatever happens next, the old power is known
      this.active = a; this.save();
      try { await this.io.set(rid, to); } catch { a.end = true; return false; } // it keyed first, or the link dropped
      if (this.active !== a || a.end) return false;
      this.hub.noteAnswer(inst, `${s.dx} has not copied your report: power up from ${Math.round(a.from)} to ${to} W for this contact.`);
      return true;
    } catch { return false; } finally { this.busy = false; }
  }

  private over(a: Active): boolean {
    const inst = this.hub.instances.get(a.inst), st = inst?.status, now = clock().getTime();
    if (a.end || !inst || !st || now - Date.parse(inst.lastSeen) > 40_000 || now - a.at > 600_000 || !boostOn(this.log)) return true;
    if (bare(st.dxCall) !== a.dx || bandOf(st.dialHz) !== a.band || st.txMessage.trim().toUpperCase().startsWith('CQ ')) return true;
    const waiting = inst.wait && inst.wait.dx === a.dx && now <= inst.wait.until;
    if (st.txEnabled || st.transmitting || waiting) { a.idleAt = undefined; return false; }
    a.idleAt ??= now;
    return now - (a.idleAt ?? now) >= 3_000;
  }

  /** Once a second: puts the power back when the contact is over, trying again until the radio takes it. */
  async tick(): Promise<void> {
    const a = this.active;
    if (!a || this.busy || !(a.end ||= this.over(a)) || this.io.busy(a.rid)) return;
    this.busy = true;
    const done = () => { if (this.active === a) { this.active = null; this.save(); } };
    try {
      const now = await this.io.read(a.rid);
      if (this.active !== a || !now.online || now.ptt || now.level === null) return;
      // somebody else has set the power since (the radio's knob, the 60 m rules): that stands
      if (Math.abs(now.level - a.raised) > 0.02 || is60m(now.hz)) { done(); return; }
      const w = this.io.wattsAt(a.rid, a.level, now.hz);
      if (w === null) { done(); return; }
      await this.io.set(a.rid, w);
      const inst = this.hub.instances.get(a.inst);
      if (inst) this.hub.noteAnswer(inst, `Power back to ${Math.round(w)} W.`);
      done();
    } catch { /* on the air, or the link dropped: again in a second */ } finally { this.busy = false; }
  }

  halted(): void { for (const id of [...this.sent.keys()]) this.forget(id); if (this.active) { this.active.end = true; void this.tick(); } }
  /** The operator set the power: his number stands, for the rest of this contact too. */
  operatorSet(): void {
    const s = [...this.sent.values()].at(-1), a = this.active;
    this.handsOff = a ? `${a.dx}|${a.band}` : s ? `${s.dx}|${s.band}` : '';
    this.active = null; this.save();
  }
  stop(): void { for (const id of [...this.sent.keys()]) this.forget(id); }
}

export const boost: Feature = {
  name: 'boost',
  start: (cfg, log) => {
    const hub = hubFor(log, cfg), b = new Boost(log, hub);
    hub.boost = b;
    const powerSet = (l: Log, id: number) => { if (l === log && id === activeRigId(log)) b.operatorSet(); };
    rigHooks.powerSet = powerSet;
    const t = setInterval(() => { void b.tick(); }, 1000);
    t.unref?.();
    return () => { clearInterval(t); b.stop(); hub.boost = null; if (rigHooks.powerSet === powerSet) rigHooks.powerSet = () => {}; };
  },
  routes: [{
    method: 'POST', path: '/api/wsjtx/boost', handle: async (c) => {
      const b = await c.body() as { on?: unknown } | null;
      c.log.setState('wsjtx.boost', b && typeof b === 'object' && b.on === false ? '0' : '1');
      return { on: boostOn(c.log) };
    },
  }],
};
