// Write a radio's channel plan into its memories over rigctld, or read its memories back. Per channel: set VFO A
// to the frequency, mode, repeater shift and offset and tone, select the memory (set_mem) and copy the VFO into
// it (vfo_op FROM_VFO, Icom CI-V 0x09), then read it back (TO_VFO) to check. Names are not written: hamlib has no
// portable way to set them. Settings a rig does not take become warnings on that channel, not failures. Before a
// channel is overwritten its old contents are read and kept in the result (`previous`). Channels go into whichever
// memory group (bank) is selected on the radio: hamlib has no portable bank select for the IC-7100.
//
// The job holds the rig's lease (no scan, Doppler or manual set in between), uses a connection of its own, records
// VFO A (frequency, mode, passband, shift, offset, TONE, TSQL, tones, split, the selected VFO) first and puts all of
// it back at the end, checked by reading the frequency back. Runs as a job the page polls; one per rig at a time.
import type { Log } from '../db.js';
import { clock } from '../extras.js';
import { acquireRig, assignSlot, jobLink, listMemories, memoryProblem, restoreVfo, RigBusy, rigHooks, saveMemory, snapshotVfo, target, waitReceiving } from './rigs/index.js';
import { chirpToneNote, isRxOnly } from './rigs/chirp.js';
import { first, parseAddress, RigctldError, UNSUPPORTED } from './rigs/rigctld.js';
import type { ScanLink } from './scanner.js';
import { hamlibMode } from './scanner.js';
import { Reply, type Ctx, type Feature } from './types.js';

class Bad extends Error {}

export interface ChannelResult {
  channel: number; name?: string; freq?: number; ok: boolean; verified?: boolean; warnings: string[]; error?: string;
  /** What the channel held before it was overwritten (null = it was blank); absent when it could not be read. */
  previous?: { freq: number; mode: string } | null;
}
export interface ReadChannel { channel: number; freq: number; mode: string; offset: number; toneMode: '' | 'Tone' | 'TSQL'; tone: number | null }
export interface Job {
  rig: number; kind: 'write' | 'read'; status: 'running' | 'done' | 'error'; error?: string;
  total: number; done: number; results: ChannelResult[]; read: ReadChannel[]; startedAt: string; endedAt: string | null;
  note?: string;
  /** How putting the VFO back went (ok = the frequency read back matches). */
  restore?: { ok: boolean; warnings: string[] };
}

const BANK_NOTE = 'Channels go into the memory group (bank) currently selected on the radio: hamlib has no portable bank select for the IC-7100.';

type Link = () => Promise<ScanLink>;
const jobs = new WeakMap<Log, Map<number, Job>>();
const jobMap = (log: Log) => { let m = jobs.get(log); if (!m) { m = new Map(); jobs.set(log, m); } return m; };

/** A command whose failure (the rig does not do it) is a warning; a lost link still throws. */
async function soft(c: ScanLink, cmd: string, warn: string[], what: string): Promise<boolean> {
  try { await c.command(cmd); return true; } catch (e) {
    if (e instanceof RigctldError && e.code !== undefined) { warn.push(`${what} not supported`); return false; }
    throw e;
  }
}

/** This radio has no PTT reading at all. */
const noPtt = async (c: ScanLink): Promise<boolean> => { try { await c.command('t'); return false; } catch (e) { return e instanceof RigctldError && e.code !== undefined && UNSUPPORTED.has(e.code); } };

/**
 * Wait until the radio is receiving before a retune (WSJT-X does not hold the rig's lease and may be sending): moving
 * the VFO under a keyed carrier would drag it across the band. Polls every `stepMs`, gives up after `maxMs`. A rig
 * that has no PTT reading at all is taken as receiving; one that only failed to answer is not.
 */
export async function waitRx(c: ScanLink, wait: (ms: number) => Promise<void> = (ms) => new Promise((r) => setTimeout(r, ms)), maxMs = 60_000, stepMs = 500): Promise<void> {
  for (let t = 0; ; t += stepMs) {
    let p: string | null = null;
    try { const r = await c.command('t'); p = (r.values.PTT ?? first(r)).trim(); } catch (e) {
      if (!(e instanceof RigctldError) || e.code === undefined) throw e; // the link is gone: the job ends with that
      if (UNSUPPORTED.has(e.code)) return;
    }
    if (p === '0') return;
    if (t >= maxMs) throw new RigctldError(p === null ? 'PTT could not be read for a minute, so the job stopped: check the radio' : 'the radio stayed in transmit for a minute, so the job stopped: try again when it is receiving');
    await wait(stepMs);
  }
}

export interface PlanEntry { channel: number; name: string; freq: number; mode: string; offset: number; toneMode: string; tone: number | null; notes?: string; duplex?: string; dtcs?: number | null; dtcsPolarity?: string; crossMode?: string; rxOnly?: boolean }

export function planFor(log: Log, rig: number): PlanEntry[] {
  return listMemories(log).flatMap((m) => m.radios.filter((r) => r.rig === rig).map((r) => ({
    channel: r.channel, name: r.shown, freq: m.freq!, mode: m.mode ?? 'FM', offset: m.offset ?? 0, toneMode: m.toneMode ?? '', tone: m.tone ?? null, notes: m.notes ?? '',
    duplex: m.duplex ?? '', dtcs: m.dtcs ?? null, dtcsPolarity: m.dtcsPolarity ?? '', crossMode: m.crossMode ?? '', rxOnly: r.rxOnly,
    // a radio whose memories hold no tone (or not this one) gets the channel without it
    ...(r.noTone ? { toneMode: '', tone: null, dtcs: null, crossMode: '' } : {}),
  }))).sort((a, b) => a.channel - b.channel);
}

/** Read a channel's current contents: null when it is blank, undefined when the rig cannot say. */
async function readChannel(c: ScanLink, ch: number): Promise<{ freq: number; mode: string } | null | undefined> {
  try { await c.command(`E ${ch}`); } catch (e) { if (e instanceof RigctldError && e.code !== undefined) return undefined; throw e; }
  try { await c.command('G TO_VFO'); } catch (e) { if (e instanceof RigctldError && e.code !== undefined) return null; throw e; } // Icom: a blank memory
  try {
    const freq = Math.round(Number(first(await c.command('f'))));
    if (!freq) return null;
    const m = await c.command('m');
    return { freq, mode: m.values.Mode ?? first(m) ?? '' };
  } catch (e) { if (e instanceof RigctldError && e.code !== undefined) return undefined; throw e; }
}

export async function writePlan(job: Job, c: ScanLink, plan: PlanEntry[], wait?: (ms: number) => Promise<void>): Promise<void> {
  for (const p of plan) {
    const warn: string[] = [];
    const res: ChannelResult = { channel: p.channel, name: p.name, freq: p.freq, ok: false, warnings: warn };
    try {
      const mode = hamlibMode(p.mode);
      if (!mode) throw new Bad(`${p.mode} is a digital mode hamlib cannot set`);
      // entries saved before the checks existed: never plant a channel the radio must not transmit on
      const why = memoryProblem({ freq: p.freq, mode, offset: p.offset, notes: p.notes });
      if (why) throw new Bad(why);
      await waitRx(c, wait);
      // A CHIRP channel with Duplex off is receive only; written here it would become a normal simplex channel.
      // A channel receive only on this radio alone (outside its transmit ranges, without the tone) is written with a
      // warning: the entry allows the frequency, but hamlib cannot set a receive only mark, so whether the radio keys
      // there is up to the radio's own limits
      if (isRxOnly(p.notes, p.duplex)) throw new Bad('this channel is receive only (duplex off), which hamlib cannot set: program it with CHIRP');
      if (p.duplex === 'split') throw new Bad('this channel has its own transmit frequency (split), which hamlib cannot set: program it with CHIRP');
      if (p.rxOnly) warn.push('this radio can still transmit here: W1GIV\'s receive only mark is not written');
      const toneNote = p.toneMode === 'DTCS' ? `DCS ${String(p.dtcs ?? '').padStart(3, '0')} ${p.dtcsPolarity || 'NN'}` : p.toneMode === 'Cross' ? `Cross ${p.crossMode}` : chirpToneNote(p.notes);
      if (toneNote) warn.push(`it has ${toneNote}, which is not written: set that tone on the radio or with CHIRP`);
      await c.command('V VFOA');
      const prev = await readChannel(c, p.channel);
      if (prev !== undefined) res.previous = prev;
      await c.command('V VFOA');
      await c.command(`F ${p.freq}`);
      await c.command(`M ${mode} 0`);
      await soft(c, `\\set_rptr_shift ${p.offset > 0 ? '+' : p.offset < 0 ? '-' : '0'}`, warn, 'repeater shift');
      if (p.offset) await soft(c, `\\set_rptr_offs ${Math.abs(p.offset)}`, warn, 'repeater offset');
      const tone10 = p.tone ? Math.round(p.tone * 10) : 0;
      await soft(c, `\\set_func TONE ${p.toneMode === 'Tone' ? 1 : 0}`, warn, 'tone');
      await soft(c, `\\set_func TSQL ${p.toneMode === 'TSQL' ? 1 : 0}`, warn, 'tone squelch');
      if (tone10 && p.toneMode === 'Tone') await soft(c, `\\set_ctcss_tone ${tone10}`, warn, 'CTCSS tone');
      if (tone10 && p.toneMode === 'TSQL') await soft(c, `\\set_ctcss_sql ${tone10}`, warn, 'CTCSS squelch tone');
      await c.command(`E ${p.channel}`);
      await c.command('G FROM_VFO');
      // check: move the VFO off, load the memory back into it, read the frequency
      try {
        const away = p.freq + 5000;
        await c.command(`F ${away}`);
        await c.command('G TO_VFO');
        const f = Math.round(Number(first(await c.command('f'))));
        if (f === p.freq) res.verified = true;
        else if (f === away) warn.push('the rig did not load the memory back, so it is not verified');
        else warn.push(`read back ${f} Hz`);
      } catch (e) { if (!(e instanceof RigctldError) || e.code === undefined) throw e; warn.push('could not read it back'); }
      res.ok = true;
    } catch (e) {
      if (e instanceof RigctldError && e.code === undefined) { res.error = e.message; job.results.push(res); throw e; }
      res.error = (e as Error).message;
    }
    job.results.push(res);
    job.done++;
  }
}

export async function readRange(job: Job, c: ScanLink, from: number, to: number, wait?: (ms: number) => Promise<void>): Promise<void> {
  for (let ch = from; ch <= to; ch++) {
    await waitRx(c, wait);
    try {
      await c.command(`E ${ch}`);
      await c.command('G TO_VFO');
      const freq = Math.round(Number(first(await c.command('f'))));
      if (!freq) { job.done++; continue; } // a blank memory
      const m = await c.command('m');
      const mode = m.values.Mode ?? first(m) ?? 'FM';
      let offset = 0, toneMode: ReadChannel['toneMode'] = '', tone: number | null = null;
      try {
        const sh = first(await c.command('\\get_rptr_shift')) ?? '';
        const off = Math.round(Number(first(await c.command('\\get_rptr_offs'))));
        offset = sh.includes('-') ? -off : sh.includes('+') ? off : 0;
      } catch { /* not supported */ }
      try {
        if (first(await c.command('\\get_func TSQL')) === '1') { toneMode = 'TSQL'; tone = Number(first(await c.command('\\get_ctcss_sql'))) / 10 || null; }
        else if (first(await c.command('\\get_func TONE')) === '1') { toneMode = 'Tone'; tone = Number(first(await c.command('\\get_ctcss_tone'))) / 10 || null; }
      } catch { /* not supported */ }
      job.read.push({ channel: ch, freq, mode, offset, toneMode, tone });
    } catch (e) {
      if (e instanceof RigctldError && e.code === undefined) throw e; // the link is gone
      // a blank or invalid memory: Icom answers TO_VFO with an error
    }
    job.done++;
  }
}

interface Lease { link: Link; end: () => void }

/** Run the job; status changes from running only after the VFO is put back and the rig is released. */
async function runJob(job: Job, lease: Lease, work: (c: ScanLink) => Promise<void>): Promise<void> {
  let c: ScanLink | null = null;
  let snap: Awaited<ReturnType<typeof snapshotVfo>> | null = null;
  let status: Job['status'] = 'done', error: string | undefined;
  try {
    c = await lease.link();
    await waitRx(c); // reading the VFO switches to it
    snap = await snapshotVfo(c, { vfo: true, memory: true });
    await work(c);
  } catch (e) {
    status = 'error'; error = (e as Error).message;
  } finally {
    if (c && snap) {
      // put the VFO back only on a receiving radio
      const rx = await waitReceiving(c, 60_000) || await noPtt(c);
      job.restore = rx ? await restoreVfo(c, snap) : { ok: false, warnings: ['the radio was transmitting or did not answer, so the VFO was not put back: check the radio'] };
      if (!job.restore.ok && status === 'done') { status = 'error'; error = `the channels were done but the VFO was not put back: ${job.restore.warnings.join('; ')}`; }
    }
    lease.end();
    job.endedAt = clock().toISOString();
    if (error !== undefined) job.error = error;
    job.status = status;
  }
}

function leaseFor(log: Log, rig: number, kind: Job['kind'], link?: Link): Lease {
  const t = target(log, rig);
  if (!t) throw new Bad('no such rig');
  if (!link) {
    if (t.control !== 'rigctld') throw new Bad('this rig is not computer controlled');
    if (!parseAddress(t.address)) throw new Bad('set the rigctld address (the shack Pi) for this rig first');
  }
  const m = jobMap(log);
  if (m.get(rig)?.status === 'running') throw new Bad('this radio is already being read or written');
  const release = acquireRig(log, rig, kind === 'write' ? 'a memory write' : 'a memory read');
  const own = link ? null : jobLink(log, rig);
  return { link: link ?? (async () => { await rigHooks.quiet(log, rig); return own!.link(); }), end: () => { own?.close(); release(); } };
}

const newJob = (rig: number, kind: Job['kind'], total: number): Job => ({ rig, kind, status: 'running', total, done: 0, results: [], read: [], startedAt: clock().toISOString(), endedAt: null });

export function startWrite(log: Log, rig: number, b: Record<string, unknown>, link?: Link): Job {
  let plan = planFor(log, rig);
  if (Array.isArray(b.channels)) { const only = new Set(b.channels.map(Number)); plan = plan.filter((p) => only.has(p.channel)); }
  if (!plan.length) throw new Bad('this radio has no channels in its plan');
  const l = leaseFor(log, rig, 'write', link);
  const job = newJob(rig, 'write', plan.length);
  job.note = BANK_NOTE;
  jobMap(log).set(rig, job);
  void runJob(job, l, (c) => writePlan(job, c, plan));
  return job;
}

export function startRead(log: Log, rig: number, b: Record<string, unknown>, link?: Link): Job {
  const r = log.db.prepare('SELECT channels FROM rigs_rigs WHERE id = ?').get(rig) as { channels: number | null } | undefined;
  const from = Math.max(1, Math.trunc(Number(b.from ?? 1)));
  const to = Math.min(from + 999, Math.trunc(Number(b.to ?? r?.channels ?? 99)));
  if (!(to >= from)) throw new Bad('read needs from <= to');
  const l = leaseFor(log, rig, 'read', link);
  const job = newJob(rig, 'read', to - from + 1);
  job.note = 'Reads the memory group (bank) currently selected on the radio.';
  jobMap(log).set(rig, job);
  void runJob(job, l, (c) => readRange(job, c, from, to));
  return job;
}

/** Put what was read into the library and this radio's plan (channels already in the plan are left alone). */
export function importRead(log: Log, rig: number, b: Record<string, unknown>) {
  const job = jobMap(log).get(rig);
  if (!job || job.kind !== 'read' || job.status === 'running') throw new Bad('read the radio first');
  const group = String(b.group ?? 'From the radio').slice(0, 60);
  const taken = new Set(planFor(log, rig).map((p) => p.channel));
  let added = 0;
  for (const ch of job.read) {
    if (taken.has(ch.channel)) continue;
    const m = saveMemory(log, { name: `Ch ${ch.channel} ${(ch.freq / 1e6).toFixed(4)}`, freq: ch.freq, mode: ch.mode, offset: ch.offset, toneMode: ch.toneMode, tone: ch.tone, group });
    assignSlot(log, m.id, rig, ch.channel);
    added++;
  }
  return { added, skipped: job.read.length - added };
}

const obj = async (c: Ctx) => { const b = await c.body(); return (b && typeof b === 'object' ? b : {}) as Record<string, unknown>; };
const wrap = (fn: (c: Ctx) => unknown) => async (c: Ctx) => {
  try { return await fn(c); } catch (e) { if (e instanceof Bad || e instanceof RigBusy) return new Reply(422, { error: e.message }); throw e; }
};
const P = (rest: string) => new RegExp(`^/api/rigs/(?<id>\\d+)/radio${rest}$`);

export const radioMemories: Feature = {
  name: 'radiomem',
  routes: [
    { method: 'GET', path: P(''), handle: ({ log, params }) => ({ job: jobMap(log).get(Number(params.id)) ?? null }) },
    { method: 'POST', path: P('/write'), handle: wrap(async (c) => startWrite(c.log, Number(c.params.id), await obj(c))) },
    { method: 'POST', path: P('/read'), handle: wrap(async (c) => startRead(c.log, Number(c.params.id), await obj(c))) },
    { method: 'POST', path: P('/import'), handle: wrap(async (c) => importRead(c.log, Number(c.params.id), await obj(c))) },
  ],
};
