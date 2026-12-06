// SPDX-License-Identifier: Apache-2.0

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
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

test('legacy Word layout consent is registered and exposed only to the local workbench', () => {
  const tauri = new URL('../../src-tauri/', import.meta.url);
  const read = path => readFileSync(new URL(path, tauri), 'utf8');
  const command = 'review_legacy_report_layout';
  const allowlist = read('permissions/app.toml');
  assert.match(allowlist, /^identifier = "snap-local-commands"\r?$/m);
  const allowedCommands = allowlist.match(/commands\.allow = \[([^\]]*)\]/)?.[1];
  assert.ok(allowedCommands?.includes(JSON.stringify(command)));
  assert.match(read('src/main.rs'), /\blegacy_settings::review_legacy_report_layout,/);
  assert.doesNotMatch(read('permissions/preview-output.toml'), /\breview_legacy_report_layout\b/);

  const home = JSON.parse(read('capabilities/main.json'));
  assert.deepEqual(home.windows, ['main']);
  assert.equal(home.local, true);
  assert.equal(home.remote, undefined);
  assert.ok(home.permissions.includes('snap-local-commands'));
  for (const viewer of ['scene-output', 'region-output']) {
    assert.ok(!JSON.parse(read('capabilities/' + viewer + '.json')).permissions.includes('snap-local-commands'));
  }
});
