# AITSnap Modern legacy import

The Windows x64 candidate includes the legacy migration executable. To build it from the public project-core directory, use the following command.

```powershell
cargo build --release --locked --features legacy-import --bin aitsnap-legacy-import
```

Pass only the files selected for migration. The output path must have an existing local parent and a new final directory name.

```powershell
aitsnap-legacy-import --workspace-dir 'C:\AITSnap\Migrated' --settings 'C:\AITSnap\Old\settings-v1.json' --batch 'C:\AITSnap\Old\capture-1\batch.json'
aitsnap-legacy-import --inspect 'C:\AITSnap\Migrated'
aitsnap-modern --workspace-dir 'C:\AITSnap\Migrated'
```

The importer reads settings schemas 1–6, scene templates and batch manifests at schema 1, legacy sequence catalogs, execution events v1/v2, saved context receipts and context exports, and individual Word job records at schema 1. It resolves both batch-relative and fixed-hierarchy flat paths. Original retained captures become loadable Modern assets. Exact JSON and original, composite, and Word display copy bytes are retained under `legacy/`. The receipt identifies the old and new digests separately. Inspection reads every archived record and imported original, checks the recorded digests and reports a failure if any asset has changed.

To archive one Qt `daily-targets-v1.json`, add `--daily-target-index 'C:\AITSnap\Old\daily-targets-v1.json'` alongside at least one ordinary legacy source. This accepts a UTF-8 version 1 index of up to 1 MiB and 4,096 routes. The original bytes are stored as `legacy/daily-target-index.json`. Its optional receipt entry records SHA-256, target counts and disabled dispatch. The inspector checks this entry and the archived bytes together. ASCII root keys are recomputed by the legacy rule. Unicode root keys are counted as unverified while their records remain inert. Embedded roots and document paths are stored as text. Continue choosing Modern report targets manually. Use the new inspector for index verification. Older inspectors cover the ordinary archive records.

Legacy paths, report jobs and hotkeys are retained as data. The importer grants them no runtime permission. Modern previews and selectively applies supported preferences from the verified settings archive. Scene templates can be rendered from their imported batch with `--render <workspace> <batch-id> <scene-id> <new-output.png>`. The renderer uses the selected template revision and retained original image digests. It applies crop, aspect fit, rotation, visibility and stacking. Skips and placeholders remain explicit in the result.

Open the new workspace with aitsnap-modern --workspace-dir. In the capture pane open **迁移已归档的旧设置** and select an archived settings file. Preview the source SHA-256 and each proposed change before selecting and confirming the values to apply. Modern rechecks the archive digest and the saved preferences revision after confirmation.

The capture context review shows the state of testId, device, station, operator and sequence. The current workbench's editable capture context accepts the named JSON shown in the preview after a separate native confirmation. The legacy sequence stays metadata and does not seed a capture counter. The confirmation rereads the same archive. The workbench preserves any draft edited while confirmation was open. Empty and missing values remain visible in the review. Unsupported types, unsafe characters, or an oversized combination leave the group in the archive. This selection applies only to the current workbench draft for manual or batch capture, with no automatic capture or saved startup default.

| Legacy field | Modern operation |
| --- | --- |
| startInTray | Apply the startup visibility preference. Current tray availability still governs whether the next startup can hide the workbench. |
| livePreview.fps | Apply a default of 1, 2 or 5 frames per second for the manual preview. Starting preview still requires its own selection and consent. |
| wordReport.layout | Explicit `inline` or `table` can fill the current Word report draft's layout after a separate native confirmation. |
| profiles | Save one selected profile as an inactive revision when its display IDs and physical bounds match the current layout. It retains region names, enabled flags and signed physical rectangles, with current DPI stored in the new calibration. A rotated, missing or incompatible saved calibration needs manual review. |
| Output paths, image format, filename template, output routing, hotkeys, clipboard source, sequence/context values and selected scenes | Keep the values in the exact legacy archive. Choose Modern routes and bindings separately where the application supports them. |
| Other Word options | Legacy enablement, paths, target mode, item filtering and text templates remain in the exact archive. An absent or unsupported layout stays archived with the other options. |
| Appearance, legacy follow-screen, auto-preview and per-region display numbering | Keep the original values in the archive for inspection. |

A saved imported profile uses a legacy-prefixed identity and records the source archive, complete SHA-256, schema and profile index. Missing or modified provenance makes that record invalid. Saving the same reviewed record against the same calibration returns the existing Modern revision. Capture uses a separate configuration load and the usual authorization. Startup and preview rate retain their individual source identities in the saved preferences revision. To undo the last preferences migration, choose **核对上次设置迁移**, inspect which values and origins will be restored, and confirm **撤回上次迁移** in the native dialog. An intervening edit to a migrated field disables rollback. Other preferences are preserved. The native dialog includes the current and restored archive identities, even when the setting value is the same. Modern verifies the reviewed revision and its exact stored content again at commit. Windows holds the originally reviewed read handle throughout native confirmation and publication. That handle denies writes and deletion. If another settings revision becomes the latest during confirmation, rollback stops. Rollback preserves separately saved capture profiles.

The settings preview marks the exact profile previously selected in Qt. Saving that profile through the existing native confirmation selects its immutable revision in the multi-region pane. Choose **载入采集配置** there to replace the current draft. The workspace and current display calibration are rechecked during the manual load. Manual load preserves the current Modern output route and keeps the old clipboard selection in the archive. The cue lasts only in the current workbench.

To use a supported old report layout, choose **填入报告排版草稿** in the verified archive's preview. The native dialog shows the archive identity, source SHA-256 and the proposed change. Modern rechecks the archive after approval. A newer review, intervening layout edit or separate report submission invalidates the old approval. This changes only the unsubmitted layout selector. Target selection and queueing still require the separate Word report commands. You can change the selector directly to undo the draft edit.

Qt used separate save, copy and save-and-copy actions with primary and alternate global shortcuts. Modern has two independently configured slots for opening the workbench or preparing a saved profile. Old shortcuts, enabled flags and actions remain archived for review.

Ordinary Modern profile IDs remain 64 hexadecimal digits. The legacy-prefixed identity is the first supported format for actively migrated capture profiles. Earlier internal import fixtures with bare IDs had no shipped upgrade path.

The importer stages a new workspace on the selected local volume. Existing destinations stay intact. Validation failure rolls back the files and directories created by the importer. If final publication is blocked or recovery encounters a foreign entry, the importer preserves the pending stage for inspection. The prior source documents and images remain unchanged. One request accepts up to 64 documents and 512 MiB of archived input; the Modern image limits remain in effect.

[Legacy scene contract](https://github.com/JerrySkywalker/aitsnap/blob/b855729024f7ae8c96d4fed09dc16a00ce62435b/docs/contracts/scene-template.schema.json) · [Capture batch contract](https://github.com/JerrySkywalker/aitsnap/blob/b855729024f7ae8c96d4fed09dc16a00ce62435b/docs/contracts/capture-batch.schema.json) · [Image decoder](https://docs.rs/image/0.25.8/image/struct.ImageReader.html)

## 迁移说明

从候选安装目录或便携包解压目录运行 aitsnap-legacy-import.exe。参数只接受显式选定的旧文件。新工作区应放在已存在的本机目录下，并使用新的名称。迁移后先检查旧文件与导入文件的摘要，再用 aitsnap-modern --workspace-dir 打开新工作区。原始文件会保留，历史路径和 Word 作业需要在新版界面重新确认才能使用。导入校验失败会回滚本次写入。若最终发布受阻，可在父目录检查保留的 .aitsnap-import-pending-…。

归档旧版 `daily-targets-v1.json` 时，在至少一份普通旧记录的导入命令中加 `--daily-target-index 'C:\AITSnap\Old\daily-targets-v1.json'`。只接受单份 UTF-8 v1 索引，最多 1 MiB 和 4,096 条路由。归档保留原始字节，回执记录哈希、条目数和禁用派发状态。新版 `--inspect` 复核该索引。ASCII 根目录按旧版键规则校验，Unicode 根目录的键标记为未验证。索引中的路径作为文本保留，Modern 报告目标仍由用户手动选择。旧版检查器只覆盖普通归档记录。

### 应用已归档的旧设置

使用显式工作区打开 Modern 后，在截图区域展开「迁移已归档的旧设置」，选择并预览归档。可单独核对并应用启动显示和手动预览的 1、2 或 5 帧/秒。点击应用后还需原生确认。只有旧显示器标识与物理边界均匹配当前布局时，才能将所选采集配置保存为新版本，之后可在多区域采集中另行载入。旧路径、文件命名、热键、剪贴板来源、自动预览、外观、场景选取及 Word 路由均保存在原始归档。

「截图上下文草稿」分别核对 testId、device、station、operator 和 sequence，显示缺失、为空或无法转换的字段。经单独原生确认后，核对过的具名 JSON 可填入工作台现有的可编辑截图上下文字段。如果确认期间修改了当前草稿，其内容会保留。旧 sequence 仅作为元数据，组合过长或含不支持的值时整组留在归档。使用草稿仍需另行发起手动截图或多区域采集。

若需恢复上次迁移前的启动显示或预览速度，先点「核对上次设置迁移」，查看值和来源，再通过原生确认撤回。相关字段已改动时需保留现有设置。撤回只写入一次新设置修订，其他偏好和独立保存的采集配置仍可正常使用。

设置预览会标明旧版活动配置。经原生确认保存后，多区域采集会选中该不可变版本。点击「载入采集配置」并通过当前显示校准核对后，才更新草稿。继续使用当前 Modern 输出方式，旧版剪贴板目标、场景选择和启动默认配置保存在归档。

Qt 的保存、复制及保存并复制热键可直接触发采集，各有主键和备用键。Modern 的两个热键槽分别按用户设置打开工作台或准备某个采集配置；旧热键、启用标志和动作保存在归档。

撤回确认会显示当前与恢复后的归档文件名、版本和完整 SHA-256，包括设置值相同的情况。确认后会再次核对磁盘修订的原始内容。Windows 从审阅起至新修订落盘始终持有原文件的只读句柄，禁止写入和删除。若确认期间出现了更新的设置修订，本次撤回不会写入。普通配置继续使用原有 64 位十六进制身份，已迁移配置使用 legacy- 前缀。
