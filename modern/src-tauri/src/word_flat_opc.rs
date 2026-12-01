// SPDX-License-Identifier: Apache-2.0

//! Materialize the complete bounded Flat OPC export from the owned Word document.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use quick_xml::{
    Reader, Writer, XmlVersion,
    events::{BytesEnd, BytesStart, Event},
    name::{Namespace, ResolveResult},
    reader::NsReader,
};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet},
    io::{Cursor, Read, Write},
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

const PACKAGE_NAMESPACE: &str = "http://schemas.microsoft.com/office/2006/xmlPackage";
const TYPES_NAMESPACE: Namespace<'static> =
    Namespace("http://schemas.openxmlformats.org/package/2006/content-types");
const MAX_OUTER_NAMESPACES: usize = 64;
const REL_NAMESPACE: Namespace<'static> =
    Namespace("http://schemas.openxmlformats.org/package/2006/relationships");
const REL_TYPE: &str = "application/vnd.openxmlformats-package.relationships+xml";
const MAIN_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
const ROOT_RELS: &str = "_rels/.rels";
const MAIN: &str = "word/document.xml";
const MAX_PARTS: usize = 2047;
const MAX_XML_PART: usize = 8 * 1024 * 1024;
const MAX_XML_DEPTH: usize = 128;
pub const MAX_FLAT_UNITS: usize = 48 * 1024 * 1024;
const MAX_FLAT_BYTES: usize = 96 * 1024 * 1024;

struct Part<'a> {
    name: String,
    kind: String,
    contents: Cow<'a, [u8]>,
}

type Xml<'a> = Reader<&'a [u8]>;
type Namespaces = BTreeMap<String, String>;

pub fn materialize(flat: &str, original: &[u8], maximum: usize) -> Result<Vec<u8>, ()> {
    if flat.is_empty() || flat.len() > MAX_FLAT_BYTES || flat.chars().any(|ch| !legal_xml_char(ch))
    {
        return Err(());
    }
    let mut xml = Reader::from_str(flat.trim_start_matches('\u{feff}'));
    // Keep offsets on the exact string supplied to Reader.
    let flat = flat.trim_start_matches('\u{feff}');
    let root = package_root(&mut xml)?;
    let (prefix, outer_namespaces) = package_scope(&root)?;
    let part_name = format!("{prefix}:part");
    let mut parts = Vec::new();
    let mut names = HashSet::new();
    let mut total = 0usize;
    loop {
        match significant(&mut xml)? {
            Event::Start(part) if part.name().as_ref() == part_name => {
                if parts.len() == MAX_PARTS {
                    return Err(());
                }
                let part = parse_part(&mut xml, &part, flat, &prefix, &outer_namespaces)?;
                if !names.insert(part.name.to_ascii_lowercase()) {
                    return Err(());
                }
                total = total.checked_add(part.contents.len()).ok_or(())?;
                // Stored ZIP parts provide a bounded, exact copy of the export.
                if total > maximum {
                    return Err(());
                }
                parts.push(part);
            }
            Event::End(end) if end.name() == root.name() => break,
            _ => return Err(()),
        }
    }
    if !matches!(significant(&mut xml)?, Event::Eof) {
        return Err(());
    }
    if !parts
        .iter()
        .any(|part| part.name == MAIN && part.kind == MAIN_TYPE)
        || !parts
            .iter()
            .any(|part| part.name == ROOT_RELS && part.kind == REL_TYPE)
    {
        return Err(());
    }
    let mut exported_relationships = HashMap::new();
    for part in &parts {
        if part.kind == REL_TYPE {
            exported_relationships.insert(
                part.name.to_ascii_lowercase(),
                read_relationships(&part.name, &part.contents, &names)?,
            );
        }
    }
    preserve_input_parts(original, &parts, &exported_relationships)?;
    let mut output = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    output
        .start_file("[Content_Types].xml", options)
        .map_err(|_| ())?;
    output.write_all(&content_types(&parts)?).map_err(|_| ())?;
    for part in parts {
        output.start_file(part.name, options).map_err(|_| ())?;
        output.write_all(&part.contents).map_err(|_| ())?;
    }
    let bytes = output.finish().map_err(|_| ())?.into_inner();
    if bytes.len() > maximum {
        return Err(());
    }
    super::word_docx::restricted_docx(&bytes)?;
    Ok(bytes)
}

fn significant<'a>(xml: &mut Xml<'a>) -> Result<Event<'a>, ()> {
    loop {
        match xml.read_event().map_err(|_| ())? {
            Event::Text(text) if text.xml_content(XmlVersion::Implicit1_0).trim().is_empty() => (),
            other => return Ok(other),
        }
    }
}

fn package_root<'a>(xml: &mut Xml<'a>) -> Result<BytesStart<'a>, ()> {
    let mut token = significant(xml)?;
    if let Event::Decl(declaration) = token {
        if declaration.version().map_err(|_| ())?.as_ref() != "1.0" {
            return Err(());
        }
        token = significant(xml)?;
    }
    if let Event::PI(instruction) = token {
        if instruction.target() != "mso-application"
            || instruction.content().trim() != r#"progid="Word.Document""#
        {
            return Err(());
        }
        token = significant(xml)?;
    }
    match token {
        Event::Start(root) => Ok(root),
        _ => Err(()),
    }
}

fn package_scope(root: &BytesStart<'_>) -> Result<(String, Namespaces), ()> {
    let name = root.name();
    let prefix = name.as_ref().strip_suffix(":package").ok_or(())?;
    if prefix.is_empty() || prefix.len() > 24 || !prefix.bytes().all(|c| c.is_ascii_alphabetic()) {
        return Err(());
    }
    let namespaces = wrapper_namespaces(root, Namespaces::new())?;
    require_package_binding(&namespaces, prefix)?;
    Ok((prefix.to_string(), namespaces))
}

fn is_namespace(key: &str) -> bool {
    key == "xmlns" || key.starts_with("xmlns:")
}

fn set_namespace(namespaces: &mut Namespaces, key: &str, value: &str) -> Result<(), ()> {
    if key.len() > 96 || value.len() > 1024 {
        return Err(());
    }
    namespaces.insert(key.to_owned(), value.to_owned());
    if namespaces.len() > MAX_OUTER_NAMESPACES {
        return Err(());
    }
    Ok(())
}

fn wrapper_namespaces(tag: &BytesStart<'_>, mut namespaces: Namespaces) -> Result<Namespaces, ()> {
    for attr in tag.attributes() {
        let attr = attr.map_err(|_| ())?;
        let key = attr.key.as_ref();
        if !is_namespace(key) {
            return Err(());
        }
        let value = attr
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|_| ())?;
        set_namespace(&mut namespaces, key, &value)?;
    }
    Ok(namespaces)
}

fn require_package_binding(namespaces: &Namespaces, prefix: &str) -> Result<(), ()> {
    (namespaces
        .get(&format!("xmlns:{prefix}"))
        .map(String::as_str)
        == Some(PACKAGE_NAMESPACE))
    .then_some(())
    .ok_or(())
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 240
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c))
        && !name.split('/').any(|part| matches!(part, "" | "." | ".."))
}

fn parse_part<'a>(
    xml: &mut Xml<'a>,
    part: &BytesStart<'_>,
    flat: &'a str,
    prefix: &str,
    outer_namespaces: &Namespaces,
) -> Result<Part<'a>, ()> {
    let mut namespaces = outer_namespaces.clone();
    let expected = |leaf: &str| format!("{prefix}:{leaf}");
    let mut name = None;
    let mut kind = None;
    let mut compression = None;
    for attribute in part.attributes() {
        let attribute = attribute.map_err(|_| ())?;
        let value = attribute
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|_| ())?;
        match attribute.key.as_ref() {
            key if is_namespace(key) => set_namespace(&mut namespaces, key, &value)?,
            key if key == expected("name") => name = value.strip_prefix('/').map(str::to_owned),
            key if key == expected("contentType") => kind = Some(value.into_owned()),
            key if key == expected("compression") && value.as_ref() == "store" => {
                compression = Some(())
            }
            _ => return Err(()),
        }
    }
    let name = name.filter(|value| valid_name(value)).ok_or(())?;
    let kind = kind
        .filter(|value| {
            value.len() <= 160
                && value
                    .split_once('/')
                    .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('/'))
                && value
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"./+-_".contains(&c))
        })
        .ok_or(())?;
    if name.ends_with(".rels") != (kind == REL_TYPE) {
        return Err(());
    }
    let Event::Start(data) = significant(xml)? else {
        return Err(());
    };
    require_package_binding(&namespaces, prefix)?;
    let namespaces = wrapper_namespaces(&data, namespaces)?;
    require_package_binding(&namespaces, prefix)?;
    let span = xml.read_to_end(data.name()).map_err(|_| ())?;
    let body = flat
        .get(span.start as usize..span.end as usize)
        .ok_or(())?
        .trim();
    let contents = match data.name().as_ref() {
        key if key == expected("xmlData") && kind.ends_with("xml") && compression.is_none() => {
            let standalone = standalone_xml(body, &namespaces)?;
            check_xml(std::str::from_utf8(&standalone).map_err(|_| ())?)?;
            standalone
        }
        key if key == expected("binaryData") && !kind.ends_with("xml") => {
            let compact: Vec<_> = body
                .bytes()
                .filter(|byte| !byte.is_ascii_whitespace())
                .collect();
            Cow::Owned(STANDARD.decode(compact).map_err(|_| ())?)
        }
        _ => return Err(()),
    };
    if !matches!(significant(xml)?, Event::End(end) if end.name() == part.name()) {
        return Err(());
    }
    Ok(Part {
        name,
        kind,
        contents,
    })
}

fn standalone_xml<'a>(body: &'a str, inherited: &Namespaces) -> Result<Cow<'a, [u8]>, ()> {
    if body.len() > MAX_XML_PART {
        return Err(());
    }
    let mut reader = Reader::from_str(body);
    loop {
        let before = reader.buffer_position() as usize;
        match reader.read_event().map_err(|_| ())? {
            event @ (Event::Start(_) | Event::Empty(_)) => {
                let (mut root, empty) = match event {
                    Event::Start(root) => (root, false),
                    Event::Empty(root) => (root, true),
                    _ => unreachable!(),
                };
                let after = reader.buffer_position() as usize;
                let local: HashSet<_> = root
                    .attributes()
                    .map(|attr| {
                        attr.map(|attr| attr.key.as_ref().to_owned())
                            .map_err(|_| ())
                    })
                    .collect::<Result<_, _>>()?;
                let mut additions = inherited
                    .iter()
                    .filter(|(key, _)| !local.contains(*key))
                    .peekable();
                if additions.peek().is_none() {
                    return Ok(Cow::Borrowed(body.as_bytes()));
                }
                for (key, value) in additions {
                    root.push_attribute((key.as_str(), value.as_str()));
                }
                let mut writer = Writer::new(Vec::with_capacity(body.len()));
                writer
                    .get_mut()
                    .extend_from_slice(&body.as_bytes()[..before]);
                writer
                    .write_event(if empty {
                        Event::Empty(root)
                    } else {
                        Event::Start(root)
                    })
                    .map_err(|_| ())?;
                writer
                    .get_mut()
                    .extend_from_slice(&body.as_bytes()[after..]);
                return Ok(Cow::Owned(writer.into_inner()));
            }
            Event::Comment(_) => (),
            Event::Text(text) if text.xml_content(XmlVersion::Implicit1_0).trim().is_empty() => (),
            _ => return Err(()),
        }
    }
}

fn legal_xml_char(ch: char) -> bool {
    matches!(ch as u32, 9 | 10 | 13 | 0x20..=0xd7ff | 0xe000..=0xfffd | 0x10000..=0x10ffff)
}

fn check_xml(body: &str) -> Result<(), ()> {
    if body.is_empty() || body.len() > MAX_XML_PART {
        return Err(());
    }
    let mut reader = NsReader::from_str(body);
    let mut depth = 0usize;
    let mut root_seen = false;
    loop {
        match reader.read_event().map_err(|_| ())? {
            event @ (Event::Start(_) | Event::Empty(_)) => {
                let (start, nested) = match event {
                    Event::Start(start) => (start, true),
                    Event::Empty(start) => (start, false),
                    _ => unreachable!(),
                };
                if depth == 0 && std::mem::replace(&mut root_seen, true) {
                    return Err(());
                }
                if nested {
                    depth += 1;
                    if depth > MAX_XML_DEPTH {
                        return Err(());
                    }
                }
                if matches!(
                    reader.resolver().resolve_element(start.name()).0,
                    ResolveResult::Unknown(_)
                ) {
                    return Err(());
                }
                for attr in start.attributes() {
                    let attr = attr.map_err(|_| ())?;
                    if !attr.key.as_ref().starts_with("xmlns:")
                        && matches!(
                            reader.resolver().resolve_attribute(attr.key).0,
                            ResolveResult::Unknown(_)
                        )
                    {
                        return Err(());
                    }
                }
            }
            Event::End(_) => depth = depth.checked_sub(1).ok_or(())?,
            Event::Text(text)
                if depth == 0 && !text.xml_content(XmlVersion::Implicit1_0).trim().is_empty() =>
            {
                return Err(());
            }
            Event::DocType(_) | Event::PI(_) | Event::Decl(_) => return Err(()),
            Event::CData(_) if depth == 0 => return Err(()),
            Event::GeneralRef(reference) => {
                if depth == 0
                    || (!matches!(&*reference, "lt" | "gt" | "amp" | "apos" | "quot")
                        && !reference
                            .resolve_char_ref()
                            .map_err(|_| ())?
                            .is_some_and(legal_xml_char))
                {
                    return Err(());
                }
            }
            Event::Eof => {
                return if root_seen && depth == 0 {
                    Ok(())
                } else {
                    Err(())
                };
            }
            _ => {}
        }
    }
}

type Relationships = HashMap<String, (String, String)>;

fn preserve_input_parts(
    original: &[u8],
    exported: &[Part<'_>],
    exported_relationships: &HashMap<String, Relationships>,
) -> Result<(), ()> {
    let mut input = ZipArchive::new(Cursor::new(original)).map_err(|_| ())?;
    let names: HashSet<_> = input.file_names().map(str::to_ascii_lowercase).collect();
    let parts: HashMap<_, _> = exported
        .iter()
        .map(|part| (part.name.to_ascii_lowercase(), part))
        .collect();
    let manifest = read_bounded_xml(input.by_name("[Content_Types].xml").map_err(|_| ())?)?;
    let types = read_content_types(&manifest)?;
    for index in 0..input.len() {
        let original_part = input.by_index(index).map_err(|_| ())?;
        let name = original_part.name().to_ascii_lowercase();
        if original_part.is_dir() || name == "[content_types].xml" {
            continue;
        }
        let exported_part = parts.get(&name).ok_or(())?;
        let kind = types.for_part(&name).ok_or(())?;
        if !kind.eq_ignore_ascii_case(&exported_part.kind) {
            return Err(());
        }
        if kind.eq_ignore_ascii_case(REL_TYPE) {
            let original_name = original_part.name().to_owned();
            let original_xml = read_bounded_xml(original_part)?;
            let original_relationships = read_relationships(&original_name, &original_xml, &names)?;
            let exported_relationships = exported_relationships.get(&name).ok_or(())?;
            if original_relationships
                .iter()
                .any(|(id, relation)| exported_relationships.get(id) != Some(relation))
            {
                return Err(());
            }
        } else if !kind.to_ascii_lowercase().ends_with("xml") {
            if original_part.size() != exported_part.contents.len() as u64 {
                return Err(());
            }
            verify_binary(original_part, &exported_part.contents)?;
        }
    }
    Ok(())
}

fn read_bounded_xml(file: impl Read) -> Result<Vec<u8>, ()> {
    let mut bytes = Vec::new();
    file.take(MAX_XML_PART as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    (bytes.len() <= MAX_XML_PART).then_some(bytes).ok_or(())
}

fn verify_binary(mut original: impl Read, exported: &[u8]) -> Result<(), ()> {
    let mut buffer = [0; 8192];
    for chunk in exported.chunks(buffer.len()) {
        original
            .read_exact(&mut buffer[..chunk.len()])
            .map_err(|_| ())?;
        if buffer[..chunk.len()] != *chunk {
            return Err(());
        }
    }
    if original.read(&mut buffer[..1]).map_err(|_| ())? != 0 {
        return Err(());
    }
    Ok(())
}

#[derive(Default)]
struct ContentTypes {
    defaults: HashMap<String, String>,
    overrides: HashMap<String, String>,
}

impl ContentTypes {
    fn for_part(&self, part: &str) -> Option<&str> {
        self.overrides
            .get(part)
            .or_else(|| {
                part.rsplit_once('.')
                    .and_then(|(_, extension)| self.defaults.get(extension))
            })
            .map(String::as_str)
    }
}

fn read_content_types(bytes: &[u8]) -> Result<ContentTypes, ()> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| ())?
        .trim_start_matches('\u{feff}');
    let mut reader = NsReader::from_str(text);
    let mut types = ContentTypes::default();
    let mut in_root = false;
    let mut closed = false;
    let mut in_entry = false;
    loop {
        let (namespace, token) = reader.read_resolved_event().map_err(|_| ())?;
        match token {
            Event::Decl(_) if !in_root => (),
            Event::Start(root)
                if !in_root
                    && namespace == ResolveResult::Bound(TYPES_NAMESPACE)
                    && root.local_name().as_ref() == "Types" =>
            {
                in_root = true
            }
            Event::End(end)
                if in_entry && matches!(end.local_name().as_ref(), "Default" | "Override") =>
            {
                in_entry = false
            }
            Event::End(end)
                if in_root && !in_entry && !closed && end.local_name().as_ref() == "Types" =>
            {
                closed = true
            }
            token @ (Event::Start(_) | Event::Empty(_))
                if in_root
                    && !in_entry
                    && !closed
                    && namespace == ResolveResult::Bound(TYPES_NAMESPACE) =>
            {
                let tag = match token {
                    Event::Start(tag) => {
                        in_entry = true;
                        tag
                    }
                    Event::Empty(tag) => tag,
                    _ => unreachable!(),
                };
                let local = tag.local_name();
                let (key_column, entries) = match local.as_ref() {
                    "Default" => ("Extension", &mut types.defaults),
                    "Override" => ("PartName", &mut types.overrides),
                    _ => return Err(()),
                };
                let mut key = None;
                let mut kind = None;
                for attr in tag.attributes() {
                    let attr = attr.map_err(|_| ())?;
                    let value = attr
                        .normalized_value(XmlVersion::Implicit1_0)
                        .map_err(|_| ())?;
                    match attr.key.as_ref() {
                        name if name == key_column => key = Some(value.into_owned()),
                        "ContentType" => kind = Some(value.into_owned()),
                        _ => return Err(()),
                    }
                }
                let key = key.ok_or(())?;
                let key = if key_column == "PartName" {
                    key.strip_prefix('/')
                        .filter(|name| valid_name(name))
                        .ok_or(())?
                } else {
                    if key.is_empty()
                        || key.len() > 24
                        || !key.bytes().all(|byte| byte.is_ascii_alphanumeric())
                    {
                        return Err(());
                    }
                    &key
                };
                let kind = kind
                    .filter(|kind| !kind.is_empty() && kind.len() <= 160)
                    .ok_or(())?;
                if entries.insert(key.to_ascii_lowercase(), kind).is_some() {
                    return Err(());
                }
            }
            Event::Text(space) if space.xml_content(XmlVersion::Implicit1_0).trim().is_empty() => {
                ()
            }
            Event::Comment(_) => (),
            Event::Eof if closed => return Ok(types),
            _ => return Err(()),
        }
    }
}

fn read_relationships(
    part_name: &str,
    contents: &[u8],
    names: &HashSet<String>,
) -> Result<Relationships, ()> {
    let is_top = part_name == ROOT_RELS;
    let base = if is_top {
        ""
    } else {
        let (base, rel_name) = part_name.rsplit_once("_rels/").ok_or(())?;
        let source = rel_name.strip_suffix(".rels").ok_or(())?;
        if (!base.is_empty() && !base.ends_with('/'))
            || source.contains('/')
            || source.is_empty()
            || !names.contains(&format!("{base}{source}").to_ascii_lowercase())
        {
            return Err(());
        }
        base
    };
    let text = std::str::from_utf8(contents)
        .map_err(|_| ())?
        .trim_start_matches('\u{feff}');
    let mut xml = NsReader::from_str(text);
    let mut seen_root = false;
    let mut closed = false;
    let mut in_relationship = false;
    let mut relationships = Relationships::new();
    let mut main = 0;
    loop {
        let (namespace, event) = xml.read_resolved_event().map_err(|_| ())?;
        match event {
            Event::Decl(_) if !seen_root => (),
            Event::Start(tag)
                if !seen_root
                    && namespace == ResolveResult::Bound(REL_NAMESPACE)
                    && tag.local_name().as_ref() == "Relationships" =>
            {
                seen_root = true
            }
            Event::Empty(tag)
                if !seen_root
                    && namespace == ResolveResult::Bound(REL_NAMESPACE)
                    && tag.local_name().as_ref() == "Relationships" =>
            {
                seen_root = true;
                closed = true;
            }
            Event::End(tag)
                if !in_relationship
                    && seen_root
                    && !closed
                    && tag.local_name().as_ref() == "Relationships" =>
            {
                closed = true
            }
            Event::End(tag) if in_relationship && tag.local_name().as_ref() == "Relationship" => {
                in_relationship = false;
            }
            event @ (Event::Start(_) | Event::Empty(_))
                if seen_root
                    && !closed
                    && !in_relationship
                    && namespace == ResolveResult::Bound(REL_NAMESPACE) =>
            {
                let tag = match event {
                    Event::Start(tag) => {
                        in_relationship = true;
                        tag
                    }
                    Event::Empty(tag) => tag,
                    _ => unreachable!(),
                };
                if tag.local_name().as_ref() != "Relationship" {
                    return Err(());
                }
                let mut id = None;
                let mut kind = None;
                let mut target = None;
                for attr in tag.attributes() {
                    let attr = attr.map_err(|_| ())?;
                    let value = attr
                        .normalized_value(XmlVersion::Implicit1_0)
                        .map_err(|_| ())?;
                    match attr.key.as_ref() {
                        "Id" => id = Some(value.into_owned()),
                        "Type" => kind = Some(value.into_owned()),
                        "Target" => target = Some(value.into_owned()),
                        "TargetMode" if value.as_ref() == "Internal" => (),
                        _ => return Err(()),
                    }
                }
                let id = id
                    .filter(|value| !value.is_empty() && value.len() <= 128)
                    .ok_or(())?;
                let kind = kind
                    .filter(|value| !value.is_empty() && value.len() <= 256)
                    .ok_or(())?;
                let target = target.ok_or(())?;
                let name = target
                    .strip_prefix('/')
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("{base}{target}"));
                if !valid_name(&name) || !names.contains(&name.to_ascii_lowercase()) {
                    return Err(());
                }
                if is_top
                    && matches!(
                        kind.as_str(),
                        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument"
                            | "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument"
                    )
                {
                    if name != MAIN {
                        return Err(());
                    }
                    main += 1;
                }
                if relationships
                    .insert(id, (kind, name.to_ascii_lowercase()))
                    .is_some()
                {
                    return Err(());
                }
            }
            Event::Text(text) if text.xml_content(XmlVersion::Implicit1_0).trim().is_empty() => (),
            Event::Comment(_) => (),
            Event::Eof if seen_root && closed && (!is_top || main == 1) => {
                return Ok(relationships);
            }
            _ => return Err(()),
        }
    }
}

fn content_types(parts: &[Part<'_>]) -> Result<Vec<u8>, ()> {
    let mut writer = Writer::new(Vec::new());
    let root = BytesStart::new("Types").with_attributes([(
        "xmlns",
        "http://schemas.openxmlformats.org/package/2006/content-types",
    )]);
    writer.write_event(Event::Start(root)).map_err(|_| ())?;
    let relationships = BytesStart::new("Default")
        .with_attributes([("Extension", "rels"), ("ContentType", REL_TYPE)]);
    writer
        .write_event(Event::Empty(relationships))
        .map_err(|_| ())?;
    for part in parts.iter().filter(|part| part.kind != REL_TYPE) {
        let name = format!("/{}", part.name);
        let item = BytesStart::new("Override").with_attributes([
            ("PartName", name.as_str()),
            ("ContentType", part.kind.as_str()),
        ]);
        writer.write_event(Event::Empty(item)).map_err(|_| ())?;
    }
    writer
        .write_event(Event::End(BytesEnd::new("Types")))
        .map_err(|_| ())?;
    Ok(writer.into_inner())
}

#[cfg(test)]
pub(crate) fn flat_fixture(marker_text: &str, include_media: bool) -> String {
    let rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
        REL_NAMESPACE.0
    );
    let main = format!(
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:x="urn:fixture"><w:body><w:p><w:r><w:t xml:space="preserve" x:seen="1"> {marker_text} &amp; 文档 </w:t></w:r></w:p></w:body></w:document>"#
    );
    let mut flat = format!(
        r#"<?xml version="1.0" standalone="yes"?><?mso-application progid="Word.Document"?><pkg:package xmlns:pkg="{PACKAGE_NAMESPACE}"><pkg:part pkg:name="/{ROOT_RELS}" pkg:contentType="{REL_TYPE}"><pkg:xmlData>{rels}</pkg:xmlData></pkg:part><pkg:part pkg:name="/{MAIN}" pkg:contentType="{MAIN_TYPE}"><pkg:xmlData>{main}</pkg:xmlData></pkg:part>"#
    );
    if include_media {
        let relationships = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="r2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"></Relationship></Relationships>"#,
            REL_NAMESPACE.0
        );
        flat.push_str(&format!(r#"<pkg:part pkg:name="/word/_rels/document.xml.rels" pkg:contentType="{REL_TYPE}"><pkg:xmlData>{relationships}</pkg:xmlData></pkg:part><pkg:part pkg:name="/word/media/image1.png" pkg:contentType="image/png" pkg:compression="store"><pkg:binaryData>AAEC
        /w==</pkg:binaryData></pkg:part>"#));
    }
    flat.push_str("</pkg:package>");
    flat
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn complete_model_preserves_namespaces_relationships_and_binary() {
        let original = super::super::word_docx::blank_docx().unwrap();
        let flat = flat_fixture("完整证据", true);
        let bytes = materialize(&flat, &original, 128 * 1024).unwrap();
        assert_eq!(bytes, materialize(&flat, &original, 128 * 1024).unwrap());
        let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut main = String::new();
        zip.by_name(MAIN)
            .unwrap()
            .read_to_string(&mut main)
            .unwrap();
        assert!(main.contains(r#"xmlns:x="urn:fixture""#));
        assert!(main.contains(r#"xml:space="preserve" x:seen="1"> 完整证据 &amp; 文档 "#));
        let mut media = Vec::new();
        zip.by_name("word/media/image1.png")
            .unwrap()
            .read_to_end(&mut media)
            .unwrap();
        assert_eq!(media, [0, 1, 2, 255]);
        let mut manifest = String::new();
        zip.by_name("[Content_Types].xml")
            .unwrap()
            .read_to_string(&mut manifest)
            .unwrap();
        assert!(manifest.contains(r#"PartName="/word/media/image1.png" ContentType="image/png""#));
    }

    #[test]
    fn wrapper_namespaces_survive_and_local_declarations_override_inherited_ones() {
        let original = super::super::word_docx::blank_docx().unwrap();
        let flat = flat_fixture("fixture", false)
            .replace(&format!(r#"xmlns:pkg="{PACKAGE_NAMESPACE}""#),
                &format!(r#"xmlns:pkg="{PACKAGE_NAMESPACE}" xmlns:outer="urn:outer" xmlns:shadow="urn:package""#))
            .replace(r#"pkg:name="/word/document.xml""#,
                r#"pkg:name="/word/document.xml" xmlns:shadow="urn:part""#)
            .replace("<pkg:xmlData><w:document",
                r#"<pkg:xmlData xmlns:near="urn:near"><w:document xmlns:shadow="urn:own" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" mc:Ignorable="outer near shadow""#);
        let output = materialize(&flat, &original, 128 * 1024).unwrap();
        let mut zip = ZipArchive::new(Cursor::new(output)).unwrap();
        let mut xml = String::new();
        zip.by_name(MAIN).unwrap().read_to_string(&mut xml).unwrap();
        assert!(xml.contains(r#"xmlns:outer="urn:outer""#));
        assert!(xml.contains(r#"xmlns:near="urn:near""#));
        assert!(xml.contains(r#"mc:Ignorable="outer near shadow""#));
        assert!(xml.contains(r#"xmlns:shadow="urn:own""#));
        assert!(!xml.contains("urn:part") && !xml.contains("urn:package"));
        assert_eq!(xml.matches("xmlns:shadow=").count(), 1);
    }

    #[test]
    fn name_preservation_cannot_hide_changed_mime_binary_or_relationship_fields() {
        let seed = super::super::word_docx::blank_docx().unwrap();
        let flat = flat_fixture("fixture", true);
        let original = materialize(&flat, &seed, 128 * 1024).unwrap();
        let relationship = r#"<Relationship Id="r2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"></Relationship>"#;
        let moved_target = flat.replace(r#"Target="media/image1.png""#, r#"Target="media/alternate.png""#)
            .replace("</pkg:package>", r#"<pkg:part pkg:name="/word/media/alternate.png" pkg:contentType="image/png"><pkg:binaryData>AAEC/w==</pkg:binaryData></pkg:part></pkg:package>"#);
        for changed in [
            flat.replace("AAEC", "AwEC"),
            flat.replace("image/png", "image/jpeg"),
            flat.replace(relationship, ""),
            flat.replace(r#"Id="rId1""#, r#"Id="differentRootId""#),
            flat.replace(r#"Id="r2""#, r#"Id="r3""#),
            flat.replace("/relationships/image", "/relationships/other"),
            moved_target,
        ] {
            assert!(materialize(&changed, &original, 128 * 1024).is_err());
        }
        let added = flat.replace(
            relationship,
            &format!(
                "{relationship}{}",
                relationship.replace(r#"Id="r2""#, r#"Id="r3""#)
            ),
        );
        assert!(materialize(&added, &original, 128 * 1024).is_ok());
    }

    #[test]
    fn incomplete_foreign_active_or_unbounded_models_are_rejected() {
        let original = super::super::word_docx::blank_docx().unwrap();
        let flat = flat_fixture("fixture", true);
        let with_media = materialize(&flat, &original, 128 * 1024).unwrap();
        assert!(materialize(&flat_fixture("fixture", false), &with_media, 128 * 1024).is_err());
        for altered in [
            flat.replace("media/image1.png\"", "media/missing.png\"").replace("word/media/missing.png", "word/media/image1.png"),
            flat.replace("xmlns:x=\"urn:fixture\"", ""),
            flat.replace("&amp;", "&foreignEntity;"),
            flat.replace("image/png", "application/vnd.ms-office.vbaProject"),
            flat.replace("Target=\"media/image1.png\"", "TargetMode=\"External\" Target=\"https://example.invalid\""),
            flat.replace("<pkg:package", "<!DOCTYPE forbidden><pkg:package"),
            flat.replace("</pkg:package>", &format!(r#"<pkg:part pkg:name="/WORD/DOCUMENT.XML" pkg:contentType="{MAIN_TYPE}"><pkg:xmlData><another/></pkg:xmlData></pkg:part></pkg:package>"#)),
        ] {
            assert!(materialize(&altered, &original, 128 * 1024).is_err());
        }
        assert!(materialize(&flat, &original, 32).is_err());
    }
}
