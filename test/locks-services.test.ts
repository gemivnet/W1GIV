// The log services when their lock is taken over in the middle of a run: every request that changes something is checked,
// nothing is marked that was not sent, and the next run does the rest once. The fake is shared with the Rust tests.
import { copyFileSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Fake, SCENARIOS, marks, open, runSync, seed, serviceOf, type Quirk, type Scenario, type Store } from '../rust/crates/server/tests/support/lock-services.ts';

process.env.QRZ_FROM = '2025-01-01';
const theirs = () => JSON.stringify({ at: new Date().toISOString(), pid: 1, host: 'another-container', id: 'theirs', beat: new Date().toISOString() });
const dir = mkdtempSync(join(tmpdir(), 'w1giv-locks-svc-'));
process.on('exit', () => rmSync(dir, { recursive: true, force: true }));

let copies = 0;
function load(path: string, store: Store, quirk: Quirk = '') {
  const to = join(dir, `${++copies}.sqlite`);
  copyFileSync(path, to);
  const log = open(to), fake = new Fake();
  fake.store = structuredClone(store);
  fake.quirk = quirk;
  return { log, fake };
}
async function seeded(s: Scenario) {
  const path = join(dir, `seed-${s}-${++copies}.sqlite`);
  return { path, store: await seed(s, path) };
}
/** An abandoned import there (no file came) does nothing, so one may be asked for again. */
const counted = (atoms: string[]) => atoms.filter((a) => !a.startsWith('POST /imports ')).sort();

for (const scenario of SCENARIOS) {
  const service = serviceOf(scenario);
  test(`${scenario}: a run whose lock is taken over changes nothing more, wherever that happens`, async () => {
    const { path, store } = await seeded(scenario);
    const whole = load(path, store);
    const full = await runSync(service, whole.log, whole.fake);
    assert.ok(full.ok, full.error);
    const n = whole.fake.changes;
    assert.ok(n >= 1, 'the run changes something');
    const after = marks(whole.log.db);
    whole.log.close();

    for (let k = 0; k < n; k++) {
      const { log, fake } = load(path, store);
      // k = 0: taken the moment it is taken, before the first request; else as request k arrives
      if (k === 0) log.db.exec(`CREATE TRIGGER steal AFTER INSERT ON state WHEN NEW.k = 'lock.${service}' BEGIN UPDATE state SET v = '${theirs()}' WHERE k = NEW.k; END`);
      fake.onChange = (i) => { if (i === k) log.setState(`lock.${service}`, theirs()); };
      const r = await runSync(service, log, fake);
      assert.equal(fake.changes, k, `taken over at request ${k} of ${n}`);
      assert.match(r.error ?? '', /lost its lock/, `at ${k}`);
      assert.match(log.getState(`lock.${service}`) ?? '', /theirs/, 'their lock stays');
      log.db.exec(`DROP TRIGGER IF EXISTS steal; DELETE FROM state WHERE k = 'lock.${service}'`);
      const before = fake.atoms;
      fake.atoms = []; fake.onChange = () => {};
      const next = await runSync(service, log, fake);
      assert.ok(next.ok, next.error);
      // all of it, and nothing twice: a QSO marked without being sent would be missing, one sent and not marked doubled
      assert.deepEqual(counted([...before, ...fake.atoms]), counted(whole.fake.atoms), `after ${k} of ${n}`);
      if (scenario !== 'wrl-file') assert.equal(marks(log.db), after, `marks after ${k} of ${n}`);
      log.close();
    }
  });
}

/** An ordinary run, then one more: everything was marked, so the second has nothing to change. */
async function settles(scenario: Scenario, quirk: Quirk, change: (log: ReturnType<typeof load>['log'], fake: Fake) => void = () => {}) {
  const { path, store } = await seeded(scenario);
  const { log, fake } = load(path, store, quirk);
  change(log, fake);
  const service = serviceOf(scenario);
  const r = await runSync(service, log, fake);
  assert.ok(r.ok, r.error);
  const first = [...fake.atoms];
  fake.atoms = [];
  const again = await runSync(service, log, fake);
  assert.ok(again.ok, again.error);
  assert.deepEqual(fake.atoms, [], 'nothing left to send');
  log.close();
  return first;
}

test('a row handled in two steps is still marked: HamQTH answers the change with 409, or 404 and then 409', async () => {
  const a = await settles('hamqth', 'hamqth-put-409');
  assert.ok(a.some((x) => x.startsWith('DELETE')) && a.filter((x) => x.startsWith('POST')).length > 3, a.join('\n'));
  const b = await settles('hamqth', 'hamqth-put-404');
  assert.equal(b.filter((x) => x.startsWith('PUT')).length, 4, 'two edits, each put, posted and put again');
});

test('a QSO moved to another World Radio League logbook is marked again', async () => {
  const sent = await settles('wrl', '', (log) => { log.db.exec("UPDATE qsos SET station = 'alt' WHERE id = (SELECT MAX(id) FROM qsos WHERE station = 'home' AND id <= 6)"); });
  assert.ok(sent.some((x) => x.startsWith('DELETE /contacts/')), sent.join('\n'));
});

test('a World Radio League logbook deleted there: its rows are deleted here and inserted again', async () => {
  const sent = await settles('wrl', '', (_log, fake) => { fake.store.books = []; fake.store.contacts = []; });
  assert.ok(sent.filter((x) => x.startsWith('POST /contacts ')).length >= 6, sent.join('\n'));
});

test('a Club Log QSO sent again that keeps its id is marked', async () => {
  await settles('clublog', 'clublog-same-id');
});
