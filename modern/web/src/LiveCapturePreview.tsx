// SPDX-License-Identifier: Apache-2.0
import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';

export type CaptureRect = { x:number; y:number; width:number; height:number };
type Rate = 'low' | 'standard' | 'smooth';
const interval: Record<Rate, number> = {low: 1000, standard: 500, smooth: 200};
type Active = { id:number; rect:CaptureRect; epoch:number; rate:Rate };

export function LiveCapturePreview({rect, epoch, disabled, preferredFps}: {
  rect:CaptureRect;
  epoch:number;
  disabled:boolean;
  preferredFps:number;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [preview,setPreview] = useState<Active|null>(null);
  const [starting,setStarting] = useState(false);
  const preferred: Rate = preferredFps === 1 ? 'low' : preferredFps === 5 ? 'smooth' : 'standard';
  const [rateSelection, setRateSelection] = useState<{defaultRate:Rate; applied:Rate} | null>(null);
  const rate = rateSelection?.defaultRate === preferred ? rateSelection.applied : preferred;
  const [detached,setDetached] = useState(false);
  const [status,setStatus] = useState('');
  const current = preview?.rect === rect && preview.epoch === epoch;
  const stop = () => setPreview(null);

  useEffect(() => {
    if (preview && !current) {
      setStatus('截图区域已变化。请重新确认实时预览。');
      setPreview(null);
    }
  }, [preview,current]);

  useEffect(() => {
    if (!preview || !current) return;
    let live = true;
    let timer:ReturnType<typeof setTimeout>|undefined;
    const stopOnBlur = () => {
      setStatus('工作台失去焦点，实时预览已停止。');
      setPreview(null);
    };
    const draw = async () => {
      try {
        const pixels = await invoke<ArrayBuffer>('read_live_preview',{id:preview.id});
        if (!live) return;
        const {width,height} = preview.rect;
        if (pixels.byteLength) {
          if (pixels.byteLength!==width*height*4) throw new Error('Invalid native preview frame');
          const context = canvas.current?.getContext('2d');
          if (!context) throw new Error('Preview canvas unavailable');
          context.putImageData(new ImageData(new Uint8ClampedArray(pixels),width,height),0,0);
        }
        timer = setTimeout(()=>void draw(), interval[preview.rate]);
      } catch (error) {
        if (!live) return;
        setStatus(typeof error==='string'?error:'实时预览当前不可用。');
        setPreview(null);
      }
    };
    window.addEventListener('blur',stopOnBlur);
    void draw();
    return () => {
      live = false;
      if (timer!==undefined) clearTimeout(timer);
      window.removeEventListener('blur',stopOnBlur);
      void invoke('stop_live_preview',{id:preview.id}).catch(()=>{});
    };
  }, [preview,current]);

  const start = async () => {
    setStarting(true);
    setStatus('');
    try {
      const id = await invoke<number|null>('start_live_preview',{rect,layoutEpoch:epoch,rate,detached});
      if (id!==null && detached) setStatus('已打开独立区域预览。');
      else if (id!==null) setPreview({id,rect,epoch,rate});
    } catch (error) {
      setStatus(typeof error==='string'?error:'实时预览当前不可用。');
    } finally {
      setStarting(false);
    }
  };

  return <div className="live-capture-preview">
    {current&&preview ? <>
      <button type="button" onClick={stop}>停止实时预览</button>
      <canvas ref={canvas} width={preview.rect.width} height={preview.rect.height} aria-label="所选区域实时预览"/>
    </> : <>
      <label>预览速度<select value={rate} disabled={disabled || starting}
        onChange={event => setRateSelection({defaultRate:preferred, applied:event.target.value as Rate})}>
        <option value="low">低速 · 1 帧/秒</option>
        <option value="standard">标准 · 2 帧/秒</option>
        <option value="smooth">流畅 · 5 帧/秒</option>
      </select></label>
      <label className="check"><input type="checkbox" checked={detached} disabled={disabled || starting}
        onChange={event => setDetached(event.target.checked)}/>在独立窗口预览</label>
      <button type="button" disabled={disabled||starting} onClick={()=>void start()}>实时预览所选区域</button>
    </>}
    {status&&<p role="status">{status}</p>}
  </div>;
}
