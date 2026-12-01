// SPDX-License-Identifier: Apache-2.0

use aitsnap_project_core::{Layer, MAX_CONTEXT_BYTES, ProjectError, Scene, Workspace};
use std::{fs, io::Cursor};

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];
const TRANSPARENT: [u8; 4] = [0; 4];

fn decode(png: &[u8]) -> (u32, u32, Vec<u8>) {
    let mut reader = png::Decoder::new(Cursor::new(png)).read_info().unwrap();
    let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
    let frame = reader.next_frame(&mut rgba).unwrap();
    assert_eq!(rgba.len(), frame.buffer_size());
    (frame.width, frame.height, rgba)
}

#[test]
fn deterministic_clipping_alpha_and_no_overwrite_leave_originals_identical() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(tmp.path()).unwrap();
    let input = [RED, GREEN, BLUE, WHITE].concat();
    let original = workspace
        .ingest_rgba(2, 2, &input, "synthetic gradient")
        .unwrap();
    let original_path = tmp
        .path()
        .join("assets")
        .join(format!("{}.png", original.id));
    let pinned = fs::read(&original_path).unwrap();
    let overlay = workspace
        .ingest_rgba(1, 1, &[255, 0, 0, 128], "synthetic overlay")
        .unwrap();

    let scene = Scene {
        width: 3,
        height: 2,
        layers: vec![
            Layer {
                asset_id: original.id.clone(),
                x: -1,
                y: 0,
                width: 2,
                height: 2,
            },
            Layer {
                asset_id: overlay.id,
                x: 0,
                y: 1,
                width: 2,
                height: 1,
            },
        ],
    };
    let rendered = workspace.render_png(&scene).unwrap();
    let (width, height, pixels) = decode(&rendered);
    assert_eq!((width, height), (3, 2));
    assert_eq!(
        pixels,
        [
            GREEN,
            TRANSPARENT,
            TRANSPARENT,
            [255, 127, 127, 255],
            [255, 0, 0, 128],
            TRANSPARENT
        ]
        .concat()
    );

    let path = tmp.path().join("derived.png");
    let receipt = workspace.export_scene(&scene, &path).unwrap();
    assert_eq!(receipt.width, 3);
    assert_eq!(receipt.height, 2);
    assert_eq!(receipt.bytes, rendered.len() as u64);
    assert_eq!(receipt.sha256.len(), 64);
    assert_eq!(fs::read(&path).unwrap(), rendered);
    assert!(matches!(
        workspace.export_scene(&scene, &path),
        Err(ProjectError::Conflict(_))
    ));
    assert_eq!(fs::read(&original_path).unwrap(), pinned);
    assert_eq!(workspace.list_assets().unwrap().len(), 2);
    assert!(
        Workspace::open(tmp.path())
            .unwrap()
            .list_assets()
            .unwrap()
            .contains(&original)
    );
}

#[test]
fn thumbnails_are_bounded_and_reject_tampered_originals() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(tmp.path()).unwrap();
    let pixels = [RED, GREEN, BLUE, WHITE, RED, GREEN, BLUE, WHITE].concat();
    let capture = workspace.ingest_rgba(4, 2, &pixels, "").unwrap();
    let small = workspace.thumbnail_png(&capture.id, 2).unwrap();
    assert_eq!(decode(&small), (2, 1, [RED, BLUE].concat()));
    assert_eq!(
        decode(&workspace.thumbnail_png(&capture.id, 20).unwrap()),
        (4, 2, pixels)
    );
    assert!(workspace.thumbnail_png(&capture.id, 1025).is_err());
    assert!(workspace.thumbnail_png("../outside", 2).is_err());

    let path = tmp
        .path()
        .join("assets")
        .join(format!("{}.png", capture.id));
    fs::write(path, b"damaged synthetic original").unwrap();
    assert!(matches!(
        workspace.thumbnail_png(&capture.id, 2),
        Err(ProjectError::Integrity(_))
    ));
}

#[test]
fn rejects_unsafe_destinations_and_inputs_before_publish() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(tmp.path()).unwrap();
    assert!(workspace.ingest_rgba(65536, 65536, &[], "").is_err());
    assert!(workspace.ingest_rgba(1, 1, &[1, 2, 3], "").is_err());
    assert!(
        workspace
            .ingest_rgba(1, 1, &RED, &"x".repeat(MAX_CONTEXT_BYTES + 1))
            .is_err()
    );
    let asset = workspace.ingest_rgba(1, 1, &RED, "").unwrap();
    let scene = Scene {
        width: 1,
        height: 1,
        layers: vec![Layer {
            asset_id: asset.id.clone(),
            x: i32::MIN,
            y: i32::MIN,
            width: 1,
            height: 1,
        }],
    };
    assert_eq!(
        decode(&workspace.render_png(&scene).unwrap()),
        (1, 1, TRANSPARENT.to_vec())
    );
    assert!(workspace.export_scene(&scene, "relative.png").is_err());
    assert!(
        workspace
            .export_scene(&scene, tmp.path().join("NUL.png"))
            .is_err()
    );
    assert!(
        workspace
            .export_scene(&scene, tmp.path().join("capture.png:alternate"))
            .is_err()
    );
    assert!(
        workspace
            .export_scene(&scene, tmp.path().join("../outside.png"))
            .is_err()
    );
    assert!(
        workspace
            .render_png(&Scene {
                width: 1,
                height: 1,
                layers: vec![]
            })
            .is_err()
    );
    assert!(
        workspace
            .render_png(&Scene {
                width: 1,
                height: 1,
                layers: vec![Layer {
                    asset_id: "b".repeat(64),
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1
                },]
            })
            .is_err()
    );
}

#[cfg(windows)]
#[test]
fn rejects_unc_and_device_names_before_filesystem_access() {
    use std::path::Path;
    assert!(matches!(
        Workspace::open(Path::new(r"\\synthetic.invalid\share")),
        Err(ProjectError::Invalid(_))
    ));
    assert!(matches!(
        Workspace::open(Path::new(r"\\.\C:\project")),
        Err(ProjectError::Invalid(_))
    ));
}
