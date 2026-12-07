# Modern 产品实现基线（0.1.0-rc.2）

基线来源：开发 main 83547138a0bdc8983cc4e4d8bea5688a706ff0b9；Modern 版本 0.1.0-rc.2（modern/src-tauri/tauri.conf.json）。
技术栈：Tauri 2.13 + React 19 + Rust；PRODUCT/UI/PLATFORM/HOST 四层边界；WebView2 运行时；WebView 不是独立交付。
参考：modern/README.md、modern/WORD-REPORTS.md、docs/ARCHITECTURE-INDEX.md、AITSNAP-MODERN-ENGINEERING-QUALIFICATION-001 证据。

## 现有产品形态

- 单页工作台三段式：截图区域 / 场景合成 / Word 报告，纵向排列的表单式页面；顶部仅窗口控制与“刷新显示器”。
  - 证据：modern/web/src/main.tsx（CaptureControls/CaptureBatchPane/WordReportPane 组合）、WorkbenchTitlebar.tsx。
- 无三栏工作台、无源卡片、无独立功能页面、无状态栏；显示器仅以按钮列表和简化示意图呈现。
  - 证据：modern/web/src/CaptureControls.tsx。
- 区域：输入物理像素矩形或在示意图上拖选；负坐标支持；保存采集配置（区域+显示布局+DPI）；显示拓扑变化需重新核对。
  - 证据：CaptureControls.tsx、project-core/capture_profiles.rs、captureProfileLoad.ts。
- 多区域采集：加入选区、批次输出（保存/复制/两者）、启用区域、采集、批次记录（只复制也记录）；无历史批次重排/重渲染入口。
  - 证据：CaptureBatchPane.tsx、project-core/capture_batches.rs、batch.rs。
- 热键：主/备用键 + 保存原图/复制一张/保存并复制三组（各含主/备用），需绑定已保存采集配置；可开启“按键直接打开原生采集确认”；暂停/重试注册。
  - 证据：modern/src-tauri/src/hotkey.rs、CaptureControls.tsx。
- 截图：按钮或热键；采集前原生确认（区域/尺寸）；复制前原生确认（来源与摘要）；窗口临时隐藏；无托盘菜单中的三种截图动作（仅主/备用键组）。
  - 证据：main.rs（确认对话框）、hotkey.rs、CaptureControls.tsx。
- 实时预览：1/2/5 FPS，需限时授权（≤2 分钟），独立预览窗口可选；按帧定时采样 GDI，无 DXGI。
  - 证据：modern/src-tauri/src/preview.rs、LiveCapturePreview.tsx、PreviewOutputWindow.tsx、capture-core/win32.rs。
- 场景：图层列表 + 数值表单；裁切/旋转/锁定/分组/对齐/分布/适配画布/背景/撤销重做；保存版本与重开校验；独立预览；导出 PNG。
  - 证据：modern/web/src/main.tsx（场景段）、sceneLayout.ts、project-core/scenes.rs、preview/output.rs。
  - 无画布拖动/缩放/多选操纵（拖拽仅用于显示器示意图选区）。
- 场景历史：保存的版本可载入；无“从历史批次重渲染”的完整工作流。
  - 证据：scenes.rs、main.tsx 场景历史控件。
- Word：原图/场景快照入报告、标题/说明、创建/追加、单列/两列表、每日目标、旧批次日期、队列/取消/归档、失败可重试、UNCERTAIN 只读核对、恢复。
  - 证据：modern/src-tauri/src/word_report.rs、word_worker.rs、project-core/word.rs、WordReportPane.tsx。
- 旧版迁移：aitsnap-legacy-import.exe 导入 settings/batch/scene/context/event/report-history/daily-index；设置预览/应用/回滚；场景模板迁移为草稿。
  - 证据：project-core/legacy.rs、legacy/*.rs、LegacySettingsMigration.tsx、LegacySceneImport.tsx。
- 外观：跟随系统/浅/深；中文界面（无 English UI）；主题不改变截图输出。
  - 证据：modern/web/src/appearance.ts、chrome.rs。
- 托盘：打开、主/备用键动作、暂停热键、退出；无配置/场景切换、无迷你窗、无打开输出目录、无报告队列入口。
  - 证据：chrome.rs:942-967。
- 无迷你截图窗口；无 CLI/本地管道运行时事件入口；无上下文/序列目录运行时；无用户自定义文件名模板（仅旧版归档建议）。
  - 证据：源码检索无 mini/cli/pipe/DXGI；export_naming.rs 仅 legacy 建议。

## 已有安全与完整性优势（保留）

- 原图不可变、资产摘要校验、不覆盖写、工作区隔离（--workspace-dir / 独立工作区）。
- 采集/复制/执行前原生确认与显式授权；预览限时；暂停状态零触发（资格专项实测）。
- Word 队列持久、失败可重试、未知不重放、恢复副本、只读核对。
- 公开 Apache-2.0、公开锁依赖、可同源重建（非逐字节，24 字节打包标记差异）。
