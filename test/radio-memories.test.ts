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
/** A rig with a VFO and memories; refuses tone squelch, like a radio without it. */
function fakeRig() {
  const vfo: Ch = { f: 14_074_000, m: 'USB', sh: '0', off: 0, tone: false, tsql: false, ct: 0, cs: 0 };
  const mem = new Map<number, Ch>();
  let sel = 0;
  const sent: string[] = [];
  const ok = { lines: [], values: {} };
  const one = (v: unknown) => ({ lines: [String(v)], values: {} as Record<string, string> });
  return {
    vfo, mem, sent,
    link: async () => ({
      command: async (cmd: string) => {
        sent.push(cmd);
        const [c, a] = cmd.split(' ');
        switch (c) {
          case 'V': return ok;
          case 'F': vfo.f = Number(a); return ok;
          case 'f': return { lines: [`Frequency: ${vfo.f}`], values: { Frequency: String(vfo.f) } };
          case 'M': vfo.m = a!; return ok;
          case 'm': return { lines: [vfo.m, '0'], values: { Mode: vfo.m } };
          case 'E': sel = Number(a); return ok;
          case '\\set_rptr_shift': vfo.sh = a!; return ok;
          case '\\set_rptr_offs': vfo.off = Number(a); return ok;
          case '\\get_rptr_shift': return one(vfo.sh);
          case '\\get_rptr_offs': return one(vfo.off);
          case '\\set_func': if (a === 'TSQL') throw new RigctldError('not implemented', -4); vfo.tone = cmd.endsWith(' 1'); return ok;
          case '\\get_func': return one(a === 'TONE' && vfo.tone ? 1 : 0);
          case '\\set_ctcss_tone': vfo.ct = Number(a); return ok;
          case '\\get_ctcss_tone': return one(vfo.ct);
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
  // the VFO is put back
  assert.equal(r.vfo.f, 14_074_000);
  assert.equal(r.vfo.m, 'USB');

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
