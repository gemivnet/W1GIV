// The request guard (no login, so changes need the app's own header and a same-site origin), the exact JSON check,
// and the WSJT-X sender allowlist.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { guard, isJson, internalKickAllowed } from '../src/server.ts';
import { allowed, parseMessage, Reader } from '../src/features/wsjtx.ts';

const req = (method: string, headers: Record<string, string> = {}) => ({ method, headers: { host: 'w1giv.example', ...headers } });

test('guard: reads pass, a change needs X-W1GIV and no foreign origin', () => {
  assert.equal(guard(req('GET')), null);
  assert.equal(guard(req('POST'))?.status, 403, 'no header: a form post or text/plain fetch');
  assert.equal(guard(req('POST', { 'x-w1giv': '1' })), null);
  assert.equal(guard(req('POST', { 'x-w1giv': '1', origin: 'https://w1giv.example' })), null);
  assert.equal(guard(req('POST', { 'x-w1giv': '1', origin: 'https://evil.example' }))?.status, 403);
  assert.equal(guard(req('POST', { 'x-w1giv': '1', origin: 'null' }))?.status, 403);
  assert.equal(guard(req('DELETE', { 'x-w1giv': '1', 'sec-fetch-site': 'cross-site' }))?.status, 403);
  const saved = process.env.W1GIV_HOSTS;
  process.env.W1GIV_HOSTS = 'w1giv.example';
  try {
    assert.equal(guard(req('GET')), null);
    assert.equal(guard({ method: 'GET', headers: { host: 'rebound.evil' } })?.status, 421);
    assert.equal(guard({ method: 'GET', headers: { host: '172.17.0.1:5029' } }), null);
  } finally { if (saved === undefined) delete process.env.W1GIV_HOSTS; else process.env.W1GIV_HOSTS = saved; }
  assert.equal(isJson('application/json; charset=utf-8'), true);
  assert.equal(isJson('text/plain; x=json'), false);
});

test('wsjtx: sender allowlist with exclusions', () => {
  assert.equal(allowed('10.1.2.7', '10.1.2.0/24,!10.1.2.3'), true);
  assert.equal(allowed('10.1.2.3', '10.1.2.0/24,!10.1.2.3'), false);
  assert.equal(allowed('10.1.3.7', '10.1.2.0/24'), false);
  assert.equal(allowed('::ffff:192.168.1.9'), true, 'default: private ranges');
  assert.equal(allowed('8.8.8.8'), false);
  assert.equal(allowed('100.64.0.5'), false, 'CGNAT / tailnet is not private by default');
});

test('wsjtx: Fox/Hound, numbered CQ, R plus grid, hashed own call; QDateTime', () => {
  assert.deepEqual(parseMessage('K1ABC RR73; W9XX <KH1/KH7Z> -12', 'W9XX'), { cq: false, call: 'KH1/KH7Z', grid: null, toMe: true });
  assert.equal(parseMessage('CQ 290 K1ABC FN42', '').call, 'K1ABC');
  assert.equal(parseMessage('CQ E K1ABC FN42', '').call, 'K1ABC');
  assert.equal(parseMessage('W9XX K1ABC R FN42', 'W9XX').grid, 'FN42');
  assert.equal(parseMessage('<W9XX> K1ABC -10', 'W9XX').toMe, true);
  // 2026-12-08 is Julian Day 2461383; 12:34 UTC
  const b = Buffer.alloc(13); b.writeBigInt64BE(2461383n, 0); b.writeUInt32BE((12 * 60 + 34) * 60_000, 8); b.writeUInt8(1, 12);
  assert.equal(new Reader(b).dateTime(), '2026-12-08T12:34:00.000Z');
});

test('internal kick-uploads: loopback and the shared token only, refused without a token set', () => {
  assert.equal(internalKickAllowed('127.0.0.1', 'tok', 'tok'), true);
  assert.equal(internalKickAllowed('::1', 'tok', 'tok'), true);
  assert.equal(internalKickAllowed('::ffff:127.0.0.1', 'tok', 'tok'), true);
  assert.equal(internalKickAllowed('127.0.0.1', 'tok', undefined), false, 'env unset');
  assert.equal(internalKickAllowed('127.0.0.1', '', ''), false, 'empty token');
  assert.equal(internalKickAllowed('127.0.0.1', 'bad', 'tok'), false);
  assert.equal(internalKickAllowed('127.0.0.1', undefined, 'tok'), false);
  assert.equal(internalKickAllowed('192.0.2.5', 'tok', 'tok'), false, 'not loopback');
  assert.equal(internalKickAllowed(undefined, 'tok', 'tok'), false);
});

test('internalKickAllowed: a header of the same length in characters but not in bytes is refused, not an error', () => {
  assert.equal(internalKickAllowed('127.0.0.1', 'é'.repeat(4), 'abcd'), false);
});
