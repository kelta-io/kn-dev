//! `docs/events.md`'s stream table is generated from the stream declarations
//! (`kn_core::streams::STREAMS`); this test fails when it is stale (spec p1/05 §8).
//! Regenerate it with `KN_UPDATE_DOCS=1 cargo test -p kn-core --test events_doc`.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::time::Duration;

use kn_core::streams::STREAMS;
use kn_nats::streams::Tenancy;

const DOC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/events.md");
const BEGIN: &str = "<!-- generated: streams (crates/kn-core/tests/events_doc.rs) -->";
const END: &str = "<!-- end generated: streams -->";

fn duration(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        _ if s.is_multiple_of(3600) => format!("{} h", s / 3600),
        _ if s.is_multiple_of(60) => format!("{} min", s / 60),
        _ => format!("{s} s"),
    }
}

fn tenancy(t: Tenancy) -> String {
    match t {
        Tenancy::Tenant => "tenant".into(),
        Tenancy::Platform => "platform".into(),
        Tenancy::TenantOrPlatform => "tenant or platform".into(),
        Tenancy::Ingest { tenant_token } => format!("ingest (tenant = token {tenant_token})"),
    }
}

fn table() -> String {
    let mut out = String::from(
        "| Stream | Subjects | Tenancy per pattern | Max age | Duplicate window | Settings |\n\
         |---|---|---|---|---|---|\n",
    );
    for decl in &STREAMS {
        let subjects: Vec<String> = decl.subjects.iter().map(|s| format!("`{s}`")).collect();
        let patterns: Vec<String> = decl
            .tenancy
            .iter()
            .map(|(pattern, t)| format!("`{pattern}`: {}", tenancy(*t)))
            .collect();
        let (max_age, window) = decl.setting_keys();
        out.push_str(&format!(
            "| `{}` | {} | {} | {} | {} | `{max_age}`, `{window}` |\n",
            decl.name,
            subjects.join(", "),
            patterns.join("; "),
            duration(decl.max_age),
            duration(decl.duplicate_window),
        ));
    }
    out
}

#[test]
fn events_doc_streams_table_is_current() {
    let doc = std::fs::read_to_string(DOC).unwrap();
    let start = doc.find(BEGIN).expect("the begin marker") + BEGIN.len();
    let end = doc.find(END).expect("the end marker");
    let current = doc[start..end].trim();
    let generated = table();
    if current == generated.trim() {
        return;
    }
    if std::env::var_os("KN_UPDATE_DOCS").is_some() {
        let updated = format!("{}\n{}{}", &doc[..start], generated, &doc[end..]);
        std::fs::write(DOC, updated).unwrap();
        return;
    }
    panic!(
        "docs/events.md is stale; run `KN_UPDATE_DOCS=1 cargo test -p kn-core --test events_doc`. Expected:\n{generated}"
    );
}
