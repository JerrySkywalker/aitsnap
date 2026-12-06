// SPDX-License-Identifier: Apache-2.0

import assert from 'node:assert/strict';
import test from 'node:test';
import { stageLegacyShortcuts } from '../src/legacyShortcutDraft.ts';

test('legacy key groups enter a disabled draft and have no clipboard or capture authority', () => {
  const original = {
    save:{profileId:'archive-revision',primary:'old',alternate:'old alt',enabled:true,captureOnPress:true},
    copy:{profileId:'unrelated',primary:'Ctrl+C',alternate:'',enabled:true,captureOnPress:true,copyIndex:0},
    saveAndCopy:{profileId:'',primary:'',alternate:'',enabled:false},
  };
  const draft = stageLegacyShortcuts(original, [
    {route:'save',primary:'Shift+F9',alternate:null,wasEnabled:true},
    {route:'save_and_copy',primary:null,alternate:'Ctrl+F8',wasEnabled:true},
  ]);
  assert.deepEqual(draft.save, {
    profileId:'archive-revision',primary:'Shift+F9',alternate:'',enabled:false,captureOnPress:false,copyIndex:null,
  });
  assert.deepEqual(draft.saveAndCopy, {
    profileId:'',primary:'',alternate:'Ctrl+F8',enabled:false,captureOnPress:false,copyIndex:null,
  });
  assert.equal(draft.copy, original.copy);
  assert.equal(original.save.enabled, true);
});
