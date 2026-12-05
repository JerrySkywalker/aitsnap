// SPDX-License-Identifier: Apache-2.0

use crate::ProjectError;
use serde_json::{Value, json};
use std::collections::HashSet;

const MAX_SAFE_SEQUENCE: u64 = 9_007_199_254_740_991;

fn invalid() -> ProjectError {
    ProjectError::Integrity("unsupported legacy context record")
}

fn text<'a>(record: &'a Value, key: &str) -> Result<&'a str, ProjectError> {
    record[key]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(invalid)
}

fn digest<'a>(record: &'a Value, key: &str) -> Result<&'a str, ProjectError> {
    let value = text(record, key)?;
    if value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(value)
    } else {
        Err(invalid())
    }
}

fn catalog(record: &Value) -> Result<Value, ProjectError> {
    if record["schemaVersion"].as_u64() != Some(1) {
        return Err(invalid());
    }
    let commands = record["commands"].as_array().ok_or_else(invalid)?;
    let sequences = record["sequences"].as_array().ok_or_else(invalid)?;
    let mut command_ids = HashSet::new();
    for command in commands {
        if !command_ids.insert(text(command, "commandId")?) {
            return Err(invalid());
        }
        text(command, "name")?;
    }
    let mut sequence_ids = HashSet::new();
    for sequence in sequences {
        if !sequence_ids.insert((text(sequence, "sequenceId")?, text(sequence, "revision")?)) {
            return Err(invalid());
        }
        text(sequence, "name")?;
        let steps = sequence["steps"].as_array().ok_or_else(invalid)?;
        let mut step_ids = HashSet::new();
        for step in steps {
            if !step_ids.insert(text(step, "stepId")?) {
                return Err(invalid());
            }
        }
    }
    Ok(json!({
        "record": "catalog",
        "old_catalog_id": text(record, "catalogId")?,
        "old_revision": text(record, "catalogRevision")?,
        "source_system": text(record, "sourceSystem")?,
        "command_count": commands.len(),
        "sequence_count": sequences.len(),
        "action_dispatch": false,
    }))
}

fn event(record: &Value) -> Result<(u32, Value), ProjectError> {
    let fields = [
        "schemaVersion",
        "eventId",
        "sourceSystem",
        "sourceSequenceNo",
        "sourceTimeUtc",
        "receivedAtUtc",
        "eventType",
        "testContext",
        "sequence",
        "command",
        "correlationStatus",
        "extensions",
    ];
    let object = record.as_object().ok_or_else(invalid)?;
    if object.keys().any(|key| !fields.contains(&key.as_str()))
        || !record["sourceSequenceNo"]
            .as_u64()
            .is_some_and(|no| no <= MAX_SAFE_SEQUENCE)
    {
        return Err(invalid());
    }
    let version = match record["schemaVersion"].as_u64() {
        Some(1) if record["sequence"].is_object() => 1,
        Some(2) => 2,
        _ => return Err(invalid()),
    };
    let sequence = record
        .get("sequence")
        .map(|sequence| {
            Ok::<_, ProjectError>((
                text(sequence, "definitionId")?,
                text(sequence, "definitionRevision")?,
                text(sequence, "runId")?,
            ))
        })
        .transpose()?;
    let correlation = if let Some(status) = record.get("correlationStatus") {
        match status.as_str() {
            Some(value @ ("EXACT" | "AMBIGUOUS" | "UNLINKED")) => Some(value),
            _ => return Err(invalid()),
        }
    } else {
        None
    };
    if let Some(context) = record.get("testContext") {
        text(context, "testId")?;
    }
    if let Some(command) = record.get("command") {
        text(command, "definitionId")?;
        text(command, "invocationId")?;
        if !command["attempt"]
            .as_u64()
            .is_some_and(|attempt| (1..=i32::MAX as u64).contains(&attempt))
        {
            return Err(invalid());
        }
    }
    Ok((
        version,
        json!({
            "record": "event",
            "old_event_id": text(record, "eventId")?,
            "source_system": text(record, "sourceSystem")?,
            "event_type": text(record, "eventType")?,
            "source_time": text(record, "sourceTimeUtc")?,
            "test_id": record["testContext"]["testId"].as_str(),
            "sequence_id": sequence.map(|details| details.0),
            "sequence_revision": sequence.map(|details| details.1),
            "run_id": sequence.map(|details| details.2),
            "recorded_correlation": correlation,
            "action_dispatch": false,
        }),
    ))
}

fn event_receipt(receipt: &Value) -> Result<Value, ProjectError> {
    if receipt["schemaVersion"].as_u64() != Some(1) {
        return Err(invalid());
    }
    let (_, mut summary) = event(&receipt["event"])?;
    digest(receipt, "sourceContentDigest")?;
    let snapshots = receipt["catalogSnapshots"].as_array().ok_or_else(invalid)?;
    for snapshot in snapshots {
        catalog(&snapshot["catalog"])?;
    }
    let expected = match snapshots.len() {
        0 => "UNRESOLVED",
        1 => "RESOLVED",
        _ => "MULTIPLE_CATALOGS",
    };
    if text(receipt, "definitionStatus")? != expected {
        return Err(invalid());
    }
    summary["record"] = json!("event_receipt");
    summary["catalog_status"] = json!(expected);
    summary["catalog_count"] = json!(snapshots.len());
    Ok(summary)
}

pub(super) fn describe(record: &Value) -> Result<(u32, Value), ProjectError> {
    match record["kind"].as_str() {
        Some("AITSNAP_CONTEXT_EXPORT") => {
            if record["schemaVersion"].as_u64() != Some(1) {
                return Err(invalid());
            }
            let exported = record["events"].as_array().ok_or_else(invalid)?;
            let redacted = record["redacted"].as_bool().ok_or_else(invalid)?;
            let mut records = HashSet::new();
            for receipt in exported {
                event_receipt(receipt)?;
                let entry = &receipt["event"];
                if !records.insert((text(entry, "sourceSystem")?, text(entry, "eventId")?)) {
                    return Err(invalid());
                }
            }
            Ok((
                1,
                json!({
                    "record": "context_export",
                    "created_at_utc": text(record, "createdAtUtc")?,
                    "event_count": exported.len(),
                    "recorded_redaction": redacted,
                    "action_dispatch": false,
                }),
            ))
        }
        Some(_) => Err(invalid()),
        None if record.get("event").is_some() => Ok((1, event_receipt(record)?)),
        None if record.get("catalog").is_some() => {
            if record["schemaVersion"].as_u64() != Some(1) {
                return Err(invalid());
            }
            let mut summary = catalog(&record["catalog"])?;
            summary["record"] = json!("catalog_receipt");
            summary["recorded_source_digest"] = json!(digest(record, "measuredSourceDigest")?);
            Ok((1, summary))
        }
        None if record.get("catalogId").is_some() => Ok((1, catalog(record)?)),
        None => event(record),
    }
}
