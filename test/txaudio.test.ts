// Automatic FT8 drive: the steps the server answers the desktop helper with.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { audioStep } from '../src/features/txaudio.js';

test('tx audio: far over ALC steps hard, just over gently, clean is left alone', () => {
  assert.equal(audioStep(0.8, 0.77, 24, 25), 0.56);
  assert.equal(audioStep(0.5, 0.4, 24, 25), 0.43);
  assert.equal(audioStep(0.5, 0.2, 24, 25), null);
  assert.equal(audioStep(0.5, 0.25, 10, 25), null, 'short of power but ALC in the window: leave it');
  assert.equal(audioStep(0.5, null, 24, 25), null, 'no ALC reading, no change');
  assert.equal(audioStep(0.06, 0.9, 24, 25), 0.05, 'never below the floor');
  assert.equal(audioStep(0.05, 0.9, 24, 25), null);
});

test('tx audio: up only with no ALC and the output well short of the power set', () => {
  assert.equal(audioStep(0.3, 0.0, 10, 25), 0.32);
  assert.equal(audioStep(0.3, 0.0, 22, 25), null, 'close enough');
  assert.equal(audioStep(0.3, 0.11, 6, 14.5), 0.32, 'a little ALC but half the power: up');
  assert.equal(audioStep(0.3, 0.2, 10, 25), null, 'ALC in the window: leave it');
  assert.equal(audioStep(1, 0, 10, 25), null);
  assert.equal(audioStep(0.3, 0, 10, null), null, 'power set unknown');
});

test('txaudio: 0 W out (no load, tuner on another band) never drives the audio up', () => {
  assert.equal(audioStep(0.44, 0.0, 0, 29.8), null);
  assert.equal(audioStep(0.44, 0.13, 0, 29.8), null);
});
