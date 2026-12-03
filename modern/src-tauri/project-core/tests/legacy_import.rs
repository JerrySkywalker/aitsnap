// SPDX-License-Identifier: Apache-2.0

#![cfg(all(windows, feature = "legacy-import"))]

use aitsnap_project_core::{
    Workspace,
    legacy::{
        Input, InputKind, import_new, import_new_with_daily_target_index, inspect,
        render_legacy_scene,
    },
};
use image_codec::{DynamicImage, ImageFormat, Rgb, RgbImage};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, io::Cursor, path::Path};

fn encode(format: ImageFormat) -> Vec<u8> {
    let pixels = RgbImage::from_pixel(4, 3, Rgb([35, 120, 210]));
    let mut encoded = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(pixels)
        .write_to(&mut encoded, format)
        .unwrap();
    encoded.into_inner()
}

fn digest(bytes: &[u8]) -> String {
    let mut result = String::new();
    for byte in Sha256::digest(bytes) {
        use std::fmt::Write;
        write!(result, "{byte:02x}").unwrap();
    }
    result
}

fn put(path: &Path, value: Value) -> Vec<u8> {
    let bytes = serde_json::to_vec_pretty(&value).unwrap();
    fs::write(path, &bytes).unwrap();
    bytes
}

fn settings(version: u32) -> Value {
    json!({
        "schemaVersion": version,
        "profiles": [{
            "id": "legacy-profile",
            "name": "合成负坐标区域",
            "revision": 1,
            "regions": [
                {"id": "region1", "rect": [-8, 2, 4, 3], "enabled": true}
            ],
            "displays": [{"id":"fixture-display", "rect":[-10, 0, 16, 12], "rotation":0}]
        }],
        "activeProfile": 0,
        "scenes": [],
        "selectedSceneIds": [],
        "saveHotkey": "Ctrl+F9",
        "appearance": {"language":"zh-CN", "colorMode":"dark"},
        "outputDirectory": "C:\\legacy-dormant",
        "wordReport": {"enabled":true, "targetMode":"specified", "documentPath":"C:\\not-opened.docx"}
    })
}

fn scene() -> Value {
    json!({
        "schemaVersion":1, "sceneId":"fixture-scene", "revision":2, "name":"Fixture Crop",
        "canvas":{"widthPx":8,"heightPx":6,"background":"#11111100"},
        "layers":[{
            "layerId":"top", "sourceRegionId":"region1", "sourceArtifactId":"capture-1",
            "zIndex":6, "visible":true, "locked":true, "preserveAspect":false,
            "groupId":"fixture", "sourceCropPx":[1,0,2,2], "missingSourcePolicy":"fail",
            "destination":{"x":-1.0,"y":2.5,"width":6.0,"height":4.0,"rotationDeg":90.0}
        }]
    })
}

fn batch(id: &str, layout: &str, name: &str, sha: &str) -> Value {
    json!({
        "schemaVersion":1, "batchId":id, "requestId":"fixture-request", "profileId":"legacy-profile",
        "profileRevision":1, "createdAtUtc":"2024-01-01T12:01:02.000Z",
        "captures":[], "status":"CAPTURED",
        "artifacts":[{
            "artifactId":"capture-1", "kind":"ORIGINAL", "regionId":"region1",
            "relativePath":name, "sha256":sha, "saveStatus":"SAVED"
        }],
        "extensions":{"storageLayout": layout}
    })
}

#[test]
fn imports_daily_target_index_as_inert_pinned_sidecar_and_reopens_legacy_v1() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let report = root.join("history.json");
    let report_bytes = include_bytes!("../../../../tests/fixtures/synthetic-ait/report-job.json");
    fs::write(&report, report_bytes).unwrap();
    let index = root.join("daily-targets-v1.json");
    let old_root = "Q:/Archive Only";
    let key = digest(b"q:/archive only\n2024-02-29");
    let index_bytes = put(
        &index,
        json!({
            "schemaVersion":1,
            "targets":{(key):{
                "root":old_root,
                "date":"2024-02-29",
                "documentPath":"Q:/Archive Only/AITSnap-20240229-070304005-2.docx",
                "firstBatchTimeUtc":"2024-02-28T23:03:04.005Z"
            }}
        }),
    );
    let input = [Input {
        kind: InputKind::ReportHistory,
        path: report.clone(),
    }];
    let destination = root.join("Modern");
    let receipt = import_new_with_daily_target_index(&input, &index, &destination).unwrap();
    assert_eq!(receipt.schema_version, 1);
    assert_eq!(receipt.sources.len(), 1);
    assert_eq!(receipt.sources[0].details["dispatch_enabled"], false);
    let sidecar = receipt.daily_target_index.as_ref().unwrap();
    assert_eq!(sidecar.archive, "daily-target-index.json");
    assert_eq!(sidecar.sha256, digest(&index_bytes));
    assert_eq!(sidecar.target_count, 1);
    assert_eq!(sidecar.ascii_keys_verified, 1);
    assert_eq!(sidecar.unicode_keys_unverified, 0);
    assert!(!sidecar.dispatch_enabled);

    let archive = destination.join("legacy");
    let path = archive.join(&sidecar.archive);
    assert_eq!(fs::read(&path).unwrap(), index_bytes);
    assert!(!destination.join("report-queue").exists());
    assert_eq!(fs::read(&report).unwrap(), report_bytes);
    assert_eq!(fs::read(&index).unwrap(), index_bytes);
    let manifest = archive.join("receipt.json");
    let verified_bytes = inspect(&destination).unwrap();
    let mut tampered: Value = serde_json::from_slice(&verified_bytes).unwrap();
    assert_eq!(tampered["daily_target_index"]["sha256"], sidecar.sha256);
    tampered["daily_target_index"]["dispatch_enabled"] = json!(true);
    put(&manifest, tampered.clone());
    assert!(inspect(&destination).is_err());

    tampered
        .as_object_mut()
        .unwrap()
        .remove("daily_target_index");
    put(&manifest, tampered.clone());
    assert!(inspect(&destination).is_err());
    fs::write(&manifest, &verified_bytes).unwrap();
    fs::write(&path, [&index_bytes[..], b"\n"].concat()).unwrap();
    assert!(inspect(&destination).is_err());
    fs::write(&path, &index_bytes).unwrap();
    assert_eq!(inspect(&destination).unwrap(), verified_bytes);

    let legacy = root.join("LegacyOnly");
    import_new(&input, &legacy).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&inspect(&legacy).unwrap()).unwrap(),
        tampered
    );
}

#[test]
fn invalid_daily_index_rolls_back_without_relaxing_legacy_job_validation() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let report = root.join("history.json");
    let history = include_bytes!("../../../../tests/fixtures/synthetic-ait/report-job.json");
    fs::write(&report, history).unwrap();
    let index = root.join("daily-targets-v1.json");
    let original = put(&index, json!({"schemaVersion":1,"targets":{}}));
    let standalone = root.join("StandaloneIndex");
    assert!(import_new_with_daily_target_index(&[], &index, &standalone).is_err());
    assert!(!standalone.exists());
    let legacy_only = root.join("WrongKind");
    assert!(
        import_new(
            &[Input {
                kind: InputKind::ReportHistory,
                path: index.clone()
            }],
            &legacy_only,
        )
        .is_err()
    );
    assert!(!legacy_only.exists());
    assert_eq!(fs::read(&index).unwrap(), original);

    let invalid = put(&index, json!({"schemaVersion":2,"targets":{}}));
    let dest = root.join("InvalidIndex");
    assert!(
        import_new_with_daily_target_index(
            &[Input {
                kind: InputKind::ReportHistory,
                path: report.clone()
            }],
            &index,
            &dest,
        )
        .is_err()
    );
    assert!(!dest.exists());
    assert_eq!(fs::read(&report).unwrap(), history);
    assert_eq!(fs::read(&index).unwrap(), invalid);
    assert!(fs::read_dir(root).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".aitsnap-import-pending-")
    }));
}

#[test]
fn archived_report_date_requires_the_exact_manifest_original_and_receipt() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let image = encode(ImageFormat::Png);
    fs::write(root.join("original.png"), &image).unwrap();
    let manifest = root.join("batch.json");
    let batch_doc = batch("historical-dated", "batch", "original.png", &digest(&image));
    put(&manifest, batch_doc.clone());
    let destination = root.join("Modern");
    let receipt = import_new(
        &[Input {
            kind: InputKind::Batch,
            path: manifest,
        }],
        &destination,
    )
    .unwrap();
    let workspace = Workspace::open(&destination).unwrap();
    let original = &receipt.artifacts[0];
    let id = original.modern_asset_id.as_deref().unwrap();
    let date = || workspace.legacy_original_batch_date(id);
    let reviewed = date().unwrap().unwrap();
    assert_eq!(reviewed.created_at_utc, "2024-01-01T12:01:02.000Z");
    assert_eq!(
        reviewed.asset_sha256,
        original.modern_sha256.as_deref().unwrap()
    );
    assert_eq!(date().unwrap(), Some(reviewed));

    let current = workspace
        .ingest_rgba(
            1,
            1,
            &[35, 120, 210, 255],
            "Legacy batch historical-dated / region1",
        )
        .unwrap();
    assert_eq!(
        workspace.legacy_original_batch_date(&current.id).unwrap(),
        None
    );

    let archived_manifest = destination.join("legacy").join(&receipt.sources[0].archive);
    let manifest_bytes = fs::read(&archived_manifest).unwrap();
    let mut changed = batch_doc.clone();
    changed["createdAtUtc"] = json!("2024-01-02T12:01:02.000Z");
    put(&archived_manifest, changed);
    assert!(date().is_err());
    fs::write(&archived_manifest, manifest_bytes).unwrap();

    let archived_original = destination.join("legacy").join(&original.archive);
    fs::write(&archived_original, b"tampered synthetic image").unwrap();
    assert!(date().is_err());
    fs::write(&archived_original, &image).unwrap();

    let receipt_path = destination.join("legacy/receipt.json");
    let mut altered_receipt = serde_json::to_value(&receipt).unwrap();
    altered_receipt["sources"][0]["details"]["old_created_at_utc"] =
        json!("2024-01-02T12:01:02.000Z");
    put(&receipt_path, altered_receipt);
    assert_eq!(date().unwrap(), None);

    let mut undeclared = batch_doc;
    undeclared["artifacts"][0]
        .as_object_mut()
        .unwrap()
        .remove("sha256");
    let older_manifest = root.join("batch-no-checksum.json");
    put(&older_manifest, undeclared);
    let older_destination = root.join("Older");
    let older_receipt = import_new(
        &[Input {
            kind: InputKind::Batch,
            path: older_manifest,
        }],
        &older_destination,
    )
    .unwrap();
    let older_workspace = Workspace::open(&older_destination).unwrap();
    let older_id = older_receipt.artifacts[0]
        .modern_asset_id
        .as_deref()
        .unwrap();
    assert_eq!(
        older_workspace
            .legacy_original_batch_date(older_id)
            .unwrap(),
        None
    );
}

#[test]
fn dynamic_original_export_uses_only_an_exact_archive_binding() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let nested = root.join("synthetic");
    fs::create_dir(&nested).unwrap();
    let image = encode(ImageFormat::Png);
    let source_digest = digest(&image);
    fs::write(nested.join("Owned Run 37.PNG"), &image).unwrap();
    fs::write(nested.join("Other Run 38.PNG"), &image).unwrap();

    let first_settings = root.join("settings-png.json");
    let second_settings = root.join("settings-bmp.json");
    let mut preferences = settings(6);
    preferences["format"] = json!("PNG");
    preferences["filenameTemplate"] = json!("Historic-{test}-{number}");
    put(&first_settings, preferences.clone());
    preferences["format"] = json!("BMP");
    put(&second_settings, preferences);
    let manifest = root.join("batch.json");
    let mut batch_doc = batch(
        "capture-run",
        "batch",
        r"synthetic\Owned Run 37.PNG",
        &source_digest,
    );
    batch_doc["artifacts"].as_array_mut().unwrap().push(json!({
        "artifactId":"capture-2","kind":"ORIGINAL","regionId":"region2",
        "relativePath":"synthetic/Other Run 38.PNG","sha256":source_digest,"saveStatus":"SAVED"
    }));
    put(&manifest, batch_doc.clone());

    let destination = root.join("Modern");
    let receipt = import_new(
        &[
            Input {
                kind: InputKind::Settings,
                path: first_settings,
            },
            Input {
                kind: InputKind::Settings,
                path: second_settings,
            },
            Input {
                kind: InputKind::Batch,
                path: manifest,
            },
        ],
        &destination,
    )
    .unwrap();
    let workspace = Workspace::open(&destination).unwrap();
    let sources = workspace.legacy_settings_sources().unwrap();
    let first = &receipt.artifacts[0];
    let id = first.modern_asset_id.as_deref().unwrap();
    let sha = first.modern_sha256.as_deref().unwrap();
    let resolve =
        |format: usize| workspace.legacy_original_export_suggestion(&sources[format], id, sha);
    let approved = resolve(0).unwrap().unwrap();
    assert_eq!(approved.suggested_name, "Owned Run 37.PNG");
    assert_eq!(approved.name_issue, None);
    let wrong_extension = resolve(1).unwrap().unwrap();
    assert_eq!(wrong_extension.suggested_name, "capture.bmp");
    assert!(wrong_extension.name_issue.is_some());

    let new = workspace
        .ingest_rgba(1, 1, &[4, 3, 2, 255], "New current original")
        .unwrap();
    let unlinked = workspace
        .legacy_original_export_suggestion(&sources[0], &new.id, &new.sha256)
        .unwrap()
        .unwrap();
    assert_eq!(unlinked.suggested_name, "capture.png");
    assert!(unlinked.name_issue.is_some());
    assert!(
        workspace
            .legacy_original_export_suggestion(&sources[0], id, &"0".repeat(64))
            .is_err()
    );

    let archived_manifest = destination.join("legacy").join(&receipt.sources[2].archive);
    let archive_bytes = fs::read(&archived_manifest).unwrap();
    let changed = [&archive_bytes[..], b"\n"].concat();
    fs::write(&archived_manifest, changed).unwrap();
    assert!(resolve(0).is_err());
    fs::write(&archived_manifest, archive_bytes).unwrap();

    let archive_image = destination.join("legacy").join(&first.archive);
    fs::write(&archive_image, b"corrupt synthetic image").unwrap();
    assert!(resolve(0).is_err());
    fs::write(&archive_image, &image).unwrap();

    let receipt_file = destination.join("legacy/receipt.json");
    let clean_receipt = serde_json::to_value(&receipt).unwrap();
    let mut duplicate = clean_receipt.clone();
    duplicate["artifacts"][1]["modern_asset_id"] = json!(id);
    put(&receipt_file, duplicate);
    assert!(resolve(0).is_err());

    let second = receipt.artifacts[1].modern_asset_id.as_deref().unwrap();
    assert_eq!(receipt.artifacts[1].modern_sha256.as_deref(), Some(sha));
    let mut swapped = clean_receipt.clone();
    swapped["artifacts"][0]["modern_asset_id"] = json!(second);
    swapped["artifacts"][1]["modern_asset_id"] = json!(id);
    put(&receipt_file, swapped);
    assert!(resolve(0).is_err());

    // Older batches may omit the independent source checksum. Keep the neutral suggestion.
    batch_doc["artifacts"][0]
        .as_object_mut()
        .unwrap()
        .remove("sha256");
    let old_bytes = put(&archived_manifest, batch_doc);
    let mut older = clean_receipt;
    older["sources"][2]["sha256"] = json!(digest(&old_bytes));
    older["artifacts"][0]["source_digest_was_declared"] = json!(false);
    put(&receipt_file, older);
    let without_source_digest = resolve(0).unwrap().unwrap();
    assert_eq!(without_source_digest.suggested_name, "capture.png");
    assert!(without_source_digest.name_issue.is_some());
}

#[test]
fn dynamic_original_export_refuses_colliding_valid_legacy_id_pairs() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let original = encode(ImageFormat::Png);
    let source_digest = digest(&original);
    fs::write(root.join("First.png"), &original).unwrap();
    fs::write(root.join("Second.png"), &original).unwrap();

    let preferences_file = root.join("settings.json");
    let mut preferences = settings(6);
    preferences["format"] = json!("PNG");
    preferences["filenameTemplate"] = json!("History-{number}");
    put(&preferences_file, preferences);

    let first_batch = root.join("first.json");
    let mut first = batch("run / split", "batch", "First.png", &source_digest);
    first["artifacts"][0]["regionId"] = json!("tail");
    put(&first_batch, first);

    let second_batch = root.join("second.json");
    let mut second = batch("run", "batch", "Second.png", &source_digest);
    second["artifacts"][0]["regionId"] = json!("split / tail");
    put(&second_batch, second);

    let destination = root.join("Modern");
    let receipt = import_new(
        &[
            Input {
                kind: InputKind::Settings,
                path: preferences_file,
            },
            Input {
                kind: InputKind::Batch,
                path: first_batch,
            },
            Input {
                kind: InputKind::Batch,
                path: second_batch,
            },
        ],
        &destination,
    )
    .unwrap();
    assert!(
        inspect(&destination).is_ok(),
        "both input ID pairs are valid"
    );
    let workspace = Workspace::open(&destination).unwrap();
    let assets = workspace.list_assets().unwrap();
    assert_eq!(assets.len(), 2);
    assert!(
        assets
            .iter()
            .all(|asset| asset.context == "Legacy batch run / split / tail")
    );

    let source = workspace.legacy_settings_sources().unwrap().remove(0);
    let selected = &receipt.artifacts[0];
    let id = selected.modern_asset_id.as_deref().unwrap();
    let sha = selected.modern_sha256.as_deref().unwrap();
    assert_ne!(receipt.artifacts[1].modern_asset_id.as_deref(), Some(id));
    assert_eq!(receipt.artifacts[1].modern_sha256.as_deref(), Some(sha));
    let selected_suggestion = || workspace.legacy_original_export_suggestion(&source, id, sha);
    assert!(matches!(
        selected_suggestion(),
        Err(aitsnap_project_core::ProjectError::Integrity(_))
    ));

    let mut changed_receipt = serde_json::to_value(&receipt).unwrap();
    changed_receipt["artifacts"][1]["modern_sha256"] = json!("0".repeat(64));
    put(&destination.join("legacy/receipt.json"), changed_receipt);
    assert!(matches!(
        selected_suggestion(),
        Err(aitsnap_project_core::ProjectError::Integrity(_))
    ));
}

#[test]
fn imports_both_capture_layouts_and_retains_source_bytes() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let legacy = root.join("Qt");
    let nested = legacy.join("batch");
    let flat = legacy.join(".aitsnap/batches/old-flat");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir_all(&flat).unwrap();
    fs::create_dir(legacy.join("presentation")).unwrap();

    let settings_file = legacy.join("settings-v1.json");
    let scene_file = legacy.join("fixture-scene.json");
    let old_settings = put(&settings_file, settings(1));
    let old_scene = put(&scene_file, scene());
    let local_png = encode(ImageFormat::Png);
    let local_bmp = encode(ImageFormat::Bmp);
    let presentation_jpeg = encode(ImageFormat::Jpeg);
    fs::write(nested.join("region.png"), &local_png).unwrap();
    fs::write(legacy.join("region.bmp"), &local_bmp).unwrap();
    fs::write(legacy.join("presentation/region.jpg"), &presentation_jpeg).unwrap();
    let batch_path = nested.join("batch.json");
    let flat_path = flat.join("batch.json");
    let old_batch = put(
        &batch_path,
        batch("batch-one", "batch", "region.png", &digest(&local_png)),
    );
    let mut flat_batch = batch("batch-flat", "flat", "region.bmp", &digest(&local_bmp));
    flat_batch["artifacts"].as_array_mut().unwrap().push(json!({
        "artifactId":"display-copy","kind":"WORD_DISPLAY_COPY","regionId":"region1",
        "relativePath":"presentation/region.jpg","sha256":digest(&presentation_jpeg),"saveStatus":"SAVED"
    }));
    let old_flat = put(&flat_path, flat_batch);
    let context = legacy.join("old-catalog.json");
    let report = legacy.join("old-job.json");
    let catalog = include_bytes!("../../../../tests/fixtures/synthetic-ait/sequence-catalog.json");
    let report_bytes = include_bytes!("../../../../tests/fixtures/synthetic-ait/report-job.json");
    fs::write(&context, catalog).unwrap();
    fs::write(&report, report_bytes).unwrap();

    let destination = root.join("Modern");
    let receipt = import_new(
        &[
            Input {
                kind: InputKind::Settings,
                path: settings_file.clone(),
            },
            Input {
                kind: InputKind::Scene,
                path: scene_file.clone(),
            },
            Input {
                kind: InputKind::Batch,
                path: batch_path.clone(),
            },
            Input {
                kind: InputKind::Batch,
                path: flat_path.clone(),
            },
            Input {
                kind: InputKind::Context,
                path: context,
            },
            Input {
                kind: InputKind::ReportHistory,
                path: report,
            },
        ],
        &destination,
    )
    .unwrap();

    assert_eq!(receipt.sources.len(), 6);
    assert_eq!(receipt.artifacts.len(), 3);
    assert_eq!(
        receipt.sources[0].details["automatic_actions_enabled"],
        false
    );
    assert_eq!(
        receipt.sources[1].details["visible_layer_ids"],
        json!(["top"])
    );
    assert_eq!(receipt.sources[4].details["old_catalog_id"], "CAT-SYN-001");
    assert_eq!(receipt.sources[5].details["dispatch_enabled"], false);
    let persisted: Value = serde_json::from_slice(&inspect(&destination).unwrap()).unwrap();
    assert_eq!(persisted["artifacts"].as_array().unwrap().len(), 3);
    assert_eq!(
        fs::read(destination.join("legacy/document-0001.json")).unwrap(),
        old_settings
    );
    assert_eq!(
        fs::read(destination.join("legacy/document-0002.json")).unwrap(),
        old_scene
    );
    for (artifact, original) in
        receipt
            .artifacts
            .iter()
            .zip([&local_png, &local_bmp, &presentation_jpeg])
    {
        assert_eq!(
            fs::read(destination.join("legacy").join(&artifact.archive)).unwrap(),
            *original
        );
        assert_eq!(artifact.source_sha256, digest(original));
        assert!(artifact.source_digest_was_declared);
    }
    assert!(receipt.artifacts[2].modern_asset_id.is_none());
    let exported = root.join("legacy-render.png");
    let rendered =
        render_legacy_scene(&destination, "batch-one", "fixture-scene", &exported).unwrap();
    assert_eq!(rendered.revision, 2);
    assert!(rendered.missing_layer_ids.is_empty());
    let png = fs::read(&exported).unwrap();
    assert_eq!(rendered.output.sha256, digest(&png));
    let decoded = image_codec::load_from_memory(&png).unwrap().into_rgba8();
    assert_eq!(decoded.get_pixel(1, 3).0, [35, 120, 210, 255]);
    assert_eq!(decoded.get_pixel(7, 0).0, [0, 0, 0, 0]);
    assert!(render_legacy_scene(&destination, "batch-one", "fixture-scene", &exported).is_err());
    assert_eq!(fs::read(&exported).unwrap(), png);
    let workspace = Workspace::open(&destination).unwrap();
    let assets = workspace.list_assets().unwrap();
    assert_eq!(assets.len(), 2);
    for asset in assets {
        assert_eq!((asset.width, asset.height), (4, 3));
        let pixels = workspace.thumbnail_png(&asset.id, 8).unwrap();
        assert_eq!(
            image_codec::load_from_memory(&pixels)
                .unwrap()
                .to_rgba8()
                .get_pixel(0, 0)
                .0,
            [35, 120, 210, 255]
        );
    }
    assert_eq!(fs::read(&settings_file).unwrap(), old_settings);
    assert_eq!(fs::read(&scene_file).unwrap(), old_scene);
    assert_eq!(fs::read(&batch_path).unwrap(), old_batch);
    assert_eq!(fs::read(&flat_path).unwrap(), old_flat);
    assert_eq!(fs::read(legacy.join("region.bmp")).unwrap(), local_bmp);
    assert_eq!(fs::read(nested.join("region.png")).unwrap(), local_png);

    let manifest_receipt = destination.join("legacy/receipt.json");
    let mut swapped = persisted;
    for field in ["archive", "source_sha256"] {
        let first = swapped["artifacts"][0][field].clone();
        let second = swapped["artifacts"][1][field].clone();
        swapped["artifacts"][0][field] = second;
        swapped["artifacts"][1][field] = first;
    }
    fs::write(&manifest_receipt, serde_json::to_vec(&swapped).unwrap()).unwrap();
    assert!(inspect(&destination).is_err());
    let rejected = root.join("binding-rejected.png");
    assert!(render_legacy_scene(&destination, "batch-one", "fixture-scene", &rejected).is_err());
    assert!(!rejected.exists());
}

#[test]
fn rejects_changed_legacy_image_and_incomplete_output_never_becomes_visible() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let png = encode(ImageFormat::Png);
    let source = root.join("image.png");
    let manifest = root.join("batch.json");
    fs::write(&source, &png).unwrap();
    let old = put(
        &manifest,
        batch("fixture", "batch", "image.png", &"0".repeat(64)),
    );
    let destination = root.join("Modern");
    assert!(
        import_new(
            &[Input {
                kind: InputKind::Batch,
                path: manifest.clone()
            }],
            &destination
        )
        .is_err()
    );
    assert!(!destination.exists());
    assert_eq!(fs::read(&source).unwrap(), png);
    assert_eq!(fs::read(&manifest).unwrap(), old);

    let good_manifest = root.join("good-batch.json");
    let good_bytes = put(
        &good_manifest,
        batch("good", "batch", "image.png", &digest(&png)),
    );
    let later_failure = root.join("later-failure");
    assert!(
        import_new(
            &[
                Input {
                    kind: InputKind::Batch,
                    path: good_manifest.clone()
                },
                Input {
                    kind: InputKind::Batch,
                    path: manifest.clone()
                },
            ],
            &later_failure
        )
        .is_err()
    );
    assert!(!later_failure.exists());
    assert_eq!(fs::read(good_manifest).unwrap(), good_bytes);
    assert!(!fs::read_dir(root).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".aitsnap-import-pending-")
    }));

    let already = root.join("Existing");
    fs::create_dir(&already).unwrap();
    fs::write(already.join("keep.txt"), b"keep").unwrap();
    assert!(
        import_new(
            &[Input {
                kind: InputKind::Batch,
                path: manifest
            }],
            &already
        )
        .is_err()
    );
    assert_eq!(fs::read(already.join("keep.txt")).unwrap(), b"keep");
}

#[test]
fn imports_schema_six_and_refuses_unknown_settings_versions() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let old = root.join("settings.json");
    put(&old, settings(6));
    let receipt = import_new(
        &[Input {
            kind: InputKind::Settings,
            path: old.clone(),
        }],
        &root.join("accepted"),
    )
    .unwrap();
    assert_eq!(receipt.sources[0].legacy_schema, 6);
    put(&old, settings(7));
    let unsupported = root.join("unsupported");
    assert!(
        import_new(
            &[Input {
                kind: InputKind::Settings,
                path: old
            }],
            &unsupported
        )
        .is_err()
    );
    assert!(!unsupported.exists());
}

#[test]
fn imports_fixed_legacy_context_versions_and_checks_archived_bytes() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let v1_bytes = include_bytes!("../../../../tests/fixtures/synthetic-ait/execution-event.json");
    let v2_bytes =
        include_bytes!("../../../../tests/fixtures/synthetic-ait/execution-event-v2.json");
    let catalog_bytes =
        include_bytes!("../../../../tests/fixtures/synthetic-ait/sequence-catalog.json");
    let v1 = root.join("v1.json");
    let v2 = root.join("v2.json");
    fs::write(&v1, v1_bytes).unwrap();
    fs::write(&v2, v2_bytes).unwrap();
    let mut event: Value = serde_json::from_slice(v1_bytes).unwrap();
    event["command"]
        .as_object_mut()
        .unwrap()
        .remove("parameters");
    let catalog: Value = serde_json::from_slice(catalog_bytes).unwrap();
    let event_receipt = json!({
        "schemaVersion": 1,
        "sourceContentDigest": digest(v1_bytes),
        "event": event,
        "redaction": "parameter-values-omitted",
        "catalogSnapshots": [{
            "schemaVersion": 1,
            "measuredSourceDigest": digest(catalog_bytes),
            "format": "JSON-v1",
            "catalog": catalog,
        }],
        "definitionStatus": "RESOLVED",
    });
    let export = root.join("export.json");
    let export_bytes = put(
        &export,
        json!({
            "schemaVersion": 1,
            "kind": "AITSNAP_CONTEXT_EXPORT",
            "createdAtUtc": "2026-10-31T06:35:00Z",
            "redacted": true,
            "events": [event_receipt],
        }),
    );
    let result = root.join("modern");
    let sources = [v1, v2, export].map(|path| Input {
        kind: InputKind::Context,
        path,
    });
    let imported = import_new(&sources, &result).unwrap();
    assert_eq!(imported.sources[0].details["run_id"], "RUN-SYN-002");
    assert_eq!(imported.sources[0].details["recorded_correlation"], "EXACT");
    assert_eq!(imported.sources[1].legacy_schema, 2);
    assert!(imported.sources[1].details["run_id"].is_null());
    assert_eq!(
        imported.sources[1].details["recorded_correlation"],
        "UNLINKED"
    );
    assert_eq!(imported.sources[2].details["event_count"], 1);
    assert_eq!(imported.sources[2].sha256, digest(&export_bytes));
    assert!(inspect(&result).is_ok());

    let path = result.join("legacy").join(&imported.sources[1].archive);
    fs::write(&path, b"changed synthetic archive").unwrap();
    assert!(inspect(&result).is_err());
    assert_eq!(fs::read(&sources[1].path).unwrap(), v2_bytes);
}
#[test]
fn legacy_daily_plan_uses_unicode_root_and_date_without_changing_archived_files() {
    use aitsnap_project_core::word::{ReportInput, ReportLayout, ReportMode};
    let temporary = tempfile::tempdir().unwrap();
    let home = temporary.path();
    let first_root = home.join("截图集 Ω");
    let second_root = home.join("second root");
    let first = first_root.join("batch-A");
    let second = second_root.join("batch-B");
    let manifests = [first.join("batch.json"), second.join("batch.json")];
    let image = encode(ImageFormat::Png);
    for (batch_dir, manifest_path, id) in [
        (&first, &manifests[0], "root-fixture-a"),
        (&second, &manifests[1], "root-fixture-b"),
    ] {
        fs::create_dir_all(batch_dir).unwrap();
        fs::write(batch_dir.join("original.png"), &image).unwrap();
        put(
            manifest_path,
            batch(id, "batch", "original.png", &digest(&image)),
        );
    }
    let day = "2024-01-01";
    let stem = "AITSnap-20240101-120102000";
    let proposed = format!("{stem}.docx");
    let historic_doc = first_root.join(format!("{stem}-7.docx"));
    fs::write(&historic_doc, b"untouched synthetic legacy document").unwrap();
    for name in [&proposed, &format!("{stem}-1.docx")] {
        fs::write(second_root.join(name), b"names already occupied").unwrap();
    }
    let windows_text = |path: &Path| path.to_str().unwrap().replace('\\', "/");
    let index = home.join("daily-targets-v1.json");
    let old_entry = "1".repeat(64);
    let index_bytes = put(
        &index,
        json!({
            "schemaVersion":1,
            "targets":{(old_entry):{
                "root":windows_text(&first_root),
                "date":day,
                "documentPath":windows_text(&historic_doc),
                "firstBatchTimeUtc":"2024-01-01T12:01:02.000Z"
            }}
        }),
    );
    let input = manifests.each_ref().map(|path| Input {
        kind: InputKind::Batch,
        path: path.to_path_buf(),
    });
    let destination = home.join("Modern");
    let receipt = import_new_with_daily_target_index(&input, &index, &destination).unwrap();
    assert_eq!(
        receipt
            .daily_target_index
            .as_ref()
            .unwrap()
            .unicode_keys_unverified,
        1
    );
    let workspace = Workspace::open(&destination).unwrap();
    let ids = receipt
        .artifacts
        .iter()
        .map(|row| row.modern_asset_id.as_deref().unwrap())
        .collect::<Vec<_>>();
    let report = |id: &str| {
        [ReportInput::Original {
            asset_id: id.to_owned(),
            caption: "".into(),
        }]
    };
    let proofs = ids
        .iter()
        .map(|id| workspace.legacy_original_batch_date(id).unwrap().unwrap())
        .collect::<Vec<_>>();
    let queue = workspace.report_queue().unwrap();
    let first_plan = queue
        .plan_legacy_daily(ids[0], &manifests[0], &proofs[0], day, &proposed)
        .unwrap();
    assert_eq!(first_plan.mode(), ReportMode::Append);
    assert_eq!(first_plan.path(), historic_doc);
    let second_plan = queue
        .plan_legacy_daily(ids[1], &manifests[1], &proofs[1], day, &proposed)
        .unwrap();
    assert_eq!(second_plan.mode(), ReportMode::Create);
    assert_eq!(
        second_plan.path(),
        second_root.join(format!("{stem}-2.docx"))
    );
    assert!(
        queue
            .plan_legacy_daily(ids[0], &manifests[1], &proofs[0], day, &proposed)
            .is_err()
    );
    assert!(
        queue
            .enqueue_legacy_daily(&report(ids[1]), &first_plan, ReportLayout::Inline, "")
            .is_err()
    );

    fs::write(&historic_doc, b"changed after confirmation").unwrap();
    assert!(
        queue
            .enqueue_legacy_daily(&report(ids[0]), &first_plan, ReportLayout::Inline, "")
            .is_err()
    );
    assert!(queue.list().unwrap().is_empty());
    fs::write(&historic_doc, b"untouched synthetic legacy document").unwrap();
    let first_job = queue
        .enqueue_legacy_daily(&report(ids[0]), &first_plan, ReportLayout::Inline, "")
        .unwrap();
    let second_job = queue
        .enqueue_legacy_daily(&report(ids[1]), &second_plan, ReportLayout::Table, "")
        .unwrap();
    assert!(first_job.daily_capture_root.is_some());
    assert!(second_job.daily_capture_root.is_some());
    assert_ne!(first_job.daily_capture_root, second_job.daily_capture_root);
    assert_eq!(queue.daily_target(day).unwrap(), None);
    assert!(
        queue
            .enqueue_legacy_daily(&report(ids[1]), &second_plan, ReportLayout::Inline, "")
            .is_err()
    );
    assert_eq!(
        fs::read(&historic_doc).unwrap(),
        b"untouched synthetic legacy document"
    );
    assert!(!second_plan.path().exists());
    assert_eq!(fs::read(&index).unwrap(), index_bytes);
    assert!(inspect(&destination).is_ok());
}
#[test]
fn compatible_legacy_scene_becomes_editable_with_original_bindings() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let original = root.join("original.png");
    let image = encode(ImageFormat::Png);
    fs::write(&original, &image).unwrap();
    let batch_path = root.join("batch.json");
    put(
        &batch_path,
        batch("scene-fixture", "batch", "original.png", &digest(&image)),
    );

    let compatible = root.join("scene.json");
    let mut editable = scene();
    editable["layers"][0]["destination"]["y"] = json!(2.0);
    let original_scene = put(&compatible, editable);
    let incompatible = root.join("scene-fractional.json");
    let mut fractional = scene();
    fractional["revision"] = json!(3);
    fractional["layers"][0]["destination"]["rotationDeg"] = json!(22.5);
    put(&incompatible, fractional);

    let destination = root.join("Modern");
    let input = [
        Input {
            kind: InputKind::Batch,
            path: batch_path,
        },
        Input {
            kind: InputKind::Scene,
            path: compatible.clone(),
        },
        Input {
            kind: InputKind::Scene,
            path: incompatible,
        },
    ];
    let receipt = import_new(&input, &destination).unwrap();
    let workspace = Workspace::open(&destination).unwrap();
    let sources = workspace.legacy_scene_sources().unwrap();
    assert_eq!(sources.batches, ["scene-fixture"]);
    assert_eq!(sources.templates.len(), 2);
    let choice = &sources.templates[0].choice;
    assert_eq!(choice.revision, 2);
    let draft = workspace
        .draft_legacy_scene(choice, "scene-fixture")
        .unwrap();
    let layer = &draft.scene.layers[0];
    assert!(layer.options.locked);
    assert_eq!(layer.options.rotate_degrees, 90);
    assert_eq!(layer.options.group_id, Some(1));
    assert_eq!(layer.options.crop.unwrap().width, 2);
    assert_eq!(
        layer.asset_id,
        receipt.artifacts[0].modern_asset_id.as_deref().unwrap()
    );
    assert!(workspace.list_scenes().unwrap().is_empty());
    assert!(workspace.draft_legacy_scene(choice, "absent").is_err());
    assert!(
        workspace
            .draft_legacy_scene(&sources.templates[1].choice, "scene-fixture")
            .is_err()
    );

    // Render the representable draft before independently saving a revision.
    // Duplicate scene IDs remain separately selectable in the Modern workbench.
    let rendered = workspace.render_png(&draft.scene).unwrap();
    assert!(!rendered.is_empty());
    let name = draft.name.clone();
    let revision = workspace.save_scene(&name, draft.scene.clone()).unwrap();
    assert_eq!(workspace.load_scene(&revision.id).unwrap(), draft.scene);
    assert_eq!(fs::read(&compatible).unwrap(), original_scene);
    assert_eq!(fs::read(&original).unwrap(), image);
    let archived = destination.join("legacy").join(&choice.archive);
    fs::write(&archived, b"changed scene archive bytes").unwrap();
    assert!(
        workspace
            .draft_legacy_scene(choice, "scene-fixture")
            .is_err()
    );
    fs::write(&archived, original_scene).unwrap();
    assert!(inspect(&destination).is_ok());
}

#[test]
fn new_capture_daily_rejects_reordered_originals_and_keeps_dates_separate() {
    use aitsnap_project_core::word::{ReportInput, ReportLayout, ReportMode};
    let fixture = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(fixture.path()).unwrap();
    let first = workspace
        .ingest_rgba(1, 1, &[1, 2, 3, 255], "first capture")
        .unwrap();
    let next = workspace
        .ingest_rgba(1, 1, &[4, 5, 6, 255], "next capture")
        .unwrap();
    let queue = workspace.report_queue().unwrap();
    let item = |id: &str| ReportInput::Original {
        asset_id: id.to_owned(),
        caption: String::new(),
    };
    let day = "2024-01-01";
    let name = "AITSnap-20240101-120102000.docx";
    let planned = queue
        .plan_capture_daily(&[&first, &next], day, name)
        .unwrap();
    assert_eq!(planned.path(), fixture.path().join(name));
    assert_eq!(planned.mode(), ReportMode::Create);
    assert!(
        queue
            .plan_capture_daily(&[&first, &first], day, name)
            .is_err()
    );
    assert!(
        queue
            .enqueue_capture_daily(
                &[item(&next.id), item(&first.id)],
                &planned,
                ReportLayout::Inline,
                "",
            )
            .is_err()
    );
    assert!(queue.list().unwrap().is_empty());
    let queued = queue
        .enqueue_capture_daily(
            &[item(&first.id), item(&next.id)],
            &planned,
            ReportLayout::Inline,
            "",
        )
        .unwrap();
    assert_eq!(queued.items.len(), 2);
    assert!(!queued.target.exists());
    assert!(queue.plan_capture_daily(&[&next], day, name).is_err());
    let tomorrow = queue
        .plan_capture_daily(&[&next], "2024-01-02", "AITSnap-20240102-120102000.docx")
        .unwrap();
    assert_ne!(tomorrow.path(), queued.target);
    assert_eq!(tomorrow.day(), "2024-01-02");
}
