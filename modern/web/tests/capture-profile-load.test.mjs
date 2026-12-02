// SPDX-License-Identifier: Apache-2.0

import assert from 'node:assert/strict';
import test from 'node:test';
import { createProfileLoadOrder, manualProfileLoad, resolveProfileLoad } from '../src/captureProfileLoad.ts';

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

test('a late open cannot replace a later cue or its untouched draft', async () => {
  const order = createProfileLoadOrder();
  const pendingA = Promise.withResolvers();
  const draft = { selected:'A', regions:['existing'], route:'save_and_copy' };
  const old = order.load(() => pendingA.promise, result => Object.assign(draft, result));

  order.supersede();
  draft.selected = 'B';
  pendingA.resolve({ selected:'A', regions:['from A'], route:'copy' });
  await old;

  assert.deepEqual(draft, { selected:'B', regions:['existing'], route:'save_and_copy' });
});

test('an explicitly newer load wins even when the older open finishes last', async () => {
  const order = createProfileLoadOrder();
  const pendingA = Promise.withResolvers();
  const pendingB = Promise.withResolvers();
  const committed = [];
  const old = order.load(() => pendingA.promise, value => committed.push(value));
  const latest = order.load(() => pendingB.promise, value => committed.push(value));

  pendingB.resolve('B');
  await latest;
  pendingA.resolve('A');
  await old;

  assert.deepEqual(committed, ['B']);
});

test('only the current load can report an open failure', async () => {
  const order = createProfileLoadOrder();
  const pendingA = Promise.withResolvers();
  const old = order.load(() => pendingA.promise, () => assert.fail('unexpected old commit'));
  order.supersede();
  pendingA.reject(new Error('stale load failed'));
  await old;

  await assert.rejects(order.load(async () => { throw new Error('current load failed'); },
    () => assert.fail('unexpected failed commit')), /current load failed/);
});
