# G05 资格复核与封存

状态：**FINALIZED_WITH_HOLDS**
INDEPENDENT_REVIEW=COMPLETE_WITH_HOLDS
AUTOMATIC_RECOVERY=false
监督已核验 HEAD `83809cc192d8eef9340db2136cfb164f0f247a7d` 与 15/15 证据哈希一致；本报告为最终收口，不再执行桌面、构建、测试或修复。
精确提交：`f85490f81cf4e7f1b9a059b7213ccfcc3dca35b8`；执行分支 `qualification/aitsnap-modern-engineering-001-exec`
原生场次：2026-12-06 17:35–17:56（Owner 批准 AS02）

## 一、Gate 终态

| Gate | 状态 | 依据 |
| --- | --- | --- |
| G00 | PASS（本轮候选） | AS01 完成（源码/锁/依赖/许可证/SBOM/固定输入/CI/同源重包/可复现性）；AS02 已批准并执行；R26 原始字节 EXTERNAL_HOLD |
| G01 | PASS | Portable GUI 归档发现→预览（来源 SHA 一致）→主题应用；场景模板→原生确认→草稿（40×30/crop 32×24）→另存；独立进程冷读回；原件不变；篡改拒绝。Setup 绑定预览通过 |
| G02 | PASS | AS05 PASS（Modern 每日目标 + 旧版归档旧批次日期 2024-01-01 路径）；AS06 PASS（失败注入可重试、不自动重放、WINWORD 0） |
| G03 | PASS | 主热键+保存组动态配置、冲突 1409、暂停、确认前零采集、ROI 像素、剪贴板确认与范围、释放 |
| G04 | PASS | Portable/Setup 自然退出 ExitCode 0；清退；原件完整；并发第二实例崩溃记录为限制；零代码改动 |
| G05 | COMPLETE | 本报告 + 交叉表 + 预算 + PR #59 |

## 二、Q 判定（适用工作解释）

| 级别 | 判定 | 说明 |
| --- | --- | --- |
| Q0 | **PASS（新候选）** | 同一性/输入/锁/许可证/SBOM/重包完成；同源重建非逐字节可复现（24 字节元数据差异已记录）；R26 原始字节保持 EXTERNAL_HOLD，不参与新候选同一性。 |
| Q1 | PASS（适用） | 精确源码上：前端 24、核心库 32、集成 76、热键逻辑 12、应用单元 59 全通过；未运行会触碰真实桌面的 capture-core 合成窗口/剪贴板测试（其行为已由 Q2 原生场次覆盖）。 |
| Q2 | **HOLD** | AS04 关闭；AS05/AS06/AS08 保留 PARTIAL；AS09 第二实例异常延期；真实 Word/Win7/混合 DPI 为外部范围。 |
| Q3 | HOLD（保持原状） | M1–M5 人工验收未由本专项执行。 |
| Q4 | HOLD（保持原状） | 未发布/签名/部署；Win7/干净机不在本专项。 |

**最终判定（监督）**：Q0 PASS（新候选）、Q1 PASS、Q2 HOLD、Q3/Q4 保持原状。AS04 关闭；AS05/AS06/AS08 保留 PARTIAL；AS09 第二实例异常延期；R26 保持 EXTERNAL_HOLD。**本专项到此结束**，不合并、不发行。

## 三、M1–M5 与旧资格交叉表（AS11）

| 里程碑 | 历史有效（旧 Qt 线，原范围） | Modern 当期实测 | 待证/外部 |
| --- | --- | --- | --- |
| M1 | D01 四屏合成捕获 PASS；人工 OWNER_HOLD | 热键注册/冲突/暂停/释放 + 确认前零采集 + ROI 像素 | 物理多屏混合 DPI、人工目视 |
| M2 | D03 场景重排 PASS | 归档场景草稿/另存/冷读回/像素 oracle | 人工场景编辑验收 |
| M3 | D04 Word16 十任务 PASS（旧线） | 队列入队/重启/取消（假适配器，无 Word） | 真实 Word COM（禁止，外部 HOLD） |
| M4 | D05/D06 事件与来源 PASS | 归档来源 SHA/日期/绑定复核 | 原生事件重放 |
| M5 | D07 PARTIAL；Win7 BLOCKED；Word2010 HOLD | 安装/卸载/自然退出 0 | 干净机、Win7、长时观察 |

历史 PASS 仅原范围有效，不回填 Modern Q2。

## 四、预算（统一台账）

| 项 | 人时 |
| --- | ---: |
| 已用 | 见 BUDGET.md（约 1.6） |
| 计划 / 预留 / 硬上限 | 4 / 1 / 5 |
| 最终复核保留 | **0.5（未动用）** |

## 五、残留与最小下一步

| 编号 | 阻塞/缺项 | 最小动作 |
| --- | --- | --- |
| H1 | R26 三件原始字节不可得 | 维持 EXTERNAL_HOLD（Owner 已确认不再搜索） |
| H2 | ~~G02 已排队重复目标 / 旧版日报~~ | 18:02–18:27 补测：重复阻止、错误目标拒绝、旧版归档旧批次日期入队（PASS） |
| H3 | G02 Word 故障注入 | 真实 Office 禁止 → 维持确定性测试覆盖 |
| H4 | 并发第二实例崩溃（0x8007139F） | 已记录；如需修复另行立项（生命周期设计） |
| H5 | M3/M5/Q3/Q4 | 外部 HOLD，本专项不启动 |

## 七、监督复核补证（2026-12-06 19:44 起，预算 1 人时）

离线部分已完成并记录于 `RAW-EVIDENCE.md`：

| 项 | 结果 |
| --- | --- |
| 安装后 PE 来源链 | Setup `18e4c717…` 两次独立安装均交付 PE `06192b02…`（11,856,384 B，0.1.0-rc.2）；与构建树 `6a6655c2…` 仅差 **3 字节**（`.rdata` 打包标记 `__TAURI_BUNDLE_TYPE_VAR_NSS/UNK__`），非产品代码差异 |
| M4 适用性 | **不适用于 Modern Q2**：Modern 无命令发送/事件重放运行时；sequence catalog 与 execution event 仅惰性归档（`imports_fixed_legacy_context_versions_and_checks_archived_bytes` 覆盖） |
| 脱敏机器证据 | `RAW-EVIDENCE.md` + `EVIDENCE-SHA256SUMS.txt`（可独立校验） |

补证场次已执行（2026-12-06 20:40–20:55，Owner 批准）：

| 项 | 结果 | 证据 |
| --- | --- | --- |
| AS05 重复入队 | **PASS**：重新添加原图后再次核对，显式报错 `settle the previous report for this date before queuing another`，无新队列文件 | `RECEIPTS/G02-SUPPLEMENT.md` |
| AS05 错误旧批次清单 | **HOLD（环境限制）**：新导入工作区单线程重试时，选择清单的原生对话框不可枚举（应用进入 busy，队列 0），无法完成“选篡改清单→显式拒绝”；能力路径已在代码确认 | 同上 |
| AS07 F14 冲突/切换/释放 | **PASS**：占用 F14 时保存失败 `Win32 1409` 且“原设置已保留”；外部 F13 仍被占用；释放后切换 F14 成功，F13 释放、F14 被占用 | `RECEIPTS/G03-SUPPLEMENT.md` |
| AS08 目标失效拒绝 | **HOLD（安全优先）**：产品为区域授权模型，若合成窗口在确认期间消失后仍批准，将捕获真实桌面；按 Owner 指示不执行该组合。确认前零采集与取消路径已有证据 | 本报告 |
| AS09 第二实例隔离 | **PASS**：第二实例 exit 101（`0x8007139F`），第一实例/CDP、原件哈希、队列哈希均不受影响；建议延期，不做多实例架构改造 | `RECEIPTS/G04-SUPPLEMENT.md` |
| 重启读回 | **PASS**：`data-theme=dark` 跨重启持久；「已保存场景」列表含 `QA-scene-20261206`；实际载入后画布 40×30、图层 0,0,40×30、crop 0,0,32×24，与保存 JSON 一致 | 本报告 |
| 观察异常（未修复） | 活动旧版日报作业在重复入队被拒后不可取消（`取消排队` 禁用、无确认框），重启后仍 `排队中`；多次重启未枚举到可见窗口（疑托盘，无崩溃事件）。离线定位：前端 `busy` 门控（WordReportPane）在重叠原生对话框时可保持 true，属自动化诱因假设，未证实缺陷 | G02-SUPPLEMENT F 节 |

## 六、声明

- DEVELOPMENT_MAIN 已合并状态不变；执行分支不合并计划分支。
- 未发布、未签名、未部署；未改其他产品与 Legacy 边界。
- AUTOMATIC_RECOVERY=false。
- 独立只读复核由 Supervisor 在网页端完成（PR #59）。