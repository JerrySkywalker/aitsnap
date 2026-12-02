// SPDX-License-Identifier: Apache-2.0

use crate::storage;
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
