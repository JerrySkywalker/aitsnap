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
  const old = order.load(
    () => pendingA.promise, result => Object.assign(draft, result), error => assert.fail(error),
  );

  order.applyCue(order.cue('B'), selected => { draft.selected = selected; });
  pendingA.resolve({ selected:'A', regions:['from A'], route:'copy' });
  await old;

  assert.deepEqual(draft, { selected:'B', regions:['existing'], route:'save_and_copy' });
});

test('delayed cue delivery cannot replace a newer manual selection or its loaded draft', async () => {
  const order = createProfileLoadOrder();
  const draft = { selected:'A', regions:['original'], route:'save' };
  const select = selected => { draft.selected = selected; };
  const queuedB = order.cue('B');

  order.select('C', select);
  order.applyCue(queuedB, select);
  assert.deepEqual(draft, { selected:'C', regions:['original'], route:'save' });

  await order.load(async () => ({ selected:'C', regions:['from C'] }),
    saved => Object.assign(draft, saved), error => assert.fail(error));
  order.applyCue(queuedB, select);
  assert.deepEqual(draft, { selected:'C', regions:['from C'], route:'save' });
});

test('a later load and a later migration cue also supersede previously queued cues', async () => {
  const order = createProfileLoadOrder();
  const selections = [];
  const select = id => selections.push(id);
  const queuedB = order.cue('B');
  const loadingC = Promise.withResolvers();
  const pending = order.load(() => loadingC.promise, select, error => assert.fail(error));

  order.applyCue(queuedB, select);
  assert.deepEqual(selections, []);
  loadingC.resolve('C');
  await pending;
  const queuedD = order.cue('D');
  const queuedE = order.cue('E');
  order.applyCue(queuedE, select);
  order.applyCue(queuedD, select);
  assert.deepEqual(selections, ['C', 'E']);
});

test('an explicitly newer load wins even when the older open finishes last', async () => {
  const order = createProfileLoadOrder();
  const pendingA = Promise.withResolvers();
  const pendingB = Promise.withResolvers();
  const committed = [];
  const report = error => assert.fail(error);
  const old = order.load(() => pendingA.promise, value => committed.push(value), report);
  const latest = order.load(() => pendingB.promise, value => committed.push(value), report);

  pendingB.resolve('B');
  await latest;
  pendingA.resolve('A');
  await old;

  assert.deepEqual(committed, ['B']);
});

test('a load cannot report its rejection after a newer selector action', async () => {
  const order = createProfileLoadOrder();
  const pendingA = Promise.withResolvers();
  const messages = [];
  const report = error => messages.push(error.message);
  const old = order.load(() => pendingA.promise, () => assert.fail('unexpected commit'), report);

  order.select('B', () => {});
  pendingA.reject(new Error('stale load failed'));
  await old;
  assert.deepEqual(messages, []);
});

test('a current failure is presented before yielding to a later selector action', async () => {
  const order = createProfileLoadOrder();
  const pendingA = Promise.withResolvers();
  const events = [];
  const pending = order.load(() => pendingA.promise, () => assert.fail('unexpected commit'),
    error => events.push(error.message));

  pendingA.reject(new Error('current load failed'));
  queueMicrotask(() => order.select('B', id => events.push(id)));
  await pending;
  assert.deepEqual(events, ['current load failed', 'B']);
});
