// Writing a channel plan into a radio's memories and reading them back, over a fake rig that keeps memories.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Log } from '../src/db.ts';
import { parseStations } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { assignSlot, listMemories, saveMemory, saveRig } from '../src/features/rigs/index.ts';
import { importRead, planFor, startRead, startWrite } from '../src/features/radio-memories.ts';
import { RigctldError } from '../src/features/rigs/rigctld.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const until = async (f: () => boolean) => { for (let i = 0; i < 200 && !f(); i++) await new Promise((r) => setTimeout(r, 5)); };

interface Ch { f: number; m: string; sh: string; off: number; tone: boolean; tsql: boolean; ct: number; cs: number }
/** A rig with a VFO and memories; refuses tone squelch unless `tsql`, like a radio without it. */
function fakeRig(opts: { tsql?: boolean } = {}) {
  const vfo: Ch = { f: 14_074_000, m: 'USB', sh: '0', off: 0, tone: false, tsql: false, ct: 0, cs: 0 };
  const mem = new Map<number, Ch>();
  let sel = 0;
  const sent: string[] = [];
  const radio = { cur: 'VFOA', split: '0', tx: 'VFOA', pb: 0 };
  const ok = { lines: [], values: {} };
  const one = (v: unknown) => ({ lines: [String(v)], values: {} as Record<string, string> });
  return {
    vfo, mem, sent, radio,
    link: async () => ({
      command: async (cmd: string) => {
        sent.push(cmd);
        const [c, a] = cmd.split(' ');
        const b = cmd.split(' ')[2];
        switch (c) {
          case 'V': radio.cur = a!; return ok;
          case 'v': return { lines: [`VFO: ${radio.cur}`], values: { VFO: radio.cur } };
          case 's': return { lines: [`Split: ${radio.split}`, `TX VFO: ${radio.tx}`], values: { Split: radio.split, 'TX VFO': radio.tx } };
          case 'S': radio.split = a!; radio.tx = b!; return ok;
          case 'F': vfo.f = Number(a); return ok;
          case 'f': return { lines: [`Frequency: ${vfo.f}`], values: { Frequency: String(vfo.f) } };
          case 'M': vfo.m = a!; radio.pb = Number(b); return ok;
          case 'm': return { lines: [vfo.m, String(radio.pb)], values: { Mode: vfo.m } };
          case 'E': sel = Number(a); return ok;
          case '\\set_rptr_shift': vfo.sh = a!; return ok;
          case '\\set_rptr_offs': vfo.off = Number(a); return ok;
          case '\\get_rptr_shift': return one(vfo.sh);
          case '\\get_rptr_offs': return one(vfo.off);
          case '\\set_func':
            if (a === 'TSQL') { if (!opts.tsql) throw new RigctldError('not implemented', -4); vfo.tsql = b === '1'; return ok; }
            vfo.tone = b === '1'; return ok;
          case '\\get_func': return one(a === 'TONE' ? (vfo.tone ? 1 : 0) : (vfo.tsql ? 1 : 0));
          case '\\set_ctcss_tone': vfo.ct = Number(a); return ok;
          case '\\get_ctcss_tone': return one(vfo.ct);
          case '\\set_ctcss_sql': if (!opts.tsql) throw new RigctldError('not implemented', -4); vfo.cs = Number(a); return ok;
          case '\\get_ctcss_sql': if (!opts.tsql) throw new RigctldError('not implemented', -4); return one(vfo.cs);
          case 'G':
            if (a === 'FROM_VFO') { mem.set(sel, { ...vfo }); return ok; }
            if (!mem.has(sel)) throw new RigctldError('invalid parameter', -1);
            Object.assign(vfo, mem.get(sel)); return ok;
          default: throw new RigctldError('not implemented', -4);
        }
      },
    }),
  };
}

test('radio memories: write the plan, read it back, import it into another radio', async () => {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const rig = saveRig(log, { name: 'Test rig', control: 'rigctld', rigctld: '127.0.0.1:1', channels: 10 });
  const rpt = saveMemory(log, { name: 'Sample repeater', freq: 146.94, mode: 'FM', offset: -0.6, tone: 103.5, group: 'Local' });
  const simplex = saveMemory(log, { name: 'Calling', freq: 146.52, mode: 'FM', group: 'Local' });
  const dv = saveMemory(log, { name: 'DMR talkgroup', freq: 441.0, mode: 'DMR', group: 'Local' });
  assignSlot(log, rpt.id, rig.id, 1);
  assignSlot(log, simplex.id, rig.id, 2);
  assignSlot(log, dv.id, rig.id, 3);
  assert.deepEqual(planFor(log, rig.id).map((p) => p.channel), [1, 2, 3]);

  const r = fakeRig();
  const job = startWrite(log, rig.id, {}, r.link);
  assert.throws(() => startWrite(log, rig.id, {}, r.link), /already/);
  await until(() => job.status !== 'running');
  assert.equal(job.status, 'done');
  assert.deepEqual(job.results.map((x) => [x.channel, x.ok]), [[1, true], [2, true], [3, false]]);
  assert.match(job.results[2]!.error!, /digital/);
  assert.equal(r.mem.get(1)!.f, 146_940_000);
  assert.equal(r.mem.get(1)!.sh, '-');
  assert.equal(r.mem.get(1)!.off, 600_000);
  assert.equal(r.mem.get(1)!.ct, 1035);
  assert.equal(r.mem.get(2)!.sh, '0');
  assert.ok(job.results[0]!.warnings.includes('tone squelch not supported'));
  assert.deepEqual(job.results.map((x) => !!x.verified), [true, true, false]);
  assert.deepEqual(job.results.map((x) => x.previous), [null, null, undefined], 'both channels were blank before');
  assert.match(job.note!, /memory group \(bank\) currently selected on the radio/);
  // the VFO is put back
  assert.equal(r.vfo.f, 14_074_000);
  assert.equal(r.vfo.m, 'USB');
  assert.equal(job.restore?.ok, true);

  // read 1..10 back: two channels, the rest are blank
  const rd = startRead(log, rig.id, {}, r.link);
  await until(() => rd.status !== 'running');
  assert.equal(rd.status, 'done');
  assert.equal(rd.total, 10);
  assert.deepEqual(rd.read.map((c) => [c.channel, c.freq, c.offset, c.toneMode, c.tone]), [[1, 146_940_000, -600_000, 'Tone', 103.5], [2, 146_520_000, 0, '', null]]);
  // import into the plan: channels already in it are left alone
  assert.deepEqual(importRead(log, rig.id, {}), { added: 0, skipped: 2 });
  const other = saveRig(log, { name: 'Other rig', control: 'rigctld', rigctld: '127.0.0.1:1' });
  const rd2 = startRead(log, other.id, { from: 1, to: 2 }, r.link);
  await until(() => rd2.status !== 'running');
  assert.deepEqual(importRead(log, other.id, {}), { added: 2, skipped: 0 });
  assert.equal(listMemories(log).filter((m) => m.group === 'From the radio').length, 2);

  // a lost link ends the job with an error
  const dead = { link: async () => ({ command: async () => { throw new RigctldError('connection closed'); } }) };
  const j3 = startWrite(log, rig.id, {}, dead.link);
  await until(() => j3.status !== 'running');
  assert.equal(j3.status, 'error');
});

test('radio memories: the whole VFO A state is put back and checked, after a write and after a read', async () => {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const rig = saveRig(log, { name: 'Test rig', control: 'rigctld', rigctld: '127.0.0.1:1', channels: 5 });
  const a = saveMemory(log, { name: 'Sample repeater', freq: 146.94, mode: 'FM', offset: -0.6, tone: 103.5, toneMode: 'TSQL', group: 'Local' });
  assignSlot(log, a.id, rig.id, 1);
  const r = fakeRig({ tsql: true });
  // the operator's own setup: a repeater on VFO A with tone, split on, VFO B selected
  Object.assign(r.vfo, { f: 147_090_000, m: 'FM', sh: '+', off: 600_000, tone: true, tsql: false, ct: 1072, cs: 885 });
  Object.assign(r.radio, { cur: 'VFOB', split: '1', tx: 'VFOB', pb: 15_000 });
  const before = { ...r.vfo };
  // channel 1 already holds something: it is read and kept as `previous`
  r.mem.set(1, { ...before, f: 145_500_000, m: 'FM' });
  const job = startWrite(log, rig.id, {}, r.link);
  await until(() => job.status !== 'running');
  assert.equal(job.status, 'done', job.error);
  assert.deepEqual(job.results[0]!.previous, { freq: 145_500_000, mode: 'FM' });
  assert.equal(r.mem.get(1)!.f, 146_940_000);
  assert.equal(r.mem.get(1)!.tsql, true);
  assert.equal(r.mem.get(1)!.cs, 1035);
  assert.deepEqual(r.vfo, before, 'frequency, mode, shift, offset, TONE, TSQL and both tones are back');
  assert.equal(r.radio.pb, 15_000, 'passband back');
  assert.deepEqual([r.radio.split, r.radio.tx, r.radio.cur], ['1', 'VFOB', 'VFOB'], 'split and the selected VFO back');
  assert.deepEqual(job.restore, { ok: true, warnings: [] });
  const lastF = r.sent.lastIndexOf('F 147090000');
  assert.ok(r.sent.indexOf('f', lastF) > lastF, 'the restore is checked by reading the frequency');

  // the same after a read
  Object.assign(r.vfo, before);
  const rd = startRead(log, rig.id, { from: 1, to: 3 }, r.link);
  await until(() => rd.status !== 'running');
  assert.equal(rd.status, 'done');
  assert.equal(rd.read.length, 1);
  assert.deepEqual(r.vfo, before);
  assert.equal(r.radio.cur, 'VFOB');

  // a restore the rig does not take is an error on the job, not a silent success
  const j2 = startWrite(log, rig.id, {}, async () => {
    const l = await r.link();
    let restoring = false;
    return { command: async (cmd: string) => {
      if (cmd === 'G FROM_VFO') restoring = true; // after the only channel, what follows is the restore
      if (restoring && cmd === 'f') return { lines: ['Frequency: 7000000'], values: { Frequency: '7000000' } };
      return l.command(cmd);
    } };
  });
  await until(() => j2.status !== 'running');
  assert.equal(j2.status, 'error');
  assert.match(j2.error!, /VFO was not put back/);
  assert.equal(j2.restore?.ok, false);
});

test('radio memories: receive-only CHIRP channels are refused, DTCS and Cross warn', async () => {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const rig = saveRig(log, { name: 'Test rig', control: 'rigctld', rigctld: '127.0.0.1:1', channels: 10 });
  const wx = saveMemory(log, { name: 'WX', freq: 162.55, mode: 'FM', notes: 'RX only (CHIRP Duplex off); weather' });
  const dtcs = saveMemory(log, { name: 'DTCS rpt', freq: 442.1, mode: 'FM', offset: 5, toneMode: 'DTCS', dtcs: '047', dtcsPolarity: 'NR' });
  assignSlot(log, wx.id, rig.id, 1);
  assignSlot(log, dtcs.id, rig.id, 2);
  const r = fakeRig();
  const job = startWrite(log, rig.id, {}, r.link);
  await until(() => job.status !== 'running');
  assert.equal(job.status, 'done');
  assert.equal(job.results[0]!.ok, false);
  assert.match(job.results[0]!.error!, /receive only.*program it with CHIRP/);
  assert.equal(r.mem.has(1), false, 'nothing was written to channel 1');
  assert.equal(job.results[1]!.ok, true);
  assert.ok(job.results[1]!.warnings.some((w) => /DCS 047 NR, which is not written/.test(w)));
});
