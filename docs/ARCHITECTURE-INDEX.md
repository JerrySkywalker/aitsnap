# AITSnap architecture and Goal Train index

## Start here
- [Product requirements](requirements/PRODUCT-REQUIREMENTS.md) and [Acceptance matrix](requirements/ACCEPTANCE-MATRIX.md)
- [System architecture](architecture/SYSTEM-ARCHITECTURE.md)
- [Capture](architecture/CAPTURE-ARCHITECTURE.md), [Scene](architecture/SCENE-COMPOSER.md), [Word](architecture/WORD-REPORTING.md)
- [Sequence and command context](architecture/SEQUENCE-CONTEXT.md) and [IPC/host integration](architecture/INTEGRATION-ARCHITECTURE.md)
- [Windows legacy policy](architecture/WINDOWS-LEGACY-STRATEGY.md), [Performance/testing](architecture/PERFORMANCE-AND-TESTING.md)
- [Planning contracts and synthetic fixtures](contracts/README.md)
- [ADRs](adr/0001-modular-monolith-and-ports.md) through 0005

## Modern implementation map

AITSnap is an engineering application. Modern is a public Windows Desktop route built with React, Vite and Tauri. It uses four implementation responsibilities. The map describes source ownership and the current qualification boundary.

| Layer | Implementation and responsibility |
| --- | --- |
| PRODUCT | [Scene migration](../modern/web/src/LegacySceneImport.tsx), [capture and archive workbench](../modern/web/src/main.tsx), [report workflow](../modern/web/src/WordReportPane.tsx) and [project core](../modern/src-tauri/project-core) own scene revisions, original asset references, migration rules and report-queue state. Native storage adapters within the core still belong to HOST. |
| UI | The [workbench title bar](../modern/web/src/WorkbenchTitlebar.tsx), [appearance preferences](../modern/web/src/appearance.ts) and shared styling are local to this public repository. Generic controls accept data and callbacks from product flows. |
| PLATFORM | The Modern renderer uses public Tauri APIs with local typed IPC payloads and results. Some transport calls live beside existing product views. New capability calls belong behind typed local boundaries. The independent public build uses [public dependency declarations](../modern/web/package.json). |
| HOST | [Tauri command registration](../modern/src-tauri/src/main.rs), [window capability files](../modern/src-tauri/capabilities), [Win32 capture](../modern/src-tauri/capture-core/src/win32.rs), [native hotkeys](../modern/src-tauri/src/hotkey.rs) and [Word worker supervision](../modern/src-tauri/src/word_worker.rs) implement operating-system operations. [Word integration](../modern/src-tauri/native) owns native call and process handling. |

PRODUCT composes UI and calls PLATFORM. Generic UI must stay free of product persistence and native APIs. Typed invocations enter each window's allowlisted HOST commands, which validate input and ownership. Command, capture, clipboard, file and Word access remain limited to their declared purposes. The product keeps revision and queue invariants, treats asset originals as immutable and separates preview/output from source material.

| Capability | Modern Desktop | Qt routes |
| --- | --- | --- |
| Capture and imaging | Native capture, window output and typed save/copy actions. The React renderer is packaged inside Tauri and has no supported standalone Web or LocalWeb delivery. | Shared C++/Qt source under [src](../src) uses native adapters and independently maintained [CMake presets](../CMakePresets.json). |
| Persistence and reports | Local project revisions and a product report queue; native Word integration is separately qualified. | Preserve the existing report and workspace formats and the documented [Windows legacy strategy](architecture/WINDOWS-LEGACY-STRATEGY.md). |
| Hotkeys and platforms | Native registration, conflict outcomes, invocation and cleanup are separate from frontend rendering. | Qt 5 retains Windows 7 as a target requiring native evidence. Qt 6 remains an independent route for newer Windows systems. |

The code map does not advance platform qualification. Use the [Modern build guide](../modern/README.md) and relevant React, project-core, or native verification for the layer changed. Test original preservation, native hotkeys and process cleanup in the declared environment. Real Word, physical display and Windows 7 evidence remains independently scoped.

## Execution
- [Program](../plans/AITSNAP-V1-GOAL-TRAIN-001/PROGRAM.md)
- [Roadmap / 120-hour cap](../plans/AITSNAP-V1-GOAL-TRAIN-001/ROADMAP.md)
- [Owner handoff](../plans/AITSNAP-V1-GOAL-TRAIN-001/OWNER-HANDOFF.md)
- [Manifest and dependencies](../plans/AITSNAP-V1-GOAL-TRAIN-001/GOAL-MANIFEST.json)

The linked planning documents describe design targets. Use recorded evidence for qualification. Read [Win7 prevalidation](win7-prevalidation.md) for verified platform holds.
