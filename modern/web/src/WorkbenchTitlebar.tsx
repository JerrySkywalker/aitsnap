// SPDX-License-Identifier: Apache-2.0

import { useEffect, useRef, useState, type MouseEvent } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import appIcon from '../../src-tauri/icons/icon.ico';

type WindowAction = 'state' | 'drag' | 'minimize' | 'toggleMaximize' | 'close';
type Props = {
  busy: boolean;
  onRefresh: () => void;
  onError: (error: unknown) => void;
};

export function WorkbenchTitlebar({busy, onRefresh, onError}: Props) {
  const [maximized, setMaximized] = useState(false);
  const stateRequest = useRef(0);

  useEffect(() => {
    let live = true;
    const refreshState = () => {
      const request = ++stateRequest.current;
      void invoke<boolean>('workbench_window', {action: 'state'}).then(value => {
        if (live && request === stateRequest.current) setMaximized(value);
      }, () => {});
    };
    const subscription = getCurrentWindow().onResized(refreshState);
    void subscription.catch(() => {});
    refreshState();
    return () => {
      live = false;
      void subscription.then(unlisten => unlisten(), () => {});
    };
  }, []);

  const act = (action: WindowAction) => {
    const request = action === 'toggleMaximize' ? ++stateRequest.current : stateRequest.current;
    void invoke<boolean | null>('workbench_window', {action}).then(value => {
      if (typeof value === 'boolean' && request === stateRequest.current) setMaximized(value);
    }, onError);
  };
  const drag = (event: MouseEvent<HTMLElement>) => {
    if (event.button === 0 && event.detail === 1) act('drag');
  };
  const toggle = () => act('toggleMaximize');
  const maximizeLabel = maximized ? '还原' : '最大化';

  return <header className="top">
    <div className="top-identity" onMouseDown={drag} onDoubleClick={toggle}>
      <img src={appIcon} alt="" draggable={false}/>
      <strong>AITSnap Modern</strong>
      <span>多屏证据工作台</span>
    </div>
    <nav className="top-navigation" aria-label="工作台导航">
      <a href="#capture-pane">截图区域</a>
      <a href="#scene-pane">场景合成</a>
      <a href="#word-pane">Word 报告</a>
    </nav>
    <div className="top-drag" aria-hidden="true" onMouseDown={drag} onDoubleClick={toggle}/>
    <div className="top-actions">
      <button className="top-refresh" type="button" disabled={busy} onClick={onRefresh}>刷新显示器</button>
      <div className="top-window-buttons" role="group" aria-label="窗口控制">
        <button type="button" aria-label="最小化" title="最小化" onClick={()=>act('minimize')}>
          <span className="top-window-glyph minimize" aria-hidden="true"/>
        </button>
        <button type="button" aria-label={maximizeLabel} title={maximizeLabel} onClick={toggle}>
          <span className={'top-window-glyph '+(maximized ? 'restore' : 'maximize')} aria-hidden="true"/>
        </button>
        <button type="button" aria-label="关闭" title="关闭" onClick={()=>act('close')}>
          <span className="top-window-glyph close" aria-hidden="true"/>
        </button>
      </div>
    </div>
  </header>;
}
