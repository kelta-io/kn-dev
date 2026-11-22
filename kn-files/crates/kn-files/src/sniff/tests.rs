#![allow(clippy::unwrap_used)]
use super::*;

/// A zip whose first local entry is `name`, stored, with `content`.
fn zip_with(name: &[u8], content: &[u8]) -> Vec<u8> {
    let mut out = b"PK\x03\x04".to_vec();
    out.extend_from_slice(&[20, 0]); // version
    out.extend_from_slice(&[0, 0]); // flags
    out.extend_from_slice(&[0, 0]); // method: stored
    out.extend_from_slice(&[0, 0, 0, 0]); // time, date
    out.extend_from_slice(&[0, 0, 0, 0]); // crc
    let len = u32::try_from(content.len()).unwrap().to_le_bytes();
    out.extend_from_slice(&len); // compressed
    out.extend_from_slice(&len); // uncompressed
    out.extend_from_slice(&u16::try_from(name.len()).unwrap().to_le_bytes());
    out.extend_from_slice(&[0, 0]); // extra
    out.extend_from_slice(name);
    out.extend_from_slice(content);
    out
}

#[test]
fn each_signature() {
    let cases: &[(&[u8], &str)] = &[
        (b"\x89PNG\r\n\x1a\n....", "image/png"),
        (b"\xFF\xD8\xFF\xE0", "image/jpeg"),
        (b"GIF89a", "image/gif"),
        (b"RIFF\0\0\0\0WEBPVP8 ", "image/webp"),
        (b"RIFF\0\0\0\0WAVEfmt ", "audio/wav"),
        (b"%PDF-1.7", "application/pdf"),
        (b"\x1F\x8B\x08", "application/gzip"),
        (b"ID3\x03", "audio/mpeg"),
        (
            b"MZ\x90\x00",
            "application/vnd.microsoft.portable-executable",
        ),
        (b"\x7FELF\x02", "application/x-executable"),
        (b"BM\x10\x00\x00\x00\x00\x00\x00\x00", "image/bmp"),
        (b"PK\x05\x06\0\0\0\0", "application/zip"),
    ];
    for (bytes, kind) in cases {
        assert_eq!(sniff(bytes, "image/png"), *kind, "{bytes:?}");
    }
}

#[test]
fn text_starting_bm_is_not_a_bitmap() {
    assert_eq!(sniff(b"BMW,blue,2024\n", "text/csv"), "text/csv");
}

#[test]
fn ftyp_brands() {
    assert_eq!(
        sniff(b"\0\0\0\x14ftypqt  \0\0\0\0", "video/mp4"),
        "video/quicktime"
    );
    assert_eq!(
        sniff(b"\0\0\0\x18ftypheic\0\0\0\0", "image/heic"),
        "image/heic"
    );
    assert_eq!(
        sniff(b"\0\0\0\x18ftypheix\0\0\0\0", "image/heic"),
        "image/heic"
    );
    assert_eq!(
        sniff(b"\0\0\0\x18ftypisom\0\0\0\0", "video/quicktime"),
        "video/mp4"
    );
}

#[test]
fn ooxml_takes_the_declared_ooxml_type_only() {
    let docx = zip_with(b"[Content_Types].xml", b"<?xml?>");
    assert_eq!(sniff(&docx, OOXML_TYPES[0]), OOXML_TYPES[0]);
    assert_eq!(sniff(&docx, OOXML_TYPES[1]), OOXML_TYPES[1]);
    // A declared type outside the three never becomes the answer.
    assert_eq!(sniff(&docx, "text/html"), "application/zip");
    assert_eq!(sniff(&docx, "application/zip"), "application/zip");
}

#[test]
fn odf_takes_its_mimetype_only_when_it_is_one_of_six() {
    for kind in ODF_TYPES {
        let odf = zip_with(b"mimetype", kind.as_bytes());
        assert_eq!(sniff(&odf, "application/zip"), kind);
    }
    let hostile = zip_with(b"mimetype", b"text/html");
    assert_eq!(sniff(&hostile, "text/html"), "application/zip");
    let other = zip_with(b"word/document.xml", b"x");
    assert_eq!(sniff(&other, OOXML_TYPES[0]), "application/zip");
}

#[test]
fn utf8_text_is_plain_and_csv_when_declared() {
    assert_eq!(
        sniff("héllo wörld\n".as_bytes(), "text/plain"),
        "text/plain"
    );
    assert_eq!(sniff(b"a,b\n1,2\n", "text/csv"), "text/csv");
    assert_eq!(sniff(b"a,b\n1,2\n", "image/png"), "text/plain");
    assert_eq!(sniff(b"{\"a\":1}", "application/json"), "text/plain");
    // Invalid UTF-8 and NUL are not text.
    assert_eq!(sniff(b"abc\xFF\xFEdef", "text/plain"), OCTET_STREAM);
    assert_eq!(sniff(b"abc\0def", "text/plain"), OCTET_STREAM);
}

#[test]
fn a_character_cut_by_the_window_is_still_text() {
    let mut text = vec![b'a'; SNIFF_BYTES - 1];
    text.extend_from_slice("é".as_bytes());
    assert_eq!(sniff(&text[..SNIFF_BYTES], "text/plain"), "text/plain");
    // Short input with a cut character is not.
    assert_eq!(sniff(b"abc\xC3", "text/plain"), OCTET_STREAM);
}

#[test]
fn markup_is_never_text_plain() {
    for markup in [
        &b"<html><script>x</script>"[..],
        b"  \n\t<!doctype html>",
        b"\xEF\xBB\xBF<svg xmlns='http://www.w3.org/2000/svg'/>",
        b"<?xml version='1.0'?><a/>",
    ] {
        assert_eq!(sniff(markup, "text/plain"), OCTET_STREAM, "{markup:?}");
    }
}

/// kn-dev spec p6/05 C14: only a declared `message/rfc822` whose first line is a header field
/// and whose head holds no NUL.
#[test]
fn message_rfc822_only_when_declared_and_header_shaped() {
    assert_eq!(
        sniff(b"From: a@b\r\n\r\nok", "message/rfc822"),
        "message/rfc822"
    );
    assert_eq!(
        sniff(b"no header line here", "message/rfc822"),
        "text/plain"
    );
    assert_eq!(sniff(b"Subject: x\r\n\0", "message/rfc822"), OCTET_STREAM);
    // Without the declared type it is text.
    assert_eq!(sniff(b"Subject: x\r\n\r\nbody", "text/plain"), "text/plain");
}

/// kn-dev spec p6/05 C14: mail need not be UTF-8 (a Latin-1 header, a code point cut at 8 KiB).
#[test]
fn message_rfc822_allows_8bit() {
    let mail = b"Received: from x\r\nSubject: \xE9t\xE9\r\n\r\nbody";
    assert_eq!(sniff(mail, "message/rfc822"), "message/rfc822");
    let mut cut = b"Subject: x\r\n\r\n".to_vec();
    cut.resize(SNIFF_BYTES - 1, b'a');
    cut.extend_from_slice("\u{e9}".as_bytes());
    assert_eq!(
        sniff(&cut[..SNIFF_BYTES], "message/rfc822"),
        "message/rfc822"
    );
}

#[test]
fn unknown_is_octet_stream() {
    assert_eq!(
        sniff(&[0x00, 0x01, 0x02, 0x03, 0x04], "image/png"),
        OCTET_STREAM
    );
    assert_eq!(sniff(&[], "image/png"), OCTET_STREAM);
}

#[test]
fn entries_parse_and_match() {
    assert!(entry_matches("image/png", "image/png"));
    assert!(entry_matches("Image/PNG", "image/png"));
    assert!(entry_matches("video/*", "video/mp4"));
    assert!(entry_matches("*/*", "text/html"));
    assert!(!entry_matches("image/png", "image/jpeg"));
    assert!(parse_entry("*/png").is_none());
    assert!(parse_entry("image").is_none());
    assert!(parse_entry("image/ png").is_none());
    assert!(parse_entry("/png").is_none());
}

#[test]
fn the_never_allowed_check_covers_wildcards() {
    for entry in [
        "text/html",
        "image/svg+xml",
        "*/*",
        "text/*",
        "image/*",
        "application/*",
        "application/octet-stream",
    ] {
        assert!(never_allowed_entry(entry).is_some(), "{entry}");
    }
    for entry in [
        "video/*",
        "audio/*",
        "image/png",
        "application/pdf",
        "message/rfc822",
    ] {
        assert!(never_allowed_entry(entry).is_none(), "{entry}");
    }
}

#[test]
fn declared_types_normalize() {
    assert_eq!(
        normalize_declared("Text/Plain; charset=utf-8").as_deref(),
        Some("text/plain")
    );
    assert_eq!(normalize_declared("image/*"), None);
    assert_eq!(normalize_declared("nonsense"), None);
}
