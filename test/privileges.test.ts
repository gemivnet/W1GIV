// US data privileges by license class (src/privileges.ts), against 47 CFR 97.301 and 97.305(c).
import { strict as assert } from 'node:assert';
import { test } from 'node:test';
import { checkPrivileges, parseLicenseClass } from '../src/privileges.js';

const ft8 = (mhz: number, df = 1500) => { const lo = Math.round(mhz * 1e6) + df; return [lo, lo + 50] as const; };

test('privileges: the usual FT8 frequencies by class', () => {
  const hf = [1.84, 3.573, 7.074, 10.136, 14.074, 18.1, 21.074, 24.915];
  for (const f of hf) {
    assert.equal(checkPrivileges('extra', ...ft8(f)), null, `extra ${f}`);
    assert.equal(checkPrivileges('general', ...ft8(f)), null, `general ${f}`);
    assert.equal(checkPrivileges('advanced', ...ft8(f)), null, `advanced ${f}`);
    assert.match(checkPrivileges('technician', ...ft8(f))!, /Technician may send data only on 28\.0 to 28\.3 MHz/, `tech ${f}`);
  }
  for (const c of ['technician', 'general', 'extra'] as const) {
    assert.equal(checkPrivileges(c, ...ft8(28.074)), null, `${c} 10 m`);
    assert.equal(checkPrivileges(c, ...ft8(50.313)), null, `${c} 6 m`);
    assert.equal(checkPrivileges(c, ...ft8(144.174)), null, `${c} 2 m`);
  }
});

test('privileges: the Extra-only edges and the segment ends', () => {
  assert.equal(checkPrivileges('extra', ...ft8(14.0, 500)), null);
  assert.match(checkPrivileges('general', ...ft8(14.0, 500))!, /Amateur Extra only/);
  assert.match(checkPrivileges('general', ...ft8(7.0, 1000))!, /Amateur Extra only/);
  assert.match(checkPrivileges('extra', ...ft8(14.15, 0))!, /outside the data segments/, '14.150 and up is phone');
  assert.match(checkPrivileges('general', ...ft8(28.3, 500))!, /outside/, '28.3 and up is phone');
  assert.match(checkPrivileges('technician', ...ft8(5.357))!, /Technician/, 'no 60 m for a Technician');
  assert.equal(checkPrivileges('general', ...ft8(5.357)), null, '60 m for General (detail in rules60)');
  assert.equal(checkPrivileges('technician', ...ft8(1296.1)), null, 'Tech has all of 23 cm under 97.301(a)');
  assert.match(checkPrivileges('technician', ...ft8(1300.5))!, /Technician/, 'above the band');
});

test('privileges: not set or not a US license checks nothing', () => {
  assert.equal(checkPrivileges(null, ...ft8(14.0, 0)), null);
  assert.equal(checkPrivileges('other', ...ft8(3.0)), null);
  assert.equal(parseLicenseClass(' Extra '), 'extra');
  assert.equal(parseLicenseClass('novice'), null);
});

test('privileges: image (SSTV) segments by class', async () => {
  const { checkImagePrivileges } = await import('../src/privileges.js');
  // an SSTV signal in USB: 1100 to 2300 Hz above the dial
  const sstv = (mhz: number) => { const d = Math.round(mhz * 1e6); return [d + 1000, d + 2400] as const; };
  for (const f of [3.845, 14.23, 21.34, 28.68]) assert.equal(checkImagePrivileges('general', ...sstv(f)), null, `general ${f}`);
  assert.equal(checkImagePrivileges('extra', ...sstv(7.171)), null, 'extra 7.171');
  assert.equal(checkImagePrivileges('advanced', ...sstv(7.171)), null, 'advanced 7.171');
  assert.match(checkImagePrivileges('general', ...sstv(7.171))!, /not open to US General/, 'general image starts at 7.175');
  assert.match(checkImagePrivileges('general', ...sstv(14.2))!, /not open to US General/);
  assert.equal(checkImagePrivileges('advanced', ...sstv(14.2)), null);
  assert.match(checkImagePrivileges('extra', ...sstv(14.074))!, /outside the phone and image segments/, 'FT8 frequency is data only');
  assert.match(checkImagePrivileges('extra', ...sstv(10.136))!, /outside/, 'no image on 30 m');
  assert.match(checkImagePrivileges('extra', ...sstv(7.08))!, /outside/, '7.075 to 7.100 only far west or south');
  assert.match(checkImagePrivileges('technician', ...sstv(28.68))!, /Technician may send image \(SSTV\) only from 50\.1 MHz/);
  for (const c of ['technician', 'general', 'extra'] as const) {
    assert.equal(checkImagePrivileges(c, ...sstv(50.68)), null, `${c} 6 m`);
    assert.equal(checkImagePrivileges(c, 145.8e6 - 8000, 145.8e6 + 8000), null, `${c} 2 m FM`);
    assert.match(checkImagePrivileges(c, ...sstv(50.05))!, /outside/, `${c} 6 m CW segment`);
  }
  assert.equal(checkImagePrivileges(null, ...sstv(14.074)), null, 'no class set: not checked');
  assert.equal(checkImagePrivileges('other', ...sstv(14.074)), null);
});
