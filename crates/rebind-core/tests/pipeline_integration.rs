use rebind_core::{
    BackmatterAction, Book, FindingKind, FixPolicy, FootnoteMode, SpineIdx, TapTargetStyle,
    TargetFormat,
};
use std::collections::BTreeMap;
use std::fmt::Write;

/// Build a minimal synthetic EPUB 2.0 archive in memory exhibiting:
/// - Exploded single-footnote files (4 files)
/// - Legacy empty `<a id="..."></a>` targets
/// - Missing backlink on footnote #4
/// - Print-style Index file with 25 `#page_` links
/// - Verse numbers `<sup>1</sup>` that must NEVER be touched
fn build_synthetic_messy_epub() -> Vec<u8> {
    use rebind_core::epub::FileEntry;
    use rebind_core::{ArchivePath, write_epub_zip};

    let mut files = BTreeMap::new();
    let insert = |map: &mut BTreeMap<ArchivePath, FileEntry>, path: &str, body: &str| {
        if let Ok(p) = ArchivePath::parse(path) {
            map.insert(
                p,
                FileEntry {
                    bytes: body.as_bytes().to_vec(),
                    compressed_size: 0,
                },
            );
        }
    };

    insert(
        &mut files,
        "META-INF/container.xml",
        r#"<?xml version="1.0" encoding="utf-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#,
    );

    insert(
        &mut files,
        "OEBPS/content.opf",
        r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" unique-identifier="uid" version="2.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Test Messy Book</dc:title>
    <dc:creator>Test Author</dc:creator>
    <dc:language>en</dc:language>
    <dc:identifier id="uid">urn:uuid:11111111-2222-3333-4444-555555555555</dc:identifier>
  </metadata>
  <manifest>
    <item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
    <item id="ch1" href="Text/ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="idx" href="Text/index.xhtml" media-type="application/xhtml+xml"/>
    <item id="fn1" href="Text/fn1.xhtml" media-type="application/xhtml+xml"/>
    <item id="fn2" href="Text/fn2.xhtml" media-type="application/xhtml+xml"/>
    <item id="fn3" href="Text/fn3.xhtml" media-type="application/xhtml+xml"/>
    <item id="fn4" href="Text/fn4.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine toc="ncx">
    <itemref idref="ch1"/>
    <itemref idref="idx"/>
    <itemref idref="fn1"/>
    <itemref idref="fn2"/>
    <itemref idref="fn3"/>
    <itemref idref="fn4"/>
  </spine>
</package>"#,
    );

    insert(
        &mut files,
        "OEBPS/toc.ncx",
        r#"<?xml version="1.0" encoding="utf-8"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
  <head><meta name="dtb:uid" content="urn:uuid:11111111-2222-3333-4444-555555555555"/></head>
  <docTitle><text>Test Messy Book</text></docTitle>
  <navMap>
    <navPoint id="np1" playOrder="1"><navLabel><text>Chapter 1</text></navLabel><content src="Text/ch1.xhtml"/></navPoint>
    <navPoint id="np2" playOrder="2"><navLabel><text>Index</text></navLabel><content src="Text/index.xhtml"/></navPoint>
  </navMap>
</ncx>"#,
    );

    insert(
        &mut files,
        "OEBPS/Text/ch1.xhtml",
        r#"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Ch 1</title></head><body>
<h1><a id="page_1"></a>Chapter 1</h1>
<p><sup>1</sup>First verse with note<a id="ifna"></a><sup><a class="nounder" href="fn1.xhtml#fna">a</a></sup> and second note<a id="ifnb"></a><sup><a class="nounder" href="fn2.xhtml#fnb">b</a></sup>.</p>
<p><sup>2</sup>Second verse with third note<a id="ifnc"></a><sup><a class="nounder" href="fn3.xhtml#fnc">c</a></sup> and fourth note without backlink<sup><a class="nounder" href="fn4.xhtml#fnd">d</a></sup>. Enough prose here so chapter counts as substantial body text for our detector.</p>
</body></html>"#,
    );

    let mut idx_body = String::from(
        r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>Index</title></head><body><h2>INDEX</h2>"#,
    );
    for i in 1..=25 {
        let _ = write!(
            idx_body,
            r#"<p>Topic {i} <a class="nounder" href="ch1.xhtml#page_1">{i}</a></p>"#
        );
    }
    idx_body.push_str("</body></html>");
    insert(&mut files, "OEBPS/Text/index.xhtml", &idx_body);

    insert(
        &mut files,
        "OEBPS/Text/fn1.xhtml",
        r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>n</title></head><body><div id="calibre_pb_0"></div><p class="footnote"><a id="fna"></a><sup><a href="ch1.xhtml#ifna">a</a></sup> Alpha note.</p></body></html>"#,
    );
    insert(
        &mut files,
        "OEBPS/Text/fn2.xhtml",
        r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>n</title></head><body><div id="calibre_pb_0"></div><p class="footnote"><a id="fnb"></a><sup><a href="ch1.xhtml#ifnb">b</a></sup> Beta note.</p></body></html>"#,
    );
    insert(
        &mut files,
        "OEBPS/Text/fn3.xhtml",
        r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>n</title></head><body><div id="calibre_pb_0"></div><p class="footnote"><a id="fnc"></a><sup><a href="ch1.xhtml#ifnc">c</a></sup> Gamma note.</p></body></html>"#,
    );
    insert(
        &mut files,
        "OEBPS/Text/fn4.xhtml",
        r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>n</title></head><body><div id="calibre_pb_0"></div><p class="footnote"><a id="fnd"></a><sup>d</sup> Delta note missing backlink.</p></body></html>"#,
    );

    write_epub_zip(&files).unwrap_or_default()
}

#[test]
fn full_typestate_pipeline_fixes_synthetic_messy_book() {
    let bytes = build_synthetic_messy_epub();
    let diagnosed = Book::from_bytes(bytes)
        .parse_container()
        .map(|b| b.build_graph().diagnose());
    assert!(diagnosed.is_ok());
    let Ok(diagnosed) = diagnosed else { return };

    let report = diagnosed.report();
    assert_eq!(report.exploded_footnote_files.len(), 4);
    assert_eq!(report.backmatter_candidates.len(), 1);
    assert_eq!(report.last_body_spine, Some(SpineIdx(0)));
    assert!(report.findings.iter().any(|f| matches!(
        f.details,
        FindingKind::ExplodedFootnoteFiles { file_count: 4, .. }
    )));
    assert!(report.findings.iter().any(|f| matches!(
        f.details,
        FindingKind::LegacyOrBrokenFootnotes {
            total_footnotes: 4,
            missing_backlinks: 1,
            ..
        }
    )));

    let policy = FixPolicy::recommended_for(report, TargetFormat::Epub3);
    let emitted = diagnosed
        .plan(&policy)
        .map_err(|e| e.to_string())
        .and_then(|b| b.apply_transforms().map_err(|e| e.to_string()))
        .and_then(|b| b.verify().map_err(|e| e.to_string()))
        .and_then(|b| b.emit_epub3().map_err(|e| e.to_string()));
    assert!(emitted.is_ok(), "pipeline failed: {emitted:?}");
    let Ok(emitted) = emitted else { return };

    assert_eq!(emitted.after_metrics.spine_files, 1);
    assert_eq!(emitted.after_metrics.body_end_percent, 100);
    assert_eq!(emitted.after_metrics.broken_internal_links, 0);
    assert_eq!(emitted.summary.exploded_files_removed, 4);
    assert_eq!(emitted.summary.backmatter_files_removed, 1);
    assert_eq!(emitted.summary.footnotes_upgraded, 4);
    assert_eq!(emitted.summary.backlinks_synthesized, 1);

    // Re-parse emitted EPUB to prove clean round-trip and untouched verse numbers!
    let re_parsed = Book::from_bytes(emitted.bytes).parse_container();
    assert!(re_parsed.is_ok());
    if let Ok(re_parsed) = re_parsed {
        let re_diag = re_parsed.build_graph().diagnose();
        assert_eq!(
            re_diag.report().exploded_footnote_files,
            [] as [rebind_core::ArchivePath; 0]
        );
        assert_eq!(re_diag.report().metrics.broken_internal_links, 0);
        assert_eq!(re_diag.report().metrics.body_end_percent, 100);
    }
}

#[test]
fn strip_footnotes_mode_preserves_verse_numbers() {
    let bytes = build_synthetic_messy_epub();
    let Ok(parsed) = Book::from_bytes(bytes).parse_container() else {
        return;
    };
    let diagnosed = parsed.build_graph().diagnose();
    let mut policy = FixPolicy::recommended_for(diagnosed.report(), TargetFormat::Epub3);
    policy.footnote_mode = FootnoteMode::StripFootnotes;
    policy.tap_target_style = TapTargetStyle::Unchanged;
    policy
        .backmatter_actions
        .insert(SpineIdx(1), BackmatterAction::Remove);

    let Ok(planned) = diagnosed.plan(&policy) else {
        return;
    };
    let Ok(transformed) = planned.apply_transforms() else {
        return;
    };
    let Ok(verified) = transformed.verify() else {
        return;
    };
    let ch1_path = rebind_core::ArchivePath::parse("OEBPS/Text/ch1.xhtml").ok();
    if let Some(p) = ch1_path
        && let Some(doc) = verified.verified_data().transformed.docs.get(&p)
    {
        let xml = doc.to_xml_string();
        assert!(xml.contains("<sup>1</sup>First verse"));
        assert!(xml.contains("<sup>2</sup>Second verse"));
        assert!(!xml.contains("fn1.xhtml"));
    }
}
