// W1GIV_RUST_OWNS unit radio: the Rust server runs the radios, so this one reaches none. The "radio" here is a
// listener on 127.0.0.1 that counts who connects.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createServer, type AddressInfo } from 'node:net';
import { Log } from '../src/db.ts';
import { RigctldClient } from '../src/features/rigs/rigctld.ts';
import { acquireRig } from '../src/features/rigs/index.ts';
import { ownedUnits, rustOwns } from '../src/owns.ts';

async function listener() {
  let connections = 0;
  const server = createServer((s) => { connections++; s.on('data', () => s.write('get_ptt:\nPTT: 0\nRPRT 0\n')); }).listen(0, '127.0.0.1');
  await new Promise((r) => server.once('listening', r));
  return { port: (server.address() as AddressInfo).port, connections: () => connections, close: () => server.close() };
}

test('radio is a unit', () => {
  assert.deepEqual(ownedUnits({ W1GIV_RUST_OWNS: 'sync,radio' }), ['radio', 'sync']);
  assert.equal(rustOwns('radio', {}), false);
});

test('with the radios left to the Rust server, no connection is opened to a rigctld and no rig is leased', async () => {
  const rig = await listener();
  const saved = process.env.W1GIV_RUST_OWNS;
  const log = new Log(':memory:');
  const client = new RigctldClient('127.0.0.1', rig.port, 500);
  try {
    process.env.W1GIV_RUST_OWNS = 'radio';
    await assert.rejects(client.command('t'), /the Rust server runs the radio/);
    await assert.rejects(client.command('T 1'), /the Rust server runs the radio/);
    assert.throws(() => acquireRig(log, 1, 'the scanner'), /the Rust server/);
    assert.equal(rig.connections(), 0);
    delete process.env.W1GIV_RUST_OWNS;
    await client.command('t');
    assert.equal(rig.connections(), 1);
  } finally {
    client.close();
    rig.close();
    if (saved === undefined) delete process.env.W1GIV_RUST_OWNS; else process.env.W1GIV_RUST_OWNS = saved;
  }
});
