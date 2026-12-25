// The pure sums of the Digital page's advice, over cases on stdin (one JSON per line), for tests/digital_fuzz.rs:
// one answer per line.

import { createInterface } from 'node:readline';
import { once } from 'node:events';
import { join, resolve } from 'node:path';

const root = resolve(import.meta.dirname, '../../../../..');
const d = join(root, 'src/features/digital');
const { read } = await import(join(d, 'messages.ts'));
const { fit } = await import(join(d, 'chance.ts'));
const { score, pickBest, tierOf, likelihood, awardWeight, reason } = await import(join(d, 'rank.ts'));
const { hearsFor } = await import(join(d, 'hears.ts'));
const { groupTries, isTail } = await import(join(d, 'tries.ts'));
const { bothReports, decodeAt } = await import(join(d, 'strip.ts'));
const { parseUsers } = await import(join(d, 'lotw.ts'));
const { gridToLatLon } = await import(join(root, 'src/geo.ts'));

function answer(c: any): unknown {
  switch (c.f) {
    case 'read': return read(c.message, c.me);
    case 'users': return parseUsers(c.csv);
    case 'decodeAt': { const t = decodeAt(c.utc, c.now); return Number.isFinite(t) ? t : null; }
    case 'fit': return fit(c.rows);
    case 'rank': {
      const one = c.cs[0];
      return {
        pick: pickBest(c.cs), score: c.cs.map(score), likely: c.cs.map(likelihood), weight: c.cs.map((x: any) => awardWeight(x.why)),
        reason: c.cs.map(reason), tier: tierOf({ why: one.why, chance: one.chance, missed: one.missed, callsUs: one.callsUs, workedOnBand: c.onBand }),
      };
    }
    case 'hears': {
      const pts = new Map<string, unknown>();
      for (const r of c.rx) { const p = gridToLatLon(r.grid); if (p) pts.set(r.call, { ...p, at: r.at, snr: r.snr, call: r.call }); }
      const ev = { band: '20M', them: new Map(c.them), answered: new Map(c.answered), near: new Map(c.near), rx: [...pts.values()], area: new Map() };
      return c.asks.map((a: any) => hearsFor(ev as never, a.call, a.grid, a.copied, c.now));
    }
    case 'tries': return groupTries(c.txs, c.me).map((g: any) => ({ call: g.call, band: g.band, mode: g.mode, txs: g.txs.map((t: any) => [t.start, t.what]) }));
    case 'tail': return isTail(c.last ? { ...read(c.last.message), at: c.last.at } : undefined, c.first, c.p, c.me);
    case 'both': {
      const side = (l: any[]) => l.map((x) => ({ ...read(x.message, c.me), at: x.at }));
      return bothReports({ mine: side(c.mine), theirs: side(c.theirs) });
    }
    default: throw new Error(`unknown ${c.f}`);
  }
}

for await (const line of createInterface({ input: process.stdin, crlfDelay: Infinity })) if (!process.stdout.write(JSON.stringify(answer(JSON.parse(line))) + '\n')) await once(process.stdout, 'drain');
