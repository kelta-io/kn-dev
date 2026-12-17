//! The probe guest. `write.capability` picks a behavior, and `write.settings` carries its
//! arguments as plain text, split at `|`. A result the host should see comes back as a rejection
//! whose message is the result.

wit_bindgen::generate!({
    world: "write",
    path: "../../wit/kn-extension",
});

use std::hint::black_box;
use std::sync::atomic::{AtomicU64, Ordering};

use exports::kn::extension::hooks::{DeleteVerdict, Guest as Hooks, SaveVerdict, Write};
use exports::kn::extension::validators::{Guest as Validators, Problem};
use kn::extension::log::{self, Level};
use kn::extension::records::{self, ReadError};
use kn::extension::types::{CallerKind, Operation};

struct Probe;

/// A value one call writes and the next must not see.
static CANARY: AtomicU64 = AtomicU64::new(0);

fn say(message: impl Into<String>) -> SaveVerdict {
    SaveVerdict::Reject(vec![Problem {
        field: None,
        code: None,
        message: message.into(),
    }])
}

fn problem(field: Option<&str>, code: Option<&str>, message: &str) -> Problem {
    Problem {
        field: field.map(str::to_owned),
        code: code.map(str::to_owned),
        message: message.to_owned(),
    }
}

fn read_error(error: &ReadError) -> String {
    match error {
        ReadError::NotDeclared => "not-declared".to_owned(),
        ReadError::Forbidden => "forbidden".to_owned(),
        ReadError::LimitExceeded => "limit-exceeded".to_owned(),
        ReadError::InvalidFilter(why) => format!("invalid-filter: {why}"),
        ReadError::Unavailable => "unavailable".to_owned(),
    }
}

#[inline(never)]
fn deep(n: u64) -> u64 {
    if black_box(n) == u64::MAX {
        0
    } else {
        deep(n + 1) + black_box(1)
    }
}

fn spin(rounds: u64) -> u64 {
    let mut x = 1u64;
    for i in 0..rounds {
        x = black_box(x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(i));
    }
    x
}

impl Hooks for Probe {
    fn before_save(write: Write) -> SaveVerdict {
        let args: Vec<&str> = write.settings.split('|').collect();
        let arg = |n: usize| args.get(n).copied().unwrap_or("");
        let number = |n: usize| arg(n).parse::<usize>().unwrap_or(0);
        match write.capability.as_str() {
            "dry-run" => {
                let value = if kn::extension::write_context::dry_run() {
                    r#"{"note":"preview"}"#
                } else {
                    r#"{"note":"committed"}"#
                };
                SaveVerdict::Change(value.to_owned())
            }
            "allow" => SaveVerdict::Allow,
            "change" => SaveVerdict::Change(r#"{"note":"set by the probe"}"#.to_owned()),
            "change-text" => SaveVerdict::Change(arg(0).to_owned()),
            "reject" => SaveVerdict::Reject(vec![problem(
                Some("name"),
                Some("PROBE_REJECTED"),
                "The probe rejects this record",
            )]),
            "reject-none" => SaveVerdict::Reject(Vec::new()),
            "conflict" => SaveVerdict::Conflict(problem(None, Some("PROBE_CONFLICT"), "The probe has a conflict")),
            "echo" => say(format!(
                "{}|{}|{}|{:?}|{:?}|{:?}|{:?}|{}|{:?}|{:?}|{}|{}|{}",
                write.tenant_id,
                write.collection,
                match write.operation {
                    Operation::Create => "create",
                    Operation::Update => "update",
                    Operation::Delete => "delete",
                },
                write.record_id,
                write.before,
                write.after,
                write.changed,
                match write.caller.kind {
                    CallerKind::User => "user",
                    CallerKind::Service => "service",
                    CallerKind::PlatformAdmin => "platform-admin",
                    CallerKind::Guest => "guest",
                },
                write.caller.user_id,
                write.change_source,
                write.locale,
                write.now,
                write.settings,
            )),
            "loop" => loop {
                black_box(spin(1000));
            },
            "spin" => {
                black_box(spin(number(0) as u64));
                SaveVerdict::Allow
            }
            "bomb" => {
                let mut held = Vec::new();
                loop {
                    held.push(black_box(vec![1u8; 1 << 20]));
                }
            }
            "grow" => {
                // Asks for memory and reports whether it got it, without trapping.
                let mut held: Vec<u8> = Vec::new();
                match held.try_reserve_exact(number(0)) {
                    Ok(()) => {
                        held.resize(number(0), 1);
                        say(format!("got {}", black_box(&held).len()))
                    }
                    Err(_) => say("refused"),
                }
            }
            "deep" => say(deep(0).to_string()),
            "trap" => panic!("probe panic"),
            "exit" => std::process::exit(3),
            "problems" => SaveVerdict::Reject((0..number(0)).map(|_| problem(None, None, "x")).collect()),
            "message" => say(arg(1).repeat(number(0))),
            "code" => SaveVerdict::Reject(vec![problem(None, Some(arg(0)), "a problem")]),
            "big" => SaveVerdict::Reject((0..number(0)).map(|_| problem(None, None, &"m".repeat(1000))).collect()),
            "canary-set" => {
                CANARY.store(0xC0FF_EE00_C0FF_EE00, Ordering::Relaxed);
                say(format!("{:x}", CANARY.load(Ordering::Relaxed)))
            }
            "canary-get" => say(format!("{:x}", CANARY.load(Ordering::Relaxed))),
            "env" => say(format!(
                "vars={} args={} cwd={}",
                std::env::vars().count(),
                std::env::args().count(),
                std::env::current_dir().map_or_else(|_| "none".to_owned(), |d| d.display().to_string())
            )),
            "fs" => {
                let root = std::fs::read_dir("/")
                    .map_or_else(|e| format!("{:?}", e.kind()), |d| format!("{} entries", d.count()));
                let open =
                    std::fs::File::open(arg(0)).map_or_else(|e| format!("{:?}", e.kind()), |_| "opened".to_owned());
                let write = std::fs::write("out.txt", "x")
                    .map_or_else(|e| format!("{:?}", e.kind()), |()| "written".to_owned());
                say(format!("root={root} open={open} write={write}"))
            }
            "stdout" => {
                println!("to stdout");
                eprintln!("to stderr");
                // stderr is unbuffered: text without a newline still arrives.
                eprint!("no newline");
                SaveVerdict::Allow
            }
            "stdout-flood" => {
                for n in 0..number(0) {
                    println!("line {n}");
                }
                SaveVerdict::Allow
            }
            "log" => {
                log::write(Level::Debug, "a debug line");
                log::write(Level::Error, "an error line");
                SaveVerdict::Allow
            }
            "log-flood" => {
                for n in 0..number(0) {
                    log::write(Level::Info, &format!("line {n}"));
                }
                SaveVerdict::Allow
            }
            "log-big" => {
                log::write(Level::Info, &"x".repeat(number(0)));
                SaveVerdict::Allow
            }
            "log-loop" => loop {
                log::write(Level::Info, "again");
            },
            "clock" => {
                let wall = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_micros());
                let start = std::time::Instant::now();
                std::thread::sleep(std::time::Duration::from_secs(3600));
                let again = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_micros());
                say(format!(
                    "wall={wall} again={again} elapsed={}",
                    start.elapsed().as_nanos()
                ))
            }
            "sleep-loop" => loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
            },
            "random" => {
                use std::hash::{BuildHasher, Hasher};
                let a = std::hash::RandomState::new().build_hasher().finish();
                let b = std::hash::RandomState::new().build_hasher().finish();
                say(format!("{a:016x}{b:016x}"))
            }
            "nan" => {
                // An arithmetic NaN carries its operand's payload unless the engine canonicalizes.
                let payload = f32::from_bits(black_box(0x7fa0_1234));
                let result = black_box(payload) * black_box(1.5f32);
                let wide = f64::from_bits(black_box(0x7ff4_0000_0000_beef)) + black_box(1.0f64);
                say(format!("{:08x} {:016x}", result.to_bits(), wide.to_bits()))
            }
            "get" => match records::get(arg(0), arg(1)) {
                Ok(Some(record)) => say(format!("found {record}")),
                Ok(None) => say("none"),
                Err(error) => say(read_error(&error)),
            },
            "find" => match records::find(arg(0), arg(1), arg(2).parse().unwrap_or(0)) {
                Ok(found) => say(format!("found {}", found.len())),
                Err(error) => say(read_error(&error)),
            },
            "find-many" => {
                let mut results = Vec::new();
                for _ in 0..number(0) {
                    results.push(match records::find(arg(1), "", 10) {
                        Ok(found) => format!("found {}", found.len()),
                        Err(error) => read_error(&error),
                    });
                }
                say(results.join(","))
            }
            "long-names" => {
                let long = "c".repeat(number(0));
                let get = match records::get(&long, "id") {
                    Ok(_) => "ok".to_owned(),
                    Err(error) => read_error(&error),
                };
                let id = match records::get("things", &long) {
                    Ok(Some(_)) => "some".to_owned(),
                    Ok(None) => "none".to_owned(),
                    Err(error) => read_error(&error),
                };
                let filter = match records::find("things", &"f".repeat(number(1)), 1) {
                    Ok(_) => "ok".to_owned(),
                    Err(error) => read_error(&error),
                };
                say(format!("{get}|{id}|{filter}"))
            }
            other => say(format!("unknown capability {other}")),
        }
    }

    fn before_delete(write: Write) -> DeleteVerdict {
        match write.capability.as_str() {
            "keep" => DeleteVerdict::Reject(vec![problem(None, Some("PROBE_KEPT"), "The probe keeps this record")]),
            "conflict" => DeleteVerdict::Conflict(problem(None, None, "The probe has a conflict")),
            "trap" => panic!("probe panic"),
            _ => DeleteVerdict::Allow,
        }
    }
}

impl Validators for Probe {
    fn validate(write: Write) -> Vec<Problem> {
        match write.capability.as_str() {
            "bad-code" => vec![problem(Some("code"), Some("PROBE_BAD_CODE"), "The code is bad")],
            "many" => (0..write.settings.parse::<usize>().unwrap_or(0))
                .map(|_| problem(None, None, "x"))
                .collect(),
            "trap" => panic!("probe panic"),
            _ => Vec::new(),
        }
    }
}

export!(Probe);
