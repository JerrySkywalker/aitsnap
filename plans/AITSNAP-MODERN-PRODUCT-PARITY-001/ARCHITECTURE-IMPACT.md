# 架构影响评估

## 分层与边界

- 保持 Tauri + React + Rust 与 AIT 四层（PRODUCT/UI/PLATFORM/HOST）。
- PRODUCT：场景、工作区、报告队列、迁移规则（现有 project-core 保留）。
- UI：新工作台壳、页面、画布、迷你窗、状态栏；通用控件保持无产品持久化。
- PLATFORM：类型化 IPC；新能力（框选覆盖层、文件命名、预览帧、托盘菜单）走 typed commands。
- HOST：Win32 框选/捕获/热键/托盘/Word；新增最小改动，保持显式授权与窗口归属校验。

## 可复用（Modern 已具备）

| 模块 | 证据 | 复用方式 |
| --- | --- | --- |
| project-core（workspace/assets/scenes/capture_batches） | 现有 Rust | 直接复用 |
| capture-core（GDI 捕获/剪贴板/DIB） | capture-core/win32.rs | 复用；DXGI 为可选项 |
| hotkey.rs（三组主备/冲突/暂停） | 资格实测 | 直接复用并加迷你窗入口 |
| word.rs / word_worker / WordReportPane | 资格实测 | 复用队列与状态机；补模板/诊断 |
| chrome.rs（托盘/主题/窗口） | 现有 | 扩展菜单与场景/配置切换 |
| LegacySettingsMigration / legacy import | 现有 | 保留迁移能力 |

## 需完善

- 工作台壳与页面路由（现为单页）。
- 采集配置管理（复制/重命名/删除/多选）。
- 场景编辑：在现有 sceneLayout 逻辑上加画布交互层。
- 输出设置：目录/格式/命名模板（复用 legacy export_naming 的校验思路）。
- 托盘：配置/场景/迷你窗/目录/队列入口。
- i18n：抽取 UI 文案资源。

## 需新增

| 模块 | 层 | 说明 |
| --- | --- | --- |
| 全屏框选覆盖层 | HOST+PLATFORM | 原生窗口拖选，跨屏/负坐标，DPI 感知 |
| 迷你截图窗 | UI+HOST | Tauri 独立小窗 |
| 画布编辑器 | UI | 直接操纵 + 吸附 + 多选 |
| 命名模板引擎 | PRODUCT | 变量校验、防穿越、不覆盖 |
| 状态栏/队列深度 | UI+PLATFORM | 预览帧数、队列、热键 |
| 可选 DXGI 预览 | HOST | Desktop Duplication 或保持 GDI 并降级说明 |
| CLI/本地 IPC（事件） | HOST | 只读元数据，权限限定 |
| 事件→截图规则 | PRODUCT | 静态目录/序列选择 |

## 不应迁移的 Qt 特有实现

- Qt Widgets/QSplitter/QGraphicsView 代码与 Qt 部署（DLL、windeployqt）。
- Qt 内嵌式区域遮罩实现（以 Tauri 原生窗口重写）。
- Qt 的设置/场景 JSON 结构（由迁移器转换，运行时用 Modern 模型）。
- Qt 的快速热键无确认语义（需 Owner 决策，不作为默认）。

## 性能与安全影响

- 画布直接操纵需注意 React 渲染开销：图层变换用局部状态 + requestAnimationFrame，持久化防抖。
- 预览若改 DXGI，需评估与现有 GDI 捕获的共享与 DPI 处理；先测量再替换。
- 新增 IPC/CLI 必须沿用登录会话绑定与显式授权；不得扩大 Word/文件权限。
- 保持原件不可变与工作区隔离，不因 UI 重构改变存储语义。
