# AITSnap Modern project core

The project core stores captured RGBA images as immutable PNGs, composes scenes and publishes derived PNGs. The crate uses public Rust dependencies and has no runtime dependency on Qt, Tauri, Office or private AIT libraries. It preserves the separation between original capture and derived scenes from the public AITSnap ADR. [Capture and scene ADR](../../../docs/adr/0003-capture-batch-scene-separation.md)

## Local capture and scene storage

| API | Behavior |
| --- | --- |
| `Workspace::open` | Opens an existing absolute local directory and initializes its `assets` store. |
| `ingest_rgba` and `list_assets` | Save RGBA8 to a new PNG then publish the metadata receipt. The receipt carries the capture ID, dimensions, local ingest time, context and encoded PNG SHA-256. Listing uses committed receipts. |
| `thumbnail_png` | Reads a verified capture and returns PNG bytes at native size or an aspect-preserving reduction. |
| `render_png` and `export_scene` | Composite layers ordered back to front over transparent pixels. Each layer places its original at signed coordinates with a positive destination size. Nearest-neighbor resampling, clipping and alpha blending affect the derived pixels. |

A capture or canvas can have at most 8,192 pixels per edge and 16,777,216 pixels total. Thumbnails are limited to 1,024 pixels on the longer edge. A scene can use up to 16 layers. Visible layer pixels and decoded source pixels each have a limit of 67,108,864. Context is limited to 2,048 UTF-8 bytes. The APIs keep image data binary. The caller chooses a suitable binary response or bounded thumbnail for display.

On Windows, workspaces and output directories must be absolute paths on a directly mounted local disk. Network addresses, remote mapped drives, substituted drives, path traversal, reparse points and device names are rejected. The workspace holds directory handles throughout its lifetime. Reads, enumeration and writes use those handles. Scene export flushes a staged PNG and publishes it by handle without replacing an existing file. A failed receipt publication can leave an unlisted original PNG. Keep the two files together when backing up a workspace. The store detects mismatched files and metadata. The workspace owner controls who can edit the files. [Windows handle-relative file operations](https://learn.microsoft.com/windows/win32/api/winternl/nf-winternl-ntcreatefile)

Use `Workspace::ensure_root` to create the workspace's final directory when its ancestors already exist. Windows storage tests include an attempted rename of a pinned ancestor and two concurrent exports to a single new target. The development backend for other platforms has separate filesystem semantics.

This is an independent Modern store. The DTOs do not import old Qt scene templates, named-pipe journals or historical batch directories. Each receipt records one ingest time and does not establish hardware synchronization across displays.

## Word report queue

`Workspace::report_queue` opens the local queue. Each job binds a verified original digest, a caption and an explicitly selected local DOCX target. Append also binds the target's original digest. The caller invokes `execute` explicitly and supplies a trusted adapter. The queue serializes execution within that workspace. Read-only worker preflight can defer a job. Only after writing a durable PREPARED receipt does the queue ask the worker to mutate the document. COMMITTED requires a verified marker and a matching digest for the saved file.

Opening the queue recovers an interrupted PREPARED job as UNCERTAIN. After an ambiguous Word write, further attempts for that job and target remain blocked within the workspace. Queue recovery does not open the document. To integrate a worker, use a separate interactive-user COM STA process, verify the original file and target before mutation, embed the image under the assigned marker, save and read that marker back. Keep a finite timeout and treat any interruption after PREPARED as uncertain. Coordinate document access with any other workspace or external editor. [Word queue ADR](../../../docs/adr/0004-word-com-queued-writer.md)

The native Word lane is HOLD. The crate supplies the durable queue and worker contract. A native COM STA worker and saved-document verification in supported Word versions require separate integration and qualification. The included synthetic adapter does not open Office or write actual DOCX data. The existing Qt Word bridge and its recovery contract remain available in their legacy path. [Public report job contract](../../../docs/contracts/report-job.schema.json)

## Verification

Run from this crate directory with the Windows MSVC Rust toolchain.

```powershell
cargo test --locked --offline -j 1
```

The fixtures generate small RGBA arrays and synthetic report files in temporary local directories. No tests capture the screen, launch Word, use real documents or edit Qt files.
