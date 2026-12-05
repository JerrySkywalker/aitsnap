// SPDX-License-Identifier: Apache-2.0

import assert from 'node:assert/strict';
import test from 'node:test';
import { settleScenePublication } from '../src/sceneOutputPublication.ts';

for (const accepted of [true, false]) {
  test('late update ' + (accepted ? 'success' : 'rejection') + ' preserves the reopened viewer', async () => {
    const issued = { session: { epoch: 1 }, published: 'previously rendered' };
    let active = issued;
    const delayed = Promise.withResolvers();
    const completion = delayed.promise.then(result => {
      active = settleScenePublication(active, issued, 'old pending frame', result);
    });
    const reopened = { session: { epoch: 2 }, published: 'new explicit frame' };
    active = reopened;
    delayed.resolve(accepted);
    await completion;
    assert.equal(active, reopened);
    assert.equal(active.published, 'new explicit frame');
  });
}

test('current viewer update advances content or closes the session', () => {
  const output = { session: { epoch: 7 }, published: 'first' };
  const current = settleScenePublication(output, output, 'updated', true);
  assert.equal(current.session, output.session);
  assert.equal(current.published, 'updated');
  assert.equal(settleScenePublication(current, current, 'updated', false), null);
});
