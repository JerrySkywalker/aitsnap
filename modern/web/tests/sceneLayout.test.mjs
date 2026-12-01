// SPDX-License-Identifier: Apache-2.0
import assert from 'node:assert/strict';
import test from 'node:test';
import {
  defaultLayerOptions, fitLayer, groupSelection, isLayerLocked,
  placeSelection, record, redo, resizeLayer, toggleSelection, undo, units,
} from '../src/sceneLayout.ts';

const layer = (x, y, width = 3, height = 4, extra = {}) => ({
  assetId: String(x), x, y, width, height,
  options: {...defaultLayerOptions, ...extra},
});

test('groups expand selection and move together while preserving each source', () => {
  const original = [layer(-2, 7), layer(3, 3), layer(20, 40)];
  const grouped = groupSelection(original, [0, 1], true);
  assert.equal(grouped[0].options.groupId, grouped[1].options.groupId);
  assert.deepEqual(toggleSelection(grouped, [], 1), [0, 1]);
  assert.deepEqual(toggleSelection(grouped, [0, 1], 0), []);
  assert.equal(units(grouped, [0, 1, 2]).length, 2);
  const moved = resizeLayer(grouped, 0, {x: -8, y: 10, width: 3, height: 4});
  assert.deepEqual(moved.map(item => [item.x, item.y]), [[-8, 10], [-3, 6], [20, 40]]);
  assert.deepEqual(moved.map(item => item.assetId), original.map(item => item.assetId));
  assert.equal(groupSelection(moved, [1], false)[0].options.groupId, undefined);
  const locked = [grouped[0], {...grouped[1], options: {...grouped[1].options, locked: true}}, grouped[2]];
  assert.equal(isLayerLocked(locked, 0), true);
  assert.equal(groupSelection(locked, [0, 2], true), locked);
  assert.equal(placeSelection(locked, [0, 2], 'left'), locked);
});

test('aligns and distributes bounding boxes in each axis', () => {
  const layers = [layer(-10, -5, 3, 2), layer(8, 8, 5, 6), layer(30, 25, 2, 3)];
  assert.deepEqual(placeSelection(layers, [0, 1, 2], 'spreadX').map(item => item.x), [-10, 9, 30]);
  assert.deepEqual(placeSelection(layers, [0, 1, 2], 'spreadY').map(item => item.y), [-5, 8, 25]);
  assert.deepEqual(placeSelection(layers, [0, 1, 2], 'bottom').map(item => item.y), [26, 22, 25]);
  assert.equal(placeSelection(layers, [0, 1], 'spreadX'), layers);
  assert.equal(resizeLayer(layers, 0, {x: 2147483648, y: 0, width: 3, height: 4}), layers);
});

test('fit maintains aspect and history restores the prior exact snapshot', () => {
  const scene = {width: 20, height: 18, layers: [layer(0, 0, 20, 18)]};
  const fitted = {...scene, layers: fitLayer(scene.layers, 0, scene)};
  assert.equal(fitted.layers[0].options.preserveAspect, true);
  const first = {current: scene, past: [], future: []};
  const latest = record(first, fitted);
  const previous = undo(latest);
  assert.equal(previous.current, scene);
  assert.equal(redo(previous).current, fitted);
  const colored = {...scene, background: [90, 12, 45, 255]};
  assert.deepEqual(record(previous, colored).future, []);
  assert.equal(record(latest, fitted), latest);
});
