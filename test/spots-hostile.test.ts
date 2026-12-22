// What strangers write on the DX cluster and POTA must not freeze the server or break the feed, and "Spot me" sends one
// spot and says what became of it. The cluster is a fake on loopback; nothing else is contacted.
import { createServer, type Socket } from 'node:net';
import type { AddressInfo } from 'node:net';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { parseStations, type Config } from '../src/config.ts';
import { Log } from '../src/db.ts';
import { applySchemas } from '../src/features/index.ts';
import { parseDxLine, parsePotaSpots, spots, spotSources } from '../src/features/spots.ts';
import { Reply } from '../src/features/types.ts';

const took = (fn: () => unknown) => { const t = performance.now(); fn(); return performance.now() - t; };

test('a crafted cluster line cannot hold the server up', () => {
  const head = 'DX de K1ABC:     14074.0  N0CALL       ';
  // just under the length that is read at all, and far over it
  for (const n of [900, 60_000]) for (const [what, line] of [
    ['spaces and no time', head + ' '.repeat(n)], ['spaces, then a word', `${head}${' '.repeat(n)}x`],
    ['tabs and spaces', head + '\t '.repeat(n / 2)], ['digits', head + '1'.repeat(n)], ['digits and a time', `${head}${'1'.repeat(n)} 1200Z`],
    ['times', `${head}${'1200Z '.repeat(n / 6)}x`], ['call letters', `DX de ${'A'.repeat(n)}`], ['frequency digits', `DX de K1ABC: ${'1'.repeat(n)}`],
  ] as const) for (const from of ['cluster', 'rbn'] as const) {
    const ms = Math.min(...[1, 2, 3].map(() => took(() => parseDxLine(line, from))));
    assert.ok(ms < 50, `${n} ${what} (${from}): ${ms.toFixed(0)} ms`);
  }
});

test('ordinary lines read as before, long gaps included', () => {
  const now = new Date('2025-06-14T18:30:00Z');
  const s = parseDxLine('DX de K1ABC:     14074.0  N0CALL       FT8   -10 dB  tnx                    1825Z DM79', 'cluster', now)!;
  assert.deepEqual([s.call, s.freq, s.comment, s.spotter, s.time], ['N0CALL', 14074, 'FT8 -10 dB tnx', 'K1ABC', '2025-06-14T18:25:00.000Z']);
  assert.equal(parseDxLine('DX de K1ABC:     14074.0  N0CALL                                      1825Z', 'cluster', now)!.comment, '');
  assert.equal(parseDxLine('DX de K1ABC:     14074.0  N0CALL       no time here', 'cluster', now), null);
});

test('one malformed POTA entry costs that entry, not the poll', () => {
  const good = { activator: 'N0CALL', frequency: '14074', mode: 'FT8', reference: 'US-0001', spotTime: '2025-06-14T18:25:00' };
  for (const bad of [null, 7, 'x', {}, { ...good, spotTime: 'yesterday' }, { ...good, activator: 5 }, { ...good, spotTime: 12 }, { ...good, comments: 5 }, { ...good, mode: 3 }, { ...good, spotter: [] }])
    assert.deepEqual(parsePotaSpots([bad, good]).map((s) => s.call).at(-1), 'N0CALL', JSON.stringify(bad));
});

/** A fake cluster and the running feed; `answer` is called for each spot line that reaches it. */
async function cluster(answer: (line: string, s: Socket) => void, fn: (spotMe: (freq: number) => Promise<{ status: number; body: { error?: string; result?: string } }>, got: string[], log: Log) => Promise<void>) {
  const got: string[] = [], open = new Set<Socket>();
  const node = createServer((s) => {
    open.add(s); s.on('error', () => {});
    s.write('login: ');
    let had = '';
    s.on('data', (d) => { had += d.toString('latin1'); for (let i; (i = had.indexOf('\r\n')) >= 0;) { const l = had.slice(0, i); had = had.slice(i + 2); if (/^DX /.test(l)) { got.push(l); answer(l, s); } else if (l) s.write('hello\r\n'); } });
  }).listen(0, '127.0.0.1');
  await new Promise((r) => node.once('listening', r));
  const env = { ...process.env };
  Object.assign(process.env, { W1GIV_DXCLUSTER: `127.0.0.1:${(node.address() as AddressInfo).port}`, W1GIV_POTA: '0', W1GIV_RBN: '0' });
  const cfg = { stations: parseStations('callsign: N0CALL\nstations:\n  - id: home\n    grid: DM79wa\n    upload: true\n') } as unknown as Config;
  const log = new Log(':memory:', cfg.stations); applySchemas(log);
  const stop = spots.start!(cfg, log) as () => void;
  const route = spots.routes!.find((r) => r.path === '/api/spots/self')!;
  const spotMe = async (freq: number) => {
    const out = await route.handle({ log, cfg, body: async () => ({ freq, mode: 'FT8' }), url: new URL('http://x/'), params: {} } as unknown as Parameters<typeof route.handle>[0]);
    return out instanceof Reply ? { status: out.status, body: out.body as { error?: string } } : { status: 200, body: out as { result?: string } };
  };
  try {
    for (let i = 0; i < 200 && !spotSources().cluster.connected; i++) await new Promise((r) => setTimeout(r, 25));
    await new Promise((r) => setTimeout(r, 200)); // the login after the prompt
    await fn(spotMe, got, log);
  } finally {
    stop(); for (const s of open) s.destroy(); node.close(); log.close();
    for (const k of ['W1GIV_DXCLUSTER', 'W1GIV_POTA', 'W1GIV_RBN']) if (env[k] === undefined) delete process.env[k]; else process.env[k] = env[k];
  }
}
const echo = (l: string, s: Socket) => s.write(`DX de N0CALL:    ${l.split(' ')[1]}  N0CALL       FT8 CQ DM79                 1825Z\r\n`);

test('Spot me: the second one within 15 minutes is refused with its reason, and nothing is sent', async () => {
  await cluster(echo, async (spotMe, got) => {
    assert.deepEqual((await spotMe(14_075_200)).body.result, 'echo');
    const again = await spotMe(14_075_200);
    assert.equal(again.status, 429);
    assert.match(again.body.error!, /already spotted on 20m: again in 15 min/);
    assert.equal(got.length, 1);
  });
});

test('Spot me: two presses at once send one spot', async () => {
  await cluster((l, s) => { setTimeout(() => echo(l, s), 300); }, async (spotMe, got) => {
    const r = await Promise.all([spotMe(14_075_200), spotMe(14_075_200)]);
    assert.deepEqual(r.map((x) => x.status).sort(), [200, 429]);
    assert.equal(got.length, 1);
  });
});

test('Spot me: a stranger\'s line with a word like "error" is not the cluster refusing', async () => {
  await cluster((l, s) => {
    s.write('DX de K1ABC:     14074.0  K2DEF        decode error                   1825Z\r\n');
    s.write('To ALL de K1ABC: cannot hear a thing today\r\n');
    setTimeout(() => echo(l, s), 100);
  }, async (spotMe) => { assert.equal((await spotMe(14_075_200)).body.result, 'echo'); });
});

test('Spot me: a refusal by the cluster is one, and the next try is allowed', async () => {
  await cluster((_l, s) => { s.write('Sorry, self spotting is not allowed\r\n'); }, async (spotMe, got) => {
    assert.equal((await spotMe(14_075_200)).body.result, 'refused');
    assert.equal((await spotMe(14_075_200)).body.result, 'refused');
    assert.equal(got.length, 2);
  });
});

test('a node that hangs up before the login leaves no way to write to it', async () => {
  let calls = 0;
  const node = createServer((s) => { calls++; s.on('error', () => {}); s.destroy(); }).listen(0, '127.0.0.1');
  await new Promise((r) => node.once('listening', r));
  process.env.W1GIV_DXCLUSTER = `127.0.0.1:${(node.address() as AddressInfo).port}`; process.env.W1GIV_POTA = '0';
  const cfg = { stations: parseStations('callsign: N0CALL\nstations:\n  - id: home\n    grid: DM79wa\n    upload: true\n') } as unknown as Config;
  const log = new Log(':memory:', cfg.stations); applySchemas(log);
  const stop = spots.start!(cfg, log) as () => void;
  try {
    await new Promise((r) => setTimeout(r, 5_600)); // past the 5 s after which it logs in without a prompt
    const route = spots.routes!.find((r) => r.path === '/api/spots/self')!;
    const out = await route.handle({ log, cfg, body: async () => ({ freq: 14_075_200, mode: 'FT8' }) } as unknown as Parameters<typeof route.handle>[0]);
    assert.ok(out instanceof Reply && out.status === 503, JSON.stringify(out));
    assert.ok(calls >= 1);
    assert.equal(log.getState('spots.self.20M') ?? null, null, 'the 15 minutes are not used up');
  } finally { stop(); node.close(); log.close(); delete process.env.W1GIV_DXCLUSTER; delete process.env.W1GIV_POTA; }
});
