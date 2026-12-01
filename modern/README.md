# AITSnap Modern candidate

AITSnap Modern is an independently buildable React and Tauri candidate for x64 Windows 10/11. It uses the public AITSnap license and Rust crates. The existing Qt application, Qt5 and Qt6 presets, installers, and `v0.10.1` stay in their original locations.

## 本机试用

1. 刷新显示器，从示意图拖出大致区域，或输入物理像素坐标。负坐标可用于位于主屏左侧或上方的显示器。
2. 选定范围后，可确认限时实时预览，选择每秒 1、2 或 5 帧，也可打开独立区域预览。AITSnap 窗口应移到预览范围外。正式截图需单独确认。获取正式截图时，应用暂时隐藏自己的可见窗口。
3. 将原图添加到场景。图层可裁切、旋转、锁定、分组、对齐、等距分布或适配画布。可设置透明或纯色背景，撤销或重做当前编辑，并保存可重开的场景版本。独立场景预览随当前编辑更新，导出 PNG 不覆盖已有文件。
4. 已登记热键打开工作台。如果 Ctrl+Shift+F8 被占用，释放后可在工作台重试。剪贴板操作需要从界面主动触发。程序在收到退出请求后释放本机资源。

## Local use

Refresh the monitor layout, choose a rectangle in physical pixels, and confirm just before capture. A separate consent opens a region preview for up to two minutes at up to 1, 2 or 5 frames per second. The preview can run in the workbench or its own window. Keep all AITSnap windows outside the rectangle and the active preview focused. A normal capture temporarily hides visible AITSnap windows.

Add saved originals to a scene. Crop, rotate, lock, reorder, align or group layers, distribute them evenly, choose a background, or undo and redo edits. The detached scene viewer follows the current layout using stored originals. Save an editable revision or export to a new local PNG. Reopening a revision checks the original image digests.

The tray opens the workbench or exits. Ctrl+Shift+F8 opens the workbench when registration succeeds. If the shortcut is in use, release it and retry registration from the workbench. The Copy action for the selected original, latest capture or current scene opens a native confirmation for those exact pixels.

## Batch capture / 多区域采集

Add physical rectangles from the display map to a capture batch. Choose whether to keep originals, copy one selected region to the clipboard, or do both. A saved profile retains the full display layout. After the display layout changes, review the physical rectangles and confirm the new layout before capture.

把选区加入多区域采集，选择保存原图、复制一个区域，或同时保存和复制。采集配置保留保存时的显示布局。显示布局变化后，先检查各区域的物理坐标，再确认使用当前布局。

## Build

From this directory, run `npm --prefix web ci`, then `npm --prefix web run build`. With the Windows MSVC toolchain, run `cargo build --manifest-path src-tauri/Cargo.toml --release --locked`. Both dependency locks use the public registries and no private input packages. With both caches populated, add `--offline` to npm and Cargo. A console can specify an existing isolated directory using `aitsnap-modern.exe --workspace-dir <local-directory>`.

Code and sample names come from this public repository and its own new implementation. Apache-2.0 applies to AITSnap source. React, Tauri and the locked transitive packages retain their respective licenses. Copies packaged with Modern contain `LICENSE.txt`. [AITSnap License](https://github.com/JerrySkywalker/aitsnap/blob/b855729024f7ae8c96d4fed09dc16a00ce62435b/LICENSE)

The candidate requires a supported Windows WebView2 runtime provisioned separately. Win7 SP1 x86/x64 continues with the Qt5 route. Windows Insiders evidence, stable Windows, physical DPI/monitor changes, Explorer restart, Word compatibility, installer tests and signature each have their own verification scope. [Microsoft WebView2 support](https://learn.microsoft.com/microsoft-edge/webview2/) · [Tauri Windows install options](https://v2.tauri.app/distribute/windows-installer/)
## Word reports / Word 报告

Queue original images and rendered scenes, then select a local DOCX to create or append. Word automation uses the installed Windows Office application. Capture and PNG export remain available without Office. An append preserves the original in a same-folder recovery copy. An uncertain job can inspect the saved marker through the native file dialog without replaying insertion. [Full Word report guide](WORD-REPORTS.md)

原图和场景快照可按顺序加入报告，在原生对话框中选择本机 DOCX。Word 报告需要已安装的 Windows Word，截图和 PNG 导出独立可用。追加会在原目录保留恢复副本。报告状态不确定时可重新选择同一文档，只读核对已保存标记。[完整 Word 操作说明](WORD-REPORTS.md)

## Legacy migration / 旧工作区迁移

The Windows x64 candidate includes aitsnap-legacy-import.exe. It imports selected old files into a new workspace and reports the original and imported file hashes. See LEGACY-IMPORT.md in the installation or portable directory. [Migration guide in the source tree](src-tauri/project-core/LEGACY-IMPORT.md)

Windows x64 候选包含独立迁移工具 aitsnap-legacy-import.exe。将选定的旧文件导入新工作区后，可核对原件与导入文件的摘要。操作步骤见安装或便携目录中的 LEGACY-IMPORT.md。[源码中的迁移说明](src-tauri/project-core/LEGACY-IMPORT.md)
