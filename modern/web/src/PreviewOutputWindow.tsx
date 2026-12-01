// SPDX-License-Identifier: Apache-2.0
import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';

export function SceneOutputWindow() {
  const [image, setImage] = useState('');
  const [status, setStatus] = useState('正在读取场景…');

  useEffect(() => {
    let live = true;
    let revision = 0;
    let frameUrl = '';
    let timer: ReturnType<typeof setTimeout> | undefined;
    const read = async () => {
      try {
        const bytes = await invoke<ArrayBuffer>('read_scene_output', {previous: revision});
        if (!live) return;
        if (bytes.byteLength > 4) {
          revision = new DataView(bytes).getUint32(0, true);
          const next = URL.createObjectURL(new Blob([bytes.slice(4)], {type: 'image/png'}));
          if (frameUrl) URL.revokeObjectURL(frameUrl);
          frameUrl = next;
          setImage(next);
          setStatus('');
        }
        timer = setTimeout(() => void read(), 350);
      } catch (error) {
        if (live) setStatus(typeof error === 'string' ? error : '场景预览不可用。');
      }
    };
    void read();
    return () => {
      live = false;
      if (timer !== undefined) clearTimeout(timer);
      if (frameUrl) URL.revokeObjectURL(frameUrl);
    };
  }, []);

  return <main className="output-window">
    {image && <img src={image} alt="已保存原图的场景预览"/>}
    {status && <p role="status">{status}</p>}
  </main>;
}

type Region = { id: number; width: number; height: number; intervalMs: number };

export function RegionOutputWindow() {
  const [region, setRegion] = useState<Region | null>(null);
  const [status, setStatus] = useState('正在读取选定区域…');
  const canvas = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    let live = true;
    invoke<Region>('region_output_info').then(value => {
      if (live) setRegion(value);
    }).catch(error => {
      if (live) setStatus(typeof error === 'string' ? error : '区域预览不可用。');
    });
    return () => { live = false; };
  }, []);

  useEffect(() => {
    if (!region) return;
    let live = true;
    let drawn = false;
    const expires = performance.now() + 120_000;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const clear = () => {
      canvas.current?.getContext('2d')?.clearRect(0, 0, region.width, region.height);
    };
    const stop = (reason: string) => {
      live = false;
      if (timer !== undefined) clearTimeout(timer);
      clear();
      setStatus(reason);
      void invoke('stop_live_preview', {id: region.id}).catch(() => {});
    };
    const blur = () => {
      if (drawn) stop('预览窗口失去焦点。请关闭并重新确认。');
    };
    const read = async () => {
      if (!live) return;
      if (performance.now() >= expires) {
        stop('区域预览已到时。请关闭并重新确认。');
        return;
      }
      if (!document.hasFocus()) {
        timer = setTimeout(() => void read(), 200);
        return;
      }
      try {
        const frame = await invoke<ArrayBuffer>('read_live_preview', {id: region.id});
        if (!live) return;
        if (!document.hasFocus()) {
          stop('预览窗口失去焦点。请关闭并重新确认。');
          return;
        }
        if (frame.byteLength) {
          if (frame.byteLength !== region.width * region.height * 4) throw new Error('Bad preview frame');
          const ctx = canvas.current?.getContext('2d');
          if (!ctx) throw new Error('Preview surface unavailable');
          ctx.putImageData(new ImageData(new Uint8ClampedArray(frame), region.width, region.height), 0, 0);
          drawn = true;
          setStatus('');
        }
        timer = setTimeout(() => void read(), region.intervalMs);
      } catch (error) {
        if (live) stop(typeof error === 'string' ? error : '区域预览不可用。');
      }
    };
    window.addEventListener('blur', blur);
    void read();
    return () => {
      live = false;
      if (timer !== undefined) clearTimeout(timer);
      window.removeEventListener('blur', blur);
      void invoke('stop_live_preview', {id: region.id}).catch(() => {});
    };
  }, [region]);

  return <main className="output-window">
    {region && <canvas ref={canvas} width={region.width} height={region.height} aria-label="已获准区域的实时预览"/>}
    {status && <p role="status">{status}</p>}
  </main>;
}
