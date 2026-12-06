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
| AS01 | G00 | PARTIAL | 源码/提交/树、锁与公开依赖、许可证/SBOM 生成、固定构建输入、CI 证据已核；**R26 精确 Setup/Portable/PE 字节在本机与公开 Release 均不可得**（公开仅 v0.10.1，哈希不同）→ 按清单“缺工件先恢复准确字节或受影响重包”，改由精确源码本地重包并记录新哈希；R26 字节核验保持 EXTERNAL_HOLD。 |
| AS02 | G00 | HOLD | 需 Owner 明确授权：会话、独占时间窗、合成根、允许窗口/热键、捕获与剪贴板范围。已聚合为单次申请（见 RECEIPTS/G00.md），未获批准前不执行任何真实桌面/热键/捕获/剪贴板动作。 |
| AS03 | G01 | PARTIAL | 已用候选包 `aitsnap-legacy-import.exe` 真实进程完成归档选择→导入→场景绑定→渲染；篡改/不支持 schema 均 fail closed 且不生成目标；GUI 对话框与预览回显未执行（需 AS02）。 |
| AS04 | G01 | PARTIAL | 独立进程 `--inspect` 冷读回 exit 0；原件哈希前后不变；外部 .NET 采样的四象限像素与合成图一致（40×30 渲染）。应用自然关闭后的冷读回未执行。 |
| AS05 | G02 | PARTIAL | v1 日报作业与 `daily-targets-v1` 索引已由真实进程归档：ASCII 键按旧规则复核 1/1、dispatch 禁用；错误键与被篡改索引均拒绝。重复批次选择亦拒绝。GUI 显式确认与真实入队一次未执行。 |
| AS06 | G02 | PARTIAL | report_queue 20 项确定性测试通过（重启保持、取消不可执行、未知不重放）；应用退出/重开的运行期观察未执行。 |
| AS07 | G03 | NOT_RUN | 需实际 OS 注册与冲突；hotkey 逻辑单元测试可离线跑。 |
| AS08 | G03 | NOT_RUN | 需获准合成窗口 ROI 与剪贴板范围。 |
| AS09 | G04 | NOT_RUN | 需自然退出与清退观察。 |
| AS10 | G04 | NOT_RUN | 仅在实测缺陷时修复。 |
| AS11 | G05 | COMPLETE（终态收集） | M1–M5 交叉表、Q0–Q2 判定、HOLD 与最小下一步已记录；执行 Draft PR #59 已提交，待 Supervisor 独立复核。 |

## 关键同一性事实

- 计划提交 `f85490f81cf4e7f1b9a059b7213ccfcc3dca35b8`，父 `83547138a0bdc8983cc4e4d8bea5688a706ff0b9`，仅新增 5 个计划文档（+272 行）。
- R26 PE 运行源 `53cc435ffa5486da387689186ef24cd673976973` 是计划提交祖先，距计划 9 个提交。
- 自 R26 至计划提交，`modern/` **产品代码零变更**：仅新增 `modern/packaging/*`（CI 与候选打包脚本、许可证文件）与 `project-core/LEGACY-IMPORT.md` 文档。→ 同源重建的二进制行为应与 R26 一致（字节不保证一致）。
- 锁：`Cargo.lock` 430 个 source 全为 crates.io 且 430 个 checksum；`package-lock.json` 67 个条目全部 `registry.npmjs.org` 且带 integrity。
- 固定输入：Node 26.13.1 / npm 11.20.0 / Rust 1.97.1-x86_64-pc-windows-msvc（工作流 env，与本机一致）。
