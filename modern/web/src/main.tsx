// SPDX-License-Identifier: Apache-2.0
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { createRoot } from 'react-dom/client';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import './modern.css';
import { installAppearance, themePreference, type ThemePreference } from './appearance';
import type { LegacyShortcut } from './legacyShortcutDraft';
import { WordReportPane } from './WordReportPane';
import { createReportLayoutDraft, defaultReportLayout, type ReportLayout } from './reportLayoutDraft';
import { WorkbenchTitlebar } from './WorkbenchTitlebar';
import { settleScenePublication, type SceneOutputEpoch, type ScenePublication } from './sceneOutputPublication';
import { LiveCapturePreview, type CaptureRect as Rect } from './LiveCapturePreview';
import { CaptureBatchPane } from './CaptureBatchPane';
import { createProfileLoadOrder, type LegacyProfileCue } from './captureProfileLoad';
import { CaptureControls, type ControlSelection } from './CaptureControls';
import { LegacySettingsMigration, type LegacySettingsSource } from './LegacySettingsMigration';
import { LegacySceneImport, type LegacySceneChoice } from './LegacySceneImport';
import { RegionOutputWindow, SceneOutputWindow } from './PreviewOutputWindow';
import {
  defaultLayerOptions, fitLayer, groupSelection, isLayerLocked, placeSelection,
  record, redo, resizeLayer, toggleSelection, undo, units,
  type Background, type History, type Layer, type LayerOptions, type MissingSource, type Placement, type Scene,
} from './sceneLayout';

type Display = { id:string; bounds:Rect; dpi_x:number|null; dpi_y:number|null; primary:boolean };
type CaptureOptions = { displays:Display[]; layoutEpoch:number; globalShortcutActive:boolean; preferredPreviewFps:number; clipboardCaptureId:string|null };
type Asset = { id:string; width:number; height:number; context:string; sha256:string; createdAtUnixMs:number };
type SceneRevision = { id:string; name:string; savedAtUnixMs:number };
type OriginalExportFormat = "png" | "jpeg" | "bmp";
type ExportReceipt = { sha256:string; bytes:number; width:number; height:number };
const initialRect: Rect = {x:0,y:0,width:1,height:1};
const fields: Array<[keyof Rect,string]> = [['x','X'],['y','Y'],['width','宽度'],['height','高度']];
const message = (error:unknown) => typeof error === 'string' ? error : '本机操作失败。';
const placements: Array<[Placement, string]> = [
  ['left', '左对齐'], ['centerX', '水平居中'], ['right', '右对齐'],
  ['top', '顶对齐'], ['centerY', '垂直居中'], ['bottom', '底对齐'],
  ['spreadX', '等距水平分布'], ['spreadY', '等距垂直分布'],
];
const colorField = (color: Background) => '#' + color.slice(0, 3)
  .map(channel => channel.toString(16).padStart(2, '0')).join('');
const readColor = (value: string): Background => [
  Number.parseInt(value.slice(1, 3), 16), Number.parseInt(value.slice(3, 5), 16),
  Number.parseInt(value.slice(5, 7), 16), 255,
];

function NumericRect({value, change, disabled}: {value:Rect; change:(value:Rect)=>void; disabled:boolean}) {
  return <div className="rect-fields">
    {fields.map(([key,label]) => <label key={key}>{label}
      <input type="number" disabled={disabled} step="1" required min={key === 'width' || key === 'height' ? 1 : undefined}
        value={value[key]} onChange={event => change({...value,[key]:Math.trunc(event.target.valueAsNumber || 0)})}/>
    </label>)}
  </div>;
}

function Layout({items, chosen, onSelect}: {items:Display[]; chosen:Rect; onSelect:(rect:Rect)=>void}) {
  const [anchor,setAnchor] = useState<{x:number;y:number}|null>(null);
  if (!items.length) return null;
  const left = Math.min(...items.map(item => item.bounds.x)), top = Math.min(...items.map(item => item.bounds.y));
  const width = Math.max(...items.map(item => item.bounds.x + item.bounds.width)) - left;
  const height = Math.max(...items.map(item => item.bounds.y + item.bounds.height)) - top;
  if (!(width > 0 && height > 0)) return null;
  const position = (rect:Rect) => ({
    left:100*(rect.x-left)/width+'%', top:100*(rect.y-top)/height+'%',
    width:100*rect.width/width+'%', height:100*rect.height/height+'%',
  });
  const inside = (target:HTMLDivElement, localX:number, localY:number) => {
    const bounds = target.getBoundingClientRect();
    return {
      x:left+Math.round(Math.max(0,Math.min(1,(localX-bounds.left)/bounds.width))*width),
      y:top+Math.round(Math.max(0,Math.min(1,(localY-bounds.top)/bounds.height))*height),
    };
  };
  return <div className="layout-map" style={{aspectRatio:Math.max(1,Math.min(5,width/height))}}
    aria-label="显示器物理像素示意，可拖出区域或在下方填写坐标"
    onPointerDown={event => {
      if (event.button !== 0) return;
      event.currentTarget.setPointerCapture(event.pointerId);
      setAnchor(inside(event.currentTarget,event.clientX,event.clientY));
    }}
    onPointerCancel={() => setAnchor(null)}
    onPointerUp={event => {
      if (!anchor) return;
      const end=inside(event.currentTarget,event.clientX,event.clientY);
      setAnchor(null);
      onSelect({x:Math.min(anchor.x,end.x),y:Math.min(anchor.y,end.y),
        width:Math.max(1,Math.abs(end.x-anchor.x)),height:Math.max(1,Math.abs(end.y-anchor.y))});
    }}>
    {items.map((item,index) => <span className="display" key={item.id} style={position(item.bounds)} aria-hidden="true">{index+1}</span>)}
    <span className="selection" style={position(chosen)} aria-hidden="true"/>
  </div>;
}

function AssetThumbnail({asset}: {asset:Asset}) {
  const [url,setUrl] = useState<string|null>(null);
  useEffect(() => {
    let live = true;
    let objectUrl:string|undefined;
    setUrl(null);
    void invoke<ArrayBuffer>('thumbnail',{id:asset.id}).then(bytes => {
      if (!live) return;
      objectUrl = URL.createObjectURL(new Blob([bytes],{type:'image/png'}));
      setUrl(objectUrl);
    }).catch(() => {});
    return () => { live=false; if (objectUrl) URL.revokeObjectURL(objectUrl); };
  }, [asset.id]);
  return url ? <img src={url} alt={'原图预览 '+asset.width+' × '+asset.height}/> : <span>正在读取缩略图</span>;
}

const appearance = installAppearance(window, document.documentElement);

function App() {
  const preferredTheme = useSyncExternalStore(appearance.subscribe, appearance.getSnapshot);
  const [options,setOptions]=useState<CaptureOptions>({displays:[],layoutEpoch:0,globalShortcutActive:false,preferredPreviewFps:2,clipboardCaptureId:null});
  const [region,setRegion]=useState<Rect>(initialRect);
  const [context,setContext]=useState('');
  const contextEdit = useRef(0);
  const editContext = (text:string) => {
    contextEdit.current += 1;
    setContext(text);
  };
  const beginContextReview = () => {
    const reviewedEdit = contextEdit.current;
    return (text:string) => {
      if (contextEdit.current !== reviewedEdit) return false;
      editContext(text);
      return true;
    };
  };
  const [reportLayoutDraft]=useState(createReportLayoutDraft);
  const [reportLayout,setReportLayout]=useState<ReportLayout>(defaultReportLayout);
  const [legacyWordName,setLegacyWordName]=useState<LegacySettingsSource|null>(null);
  const [assets,setAssets]=useState<Asset[]>([]);
  const [selected,setSelected]=useState('');
  const [originalExportFormat,setOriginalExportFormat]=useState<OriginalExportFormat>('png');
  const [history, setHistory] = useState<History>({
    current: {width: 1280, height: 720, layers: []}, past: [], future: [],
  });
  const [selectedLayers, setSelectedLayers] = useState<number[]>([]);
  const [placement, setPlacement] = useState<Placement>('left');
  const scene = history.current;
  const {width, height, layers, background} = scene;
  const canvas = {width, height};
  const selection = units(layers, selectedLayers);
  const selectionEditable = selection.length > 0 && selection.every(unit => !unit.locked);
  const canPlace = selectionEditable &&
    selection.length >= (placement === 'spreadX' || placement === 'spreadY' ? 3 : 2);
  const editScene = (change: (current: Scene) => Scene) => setHistory(current =>
    record(current, change(current.current)));
  const setLayers = (change: Layer[] | ((current: Layer[]) => Layer[])) => editScene(current => {
    const next = typeof change === 'function' ? change(current.layers) : change;
    return next === current.layers ? current : {...current, layers: next};
  });
  const restore = (direction: (current: History) => History) => {
    setHistory(direction);
    setSelectedLayers([]);
  };
  const [view,setView]=useState<{url:string; scene:Scene}|null>(null);
  const [sceneName,setSceneName]=useState('');
  const [revisions,setRevisions]=useState<SceneRevision[]>([]);
  const [revisionId,setRevisionId]=useState('');
  const [status,setStatus]=useState('读取本机显示器和工作区…');
  const [busy,setBusy]=useState(false);
  const [regionEpoch,setRegionEpoch]=useState(0);
  const [controlSelection,setControlSelection]=useState<ControlSelection|null>(null);
  const [importedProfileCount,setImportedProfileCount]=useState(0);
  const [legacyProfileCue,setLegacyProfileCue]=useState<LegacyProfileCue|null>(null);
  const [profileLoadOrder]=useState(createProfileLoadOrder);
  const [legacyStartup,setLegacyStartup]=useState<{revision:string; value:boolean}|null>(null);
  const [legacyShortcuts,setLegacyShortcuts]=useState<LegacyShortcut[]|null>(null);
  const selectAppearance = (next: ThemePreference) => {
    try {
      appearance.select(next);
      return true;
    } catch {
      setStatus('无法保存界面主题。请确认应用设置目录可写。');
      return false;
    }
  };
  const [outputSession, setOutputSession] = useState<SceneOutputEpoch | null>(null);
  const activeOutput = useRef<ScenePublication<Scene> | null>(null);
  const publishInFlight = useRef(false);

  useEffect(() => {
    const output = activeOutput.current;
    if (!output || output.session !== outputSession || busy ||
        !scene.layers.length || output.published === scene) return;
    let live = true;
    let timer: ReturnType<typeof setTimeout>;
    const current = () => live && activeOutput.current === output;
    const publish = async () => {
      if (!current()) return;
      if (publishInFlight.current) {
        timer = setTimeout(() => void publish(), 350);
        return;
      }
      publishInFlight.current = true;
      try {
        const stillOpen = await invoke<boolean>('update_scene_output', {
          epoch: output.session.epoch, scene,
        });
        if (!live) return;
        const settled = settleScenePublication(activeOutput.current, output, scene, stillOpen);
        if (settled === activeOutput.current) return;
        activeOutput.current = settled;
        if (settled === null) {
          setOutputSession(session => session === output.session ? null : session);
        }
      } catch (error) {
        if (current()) setStatus(message(error));
      } finally {
        publishInFlight.current = false;
      }
    };
    timer = setTimeout(() => void publish(), 350);
    return () => { live = false; clearTimeout(timer); };
  }, [scene, outputSession, busy]);

  const refresh=useCallback(async (resetRegion:boolean) => {
    const [next, files] = await Promise.all([invoke<CaptureOptions>('capture_options'),invoke<Asset[]>('asset_entries')]);
    setOptions(next);setAssets(files);
    if (resetRegion) {
      setRegionEpoch(next.layoutEpoch);
      const monitor=next.displays.find(item=>item.primary) ?? next.displays[0];
      if (monitor) setRegion({...monitor.bounds,width:Math.min(1280,monitor.bounds.width),height:Math.min(720,monitor.bounds.height)});
    }
  },[]);
  useEffect(() => { void refresh(true).then(()=>setStatus('本机工作区已就绪。')).catch(error=>setStatus(message(error))); }, [refresh]);
  useEffect(() => {
    let live = true;
    const listener = getCurrentWebviewWindow().listen<string>('aitsnap-shortcut-capture-result', ({payload}) => {
      if (!live) return;
      setStatus(payload);
      void refresh(false).catch(error => { if (live) setStatus(message(error)); });
    });
    void listener.catch(() => {});
    return () => {
      live = false;
      void listener.then(unlisten => unlisten(), () => {});
    };
  },[refresh]);
  useEffect(() => {
    let live=true;
    void invoke<SceneRevision[]>('scene_history').then(history => {
      if(live) setRevisions(history);
    }).catch(error => { if(live) setStatus(message(error)); });
    return () => { live=false; };
  }, []);
  useEffect(() => () => { if (view) URL.revokeObjectURL(view.url); }, [view]);

  const asset = assets.find(item => item.id === selected) ?? assets[0];
  const run = async (operation:()=>Promise<void>) => {
    if (busy) return;
    setBusy(true);
    try { await operation(); }
    catch (error) { setStatus(message(error)); }
    finally { setBusy(false); }
  };
  const saveOriginalCopy = (format:OriginalExportFormat, archiveSource?:LegacySettingsSource) => void run(async () => {
    if (!asset) return;
    const output = await invoke<ExportReceipt|null>('export_original_copy',{
      assetId:asset.id, sha256:asset.sha256, format, archiveSource,
    });
    setStatus(output ? '已导出原图副本 · '+format.toUpperCase()+' · '+output.bytes+' 字节。' : '已取消导出。');
  });
  const chooseRegion = (next:Rect) => { setRegion(next); setRegionEpoch(options.layoutEpoch); };
  const capture = () => void run(async () => {
    const result=await invoke<Asset|null>('capture_selected',{rect:region,context,layoutEpoch:regionEpoch});
    if (!result) {setStatus('已取消截图。');return;}
    setSelected(result.id);
    await refresh(false);
    setStatus('原图已保存到本机工作区。');
  });
  const addLayer = () => {
    if (!asset || layers.length >= 16) return;
    const factor=Math.min(1,canvas.width/asset.width,canvas.height/asset.height);
    setSelectedLayers([]);
    setLayers([...layers,{assetId:asset.id,x:0,y:0,
      width:Math.max(1,Math.round(asset.width*factor)),height:Math.max(1,Math.round(asset.height*factor))}]);
  };
  const changeLayerOptions = (index:number, change:Partial<LayerOptions>) => {
    setLayers(current=>current.map((layer,at)=>at===index?{...layer,options:{...(layer.options??defaultLayerOptions),...change}}:layer));
  };
  const moveLayer = (index:number, offset:number) => {
    const destination=index+offset;
    if (destination < 0 || destination >= layers.length || isLayerLocked(layers, index) || isLayerLocked(layers, destination)) return;
    const updated=layers.slice();
    [updated[index],updated[destination]]=[updated[destination],updated[index]];
    setLayers(updated);
    setSelectedLayers([]);
  };
  const saveRevision = () => void run(async () => {
    const revision=await invoke<SceneRevision>('save_scene_revision',{name:sceneName,scene});
    setRevisions(current=>[revision,...current]);
    setRevisionId(revision.id);
    setStatus('已保存场景版本。');
  });
  const openRevision = () => void run(async () => {
    const revision=revisions.find(item=>item.id===revisionId);
    if(!revision) return;
    const saved=await invoke<Scene>('open_scene_revision',{id:revision.id});
    setHistory(current => record(current, saved));
    setSelectedLayers([]);
    setSceneName(revision.name);
    setStatus('已载入场景版本。');
  });
  const openLegacyScene = (choice:LegacySceneChoice,batchId:string) => void run(async () => {
    const draft = await invoke<{name:string; scene:Scene}|null>('review_legacy_scene',{choice,batchId});
    if (!draft) {
      setStatus('已取消打开归档场景。');
      return;
    }
    setHistory(current=>record(current,draft.scene));
    setSelectedLayers([]);
    setSceneName(draft.name);
    setView(null);
    setStatus('旧场景已打开为草稿，可撤销或保存为新版本。');
  });
  const render = () => void run(async () => {
    const png=await invoke<ArrayBuffer>('render_preview',{scene});
    setView({url:URL.createObjectURL(new Blob([png],{type:'image/png'})),scene});
    setStatus('预览已生成。');
  });
  const save = () => void run(async () => {
    const output = await invoke<ExportReceipt|null>('export_png',{scene});
    setStatus(output ? '已导出 PNG。'+output.width+' × '+output.height+'，'+output.bytes+' 字节。' : '已取消导出。');
  });

  return <div className="workbench-shell">
    <WorkbenchTitlebar busy={busy} onRefresh={()=>void run(async()=>{
      await refresh(true);
      setStatus('显示器已刷新。');
    })} onError={error=>setStatus(message(error))}/>
    <main>
      <section id="capture-pane" className="pane" aria-label="截图区域" tabIndex={-1}>
        <h1>截图区域</h1>
        <Layout key={options.layoutEpoch} items={options.displays} chosen={region} onSelect={chooseRegion}/>
        <div className="monitors">{options.displays.map((display,index)=>
          <button type="button" key={display.id} onClick={()=>chooseRegion(display.bounds)}>
            {index+1} · {display.bounds.width} × {display.bounds.height}{display.primary?' · 主屏':''}
          </button>)}</div>
        <NumericRect value={region} change={chooseRegion} disabled={busy||regionEpoch!==options.layoutEpoch}/>
        <label>上下文（可选）<input maxLength={256} value={context} onChange={event=>editContext(event.target.value)}/></label>
        <button type="button" className="primary" disabled={busy||!options.displays.length||regionEpoch!==options.layoutEpoch||region.width<1||region.height<1}
          onClick={capture}>截取所选区域</button>
        <button type="button" disabled={busy||!options.clipboardCaptureId} onClick={()=>void run(async()=>{
          await invoke('copy_latest_capture',{captureId:options.clipboardCaptureId});setStatus('本次截图已复制到剪贴板。');})}>复制本次截图</button>
        <CaptureControls disabled={busy} onSelection={setControlSelection} legacyStartup={legacyStartup}
          layoutEpoch={options.layoutEpoch} legacyShortcuts={legacyShortcuts}/>
        <label className="appearance-choice">界面主题<select value={preferredTheme}
          onChange={event => selectAppearance(themePreference(event.target.value))}>
          <option value="system">跟随系统</option>
          <option value="light">浅色</option>
          <option value="dark">深色</option>
        </select></label>
        <LegacySettingsMigration disabled={busy} beginContextReview={beginContextReview}
          onTheme={selectAppearance} onShortcutDraft={groups=>setLegacyShortcuts([...groups])}
          canExportOriginal={!!asset} onExportOriginal={(source, format) => saveOriginalCopy(format, source)}
          beginReportLayoutReview={expected=>reportLayoutDraft.beginReview(expected,setReportLayout)}
          onSuggestWordName={source=>{setLegacyWordName(source);setStatus("已将文件名建议带到 Word 报告草稿。");}}
          onPreferencesApplied={async (revision, startup)=>{
          if (startup !== undefined) setLegacyStartup({revision, value:startup});
          await refresh(false);
        }} onProfileSaved={cueId=>{
          if (cueId) {
            // Allocate the ticket before React delivers the cue to the batch pane.
            setLegacyProfileCue(profileLoadOrder.cue(cueId));
          }
          setImportedProfileCount(value=>value+1);
        }}/>
        <LiveCapturePreview rect={region} epoch={regionEpoch} preferredFps={options.preferredPreviewFps}
          disabled={busy||!options.displays.length||regionEpoch!==options.layoutEpoch}/>
        <CaptureBatchPane rect={region} selectionEpoch={regionEpoch} layoutEpoch={options.layoutEpoch}
          context={context} disabled={busy} controlSelection={controlSelection}
          importedProfileCount={importedProfileCount} legacyProfileCue={legacyProfileCue}
          profileLoadOrder={profileLoadOrder} onAssetsSaved={()=>refresh(false)}/>
        <h2>原图</h2>
        <button type="button" disabled={busy || !asset} onClick={() => void run(async () => {
          if (!asset) return;
          await invoke('copy_workspace_image', {source: {kind: 'original', assetId: asset.id}});
          setStatus('所选原图已复制到剪贴板。');
        })}>复制所选原图</button>
        <label>原图导出格式<select aria-label="原图导出格式" value={originalExportFormat} disabled={busy || !asset}
          onChange={event => setOriginalExportFormat(event.target.value as OriginalExportFormat)}>
          <option value="png">PNG（原样）</option>
          <option value="jpeg">JPEG（白底）</option>
          <option value="bmp">BMP</option>
        </select></label>
        <button type="button" disabled={busy || !asset} onClick={() => saveOriginalCopy(originalExportFormat)}>另存原图副本</button>
        <div className="assets">{assets.length ? assets.map(entry=>
          <button type="button" aria-pressed={entry.id===asset?.id} key={entry.id} onClick={()=>setSelected(entry.id)}>
            {entry.context||'截图'} · {entry.width} × {entry.height}
          </button>) : <p>工作区还没有截图。</p>}</div>
      </section>
      <section id="scene-pane" className="pane scene" aria-label="合成" tabIndex={-1}>
        <h2>场景合成</h2>
        <LegacySceneImport disabled={busy} openDraft={openLegacyScene}/>
        <div className="preview">
          {view?.scene===scene ? <img src={view.url} alt="场景合成预览"/> : asset ? <AssetThumbnail asset={asset}/> : <span>添加原图以创建场景。</span>}
        </div>
        <div className="canvas">
          <label>画布宽度<input type="number" min={1} max={4096} disabled={busy} value={canvas.width}
            onChange={event => { const width = Math.trunc(event.target.valueAsNumber || 0); editScene(current => ({...current, width})); }}/></label>
          <label>画布高度<input type="number" min={1} max={4096} disabled={busy} value={canvas.height}
            onChange={event => { const height = Math.trunc(event.target.valueAsNumber || 0); editScene(current => ({...current, height})); }}/></label>
          <button type="button" disabled={busy||!asset||layers.length>=16||canvas.width<1||canvas.height<1}
            onClick={addLayer}>加入所选原图</button>
        </div>
        <div className="canvas">
          <label>画布背景<select value={background ? 'solid' : 'transparent'} disabled={busy}
            onChange={event => {
              const choice = event.target.value === 'solid' ? [255, 255, 255, 255] as Background : undefined;
              editScene(current => ({...current, background: choice}));
            }}>
            <option value="transparent">透明</option>
            <option value="solid">纯色</option>
          </select></label>
          {background && <label>背景颜色<input type="color" value={colorField(background)} disabled={busy}
            onChange={event => {
              const color = readColor(event.target.value);
              editScene(current => ({...current, background: color}));
            }}/></label>}
          <button type="button" disabled={busy || history.past.length === 0} onClick={() => restore(undo)}>撤销</button>
          <button type="button" disabled={busy || history.future.length === 0} onClick={() => restore(redo)}>重做</button>
        </div>
        {layers.length > 1 && <div className="canvas">
          <button type="button" disabled={busy || !selectionEditable || selection.length < 2}
            onClick={() => setLayers(layers => groupSelection(layers, selectedLayers, true))}>组合所选图层</button>
          <button type="button" disabled={busy || !selectionEditable ||
              !selectedLayers.some(index => layers[index]?.options?.groupId !== undefined)}
            onClick={() => setLayers(layers => groupSelection(layers, selectedLayers, false))}>取消组合</button>
          <label>对齐和分布<select value={placement} disabled={busy}
            onChange={event => setPlacement(event.target.value as Placement)}>
            {placements.map(([action, label]) => <option key={action} value={action}>{label}</option>)}
          </select></label>
          <button type="button" disabled={busy || !canPlace}
            onClick={() => setLayers(layers => placeSelection(layers, selectedLayers, placement))}>调整位置</button>
        </div>}
        <ol className="layers">{layers.map((layer,index)=>{
          const layerOptions=layer.options??defaultLayerOptions;
          const source=assets.find(item=>item.id===layer.assetId);
          const layerLocked = busy || isLayerLocked(layers, index);
          return <li key={index}>
          <div><strong>图层 {index+1}</strong> {layerOptions.groupId !== undefined && <span>组 {layerOptions.groupId}</span>}
            <div className="actions">
              {layers.length > 1 && <label className="check"><input type="checkbox" disabled={busy}
                aria-label={'选取图层 ' + (index+1)} checked={selectedLayers.includes(index)}
                onChange={() => setSelectedLayers(selected => toggleSelection(layers, selected, index))}/>选取</label>}
              <button type="button" disabled={layerLocked||index===0||isLayerLocked(layers, index-1)} aria-label={'图层 '+(index+1)+' 上移'} onClick={()=>moveLayer(index,-1)}>上移</button>
              <button type="button" disabled={layerLocked||index===layers.length-1||isLayerLocked(layers, index+1)} aria-label={'图层 '+(index+1)+' 下移'} onClick={()=>moveLayer(index,1)}>下移</button>
              <button type="button" disabled={layerLocked}
                onClick={() => setLayers(layers => fitLayer(layers, index, canvas))}>适配画布</button>
              <button type="button" disabled={layerLocked} onClick={() => {
                setSelectedLayers([]);
                setLayers(layers => layers.filter((_, i) => i !== index));
              }}>移除图层</button>
            </div>
          </div>
          <NumericRect value={layer} disabled={layerLocked}
            change={rect => setLayers(layers => resizeLayer(layers, index, rect))}/>
          <details className="layer-options">
            <summary>图层选项</summary>
            <label className="check"><input type="checkbox" disabled={busy} checked={layerOptions.visible}
              onChange={event=>changeLayerOptions(index,{visible:event.target.checked})}/>显示图层</label>
            <label className="check"><input type="checkbox" disabled={busy} checked={layerOptions.locked}
              onChange={event=>changeLayerOptions(index,{locked:event.target.checked})}/>锁定图层</label>
            <label>旋转角度<input type="number" min={-360} max={360} value={layerOptions.rotateDegrees} disabled={layerLocked}
              onChange={event=>changeLayerOptions(index,{rotateDegrees:Math.max(-360,Math.min(360,Math.trunc(event.target.valueAsNumber||0)))})}/></label>
            <label className="check"><input type="checkbox" checked={layerOptions.preserveAspect} disabled={layerLocked}
              onChange={event=>changeLayerOptions(index,{preserveAspect:event.target.checked})}/>保持裁切区域比例</label>
            {source&&<label className="check"><input type="checkbox" checked={Boolean(layerOptions.crop)} disabled={layerLocked}
              onChange={event=>changeLayerOptions(index,{crop:event.target.checked?{x:0,y:0,width:source.width,height:source.height}:null})}/>裁切原图</label>}
            {layerOptions.crop&&<NumericRect value={layerOptions.crop} disabled={layerLocked}
              change={crop=>changeLayerOptions(index,{crop:{...crop,x:Math.max(0,crop.x),y:Math.max(0,crop.y)}})}/>}
            <label>原图缺失时<select disabled={layerLocked} value={layerOptions.missingSource}
              onChange={event=>changeLayerOptions(index,{missingSource:event.target.value as MissingSource})}>
              <option value="fail">停止并提示</option>
              <option value="skip">跳过该图层</option>
              <option value="placeholder">显示占位色</option>
            </select></label>
          </details>
        </li>;})}</ol>
        <div className="actions">
          <button type="button" disabled={busy||!layers.length} onClick={render}>生成合成预览</button>
          <button type="button" disabled={busy || !layers.length} onClick={() => void run(async () => {
            const epoch = await invoke<number>('open_scene_output', {scene});
            const session = {epoch};
            activeOutput.current = {session, published: scene};
            setOutputSession(session);
            setStatus('已打开独立场景预览。');
          })}>独立场景预览</button>
          <button type="button" disabled={busy || !layers.length} onClick={() => void run(async () => {
            await invoke('copy_workspace_image', {source: {kind: 'scene', scene}});
            setStatus('当前合成场景已复制到剪贴板。');
          })}>复制当前场景</button>
          <button type="button" className="primary" disabled={busy||!layers.length} onClick={save}>导出 PNG</button>
        </div>
        <div className="scene-history">
          <label>场景名称<input maxLength={128} value={sceneName} disabled={busy} onChange={event=>setSceneName(event.target.value)}/></label>
          <button type="button" disabled={busy||!layers.length||!sceneName.trim()} onClick={saveRevision}>保存场景版本</button>
          {revisions.length>0&&<>
            <label>已保存场景<select disabled={busy} value={revisionId} onChange={event=>setRevisionId(event.target.value)}>
              <option value="">选择一个版本</option>
              {revisions.map(revision=><option key={revision.id} value={revision.id}>
                {revision.name} · {new Date(revision.savedAtUnixMs).toLocaleString()}
              </option>)}
            </select></label>
            <button type="button" disabled={busy||!revisionId} onClick={openRevision}>载入场景版本</button>
          </>}
        </div>
      </section>
      <WordReportPane asset={asset} scene={scene} layout={reportLayout} legacyWordName={legacyWordName}
        onLegacyWordNameUsed={source=>setLegacyWordName(current=>current===source?null:current)}
        onLayoutChange={value=>reportLayoutDraft.replace(value,setReportLayout)} onQueueDraft={reportLayoutDraft.invalidate}/>
    </main>
    <footer role="status">{status}</footer>
  </div>;
}

const root=document.getElementById('app');
const output = new URLSearchParams(window.location.search).get('output');
if (root) {
  const page = output === 'scene-output' ? <SceneOutputWindow/> : output === 'region-output' ? <RegionOutputWindow/> : <App/>;
  createRoot(root).render(page);
}
