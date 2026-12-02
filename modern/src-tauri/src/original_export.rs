// SPDX-License-Identifier: Apache-2.0

use crate::{Project, UiResult, background};
use aitsnap_project_core::{ExportReceipt, OriginalExportFormat};
use rfd::FileDialog;
use tauri::{AppHandle, Manager, WebviewWindow};

#[tauri::command]
pub async fn export_original_copy(
    app: AppHandle,
    window: WebviewWindow,
    asset_id: String,
    sha256: String,
    format: OriginalExportFormat,
) -> UiResult<Option<ExportReceipt>> {
    background(move || {
        let extensions = format.extensions();
        let title = match format {
            OriginalExportFormat::Png => "PNG",
            OriginalExportFormat::Jpeg => "JPEG",
            OriginalExportFormat::Bmp => "BMP",
        };
        let Some(path) = FileDialog::new()
            .set_parent(&window)
            .set_title(format!("将所选原图的副本另存为 {title}"))
            .set_file_name(format!("capture.{}", extensions[0]))
            .add_filter(title, extensions)
            .save_file()
        else {
            return Ok(None);
        };
        app.state::<Project>()
            .workspace
            .export_original(&asset_id, &sha256, format, path)
            .map(Some)
            .map_err(|error| error.to_string())
    })
    .await
}
