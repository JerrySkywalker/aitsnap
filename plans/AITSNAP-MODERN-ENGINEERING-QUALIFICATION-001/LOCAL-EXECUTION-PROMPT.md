# DeepSeek Harness 本地执行入口

请使用 Owner 明确批准的 `AITSNAP-MODERN-ENGINEERING-QUALIFICATION-001` 计划提交/分支，不以浮动 main 代替。先核实当前工作目录是 AITSnap Modern 的实际 Git 根、remote origin 与工作树状态；若路径、HEAD 或用户修改冲突，保全现有改动并报告，不做 reset/clean/force push。读取 AGENTS.md 及本目录 GOAL-TRAIN.md、TRAIN.json、CHECKLIST.md；若计划尚在 Draft PR，用批准的精确分支建立独立本地执行分支，不自动合并计划。

本地使用现有 DeepSeek Harness/已配置 DeepSeek 模型，仅传递获准开发源码和合成数据，禁止泄露凭据、真实单位资料、真实测试数据或把产品模型路由改成公网。保持 workspace-write 或更窄权限。不要升级 Harness/安装插件/切换 provider 来完成本任务。不调用 Codex/ChatGPT API 执行开发。遵守 4+1 人时硬上限、保护最终封存 0.5 人时。

先从 G00 开始；在不需要桌面授权的范围尽量推进，完成每个独立可执行任务，聚合一次环境请求。真实原生场次只在 Owner 明确指定测试会话、独占时间窗与允许动作后执行；跨产品同一桌面独占。必要人工实际操作以短步骤请求，机器独立读回。无法获得批准的特殊环境保持 HOLD，不重复调查，不转向新的基础设施建设。优先使用 modern/src-tauri/project-core/tests/legacy_import.rs、report_queue.rs、modern/src-tauri/src/hotkey.rs 及 modern/packaging/Invoke-ModernCI.ps1。现有现代 CI 只在精确检查缺失或运行变更时使用；禁止引入私有依赖或把公开 PR 作为私有证据存储。先归档/日报，再热键/捕获。

优先现有工件/夹具和适用证据；实际缺陷先复现再最小修复，按变更层增量测试、重新核验受影响工件。仅记录实际执行结果。用本地 CHECKPOINT 维持进度；每个关键 Gate 返回精简中文回执（状态、精确 SHA、实际命令与计数、证据路径、预算、下一动作/需要的 Owner 决策）。在最终收口或外部阻塞时提交本仓 Draft PR 和准确 HEAD，等待网页监督独立复核。不得自动合并、发行或跨仓修改；无完整真实证据不得写工程 PASS。AUTOMATIC_RECOVERY=false；完成本授权范围即停止。
