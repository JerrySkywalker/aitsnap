# 原生场次运行手册（AS02 授权后执行）

> 已按 Owner 2026-12-06 指示修正：**先用迁移工具建立合成归档工作区，再在真实 GUI 中选择/预览/应用，最后由独立进程冷读回**。

## 0. 前置与边界

- 授权：ZenBookDuo 当前交互桌面、独占 ≤90 分钟；仅合成根 `C:/Dev/_snap-qual/synthetic-<date>/` 与自有测试窗口；热键 F13–F20、F22 与默认 Ctrl+Shift+F8；仅捕获合成窗口；剪贴板仅写合成截图。
- 停止条件：真实文件/Office/企业服务/无关窗口/未授权捕获。
- 窗口卫生：应用窗口最小化；合成测试窗口只在捕获瞬间显示，**用完立即关闭**，不 TopMost 长驻。

## 1. 先用迁移工具建立合成归档（离线，无桌面副作用）

```powershell
$root='C:/Dev/_snap-qual/synthetic-<date>'
# 合成 PNG（四象限）+ settings-v1.json + batch.json + scene.json 置于 $root/legacy
& <portable>/aitsnap-legacy-import.exe --workspace-dir "$root/imported" `
  --settings "$root/legacy/settings-v1.json" --batch "$root/legacy/batch.json" --scene "$root/legacy/scene.json"
& <portable>/aitsnap-legacy-import.exe --inspect "$root/imported"   # 预期 exit 0
```

## 2. 真实 GUI：选择 → 预览 → 应用（Portable）

1. 启动：`aitsnap-modern.exe --workspace-dir "$root/imported"`（可设 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222` 便于无坐标操作；窗口最小化）。
2. 截图区域 →「迁移已归档的旧设置」→「查找工作区内的旧设置」→ 下拉选归档。
3. 「预览旧设置转换」：核对来源 SHA-256 与归档字节一致；逐项查看可应用项。
4. 应用支持项（如旧主题）：点击后在页面内确认状态；启动/预览速度类需原生「是/否」确认。
5. 场景合成 →「迁移旧场景模板」→「读取归档模板与批次」→ 选模板+批次 →「核对后打开为可撤销草稿」→ 原生确认「是」→ 核对画布/图层/裁切与 scene JSON 一致 → 输入名称 →「保存场景版本」。

### 原生确认框操作

- 标题：`确认打开已归档场景` / `确认截取屏幕` / `确认复制图像` / `取消排队报告` 等。
- 控件为 Pane（无 InvokePattern）→ 用 UIA 读取文本后 `PostMessage(dlg, WM_COMMAND, IDYES=6, 0)` 确认，IDNO=7 取消。

## 3. 独立进程冷读回（自然关闭后）

```powershell
# 记录原件哈希 → 关闭应用（窗口关闭按钮，等待退出码 0）
& <portable>/aitsnap-legacy-import.exe --inspect "$root/imported"   # exit 0
# 再次核对原件哈希不变；读取 scenes/*.json 的 originals 映射
```

## 4. 日报队列（无 Word）

- Word 报告 → 添加原图 → 填标题 → 勾选「使用每日报告目标」→「选择 DOCX 并排队」。
- 原生保存框：用 WM_SETTEXT 写入合成根 DOCX 路径后 `WM_COMMAND IDOK`；不得选真实目录。
- 读回 `report-queue/*.queued.json`（target/dailyDate/sourceSha256/binding）；重启后仍显示「排队中」；「取消排队」→ 原生确认 → `.cancelled.json` 且执行按钮消失；全程 `WINWORD` 计数为 0。

## 5. 热键与受控捕获

- 先保存采集配置（多区域采集→加入当前选区→配置名称→保存采集配置），再在「热键和托盘」绑定组热键并保存。
- 冲突：外部进程先 `RegisterHotKey(F13)` → 应用显示 `按键已被占用（Win32 1409）`；释放后「重试注册」恢复。
- 暂停：`暂停全局热键` → 按键零触发。
- 捕获：合成窗口显示时按组热键 → 原生「确认批次截取」列出 origin/size → **确认前资产数不变** → 是 → 新资产；四象限像素 oracle 比对；剪贴板单独确认后仅含合成截图。
- 结束：关闭合成窗口与应用；外部 `RegisterHotKey(F13)` 应成功（热键已释放）。

## 6. Setup 工件（独立绑定，不混用）

- `AITSnap Modern_0.1.0-rc.2_x64-setup.exe /S` → 检查 `%LOCALAPPDATA%\AITSnap Modern`、注册表项、安装后 PE 哈希与版本。
- 仅用 Setup 安装版做：归档预览（来源 SHA）、自然退出码；完成后 `uninstall.exe /S` 并确认目录/注册项移除。

## 7. 结果登记

每项在对应 `RECEIPTS/G0x.md` 记录：工件绑定、步骤、原生对话框原文、资产数变化、退出码、哈希、像素采样、时间戳；未执行项保持 NOT_RUN。
