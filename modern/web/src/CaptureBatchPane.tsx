// SPDX-License-Identifier: Apache-2.0
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import type { CaptureRect } from './LiveCapturePreview';
import type { CaptureOutput, ControlSelection } from './CaptureControls';
import {
  manualProfileLoad, resolveProfileLoad,
  type LegacyProfileCue, type ProfileLoadIntent, type ProfileLoadOrder,
} from './captureProfileLoad';

type Region = { name:string; enabled:boolean; rect:CaptureRect };
type Revision = { id:string; name:string; savedAtUnixMs:number };
type OpenProfile = { profile:{regions:Region[]}; matchesCurrentLayout:boolean };
type RegionResult = { name:string; asset:{id:string}|null; copied:boolean; saveError:string|null; copyError:string|null };
type Result = { batchId:string; receiptError:string|null; captureDurationMs:number; regions:RegionResult[] };
type History = { id:string; requestedAtUnixMs:number; route:CaptureOutput; regionCount:number; status:'captured'|'failed'|'interrupted'; saved:number; copied:boolean };
const historyLabels = {captured:'已处理',failed:'捕获失败',interrupted:'尚无完成记录'};
const routeLabels = {save:'保存',copy:'复制',save_and_copy:'保存和复制'};
const errorText = (error:unknown) => typeof error === 'string'?error:'采集批次操作失败。';

export function CaptureBatchPane({
  rect, selectionEpoch, layoutEpoch, context, disabled, controlSelection, onAssetsSaved,
  importedProfileCount, legacyProfileCue, profileLoadOrder,
}: {
  rect:CaptureRect;
  selectionEpoch:number;
  layoutEpoch:number;
  context:string;
  disabled:boolean;
  controlSelection:ControlSelection|null;
  onAssetsSaved:()=>Promise<void>;
  importedProfileCount:number;
  legacyProfileCue:LegacyProfileCue|null;
  profileLoadOrder:ProfileLoadOrder;
}) {
  const [regions,setRegions]=useState<Region[]>([]);
  const [confirmedLayout,setConfirmedLayout]=useState<number|null>(null);
  const [revisions,setRevisions]=useState<Revision[]>([]);
  const [profileName,setProfileName]=useState('');
  const [profileId,setProfileId]=useState('');
  const [route,setRoute]=useState<CaptureOutput>('save');
  const [copyIndex,setCopyIndex]=useState<number|null>(null);
  const [result,setResult]=useState<Result|null>(null);
  const [history,setHistory]=useState<History[]>([]);
  const [notice,setNotice]=useState('');
  const [working,setWorking]=useState(false);
  const details=useRef<HTMLDetailsElement>(null);
  const selectedByControls=useRef<ControlSelection|null>(null);
  const currentLayoutEpoch=useRef(layoutEpoch);
  const calibrated=confirmedLayout===layoutEpoch && layoutEpoch>0;
  const busy=disabled||working;
  const copies=route!=='save';
  const selectionReady=selectionEpoch===layoutEpoch&&layoutEpoch>0&&rect.width>0&&rect.height>0;

  useLayoutEffect(()=>{currentLayoutEpoch.current=layoutEpoch;},[layoutEpoch]);

  useLayoutEffect(()=>{
    if(legacyProfileCue)profileLoadOrder.applyCue(legacyProfileCue,setProfileId);
  },[legacyProfileCue,profileLoadOrder]);

  useEffect(()=>{
    let live=true;
    void invoke<Revision[]>('capture_profiles').then(value=>{
      if(live)setRevisions(value);
    }).catch(error=>{
      if(live)setNotice(errorText(error));
    });
    return ()=>{live=false;};
  },[importedProfileCount]);

  const run=useCallback(async(action:()=>Promise<void>)=>{
    if(busy)return;
    setWorking(true);
    try{ await action(); }
    catch(error){setNotice(errorText(error));}
    finally{setWorking(false);}
  },[busy]);

  const add=()=>{
    const names=new Set(regions.map(region=>region.name));
    let ordinal=regions.length+1;
    while(names.has('区域 '+ordinal))ordinal++;
    if(!regions.length)setConfirmedLayout(layoutEpoch);
    setRegions(current=>[...current,{name:'区域 '+ordinal,enabled:true,rect}]);
  };

  const update=(index:number,change:Partial<Region>)=>{
    setRegions(current=>current.map((region,at)=>at===index?{...region,...change}:region));
  };

  const remove=(index:number)=>{
    setRegions(current=>current.filter((_,at)=>at!==index));
    setCopyIndex(null);
  };

  const save=()=>void run(async()=>{
    const revision=await invoke<Revision>('save_capture_profile',{name:profileName,regions,layoutEpoch});
    setRevisions(current=>[revision,...current]);
    setProfileId(revision.id);
    setNotice('已保存采集配置。');
  });

  const loadProfile=useCallback((id:string,intent:ProfileLoadIntent)=>profileLoadOrder.load(async isCurrent=>{
    let row=revisions.find(item=>item.id===id);
    if(!row){
      const rows=await invoke<Revision[]>('capture_profiles');
      if(!isCurrent())return null;
      setRevisions(rows);
      row=rows.find(item=>item.id===id);
    }
    if(!row)throw '所选采集配置不可用。';
    const next=await invoke<OpenProfile>('open_capture_profile',{id:row.id,layoutEpoch});
    return {row,next};
  },opened=>{
    if(!opened)return;
    const {row,next}=opened;
    const placement=resolveProfileLoad(intent,layoutEpoch,currentLayoutEpoch.current,next.matchesCurrentLayout);
    if(!placement)throw '当前布局与旧版活动配置的校准不同。请重新核对归档和显示布局。';
    setRegions(next.profile.regions);
    setProfileName(row.name);
    setProfileId(row.id);
    setConfirmedLayout(placement.confirmedLayout);
    if(placement.output)setRoute(placement.output);
    setCopyIndex(null);
    setResult(null);
    setNotice(next.matchesCurrentLayout?'已载入采集配置。':'显示布局已变化。请核对每个区域的物理坐标，再确认使用当前布局。');
  },error=>setNotice(errorText(error))),[layoutEpoch,profileLoadOrder,revisions]);

  const open=()=>void run(()=>loadProfile(profileId,manualProfileLoad(profileId,legacyProfileCue?.id)));

  useEffect(()=>{
    if(!controlSelection||selectedByControls.current===controlSelection||busy)return;
    if(controlSelection.profileId&&!layoutEpoch)return;
    selectedByControls.current=controlSelection;
    if(details.current)details.current.open=true;
    const {profileId,route}=controlSelection;
    if(profileId)void run(()=>loadProfile(profileId,{kind:'control',output:route}));
  },[controlSelection,busy,layoutEpoch,loadProfile,run]);

  const refreshHistory = async () => {
    setHistory(await invoke<History[]>('capture_batch_history'));
  };

  const capture=()=>void run(async()=>{
    setResult(null);
    const next=await invoke<Result|null>('capture_batch',{request:{regions,context,layoutEpoch,copyIndex,route}});
    if(!next){setNotice('已取消采集批次。');return;}
    setResult(next);
    setNotice(next.receiptError ? '输出已处理，批次记录未完成。' + next.receiptError : '采集批次处理完毕。');
    if(next.regions.some(item=>item.asset))await onAssetsSaved();
    await refreshHistory();
  });

  return <details ref={details} className="capture-batch">
    <summary>多区域采集</summary>
    <button type="button" disabled={busy||!selectionReady||regions.length>=16} onClick={add}>加入当前选区</button>

    {regions.length>0&&<ol className="capture-region-list">
      {regions.map((region,index)=><li key={index}>
        <label>区域名称<input disabled={busy} maxLength={60} value={region.name}
          onChange={event=>update(index,{name:event.target.value})}/></label>
        <label className="check"><input type="checkbox" disabled={busy} checked={region.enabled}
          onChange={event=>update(index,{enabled:event.target.checked})}/>启用</label>
        <span>({region.rect.x}, {region.rect.y}) · {region.rect.width} × {region.rect.height}</span>
        <div className="actions">
          <button type="button" disabled={busy||!selectionReady} onClick={()=>update(index,{rect})}>使用当前选区</button>
          <button type="button" disabled={busy} onClick={()=>remove(index)}>移除区域</button>
        </div>
      </li>)}
    </ol>}
    {regions.length>0&&!calibrated&&<button type="button" disabled={busy||!layoutEpoch}
      onClick={()=>{setConfirmedLayout(layoutEpoch);setNotice('已按当前显示布局确认区域。');}}>已核对这些区域，使用当前显示布局</button>}

    <label>批次输出<select disabled={busy} value={route} onChange={event=>setRoute(event.target.value as CaptureOutput)}>
      <option value="save">保存原图</option>
      <option value="copy">复制一张</option>
      <option value="save_and_copy">保存原图并复制一张</option>
    </select></label>
    {copies&&<label>复制区域<select disabled={busy} value={copyIndex??''}
      onChange={event=>setCopyIndex(event.target.value===''?null:Number(event.target.value))}>
      <option value="">选择一张原图</option>
      {regions.map((region,index)=>region.enabled&&<option key={index} value={index}>{region.name}</option>)}
    </select></label>}
    <button type="button" className="primary"
      disabled={busy||!calibrated||!regions.some(region=>region.enabled)||(copies&&(copyIndex===null||!regions[copyIndex]?.enabled))}
      onClick={capture}>采集启用区域</button>

    <details className="capture-batch-history">
      <summary>批次记录</summary>
      <button type="button" disabled={busy} onClick={() => void run(refreshHistory)}>读取本机批次记录</button>
      {history.length > 0 && <ol>{history.map(item => <li key={item.id}>
        {new Date(item.requestedAtUnixMs).toLocaleString()} · {routeLabels[item.route]} · {item.regionCount} 个区域 · {historyLabels[item.status]}
        {item.status === 'captured' && <span> · 保存 {item.saved}{item.copied ? ' · 已复制' : ''}</span>}
      </li>)}</ol>}
    </details>

    <label>采集配置名称<input disabled={busy} maxLength={128} value={profileName}
      onChange={event=>setProfileName(event.target.value)}/></label>
    <button type="button" disabled={busy||!calibrated||!regions.length||!profileName.trim()} onClick={save}>保存采集配置</button>
    {revisions.length>0&&<>
      <label>已保存采集配置<select disabled={busy} value={profileId}
        onChange={event=>profileLoadOrder.select(event.target.value,setProfileId)}>
        <option value="">选择配置版本</option>
        {revisions.map(item=><option key={item.id} value={item.id}>{item.name} · {new Date(item.savedAtUnixMs).toLocaleString()}</option>)}
      </select></label>
      <button type="button" disabled={busy||!layoutEpoch||!profileId} onClick={open}>载入采集配置</button>
    </>}
    {result&&<div role="status">
      <p>获取所选像素用时 {result.captureDurationMs} ms。</p>
      <ul>{result.regions.map(item=><li key={item.name}>{item.name}
        {item.asset?' · 已保存':''}{item.copied?' · 已复制':''}
        {item.saveError?' · 保存失败 '+item.saveError:''}{item.copyError?' · 复制失败 '+item.copyError:''}
      </li>)}</ul>
    </div>}
    {notice&&<p role="status">{notice}</p>}
  </details>;
}
