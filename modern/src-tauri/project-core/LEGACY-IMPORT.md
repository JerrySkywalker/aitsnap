# AITSnap Modern legacy import

Build the Windows migration executable from the public project-core directory.

```powershell
cargo build --release --locked --features legacy-import --bin aitsnap-legacy-import
```

Pass only the files selected for migration. The output path must have an existing local parent and a new final directory name.

```powershell
aitsnap-legacy-import --workspace-dir 'C:\AITSnap\Migrated' --settings 'C:\AITSnap\Old\settings-v1.json' --batch 'C:\AITSnap\Old\capture-1\batch.json'
aitsnap-legacy-import --inspect 'C:\AITSnap\Migrated'
aitsnap-modern --workspace-dir 'C:\AITSnap\Migrated'
```

The importer reads settings schemas 1–6, scene templates and batch manifests at schema 1, recognized context JSON records, and individual Word job records at schema 1. It resolves both batch-relative and fixed-hierarchy flat paths. Original retained captures become loadable Modern assets. Exact JSON and original, composite, and Word display copy bytes are retained under `legacy/`. The receipt identifies the old and new digests separately.

Legacy paths, report jobs and hotkeys are retained as data. The importer grants them no runtime permission. The historical settings remain archived for inspection. Modern uses its existing display, hotkey and report controls. Scene templates can be rendered from their imported batch with `--render <workspace> <batch-id> <scene-id> <new-output.png>`. The renderer uses the selected template revision and retained original image digests. It applies crop, aspect fit, rotation, visibility and stacking. Skips and placeholders remain explicit in the result.

The importer stages a new workspace on the selected local volume. Existing destinations stay intact. If an import fails after staging begins, the requested output is absent and a workspace named `.aitsnap-import-pending-…` is retained for inspection. The prior source documents and images remain unchanged. One request accepts up to 64 documents and 512 MiB of archived input; the Modern image limits remain in effect.

[Legacy scene contract](../../../docs/contracts/scene-template.schema.json) · [Capture batch contract](../../../docs/contracts/capture-batch.schema.json) · [Image decoder](https://docs.rs/image/0.25.8/image/struct.ImageReader.html)
