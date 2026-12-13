//! A TXT lookup through one recursive resolver (kn-dev spec p9/10 R10): one question over UDP,
//! asked again over TCP when the UDP answer is truncated, each attempt bounded by its timeout.
//! The resolver follows CNAMEs; every TXT record of the answer section counts. No cache.
//!
//! The wire format is RFC 1035's: a 12-byte header, one question of the absolute name (`.` at
//! the end, so no search domain applies), type TXT, class IN, recursion desired. Names in the
//! answer may be compressed; they are skipped, never followed past the message.

use std::net::SocketAddr;
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpStream, UdpSocket};

/// TXT (RFC 1035 3.3.14).
const TYPE_TXT: u16 = 16;
/// IN.
const CLASS_IN: u16 = 1;
/// The largest UDP answer read (EDNS is not offered, so 512 is what a resolver sends; read more
/// in case it ignores that).
const UDP_MAX: usize = 4096;

/// What one resolver answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// `NOERROR`: the TXT values of the answer, each record's character-strings joined (C17).
    Values(Vec<String>),
    /// `NXDOMAIN`.
    NxDomain,
    /// Anything else: a timeout, `SERVFAIL`, `REFUSED`, a truncated TCP answer, a transport or a
    /// format failure. Never cached, never a lapse (R14).
    Error(&'static str),
}

/// The query for `name` with id `id`: `name` without its trailing dot; labels must be 1–63
/// bytes.
pub fn query(id: u16, name: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(name.len() + 18);
    out.extend_from_slice(&id.to_be_bytes());
    // RD set; one question.
    out.extend_from_slice(&[0x01, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0]);
    for label in name.trim_end_matches('.').split('.') {
        let len = u8::try_from(label.len()).ok().filter(|l| (1..=63).contains(l))?;
        out.push(len);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    out.extend_from_slice(&TYPE_TXT.to_be_bytes());
    out.extend_from_slice(&CLASS_IN.to_be_bytes());
    Some(out)
}

/// A parsed answer: whether it was truncated, and what it says.
#[derive(Debug, PartialEq, Eq)]
pub struct Parsed {
    /// `TC`.
    pub truncated: bool,
    /// The answer.
    pub answer: Answer,
}

fn u16_at(message: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*message.get(at)?, *message.get(at + 1)?]))
}

/// The offset after the (possibly compressed) name at `at`.
fn skip_name(message: &[u8], mut at: usize) -> Option<usize> {
    // A name of at most 127 labels; a pointer ends it.
    for _ in 0..=128 {
        let len = *message.get(at)?;
        match len {
            0 => return Some(at + 1),
            l if l & 0xC0 == 0xC0 => {
                message.get(at + 1)?;
                return Some(at + 2);
            }
            l if l & 0xC0 == 0 => at += 1 + usize::from(l),
            _ => return None,
        }
    }
    None
}

/// Parses an answer to the query with id `id`; `None` for a message that is not one.
pub fn parse(id: u16, message: &[u8]) -> Option<Parsed> {
    if u16_at(message, 0)? != id {
        return None;
    }
    let flags = u16_at(message, 2)?;
    if flags & 0x8000 == 0 {
        return None;
    }
    let truncated = flags & 0x0200 != 0;
    let rcode = flags & 0x000F;
    let questions = u16_at(message, 4)?;
    let answers = u16_at(message, 6)?;
    let answer = match rcode {
        0 => {
            let mut at = 12;
            for _ in 0..questions {
                at = skip_name(message, at)? + 4;
            }
            let mut values = Vec::new();
            for _ in 0..answers {
                at = skip_name(message, at)?;
                let kind = u16_at(message, at)?;
                let class = u16_at(message, at + 2)?;
                let length = usize::from(u16_at(message, at + 8)?);
                let start = at + 10;
                let data = message.get(start..start + length)?;
                if kind == TYPE_TXT && class == CLASS_IN {
                    values.push(txt(data)?);
                }
                at = start + length;
            }
            Answer::Values(values)
        }
        3 => Answer::NxDomain,
        2 => Answer::Error("SERVFAIL"),
        5 => Answer::Error("REFUSED"),
        _ => Answer::Error("RCODE"),
    };
    Some(Parsed { truncated, answer })
}

/// One TXT record's character-strings, joined (C17); `None` when malformed or not UTF-8.
fn txt(data: &[u8]) -> Option<String> {
    let mut out = Vec::with_capacity(data.len());
    let mut at = 0;
    while at < data.len() {
        let len = usize::from(data[at]);
        out.extend_from_slice(data.get(at + 1..at + 1 + len)?);
        at += 1 + len;
    }
    String::from_utf8(out).ok()
}

/// A fresh query id.
fn fresh_id() -> u16 {
    let mut bytes = [0_u8; 2];
    if getrandom::fill(&mut bytes).is_err() {
        return 0x4b4e;
    }
    u16::from_be_bytes(bytes)
}

/// Asks `resolver` for the TXT records at `name`: up to `attempts` UDP attempts, each bounded by
/// `timeout`; a truncated UDP answer is asked again over TCP, bounded the same way.
pub async fn lookup(resolver: SocketAddr, name: &str, timeout: Duration, attempts: u32) -> Answer {
    let mut last = Answer::Error("TIMEOUT");
    for _ in 0..attempts.max(1) {
        let id = fresh_id();
        let Some(question) = query(id, name) else {
            return Answer::Error("NAME");
        };
        match tokio::time::timeout(timeout, udp(resolver, id, &question)).await {
            Ok(Ok(parsed)) if parsed.truncated => {
                return match tokio::time::timeout(timeout, tcp(resolver, id, &question)).await {
                    Ok(Ok(parsed)) if parsed.truncated => Answer::Error("TRUNCATED"),
                    Ok(Ok(parsed)) => parsed.answer,
                    Ok(Err(why)) => Answer::Error(why),
                    Err(_) => Answer::Error("TIMEOUT"),
                };
            }
            Ok(Ok(parsed)) => return parsed.answer,
            Ok(Err(why)) => last = Answer::Error(why),
            Err(_) => last = Answer::Error("TIMEOUT"),
        }
    }
    last
}

async fn udp(resolver: SocketAddr, id: u16, question: &[u8]) -> Result<Parsed, &'static str> {
    let local: SocketAddr = if resolver.is_ipv4() {
        ([0, 0, 0, 0], 0).into()
    } else {
        ([0_u16; 8], 0).into()
    };
    let socket = UdpSocket::bind(local).await.map_err(|_| "TRANSPORT")?;
    socket.connect(resolver).await.map_err(|_| "TRANSPORT")?;
    socket.send(question).await.map_err(|_| "TRANSPORT")?;
    let mut buffer = vec![0_u8; UDP_MAX];
    loop {
        let read = socket.recv(&mut buffer).await.map_err(|_| "TRANSPORT")?;
        // A stray datagram (another id) is skipped; the caller's timeout bounds the wait.
        if let Some(parsed) = parse(id, &buffer[..read]) {
            return Ok(parsed);
        }
    }
}

async fn tcp(resolver: SocketAddr, id: u16, question: &[u8]) -> Result<Parsed, &'static str> {
    let mut stream = TcpStream::connect(resolver).await.map_err(|_| "TRANSPORT")?;
    let length = u16::try_from(question.len()).map_err(|_| "NAME")?;
    let mut framed = length.to_be_bytes().to_vec();
    framed.extend_from_slice(question);
    stream.write_all(&framed).await.map_err(|_| "TRANSPORT")?;
    let mut prefix = [0_u8; 2];
    stream.read_exact(&mut prefix).await.map_err(|_| "TRANSPORT")?;
    let mut message = vec![0_u8; usize::from(u16::from_be_bytes(prefix))];
    stream.read_exact(&mut message).await.map_err(|_| "TRANSPORT")?;
    parse(id, &message).ok_or("FORMAT")
}

/// Test doubles: answers built the way a resolver builds them, and a loopback resolver
/// ([`testing::FakeDns`]) for kn-core's DB tests (feature `testing`).
#[cfg(any(test, feature = "testing"))]
#[allow(
    clippy::expect_used,
    reason = "a test double: a broken loopback socket or a poisoned table fails the test"
)]
pub mod testing {
    use std::collections::HashMap;
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};

    use tokio::net::UdpSocket;
    use tokio::task::JoinHandle;

    use super::{CLASS_IN, TYPE_TXT};

    /// What [`FakeDns`] answers for one name.
    #[derive(Clone, Debug)]
    enum Entry {
        Values(Vec<String>),
        ServFail,
    }

    struct Task(JoinHandle<()>);

    impl Drop for Task {
        fn drop(&mut self) {
            self.0.abort();
        }
    }

    /// A resolver on a loopback UDP port: a TXT question for a name it holds answers its values,
    /// one it marks [`FakeDns::fail`] `SERVFAIL`, any other `NXDOMAIN`. Names are matched folded
    /// and without the trailing dot. It stops when the last clone is dropped.
    #[derive(Clone)]
    pub struct FakeDns {
        addr: SocketAddr,
        names: Arc<Mutex<HashMap<String, Entry>>>,
        _task: Arc<Task>,
    }

    impl FakeDns {
        /// Binds `127.0.0.1:0` and starts answering.
        pub async fn start() -> Self {
            let socket = UdpSocket::bind(("127.0.0.1", 0)).await.expect("a loopback UDP port");
            let addr = socket.local_addr().expect("its address");
            let names: Arc<Mutex<HashMap<String, Entry>>> = Arc::default();
            let table = Arc::clone(&names);
            let task = tokio::spawn(async move {
                let mut buffer = vec![0_u8; 512];
                loop {
                    let Ok((read, from)) = socket.recv_from(&mut buffer).await else {
                        continue;
                    };
                    let question = &buffer[..read];
                    let Some(name) = question_name(question) else {
                        continue;
                    };
                    let entry = table.lock().expect("the table").get(&name).cloned();
                    let reply = match entry {
                        Some(Entry::Values(values)) => {
                            let records: Vec<Vec<&str>> = values.iter().map(|v| vec![v.as_str()]).collect();
                            answer(question, 0, false, &records, false)
                        }
                        Some(Entry::ServFail) => answer(question, 2, false, &[], false),
                        None => answer(question, 3, false, &[], false),
                    };
                    let _ = socket.send_to(&reply, from).await;
                }
            });
            Self {
                addr,
                names,
                _task: Arc::new(Task(task)),
            }
        }

        /// Its address, for `domains.dns.resolvers`.
        pub fn addr(&self) -> SocketAddr {
            self.addr
        }

        /// `name` answers `values` (each one TXT record).
        pub fn set(&self, name: &str, values: &[&str]) {
            let values = values.iter().map(|v| (*v).to_owned()).collect();
            self.names
                .lock()
                .expect("the table")
                .insert(fold(name), Entry::Values(values));
        }

        /// `name` answers `SERVFAIL`.
        pub fn fail(&self, name: &str) {
            self.names
                .lock()
                .expect("the table")
                .insert(fold(name), Entry::ServFail);
        }

        /// `name` answers `NXDOMAIN` again.
        pub fn remove(&self, name: &str) {
            self.names.lock().expect("the table").remove(&fold(name));
        }
    }

    fn fold(name: &str) -> String {
        name.trim_end_matches('.').to_ascii_lowercase()
    }

    /// The question's name, folded, from a query message.
    fn question_name(message: &[u8]) -> Option<String> {
        let mut at = 12;
        let mut labels = Vec::new();
        loop {
            let len = usize::from(*message.get(at)?);
            at += 1;
            if len == 0 {
                break;
            }
            labels.push(String::from_utf8_lossy(message.get(at..at + len)?).to_ascii_lowercase());
            at += len;
        }
        Some(labels.join("."))
    }

    /// An answer to `question` with `rcode`, `truncated`, and one TXT record per entry of
    /// `records` (each a list of character-strings), after a CNAME when `cname` is set.
    pub fn answer(question: &[u8], rcode: u8, truncated: bool, records: &[Vec<&str>], cname: bool) -> Vec<u8> {
        let mut out = question[..2].to_vec();
        let flags: u16 = 0x8180 | if truncated { 0x0200 } else { 0 } | u16::from(rcode & 0x0F);
        out.extend_from_slice(&flags.to_be_bytes());
        out.extend_from_slice(&[0, 1]);
        let count = u16::try_from(records.len() + usize::from(cname)).unwrap_or(0);
        out.extend_from_slice(&count.to_be_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&question[12..]);
        if cname {
            // The question's name (a pointer to offset 12) is a CNAME of `t.<name>` (compressed).
            out.extend_from_slice(&[0xC0, 12, 0, 5, 0, 1, 0, 0, 0, 60]);
            out.extend_from_slice(&[0, 4, 1, b't', 0xC0, 12]);
        }
        for strings in records {
            out.extend_from_slice(&[0xC0, 12]);
            out.extend_from_slice(&TYPE_TXT.to_be_bytes());
            out.extend_from_slice(&CLASS_IN.to_be_bytes());
            out.extend_from_slice(&[0, 0, 0, 60]);
            let data: Vec<u8> = strings
                .iter()
                .flat_map(|s| {
                    let mut chunk = vec![u8::try_from(s.len()).unwrap_or(0)];
                    chunk.extend_from_slice(s.as_bytes());
                    chunk
                })
                .collect();
            out.extend_from_slice(&u16::try_from(data.len()).unwrap_or(0).to_be_bytes());
            out.extend_from_slice(&data);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_query_is_absolute_txt_in_with_recursion() {
        let q = query(0x1234, "_kn-challenge.portal.example.").unwrap();
        assert_eq!(&q[..4], &[0x12, 0x34, 0x01, 0x00]);
        assert_eq!(&q[12..26], b"\x0d_kn-challenge");
        assert_eq!(&q[q.len() - 5..], &[0, 0, 16, 0, 1]);
        assert!(query(1, "a..b").is_none());
    }

    #[test]
    fn answers_parse() {
        let q = query(7, "x.example").unwrap();
        let a = testing::answer(&q, 0, false, &[vec!["v=spf1 -all"], vec!["kn-", "proof"]], true);
        let parsed = parse(7, &a).unwrap();
        assert_eq!(
            parsed.answer,
            Answer::Values(vec!["v=spf1 -all".into(), "kn-proof".into()])
        );
        assert!(parse(8, &a).is_none(), "another id");
        assert_eq!(
            parse(7, &testing::answer(&q, 3, false, &[], false)).unwrap().answer,
            Answer::NxDomain
        );
        assert!(parse(7, &testing::answer(&q, 0, true, &[], false)).unwrap().truncated);
        assert!(parse(7, &a[..a.len() - 3]).is_none(), "a cut message");
    }
}
