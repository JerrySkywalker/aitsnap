// SPDX-License-Identifier: Apache-2.0

#![cfg(feature = "original-export")]

use aitsnap_project_core::{OriginalExportFormat as Format, ProjectError, Workspace};
use image_codec::ImageFormat;
use sha2::{Digest, Sha256};
use std::fs;

#[test]
fn named_png_bmp_and_jpeg_have_the_selected_format_and_preserve_originals() {
    let task = tempfile::tempdir().unwrap();
    let workspace_path = task.path().join("workbench");
    let workspace = Workspace::ensure_root(&workspace_path, true).unwrap();
    let pixels = [255, 0, 24, 0].repeat(16 * 16);
    let asset = workspace
        .ingest_rgba(16, 16, &pixels, "owned fixture")
        .unwrap();
    let original_path = workspace_path
        .join("assets")
        .join(format!("{}.png", asset.id));
    let record_path = original_path.with_extension("json");
    let png = fs::read(&original_path).unwrap();
    let metadata = fs::read(&record_path).unwrap();

    for (filename, format, codec) in [
        ("named copy.png", Format::Png, ImageFormat::Png),
        ("named copy.bmp", Format::Bmp, ImageFormat::Bmp),
        ("named copy.JPEG", Format::Jpeg, ImageFormat::Jpeg),
        ("alternate.jpg", Format::Jpeg, ImageFormat::Jpeg),
    ] {
        let path = task.path().join(filename);
        let receipt = workspace
            .export_original(&asset.id, &asset.sha256, format, &path)
            .unwrap();
        let bytes = fs::read(&path).unwrap();
        assert_eq!(receipt.sha256, digest_hex(&bytes));
        assert_eq!(receipt.bytes, bytes.len() as u64);
        assert_eq!((receipt.width, receipt.height), (16, 16));
        assert_eq!(image_codec::guess_format(&bytes).unwrap(), codec);
        let decoded = image_codec::load_from_memory_with_format(&bytes, codec).unwrap();
        match format {
            Format::Png => assert_eq!(bytes, png),
            Format::Bmp => assert_eq!(decoded.to_rgba8().as_raw(), &pixels),
            Format::Jpeg => {
                assert!(decoded.to_rgb8().as_raw().iter().all(|value| *value >= 250));
            }
        }
    }

    assert_eq!(fs::read(&original_path).unwrap(), png);
    assert_eq!(fs::read(&record_path).unwrap(), metadata);
    assert_eq!(workspace.list_assets().unwrap(), [asset]);
}

#[test]
fn collision_wrong_extension_reserved_store_and_changed_original_fail_closed() {
    let task = tempfile::tempdir().unwrap();
    let workspace_path = task.path().join("workbench");
    let workspace = Workspace::ensure_root(&workspace_path, true).unwrap();
    let asset = workspace.ingest_rgba(1, 1, &[10, 20, 30, 255], "").unwrap();

    let occupied = task.path().join("occupied.jpg");
    fs::write(&occupied, b"existing output").unwrap();
    assert!(matches!(
        workspace.export_original(&asset.id, &asset.sha256, Format::Jpeg, &occupied),
        Err(ProjectError::Conflict(_))
    ));
    assert_eq!(fs::read(&occupied).unwrap(), b"existing output");

    let wrong = task.path().join("incorrect.bmp");
    assert!(matches!(
        workspace.export_original(&asset.id, &asset.sha256, Format::Png, &wrong),
        Err(ProjectError::Invalid(_))
    ));
    assert!(!wrong.exists());

    let internal = workspace_path.join("assets").join("derivative.png");
    assert!(matches!(
        workspace.export_original(&asset.id, &asset.sha256, Format::Png, &internal),
        Err(ProjectError::Invalid(_))
    ));
    assert!(!internal.exists());

    let missing = task.path().join("no-output.bmp");
    assert!(matches!(
        workspace.export_original(&asset.id, &"0".repeat(64), Format::Bmp, &missing),
        Err(ProjectError::Conflict(_))
    ));
    assert!(!missing.exists());

    let original = workspace_path
        .join("assets")
        .join(format!("{}.png", asset.id));
    fs::write(&original, b"changed after first read").unwrap();
    assert!(matches!(
        workspace.export_original(&asset.id, &asset.sha256, Format::Bmp, &missing),
        Err(ProjectError::Integrity(_))
    ));
    assert!(!missing.exists());
}

#[test]
fn concurrent_explicit_exports_to_one_name_have_one_winner() {
    let task = tempfile::tempdir().unwrap();
    let workspace = Workspace::ensure_root(task.path().join("workbench"), true).unwrap();
    let asset = workspace
        .ingest_rgba(2, 2, &[10, 20, 30, 255].repeat(4), "")
        .unwrap();
    let output = task.path().join("raced.bmp");
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|threads| {
        let export = || {
            start.wait();
            workspace.export_original(&asset.id, &asset.sha256, Format::Bmp, &output)
        };
        let first = threads.spawn(export);
        let second = threads.spawn(export);
        let results = [first.join().unwrap(), second.join().unwrap()];
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        let winner = results.into_iter().find_map(Result::ok).unwrap();
        let bytes = fs::read(&output).unwrap();
        assert_eq!(winner.sha256, digest_hex(&bytes));
    });
    assert_eq!(workspace.list_assets().unwrap(), [asset]);
}

fn digest_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
