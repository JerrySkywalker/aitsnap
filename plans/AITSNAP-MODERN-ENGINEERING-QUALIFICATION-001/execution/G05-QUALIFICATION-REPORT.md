# G05 资格复核与封存

状态：**FINALIZED_WITH_HOLDS**（无工程晋级，无发行，无合并）
精确提交：`f85490f81cf4e7f1b9a059b7213ccfcc3dca35b8`
日期：2026-12-06（本地，Asia/Shanghai）

## 一、Gate 终态

| Gate | 状态 | 依据 |
| --- | --- | --- |
| G00 | PARTIAL | AS01：源码/锁/公开依赖/许可证/SBOM/固定输入/CI 已核并完成同源重包；R26 精确字节不可得 → EXTERNAL_HOLD。AS02：授权申请已提交，未获批准。 |
| G01 | PARTIAL（离线 + headless 真实进程）/ GUI NOT_RUN | legacy_import 12、scenes 6 通过；候选 importer 完成导入→独立进程 inspect→render，四象限像素 oracle 一致，篡改与 schema7 拒绝且不生成目标；GUI 选择/预览/应用未执行。 |
| G02 | PARTIAL（离线 + headless 真实进程）/ GUI NOT_RUN | report_queue 20 项通过；v1 日报作业与 daily-targets 索引归档，ASCII 键复核 1/1、dispatch 禁用，错误键/篡改拒绝；真实入队与 GUI 确认未执行。 |
| G03 | PARTIAL（离线）/ 原生 NOT_RUN | hotkey 12 项通过（1 项 OS 注册按设计 ignored）；无任何真实热键/捕获/剪贴板动作。 |
| G04 | NOT_RUN | 未运行原生进程；未发现可复现缺陷，故无代码修改、无增量重包需求。 |
| G05 | COMPLETE（终态收集） | 本文件 + CROSSWALK + ARTIFACTS + 各 Gate 回执。 |

## 二、Q 判定

| 级别 | 判定 | 说明 |
| --- | --- | --- |
| Q0 | PARTIAL | 同一性与输入闭环；同源重建两次字节数一致、仅 24 字节元数据（时间戳/GUID）不同，**非逐字节可复现**（已记录）。R26 三件固定工件字节不可得（HOLD），同源重包不能替代 R26 原始字节核验。 |
| Q1 | PARTIAL | 在精确源码上执行：前端构建 + 24 前端测试、workspace check、32 核心库测试、76 集成测试、12 热键逻辑测试、59 应用单元测试（5 ignored：4 个合成子进程入口 + 1 个 OS 热键用例），全部通过；另以候选包真实可执行文件在独立进程中完成 importer 导入/冷读回/渲染与像素 oracle、日报索引归档与负例（详见 G01/G02 回执）；仅未运行会触碰真实桌面的 capture-core 合成窗口/剪贴板测试与 GUI 场次（避免未授权桌面副作用）。 |
| Q2 | HOLD | 未获 AS02 授权，无任何真实 OS 注册、捕获、剪贴板、原生归档/日报/生命周期场次。 |
| Q3 | HOLD（保持原状） | M1–M5 人工验收未由本专项执行。 |
| Q4 | HOLD（保持原状） | 未发布、未签名、未部署；Win7/干净机不在本专项。 |

**晋级结论**：Q0–Q2 未全部适用条款闭环，**不提出工程 PASS**。

## 三、M1–M5 与旧资格交叉表（AS11）

| 里程碑 | 历史有效（旧 Qt 线，原范围） | Modern 当期实测 | 待证（本专项） | 外部适用 |
| --- | --- | --- | --- | --- |
| M1 | D01 回执：四屏合成捕获 PASS；人工 M1 OWNER_HOLD | 热键逻辑 12 项 + 前端 consent/快捷键草稿测试 | 真实 OS 热键 + 合成窗口 ROI + 剪贴板 | 物理多屏/混合 DPI |
| M2 | D03 场景重排 PASS | scenes 6 项 + 前端 sceneLayout 8 项 | 原生渲染像素与历史批重重放 | — |
| M3 | D04 Word16 十任务 PASS（旧线，独立证据） | report_queue 20 项（假适配器） | 真实 Word COM（**本专项不自动关闭**） | Word2010 |
| M4 | D05/D06 事件与来源 PASS | 未新增 | 原生事件重放与来源绑定 | — |
| M5 | D07 PARTIAL；Win7 BLOCKED；Word2010 HOLD | 未新增 | 干净机安装、长时观察 | 不适用本专项 |

历史 PASS 仅在其原范围有效，不回填本次 Modern Q2。

## 四、预算

| 项 | 人时 |
| --- | ---: |
| 已用（工程） | 见 BUDGET.md（约 1.1） |
| 计划 / 预留 / 硬上限 | 4 / 1 / 5 |
| G05 保留 | 0.5（已按此执行封存） |

## 五、残留与最小下一步

| 编号 | 阻塞 | 最小解除动作 |
| --- | --- | --- |
| H1 | AS02 原生场次未授权 | Owner 按 G00 回执中的单次申请确认会话/窗口/热键/捕获/剪贴板范围 |
| H2 | R26 三件固定工件字节不可得 | Owner 提供精确字节或其存放位置；否则保持 EXTERNAL_HOLD |
| H3 | Q2 全项 | 依赖 H1 |
| H4 | M3 真实 Word / M5 Win7/干净机 | 保持原外部 HOLD，本专项不启动 |

## 六、声明

- DEVELOPMENT_MAIN 已合并状态不变（`83547138a0bdc8983cc4e4d8bea5688a706ff0b9`），本执行分支不合并计划。
- 未发布、未签名、未部署、未修改 q3/q4 或其他产品。
- AUTOMATIC_RECOVERY=false；无真实证据不写工程 PASS。
- 独立只读复核由 Supervisor 在网页端完成（同一执行模型不代替独立复核）。
- 执行 Draft PR：**#59**（`qualification/aitsnap-modern-engineering-001-exec` → `main`，draft，未合并、未发行）。
