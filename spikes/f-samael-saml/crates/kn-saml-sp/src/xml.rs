//! Small XML / binding helpers that samael does not provide.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use quick_xml::events::Event;
use std::collections::HashMap;
use std::io::{Read, Write};

/// Hard cap on an inbound SAML message (decoded or inflated).
pub const MAX_MESSAGE_BYTES: usize = 512 * 1024;

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

pub fn deflate_b64(xml: &str) -> String {
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
    enc.write_all(xml.as_bytes()).expect("write to Vec");
    STANDARD.encode(enc.finish().expect("finish deflate"))
}

pub fn inflate_b64(b64: &str) -> Result<String, String> {
    let raw = STANDARD.decode(b64.trim()).map_err(|e| format!("base64: {e}"))?;
    let mut out = Vec::new();
    DeflateDecoder::new(&raw[..])
        .take(MAX_MESSAGE_BYTES as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("inflate: {e}"))?;
    if out.len() > MAX_MESSAGE_BYTES {
        return Err("inflated message too large".into());
    }
    String::from_utf8(out).map_err(|_| "message is not UTF-8".into())
}

pub fn decode_b64(b64: &str) -> Result<String, String> {
    if b64.len() > MAX_MESSAGE_BYTES * 2 {
        return Err("message too large".into());
    }
    let raw = STANDARD.decode(b64.trim()).map_err(|e| format!("base64: {e}"))?;
    String::from_utf8(raw).map_err(|_| "message is not UTF-8".into())
}

/// An unverified look at a message. Used only to pick a validation mode (solicited or not)
/// and to read fields samael's structs lack; every value used for a decision after this
/// comes from samael's verified output or is checked against it.
#[derive(Debug, Default)]
pub struct Peek {
    pub root_local: String,
    pub root_attrs: HashMap<String, String>,
    pub local_names: Vec<String>,
    /// Text of the first `SessionIndex` element (LogoutRequest).
    pub session_index: Option<String>,
}

pub fn peek(xml: &str) -> Result<Peek, String> {
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut p = Peek::default();
    let mut in_session_index = false;
    loop {
        match reader.read_event().map_err(|e| format!("xml: {e}"))? {
            Event::Start(e) | Event::Empty(e) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).to_string();
                if p.root_local.is_empty() {
                    p.root_local = local.clone();
                    for a in e.attributes().flatten() {
                        let k = String::from_utf8_lossy(a.key.local_name().as_ref()).to_string();
                        let v = String::from_utf8_lossy(&a.value).to_string();
                        p.root_attrs.insert(k, v);
                    }
                }
                in_session_index = local == "SessionIndex" && p.session_index.is_none();
                p.local_names.push(local);
            }
            Event::Text(t) if in_session_index => {
                p.session_index = Some(String::from_utf8_lossy(t.as_ref()).trim().to_string());
                in_session_index = false;
            }
            Event::End(_) => in_session_index = false,
            Event::DocType(_) => return Err("DOCTYPE is not allowed in SAML messages".into()),
            Event::Eof => break,
            _ => {}
        }
    }
    if p.root_local.is_empty() {
        return Err("no root element".into());
    }
    Ok(p)
}

/// samael's `Signature::template` hardcodes a SHA-1 digest (with RSA-SHA256). Modern Java
/// IdPs (Keycloak on JDK 21) refuse SHA-1 digests, so patch the template to SHA-256.
pub fn sha256_signature_template(id: &str, cert: &samael::crypto::CertificateDer) -> samael::signature::Signature {
    let mut sig = samael::signature::Signature::template(id, cert);
    for r in &mut sig.signed_info.reference {
        r.digest_method.algorithm = samael::signature::DigestAlgorithm::Sha256;
    }
    sig
}

pub fn random_id() -> String {
    let bytes: [u8; 20] = rand::random();
    let mut s = String::from("_");
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}
