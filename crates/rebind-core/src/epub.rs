use crate::error::ParseError;
use crate::types::{ArchivePath, FragmentId, ResourceId, SpineIdx};
use crate::xml::{XmlDoc, XmlElement};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use zip::ZipArchive;

/// Raw file stored inside the EPUB container.
#[derive(Debug, Clone)]
pub struct FileEntry {
    pub bytes: Vec<u8>,
    pub compressed_size: u64,
}

/// Metadata extracted from OPF `<metadata>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookMetadata {
    pub title: String,
    pub authors: Vec<String>,
    pub language: String,
    pub identifier: String,
    pub publisher: Option<String>,
    pub opf_version: String,
    pub cover_id: Option<ResourceId>,
}

/// A single `<item>` in the OPF `<manifest>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestItem {
    pub id: ResourceId,
    pub path: ArchivePath,
    pub media_type: String,
    pub properties: Vec<String>,
}

/// A single `<itemref>` in the OPF `<spine>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpineItem {
    pub idref: ResourceId,
    pub path: ArchivePath,
    pub linear: bool,
}

/// A single `<reference>` in the OPF `<guide>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuideRef {
    pub ref_type: String,
    pub title: String,
    pub path: ArchivePath,
    pub fragment: Option<FragmentId>,
}

/// Structured OPF package representation.
#[derive(Debug, Clone)]
pub struct PackageData {
    pub metadata: BookMetadata,
    pub manifest: BTreeMap<ResourceId, ManifestItem>,
    pub spine: Vec<SpineItem>,
    pub spine_toc_id: Option<ResourceId>,
    pub guide: Vec<GuideRef>,
    /// Original OPF XML preserved so non-standard metadata elements survive round-tripping.
    pub raw_opf: XmlDoc,
}

/// A normalized Table of Contents entry (from NCX or EPUB 3 NAV).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TocEntry {
    pub label: String,
    pub path: ArchivePath,
    pub fragment: Option<FragmentId>,
    pub children: Vec<TocEntry>,
}

impl TocEntry {
    pub fn walk(&self, f: &mut impl FnMut(&TocEntry)) {
        f(self);
        for child in &self.children {
            child.walk(f);
        }
    }
}

/// Parsed EPUB 2 `toc.ncx` representation.
#[derive(Debug, Clone)]
pub struct NcxData {
    pub path: ArchivePath,
    pub uid: String,
    pub title: String,
    pub entries: Vec<TocEntry>,
}

/// Parsed EPUB 3 `nav.xhtml` representation.
#[derive(Debug, Clone)]
pub struct NavData {
    pub path: ArchivePath,
    pub entries: Vec<TocEntry>,
}

/// Complete parsed EPUB container (Stage 2 payload).
#[derive(Debug, Clone)]
pub struct ParsedData {
    pub files: BTreeMap<ArchivePath, FileEntry>,
    pub opf_path: ArchivePath,
    pub package: PackageData,
    pub docs: BTreeMap<ArchivePath, XmlDoc>,
    pub ncx: Option<NcxData>,
    pub nav: Option<NavData>,
}

/// Parse raw EPUB ZIP bytes into `ParsedData`.
pub fn parse_archive(bytes: &[u8]) -> Result<ParsedData, ParseError> {
    let cursor = Cursor::new(bytes);
    let mut archive = ZipArchive::new(cursor).map_err(|e| ParseError::InvalidZip(e.to_string()))?;

    let mut files: BTreeMap<ArchivePath, FileEntry> = BTreeMap::new();
    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|e| ParseError::InvalidZip(e.to_string()))?;
        if entry.is_dir() {
            continue;
        }
        let raw_name = entry.name().to_owned();
        let Ok(path) = ArchivePath::parse(&raw_name) else {
            continue;
        };
        let compressed_size = entry.compressed_size();
        let mut buf = Vec::with_capacity(usize::try_from(entry.size()).unwrap_or(0));
        entry
            .read_to_end(&mut buf)
            .map_err(|e| ParseError::InvalidZip(e.to_string()))?;
        files.insert(
            path,
            FileEntry {
                bytes: buf,
                compressed_size,
            },
        );
    }

    let container_path =
        ArchivePath::parse("META-INF/container.xml").map_err(|source| ParseError::InvalidPath {
            path: "META-INF/container.xml".to_owned(),
            source,
        })?;
    let container_entry = files
        .get(&container_path)
        .ok_or(ParseError::MissingContainer)?;
    let container_str = String::from_utf8_lossy(&container_entry.bytes);
    let container_doc = XmlDoc::parse(container_path.as_str(), &container_str)?;

    let mut opf_raw_path: Option<String> = None;
    container_doc.root.walk_elements(&mut |el| {
        if opf_raw_path.is_none()
            && el.local_name() == "rootfile"
            && let Some(fp) = el.attr("full-path")
        {
            opf_raw_path = Some(fp.to_owned());
        }
    });
    let opf_raw_path = opf_raw_path.ok_or(ParseError::MissingRootfile)?;
    let opf_path = ArchivePath::parse(&opf_raw_path).map_err(|source| ParseError::InvalidPath {
        path: opf_raw_path,
        source,
    })?;

    let opf_entry = files
        .get(&opf_path)
        .ok_or_else(|| ParseError::MissingOpf(opf_path.to_string()))?;
    let opf_str = String::from_utf8_lossy(&opf_entry.bytes);
    let opf_doc = XmlDoc::parse(opf_path.as_str(), &opf_str)?;

    let package = parse_opf(&opf_path, &opf_doc, &files)?;

    // Parse all XHTML/HTML spine & manifest documents into lossless XML DOM trees.
    let mut docs: BTreeMap<ArchivePath, XmlDoc> = BTreeMap::new();
    for item in package.manifest.values() {
        let is_html_media = item.media_type.contains("xhtml") || item.media_type.contains("html");
        if (is_html_media || item.path.is_xhtml_like())
            && let Some(entry) = files.get(&item.path)
        {
            let text = String::from_utf8_lossy(&entry.bytes);
            let doc = XmlDoc::parse(item.path.as_str(), &text)?;
            docs.insert(item.path.clone(), doc);
        }
    }

    // Parse NCX if present.
    let ncx = parse_ncx(&package, &files)?;

    // Parse EPUB 3 NAV if present.
    let nav = parse_nav(&package, &docs);

    Ok(ParsedData {
        files,
        opf_path,
        package,
        docs,
        ncx,
        nav,
    })
}

fn parse_opf(
    opf_path: &ArchivePath,
    opf_doc: &XmlDoc,
    files: &BTreeMap<ArchivePath, FileEntry>,
) -> Result<PackageData, ParseError> {
    let opf_version = opf_doc.root.attr("version").unwrap_or("2.0").to_owned();

    let mut title = String::new();
    let mut authors = Vec::new();
    let mut language = String::new();
    let mut identifier = String::new();
    let mut publisher = None;
    let mut cover_id: Option<ResourceId> = None;

    if let Some(meta_el) = opf_doc.root.find_first_local("metadata") {
        for child in meta_el.child_elements() {
            match child.local_name() {
                "title" if title.is_empty() => title = child.normalized_text(),
                "creator" => {
                    let t = child.normalized_text();
                    if !t.is_empty() {
                        authors.push(t);
                    }
                }
                "language" if language.is_empty() => language = child.normalized_text(),
                "identifier" if identifier.is_empty() => identifier = child.normalized_text(),
                "publisher" if publisher.is_none() => {
                    let t = child.normalized_text();
                    if !t.is_empty() {
                        publisher = Some(t);
                    }
                }
                "meta" => {
                    if child.attr("name") == Some("cover")
                        && let Some(content) = child.attr("content")
                    {
                        cover_id = Some(ResourceId(content.to_owned()));
                    }
                }
                _ => {}
            }
        }
    }

    if title.is_empty() {
        "Untitled".clone_into(&mut title);
    }
    if language.is_empty() {
        "en".clone_into(&mut language);
    }
    if identifier.is_empty() {
        "urn:uuid:00000000-0000-0000-0000-000000000000".clone_into(&mut identifier);
    }

    let mut manifest: BTreeMap<ResourceId, ManifestItem> = BTreeMap::new();
    if let Some(man_el) = opf_doc.root.find_first_local("manifest") {
        for child in man_el.child_elements() {
            if child.local_name() != "item" {
                continue;
            }
            let (Some(id_str), Some(href_str), Some(media_type)) = (
                child.attr("id"),
                child.attr("href"),
                child.attr("media-type"),
            ) else {
                continue;
            };
            let resolved =
                opf_path
                    .resolve_relative(href_str)
                    .map_err(|source| ParseError::InvalidPath {
                        path: href_str.to_owned(),
                        source,
                    })?;
            let props: Vec<String> = child
                .attr("properties")
                .map_or_default(|p| p.split_whitespace().map(str::to_owned).collect());
            let id = ResourceId(id_str.to_owned());
            if cover_id.is_none() && props.iter().any(|p| p == "cover-image") {
                cover_id = Some(id.clone());
            }
            manifest.insert(
                id.clone(),
                ManifestItem {
                    id,
                    path: resolved,
                    media_type: media_type.to_owned(),
                    properties: props,
                },
            );
        }
    }

    let mut spine = Vec::new();
    let mut spine_toc_id = None;
    if let Some(spine_el) = opf_doc.root.find_first_local("spine") {
        spine_toc_id = spine_el.attr("toc").map(|s| ResourceId(s.to_owned()));
        for child in spine_el.child_elements() {
            if child.local_name() != "itemref" {
                continue;
            }
            let Some(idref_str) = child.attr("idref") else {
                continue;
            };
            let idref = ResourceId(idref_str.to_owned());
            let item = manifest
                .get(&idref)
                .ok_or_else(|| ParseError::UnknownSpineId(idref_str.to_owned()))?;
            if !files.contains_key(&item.path) {
                return Err(ParseError::MissingManifestFile {
                    id: idref_str.to_owned(),
                    path: item.path.to_string(),
                });
            }
            let linear = child.attr("linear") != Some("no");
            spine.push(SpineItem {
                idref,
                path: item.path.clone(),
                linear,
            });
        }
    }

    let mut guide = Vec::new();
    if let Some(guide_el) = opf_doc.root.find_first_local("guide") {
        for child in guide_el.child_elements() {
            if child.local_name() != "reference" {
                continue;
            }
            let (Some(ref_type), Some(href_str)) = (child.attr("type"), child.attr("href")) else {
                continue;
            };
            let (path_part, frag_part) = match href_str.split_once('#') {
                Some((p, f)) => (p, FragmentId::parse(f)),
                None => (href_str, None),
            };
            if let Ok(resolved) = opf_path.resolve_relative(path_part) {
                guide.push(GuideRef {
                    ref_type: ref_type.to_owned(),
                    title: child.attr("title").unwrap_or("").to_owned(),
                    path: resolved,
                    fragment: frag_part,
                });
            }
        }
    }

    Ok(PackageData {
        metadata: BookMetadata {
            title,
            authors,
            language,
            identifier,
            publisher,
            opf_version,
            cover_id,
        },
        manifest,
        spine,
        spine_toc_id,
        guide,
        raw_opf: opf_doc.clone(),
    })
}

fn parse_ncx(
    package: &PackageData,
    files: &BTreeMap<ArchivePath, FileEntry>,
) -> Result<Option<NcxData>, ParseError> {
    let ncx_item = package
        .spine_toc_id
        .as_ref()
        .and_then(|id| package.manifest.get(id))
        .or_else(|| {
            package
                .manifest
                .values()
                .find(|item| item.media_type == "application/x-dtbncx+xml")
        });
    let Some(ncx_item) = ncx_item else {
        return Ok(None);
    };
    let Some(entry) = files.get(&ncx_item.path) else {
        return Ok(None);
    };
    let text = String::from_utf8_lossy(&entry.bytes);
    let doc = XmlDoc::parse(ncx_item.path.as_str(), &text)?;

    let mut uid = package.metadata.identifier.clone();
    if let Some(head) = doc.root.find_first_local("head") {
        for meta in head.child_elements() {
            if meta.local_name() == "meta"
                && meta.attr("name") == Some("dtb:uid")
                && let Some(c) = meta.attr("content")
            {
                c.clone_into(&mut uid);
            }
        }
    }

    let title = doc
        .root
        .find_first_local("docTitle")
        .map(XmlElement::normalized_text)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| package.metadata.title.clone());

    let mut entries = Vec::new();
    if let Some(nav_map) = doc.root.find_first_local("navMap") {
        for child in nav_map.child_elements() {
            if child.local_name() == "navPoint"
                && let Some(entry) = parse_nav_point(&ncx_item.path, child)
            {
                entries.push(entry);
            }
        }
    }

    Ok(Some(NcxData {
        path: ncx_item.path.clone(),
        uid,
        title,
        entries,
    }))
}

fn parse_nav_point(ncx_path: &ArchivePath, el: &XmlElement) -> Option<TocEntry> {
    let label = el
        .child_elements()
        .find(|c| c.local_name() == "navLabel")
        .map_or_default(XmlElement::normalized_text);
    let content_src = el
        .child_elements()
        .find(|c| c.local_name() == "content")
        .and_then(|c| c.attr("src"))?;

    let (path_part, frag_part) = match content_src.split_once('#') {
        Some((p, f)) => (p, FragmentId::parse(f)),
        None => (content_src, None),
    };
    let resolved = ncx_path.resolve_relative(path_part).ok()?;

    let mut children = Vec::new();
    for child in el.child_elements() {
        if child.local_name() == "navPoint"
            && let Some(sub) = parse_nav_point(ncx_path, child)
        {
            children.push(sub);
        }
    }

    Some(TocEntry {
        label,
        path: resolved,
        fragment: frag_part,
        children,
    })
}

fn parse_nav(package: &PackageData, docs: &BTreeMap<ArchivePath, XmlDoc>) -> Option<NavData> {
    let nav_item = package
        .manifest
        .values()
        .find(|item| item.properties.iter().any(|p| p == "nav"))?;
    let doc = docs.get(&nav_item.path)?;

    let nav_el = find_toc_nav(&doc.root)?;
    let ol = nav_el.find_first_local("ol")?;
    let entries = parse_nav_ol(&nav_item.path, ol);

    Some(NavData {
        path: nav_item.path.clone(),
        entries,
    })
}

fn find_toc_nav(el: &XmlElement) -> Option<&XmlElement> {
    if el.local_name() == "nav" {
        let epub_type = el.attr_local("type").unwrap_or("");
        if epub_type.split_whitespace().any(|t| t == "toc") {
            return Some(el);
        }
    }
    for child in el.child_elements() {
        if let Some(found) = find_toc_nav(child) {
            return Some(found);
        }
    }
    None
}

fn parse_nav_ol(nav_path: &ArchivePath, ol: &XmlElement) -> Vec<TocEntry> {
    let mut out = Vec::new();
    for li in ol.child_elements() {
        if li.local_name() != "li" {
            continue;
        }
        let Some(anchor) = li.child_elements().find(|c| c.local_name() == "a") else {
            continue;
        };
        let Some(href) = anchor.attr("href") else {
            continue;
        };
        let (path_part, frag_part) = match href.split_once('#') {
            Some((p, f)) => (p, FragmentId::parse(f)),
            None => (href, None),
        };
        let Ok(resolved) = nav_path.resolve_relative(path_part) else {
            continue;
        };
        let children = li
            .child_elements()
            .find(|c| c.local_name() == "ol")
            .map_or_default(|sub| parse_nav_ol(nav_path, sub));
        out.push(TocEntry {
            label: anchor.normalized_text(),
            path: resolved,
            fragment: frag_part,
            children,
        });
    }
    out
}

/// Find the `SpineIdx` of an archive path if it is in the spine.
pub fn spine_index_of(package: &PackageData, path: &ArchivePath) -> Option<SpineIdx> {
    package
        .spine
        .iter()
        .position(|s| &s.path == path)
        .map(SpineIdx)
}
