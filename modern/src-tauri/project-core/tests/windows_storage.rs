// SPDX-License-Identifier: Apache-2.0

#![cfg(windows)]

use aitsnap_project_core::{Layer, ProjectError, Scene, Workspace};
use std::{fs, sync::Barrier, thread};

#[test]
fn workspace_pins_ancestors_through_its_lifetime() {
    let temporary = tempfile::tempdir().unwrap();
    let parent = temporary.path().join("owned-parent");
    let renamed = temporary.path().join("renamed-parent");
    let root = parent.join("workspace");
    assert!(Workspace::open(&root).is_err());
    assert!(Workspace::ensure_root(&root, true).is_err());
    assert!(!parent.exists());
    fs::create_dir(&parent).unwrap();

    let workspace = Workspace::ensure_root(&root, true).unwrap();
    let asset = workspace
        .ingest_rgba(1, 1, &[32, 64, 96, 255], "synthetic")
        .unwrap();
    assert!(
        fs::rename(&parent, &renamed).is_err(),
        "the ancestor must stay pinned"
    );
    assert_eq!(workspace.list_assets().unwrap(), vec![asset.clone()]);
    assert!(!workspace.thumbnail_png(&asset.id, 1).unwrap().is_empty());

    drop(workspace);
    fs::rename(&parent, &renamed).unwrap();
    let reopened = Workspace::open(renamed.join("workspace")).unwrap();
    assert_eq!(reopened.list_assets().unwrap(), vec![asset]);
}

#[test]
fn concurrent_publish_to_one_new_target_has_one_winner() {
    let temporary = tempfile::tempdir().unwrap();
    let workspace = Workspace::ensure_root(temporary.path().join("workspace"), true).unwrap();
    let source = workspace
        .ingest_rgba(1, 1, &[255, 255, 255, 255], "synthetic")
        .unwrap();
    let scene = Scene {
        width: 1,
        height: 1,
        background: None,
        layers: vec![Layer {
            asset_id: source.id,
            x: 0,
            y: 0,
            width: 1,
            height: 1,
            options: Default::default(),
        }],
    };
    let target = temporary.path().join("one-output.png");
    let gate = Barrier::new(2);
    let (first, second) = thread::scope(|threads| {
        let first = threads.spawn(|| {
            gate.wait();
            workspace.export_scene(&scene, &target)
        });
        let second = threads.spawn(|| {
            gate.wait();
            workspace.export_scene(&scene, &target)
        });
        (first.join().unwrap(), second.join().unwrap())
    });
    let receipt = match (first, second) {
        (Ok(receipt), Err(ProjectError::Conflict(_)))
        | (Err(ProjectError::Conflict(_)), Ok(receipt)) => receipt,
        other => panic!("expected one publisher and one conflict, got {other:?}"),
    };
    let bytes = fs::read(&target).unwrap();
    assert_eq!(bytes.len() as u64, receipt.bytes);
    assert_eq!(bytes, workspace.render_png(&scene).unwrap());
    assert!(fs::read_dir(temporary.path()).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".aitsnap-stage-")
    }));
}
