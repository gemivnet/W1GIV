// The docs site's analytics loads only on the live host, never with Global Privacy Control, never after Turn off.
import { strict as assert } from 'node:assert';
import { test } from 'node:test';
// @ts-expect-error plain browser JavaScript, no types
import { allowed, GA_ID, HOST, KEY } from '../docs/assets/javascripts/analytics.js';

test('docs analytics: only on w1giv.com, never with GPC or after Turn off', () => {
  assert.equal(HOST, 'w1giv.com');
  assert.equal(KEY, 'w1giv-analytics');
  assert.match(GA_ID, /^G-[A-Z0-9]+$/);
  assert.equal(allowed({ hostname: 'w1giv.com', gpc: undefined, stored: null }), true);
  assert.equal(allowed({ hostname: 'w1giv.com', gpc: true, stored: null }), false);
  assert.equal(allowed({ hostname: 'w1giv.com', gpc: false, stored: 'off' }), false);
  assert.equal(allowed({ hostname: 'gemivnet.github.io', gpc: false, stored: null }), false);
  assert.equal(allowed({ hostname: 'localhost', gpc: false, stored: null }), false);
  assert.equal(allowed({ hostname: 'www.w1giv.com', gpc: false, stored: null }), false);
});
