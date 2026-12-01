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

Legacy paths, report jobs and hotkeys are retained as data. The importer grants them no runtime permission. The historical settings remain archived for inspection. Modern uses its existing display, hotkey and report controls. Scene templates can be rendered from their imported batch with `--render <workspace> <batch-id> <scene-id> <new-output.png>`. The renderer uses the selected template revision and retained original image digests. It applies crop, aspect fit, rotation, visibility and stacking. Skips and placeholders remain explicit in the result.

The importer stages a new workspace on the selected local volume. Existing destinations stay intact. Validation failure rolls back the files and directories created by the importer. If final publication is blocked or recovery encounters a foreign entry, the importer preserves the pending stage for inspection. The prior source documents and images remain unchanged. One request accepts up to 64 documents and 512 MiB of archived input; the Modern image limits remain in effect.

[Legacy scene contract](https://github.com/JerrySkywalker/aitsnap/blob/b855729024f7ae8c96d4fed09dc16a00ce62435b/docs/contracts/scene-template.schema.json) · [Capture batch contract](https://github.com/JerrySkywalker/aitsnap/blob/b855729024f7ae8c96d4fed09dc16a00ce62435b/docs/contracts/capture-batch.schema.json) · [Image decoder](https://docs.rs/image/0.25.8/image/struct.ImageReader.html)

## 迁移说明

从候选安装目录或便携包解压目录运行 aitsnap-legacy-import.exe。参数只接受显式选定的旧文件。新工作区应放在已存在的本机目录下，并使用新的名称。迁移后先检查旧文件与导入文件的摘要，再用 aitsnap-modern --workspace-dir 打开新工作区。原始文件会保留，历史路径和 Word 作业需要在新版界面重新确认才能使用。导入校验失败会回滚本次写入。若最终发布受阻，可在父目录检查保留的 .aitsnap-import-pending-…。
