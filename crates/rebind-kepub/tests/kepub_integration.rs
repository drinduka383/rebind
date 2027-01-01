use rebind_core::epub::FileEntry;
use rebind_core::{ArchivePath, Book, FixPolicy, TargetFormat, write_epub_zip};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::PathBuf;

fn build_messy_fixture_epub() -> Vec<u8> {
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
<package xmlns="http://www.idpf.org/opf" unique-identifier="uid" version="2.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>KePub Fixture Book</dc:title>
    <dc:creator>Fixture Author</dc:creator>
    <dc:language>en</dc:language>
    <dc:identifier id="uid">urn:uuid:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee</dc:identifier>
  </metadata>
  <manifest>
    <item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
    <item id="ch1" href="Text/ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="idx" href="Text/index.xhtml" media-type="application/xhtml+xml"/>
    <item id="fn1" href="Text/fn1.xhtml" media-type="application/xhtml+xml"/>
    <item id="fn2" href="Text/fn2.xhtml" media-type="application/xhtml+xml"/>
    <item id="fn3" href="Text/fn3.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine toc="ncx">
    <itemref idref="ch1"/>
    <itemref idref="idx"/>
    <itemref idref="fn1"/>
    <itemref idref="fn2"/>
    <itemref idref="fn3"/>
  </spine>
</package>"#,
    );

    insert(
        &mut files,
        "OEBPS/toc.ncx",
        r#"<?xml version="1.0" encoding="utf-8"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
  <head><meta name="dtb:uid" content="urn:uuid:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"/></head>
  <docTitle><text>KePub Fixture Book</text></docTitle>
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
<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Ch 1</title><link rel="stylesheet" href="../missing.xpgt"/></head><body>
<h1><a id="page_1"></a>Chapter 1</h1>
<p><sup>1</sup>First verse sentence. Second sentence with note<a id="ifna"></a><sup><a class="nounder" href="fn1.xhtml#fna">a</a></sup> and another<a id="ifnb"></a><sup><a class="nounder" href="fn2.xhtml#fnb">b</a></sup>.</p>
<p><sup>2</sup>Third sentence with unlinked backlink note<sup><a class="nounder" href="fn3.xhtml#fnc">c</a></sup>. Additional prose so this chapter registers cleanly as main body text.</p>
</body></html>"#,
    );

    let mut idx = String::from(
        r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>Index</title></head><body><h2>INDEX</h2>"#,
    );
    for i in 1..=25 {
        let _ = write!(
            idx,
            r#"<p>Entry {i} <a class="nounder" href="ch1.xhtml#page_1">{i}</a></p>"#
        );
    }
    idx.push_str("</body></html>");
    insert(&mut files, "OEBPS/Text/index.xhtml", &idx);

    insert(
        &mut files,
        "OEBPS/Text/fn1.xhtml",
        r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>n</title></head><body><div id="calibre_pb_0"></div><p class="footnote"><a id="fna"></a><sup><a href="ch1.xhtml#ifna">a</a></sup> First footnote.</p></body></html>"#,
    );
    insert(
        &mut files,
        "OEBPS/Text/fn2.xhtml",
        r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>n</title></head><body><div id="calibre_pb_0"></div><p class="footnote"><a id="fnb"></a><sup><a href="ch1.xhtml#ifnb">b</a></sup> Second footnote.</p></body></html>"#,
    );
    insert(
        &mut files,
        "OEBPS/Text/fn3.xhtml",
        r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>n</title></head><body><div id="calibre_pb_0"></div><p class="footnote"><a id="fnc"></a><sup>c</sup> Third footnote without backlink.</p></body></html>"#,
    );

    write_epub_zip(&files).unwrap_or_default()
}

#[test]
fn messy_epub_rebinds_to_verified_epub3_and_kepub() {
    let bytes = build_messy_fixture_epub();
    let diagnosed = Book::from_bytes(bytes)
        .parse_container()
        .map(|b| b.build_graph().diagnose());
    assert!(
        diagnosed.is_ok(),
        "failed to parse fixture EPUB: {diagnosed:?}"
    );
    let Ok(diagnosed) = diagnosed else { return };

    let report = diagnosed.report();
    assert_eq!(report.metrics.spine_files, 5);
    assert_eq!(report.exploded_footnote_files.len(), 3);
    assert_eq!(report.backmatter_candidates.len(), 1);

    let policy = FixPolicy::recommended_for(report, TargetFormat::Kepub);
    let verified = diagnosed
        .plan(&policy)
        .map_err(|e| e.to_string())
        .and_then(|b| b.apply_transforms().map_err(|e| e.to_string()))
        .and_then(|b| b.verify().map_err(|e| e.to_string()));
    assert!(verified.is_ok(), "verify failed: {verified:?}");
    let Ok(verified) = verified else { return };

    let emitted_epub3 = verified.emit_epub3();
    assert!(
        emitted_epub3.is_ok(),
        "EPUB 3 emit failed: {emitted_epub3:?}"
    );
    if let Ok(epub3) = emitted_epub3 {
        assert_eq!(epub3.after_metrics.spine_files, 1);
        assert_eq!(epub3.after_metrics.body_end_percent, 100);
        assert_eq!(epub3.after_metrics.broken_internal_links, 0);
        assert_eq!(epub3.summary.exploded_files_removed, 3);
        assert_eq!(epub3.summary.backlinks_synthesized, 1);
    }

    let emitted_kepub = rebind_kepub::emit_kepub(&verified);
    assert!(
        emitted_kepub.is_ok(),
        "KePub emit failed: {emitted_kepub:?}"
    );
    if let Ok(kepub) = emitted_kepub {
        assert_eq!(kepub.target_format, TargetFormat::Kepub);
        assert_eq!(kepub.after_metrics.body_end_percent, 100);
        let rt = Book::from_bytes(kepub.bytes).parse_container();
        assert!(rt.is_ok(), "KePub round-trip failed: {rt:?}");
        if let Ok(rt) = rt {
            let rt_diag = rt.build_graph().diagnose();
            assert_eq!(rt_diag.report().exploded_footnote_files.len(), 0);
            assert_eq!(rt_diag.report().metrics.broken_internal_links, 0);
            assert_eq!(rt_diag.report().metrics.body_end_percent, 100);
        }
    }
}

/// Optional real-world EPUB smoke test enabled when `REBIND_REAL_EPUB_FIXTURE` is set in env.
#[test]
fn optional_real_epub_env_fixture_roundtrips_cleanly() {
    let Ok(raw_path) = std::env::var("REBIND_REAL_EPUB_FIXTURE") else {
        return;
    };
    let fixture = PathBuf::from(raw_path);
    if !fixture.exists() {
        return;
    }

    let Ok(bytes) = std::fs::read(&fixture) else {
        return;
    };

    let diagnosed = Book::from_bytes(bytes)
        .parse_container()
        .map(|b| b.build_graph().diagnose());
    assert!(
        diagnosed.is_ok(),
        "failed to parse real fixture: {diagnosed:?}"
    );
    let Ok(diagnosed) = diagnosed else { return };

    let policy = FixPolicy::recommended_for(diagnosed.report(), TargetFormat::Kepub);
    let verified = diagnosed
        .plan(&policy)
        .map_err(|e| e.to_string())
        .and_then(|b| b.apply_transforms().map_err(|e| e.to_string()))
        .and_then(|b| b.verify().map_err(|e| e.to_string()));
    assert!(verified.is_ok(), "real fixture verify failed: {verified:?}");
    let Ok(verified) = verified else { return };

    let emitted = rebind_kepub::emit_kepub(&verified);
    assert!(
        emitted.is_ok(),
        "real fixture KePub emit failed: {emitted:?}"
    );
    if let Ok(kepub) = emitted {
        assert_eq!(kepub.after_metrics.broken_internal_links, 0);
        assert_eq!(kepub.after_metrics.body_end_percent, 100);
    }
}
