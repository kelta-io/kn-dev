//! kn-notify's own module version (kn-dev spec p4/07 C19, C27): the manifest `kn-module.json` and
//! the package document `kn-package.json`, read in place from kn-protocol `modules/kn-notify/`
//! through the link `module` (kn-dev spec ops/monorepo D6).
//!
//! Its migrate registers this version (`seed-notify-module`), so kn-core carries no copy of it.
//! The service reads its own content (setting definitions, the flow tool, the credential type,
//! the route declarations) from the same document, so what it serves is what it registered.
use bytes::Bytes;
use serde::Deserialize;
use std::{collections::BTreeMap, sync::LazyLock};

/// The module id.
pub const MODULE_ID: &str = "kn-notify";
/// The manifest, as kn-protocol publishes it.
pub const MANIFEST: &[u8] = include_bytes!("../module/kn-module.json");
/// The package document the manifest's `package.sha256` names.
pub const PACKAGE: &[u8] = include_bytes!("../module/kn-package.json");

#[derive(Deserialize)]
struct Document {
    files: Vec<File>,
}

#[derive(Deserialize)]
struct File {
    path: String,
    content: String,
}

static FILES: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    serde_json::from_slice::<Document>(PACKAGE)
        .map(|document| {
            document
                .files
                .into_iter()
                .map(|file| (file.path, file.content))
                .collect()
        })
        .unwrap_or_default()
});

/// The content of the package's file at `path` (`records/flow-tools.json`), or `""` when the
/// package has none: a reader then finds nothing, and the package tests fail.
pub fn file(path: &str) -> &'static str {
    FILES.get(path).map_or("", String::as_str)
}

/// The version this build registers and serves.
pub fn version() -> String {
    serde_json::from_slice::<serde_json::Value>(MANIFEST)
        .ok()
        .and_then(|manifest| manifest["version"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The checked seed module of this build: spec p4/01 C22's checks of the two files.
///
/// # Errors
/// Every problem the checks found.
pub fn seed_module() -> Result<core_modules::seed::SeedModule, Vec<String>> {
    core_modules::seed::check(
        MODULE_ID,
        Bytes::from_static(MANIFEST),
        Bytes::from_static(PACKAGE),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use super::*;
    use crate::template;
    use kn_template::Limits;
    use serde_json::{Value, json};

    fn record(key: &str) -> Value {
        let all: Value = serde_json::from_str(file("records/message-templates.json")).unwrap();
        let records = all["records"].as_array().unwrap();
        let found = records.iter().find(|record| record["key"] == key);
        found.unwrap().clone()
    }

    /// The packaged template `key` as core answers a variant of it: a designed mail's sources
    /// beside what it does not hold (kn-dev spec p8/45 R30).
    pub(crate) fn template(key: &str) -> Value {
        let mut record = record(key);
        if let Some(body) = record.as_object_mut().unwrap().remove("body") {
            let sources =
                core_metadata::message_templates::body::compile(&body, &record["variables"])
                    .unwrap();
            record["html"] = json!(sources.html);
            record["text"] = json!(sources.text);
        }
        let record = record.as_object_mut().unwrap();
        record.remove("key");
        record.remove("name");
        Value::Object(record.clone())
    }

    /// (subject, HTML, text, the channel parts) of the packaged `key` with `variables`, which its own
    /// schema admits.
    fn rendered(key: &str, variables: &Value) -> (String, String, String, String) {
        let record = template(key);
        let problems = core_catalogs::json_schema::validate(&record["variables"], variables, 1_000);
        assert!(problems.is_empty(), "{variables}: {problems:?}");
        let source = |part: &str| record[part].as_str().unwrap();
        let limits = Limits {
            fuel: 50_000,
            max_bytes: 262_144,
        };
        let brand = template::Brand::default();
        let recipient = kn_config::Secret::new("someone@example.com".to_owned());
        let mail = template::render(
            template::Sources {
                subject: source("subject"),
                html: source("html"),
                text: record["text"].as_str(),
            },
            template::Context {
                tenant_name: "Example Company",
                tenant_slug: "example",
                tenant_brand: &brand,
                tenant_app_url: "https://kn.test/example",
                recipient: &recipient,
                variables,
            },
            limits,
        )
        .unwrap();
        let mut parts = String::new();
        for (channel, sources) in record["channels"].as_object().unwrap() {
            for (part, source) in sources.as_object().unwrap() {
                let context = template::PartContext {
                    tenant_name: "Example Company",
                    tenant_slug: "example",
                    tenant_brand: &brand,
                    tenant_app_url: "https://kn.test/example",
                    variables,
                };
                let limits = Limits {
                    fuel: 50_000,
                    max_bytes: 16_384,
                };
                let text =
                    template::render_channel_part(source.as_str().unwrap(), &context, limits)
                        .unwrap();
                parts.push_str(&format!("{channel}.{part}={}\n", text.expose()));
            }
        }
        let text = mail.text.unwrap().expose().clone();
        (
            mail.subject.expose().clone(),
            mail.html.expose().clone(),
            text,
            parts,
        )
    }

    /// Kn-dev spec p11/06 R17, R18, R20, R22: what a delivered report says, in order; the least it
    /// can be is a title; no subject and no push names a figure.
    #[test]
    fn a_report_delivery_reads_well() {
        let full = json!({
            "report": "Won deals <2026>", "because": "Revenue is above 100.",
            "figures": [
                {"label": "Revenue", "value": "1,204", "change": "+12% on last month"},
                {"label": "Deals", "value": "31"},
                {"label": "Average", "value": "39", "change": "-3%"},
            ],
            "summary": "Revenue rose.\nDeals fell.", "chart": true, "files": 2, "tooLarge": true,
            "address": "https://kn.test/example/app/reports/r1?a=1&b=2", "place": "North Branch",
            "stopUrl": "kn-stop-1", "test": true,
        });
        let (subject, html, text, parts) = rendered("report.delivery", &full);
        assert_eq!(subject, "Your scheduled report");
        for words in [&html.replace("&#x2f;", "/"), &text] {
            let mut at = 0;
            for next in [
                "This is a test.",
                "Won deals",
                "Revenue is above 100.",
                "1,204",
                "+12% on last month",
                "31",
                "-3%",
                "Revenue rose.",
                "2 files are attached.",
                "A file was too large to send. Open the report to get it.",
                "https://",
                "It shows what you can see in Example Company, for North Branch.",
                "kn-stop-1",
            ] {
                at += words[at..]
                    .find(next)
                    .unwrap_or_else(|| panic!("no {next} after {at} in {words}"));
            }
        }
        assert_eq!(html.matches("1,204").count(), 1, "the first figure once");
        assert!(html.contains("Won deals &lt;2026&gt;"), "{html}");
        assert!(html.contains("<img src=\"cid:chart\" alt=\"Won deals &lt;2026&gt;\""));
        assert!(html.contains(">Stop getting this report</a>"));
        assert!(text.contains("Revenue: 1,204 (+12% on last month)\nDeals: 31\n"));
        assert!(parts.contains("in-app.body=Won deals <2026>\n"), "{parts}");
        assert!(parts.contains("push.body=Won deals <2026>\n"), "{parts}");
        assert!(parts.contains("in-app.title=Your report is ready\n"));
        assert!(parts.contains("Deals: 31\n"), "{parts}");
        assert!(!parts.contains("kn-stop"), "{parts}");

        let copy = json!({
            "report": "Won deals", "copyOf": {"name": "Ada Example", "people": 13},
            "files": 1, "tooLarge": true, "ask": "Ada Example",
        });
        let (subject, html, text, _) = rendered("report.delivery", &copy);
        assert_eq!(subject, "A copy of a report");
        for words in [&text, &html.replace("&#x27;", "'")] {
            for said in [
                "A copy of Ada Example's report, sent to 13 people.",
                "A file is attached.",
                "A file was too large to send. Ask Ada Example for it.",
                "The figures are from Ada Example's records in Example Company.",
            ] {
                assert!(words.contains(said), "{said}: {words}");
            }
            assert!(!words.contains("http"), "no button: {words}");
        }

        // Figures in mail switched off, or a person without the permission to take figures away.
        let least = json!({"report": "Won deals", "address": "https://kn.test/r"});
        let (_, html, text, _) = rendered("report.delivery", &least);
        assert!(!html.contains("<table") && !html.contains("<img"), "{html}");
        assert_eq!(
            text,
            "Won deals\n\nOpen the report: https://kn.test/r\n\nIt shows what you can see in Example Company.\n"
        );
    }

    /// R18 and the run's own problems: each says one thing and what to do.
    #[test]
    fn every_schedule_problem_says_what_to_do() {
        let record = record("report.schedule_problem");
        let problems = record["variables"]["properties"]["problem"]["enum"].as_array();
        let mut said = std::collections::BTreeSet::new();
        for problem in problems.unwrap() {
            let variables = json!({"report": "Won deals", "problem": problem});
            let (subject, _, text, parts) = rendered("report.schedule_problem", &variables);
            assert_eq!(subject, "A scheduled report needs your attention");
            let sentence = text
                .strip_prefix("Won deals\n\n")
                .unwrap()
                .trim()
                .to_owned();
            assert!(
                sentence.ends_with('.') && parts.contains(&sentence),
                "{text}"
            );
            assert!(said.insert(sentence), "{problem} says what another does");
        }
        assert_eq!(said.len(), 11);
    }

    /// Core's own save checks pass for the package's templates.
    #[test]
    fn the_packaged_templates_pass_cores_checks() {
        let all: Value = serde_json::from_str(file("records/message-templates.json")).unwrap();
        let records = all["records"].as_array().unwrap();
        let keys = records
            .iter()
            .map(|record| record["key"].as_str().unwrap().to_owned())
            .collect();
        for record in records {
            let errors = core_metadata::message_templates::errors(
                record.as_object().unwrap(),
                &keys,
                &std::collections::BTreeSet::new(),
                1_000_000,
            );
            assert!(errors.is_empty(), "{}: {errors:?}", record["key"]);
        }
    }

    /// Kn-dev spec p8/45 R40: every packaged mail is designed, but the one with a table of rows and
    /// the pieces of a page.
    #[test]
    fn the_packaged_mails_are_designed() {
        let all: Value = serde_json::from_str(file("records/message-templates.json")).unwrap();
        for record in all["records"].as_array().unwrap() {
            let key = record["key"].as_str().unwrap();
            let html = key == "report.delivery"
                || key.starts_with("notify.unsubscribe.")
                || key.starts_with("notify.stop.");
            assert_eq!(record["body"].is_null(), html, "{key}");
        }
    }

    #[test]
    /// The manifest's `version` is module data, the registry version a tenant installs, changed only
    /// in kn-protocol; it is not the crate's build version (kn-dev spec ops/monorepo D6).
    fn the_manifest_is_a_semver_version_with_its_action_job_and_port() {
        let manifest: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
        assert_eq!(manifest["id"], MODULE_ID);
        let version = version();
        let parts: Vec<&str> = version.split('.').collect();
        assert!(
            parts.len() == 3
                && parts
                    .iter()
                    .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())),
            "{version}"
        );
        assert_eq!(manifest["tier"], "platform");
        assert_eq!(manifest["actions"][0]["key"], "email");
        assert_eq!(manifest["actions"][0]["runtime"], "native");
        assert_eq!(manifest["jobs"][0]["key"], "email-log.retention");
        assert_eq!(manifest["provides"][0]["port"], "kn-notify.send");
        assert_eq!(manifest["provides"][0]["operations"][0]["op"], "send");
        assert_eq!(
            manifest["package"]["sha256"].as_str().unwrap(),
            kn_jose_hex(PACKAGE)
        );
        assert!(seed_module().is_ok(), "{:?}", seed_module().err());
        for path in [
            "package.json",
            "platform/setting-definitions.json",
            "records/flow-tools.json",
            "records/credential-types.json",
            "records/job-types.json",
            "records/scheduled-jobs.json",
            "routes.json",
        ] {
            assert!(!file(path).is_empty(), "{path}");
        }
        assert!(file("collections/message-templates.json").is_empty());
    }

    fn kn_jose_hex(bytes: &[u8]) -> String {
        use sha2::Digest as _;
        sha2::Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}
