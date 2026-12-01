// SPDX-License-Identifier: Apache-2.0

#![cfg(all(windows, feature = "legacy-import"))]

use aitsnap_project_core::{
    Workspace,
    legacy::{Input, InputKind, import_new, inspect, render_legacy_scene},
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
    put(
        &context,
        json!({"schemaVersion":1,"catalogId":"synthetic","catalogRevision":"2024-01","commands":[],"sequences":[]}),
    );
    put(
        &report,
        json!({"schemaVersion":1,"jobId":"fixture-job","batchId":"batch-flat","state":"PREPARED","items":[]}),
    );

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
