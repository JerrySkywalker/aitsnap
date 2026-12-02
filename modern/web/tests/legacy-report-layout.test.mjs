// SPDX-License-Identifier: Apache-2.0

import assert from 'node:assert/strict';
import test from 'node:test';
import { createReportLayoutDraft } from '../src/reportLayoutDraft.ts';

test('explicit approval replaces only the reviewed report layout', () => {
  const layout = createReportLayoutDraft();
  const report = {layout: 'inline', mode: 'create', heading: 'Existing title', items: ['existing-image']};
  const publish = value => { report.layout = value; };
  const review = layout.beginReview('table', publish);
  assert.equal(review.current, 'inline');
  assert.ok(review.accept('table'));
  assert.deepEqual(report, {layout: 'table', mode: 'create', heading: 'Existing title', items: ['existing-image']});
  assert.equal(review.accept('table'), false);
  const other = layout.beginReview('inline', publish);
  assert.equal(other.current, 'table');
  assert.ok(other.accept('inline'));
  assert.equal(report.layout, 'inline');
});

test('native No or an approval for the wrong archive value leaves the draft untouched', () => {
  const layout = createReportLayoutDraft();
  const publish = () => assert.fail('An unapproved layout reached the report pane');
  assert.equal(layout.beginReview('table', publish).accept(null), false);
  assert.equal(layout.beginReview('table', publish).accept('inline'), false);
  assert.equal(layout.beginReview('table', publish).current, 'inline');
});

test('manual layout edits, including away and back, supersede open consent', () => {
  const layout = createReportLayoutDraft();
  const changes = [];
  const publish = value => changes.push(value);
  const pending = layout.beginReview('table', publish);
  layout.replace('table', publish);
  layout.replace('inline', publish);
  assert.equal(pending.accept('table'), false);
  assert.deepEqual(changes, ['table', 'inline']);
});

test('another review or a separate queue submission supersedes open consent', () => {
  const layout = createReportLayoutDraft();
  const publish = () => assert.fail('An obsolete layout reached the report pane');
  const old = layout.beginReview('table', publish);
  const newer = layout.beginReview('table', publish);
  assert.equal(old.accept('table'), false);
  layout.invalidate();
  assert.equal(newer.accept('table'), false);
});
