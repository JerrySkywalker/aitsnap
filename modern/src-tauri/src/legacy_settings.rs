// SPDX-License-Identifier: Apache-2.0

use crate::{
    Project, UiResult, background,
    chrome::{self, LegacyPreferenceRollback, LegacyPreferenceTarget},
};
use aitsnap_capture_core::{Display, displays};
use aitsnap_project_core::{
    CaptureProfileRevision,
    legacy::{
        LegacySceneChoice, LegacySceneDraft, LegacySceneSources, LegacySettingsPreview,
        LegacySettingsSource,
    },
    word::ReportLayout,
};
use rfd::{MessageButtons, MessageDialog, MessageDialogResult};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, WebviewWindow};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacySettingsReview {
    archived: LegacySettingsPreview,
    target: LegacyPreferenceTarget,
    layout_epoch: Option<u32>,
    profile_issues: Vec<Option<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LegacyPreferenceChoice {
    startup: bool,
    preview_rate: bool,
}

fn owned(window: &WebviewWindow) -> UiResult<()> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err("仅工作台可迁移旧设置。".into())
    }
}

fn current_layout(app: &AppHandle) -> UiResult<(u32, Vec<Display>)> {
    let project = app.state::<Project>();
    let mut layout = project.layout.lock().map_err(|_| "显示布局当前不可用。")?;
    let current = displays().map_err(|error| error.to_string())?;
    let epoch = layout
        .update(current.clone())
        .map_err(|error| error.to_string())?;
    Ok((epoch, current))
}

fn confirm(window: &WebviewWindow, title: &str, description: String) -> bool {
    MessageDialog::new()
        .set_parent(window)
        .set_title(title)
        .set_description(description)
        .set_buttons(MessageButtons::YesNo)
        .show()
        == MessageDialogResult::Yes
}

fn resolve(
    archived: &LegacySettingsPreview,
    choice: &LegacyPreferenceChoice,
) -> UiResult<(Option<bool>, Option<u8>)> {
    let startup = if choice.startup {
        Some(
            archived
                .start_in_tray
                .ok_or("旧设置没有可迁移的启动偏好。")?,
        )
    } else {
        None
    };
    let rate = if choice.preview_rate {
        Some(archived.preview_fps.ok_or("旧设置没有可迁移的预览速度。")?)
    } else {
        None
    };
    if startup.is_none() && rate.is_none() {
        return Err("请选择要迁移的设置。".into());
    }
    Ok((startup, rate))
}

#[tauri::command]
pub async fn legacy_settings_sources(
    app: AppHandle,
    window: WebviewWindow,
) -> UiResult<Vec<LegacySettingsSource>> {
    owned(&window)?;
    background(move || {
        app.state::<Project>()
            .workspace
            .legacy_settings_sources()
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn preview_legacy_settings(
    app: AppHandle,
    window: WebviewWindow,
    source: LegacySettingsSource,
) -> UiResult<LegacySettingsReview> {
    owned(&window)?;
    background(move || {
        let archived = app
            .state::<Project>()
            .workspace
            .preview_legacy_settings(&source)
            .map_err(|error| error.to_string())?;
        let layout = current_layout(&app).ok();
        let profile_issues = archived
            .profiles
            .iter()
            .map(|profile| match &layout {
                Some((_, displays)) => profile
                    .calibrated_profile(displays.clone())
                    .err()
                    .map(|error| error.to_string()),
                None => Some("无法核对当前显示布局。".into()),
            })
            .collect();
        Ok(LegacySettingsReview {
            archived,
            target: chrome::legacy_preference_target(&app)?,
            layout_epoch: layout.map(|(epoch, _)| epoch),
            profile_issues,
        })
    })
    .await
}

#[tauri::command]
pub async fn review_legacy_capture_context(
    app: AppHandle,
    window: WebviewWindow,
    source: LegacySettingsSource,
    expected_draft: String,
) -> UiResult<Option<String>> {
    owned(&window)?;
    background(move || {
        let project = app.state::<Project>();
        let read_draft = || {
            project
                .workspace
                .preview_legacy_settings(&source)
                .map_err(|error| error.to_string())?
                .capture_context
                .text
                .ok_or_else(|| "此归档的上下文不能填入截图草稿。".to_owned())
        };
        let draft = read_draft()?;
        if draft != expected_draft {
            return Err("截图上下文预览已更新。请重新核对归档。".into());
        }
        if !confirm(
            &window,
            "确认填入截图上下文",
            format!(
                "{}（schema {}）\nSHA-256 {}\n\n替换当前工作台的截图上下文草稿：\n{}",
                source.archive, source.schema_version, source.sha256, draft,
            ),
        ) {
            return Ok(None);
        }
        if read_draft()? != draft {
            return Err("截图上下文预览已更新。请重新核对归档。".into());
        }
        Ok(Some(draft))
    })
    .await
}

fn describe_report_layout(layout: ReportLayout) -> &'static str {
    match layout {
        ReportLayout::Inline => "单列图片",
        ReportLayout::Table => "两列表格",
    }
}

#[tauri::command]
pub async fn review_legacy_report_layout(
    app: AppHandle,
    window: WebviewWindow,
    source: LegacySettingsSource,
    expected_layout: ReportLayout,
    current_layout: ReportLayout,
) -> UiResult<Option<ReportLayout>> {
    owned(&window)?;
    background(move || {
        let project = app.state::<Project>();
        let verify = || {
            let layout = project
                .workspace
                .preview_legacy_settings(&source)
                .map_err(|error| error.to_string())?
                .word_report_layout;
            match layout {
                Some(value) if value == expected_layout => Ok(value),
                _ => Err("报告排版预览已更新。请重新核对归档。".to_owned()),
            }
        };
        let layout = verify()?;
        if !confirm(
            &window,
            "确认填入报告排版",
            format!(
                "{}（schema {}）\nSHA-256 {}\n\n将当前报告草稿的排版从「{}」改为「{}」。\n此操作只修改草稿。",
                source.archive,
                source.schema_version,
                source.sha256,
                describe_report_layout(current_layout),
                describe_report_layout(layout),
            ),
        ) {
            return Ok(None);
        }
        verify().map(Some)
    })
    .await
}

#[tauri::command]
pub async fn apply_legacy_preferences(
    app: AppHandle,
    window: WebviewWindow,
    source: LegacySettingsSource,
    revision: String,
    choice: LegacyPreferenceChoice,
) -> UiResult<Option<String>> {
    owned(&window)?;
    background(move || {
        let project = app.state::<Project>();
        let archived = project
            .workspace
            .preview_legacy_settings(&source)
            .map_err(|error| error.to_string())?;
        let (startup, rate) = resolve(&archived, &choice)?;
        let mut settings = Vec::new();
        if let Some(value) = startup {
            settings.push(if value {
                "启动时进入通知区域".to_owned()
            } else {
                "启动时显示工作台".to_owned()
            });
        }
        if let Some(value) = rate {
            settings.push(format!("手动实时预览默认速度：{value} 帧/秒"));
        }
        if !confirm(
            &window,
            "确认应用旧设置",
            format!(
                "{}\n旧版 schema {} · {}\n\n{}",
                source.archive,
                source.schema_version,
                &source.sha256[..12],
                settings.join("\n"),
            ),
        ) {
            return Ok(None);
        }
        let archived = project
            .workspace
            .preview_legacy_settings(&source)
            .map_err(|error| error.to_string())?;
        let (startup, rate) = resolve(&archived, &choice)?;
        chrome::apply_legacy_preferences(&app, &revision, &source, startup, rate).map(Some)
    })
    .await
}

#[tauri::command]
pub async fn preview_legacy_rollback(
    app: AppHandle,
    window: WebviewWindow,
) -> UiResult<LegacyPreferenceTarget> {
    owned(&window)?;
    background(move || chrome::legacy_preference_target(&app)).await
}

fn rollback_origin(source: Option<&LegacySettingsSource>) -> UiResult<String> {
    let Some(source) = source else {
        return Ok("无归档来源".into());
    };
    let sequence = source
        .archive
        .strip_prefix("document-")
        .and_then(|name| name.strip_suffix(".json"));
    if !sequence
        .is_some_and(|digits| digits.len() == 4 && digits.bytes().all(|byte| byte.is_ascii_digit()))
        || source.sha256.len() != 64
        || !source
            .sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        || !(1..=6).contains(&source.schema_version)
    {
        return Err("设置中的归档来源格式不受支持，无法确认撤回。".into());
    }
    Ok(format!(
        "{}（schema {}，SHA-256 {}）",
        source.archive, source.schema_version, source.sha256
    ))
}

fn rollback_description(revision: &str, rollback: &LegacyPreferenceRollback) -> UiResult<String> {
    let mut fields = Vec::new();
    if let Some(startup) = &rollback.startup {
        let placement = |hidden| {
            if hidden {
                "进入通知区域"
            } else {
                "显示工作台"
            }
        };
        fields.push(format!(
            "启动显示：{} → {}\n当前归档来源：{}\n恢复归档来源：{}",
            placement(startup.after),
            placement(startup.before),
            rollback_origin(Some(&startup.after_source))?,
            rollback_origin(startup.before_source.as_ref())?,
        ));
    }
    if let Some(rate) = &rollback.preview_rate {
        fields.push(format!(
            "手动实时预览默认速度：{} → {} 帧/秒\n当前归档来源：{}\n恢复归档来源：{}",
            rate.after,
            rate.before,
            rollback_origin(Some(&rate.after_source))?,
            rollback_origin(rate.before_source.as_ref())?,
        ));
    }
    Ok(format!(
        "工作区设置修订 {revision}\n\n{}",
        fields.join("\n\n")
    ))
}

#[tauri::command]
pub async fn rollback_legacy_preferences(
    app: AppHandle,
    window: WebviewWindow,
    revision: String,
) -> UiResult<Option<chrome::LegacyRollbackReceipt>> {
    owned(&window)?;
    background(move || {
        let (rollback, snapshot) = chrome::prepare_legacy_rollback(&app, &revision)?;
        let approved = confirm(
            &window,
            "确认撤回旧设置迁移",
            rollback_description(&revision, &rollback)?,
        );
        chrome::apply_legacy_rollback(&app, &revision, &snapshot, approved)
    })
    .await
}

#[tauri::command]
pub async fn save_legacy_capture_profile(
    app: AppHandle,
    window: WebviewWindow,
    source: LegacySettingsSource,
    index: usize,
    layout_epoch: u32,
) -> UiResult<Option<CaptureProfileRevision>> {
    owned(&window)?;
    background(move || {
        let project = app.state::<Project>();
        let archived = project.workspace.preview_legacy_settings(&source)
            .map_err(|error| error.to_string())?;
        let profile = archived.profiles.get(index).ok_or("未知的旧采集配置。")?;
        let (epoch, displays) = current_layout(&app)?;
        if epoch != layout_epoch {
            return Err("显示布局已变化。请重新检查旧配置预览。".into());
        }
        let current = profile.calibrated_profile(displays).map_err(|error| error.to_string())?;
        if !confirm(&window, "确认保存旧采集配置", format!(
            "将「{}」的 {} 个区域保存为工作区中的新配置版本。\n归档 {} · {}\n\n需要另行载入配置才能使用。",
            profile.name, current.regions.len(), source.archive, &source.sha256[..12],
        )) {
            return Ok(None);
        }
        let (epoch, displays) = current_layout(&app)?;
        if epoch != layout_epoch || displays != current.displays {
            return Err("显示布局已变化。请重新检查旧配置预览。".into());
        }
        project.workspace.save_legacy_capture_profile(&source, index, displays)
            .map(Some).map_err(|error| error.to_string())
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chrome::LegacyPreferenceChange;

    #[test]
    fn rollback_confirmation_explains_provenance_even_with_equal_values() {
        let prior = LegacySettingsSource {
            archive: "document-0001.json".into(),
            sha256: "a".repeat(64),
            schema_version: 5,
        };
        let current = LegacySettingsSource {
            archive: "document-0002.json".into(),
            sha256: "b".repeat(64),
            schema_version: 6,
        };
        let rollback = LegacyPreferenceRollback {
            startup: None,
            preview_rate: Some(LegacyPreferenceChange {
                before: 2,
                after: 2,
                before_source: Some(prior.clone()),
                after_source: current,
            }),
        };
        let text = rollback_description("7", &rollback).unwrap();
        assert_eq!(
            text,
            format!(
                "工作区设置修订 7\n\n手动实时预览默认速度：2 → 2 帧/秒\n当前归档来源：document-0002.json（schema 6，SHA-256 {}）\n恢复归档来源：document-0001.json（schema 5，SHA-256 {}）",
                "b".repeat(64),
                "a".repeat(64),
            )
        );
        assert_eq!(rollback_origin(None).unwrap(), "无归档来源");
        assert!(
            rollback_origin(Some(&LegacySettingsSource {
                archive: "document-xx\n.json".into(),
                ..prior
            }))
            .is_err()
        );
    }
}
#[tauri::command]
pub async fn legacy_scene_sources(
    app: AppHandle,
    window: WebviewWindow,
) -> UiResult<LegacySceneSources> {
    owned(&window)?;
    background(move || {
        app.state::<Project>()
            .workspace
            .legacy_scene_sources()
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn review_legacy_scene(
    app: AppHandle,
    window: WebviewWindow,
    choice: LegacySceneChoice,
    batch_id: String,
) -> UiResult<Option<LegacySceneDraft>> {
    owned(&window)?;
    background(move || {
        let project = app.state::<Project>();
        let read = || project.workspace.draft_legacy_scene(&choice, &batch_id)
            .map_err(|error| error.to_string());
        let draft = read()?;
        if !confirm(&window, "确认打开已归档场景", format!(
            "{} · 旧版版本 {} · {} 项图层\n来源：{}\n原模板和原图将保留。草稿可撤销，并可另外保存为新版本。",
            draft.name, choice.revision, draft.scene.layers.len(), choice.archive,
        )) {
            return Ok(None);
        }
        if read()? != draft {
            return Err("归档场景或原图已更改。请重新核对。".into());
        }
        Ok(Some(draft))
    }).await
}
