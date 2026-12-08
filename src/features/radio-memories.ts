// Write a radio's channel plan into its memories over rigctld, or read its memories back. Per channel: set VFO A
// to the frequency, mode, repeater shift and offset and tone, select the memory (set_mem) and copy the VFO into
// it (vfo_op FROM_VFO, Icom CI-V 0x09), then read it back (TO_VFO) to check. Names are not written: hamlib has no
// portable way to set them. Settings a rig does not take become warnings on that channel, not failures. The rig's
// frequency and mode are put back when the job ends. Runs as a job the page polls; one per rig at a time.
import type { Log } from '../db.js';
import { clock } from '../extras.js';
import { assignSlot, listMemories, saveMemory, target, watcher } from './rigs/index.js';
import { first, parseAddress, RigctldError } from './rigs/rigctld.js';
import type { ScanLink } from './scanner.js';
import { hamlibMode } from './scanner.js';
import { Reply, type Ctx, type Feature } from './types.js';

class Bad extends Error {}

export interface ChannelResult { channel: number; name?: string; freq?: number; ok: boolean; verified?: boolean; warnings: string[]; error?: string }
export interface ReadChannel { channel: number; freq: number; mode: string; offset: number; toneMode: '' | 'Tone' | 'TSQL'; tone: number | null }
export interface Job {
  rig: number; kind: 'write' | 'read'; status: 'running' | 'done' | 'error'; error?: string;
  total: number; done: number; results: ChannelResult[]; read: ReadChannel[]; startedAt: string; endedAt: string | null;
}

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

export interface PlanEntry { channel: number; name: string; freq: number; mode: string; offset: number; toneMode: string; tone: number | null }

export function planFor(log: Log, rig: number): PlanEntry[] {
  return listMemories(log).flatMap((m) => m.radios.filter((r) => r.rig === rig).map((r) => ({
    channel: r.channel, name: m.name, freq: m.freq!, mode: m.mode ?? 'FM', offset: m.offset ?? 0, toneMode: m.toneMode ?? '', tone: m.tone ?? null,
  }))).sort((a, b) => a.channel - b.channel);
}

export async function writePlan(job: Job, c: ScanLink, plan: PlanEntry[]): Promise<void> {
  for (const p of plan) {
    const warn: string[] = [];
    const res: ChannelResult = { channel: p.channel, name: p.name, freq: p.freq, ok: false, warnings: warn };
    try {
      const mode = hamlibMode(p.mode);
      if (!mode) throw new Bad(`${p.mode} is a digital mode hamlib cannot set`);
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

export async function readRange(job: Job, c: ScanLink, from: number, to: number): Promise<void> {
  for (let ch = from; ch <= to; ch++) {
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

async function runJob(job: Job, link: Link, work: (c: ScanLink) => Promise<void>): Promise<void> {
  let c: ScanLink | null = null;
  let freq: string | undefined, mode: string | undefined;
  try {
    c = await link();
    try { freq = first(await c.command('f')); const m = await c.command('m'); mode = m.values.Mode ?? first(m); } catch { /* nothing to restore */ }
    await work(c);
    job.status = 'done';
  } catch (e) {
    job.status = 'error'; job.error = (e as Error).message;
  } finally {
    if (c) {
      try { await c.command('V VFOA'); if (freq) await c.command(`F ${freq}`); if (mode) await c.command(`M ${mode} 0`); } catch { /* best effort */ }
    }
    job.endedAt = clock().toISOString();
  }
}

function linkFor(log: Log, rig: number, link?: Link): Link {
  const t = target(log, rig);
  if (!t) throw new Bad('no such rig');
  if (!link) {
    if (t.control !== 'rigctld') throw new Bad('this rig is not computer controlled');
    if (!parseAddress(t.address)) throw new Bad('set the rigctld address (the shack Pi) for this rig first');
  }
  const m = jobMap(log);
  if (m.get(rig)?.status === 'running') throw new Bad('this radio is already being read or written');
  return link ?? (() => watcher(log, rig).link());
}

const newJob = (rig: number, kind: Job['kind'], total: number): Job => ({ rig, kind, status: 'running', total, done: 0, results: [], read: [], startedAt: clock().toISOString(), endedAt: null });

export function startWrite(log: Log, rig: number, b: Record<string, unknown>, link?: Link): Job {
  const l = linkFor(log, rig, link);
  let plan = planFor(log, rig);
  if (Array.isArray(b.channels)) { const only = new Set(b.channels.map(Number)); plan = plan.filter((p) => only.has(p.channel)); }
  if (!plan.length) throw new Bad('this radio has no channels in its plan');
  const job = newJob(rig, 'write', plan.length);
  jobMap(log).set(rig, job);
  void runJob(job, l, (c) => writePlan(job, c, plan));
  return job;
}

export function startRead(log: Log, rig: number, b: Record<string, unknown>, link?: Link): Job {
  const l = linkFor(log, rig, link);
  const r = log.db.prepare('SELECT channels FROM rigs_rigs WHERE id = ?').get(rig) as { channels: number | null } | undefined;
  const from = Math.max(0, Math.trunc(Number(b.from ?? 1)));
  const to = Math.min(from + 999, Math.trunc(Number(b.to ?? r?.channels ?? 99)));
  if (!(to >= from)) throw new Bad('read needs from <= to');
  const job = newJob(rig, 'read', to - from + 1);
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
  try { return await fn(c); } catch (e) { if (e instanceof Bad) return new Reply(422, { error: e.message }); throw e; }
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
