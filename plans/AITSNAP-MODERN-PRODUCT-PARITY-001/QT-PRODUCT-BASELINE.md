# Qt 产品能力基线（v0.10.1）

基线来源：仓库 JerrySkywalker/aitsnap，Qt v0.10.1 = 提交 b855729024f7ae8c96d4fed09dc16a00ce62435b（本地 main 工作树实际 HEAD）。
技术栈：C++/Qt6.12 MSVC，core/adapters/desktop 分层；Qt5 Legacy 独立路线保留；CLI（aitsnap-cli.exe）与本地命名管道；Word COM 独立进程。
参考文档：docs/requirements/PRODUCT-REQUIREMENTS.md、docs/preview/OPERATOR-MANUAL.zh-CN.md、docs/architecture/*。

## 产品形态

- 三栏工作台：左侧源卡片（截图配置/区域/场景），中间显示器分布与区域示意，右侧下一次输出与预览；顶部含“迷你窗”入口与配置选择。
  - 证据：src/desktop/workspace_ui.cpp:42-47（标题行、迷你窗按钮、截图配置选择、新建配置）、QSplitter 布局；src/desktop/workspace_views.cpp（视图）。
- 独立功能页面：源/场景/批次与报告浏览、设置（常用/外观/保存与命名/Word/上下文/快捷键/托盘与自启）。
  - 证据：src/desktop/workspace_browser.cpp、workspace_commands.cpp、workspace_ui.cpp。
- 迷你截图窗：鼠标选动作并点击截图，关闭回托盘。
  - 证据：src/desktop/mini_capture_window.cpp、main_window.cpp:112/155、workspace_ui.cpp:44。
- 托盘菜单：打开设置、迷你截图窗、区域编辑、三种截图动作、切换截图配置、拼图场景启用切换、打开自由拼图、暂停热键、打开输出目录、退出。
  - 证据：src/main_window.cpp:153-171。
- 区域框选与校准：全屏遮罩拖选、跨屏/负坐标校验、DPI/旋转变化后重新校准；F2 改名。
  - 证据：src/desktop/region_editor.cpp:48/120/210/221；src/core/region_edit.cpp。
- 截图：保存/复制/保存并复制三组热键，主/备用键，冲突显式提示；焦点不被抢占。
  - 证据：src/adapters/hotkeys.cpp、src/main_window.cpp（captureActions_）、操作手册。
- 输出：PNG/JPEG/BMP；目录与文件名模板（filenameTemplate，含时间毫秒、区域、场景、testId/device/station/operator/sequence 等变量）；不覆盖唯一命名；批次清单与哈希。
  - 证据：src/adapters/json_store.cpp:82/107/164、src/adapters/capture_files.cpp、docs/requirements/PRODUCT-REQUIREMENTS.md 非功能要求。
- 实时预览：DXGI Desktop Duplication，1/2/5 FPS，独立预览图窗“跟随屏幕”，状态栏显示实际绘制帧数。
  - 证据：src/adapters/dxgi_preview.cpp（IDXGIOutputDuplication）、src/adapters/live_preview.cpp、src/desktop/live_output_window.cpp、live_workspace.cpp。
- 拼图画布（OBS 风格）：拖动图层、滚轮缩放、多选、裁剪/旋转/锁定/层级/分组、对齐、等距分布、行/列排列、“适合内容”、画布背景预设、撤销重做、历史批次重渲染。
  - 证据：src/desktop/scene_editor.cpp（zoomAt/undo/redo/菜单/对齐/分布）、src/core/scene_geometry.cpp、操作手册“截图与拼图”。
- 场景与批次：场景模板保存/启用切换；批次浏览、从历史批次重排、追加 Word；原图浏览与派生输出。
  - 证据：src/desktop/workspace_views.cpp、workspace_browser.cpp、scene_editor.cpp。
- Word 自动日报：按日自动/指定 docx、连续图片/两列表格、标题/说明/上下文模板、后台队列、持久标记、重试/取消/归档、UNCERTAIN 只读核对、恢复副本。
  - 证据：src/adapters/report_queue.cpp、report_text.cpp、word_bridge_main.cpp、src/desktop/report_text_ui.cpp。
- 试验上下文与事件：静态目录、序列版本、手工上下文、事件到截图规则、只读关联、CLI/本地管道。
  - 证据：src/adapters/context_store.cpp、local_pipe.cpp、src/cli_main.cpp、docs/architecture/LOCAL-HOST-API.md。
- 双语/主题：中文/English/系统语言、浅/深/跟随系统；设置分类与快捷键页；错误提示与诊断复制。
  - 证据：src/desktop/appearance.cpp、translations/*.json、操作手册“浏览与外观”。

## 已知限制（原版自身）

- 各显示器 GDI 依次读取，非硬件同步快照；跨屏时间差保留。
- Win7/Word2010/人工 M1–M5 为独立 HOLD（见验收矩阵）。
