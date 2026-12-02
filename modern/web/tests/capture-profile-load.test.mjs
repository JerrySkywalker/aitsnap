// SPDX-License-Identifier: Apache-2.0

import assert from 'node:assert/strict';
import test from 'node:test';
import { manualProfileLoad, resolveProfileLoad } from '../src/captureProfileLoad.ts';

const cue = 'legacy-' + 'a'.repeat(64);

test('manual load of the cued legacy revision requires its exact current layout', () => {
  const intent = manualProfileLoad(cue, cue);
  assert.equal(intent.kind, 'legacyDraft');
  assert.equal(resolveProfileLoad(intent, 7, 7, false), null);
  assert.equal(resolveProfileLoad(intent, 7, 8, true), null);
  assert.deepEqual(resolveProfileLoad(intent, 8, 8, true), {confirmedLayout:8, output:null});
});

test('manual selection preserves the current route and existing ordinary profile review', () => {
  const intent = manualProfileLoad('b'.repeat(64), cue);
  assert.equal(intent.kind, 'manual');
  assert.deepEqual(resolveProfileLoad(intent, 8, 8, false), {confirmedLayout:null, output:null});
  assert.deepEqual(resolveProfileLoad(intent, 8, 8, true), {confirmedLayout:8, output:null});
  assert.equal(manualProfileLoad(cue).kind, 'manual');
});

test('only an existing control selection carries an explicit output override', () => {
  for (const output of ['save', 'copy', 'save_and_copy', null]) {
    const intent = {kind:'control',output};
    assert.deepEqual(resolveProfileLoad(intent, 8, 8, true), {confirmedLayout:8, output});
  }
});
