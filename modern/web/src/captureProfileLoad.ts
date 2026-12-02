// SPDX-License-Identifier: Apache-2.0

import type { CaptureOutput } from './CaptureControls';

export type ProfileLoadIntent =
  | {kind:'legacyDraft'}
  | {kind:'manual'}
  | {kind:'control'; output:CaptureOutput|null};

export function manualProfileLoad(id: string, cueId?: string): ProfileLoadIntent {
  return cueId === id ? {kind:'legacyDraft'} : {kind:'manual'};
}

export function resolveProfileLoad(
  intent: ProfileLoadIntent,
  requestedEpoch: number,
  currentEpoch: number,
  matchesCurrentLayout: boolean,
): {confirmedLayout:number|null; output:CaptureOutput|null}|null {
  if (intent.kind === 'legacyDraft' && (!matchesCurrentLayout || requestedEpoch !== currentEpoch)) {
    return null;
  }
  return {
    confirmedLayout: matchesCurrentLayout ? requestedEpoch : null,
    output: intent.kind === 'control' ? intent.output : null,
  };
}

export function createProfileLoadOrder() {
  let latest = Symbol();

  return {
    supersede() {
      latest = Symbol();
    },
    async load<T>(
      prepare: (isCurrent: () => boolean) => Promise<T>,
      commit: (value: T) => void,
    ): Promise<void> {
      const ticket = Symbol();
      latest = ticket;
      const isCurrent = () => latest === ticket;
      try {
        const value = await prepare(isCurrent);
        if (isCurrent()) commit(value);
      } catch (error) {
        if (isCurrent()) throw error;
      }
    },
  };
}

export type ProfileLoadOrder = ReturnType<typeof createProfileLoadOrder>;
