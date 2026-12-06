# 适用条款 CROSSWALK — Q0–Q2（工作解释）

> 说明：本仓库文档未给出 Q0–Q4 的正式定义。以下为本次执行采用的**工作解释**（需 Supervisor 复核确认），与 CHECKLIST/GOAL-TRAIN 中各项验收描述一致：
>
> - **Q0 工件与输入同一性**：精确源码/提交、锁与公开依赖、许可证/SBOM、可复现构建输入、适用构建证据、准确候选工件。
> - **Q1 本机确定性验证**：在精确源码上、无真实桌面副作用的构建与确定性测试（含合成夹具）。
> - **Q2 真实环境工程验证**：获准桌面上的实际 OS 注册、捕获、剪贴板、原生归档/日报生命周期与负例。
> - **Q3 人工验收**：M1–M5 Owner 目视/手工验收（本专项不自动关闭）。
> - **Q4 发行/部署**：签名、发布、干净机与 Win7 原生（本专项不启动）。

## 清单逐项

| ID | Gate | 当前 | 证据/说明 |
| --- | --- | --- | --- |
| AS01 | G00 | PASS（本轮候选） | 源码/提交/树、锁与公开依赖、许可证/SBOM、固定构建输入、CI 证据已核；精确源码同源重包记录新哈希（Owner 接受为新候选）；**R26 原始字节 EXTERNAL_HOLD（Owner 决定不再搜索）**。 |
| AS02 | G00 | PASS（已批准并执行） | Owner 2026-12-06 批准：ZenBookDuo 交互桌面、≤90 分钟、合成根/自有窗口、热键 F13–F20/F22 与默认 Ctrl+Shift+F8、仅捕获合成窗口、剪贴板仅写合成截图。场次已执行（17:35–17:56；18:02–18:27 补测）。 |
| AS03 | G01 | PASS | Portable GUI：旧设置发现/预览（来源 SHA 一致）/主题应用；场景模板+批次→原生确认→草稿 40×30/crop 32×24→另存版本；篡改 settings/scene 均拒绝。Setup 绑定：归档预览 SHA + 退出 0。 |
| AS04 | G01 | PASS | 应用自然关闭（exit 0）后新进程 `--inspect` exit 0；原件四文件哈希不变；场景 originals 与资产摘要一致；四象限像素 oracle 一致。 |
| AS05 | G02 | PARTIAL | Modern 每日目标与旧版归档入队、重复入队显式拒绝均通过；**错误旧批次清单 GUI 显式拒绝未完成（HOLD）**；旧版活动作业出现不可取消观察项。 |
| AS06 | G02 | PARTIAL（监督终态） | 原生重开保持队列、取消后不可执行；篡改资产元数据后执行 → `original capture hash does not match its receipt`，作业可重试、未自动重放，WINWORD 全程 0；未知状态由确定性测试覆盖。 |
| AS07 | G03 | PASS | 主热键默认注册；保存组 F13 动态配置+事务前置校验；外部占用→Win32 1409；释放后重试成功；暂停零触发；进程退出后外部可重新注册。 |
| AS08 | G03 | PARTIAL | 确认框 origin/size、确认前零采集、像素、剪贴板范围均通过；**目标失效场景因“会采集真实桌面”的安全约束未执行（HOLD）**。 |
| AS09 | G04 | PASS（第二实例异常延期） | Portable/Setup 自然退出均 ExitCode 0；进程清退、热键释放；原件完整；并发第二实例崩溃隔离且**延期处理**（不做多实例重构）。 |
| AS10 | G04 | PASS | 范围内无可复现缺陷，零代码改动；边界与 opt-in 行为未变。 |
| AS11 | G05 | COMPLETE（终态收集） | M1–M5 交叉表、Q0–Q2 判定、HOLD 与最小下一步已记录；执行 Draft PR #59 已提交，待 Supervisor 独立复核。 |

## 监督补证状态（2026-12-06）

补证（20:40–20:55；21:37–21:45）：AS07 PASS；AS09 PASS（隔离，延期）；AS04 关闭；重启读回 PASS；AS05（错误清单）与 AS08（目标失效/托盘暂停）因本机原生对话框不可枚举保持 PARTIAL；AS06 监督终态 PARTIAL。离线部分（PE 来源链、M4）见 `RAW-EVIDENCE.md`。**监督终审：Q0 PASS（新候选）、Q1 PASS、Q2 HOLD、Q3/Q4 原状；INDEPENDENT_REVIEW=COMPLETE_WITH_HOLDS。**

## 关键同一性事实

- 计划提交 `f85490f81cf4e7f1b9a059b7213ccfcc3dca35b8`，父 `83547138a0bdc8983cc4e4d8bea5688a706ff0b9`，仅新增 5 个计划文档（+272 行）。
- R26 PE 运行源 `53cc435ffa5486da387689186ef24cd673976973` 是计划提交祖先，距计划 9 个提交。
- 自 R26 至计划提交，`modern/` **产品代码零变更**：仅新增 `modern/packaging/*`（CI 与候选打包脚本、许可证文件）与 `project-core/LEGACY-IMPORT.md` 文档。→ 同源重建的二进制行为应与 R26 一致（字节不保证一致）。
- 锁：`Cargo.lock` 430 个 source 全为 crates.io 且 430 个 checksum；`package-lock.json` 67 个条目全部 `registry.npmjs.org` 且带 integrity。
- 固定输入：Node 26.13.1 / npm 11.20.0 / Rust 1.97.1-x86_64-pc-windows-msvc（工作流 env，与本机一致）。
