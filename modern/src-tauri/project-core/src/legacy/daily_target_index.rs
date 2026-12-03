// SPDX-License-Identifier: Apache-2.0

//! Qt v1 daily target index archival. Embedded paths are validated as text.

use crate::{ProjectError, storage};
use serde::{Deserialize, Deserializer, Serialize, de};
use std::{collections::BTreeMap, ffi::OsStr, fmt};

pub(super) const ARCHIVE_NAME: &str = "daily-target-index.json";
pub(super) const MAX_BYTES: u64 = 1024 * 1024;
const MAX_TARGETS: usize = 4_096;
const MAX_ROOT_BYTES: usize = 4_096;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Index {
    schema_version: u32,
    #[serde(deserialize_with = "bounded_targets")]
    targets: BTreeMap<String, Target>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Target {
    root: String,
    date: String,
    document_path: String,
    first_batch_time_utc: String,
}

/// Inert summary of the exact original bytes. Unicode route keys stay unverified.
#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyDailyTargetIndexReceipt {
    pub archive: String,
    pub sha256: String,
    pub legacy_schema: u32,
    pub target_count: usize,
    pub ascii_keys_verified: usize,
    pub unicode_keys_unverified: usize,
    pub dispatch_enabled: bool,
}

fn bounded_targets<'de, D>(deserializer: D) -> Result<BTreeMap<String, Target>, D::Error>
where
    D: Deserializer<'de>,
{
    struct BoundedTargets;

    impl<'de> de::Visitor<'de> for BoundedTargets {
        type Value = BTreeMap<String, Target>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a bounded object of uniquely keyed daily targets")
        }

        fn visit_map<M: de::MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut targets = BTreeMap::new();
            while let Some(key) = map.next_key::<String>()? {
                if targets.len() == MAX_TARGETS || !crate::is_id(&key) || targets.contains_key(&key)
                {
                    return Err(de::Error::custom("invalid or duplicated daily target key"));
                }
                targets.insert(key, map.next_value()?);
            }
            Ok(targets)
        }
    }

    deserializer.deserialize_map(BoundedTargets)
}

fn decimal(text: &str, width: usize) -> Option<u32> {
    if text.len() != width || !text.bytes().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn date_is_valid(text: &str) -> bool {
    if !text.is_ascii() || text.len() != 10 || &text[4..5] != "-" || &text[7..8] != "-" {
        return false;
    }
    let (Some(year), Some(month), Some(day)) = (
        decimal(&text[..4], 4),
        decimal(&text[5..7], 2),
        decimal(&text[8..], 2),
    ) else {
        return false;
    };
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => return false,
    };
    year != 0 && (1..=days).contains(&day)
}

fn time_is_valid(hour: &str, minute: &str, second: &str, millis: &str) -> bool {
    decimal(hour, 2).is_some_and(|value| value < 24)
        && decimal(minute, 2).is_some_and(|value| value < 60)
        && decimal(second, 2).is_some_and(|value| value < 60)
        && decimal(millis, 3).is_some()
}

fn utc_is_valid(text: &str) -> bool {
    text.is_ascii()
        && text.len() == 24
        && &text[10..11] == "T"
        && &text[13..14] == ":"
        && &text[16..17] == ":"
        && &text[19..20] == "."
        && &text[23..] == "Z"
        && date_is_valid(&text[..10])
        && time_is_valid(&text[11..13], &text[14..16], &text[17..19], &text[20..23])
}

fn root_is_valid(root: &str) -> bool {
    let bytes = root.as_bytes();
    if !(3..=MAX_ROOT_BYTES).contains(&bytes.len())
        || !bytes[0].is_ascii_alphabetic()
        || &bytes[1..3] != b":/"
    {
        return false;
    }
    let components = &root[3..];
    components.is_empty()
        || components
            .split('/')
            .all(|part| storage::validate_component(OsStr::new(part)).is_ok())
}

pub(crate) fn basename_is_valid(name: &str, date: &str) -> bool {
    let Some(stem) = name
        .strip_prefix("AITSnap-")
        .and_then(|text| text.strip_suffix(".docx"))
    else {
        return false;
    };
    let mut parts = stem.split('-');
    if parts.next() != Some(date.replace('-', "").as_str()) {
        return false;
    }
    let Some(clock) = parts
        .next()
        .filter(|clock| clock.is_ascii() && clock.len() == 9)
    else {
        return false;
    };
    if !time_is_valid(&clock[..2], &clock[2..4], &clock[4..6], &clock[6..]) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(suffix) => {
            !suffix.starts_with('0')
                && (1..=4).contains(&suffix.len())
                && decimal(suffix, suffix.len()).is_some()
                && parts.next().is_none()
        }
    }
}

pub(super) fn describe(raw: &[u8]) -> Result<LegacyDailyTargetIndexReceipt, ProjectError> {
    let invalid = || ProjectError::Integrity("unsupported legacy daily target index");
    if raw.len() as u64 > MAX_BYTES {
        return Err(ProjectError::Invalid(
            "legacy daily target index exceeds 1 MiB",
        ));
    }
    let utf8 = std::str::from_utf8(raw).map_err(|_| invalid())?;
    let index: Index = serde_json::from_str(utf8).map_err(|_| invalid())?;
    if index.schema_version != 1 {
        return Err(invalid());
    }
    let target_count = index.targets.len();
    let mut ascii_keys_verified = 0;
    let mut unicode_roots = std::collections::HashSet::new();
    let mut unicode_keys_unverified = 0;
    for (key, target) in index.targets {
        if !root_is_valid(&target.root)
            || !date_is_valid(&target.date)
            || !utc_is_valid(&target.first_batch_time_utc)
        {
            return Err(invalid());
        }
        let relative = target
            .document_path
            .strip_prefix(&target.root)
            .ok_or_else(invalid)?;
        let basename = if target.root.ends_with('/') {
            relative
        } else {
            relative.strip_prefix('/').ok_or_else(invalid)?
        };
        if !basename_is_valid(basename, &target.date) {
            return Err(invalid());
        }
        if target.root.is_ascii() {
            let route = format!("{}\n{}", target.root.to_ascii_lowercase(), target.date);
            if storage::sha256(route.as_bytes()) != key {
                return Err(invalid());
            }
            ascii_keys_verified += 1;
        } else {
            if !unicode_roots.insert((target.root, target.date)) {
                return Err(invalid());
            }
            unicode_keys_unverified += 1;
        }
    }
    Ok(LegacyDailyTargetIndexReceipt {
        archive: ARCHIVE_NAME.to_owned(),
        sha256: storage::sha256(raw),
        legacy_schema: 1,
        target_count,
        ascii_keys_verified,
        unicode_keys_unverified,
        dispatch_enabled: false,
    })
}

// Compare against the selected directory. Embedded roots are never opened.
#[cfg(windows)]
pub(super) fn target_for_selected_root(
    raw: &[u8],
    selected_root: &str,
    date: &str,
) -> Result<Option<String>, ProjectError> {
    let index: Index = serde_json::from_slice(raw)
        .map_err(|_| ProjectError::Integrity("invalid legacy daily index"))?;
    let as_windows = |path: &str| std::path::PathBuf::from(path.replace('/', "\\"));
    let selected_root = as_windows(selected_root);
    let mut matches = index.targets.into_values().filter(|target| {
        target.date == date && storage::same_local_path(&as_windows(&target.root), &selected_root)
    });
    let Some(target) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() {
        return Err(ProjectError::Integrity(
            "ambiguous legacy daily root and date",
        ));
    }
    Ok(target.document_path.rsplit('/').next().map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn history(root: &str, name: &str) -> Value {
        json!({
            "root": root,
            "date": "2024-02-29",
            "documentPath": format!("{}/{}", root.trim_end_matches('/'), name),
            "firstBatchTimeUtc": "2024-02-28T23:03:04.005Z",
        })
    }

    fn key(root: &str) -> String {
        storage::sha256(format!("{}\n2024-02-29", root.to_ascii_lowercase()).as_bytes())
    }

    fn describe_value(value: &Value) -> Result<LegacyDailyTargetIndexReceipt, ProjectError> {
        describe(&serde_json::to_vec(value).unwrap())
    }

    #[test]
    fn validates_ascii_keys_and_records_unverified_unicode_keys_as_inert() {
        let stable_root = "Q:/Synthetic Folder";
        let unicode_root = "Q:/维护归档";
        let index = json!({
            "schemaVersion": 1,
            "targets": {
                (key(stable_root)): history(stable_root, "AITSnap-20240229-070304005-9999.docx"),
                ("d".repeat(64)): history(unicode_root, "AITSnap-20240229-080304005.docx"),
            }
        });
        let bytes = serde_json::to_vec(&index).unwrap();
        let summary = describe(&bytes).unwrap();
        assert_eq!(summary.sha256, storage::sha256(&bytes));
        assert_eq!(summary.legacy_schema, 1);
        assert_eq!(summary.target_count, 2);
        assert_eq!(summary.ascii_keys_verified, 1);
        assert_eq!(summary.unicode_keys_unverified, 1);
        assert!(!summary.dispatch_enabled);
        assert!(describe_value(&json!({"schemaVersion":1,"targets":{}})).is_ok());
    }

    #[test]
    fn rejects_fraudulent_keys_malformed_v1_and_uncontained_path_text() {
        let root = "Q:/Synthetic Folder";
        let id = key(root);
        let valid = history(root, "AITSnap-20240229-070304005.docx");
        for index in [
            json!({"schemaVersion":2,"targets":{}}),
            json!({"schemaVersion":1,"targets":[]}),
            json!({"schemaVersion":1,"targets":{},"extra":true}),
            json!({"schemaVersion":1,"targets":{("e".repeat(64)):valid.clone()}}),
            json!({"schemaVersion":1,"targets":{(id.to_ascii_uppercase()):valid.clone()}}),
        ] {
            assert!(describe_value(&index).is_err());
        }
        for (field, value) in [
            ("root", json!("//foreign/share")),
            ("root", json!("Q:/source/../outside")),
            ("root", json!("Q:/source:stream")),
            ("date", json!("2023-02-29")),
            ("firstBatchTimeUtc", json!("2024-02-29T24:03:04.005Z")),
            ("firstBatchTimeUtc", json!("2024-02-28T23:03:04.005+00:00")),
            (
                "documentPath",
                json!("Q:/Outside/AITSnap-20240229-070304005.docx"),
            ),
            (
                "documentPath",
                json!("Q:/Synthetic Folder/AITSnap-20240228-070304005.docx"),
            ),
            (
                "documentPath",
                json!("Q:/Synthetic Folder/AITSnap-20240229-070304005-10000.docx"),
            ),
            (
                "documentPath",
                json!("Q:/Synthetic Folder/AITSnap-20240229-070304005-01.docx"),
            ),
            (
                "documentPath",
                json!("Q:/Synthetic Folder/AITSnap-20240229-070304005.docx:hidden"),
            ),
            (
                "documentPath",
                json!("Q:/Synthetic Folder/../AITSnap-20240229-070304005.docx"),
            ),
        ] {
            let mut candidate = valid.clone();
            candidate[field] = value;
            assert!(
                describe_value(&json!({"schemaVersion":1,"targets":{(id.clone()):candidate}}))
                    .is_err()
            );
        }
    }

    #[test]
    fn rejects_duplicate_serialized_keys_and_duplicate_unicode_root_date() {
        let root = "Q:/维护归档";
        let value = history(root, "AITSnap-20240229-070304005.docx");
        let candidate = json!({
            "schemaVersion":1,
            "targets":{("a".repeat(64)):value.clone(),("b".repeat(64)):value.clone()},
        });
        assert!(describe_value(&candidate).is_err());
        let serialized_key = "a".repeat(64);
        let raw = format!(
            r#"{{"schemaVersion":1,"targets":{{"{serialized_key}":{value},"{serialized_key}":{value}}}}}"#,
        );
        assert!(describe(raw.as_bytes()).is_err());
    }

    #[test]
    fn rejects_excess_bytes_target_count_and_non_utf8() {
        assert!(describe(&vec![b' '; MAX_BYTES as usize + 1]).is_err());
        assert!(describe(&[b'{', 0xff, b'}']).is_err());
        let value = history("Q:/", "AITSnap-20240229-070304005.docx");
        let mut targets = serde_json::Map::new();
        for index in 0..MAX_TARGETS {
            targets.insert(format!("{index:064x}"), value.clone());
        }
        let boundary = serde_json::to_vec(&json!({"schemaVersion":1,"targets":targets})).unwrap();
        assert!((boundary.len() as u64) < MAX_BYTES);
        assert!(serde_json::from_slice::<Index>(&boundary).is_ok());
        targets.insert(format!("{MAX_TARGETS:064x}"), value);
        let overflow = serde_json::to_vec(&json!({"schemaVersion":1,"targets":targets})).unwrap();
        assert!((overflow.len() as u64) < MAX_BYTES);
        assert!(serde_json::from_slice::<Index>(&overflow).is_err());
    }
}
