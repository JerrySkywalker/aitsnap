// SPDX-License-Identifier: Apache-2.0

export type ThemePreference = 'system' | 'light' | 'dark';
type Theme = Exclude<ThemePreference, 'system'>;

const preferenceKey = 'aitsnap-modern:appearance:v1';

export function themePreference(value: string | null): ThemePreference {
  return value === 'light' || value === 'dark' ? value : 'system';
}

export function installAppearance(browser: Window, root: HTMLElement) {
  const system = browser.matchMedia('(prefers-color-scheme: dark)');
  const read = () => {
    try {
      return themePreference(browser.localStorage.getItem(preferenceKey));
    } catch {
      return 'system';
    }
  };

  let preference = read();
  const subscribers = new Set<() => void>();

  const render = () => {
    const theme: Theme = preference === 'system'
      ? (system.matches ? 'dark' : 'light')
      : preference;
    root.dataset.theme = theme;
  };

  const change = (next: ThemePreference) => {
    if (preference === next) return;
    preference = next;
    render();
    subscribers.forEach(listener => listener());
  };

  system.addEventListener('change', render);
  browser.addEventListener('storage', event => {
    if (event.key === preferenceKey || event.key === null) change(read());
  });
  render();

  return {
    getSnapshot: () => preference,
    subscribe(listener: () => void) {
      subscribers.add(listener);
      return () => { subscribers.delete(listener); };
    },
    select(next: ThemePreference) {
      const storage = browser.localStorage;
      if (next === 'system') storage.removeItem(preferenceKey);
      else storage.setItem(preferenceKey, next);
      change(next);
    },
  };
}
