# 原生场次运行手册（AS02 授权后执行）

用途：把 G01–G04 剩余的原生步骤压缩为短操作 + 机器独立读回。**未获 Owner 授权前不执行本手册任何一步。**

## 0. 前置与边界

- 授权范围（与 G00 申请一致）：本机交互桌面、独占约 60–90 分钟、合成根 `C:/Dev/_snap-qual/synthetic-<date>/`、仅 Modern 窗口 + 1 个自建合成测试窗口、热键 `Ctrl+Alt+Shift+F13..F20`、捕获仅限合成窗口、剪贴板仅写合成截图。
- 立即停止条件：出现真实用户文件、真实 Word/Office、企业服务、无关窗口被激活、或任何未在授权内的捕获/剪贴板动作。
- 候选：`aitsnap-modern.exe` `dc0c0bec…`（ZIP `a227862f…` 内）、`aitsnap-legacy-import.exe` `c6b75d38…`。

## 1. 准备合成根（离线，无需授权）

```powershell
$root = "C:/Dev/_snap-qual/synthetic-$(Get-Date -Format yyyyMMdd)"
New-Item -ItemType Directory -Force -Path "$root/ws", "$root/legacy", "$root/out" | Out-Null
# 合成测试窗口：纯色 + 网格，64x48 四色象限（同 G01 夹具生成方式）
```

## 2. AS03/AS04 — GUI 归档与场景

| 步骤 | 操作（短） | 读回 |
| --- | --- | --- |
| 2.1 | 启动：`aitsnap-modern.exe --workspace-dir "<root>/ws"` | 进程退出码、窗口可见性 |
| 2.2 | 「迁移已归档的旧设置」→ 选 `<root>/legacy/settings-v1.json` | 界面显示 source SHA-256 = 文件实际 SHA-256 |
| 2.3 | 「预览旧设置转换」→ 核对每项 → 取消（不应用） | 预览字段与 settings JSON 一致；取消后无写入 |
| 2.4 | 场景工作台「迁移旧场景模板」→ 选 scene + batch → 应用 | 场景画布 40×30；图层/裁切/来源与 scene JSON 一致 |
| 2.5 | 关闭应用（自然关闭，非强杀） | 退出码 0；`<root>/ws` 下无临时/锁残留 |
| 2.6 | 新进程读回：`aitsnap-legacy-import.exe --inspect "<root>/ws"` | exit 0；摘要与源文件一致；原图哈希不变 |

## 3. AS05/AS06 — 日报确认与队列

| 步骤 | 操作（短） | 读回 |
| --- | --- | --- |
| 3.1 | 截图区启用旧批次日期 →「核对截图根目录并使用旧版自动日报」 | 显示日期=batch created 日期、根目录=合成根 |
| 3.2 | 确认目标 → 只入队一次 | 队列 JSON 增加 1 条；再点一次不新增 |
| 3.3 | 取消该任务 → 记录状态 | 状态为取消；不得进入执行 |
| 3.4 | 退出并重开应用 | 队列仍为取消；不自动重放 |
| 3.5 | 换错误来源（改过的 batch）重试 | 明确拒绝，不新增 |

读回：`<root>/ws` 下的队列/回执 JSON 与 `--inspect` 输出；**不调用真实 Word**。

## 4. AS07/AS08 — 热键与受控捕获

| 步骤 | 操作（短） | 读回 |
| --- | --- | --- |
| 4.1 | 设置热键 `Ctrl+Alt+Shift+F13` 保存 | 状态 Active |
| 4.2 | 第二实例/伪造注册同键 | 状态 Conflict，原槽不释放 |
| 4.3 | 改为 F14 → 失败注入（若可）→ 回滚 | 原 F13 仍 Active |
| 4.4 | 暂停全部 | 状态 Paused；按键无触发 |
| 4.5 | 恢复并在合成窗口按 F13 | 仅捕获该窗口矩形；确认前零采集 |
| 4.6 | 确认保存 → 剪贴板仅含合成截图 | 像素 oracle 比对四象限 |
| 4.7 | 解绑/退出 | OS 注册释放（重注册无冲突） |

## 5. AS09 — 生命周期

| 步骤 | 操作 | 读回 |
| --- | --- | --- |
| 5.1 | 自然退出（托盘退出或关闭） | 退出码；进程树清空；热键释放 |
| 5.2 | 受控异常（如关闭合成窗口后触发预览） | 明确失败，不采集、不复制 |
| 5.3 | 复核原件 | 导入/捕获原件哈希不变 |

## 6. 机器独立读回清单（每次场次后执行）

```powershell
# 原件哈希
Get-FileHash -Algorithm SHA256 <root>/legacy/*.<png,json>
# 工作区归档核验
& aitsnap-legacy-import.exe --inspect "<root>/ws"
# 队列/回执 JSON 是否存在与状态
Get-ChildItem "<root>/ws" -Recurse -Filter *.json | Select-Object FullName,Length
```

## 7. 结果登记

每个 AS 项在对应 `RECEIPTS/G0x.md` 追加：实际步骤、退出码、前后哈希、像素采样、证据路径、时间戳；未执行项保持 NOT_RUN/HOLD，不推断 PASS。
