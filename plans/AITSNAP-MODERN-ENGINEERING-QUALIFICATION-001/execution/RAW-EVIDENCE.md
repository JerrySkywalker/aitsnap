# 脱敏机器原始证据（监督补证轮）

生成：2026-12-06（本地）。仅收录可独立复核的机器输出摘要；不含凭据、用户文件内容或私有路径信息以外的数据。

## 1. 环境

| 项 | 值 |
| --- | --- |
| OS | Windows 11 x64（交互会话 1） |
| 显示拓扑 | 4 个显示器（物理 2880×1800 / 2256×1504 等，DPI 192/144） |
| 工具链 | rustc 1.97.1 / cargo 1.97.1 / node v26.13.1 / npm 11.20.0 |

## 2. 安装后 PE 来源链（Setup 工件）

命令（两次独立安装-卸载循环）：

```
Start-Process "<setup>/AITSnap Modern_0.1.0-rc.2_x64-setup.exe" -ArgumentList '/S' -Wait
Get-FileHash -Algorithm SHA256 %LOCALAPPDATA%\AITSnap Modern\aitsnap-modern.exe
Start-Process "...\uninstall.exe" -ArgumentList '/S' -Wait
```

| 读数 | 值 |
| --- | --- |
| Setup SHA-256 | `18e4c717c1e426e6a7fad1b5eeab12d3d0f3d2db5bc8e89eb4627114d795b4ed`（2,788,145 B） |
| install #1 exit | 0 |
| 安装后 PE | 11,856,384 B，SHA-256 `06192b0239b7ec599253007792b50efa3be2cf634ceb24781d72b4a21b413597` |
| install #2 exit | 0 |
| 第二次安装 PE | 同一 SHA-256（确定性） |
| uninstall exit | 0；目录与卸载注册项均移除 |
| 版本资源 | FileVersion/ProductVersion `0.1.0-rc.2`，ProductName `AITSnap Modern` |

与构建树中间件对比：`.ci/target/release/aitsnap-modern.exe` = `6a6655c28dda93bc1244b972336f5b36619207d1a13866ab3cccc329e6897d56`（同 11,856,384 B）。
字节级差异：**仅 3 字节**，偏移 8,326,219–8,326,221（.rdata），内容为打包标记
`__TAURI_BUNDLE_TYPE_VAR_<X>__`：安装版 `NSS`，构建树 `UNK`；其余字节与 PE 头时间戳完全一致。

结论：安装后 PE 由 Setup 确定性交付；与构建树文件的差异仅为打包标记，不含产品代码差异。

## 3. M4 适用性（离线判定）

- `docs/requirements/ACCEPTANCE-MATRIX.md` M4/D06：合成序列重复运行 + 重试 + 事件重放 → 正确的 run/step/attempt 关联，场景选择、批次与 Word 记录，且不执行命令 —— 这是 Legacy Qt 操作回路（D05/D06）的能力。
- Modern 运行时无命令发送器或事件重放功能（`modern/src-tauri/src` 无序列/事件运行时）；迁移器仅将 sequence catalog、execution event v1/v2 作为**惰性元数据**归档（`LEGACY-IMPORT.md`：旧 sequence 只作元数据；导入的路径/作业/热键不获运行权限）。
- 确定性覆盖：`imports_fixed_legacy_context_versions_and_checks_archived_bytes`（v1/v2 事件 + 目录快照、参数脱敏、摘要校验）。
- **判定：M4 不适用于 Modern Q2**；适用部分仅为“惰性归档安全性”，已由上述测试覆盖。

## 4. 待 Owner 确认的原生补测（HOLD）

| 编号 | 监督要求 | 状态 |
| --- | --- | --- |
| AS05-补 | 同归档原图/同目标重复入队拒绝；错误旧批次清单拒绝 | HOLD（需新场次） |
| AS07-补 | F14 占用下修改失败保留原配置/注册；释放后切换且 F13 释放 | HOLD（需新场次） |
| AS08-补 | 确认过程中授权/有效目标失效的拒绝 | HOLD（需新场次） |
| AS09-补 | 第二实例异常对第一实例/原件/队列/后续启动影响 | HOLD（需新场次） |
| 重启读回 | 主题与场景读回 | HOLD（需新场次） |

原生场次申请已于 2026-12-06 19:45 提交（约 30 分钟、合成根与自有窗口、F13/F14、仅合成窗口捕获、无 Word），等待 Owner 明确确认；未获确认前不执行任何桌面动作。
## 5. 补证场次结果（2026-12-06 20:40–20:55，Owner 批准）

| 项 | 机器读数 |
| --- | --- |
| AS05 重复入队 | 作业 `f8182682…`（876 B，target `AITSnap-20240101-200102000.docx`）入队后，重新添加原图并再次核对 → 状态文本 **`settle the previous report for this date before queuing another`**；`*.queued.json` 数量不变（5） |
| AS07 冲突失败 | 外部占 F14（`hk-f14.txt=True`）→ 保存 F14：**`保存主热键按键组合已被占用（Win32 1409）。原设置已保留。`**；外部 `RegisterHotKey(F13)=False`（仍被占用） |
| AS07 切换成功 | 释放 F14 后保存：fieldset `Ctrl+Alt+Shift+F14 · 已注册`；外部 `RegisterHotKey(F13)=True`、`RegisterHotKey(F14)=False` |
| AS09 隔离 | 第二实例 exit **101**，stderr `WebView2 error: HRESULT(0x8007139F)`；第一实例 CDP 正常；原件 `0e746d35…4332` 不变；队列文件哈希集合前后一致 |
| 重启读回 | CDP `document.documentElement.dataset.theme` = **dark**（跨多次重启）；场景版本选择控件未定位（未取到列表） |
| 异常观察 | 活动作业重复被拒后 `取消排队` 禁用、无确认框；重启后作业仍 `排队中`；重启实例未枚举到可见窗口（无崩溃事件日志） |
