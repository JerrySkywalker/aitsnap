// SPDX-License-Identifier: Apache-2.0

export type SceneOutputEpoch = {epoch: number};
export type ScenePublication<T> = {session: SceneOutputEpoch; published: T};

export function settleScenePublication<T>(
  current: ScenePublication<T> | null,
  issued: ScenePublication<T>,
  scene: T,
  stillOpen: boolean,
): ScenePublication<T> | null {
  if (current !== issued) return current;
  return stillOpen ? {session: issued.session, published: scene} : null;
}
