# AITSnap Modern candidate

AITSnap Modern is an independently buildable React and Tauri candidate for x64 Windows 10/11. It uses the public AITSnap license and Rust crates. The existing Qt application, Qt5 and Qt6 presets, installers, and `v0.10.1` stay in their original locations.

## 本机试用

1. 刷新显示器，从示意图拖出大致区域，或输入物理像素坐标。负坐标可用于位于主屏左侧或上方的显示器。
2. 选定范围后，可确认限时实时预览，选择每秒 1、2 或 5 帧，也可打开独立区域预览。AITSnap 窗口应移到预览范围外。正式截图需单独确认。获取正式截图时，应用暂时隐藏自己的可见窗口。
3. 将原图添加到场景。图层可裁切、旋转、锁定、分组、对齐、等距分布或适配画布。可设置透明或纯色背景，撤销或重做当前编辑，并保存可重开的场景版本。独立场景预览随当前编辑更新，导出 PNG 不覆盖已有文件。
4. 在「热键和托盘」设置主热键、备用热键及其动作。另有保存原图、复制一张、保存并复制三组，每组可为同一已保存的采集配置选择主键和备用键。勾选并保存设置后启用该组。分组热键准备选区和输出方式，保留当前前台窗口。切回工作台核对选区、选择复制区域并通过原生对话框确认后采集。设置内也可以调整通知区域行为和暂停全局热键。

## Local use

Refresh the monitor layout, choose a rectangle in physical pixels, and confirm just before capture. A separate consent opens a region preview for up to two minutes at up to 1, 2 or 5 frames per second. The preview can run in the workbench or its own window. Keep all AITSnap windows outside the rectangle and the active preview focused. A normal capture temporarily hides visible AITSnap windows.

Add saved originals to a scene. Crop, rotate, lock, reorder, align or group layers, distribute them evenly, choose a background, or undo and redo edits. The detached scene viewer follows the current layout using stored originals. Save an editable revision or export to a new local PNG. Reopening a revision checks the original image digests.

Open Capture Controls to configure the primary and secondary shortcuts, pause shortcuts, or restore the workbench from the tray. The Save, Copy, and Save and Copy groups each accept a primary and alternate shortcut for one saved capture profile. Explicitly enable a group and save the settings before using it. A grouped shortcut prepares the profile and output route while keeping the current foreground window. Return to the workbench to review the regions, choose the copy region if needed, and confirm capture. The tray can keep the workbench hidden on launch or minimize and can exit the app. Copy opens a native confirmation with the selected source and a digest of the prepared frame.

## Save a copy of an original / 另存原图副本

Select a saved original, choose PNG, JPEG or BMP in the original export format field, and click **另存原图副本**. Confirm the destination in the Windows Save As dialog. PNG preserves the stored bytes. BMP preserves transparency. JPEG uses a white background and quality 90. Choose a new destination name because export refuses to overwrite existing files.

An imported settings archive can suggest its original format and a valid literal filename when the **原图副本的归档导出建议** panel is available. Select **按归档建议另存所选原图** to review the suggestion in Save As. For a template that needs unavailable capture-time context, Save As can suggest the verified historical basename of a selected imported original. Otherwise it uses the displayed default suggestion. Keep or change the suggested filename in the dialog.

选中已保存的原图，在「原图导出格式」中选择 PNG、JPEG 或 BMP，点击「另存原图副本」。在 Windows 另存为对话框中确认路径。PNG 保留原图字节，BMP 保留透明度，JPEG 使用白底和质量 90。请选用新文件名，导出会拒绝覆盖现有文件。

旧设置归档含受支持的导出偏好时，可以在「原图副本的归档导出建议」中查看格式和文件名。点击「按归档建议另存所选原图」再确认路径。模板需要的捕获上下文缺失时，另存为可为通过校验的所选导入原图建议历史文件名。其他情况使用界面显示的默认建议，可在对话框中修改。

## Batch capture / 多区域采集

Add physical rectangles from the display map to a capture batch. Choose whether to keep originals, copy one selected region to the clipboard, or do both. A saved profile retains the full display layout. After the display layout changes, review the physical rectangles and confirm the new layout before capture. Batch history records selected rectangles and digests, plus completion or interruption. The copy-only route writes its history without saving an image.

把选区加入多区域采集，选择保存原图、复制一个区域，或同时保存和复制。采集配置保留保存时的显示布局。显示布局变化后，先检查各区域的物理坐标，再确认使用当前布局。批次记录保留已选区域、摘要和处理结果。只复制的批次不会保存图像。

## Build

From this directory, run `npm --prefix web ci`, then `npm --prefix web run build`. With the Windows MSVC toolchain, run `cargo build --manifest-path src-tauri/Cargo.toml --release --locked`. Both dependency locks use the public registries and no private input packages. With both caches populated, add `--offline` to npm and Cargo. A console can specify an existing isolated directory using `aitsnap-modern.exe --workspace-dir <local-directory>`.

Code and sample names come from this public repository and its own new implementation. Apache-2.0 applies to AITSnap source. React, Tauri and the locked transitive packages retain their respective licenses. Copies packaged with Modern contain `LICENSE.txt`. [AITSnap License](https://github.com/JerrySkywalker/aitsnap/blob/b855729024f7ae8c96d4fed09dc16a00ce62435b/LICENSE)

The candidate requires a supported Windows WebView2 runtime provisioned separately. Win7 SP1 x86/x64 continues with the Qt5 route. Windows Insiders evidence, stable Windows, physical DPI/monitor changes, Explorer restart, Word compatibility, installer tests and signature each have their own verification scope. [Microsoft WebView2 support](https://learn.microsoft.com/microsoft-edge/webview2/) · [Tauri Windows install options](https://v2.tauri.app/distribute/windows-installer/)
## Word reports / Word 报告

Queue original images and rendered scenes, then select a local DOCX to create or append. Word automation uses the installed Windows Office application. Capture and PNG export remain available without Office. An append preserves the original in a same-folder recovery copy. An uncertain job can inspect the saved marker through the native file dialog without replaying insertion. [Full Word report guide](WORD-REPORTS.md)

原图和场景快照可按顺序加入报告，在原生对话框中选择本机 DOCX。Word 报告需要已安装的 Windows Word，截图和 PNG 导出独立可用。追加会在原目录保留恢复副本。报告状态不确定时可重新选择同一文档，只读核对已保存标记。[完整 Word 操作说明](WORD-REPORTS.md)

## Legacy migration / 旧工作区迁移

The Windows x64 candidate includes aitsnap-legacy-import.exe. It imports selected old files into a new workspace and reports the original and imported file hashes. See LEGACY-IMPORT.md in the installation or portable directory. [Migration guide in the source tree](src-tauri/project-core/LEGACY-IMPORT.md)

Windows x64 候选包含独立迁移工具 aitsnap-legacy-import.exe。将选定的旧文件导入新工作区后，可核对原件与导入文件的摘要。打开显式工作区后，可在截图区域的「迁移已归档的旧设置」中预览并应用支持的偏好。操作步骤见安装或便携目录中的 LEGACY-IMPORT.md。[源码中的迁移说明](src-tauri/project-core/LEGACY-IMPORT.md)

### Confirmed capture shortcuts

Each Save, Copy and Save and Copy shortcut group can opt in to open native capture confirmation directly from its registered primary or alternate key. The binding refers to a saved capture profile revision. Copy and Save and Copy also require an enabled region in that profile. The current display layout must agree with the saved layout. The operator reviews the physical regions and output before capture. Older settings without this opt-in continue to prepare the selected profile for review in the workbench.

保存、复制、保存并复制的每组主键和备用键均可选择直接打开原生采集确认。先选择已保存的采集配置版本。复制类操作还须指定一个已启用的区域。布局变化后需在工作台重新核对配置。原生对话框确认后才读取像素。未启用此选项的旧设置继续载入采集配置供核对。
