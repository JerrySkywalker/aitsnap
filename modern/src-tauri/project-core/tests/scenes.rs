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
        background: None,
        layers: vec![
            Layer {
                asset_id: original.id.clone(),
                x: -1,
                y: 0,
                width: 2,
                height: 2,
                options: Default::default(),
            },
            Layer {
                asset_id: overlay.id,
                x: 0,
                y: 1,
                width: 2,
                height: 1,
                options: Default::default(),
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
        background: None,
        layers: vec![Layer {
            asset_id: asset.id.clone(),
            x: i32::MIN,
            y: i32::MIN,
            width: 1,
            height: 1,
            options: Default::default(),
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
                background: None,
                layers: vec![]
            })
            .is_err()
    );
    assert!(
        workspace
            .render_png(&Scene {
                width: 1,
                height: 1,
                background: None,
                layers: vec![Layer {
                    asset_id: "b".repeat(64),
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                    options: Default::default(),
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

#[test]
fn saved_scene_revisions_reopen_in_order_and_reject_replaced_originals() {
    let local = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(local.path()).unwrap();
    let red = workspace.ingest_rgba(1, 1, &RED, "red").unwrap();
    let green = workspace.ingest_rgba(1, 1, &GREEN, "green").unwrap();
    let layer = |asset_id: String| Layer {
        width: 1,
        height: 1,
        x: 0,
        y: 0,
        asset_id,
        options: Default::default(),
    };
    let scene = Scene {
        width: 1,
        height: 1,
        background: None,
        layers: vec![layer(red.id.clone()), layer(green.id.clone())],
    };
    let first = workspace.save_scene("layer order", scene.clone()).unwrap();
    let mut reversed = scene.clone();
    reversed.layers.reverse();
    let second = workspace
        .save_scene("layer order", reversed.clone())
        .unwrap();
    assert_ne!(first.id, second.id);
    drop(workspace);
    let reopened = Workspace::open(local.path()).unwrap();
    let first_scene = reopened.load_scene(&first.id).unwrap();
    let second_scene = reopened.load_scene(&second.id).unwrap();
    assert_eq!(first_scene, scene);
    assert_eq!(second_scene, reversed);
    assert_eq!(decode(&reopened.render_png(&first_scene).unwrap()).2, GREEN);
    assert_eq!(decode(&reopened.render_png(&second_scene).unwrap()).2, RED);
    assert_eq!(reopened.list_scenes().unwrap().len(), 2);
    assert!(reopened.load_scene("../other").is_err());
    assert!(reopened.save_scene(" \t", scene).is_err());

    // Replace the synthetic PNG and its receipt together. The saved recipe
    // must reject the consistent substitution.
    let assets = local.path().join("assets");
    let mut altered = red;
    altered.sha256 = green.sha256;
    fs::copy(
        assets.join(format!("{}.png", green.id)),
        assets.join(format!("{}.png", altered.id)),
    )
    .unwrap();
    fs::write(
        assets.join(format!("{}.json", altered.id)),
        serde_json::to_vec(&altered).unwrap(),
    )
    .unwrap();
    assert!(matches!(
        reopened.load_scene(&first.id),
        Err(ProjectError::Integrity(_))
    ));
}

#[test]
fn editable_layers_crop_rotate_and_distinguish_integrity_from_missing() {
    use aitsnap_project_core::{LayerOptions, MissingSource, SourceCrop};
    let folder = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(folder.path()).unwrap();
    let pixels = [RED, GREEN, BLUE, WHITE].concat();
    let source = workspace.ingest_rgba(2, 2, &pixels, "grid").unwrap();
    let mut scene = Scene {
        width: 2,
        height: 2,
        background: None,
        layers: vec![Layer {
            asset_id: source.id.clone(),
            x: 0,
            y: 0,
            width: 2,
            height: 2,
            options: Default::default(),
        }],
    };
    let original_record = serde_json::to_vec(&scene).unwrap();
    assert!(!String::from_utf8_lossy(&original_record).contains("background"));
    assert!(!String::from_utf8_lossy(&original_record).contains("options"));
    assert_eq!(
        serde_json::from_slice::<Scene>(&original_record).unwrap(),
        scene
    );
    scene.layers[0].options.rotate_degrees = 90;
    assert_eq!(
        decode(&workspace.render_png(&scene).unwrap()).2,
        [BLUE, RED, WHITE, GREEN].concat()
    );
    let revision = workspace.save_scene("rotated", scene.clone()).unwrap();
    assert_eq!(workspace.load_scene(&revision.id).unwrap(), scene);
    scene.layers[0].options = LayerOptions {
        crop: Some(SourceCrop {
            x: 1,
            y: 0,
            width: 1,
            height: 2,
        }),
        locked: true,
        ..Default::default()
    };
    scene.layers[0].width = 1;
    assert_eq!(
        decode(&workspace.render_png(&scene).unwrap()).2,
        [GREEN, TRANSPARENT, WHITE, TRANSPARENT].concat()
    );
    // The chosen background fills only the pixels left empty by the image.
    scene.background = Some(BLUE);
    scene.layers[0].options.group_id = Some(2);
    let (decoded_source, original) = workspace.original_rgba(&source.id).unwrap();
    assert_eq!(decoded_source, source);
    assert_eq!(original, pixels);
    assert_eq!(
        workspace.render_scene_rgba(&scene).unwrap(),
        [GREEN, BLUE, WHITE, BLUE].concat()
    );
    let with_background = workspace.save_scene("grouped", scene.clone()).unwrap();
    assert_eq!(workspace.load_scene(&with_background.id).unwrap(), scene);
    assert_eq!(
        decode(&workspace.render_png(&scene).unwrap()).2,
        [GREEN, BLUE, WHITE, BLUE].concat()
    );
    scene.layers[0].options.group_id = Some(0);
    assert!(workspace.render_png(&scene).is_err());
    scene.layers[0].options.group_id = None;
    scene.background = None;
    scene.layers[0].options.crop = Some(SourceCrop {
        x: 2,
        y: 0,
        width: 1,
        height: 2,
    });
    assert!(matches!(
        workspace.render_png(&scene),
        Err(ProjectError::Invalid(_))
    ));
    scene.layers[0].options = LayerOptions {
        visible: false,
        ..Default::default()
    };
    assert_eq!(
        decode(&workspace.render_png(&scene).unwrap()).2,
        [TRANSPARENT; 4].concat()
    );

    let actual = folder
        .path()
        .join("assets")
        .join(format!("{}.png", source.id));
    assert_eq!(decode(&fs::read(&actual).unwrap()).2, pixels);
    fs::write(&actual, b"modified original").unwrap();
    scene.layers[0].options = LayerOptions {
        missing_source: MissingSource::Placeholder,
        ..Default::default()
    };
    assert!(matches!(
        workspace.render_png(&scene),
        Err(ProjectError::Integrity(_))
    ));
    scene.layers[0].asset_id = "9".repeat(64);
    assert_eq!(
        decode(&workspace.render_png(&scene).unwrap()).2,
        [
            [92, 38, 48, 255],
            TRANSPARENT,
            [92, 38, 48, 255],
            TRANSPARENT
        ]
        .concat()
    );
    scene.layers[0].options.missing_source = MissingSource::Skip;
    assert_eq!(
        decode(&workspace.render_png(&scene).unwrap()).2,
        [TRANSPARENT; 4].concat()
    );
}
