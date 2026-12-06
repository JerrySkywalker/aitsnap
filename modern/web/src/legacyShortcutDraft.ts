// SPDX-License-Identifier: Apache-2.0

export type LegacyShortcut = {
  route:'save'|'copy'|'save_and_copy';
  primary:string|null;
  alternate:string|null;
  wasEnabled:boolean|null;
};

export type ProfileShortcutKey = 'save'|'copy'|'saveAndCopy';
export type ProfileShortcutGroup = {
  enabled:boolean;
  profileId:string;
  primary:string;
  alternate:string;
  captureOnPress?:boolean;
  copyIndex?:number|null;
};

export function stageLegacyShortcuts(
  current: Partial<Record<ProfileShortcutKey, ProfileShortcutGroup>> | undefined,
  source: LegacyShortcut[],
) {
  const draft = {...current};
  for (const shortcut of source) {
    const key = shortcut.route === 'save_and_copy' ? 'saveAndCopy' : shortcut.route;
    draft[key] = {
      profileId:draft[key]?.profileId ?? '',
      primary:shortcut.primary ?? '',
      alternate:shortcut.alternate ?? '',
      enabled:false,
      captureOnPress:false,
      copyIndex:null,
    };
  }
  return draft;
}
