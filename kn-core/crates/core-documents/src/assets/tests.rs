#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13];
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    bytes
}

fn jpeg(width: u16, height: u16) -> Vec<u8> {
    let mut bytes = vec![0xff, 0xd8];
    // APP0 (JFIF), 16 bytes long.
    bytes.extend_from_slice(&[0xff, 0xe0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0]);
    // SOF0: length 17, precision 8, height, width, 3 components.
    bytes.extend_from_slice(&[0xff, 0xc0, 0, 17, 8]);
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    bytes.extend_from_slice(&[0xff, 0xd9]);
    bytes
}

fn item(media_type: &str, bytes: &[u8]) -> Map<String, Value> {
    json!({"key": "logo", "label": "Logo", "mediaType": media_type, "content": STANDARD.encode(bytes)})
        .as_object()
        .unwrap()
        .clone()
}

fn codes(errors: &[FieldError]) -> Vec<String> {
    errors.iter().map(|e| e.code().to_owned()).collect()
}

/// C9: a PNG and a JPEG are read by their signature and header.
#[test]
fn png_and_jpeg_are_accepted() {
    assert_eq!(sniff(&png(120, 40)), Some((Format::Png, 120, 40)));
    assert_eq!(sniff(&jpeg(640, 480)), Some((Format::Jpeg, 640, 480)));
    assert!(problems(&item("image/png", &png(120, 40)), MAX_BYTES_DEFAULT).is_empty());
    assert!(problems(&item("image/jpeg", &jpeg(640, 480)), MAX_BYTES_DEFAULT).is_empty());
}

/// C9: SVG, GIF and text are no asset, whatever `mediaType` says; and a `mediaType` the bytes
/// disagree with is refused.
#[test]
fn svg_is_refused() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#;
    for bytes in [&svg[..], b"GIF89a\x01\x00\x01\x00", b"hello"] {
        let errors = problems(&item("image/png", bytes), MAX_BYTES_DEFAULT);
        assert_eq!(codes(&errors), [ASSET_TYPE]);
        assert_eq!(errors[0].pointer(), "/data/attributes/content");
    }
    assert_eq!(
        codes(&problems(&item("image/jpeg", &png(10, 10)), MAX_BYTES_DEFAULT)),
        [ASSET_TYPE]
    );
}

/// C9: wider or taller than 4096 pixels, or larger than `documents.assets.max-bytes` decoded.
#[test]
fn the_pixel_cap() {
    assert!(problems(&item("image/png", &png(4096, 4096)), MAX_BYTES_DEFAULT).is_empty());
    for (width, height) in [(4097, 10), (10, 4097), (0, 10)] {
        let errors = problems(&item("image/png", &png(width, height)), MAX_BYTES_DEFAULT);
        assert_eq!(codes(&errors), [ASSET_TOO_LARGE], "{width}x{height}");
    }
    let mut big = png(10, 10);
    big.resize(2048, 0);
    let errors = problems(&item("image/png", &big), 1024);
    assert_eq!(codes(&errors), [ASSET_TOO_LARGE]);
    assert_eq!(errors[0].meta["limit"], json!(1024));
}

/// The decoded size is read from the base64 length, padding included.
#[test]
fn decoded_len_counts_padding() {
    for n in 0..10 {
        let bytes = vec![7_u8; n];
        assert_eq!(decoded_len(&STANDARD.encode(&bytes)), n as u64);
    }
}
