# AITSnap Modern legacy import / 旧工作区迁移

## Build, import and inspect / 构建、导入和核验

The Windows x64 package includes aitsnap-legacy-import.exe. To build the importer from source, run this in the public modern/src-tauri/project-core directory.

Windows x64 安装包和便携包包含 aitsnap-legacy-import.exe。若从源码构建迁移工具，请在公开源码的 modern/src-tauri/project-core 目录运行以下命令。

    cargo build --release --locked --features legacy-import --bin aitsnap-legacy-import

Run the package commands from the directory that contains both executables. The output must be a new directory with an existing parent on a fixed local Windows drive. Pass only the legacy files selected for migration. Review the receipt before opening the new workbench.

请在包含两个可执行文件的安装或解压目录运行下面的命令。输出目录必须使用本机固定磁盘上的新名称，父目录须已存在。只传入明确选定的旧文件。打开新工作区前，先核对导入回执。

    .\aitsnap-legacy-import.exe --help
    .\aitsnap-legacy-import.exe --workspace-dir 'C:\AITSnap\Migrated' --settings 'C:\AITSnap\Old\settings-v1.json' --batch 'C:\AITSnap\Old\capture-1\batch.json'
    .\aitsnap-legacy-import.exe --inspect 'C:\AITSnap\Migrated'
    .\aitsnap-modern.exe --workspace-dir 'C:\AITSnap\Migrated'

The importer reads settings schemas 1–6, v1 scene templates and batch manifests, legacy sequence catalogs, execution events v1/v2, saved context receipts and context exports, and individual v1 Word job records. It resolves both batch-relative files and the fixed hierarchy used by flat capture paths. The importer stores the exact JSON and retained media under legacy/ and makes retained originals available as Modern assets. The receipt distinguishes the original and imported digests. Inspection checks archived records and retained media against the receipt and fails on a digest mismatch. Use --help for all options, including --scene, --context and --report-history. Repeat ordinary file flags to select more than one record. One request accepts up to 64 selected files and 512 MiB of archived input. Modern image limits still apply.

迁移工具读取旧设置 schema 1–6、v1 场景模板和批次清单、旧时序目录、v1/v2 执行事件、上下文回执及导出和单份 v1 Word 作业。支持批次相对路径及旧版平铺截图的固定目录层次。原始 JSON 与保留的媒体写入 legacy/，保留的原图也会成为可载入的 Modern 资产。回执分别记录旧文件与导入文件的摘要。--inspect 按回执检查归档与媒体，摘要不一致即报错。完整参数见 --help，其中包括 --scene、--context 和 --report-history。普通文件选项可以重复，一次最多选择 64 个文件，归档输入上限为 512 MiB，图像仍受 Modern 的容量限制。

## Archive the old daily target index / 归档旧版日报目标索引

To retain Qt's daily-targets-v1.json, add --daily-target-index 'C:\AITSnap\Old\daily-targets-v1.json' to an import command that already selects at least one ordinary legacy file. The optional UTF‑8 v1 index accepts one file up to 1 MiB and 4,096 routes. Its original bytes are stored as legacy/daily-target-index.json. The import receipt records its SHA-256, target counts and disabled dispatch. The current --inspect checks the receipt and archived bytes together. It recomputes ASCII root keys with the old rule and records Unicode keys as unverified. The earlier inspector covers ordinary archive records. Imported paths, jobs and hotkeys grant no runtime authority.

归档 Qt 的 daily-targets-v1.json 时，在包含至少一份普通旧记录的导入命令中附加 --daily-target-index 'C:\AITSnap\Old\daily-targets-v1.json'。只接受一份 UTF‑8 v1 索引，最多 1 MiB 和 4,096 条路由。原始字节保存为 legacy/daily-target-index.json，回执记录 SHA-256、条目数和禁用派发状态。请使用当前 --inspect 核验索引及回执。ASCII 根目录键按旧版规则重新计算，Unicode 键标记为未验证。早期检查器覆盖普通归档记录。归档中的路径、报告作业和热键不获得运行权限。

## Review and apply archived settings / 核对并应用旧设置

In the capture pane, open **迁移已归档的旧设置**, choose an archive, and choose **预览旧设置转换**. Review the source SHA-256 and each proposed value. Confirm the selected startup or preview-rate changes in the native dialog. Modern rechecks the archive digest and the stored preferences revision before applying them.

在截图区域展开「迁移已归档的旧设置」，选取归档后点击「预览旧设置转换」。先核对来源 SHA-256 和每项变更，再通过原生对话框确认选定的启动显示或预览速度。写入前会复核归档摘要和当前设置修订。

| Legacy setting / 旧设置 | Modern action / Modern 操作 |
| --- | --- |
| startInTray | Apply startup visibility. Hiding still depends on tray availability. / 可应用启动显示偏好，隐藏窗口仍取决于托盘是否可用。 |
| livePreview.fps | Apply a default of 1, 2 or 5 fps. Starting each preview still requires its own selection and consent. / 可应用 1、2 或 5 帧/秒的默认值。每次开启预览仍需选择区域并确认。 |
| appearance.colorMode | An explicitly archived Light or Dark option may be applied by its own button. With no saved preference the workbench follows the system. / 可通过单独按钮应用归档中的明确浅色或深色选项。工作台没有已存主题偏好时跟随系统。 |
| Save, Copy, Save and Copy shortcuts / 保存、复制、保存并复制热键 | **将旧热键填入停用草稿** stages the primary and alternate groups. Review the profile revision and any copy region, then explicitly enable and save a group. If direct confirmation is enabled, the key opens a native review and capture requires approval. / 先填入停用草稿，再在「热键和托盘」核对配置版本及复制区域，单独启用并保存相应组合。启用直接确认时按键只打开原生确认，通过确认后才采集。 |
| wordReport.layout | Apply a supported inline or table choice to the unsubmitted draft with **填入报告排版草稿** and a separate native confirmation. A newer review, your own layout edit or a report submission can invalidate the earlier approval. / 通过「填入报告排版草稿」及单独的原生确认填入支持的内联或表格排版。新的核对、排版编辑或提交会使旧确认失效。 |
| profiles | Save one selected profile as a new inactive revision when display IDs and physical bounds match. Capture configuration must be loaded separately. / 当前显示标识和物理边界匹配时，可将选定配置保存为未启用的新版本，再单独载入。 |
| Export format, filename and report filename suggestions / 导出格式、文件名和报告文件名建议 | Supported values can populate an explicit export or report draft. Choose the output in the native dialog. / 支持的值可通过明确操作带到导出或报告草稿，输出位置由用户在原生对话框选择。 |
| Other historical defaults / 其他历史默认值 | Archived output paths, automatic preview, old clipboard targets, other Word settings and legacy scene selections remain available for inspection. / 旧输出路径、自动预览、旧剪贴板目标、其他 Word 选项和旧场景选取保留供核对。 |

The context review checks testId, device, station, operator and sequence. After separate native confirmation, the named JSON can fill the editable workbench draft for manual or batch capture. The legacy sequence remains metadata. Modern preserves edits made while the dialog is open and retains unsupported or oversized values in the archive.

「截图上下文草稿」分别核对 testId、device、station、operator 和 sequence。单独进行原生确认后，可将具名 JSON 填入手动或多区域采集使用的可编辑草稿。旧 sequence 只作为元数据。确认时若当前草稿被修改，会保留您的编辑。不支持或超出长度限制的内容留在归档。

Saved profiles preserve region names, enabled flags and signed physical rectangles, with current DPI stored in the calibration. The legacy-prefixed profile identity binds the archive SHA-256, schema and profile index. Saving the same profile with the same calibration reuses the existing revision. The review marks the old active configuration. Saving it selects the immutable revision in multi-region capture. Choose **载入采集配置** to apply it to the workbench draft after calibration is rechecked. The current Modern output route remains selected.

保存的采集配置保留区域名称、启用标志及带符号的物理坐标，并记录当前 DPI。迁移配置的 legacy- 标识绑定归档 SHA-256、schema 和配置编号。同一配置及校准会复用已有修订。若保存旧版活动配置，多区域采集会选中该不可变版本。通过校准复核后，点击「载入采集配置」更新草稿，继续使用当前 Modern 的输出方式。

## Undo and recover / 撤回与恢复

To undo the last migration of startup visibility or preview speed, choose **核对上次设置迁移** and review the old and new values and their source identities. Then choose **撤回上次迁移** and approve the native dialog. Changes to the affected fields or the reviewed settings revision can prevent rollback. The operation restores only the affected fields and provenance in a new revision and preserves independently stored profiles and other preferences. Windows holds the originally reviewed file open against writes and deletion until the check and publication finish.

要撤回上次迁移的启动显示或预览速度，先点击「核对上次设置迁移」，核对前后值和对应来源，再点击「撤回上次迁移」并在原生对话框确认。相关字段已编辑或审阅后出现新的设置修订时，应用可能拒绝撤回。撤回只将涉及的值及其来源写入新的修订，保留其他偏好及单独保存的配置。Windows 在核验和写入完成前会持有已审阅文件的只读句柄，防止其被写入或删除。

The importer stages a new workspace on the selected volume. The source files and existing destinations stay intact. Validation failure rolls back files created by the import. If final publication is blocked or recovery encounters a foreign entry, look for a retained .aitsnap-import-pending-… directory in the selected parent. Inspect the pending stage before trying a different new destination.

迁移工具会在选定卷暂存新工作区，保留旧文件及现有目录。校验失败时会撤回本次导入创建的文件。若最终落盘受阻或恢复遇到外来条目，可在选定父目录中查找保留的 .aitsnap-import-pending-… 目录。请先检查暂存内容，然后再尝试使用其他新目录。

## Editable scenes and archive rendering / 可编辑场景与归档渲染

Choose **迁移旧场景模板** in the Modern scene workbench. Select one archived template revision and a retained capture batch. Modern verifies their source documents and original images. Compatible geometry opens in an undoable draft and preserves crop, layer order, visibility, grouping and locks. Save a separate Modern revision to keep your changes. Incompatible geometry or templates that exceed the editor's limits remain in the archive. The archive renderer uses the selected template and retained image digests. It applies crop, aspect fit, rotation, visibility and stacking and reports explicit skips or placeholders.

在场景工作台选择「迁移旧场景模板」，选取模板修订和归档采集批次。应用会核对原始文件和图像。兼容场景会打开为可撤销草稿，并保留裁切、图层顺序、可见性、分组和锁定。另存为新的 Modern 修订即可保留更改。几何不兼容或超出编辑器限制的模板保留在归档。归档渲染会按指定模板与原图摘要处理裁切、等比适配、旋转、可见性及叠放，并明确报告跳过或占位。

Use the archived batch and scene IDs from the import receipt and choose a new PNG path. 使用导入回执中的批次和场景 ID，并选择一个新的 PNG 输出路径。

    $batchId = 'BATCH_ID_FROM_RECEIPT'
    $sceneId = 'SCENE_ID_FROM_RECEIPT'
    .\aitsnap-legacy-import.exe --render 'C:\AITSnap\Migrated' $batchId $sceneId 'C:\AITSnap\Legacy-scene.png'

## Daily report drafts and confirmation / 日报草稿与确认

For a verified archived Qt original, enable the old batch date, then choose **核对截图根目录并使用旧版自动日报**. Select the original batch manifest again. The program verifies the manifest and original image and uses the capture date and verified root directory. An archived index entry can contribute only a filename within that directory. It cannot authorize a write. For newly saved Modern captures, separately enable and save **保存原图后建议加入工作区日报** in **热键和托盘**. Modern uses the open workspace as the capture root and the capture's local date. It offers the first available legacy-style filename or an eligible existing route. Copy-only and incomplete batches do not queue. A changed target requires a new review. The native confirmation approves only the pending job. To run Word, select and confirm the same target separately.

对已核验的 Qt 归档原图，可启用旧批次日期，再点「核对截图根目录并使用旧版自动日报」，重新选取旧批次清单。应用核验清单与原图，使用截图日期和已核验的根目录。归档索引只可提供根目录内的文件名，不能授权写入。对 Modern 新保存的截图，请在「热键和托盘」中单独启用并保存「保存原图后建议加入工作区日报」。应用以当前工作区作为截图根目录，使用截图当时的本地日期，并建议旧版格式的首个可用文件名或符合条件的已有目标。仅复制或未完整保存的批次不排队，目标发生变化时需重新核对。原生确认只加入待执行队列。执行 Word 报告时还需单独选择并确认同一个目标。

See WORD-REPORTS.md beside this guide in the package. 详见交付包内与本指南并列的 WORD-REPORTS.md。 [Word report guide in the source tree](../../WORD-REPORTS.md)

[Legacy scene contract](https://github.com/JerrySkywalker/aitsnap/blob/b855729024f7ae8c96d4fed09dc16a00ce62435b/docs/contracts/scene-template.schema.json) · [Capture batch contract](https://github.com/JerrySkywalker/aitsnap/blob/b855729024f7ae8c96d4fed09dc16a00ce62435b/docs/contracts/capture-batch.schema.json) · [Image decoder](https://docs.rs/image/0.25.8/image/struct.ImageReader.html)
