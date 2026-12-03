// SPDX-License-Identifier: Apache-2.0
import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import { stageLegacyShortcuts, type LegacyShortcut, type ProfileShortcutGroup, type ProfileShortcutKey } from './legacyShortcutDraft';

export type CaptureOutput = 'save' | 'copy' | 'save_and_copy';
export type ControlSelection = {profileId:string|null; route:CaptureOutput|null};
type Action = {kind:'workbench'} | {kind:'profile'; profileId:string; route:CaptureOutput};
type Binding = {shortcut:string; action:Action};
type Preferences = {
  schemaVersion:number;
  primary:Binding|null;
  alternate:Binding|null;
  profileShortcuts?:Partial<Record<ProfileShortcutKey, ProfileShortcutGroup>>;
  startInTray:boolean;
  minimizeToTray:boolean;
  offerDailyReport?:boolean;
};
type Registration =
  | {state:'active'|'paused'|'disabled'}
  | {state:'conflict'; code:number}
  | {state:'unavailable'; code:number|null};
type Controls = {
  preferences:Preferences;
  revision:string;
  paused:boolean;
  registrations:Registration[];
  missingProfiles:boolean[];
  trayAvailable:boolean;
  loadError:string|null;
  notice:string|null;
};
type Profile = {id:string; name:string; savedAtUnixMs:number};
const CHANGE_EVENT = 'aitsnap-capture-controls-changed';
const SLOTS = ['primary', 'alternate'] as const;
const GROUPS = [
  {key:'save', label:'保存原图', firstSlot:2},
  {key:'copy', label:'复制一张', firstSlot:4},
  {key:'saveAndCopy', label:'保存原图并复制一张', firstSlot:6},
] as const;
const EMPTY_GROUP:ProfileShortcutGroup = {enabled:false, profileId:'', primary:'', alternate:''};

function registrationText(registration:Registration|undefined, missingProfile:boolean) {
  if (missingProfile) return '采集配置不可用';
  if (!registration) return '未启用';
  switch (registration.state) {
    case 'active': return '已注册';
    case 'paused': return '已暂停';
    case 'disabled': return '未启用';
    case 'conflict': return '按键已被占用（Win32 '+registration.code+'）';
    case 'unavailable': return registration.code === null
      ? '热键服务不可用'
      : '注册失败（Win32 '+registration.code+'）';
  }
}

function ProfileOptions({selected, profiles}: {selected:string; profiles:Profile[]}) {
  return <>
    <option value="">选择已保存的采集配置</option>
    {selected && !profiles.some(item => item.id === selected) &&
      <option value={selected}>当前配置版本</option>}
    {profiles.map(item => <option key={item.id} value={item.id}>
      {item.name} · {new Date(item.savedAtUnixMs).toLocaleString()}
    </option>)}
  </>;
}

const message = (error:unknown) => typeof error === 'string' ? error : '无法完成热键和托盘操作。';

function ShortcutCopyRegion({profileId, layoutEpoch, value, change}: {
  profileId:string;
  layoutEpoch:number;
  value:number|null;
  change:(value:number|null)=>void;
}) {
  const [state,setState] = useState<{key:string; regions:{name:string; enabled:boolean}[]; error:string}>(
    {key:'',regions:[],error:''},
  );
  const key = profileId + ':' + layoutEpoch;
  useEffect(() => {
    if (!profileId || !layoutEpoch) return;
    let live = true;
    void invoke<{profile:{regions:{name:string; enabled:boolean}[]}}>('open_capture_profile', {
      id:profileId,layoutEpoch,
    }).then(value => {
      if (live) setState({key,regions:value.profile.regions,error:''});
    }, error => {
      if (live) setState({key,regions:[],error:message(error)});
    });
    return () => { live = false; };
  },[key,profileId,layoutEpoch]);

  return <label>热键复制区域<select value={value??''} onChange={event =>
    change(event.target.value === '' ? null : Number(event.target.value))}>
    <option value="">选择一张启用的原图</option>
    {state.key===key&&state.regions.map((region,index)=>region.enabled&&
      <option key={index} value={index}>{region.name}</option>)}
  </select>{state.key===key&&state.error&&<span role="status">{state.error}</span>}</label>;
}

export function CaptureControls({disabled, onSelection, legacyStartup, layoutEpoch, legacyShortcuts}: {
  disabled:boolean;
  layoutEpoch:number;
  onSelection:(selection:ControlSelection)=>void;
  legacyStartup:{revision:string; value:boolean}|null;
  legacyShortcuts:LegacyShortcut[]|null;
}) {
  const [controls,setControls] = useState<Controls|null>(null);
  const [draft,setDraft] = useState<Preferences|null>(null);
  const [profiles,setProfiles] = useState<Profile[]>([]);
  const [working,setWorking] = useState(false);
  const [notice,setNotice] = useState('');
  const lastShortcutDraft = useRef<LegacyShortcut[]|null>(null);
  useEffect(() => {
    if (!legacyShortcuts || !controls || lastShortcutDraft.current === legacyShortcuts) return;
    lastShortcutDraft.current = legacyShortcuts;
    setDraft(current => current && {
      ...current, profileShortcuts:stageLegacyShortcuts(current.profileShortcuts,legacyShortcuts),
    });
    setNotice('已填入停用的旧热键草稿。选择采集配置，确认设置后再启用。');
  },[controls,legacyShortcuts]);

  useEffect(() => {
    if (legacyStartup) setDraft(current => current && {...current, startInTray:legacyStartup.value});
  }, [legacyStartup]);

  const synchronizeProfiles = useCallback(async () => {
    try { setProfiles(await invoke<Profile[]>('capture_profiles')); }
    catch (error) { setNotice(message(error)); }
  }, []);

  useEffect(() => {
    let alive = true;
    let synchronizing = Promise.resolve();
    const refresh = () => {
      synchronizing = synchronizing.then(async () => {
        if (!alive) return;
        try {
          const selection = await invoke<ControlSelection|null>('take_capture_control_selection');
          if (!alive) return;
          if (selection) onSelection(selection);
          const next = await invoke<Controls>('capture_controls');
          if (alive) {
            setControls(next);
            setDraft(current => current ?? next.preferences);
          }
        } catch (error) {
          if (alive) setNotice(message(error));
        }
      });
    };
    const window = getCurrentWebviewWindow();
    const listener = window.listen(CHANGE_EVENT, refresh);
    const focused = window.onFocusChanged(({payload}) => {
      if (payload) refresh();
    });
    // Consume requests queued during webview startup or while it was hidden.
    void listener.then(refresh).catch(error => {
      if (alive) {
        setNotice(message(error));
        refresh();
      }
    });
    void focused.catch(error => {
      if (alive) setNotice(message(error));
    });
    return () => {
      alive = false;
      for (const subscription of [listener, focused]) {
        void subscription.then(unlisten => unlisten()).catch(() => {});
      }
    };
  }, [onSelection]);

  const busy = disabled || working;
  const run = async (command:string, args?:Record<string,unknown>, adopt=false) => {
    if (busy) return;
    setWorking(true);
    setNotice('');
    try {
      const next = await invoke<Controls>(command, args);
      setControls(next);
      if (adopt) setDraft(next.preferences);
    } catch (error) {
      setNotice(message(error));
      try { setControls(await invoke<Controls>('capture_controls')); }
      catch { /* Retain the last known registration status with the error. */ }
    } finally {
      setWorking(false);
    }
  };

  const changeBinding = (slot:typeof SLOTS[number], binding:Binding|null) => {
    setDraft(current => current && {...current, [slot]:binding});
  };

  const changeGroup = (key:ProfileShortcutKey, change:Partial<ProfileShortcutGroup>) => {
    setDraft(current => current && {
      ...current,
      profileShortcuts: {
        ...current.profileShortcuts,
        [key]: {...(current.profileShortcuts?.[key] ?? EMPTY_GROUP), ...change},
      },
    });
  };

  return <details className="capture-controls" onToggle={event => {
    if (event.currentTarget.open) void synchronizeProfiles();
  }}>
    <summary>热键和托盘</summary>
    {controls && draft && <>
      {SLOTS.map((slot, index) => {
        const binding = draft[slot];
        const label = index === 0 ? '主热键' : '备用热键';
        const profile = binding?.action.kind === 'profile' ? binding.action : null;
        const unavailable = busy || controls.loadError !== null;
        return <fieldset key={slot} disabled={unavailable}>
          <legend>{label} · {registrationText(controls.registrations[index], controls.missingProfiles[index])}</legend>
          <label className="check"><input type="checkbox" checked={binding !== null}
            onChange={event => changeBinding(slot, event.target.checked ? {
              shortcut:index === 0 ? 'Ctrl+Shift+F8' : 'Ctrl+Shift+F9',
              action:{kind:'workbench'},
            } : null)}/>启用{label}</label>
          {binding && <>
            <label>按键组合<input value={binding.shortcut} maxLength={40} spellCheck={false}
              onChange={event => changeBinding(slot,{...binding,shortcut:event.target.value})}/></label>
            <label>动作<select value={binding.action.kind} onChange={event => {
              changeBinding(slot,{...binding,action:event.target.value === 'profile'
                ? {kind:'profile',profileId:'',route:'save'}
                : {kind:'workbench'}});
              if (event.target.value === 'profile') void synchronizeProfiles();
            }}>
              <option value="workbench">打开工作台</option>
              <option value="profile">载入已保存的采集配置</option>
            </select></label>
            {profile && <>
              <label>采集配置版本<select value={profile.profileId}
                onChange={event => changeBinding(slot,{...binding,action:{...profile,profileId:event.target.value}})}>
                <ProfileOptions selected={profile.profileId} profiles={profiles}/>
              </select></label>
              <label>输出选择<select value={profile.route}
                onChange={event => changeBinding(slot,{...binding,action:{...profile,route:event.target.value as CaptureOutput}})}>
                <option value="save">保存原图</option>
                <option value="copy">复制一张</option>
                <option value="save_and_copy">保存原图并复制一张</option>
              </select></label>
            </>}
          </>}
        </fieldset>;
      })}
      {GROUPS.map(({key, label, firstSlot}) => {
        const group = draft.profileShortcuts?.[key] ?? EMPTY_GROUP;
        return <fieldset key={key} disabled={busy||!!controls.loadError}>
          <legend>{label}热键组</legend>
          <label className="check"><input type="checkbox" checked={group.enabled}
            onChange={event => changeGroup(key,{enabled:event.target.checked})}/>启用{label}热键组</label>
          <label>{label}采集配置版本<select value={group.profileId}
            onChange={event => changeGroup(key,{profileId:event.target.value,copyIndex:null})}>
            <ProfileOptions selected={group.profileId} profiles={profiles}/>
          </select></label>
          <label className="check"><input type="checkbox" checked={group.captureOnPress??false}
            onChange={event => changeGroup(key,{captureOnPress:event.target.checked})}/>按下热键后立即打开采集确认</label>
          {group.captureOnPress&&key!=='save'&&<ShortcutCopyRegion profileId={group.profileId}
            layoutEpoch={layoutEpoch} value={group.copyIndex??null}
            change={copyIndex=>changeGroup(key,{copyIndex})}/>}
          {SLOTS.map((slot,index) => {
            const title = index === 0 ? '主热键' : '备用热键';
            const status = registrationText(
              controls.registrations[firstSlot+index], controls.missingProfiles[firstSlot+index],
            );
            return <label key={slot}>
              {label}{title}<input value={group[slot]} maxLength={40} spellCheck={false}
                onChange={event => changeGroup(key,{[slot]:event.target.value})}/>
              <span>{status}</span>
            </label>;
          })}
        </fieldset>;
      })}
      <p className="hint">输出热键默认准备已保存的选区和输出方式。启用直接确认后，按键会打开原生确认。请核对选区和输出，确认后才采集。</p>
      <label className="check"><input type="checkbox" checked={draft.startInTray} disabled={busy||!!controls.loadError}
        onChange={event => setDraft({...draft,startInTray:event.target.checked})}/>启动时进入通知区域</label>
      <label className="check"><input type="checkbox" checked={draft.minimizeToTray} disabled={busy||!!controls.loadError}
        onChange={event => setDraft({...draft,minimizeToTray:event.target.checked})}/>最小化时进入通知区域</label>
      <label className="check"><input type="checkbox" checked={draft.offerDailyReport??false}
        disabled={busy||!!controls.loadError}
        onChange={event => setDraft({...draft,offerDailyReport:event.target.checked})}/>保存原图后建议加入工作区日报</label>
      {!controls.trayAvailable && <p role="status">通知区域不可用。工作台可从任务栏打开。</p>}
      <div className="actions">
        <button type="button" disabled={busy||!!controls.loadError}
          onClick={() => void run('update_capture_controls',{revision:controls.revision,preferences:draft},true)}>保存设置</button>
        <button type="button" disabled={busy||!!controls.loadError}
          onClick={() => void run('set_capture_shortcuts_paused',{paused:!controls.paused})}>
          {controls.paused?'恢复全局热键':'暂停全局热键'}
        </button>
        <button type="button" disabled={busy||!!controls.loadError||controls.paused}
          onClick={() => void run('retry_global_shortcut')}>重试注册</button>
      </div>
    </>}
    {(notice||controls?.loadError||controls?.notice) &&
      <p role="status">{notice||controls?.loadError||controls?.notice}</p>}
  </details>;
}
