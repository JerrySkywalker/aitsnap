// SPDX-License-Identifier: Apache-2.0
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod batch;
mod hotkey;
mod output;
mod preview;

#[cfg(windows)]
mod word_docx;
#[cfg(windows)]
mod word_flat_opc;
#[cfg(windows)]
mod word_report;
#[cfg(windows)]
mod word_stage;
#[cfg(windows)]
mod word_worker;

use aitsnap_capture_core::{
    Display, DisplayLayout, Rect, RgbaFrame, capture_rect_checked, copy_to_clipboard, displays,
};
use aitsnap_project_core::{Asset, ExportReceipt, Scene, SceneRevision, Workspace};
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{
    AppHandle, Manager, State, WebviewWindow,
    ipc::Response,
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
};

struct LatestCapture {
    id: String,
    frame: Arc<RgbaFrame>,
}

struct Project {
    workspace: Workspace,
    layout: Mutex<DisplayLayout>,
    capture: Mutex<()>,
    latest: Mutex<Option<LatestCapture>>,
    clipboard_copy: Mutex<()>,
    preview: Mutex<preview::LivePreview>,
    scene_output: Mutex<output::SceneOutput>,
    hotkey: Mutex<Option<hotkey::Hotkey>>,
}

type UiResult<T> = Result<T, String>;

async fn background<T: Send + 'static>(
    job: impl FnOnce() -> UiResult<T> + Send + 'static,
) -> UiResult<T> {
    tauri::async_runtime::spawn_blocking(job)
        .await
        .map_err(|_| "本机任务无法完成。".to_owned())?
}

fn with_hidden_workbench<T>(
    window: &WebviewWindow,
    capture: impl FnOnce() -> UiResult<T>,
) -> UiResult<T> {
    let mut candidates = Vec::new();
    for surface in window.app_handle().webview_windows().into_values() {
        if surface.is_visible().map_err(|_| "无法核对预览窗口状态。")?
            && !surface
                .is_minimized()
                .map_err(|_| "无法核对预览窗口状态。")?
        {
            candidates.push(surface);
        }
    }
    let mut hidden: Vec<WebviewWindow> = Vec::new();
    for surface in candidates {
        if surface.hide().is_err() {
            for previous in hidden {
                let _ = previous.show();
            }
            return Err("无法隐藏 AITSnap 窗口。".into());
        }
        hidden.push(surface);
    }
    std::thread::sleep(Duration::from_millis(160));
    let result = capture();
    let mut restored = true;
    for surface in hidden {
        restored &= surface.show().is_ok();
    }
    if !restored {
        return Err("已尝试恢复 AITSnap 窗口，但其中一个窗口不可用。".into());
    }
    result
}

fn front(app: &AppHandle) {
    let project = app.try_state::<Project>();
    let _foreground_permission = match project.as_ref() {
        Some(state) => match state.capture.try_lock() {
            Ok(guard) => Some(guard),
            Err(_) => return,
        },
        None => None,
    };
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CaptureOptions {
    displays: Vec<Display>,
    layout_epoch: u32,
    global_shortcut_active: bool,
    clipboard_capture_id: Option<String>,
}

#[tauri::command]
async fn capture_options(state: State<'_, Project>) -> UiResult<CaptureOptions> {
    let (current, layout_epoch) = {
        let mut layout = state.layout.lock().map_err(|_| "显示布局当前不可用。")?;
        let displays = displays().map_err(|error| error.to_string())?;
        let epoch = layout
            .update(displays.clone())
            .map_err(|error| error.to_string())?;
        (displays, epoch)
    };
    Ok(CaptureOptions {
        displays: current,
        layout_epoch,
        global_shortcut_active: state
            .hotkey
            .lock()
            .map_err(|_| "热键状态不可用。")?
            .as_ref()
            .is_some_and(hotkey::Hotkey::is_active),
        clipboard_capture_id: state
            .latest
            .lock()
            .map_err(|_| "截图当前不可用。")?
            .as_ref()
            .map(|capture| capture.id.clone()),
    })
}

#[tauri::command]
async fn retry_global_shortcut(app: AppHandle) -> UiResult<bool> {
    background(move || {
        let state = app.state::<Project>();
        let mut shortcut = state.hotkey.lock().map_err(|_| "热键状态不可用。")?;
        if shortcut.as_ref().is_some_and(hotkey::Hotkey::is_active) {
            return Ok(true);
        }
        shortcut.take();
        *shortcut = hotkey::register(app.clone());
        Ok(shortcut.is_some())
    })
    .await
}

#[tauri::command]
async fn capture_selected(
    app: AppHandle,
    window: WebviewWindow,
    rect: Rect,
    context: String,
    layout_epoch: u32,
) -> UiResult<Option<Asset>> {
    if context.chars().count() > 256 {
        return Err("上下文最多为 256 个字符。".into());
    }
    background(move || {
        let state = app.state::<Project>();
        let _scope = state
            .capture
            .try_lock()
            .map_err(|_| "已有截图操作正在进行。")?;
        let selected_layout = state
            .layout
            .lock()
            .map_err(|_| "显示布局当前不可用。")?
            .for_selection(layout_epoch)
            .map_err(|_| "显示布局已经刷新。请重新选择截图区域。")?
            .to_vec();
        if rect.width == 0
            || rect.height == 0
            || u64::from(rect.width) * u64::from(rect.height) > 16_777_216
        {
            return Err("先刷新显示器并选择有效的物理像素区域。".into());
        }
        let message = format!(
            "将采集所选屏幕区域。\n原点 ({}, {})，大小 {} × {} 物理像素。\n请核对屏幕内容。",
            rect.x, rect.y, rect.width, rect.height
        );
        let accepted = MessageDialog::new()
            .set_parent(&window)
            .set_title("确认截取屏幕")
            .set_description(message)
            .set_buttons(MessageButtons::YesNo)
            .show()
            == MessageDialogResult::Yes;
        if !accepted {
            return Ok(None);
        }
        let frame = with_hidden_workbench(&window, || {
            capture_rect_checked(rect, &selected_layout).map_err(|error| error.to_string())
        })?;
        let asset = state
            .workspace
            .ingest_rgba(rect.width, rect.height, frame.rgba(), &context)
            .map_err(|e| e.to_string())?;
        *state.latest.lock().map_err(|_| "截图当前不可用。")? = Some(LatestCapture {
            id: asset.id.clone(),
            frame: Arc::new(frame),
        });
        Ok(Some(asset))
    })
    .await
}

fn confirm_clipboard_copy(
    window: &WebviewWindow,
    image: &RgbaFrame,
    subject: &str,
) -> UiResult<()> {
    let dimensions = image.rect();
    let digest = aitsnap_project_core::word::report_digest(image.rgba());
    let answer = MessageDialog::new()
        .set_parent(window)
        .set_title("确认复制图像")
        .set_description(format!(
            "将{}（{} × {} 像素）写入本机剪贴板。\n图像摘要 {}",
            subject,
            dimensions.width,
            dimensions.height,
            &digest[..12]
        ))
        .set_buttons(MessageButtons::YesNo)
        .show();
    if answer != MessageDialogResult::Yes {
        return Err("已取消复制。".into());
    }
    copy_to_clipboard(image).map_err(|error| error.to_string())
}

#[tauri::command]
async fn copy_latest_capture(
    app: AppHandle,
    window: WebviewWindow,
    capture_id: String,
) -> UiResult<()> {
    background(move || {
        let state = app.state::<Project>();
        let _operation = state
            .clipboard_copy
            .try_lock()
            .map_err(|_| "已有剪贴板操作正在进行。")?;
        let image = state
            .latest
            .lock()
            .map_err(|_| "截图当前不可用。")?
            .as_ref()
            .filter(|capture| capture.id == capture_id)
            .map(|capture| Arc::clone(&capture.frame))
            .ok_or("最新截图已经变化。请刷新后重新确认。")?;
        confirm_clipboard_copy(&window, &image, &format!("截图 {}", &capture_id[..12]))
    })
    .await
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum ClipboardSource {
    Original { asset_id: String },
    Scene { scene: Scene },
}

#[tauri::command]
async fn copy_workspace_image(
    app: AppHandle,
    window: WebviewWindow,
    source: ClipboardSource,
) -> UiResult<()> {
    background(move || {
        let state = app.state::<Project>();
        let _operation = state
            .clipboard_copy
            .try_lock()
            .map_err(|_| "已有剪贴板操作正在进行。")?;
        let (width, height, pixels, subject) = match source {
            ClipboardSource::Original { asset_id } => {
                let (asset, pixels) = state
                    .workspace
                    .original_rgba(&asset_id)
                    .map_err(|e| e.to_string())?;
                let label = asset
                    .context
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                let label = label.chars().take(48).collect::<String>();
                let label = if label.is_empty() { "截图" } else { &label };
                let subject = format!("原图「{}」 {}", label, &asset.id[..12]);
                (asset.width, asset.height, pixels, subject)
            }
            ClipboardSource::Scene { scene } => {
                let pixels = state
                    .workspace
                    .render_scene_rgba(&scene)
                    .map_err(|e| e.to_string())?;
                let layer_ids = scene
                    .layers
                    .iter()
                    .take(4)
                    .map(|layer| layer.asset_id.chars().take(12).collect::<String>())
                    .collect::<Vec<_>>()
                    .join("、");
                let subject = format!("场景（{} 层，原图 {}）", scene.layers.len(), layer_ids);
                (scene.width, scene.height, pixels, subject)
            }
        };
        // The immutable frame is prepared before consent. No later UI change
        // can swap the original or rendered scene that was presented here.
        let image = RgbaFrame::from_rgba(
            Rect {
                x: 0,
                y: 0,
                width,
                height,
            },
            pixels,
        )
        .map_err(|error| error.to_string())?;
        confirm_clipboard_copy(&window, &image, &subject)
    })
    .await
}

#[tauri::command]
async fn asset_entries(app: AppHandle) -> UiResult<Vec<Asset>> {
    background(move || {
        app.state::<Project>()
            .workspace
            .list_assets()
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn thumbnail(app: AppHandle, id: String) -> UiResult<Response> {
    background(move || {
        app.state::<Project>()
            .workspace
            .thumbnail_png(&id, 480)
            .map(Response::new)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn render_preview(app: AppHandle, scene: Scene) -> UiResult<Response> {
    background(move || {
        if u64::from(scene.width) * u64::from(scene.height) > 2_097_152 {
            return Err("界面预览限 2,097,152 像素。可另行导出大图。".into());
        }
        app.state::<Project>()
            .workspace
            .render_png(&scene)
            .map(Response::new)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn export_png(
    app: AppHandle,
    window: WebviewWindow,
    scene: Scene,
) -> UiResult<Option<ExportReceipt>> {
    background(move || {
        let Some(path) = FileDialog::new()
            .set_parent(&window)
            .set_title("导出合成 PNG")
            .set_file_name("scene.png")
            .add_filter("PNG", &["png"])
            .save_file()
        else {
            return Ok(None);
        };
        app.state::<Project>()
            .workspace
            .export_scene(&scene, path)
            .map(Some)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn scene_history(app: AppHandle) -> UiResult<Vec<SceneRevision>> {
    background(move || {
        app.state::<Project>()
            .workspace
            .list_scenes()
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
async fn save_scene_revision(
    app: AppHandle,
    name: String,
    scene: Scene,
) -> UiResult<SceneRevision> {
    background(move || {
        app.state::<Project>()
            .workspace
            .save_scene(&name, scene)
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
async fn open_scene_revision(app: AppHandle, id: String) -> UiResult<Scene> {
    background(move || {
        app.state::<Project>()
            .workspace
            .load_scene(&id)
            .map_err(|error| error.to_string())
    })
    .await
}

fn arguments() -> Result<Option<PathBuf>, std::io::Error> {
    let mut args = std::env::args_os().skip(1);
    let Some(flag) = args.next() else {
        return Ok(None);
    };
    let path = args.next().map(PathBuf::from);
    let diagnostic = || {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "expected --workspace-dir <existing local folder>",
        )
    };
    if flag != "--workspace-dir" || args.next().is_some() {
        return Err(diagnostic());
    }
    Ok(Some(
        path.filter(|candidate| candidate.is_absolute())
            .ok_or_else(diagnostic)?,
    ))
}

fn main() {
    #[cfg(windows)]
    if word_worker::is_worker() {
        std::process::exit(word_worker::worker_main());
    }
    let override_path = match arguments() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("{error}");
            return;
        }
    };
    let result = tauri::Builder::default()
        .setup(move |app| {
            let allow_create = override_path.is_none();
            let root = match &override_path {
                Some(path) => path.clone(),
                None => app.path().app_local_data_dir()?,
            };
            let workspace = Workspace::ensure_root(root, allow_create)?;
            let show = MenuItem::with_id(app, "show", "打开 AITSnap Modern", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show, &quit])?;
            let mut tray = TrayIconBuilder::with_id("aitsnap-modern")
                .menu(&menu)
                .tooltip("AITSnap Modern")
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => front(app),
                    "quit" => app.exit(0),
                    _ => {}
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            let shortcut = hotkey::register(app.handle().clone());
            app.manage(Project {
                workspace,
                layout: Mutex::new(DisplayLayout::default()),
                capture: Mutex::new(()),
                latest: Mutex::new(None),
                clipboard_copy: Mutex::new(()),
                preview: Mutex::new(preview::LivePreview::default()),
                scene_output: Mutex::new(output::SceneOutput::default()),
                hotkey: Mutex::new(shortcut),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            capture_options,
            retry_global_shortcut,
            preview::start_live_preview,
            preview::read_live_preview,
            preview::stop_live_preview,
            preview::region_output_info,
            output::open_scene_output,
            output::update_scene_output,
            output::read_scene_output,
            capture_selected,
            batch::capture_batch,
            batch::capture_batch_history,
            batch::capture_profiles,
            batch::save_capture_profile,
            batch::open_capture_profile,
            copy_latest_capture,
            copy_workspace_image,
            asset_entries,
            thumbnail,
            render_preview,
            export_png,
            scene_history,
            save_scene_revision,
            open_scene_revision,
            #[cfg(windows)]
            word_report::report_list,
            #[cfg(windows)]
            word_report::report_enqueue,
            #[cfg(windows)]
            word_report::report_execute,
            #[cfg(windows)]
            word_report::report_inspect,
            #[cfg(windows)]
            word_report::report_disposition,
            #[cfg(windows)]
            word_report::report_restore,
        ])
        .build(tauri::generate_context!());
    match result {
        Ok(app) => app.run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                if let Some(state) = app.try_state::<Project>() {
                    if let Ok(mut shortcut) = state.hotkey.lock() {
                        shortcut.take();
                    }
                }
            }
        }),
        Err(error) => eprintln!("AITSnap Modern failed: {error}"),
    }
}
