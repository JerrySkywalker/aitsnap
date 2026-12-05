// SPDX-License-Identifier: Apache-2.0

import { useState } from 'react';
import { invoke } from '@tauri-apps/api/core';

export type LegacySceneChoice = {archive:string; sourceSha256:string; sceneId:string; revision:number};
type SceneSources = {templates:{name:string; choice:LegacySceneChoice}[]; batches:string[]};

export function LegacySceneImport({disabled, openDraft}:{
  disabled:boolean;
  openDraft:(choice:LegacySceneChoice,batchId:string)=>void;
}) {
  const [sources,setSources]=useState<SceneSources|null>(null);
  const [templateIndex,setTemplateIndex]=useState('');
  const [batchId,setBatchId]=useState('');
  const [checking,setChecking]=useState(false);
  const [error,setError]=useState('');
  const template = templateIndex === '' ? undefined : sources?.templates[Number(templateIndex)];

  const refresh=async()=>{
    setTemplateIndex('');
    setBatchId('');
    setError('');
    setSources(null);
    setChecking(true);
    try {
      setSources(await invoke<SceneSources>('legacy_scene_sources'));
    } catch (reason) {
      setError(typeof reason === 'string' ? reason : '无法读取已归档的场景。');
    } finally {
      setChecking(false);
    }
  };

  return <details className="legacy-settings">
    <summary>迁移旧场景模板</summary>
    <button type="button" disabled={disabled||checking} onClick={()=>void refresh()}>读取归档模板与批次</button>
    {sources && (sources.templates.length===0 || sources.batches.length===0) &&
      <p>请选择含场景模板和已保存原图的旧工作区归档。</p>}
    {sources && sources.templates.length>0 && sources.batches.length>0 && <>
      <label>场景版本<select disabled={disabled} value={templateIndex}
        onChange={event=>setTemplateIndex(event.target.value)}>
        <option value="">选择模板</option>
        {sources.templates.map(({name,choice},index)=><option key={choice.archive+':'+choice.sceneId} value={index}>
          {name} · 版本 {choice.revision} · {choice.archive}
        </option>)}
      </select></label>
      <label>原图批次<select disabled={disabled} value={batchId} onChange={event=>setBatchId(event.target.value)}>
        <option value="">选择归档批次</option>
        {sources.batches.map(batch=><option key={batch} value={batch}>{batch}</option>)}
      </select></label>
      <button type="button" disabled={disabled||!template||!batchId}
        onClick={()=>template&&openDraft(template.choice,batchId)}>核对后打开为可撤销草稿</button>
    </>}
    {error&&<p role="status">{error}</p>}
  </details>;
}
