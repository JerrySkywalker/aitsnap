// SPDX-License-Identifier: Apache-2.0

use super::{
    ImportReceipt, MAX_DOCUMENT_BYTES, settings::verified_settings, verified_artifact_path,
    verify_migrated_original,
};
use crate::{ProjectError, Workspace, storage};
use serde::Serialize;
use serde_json::Value;
use std::ffi::OsStr;

const TOKENS: [&str; 12] = [
    "datetime", "sequence", "region", "number", "profile", "test", "device", "station", "operator",
    "run", "step", "command",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LegacyOriginalFormat {
    Png,
    Jpeg,
    Bmp,
}

impl LegacyOriginalFormat {
    fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::Bmp => "bmp",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LegacyOriginalNameIssue {
    MissingTemplate,
    CaptureContextRequired,
    UnsupportedTemplate,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyOriginalExportPreview {
    pub format: LegacyOriginalFormat,
    pub suggested_name: String,
    pub name_issue: Option<LegacyOriginalNameIssue>,
}

pub(super) fn project_original_export(document: &Value) -> Option<LegacyOriginalExportPreview> {
    let format = match document.get("format").and_then(Value::as_str)? {
        "PNG" => LegacyOriginalFormat::Png,
        "JPEG" => LegacyOriginalFormat::Jpeg,
        "BMP" => LegacyOriginalFormat::Bmp,
        _ => return None,
    };
    let stem = document.get("filenameTemplate").map_or(
        Err(LegacyOriginalNameIssue::MissingTemplate),
        |value| {
            value
                .as_str()
                .ok_or(LegacyOriginalNameIssue::UnsupportedTemplate)
                .and_then(literal_stem)
        },
    );
    let name_issue = stem.as_ref().err().copied();
    let suggested_name = format!("{}.{}", stem.unwrap_or("capture"), format.extension());
    Some(LegacyOriginalExportPreview {
        format,
        suggested_name,
        name_issue,
    })
}

impl Workspace {
    /// Resolve an approved archived setting for one explicit native Save As.
    pub fn legacy_original_export_suggestion(
        &self,
        source: &super::LegacySettingsSource,
        id: &str,
        digest: &str,
    ) -> Result<Option<LegacyOriginalExportPreview>, ProjectError> {
        let archive = self.root.child(OsStr::new("legacy"), false)?;
        let receipt: ImportReceipt = archive.read_json("receipt.json", MAX_DOCUMENT_BYTES)?;
        let mut suggestion = verified_settings(&archive, &receipt, source)?.original_export;
        if let Some(naming) = &mut suggestion
            && naming.name_issue == Some(LegacyOriginalNameIssue::CaptureContextRequired)
            && let Some(name) =
                imported_basename(self, &archive, &receipt, id, digest, naming.format)?
        {
            naming.suggested_name = name;
            naming.name_issue = None;
        }
        Ok(suggestion)
    }
}

fn imported_basename(
    workspace: &Workspace,
    archive: &storage::Directory,
    receipt: &ImportReceipt,
    id: &str,
    digest: &str,
    format: LegacyOriginalFormat,
) -> Result<Option<String>, ProjectError> {
    let invalid = || ProjectError::Integrity("selected original legacy import binding is invalid");
    let mut candidates = receipt
        .artifacts
        .iter()
        .enumerate()
        .filter(|(_, artifact)| artifact.modern_asset_id.as_deref() == Some(id));
    let Some((ordinal, artifact)) = candidates.next() else {
        return Ok(None);
    };
    if candidates.next().is_some()
        || artifact.kind != "ORIGINAL"
        || artifact.modern_sha256.as_deref() != Some(digest)
    {
        return Err(invalid());
    }
    let relative = verified_artifact_path(archive, receipt, Some(ordinal))?.ok_or_else(invalid)?;
    if !artifact.source_digest_was_declared {
        return Ok(None);
    }
    let record = verify_migrated_original(archive, artifact, workspace, id, digest)?;
    let region = artifact.region_id.as_deref().ok_or_else(invalid)?;
    let expected_context = format!("Legacy batch {} / {region}", artifact.batch_id);
    // The import keeps a display label, so equal pixels cannot disambiguate aliases.
    let ambiguous_context = receipt
        .artifacts
        .iter()
        .filter(|candidate| {
            candidate.kind == "ORIGINAL"
                && candidate.modern_sha256.as_deref() == Some(digest)
                && candidate
                    .region_id
                    .as_deref()
                    .is_some_and(|candidate_region| {
                        format!("Legacy batch {} / {candidate_region}", candidate.batch_id)
                            == expected_context
                    })
        })
        .nth(1)
        .is_some();
    if record.context != expected_context || ambiguous_context {
        return Err(invalid());
    }
    Ok(safe_historical_basename(&relative, format).map(str::to_owned))
}

fn safe_historical_basename(relative: &str, format: LegacyOriginalFormat) -> Option<&str> {
    let mut basename = None;
    for component in relative.split(['/', '\\']) {
        storage::validate_component(OsStr::new(component)).ok()?;
        basename = Some(component);
    }
    let basename = basename?;
    let (stem, extension) = basename.rsplit_once('.')?;
    let matches_format = extension.eq_ignore_ascii_case(format.extension())
        || (format == LegacyOriginalFormat::Jpeg && extension.eq_ignore_ascii_case("jpg"));
    if !matches_format {
        return None;
    }
    literal_stem(stem).ok()?;
    Some(basename)
}

fn literal_stem(template: &str) -> Result<&str, LegacyOriginalNameIssue> {
    use LegacyOriginalNameIssue::{CaptureContextRequired, UnsupportedTemplate};

    // Follow the legacy brace grammar and known names, but do not claim
    // capture-time context when the saved original lacks those typed fields.
    if template.len() > 100 {
        return Err(UnsupportedTemplate);
    }
    let mut rest = template;
    let mut has_tokens = false;
    while let Some((prefix, token_and_tail)) = rest.split_once('{') {
        let (token, tail) = token_and_tail.split_once('}').ok_or(UnsupportedTemplate)?;
        if prefix.contains('}') || !TOKENS.contains(&token) {
            return Err(UnsupportedTemplate);
        }
        has_tokens = true;
        rest = tail;
    }
    if rest.contains('}') {
        return Err(UnsupportedTemplate);
    }
    if has_tokens {
        return Err(CaptureContextRequired);
    }

    // Use only forms that legacy safeSegment leaves byte-exact and the
    // existing workspace destination component validator accepts.
    let visibly_literal = !template.starts_with(['.', ' '])
        && template.chars().all(|character| {
            character.is_alphanumeric() || matches!(character, ' ' | '-' | '_' | '.')
        });
    if !visibly_literal || storage::validate_component(OsStr::new(template)).is_err() {
        return Err(UnsupportedTemplate);
    }
    Ok(template)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn historical_basename_accepts_only_safe_matching_windows_components() {
        assert_eq!(
            safe_historical_basename(r"trusted\2024/Owned Run 37.PNG", LegacyOriginalFormat::Png),
            Some("Owned Run 37.PNG")
        );
        assert_eq!(
            safe_historical_basename("region/复验.第2组.jpg", LegacyOriginalFormat::Jpeg),
            Some("复验.第2组.jpg")
        );
        for relative in [
            "../ok.png",
            "sub/../ok.png",
            "sub/./ok.png",
            "/ok.png",
            r"C:\ok.png",
            r"\\server\folder\ok.png",
            "double//ok.png",
            "folder/aux.png",
            "con/ok.png",
            "sub/word:ads.png",
            "empty/",
            "folder/.png",
            "folder/ok .png",
            "folder/ok.jpg",
            "folder/ok.png ",
            "folder/\u{202e}ok.png",
        ] {
            assert_eq!(
                safe_historical_basename(relative, LegacyOriginalFormat::Png),
                None,
                "unexpected basename for {relative:?}"
            );
        }
    }

    #[test]
    fn qt_unchanged_literals_and_each_archived_codec_are_exact_suggestions() {
        for (format, expected) in [
            ("PNG", "Audit 01.png"),
            ("JPEG", "Audit 01.jpeg"),
            ("BMP", "Audit 01.bmp"),
        ] {
            let result =
                project_original_export(&json!({"format":format,"filenameTemplate":"Audit 01"}))
                    .unwrap();
            assert_eq!(result.suggested_name, expected);
            assert_eq!(result.name_issue, None);
        }
        let text = "复验.第2组";
        let result =
            project_original_export(&json!({"format":"PNG","filenameTemplate":text})).unwrap();
        assert_eq!(result.suggested_name, "复验.第2组.png");
        assert_eq!(result.name_issue, None);
    }

    #[test]
    fn known_context_and_invalid_or_unsafe_templates_keep_only_valid_format() {
        for token in TOKENS {
            let result = project_original_export(
                &json!({"format":"JPEG","filenameTemplate":format!("case-{{{token}}}")}),
            )
            .unwrap();
            assert_eq!(result.suggested_name, "capture.jpeg");
            assert_eq!(
                result.name_issue,
                Some(LegacyOriginalNameIssue::CaptureContextRequired)
            );
        }
        for template in [
            "{unknown}",
            "{test",
            "test}",
            "{}",
            "{{test}}",
            "../folder",
            "D:\\outside",
            "report. ",
            "COM1",
            "COM0",
            "aux.txt",
            "a\u{202e}b",
            "",
        ] {
            let result =
                project_original_export(&json!({"format":"BMP","filenameTemplate":template}))
                    .unwrap();
            assert_eq!(result.suggested_name, "capture.bmp");
            assert_eq!(
                result.name_issue,
                Some(LegacyOriginalNameIssue::UnsupportedTemplate)
            );
        }
        for document in [
            json!({"format":"PNG","filenameTemplate":7}),
            json!({"format":"PNG","filenameTemplate":"x".repeat(101)}),
        ] {
            assert_eq!(
                project_original_export(&document).unwrap().name_issue,
                Some(LegacyOriginalNameIssue::UnsupportedTemplate)
            );
        }
        assert_eq!(
            project_original_export(&json!({"format":"PNG"}))
                .unwrap()
                .name_issue,
            Some(LegacyOriginalNameIssue::MissingTemplate)
        );
        assert!(
            project_original_export(&json!({"format":"JPG","filenameTemplate":"plain"})).is_none()
        );
        assert!(project_original_export(&json!({"filenameTemplate":"plain"})).is_none());
    }
}
