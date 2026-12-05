# AITSnap repository instructions

Read the [Modern implementation map and architecture index](docs/ARCHITECTURE-INDEX.md) before changing a product workflow or host capability. Preserve this public Apache-2.0 repository's independent build. Keep enterprise content, private dependencies, credentials and internal artifact references outside the repository.

Keep scene, migration and report-queue rules in PRODUCT. Keep reusable components platform-neutral. Route new renderer capability calls through typed PLATFORM operations with explicit outcomes. Native Windows capture, dialogs, IPC permissions, hotkeys and Word process integration belong in HOST. Validate command payloads and window ownership before native side effects. Preserve original bytes and use separate output locations.

Keep the Qt 5 Legacy and Qt 6 routes independent of Modern Tauri. Use synthetic fixtures and run checks for the changed layer only. Record Office integration, physical displays and native Windows 7 qualification from their own approved evidence.
