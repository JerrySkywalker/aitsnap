# 工件清单 — G00 与同源重包

## 精确源码

| 项 | 值 |
| --- | --- |
| 提交 | `f85490f81cf4e7f1b9a059b7213ccfcc3dca35b8` |
| 树 | `7c80c5cce7bdc3f8433455984342235429760ced` |
| Cargo.lock sha256 | `d03791c21393ddb390279129363190a4285237a29acbf3d561ffba225373a72a` |
| package-lock.json sha256 | `3e26e9e5c25530bc7a27ff0a2a6b80c643a1e558455522f556aae8242d3e0429` |
| 目标 | `x86_64-pc-windows-msvc` |

## R26 计划固定工件（不可得）

| 工件 | 计划 SHA-256 | 本机/公开可得 | 结论 |
| --- | --- | --- | --- |
| R26 PE | `6d778d70bed3af9e78601f4a4dcede08f7bc76f43bef52fce2f6ff6c958f8e96` | 否 | EXTERNAL_HOLD |
| R26 Portable ZIP | `d4ee207c2d728b35c3e5038ebdf59f25cdccba3b10f798275b1d72c7043559e5` | 否 | EXTERNAL_HOLD |
| R26 Setup | `a236110da2163ab69a057192b7ecabc9a60fdcb652a08d1e32004d3eae32baf3` | 否 | EXTERNAL_HOLD |

公开 Release 仅 v0.10.1（旧版 Qt6 线）：Setup `ec842d57a940678a9c6e240f560c2a4e569ea8d415d22b01b744647a7152681e`、ZIP `9875849c215e7d8e7efdadbecfd1f0d0361d9cc3d242d0132ac928feb1af2048`、MSI `feb0ee5b174131797912c7d201e132169cbd477b221421a7f1a09ea42272cb72` —— 与 R26 值不同，不能替代。

## 同源重包（本次生成，Developer QA 候选）

| 工件 | 字节 | SHA-256 |
| --- | ---: | --- |
| `aitsnap-modern.exe`（PE） | 11,846,656 | `dc0c0bec031b12943461a5954116d3e5f451e9dccdda27568c814ef15a24cd82` |
| `aitsnap-legacy-import.exe` | 998,400 | `c6b75d38cdb92f7d48c13b717f24206eaefd57f23d11eed9f4544a9d5d04a1e7` |
| `aitsnap-modern-0.1.0-rc.2-windows-x64-ci.zip`（Portable） | 4,747,429 | `a227862f286b26d9d2733f5c5faf700d94dfeaec98143de4a1aba4255f82a7ca` |
| `SBOM.cdx.json` | 64,991 | `13d241704cdb6f7f17a7d98355147a52468fda9d3a9fdb0e713f3eeaa276d587` |
| `BUILD-RECEIPT.json` | 2,207 | `b53a64e80d262b108b049c3d828157cc4e0f0edc3e2da3d8e811365aced0e342` |

- SBOM：CycloneDX 1.6，263 个组件，`ait:source:git=f85490f8…`。
- 许可证：260 个组件组逐文件哈希校验（含 6 份补充许可证），打包为 `THIRD-PARTY-LICENSES.zip`。
- 工具链：rustc 1.97.1 / cargo 1.97.1 / node v26.13.1 / npm 11.20.0（与工作流固定值一致）。
- 构建口径：`cargo build --release --workspace --features aitsnap-project-core/legacy-import`，`CARGO_NET_OFFLINE=true`；打包复用 `modern/packaging/Write-ModernCICandidate.ps1` 未改动。
- 环境补充（非产品缺陷）：本机 npm 缓存缺 `lightningcss-win32-x64-msvc@1.33.0`（lock 内可选依赖），按同一版本从镜像补齐后完成前端构建。

> 该组工件是**开发者 QA 候选**，未经真实原生 Q2/G01–G04 场次，不构成发行候选。

## 同源重建可复现性（2026-12-06，独立目标目录）

| 项 | 值 |
| --- | --- |
| 重建命令 | 同 G00：`cargo build --release --workspace --features aitsnap-project-core/legacy-import`，相同 `CARGO_ENCODED_RUSTFLAGS` 重映射，`CARGO_TARGET_DIR=.ci/target-repro` |
| 字节数 | 两次均 11,846,656（一致） |
| SHA-256 | 原始 `dc0c0bec…cd82`；重建 `78808577…9ea8`（**不一致**） |
| 差异 | 全文件仅 **24 字节**不同：PE TimeDateStamp 低 2 字节（偏移 280–281）、CodeView/调试目录 GUID 与相邻字段（偏移 8,812,836 / 8,812,864 / 8,812,892 / 8,814,664–8,814,679）；其余字节全部一致 |
| 结论 | **输入固定、代码段一致、非逐字节可复现**（元数据差异）。资格结论按“同源重建行为等价”表述，不宣称 bit-for-bit 可复现。 |

## Setup 工件绑定（安装版，独立证据）

| 项 | 值 |
| --- | --- |
| Setup 文件 | `AITSnap Modern_0.1.0-rc.2_x64-setup.exe` `18e4c717…` |
| 安装方式 | `/S` 静默、currentUser；安装 exit 0 |
| 安装位置 | `C:\Users\jerry\AppData\Local\AITSnap Modern` |
| 安装后 PE | `aitsnap-modern.exe` 11,856,384 B，SHA-256 `06192b02…`（与 Portable ZIP 内 `dc0c0bec…` 不同 —— 打包器补丁阶段差异，分列不混用） |
| 版本资源 | FileVersion/ProductVersion `0.1.0-rc.2`，ProductName `AITSnap Modern` |
| 运行证据 | 归档预览来源 SHA `f2bd0944…`；自然退出 ExitCode 0 |
| 卸载 | `uninstall.exe /S` exit 0；安装目录移除、卸载注册项消失 |

## 独立复核（第二次读取，2026-12-06）

| 检查 | 结果 |
| --- | --- |
| ZIP 载荷 vs `BUILD-RECEIPT.json` | **8/8** 名称、字节数、SHA-256 全部一致 |
| PE 版本资源 | FileVersion=ProductVersion=`0.1.0-rc.2`，ProductName=`AITSnap Modern` |
| 许可证包 | 260 个组件组、464 个文件、空文件 0、空组 0 |
| SBOM | 263 组件、263 唯一 purl、263 带许可证表达式；`ait:source:git=f85490f8…`；应用 `aitsnap-modern 0.1.0-rc.2` |

## Setup（NSIS，本地 QA 打包）

| 工件 | 字节 | SHA-256 |
| --- | ---: | --- |
| `AITSnap Modern_0.1.0-rc.2_x64-setup.exe` | 2,788,145 | `18e4c717c1e426e6a7fad1b5eeab12d3d0f3d2db5bc8e89eb4627114d795b4ed` |
| 被打包器打补丁的 `aitsnap-modern.exe` | 11,856,384 | `6a6655c28dda93bc1244b972336f5b36619207d1a13866ab3cccc329e6897d56` |

- 由 `tauri build`（Tauri CLI 2.13.0 + 本机 NSIS 3.13，`webviewInstallMode=skip`）产生；两者均通过构建路径泄露检查（`pathLeak=False`）。
- 注意：打补丁后的 PE 与 ZIP 内 PE（`dc0c0bec…`）字节不同，属打包器写入 bundle 元数据所致；两者为同源不同打包阶段产物。
- 构建说明：`tauri build` 在本机会把 `tauri-build` 依赖规范化为显式 `features = []`（语义等价），该清单改动已还原；ZIP/PE 候选在规范化之前构建，仍对应未修改清单。
- 该 Setup 为本地 QA 产物，未签名、未发布。
