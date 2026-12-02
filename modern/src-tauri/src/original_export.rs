// SPDX-License-Identifier: Apache-2.0

use crate::{Project, UiResult, background};
use aitsnap_project_core::{
    ExportReceipt, OriginalExportFormat,
    legacy::{LegacyOriginalFormat, LegacySettingsSource},
};
use rfd::FileDialog;
use tauri::{AppHandle, Manager, WebviewWindow};

#[tauri::command]
pub async fn export_original_copy(
    app: AppHandle,
    window: WebviewWindow,
    asset_id: String,
    sha256: String,
    format: OriginalExportFormat,
    archive_source: Option<LegacySettingsSource>,
) -> UiResult<Option<ExportReceipt>> {
    background(move || {
        let project = app.state::<Project>();
        let extensions = format.extensions();
        let file_name = if let Some(source) = archive_source {
            let preview = project
                .workspace
                .preview_legacy_settings(&source)
                .map_err(|error| error.to_string())?;
            let naming = preview
                .original_export
                .ok_or("此归档没有可用于另存为的图像格式。")?;
            let archived_format = match naming.format {
                LegacyOriginalFormat::Png => OriginalExportFormat::Png,
                LegacyOriginalFormat::Jpeg => OriginalExportFormat::Jpeg,
                LegacyOriginalFormat::Bmp => OriginalExportFormat::Bmp,
            };
            if format != archived_format {
                return Err("归档导出格式已与预览不同。请重新核对。".into());
            }
            naming.suggested_name
        } else {
            format!("capture.{}", extensions[0])
        };
        let title = match format {
            OriginalExportFormat::Png => "PNG",
            OriginalExportFormat::Jpeg => "JPEG",
            OriginalExportFormat::Bmp => "BMP",
        };
        let Some(path) = FileDialog::new()
            .set_parent(&window)
            .set_title(format!("将所选原图的副本另存为 {title}"))
            .set_file_name(file_name)
            .add_filter(title, extensions)
            .save_file()
        else {
            return Ok(None);
        };
        project
            .workspace
            .export_original(&asset_id, &sha256, format, path)
            .map(Some)
            .map_err(|error| error.to_string())
    })
    .await
}
