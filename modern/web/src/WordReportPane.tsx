// SPDX-License-Identifier: Apache-2.0

import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import { reportLayoutLabels, type ReportLayout } from './reportLayoutDraft';
import type { LegacySettingsSource } from './LegacySettingsMigration';

type Asset = {id:string; context:string};
type Scene = {width:number; height:number; layers:{assetId:string; x:number; y:number; width:number; height:number}[]};
type ReportState = 'QUEUED' | 'PREPARED' | 'COMMITTED' | 'UNCERTAIN' | 'CANCELLED' | 'ROLLED_BACK' | 'NO_WRITE';
type Mode = 'create' | 'append';

type Source = {kind:'original'; assetId:string; caption:string} | {kind:'composite'; scene:Scene; caption:string};
type Picked = {id:number; source:Source; label:string};
type Report = {
  id:string; state:ReportState; fileName:string; itemCount:number; mode:Mode;
  createdAtUnixMs:number; backupName:string|null; archived:boolean;
};
const stateText:Record<ReportState,string> = {QUEUED:'排队中', PREPARED:'处理中', COMMITTED:'已保存并核对', UNCERTAIN:'待核对', CANCELLED:'已取消', ROLLED_BACK:'已核验原件或空目标', NO_WRITE:'目标冲突，未写入'};
const errorMessage = (error:unknown) => typeof error === 'string' ? error : '本机 Word 报告操作失败。';

function dailyName() {
  const today=new Date();
  const two=(value:number)=>String(value).padStart(2,'0');
  return 'AITSnap-'+today.getFullYear()+'-'+two(today.getMonth()+1)+'-'+two(today.getDate())+'.docx';
}

export function WordReportPane({asset, scene, layout, onLayoutChange, onQueueDraft, legacyWordName, onLegacyWordNameUsed}: {
  asset?: Asset;
  scene: Scene;
  layout: ReportLayout;
  onLayoutChange: (layout: ReportLayout) => void;
  onQueueDraft: () => void;
  legacyWordName: LegacySettingsSource | null;
  onLegacyWordNameUsed: (source: LegacySettingsSource) => void;
}) {
  const [items,setItems]=useState<Picked[]>([]);
  const [reports,setReports]=useState<Report[]>([]);
  const [mode,setMode]=useState<Mode>('create');

  const [daily,setDaily]=useState(false);
  const [archivedDateItem,setArchivedDateItem]=useState<number|null>(null);
  const [heading,setHeading]=useState('');
  const [status,setStatus]=useState('');
  const [busy,setBusy]=useState(false);
  const [includeArchived,setIncludeArchived]=useState(false);
  const locked=useRef(false);
  const nextId=useRef(0);
  const archiveDateAvailable=daily && items.length===1 && items[0].source.kind==='original';
  const useArchivedBatchDate=archiveDateAvailable && archivedDateItem===items[0].id;

  const run=async(operation:()=>Promise<void>)=>{
    if(locked.current) return;
    locked.current=true;
    setBusy(true);
    try { await operation(); }
    catch(error) { setStatus(errorMessage(error)); }
    finally { locked.current=false; setBusy(false); }
  };
  const refresh=async()=>{setReports(await invoke<Report[]>('report_list',{includeArchived}));};
  useEffect(()=>{
    let live=true;
    let refreshId=0;
    const load=()=>{
      const request=++refreshId;
      void invoke<Report[]>('report_list',{includeArchived})
        .then(rows=>{if(live&&request===refreshId)setReports(rows);})
        .catch(error=>{if(live&&request===refreshId)setStatus(errorMessage(error));});
    };
    const listener=getCurrentWebviewWindow().listen<string>('aitsnap-capture-daily-report',({payload})=>{
      if(!live)return;
      setStatus(payload);
      load();
    });
    void listener.then(load,load);
    return ()=>{live=false;void listener.then(unlisten=>unlisten(),()=>{});};
  },[includeArchived]);
  const add=(source:Source,label:string)=>{
    const id=nextId.current++;
    setArchivedDateItem(null);
    setItems(previous=>previous.length<16?[...previous,{id,source,label}]:previous);
  };
  const move=(index:number,step:number)=>{
    const target=index+step;
    if(target<0||target>=items.length)return;
    const moved=[...items];
    [moved[index],moved[target]]=[moved[target],moved[index]];
    setItems(moved);
  };
  const enqueue=(legacyAutomaticSource: LegacySettingsSource | null, useLegacyDailyRoute=false)=>void run(async()=>{
    onQueueDraft();
    const result=await invoke<Report|null>('report_enqueue',{
      mode,layout,heading,items:items.map(item=>item.source),
      dailyName:daily&&!useArchivedBatchDate&&!useLegacyDailyRoute?dailyName():null,
      legacyAutomaticSource,useArchivedBatchDate:useArchivedBatchDate&&!useLegacyDailyRoute,useLegacyDailyRoute,
    });
    if(result){
      if(legacyAutomaticSource)onLegacyWordNameUsed(legacyAutomaticSource);
      setItems([]);
      setArchivedDateItem(null);
      await refresh();
      setStatus('报告已排队，请重新选择同一目标执行。');
    }else{
      setStatus('已取消选择。');
    }
  });
  const execute=(report:Report)=>void run(async()=>{
    const result=await invoke<Report|null>(report.state==='QUEUED'?'report_execute':'report_inspect',{id:report.id});
    await refresh();
    setStatus(result?result.fileName+' · '+stateText[result.state]+'。':'已取消。');
  });

  const restore=(report:Report)=>void run(async()=>{
    const result=await invoke<Report|null>('report_restore',{id:report.id});
    await refresh();
    setStatus(result?result.fileName+' · '+stateText[result.state]+'。':'已取消。');
  });
  const disposition=(report:Report,archive:boolean)=>void run(async()=>{
    const confirmed=await invoke<boolean>('report_disposition',{id:report.id,archive});
    if(confirmed){
      await refresh();
      setStatus(archive?'报告记录已归档。':'已取消排队报告。');
    }
  });

  return <section id="word-pane" className="pane word-report" aria-label="Word 报告" tabIndex={-1}>
    <h2>Word 报告</h2>
    <div className="actions">
      <button type="button" disabled={busy||!asset||items.length>=16}
        onClick={()=>asset&&add({kind:'original',assetId:asset.id,caption:asset.context},'所选原图')}>添加原图</button>
      <button type="button" disabled={busy||!scene.layers.length||items.length>=16}
        onClick={()=>add({kind:'composite',scene:structuredClone(scene),caption:''},'当前场景')}>添加合成图</button>
    </div>
    {!!items.length&&<ol className="layers">
      {items.map(({id,label,source},i)=><li key={id}>
        <div>
          <strong>{label}</strong>
          <button type="button" disabled={busy||i===0} onClick={()=>move(i,-1)}>上移</button>
          <button type="button" disabled={busy||i===items.length-1} onClick={()=>move(i,1)}>下移</button>
          <button type="button" disabled={busy} onClick={()=>setItems(items.filter(item=>item.id!==id))}>移除</button>
        </div>
        <label>图片说明<input maxLength={256} disabled={busy} value={source.caption}
          onChange={event=>setItems(items.map(item=>item.id===id
            ? {...item,source:{...item.source,caption:event.target.value}}:item))}/></label>
      </li>)}
    </ol>}
    <label>报告标题<input maxLength={256} disabled={busy} value={heading} onChange={event=>setHeading(event.target.value)}/></label>
    <div className="actions">
      <label>保存方式 <select disabled={busy} value={mode} onChange={event=>setMode(event.target.value as Mode)}>
        <option value="create">创建文档</option><option value="append">追加到文档</option>
      </select></label>
      <label>排版 <select disabled={busy} value={layout} onChange={event=>onLayoutChange(event.target.value as ReportLayout)}>
        <option value="inline">{reportLayoutLabels.inline}</option>
        <option value="table">{reportLayoutLabels.table}</option>
      </select></label>
      <label><input type="checkbox" checked={daily} disabled={busy} onChange={event=>{
        setDaily(event.target.checked);
        if(!event.target.checked)setArchivedDateItem(null);
      }}/> 使用每日报告目标</label>
      {archiveDateAvailable && <label><input type="checkbox" checked={useArchivedBatchDate} disabled={busy}
        onChange={event=>setArchivedDateItem(event.target.checked?items[0].id:null)}/> 使用归档原图的旧批次日期</label>}
    </div>
    <div className="actions">
      <button type="button" className="primary" disabled={busy||!items.length} onClick={()=>enqueue(null)}>选择 DOCX 并排队</button>
      {useArchivedBatchDate && <button type="button" disabled={busy} onClick={()=>enqueue(null, true)}>
        核对截图根目录并使用旧版自动日报
      </button>}
      {legacyWordName && mode==='create' && !daily &&
        <button type="button" disabled={busy||!items.length} onClick={()=>enqueue(legacyWordName)}>
          按旧版文件名建议选择新 DOCX
        </button>}
      <button type="button" disabled={busy} onClick={()=>void run(refresh)}>刷新报告队列</button>
      <label><input type="checkbox" disabled={busy} checked={includeArchived}
        onChange={event=>setIncludeArchived(event.target.checked)}/> 显示已归档记录</label>
    </div>
    {!!reports.length&&<ul className="layers">
      {reports.map(report=><li key={report.id}>
        <div>
          <strong>{report.fileName}</strong>
          <span>{stateText[report.state]} · {report.itemCount} 张</span>
          {(report.state==='QUEUED'||report.state==='UNCERTAIN')&&
            <button type="button" disabled={busy} onClick={()=>execute(report)}>
              {report.state==='QUEUED'?'执行报告':'只读核对'}
            </button>}
          {report.state==='UNCERTAIN'&&report.mode==='append'&&<button type="button" disabled={busy}
            onClick={()=>restore(report)}>核验并恢复原件</button>}
          {report.state==='QUEUED'&&<button type="button" disabled={busy}
            onClick={()=>disposition(report,false)}>取消排队</button>}
          {!report.archived&&(report.state==='COMMITTED'||report.state==='CANCELLED'||report.state==='ROLLED_BACK'||report.state==='NO_WRITE')&&
            <button type="button" disabled={busy} onClick={()=>disposition(report,true)}>归档记录</button>}
          {report.archived&&<span>已归档</span>}
        </div>
        {report.backupName&&<small>追加恢复副本名称（若已生成）{report.backupName}</small>}
      </li>)}
    </ul>}
    <p className="hint" role="status">{status}</p>
  </section>;
}
