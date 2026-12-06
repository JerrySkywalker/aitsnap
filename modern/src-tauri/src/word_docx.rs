// SPDX-License-Identifier: Apache-2.0

//! A conservative subset of local, macro-free DOCX for the Word working copy.

use quick_xml::{Reader, XmlVersion, events::Event};
use std::{
    collections::HashSet,
    io::{Cursor, Read, Write},
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

const MAX_ENTRIES: usize = 2048;
const MAX_EXPANDED: u64 = 128 * 1024 * 1024;
const MAX_XML: u64 = 8 * 1024 * 1024;

pub fn restricted_docx(bytes: &[u8]) -> Result<(), ()> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|_| ())?;
    if archive.is_empty() || archive.len() > MAX_ENTRIES {
        return Err(());
    }
    let mut names = HashSet::new();
    let mut expanded = 0u64;
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).map_err(|_| ())?;
        let path = file.name().to_ascii_lowercase();
        let name = path.trim_end_matches('/');
        if file.encrypted()
            || file.is_symlink()
            || !matches!(
                file.compression(),
                CompressionMethod::Stored | CompressionMethod::Deflated
            )
            || name
                .split('/')
                .any(|child| child.is_empty() || matches!(child, "." | ".."))
            || !path
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._/-[]".contains(&byte))
            || !names.insert(name.to_owned())
            || [
                "vbaproject",
                "vbadata",
                "/activex/",
                "/embeddings/",
                "/afchunk",
                "_xmlsignatures",
                "encrypt",
            ]
            .iter()
            .any(|value| name.contains(value))
        {
            return Err(());
        }
        expanded = expanded
            .checked_add(file.size())
            .filter(|size| *size <= MAX_EXPANDED)
            .ok_or(())?;
        let relationships = name.ends_with(".rels");
        let metadata = name.ends_with(".xml");
        if relationships || metadata {
            if file.size() > MAX_XML {
                return Err(());
            }
            let mut xml = Vec::new();
            file.by_ref()
                .take(MAX_XML + 1)
                .read_to_end(&mut xml)
                .map_err(|_| ())?;
            if xml.len() as u64 > MAX_XML || xml.len() as u64 != file.size() {
                return Err(());
            }
            check_xml(&xml, relationships, name == "[content_types].xml")?;
        }
    }
    if !["[content_types].xml", "_rels/.rels", "word/document.xml"]
        .iter()
        .all(|name| names.contains(*name))
    {
        return Err(());
    }
    Ok(())
}

fn check_xml(bytes: &[u8], relationships: bool, content_types: bool) -> Result<(), ()> {
    let input = std::str::from_utf8(bytes)
        .map_err(|_| ())?
        .trim_start_matches('\u{feff}');
    let mut reader = Reader::from_str(input);
    let mut main_content_type = false;
    loop {
        match reader.read_event().map_err(|_| ())? {
            Event::Start(tag) | Event::Empty(tag) => {
                let tag_name = tag.local_name();
                if matches!(
                    tag_name.as_ref(),
                    "instrText"
                        | "fldSimple"
                        | "attachedTemplate"
                        | "altChunk"
                        | "object"
                        | "control"
                        | "updateFields"
                        | "subDoc"
                        | "writeProtection"
                        | "documentProtection"
                ) {
                    return Err(());
                }
                for attribute in tag.attributes() {
                    let attribute = attribute.map_err(|_| ())?;
                    if relationships {
                        let value = attribute
                            .normalized_value(XmlVersion::Implicit1_0)
                            .map_err(|_| ())?;
                        if attribute.key.local_name().as_ref() == "TargetMode"
                            && value.as_ref() != "Internal"
                        {
                            return Err(());
                        }
                        if attribute.key.local_name().as_ref() == "Target"
                            && (value.starts_with("//")
                                || value.split('/').any(|part| part == "..")
                                || value.bytes().any(|byte| {
                                    b":\\%?#".contains(&byte) || byte.is_ascii_control()
                                }))
                        {
                            return Err(());
                        }
                    }
                    if content_types && attribute.key.local_name().as_ref() == "ContentType" {
                        let value = attribute
                            .normalized_value(XmlVersion::Implicit1_0)
                            .map_err(|_| ())?;
                        let value = value.to_ascii_lowercase();
                        if [
                            "macroenabled",
                            "vbaproject",
                            "vbadata",
                            "activex",
                            "oleobject",
                            "digital-signature",
                        ]
                        .iter()
                        .any(|kind| value.contains(kind))
                        {
                            return Err(());
                        }
                        main_content_type |= value
                            == "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
                    }
                }
            }
            Event::Decl(decl) if decl.version().map_err(|_| ())?.as_ref() != "1.0" => {
                return Err(());
            }
            Event::DocType(_) | Event::PI(_) => return Err(()),
            Event::Eof => break,
            _ => {}
        }
    }
    if content_types && !main_content_type {
        return Err(());
    }
    Ok(())
}

pub fn blank_docx() -> Result<Vec<u8>, ()> {
    let mut output = ZipWriter::new(Cursor::new(Vec::new()));
    let parts = [
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
        ),
        (
            "word/document.xml",
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p/><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#,
        ),
    ];
    for (name, body) in parts {
        output
            .start_file(
                name,
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
            )
            .map_err(|_| ())?;
        output.write_all(body.as_bytes()).map_err(|_| ())?;
    }
    Ok(output.finish().map_err(|_| ())?.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_round_trips_and_unknown_zip_is_rejected() {
        let document = blank_docx().unwrap();
        assert_eq!(restricted_docx(&document), Ok(()));
        assert_eq!(restricted_docx(b"not a package"), Err(()));
    }

    #[test]
    fn deflated_docx_parts_are_decoded() {
        let seed = blank_docx().unwrap();
        let mut read = ZipArchive::new(Cursor::new(seed)).unwrap();
        let mut output = ZipWriter::new(Cursor::new(Vec::new()));
        for index in 0..read.len() {
            let mut part = read.by_index(index).unwrap();
            output
                .start_file(
                    part.name(),
                    SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
                )
                .unwrap();
            std::io::copy(&mut part, &mut output).unwrap();
        }
        assert_eq!(
            restricted_docx(&output.finish().unwrap().into_inner()),
            Ok(())
        );
    }

    #[test]
    fn signatures_and_document_protection_fail_closed() {
        let seed = blank_docx().unwrap();
        let mut signed = ZipWriter::new_append(Cursor::new(seed)).unwrap();
        signed
            .start_file("_xmlsignatures/sig1.xml", SimpleFileOptions::default())
            .unwrap();
        signed.write_all(b"<Signature/>").unwrap();
        assert_eq!(
            restricted_docx(&signed.finish().unwrap().into_inner()),
            Err(())
        );
        for element in ["writeProtection", "documentProtection"] {
            assert_eq!(
                check_xml(format!("<{element}/>").as_bytes(), false, false),
                Err(())
            );
        }
    }

    #[test]
    fn external_references_and_active_parts_fail_closed() {
        for value in [
            "https://example.invalid/template",
            r"\\server\doc",
            "../../other",
            "a%3Ab",
        ] {
            let body = format!(r#"<Relationship Target="{value}"/>"#);
            assert_eq!(check_xml(body.as_bytes(), true, false), Err(()));
        }
        assert_eq!(
            check_xml(
                br#"<Relationship TargetMode="External" Target="https://example.invalid/"/>"#,
                true,
                false
            ),
            Err(())
        );
        assert_eq!(
            check_xml(b"<!DOCTYPE foreign SYSTEM 'none'><local/>", false, false),
            Err(())
        );
        assert_eq!(
            check_xml(
                br#"<w:instrText xmlns:w="urn:test">field</w:instrText>"#,
                false,
                false
            ),
            Err(())
        );
        let macro_type =
            br#"<Override ContentType="application/vnd.ms-word.document.macroEnabled.main+xml"/>"#;
        assert_eq!(check_xml(macro_type, false, true), Err(()));
    }
}
