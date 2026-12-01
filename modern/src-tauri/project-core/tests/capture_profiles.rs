// SPDX-License-Identifier: Apache-2.0

use aitsnap_capture_core::{Display, Rect};
use aitsnap_project_core::{CaptureProfile, CaptureRegion, ProjectError, Workspace};
use std::fs;

fn rect(x: i32, y: i32, width: u32, height: u32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn calibration() -> CaptureProfile {
    CaptureProfile {
        displays: vec![
            Display {
                id: r"\\.\DISPLAY-LEFT".into(),
                bounds: rect(-1920, -200, 1920, 1080),
                dpi_x: Some(144),
                dpi_y: Some(144),
                primary: false,
            },
            Display {
                id: r"\\.\DISPLAY-PRIMARY".into(),
                bounds: rect(0, -100, 2560, 1440),
                dpi_x: Some(96),
                dpi_y: None,
                primary: true,
            },
        ],
        regions: vec![
            CaptureRegion {
                name: "Two displays".into(),
                enabled: true,
                rect: rect(-20, 20, 50, 40),
            },
            CaptureRegion {
                name: "左侧备注".into(),
                enabled: false,
                rect: rect(-800, -150, 10, 20),
            },
        ],
    }
}

#[test]
fn immutable_revisions_preserve_display_and_region_values_across_reopen() {
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(root.path()).unwrap();
    let history = root.path().join("capture-profiles");
    assert!(workspace.list_capture_profiles().unwrap().is_empty());
    assert!(!history.exists());
    assert!(workspace.list_assets().unwrap().is_empty());

    let first_profile = calibration();
    let first = workspace
        .save_capture_profile("  混合 DPI  ", first_profile.clone())
        .unwrap();
    assert_eq!(first.name, "混合 DPI");
    let first_path = history.join(format!("{}.json", first.id));
    let first_bytes = fs::read(&first_path).unwrap();

    let mut second_profile = first_profile.clone();
    second_profile.regions[1].enabled = true;
    let second = workspace
        .save_capture_profile("混合 DPI", second_profile.clone())
        .unwrap();
    assert_ne!(first.id, second.id);
    drop(workspace);

    let reopened = Workspace::open(root.path()).unwrap();
    assert_eq!(
        reopened.load_capture_profile(&first.id).unwrap(),
        first_profile
    );
    assert_eq!(
        reopened.load_capture_profile(&second.id).unwrap(),
        second_profile
    );
    assert_eq!(first_bytes, fs::read(first_path).unwrap());
    let mut expected = vec![first, second];
    expected.sort_unstable_by(|left, right| {
        right
            .saved_at_unix_ms
            .cmp(&left.saved_at_unix_ms)
            .then_with(|| left.id.cmp(&right.id))
    });
    assert_eq!(reopened.list_capture_profiles().unwrap(), expected);
    assert!(reopened.list_assets().unwrap().is_empty());
}

#[test]
fn topology_match_requires_exact_order_bounds_dpi_identity_and_primary_state() {
    let profile = calibration();
    assert!(profile.matches_displays(&profile.displays));
    let mut observed = profile.displays.clone();
    observed.reverse();
    assert!(!profile.matches_displays(&observed));
    let changes: [fn(&mut [Display]); 4] = [
        |snapshot| snapshot[0].bounds.x += 1,
        |snapshot| snapshot[1].dpi_y = Some(96),
        |snapshot| snapshot[0].id.push('2'),
        |snapshot| snapshot[1].primary = false,
    ];
    for change in changes {
        let mut observed = profile.displays.clone();
        change(&mut observed);
        assert!(!profile.matches_displays(&observed));
    }
    assert!(!profile.matches_displays(&profile.displays[..1]));
    assert_eq!(profile.regions[0].rect, rect(-20, 20, 50, 40));
    assert!(!profile.regions[1].enabled);
}

#[test]
fn invalid_input_does_not_publish_an_active_or_partial_revision() {
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(root.path()).unwrap();
    let reject = |message, mutate: fn(&mut CaptureProfile)| {
        let mut profile = calibration();
        mutate(&mut profile);
        let error = workspace
            .save_capture_profile("Profile", profile)
            .unwrap_err();
        assert!(matches!(error, ProjectError::Invalid(_)));
        assert!(error.to_string().contains(message));
    };
    reject("outside its saved display layout", |p| {
        // The rectangle remains in the bounding box, but its right side is in a gap.
        p.regions[0].rect.y = -150;
    });
    reject("invalid physical rectangle", |p| {
        p.regions[0].rect = rect(i32::MAX, 0, 1, 1)
    });
    reject("invalid physical rectangle", |p| {
        p.regions[0].rect.width = 0
    });
    reject("capture pixel limit", |p| {
        p.regions[0].rect = rect(-20, 0, 5000, 5000)
    });
    reject("region name", |p| {
        p.regions[1].name = " two displays ".into()
    });
    reject("display ID", |p| {
        p.displays[1].id = p.displays[0].id.to_ascii_lowercase()
    });
    reject("duplicate primary", |p| p.displays[0].primary = true);
    reject("positive", |p| p.displays[1].dpi_y = Some(0));
    reject("count", |p| p.displays.clear());
    reject("count", |p| p.regions.resize(33, p.regions[0].clone()));
    assert!(
        workspace
            .save_capture_profile(" \t", calibration())
            .is_err()
    );
    assert!(workspace.list_capture_profiles().unwrap().is_empty());
    assert!(!root.path().join("capture-profiles").exists());
}

#[test]
fn wrong_schema_mismatched_id_and_bad_saved_geometry_fail_closed() {
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(root.path()).unwrap();
    assert!(matches!(
        workspace.load_capture_profile("../assets"),
        Err(ProjectError::Invalid(_))
    ));
    let revision = workspace
        .save_capture_profile("Profile", calibration())
        .unwrap();
    let path = root
        .path()
        .join("capture-profiles")
        .join(format!("{}.json", revision.id));
    let correct: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for case in 0..3 {
        let mut record = correct.clone();
        match case {
            0 => record["schemaVersion"] = serde_json::json!(2),
            1 => record["revision"]["id"] = serde_json::json!("other"),
            _ => record["profile"]["regions"][0]["rect"]["height"] = serde_json::json!(0),
        }
        fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(matches!(
            workspace.load_capture_profile(&revision.id),
            Err(ProjectError::Integrity(_))
        ));
        assert!(matches!(
            workspace.list_capture_profiles(),
            Err(ProjectError::Integrity(_))
        ));
    }
    assert!(workspace.list_assets().unwrap().is_empty());
}
