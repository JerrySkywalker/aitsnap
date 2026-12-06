// SPDX-License-Identifier: Apache-2.0

import assert from 'node:assert/strict';
import test from 'node:test';
import { installAppearance } from '../src/appearance.ts';

function windowFixture({ dark = false, stored, unavailable = false } = {}) {
  const key = 'aitsnap-modern:appearance:v1';
  const values = stored ?? new Map();
  const system = new EventTarget();
  system.matches = dark;
  const browser = new EventTarget();
  browser.matchMedia = query => {
    assert.equal(query, '(prefers-color-scheme: dark)');
    return system;
  };
  Object.defineProperty(browser, 'localStorage', {
    get() {
      if (unavailable) throw new Error('storage disabled');
      return {
        getItem: name => values.get(name) ?? null,
        setItem: (name, value) => values.set(name, value),
        removeItem: name => values.delete(name),
      };
    },
  });

  const root = { dataset: {} };
  const appearance = installAppearance(browser, root);
  return {
    appearance,
    root,
    values,
    key,
    useSystem(darkMode) {
      system.matches = darkMode;
      system.dispatchEvent(new Event('change'));
    },
    notifyStorage(changedKey = key) {
      browser.dispatchEvent(Object.assign(new Event('storage'), { key: changedKey }));
    },
  };
}

test('fresh, invalid and inaccessible preferences follow the live system', () => {
  for (const config of [{}, { dark: true }, { unavailable: true }]) {
    const ui = windowFixture(config);
    assert.equal(ui.appearance.getSnapshot(), 'system');
    assert.equal(ui.root.dataset.theme, config.dark ? 'dark' : 'light');
    ui.useSystem(!config.dark);
    assert.equal(ui.root.dataset.theme, config.dark ? 'light' : 'dark');
  }
  const invalid = windowFixture({ stored: new Map([['aitsnap-modern:appearance:v1', 'sepia']]) });
  assert.equal(invalid.appearance.getSnapshot(), 'system');
  assert.equal(invalid.root.dataset.theme, 'light');
});

test('an explicit choice survives restart and overrides system until reset', () => {
  const first = windowFixture();
  first.appearance.select('dark');
  const restarted = windowFixture({ stored: first.values });
  assert.equal(restarted.root.dataset.theme, 'dark');

  first.appearance.select('light');
  restarted.notifyStorage();
  assert.equal(restarted.appearance.getSnapshot(), 'light');
  restarted.useSystem(true);
  assert.equal(restarted.root.dataset.theme, 'light');

  const output = windowFixture({ dark: true, stored: first.values });
  assert.equal(output.root.dataset.theme, 'light');
  first.appearance.select('system');
  output.notifyStorage();
  assert.equal(output.appearance.getSnapshot(), 'system');
  assert.equal(output.root.dataset.theme, 'dark');
  assert.equal(first.values.has(first.key), false);
});

test('a failed write leaves the active and saved choice unchanged', () => {
  const ui = windowFixture({ unavailable: true, dark: true });
  assert.throws(() => ui.appearance.select('light'), /storage disabled/);
  assert.equal(ui.appearance.getSnapshot(), 'system');
  assert.equal(ui.root.dataset.theme, 'dark');
});
