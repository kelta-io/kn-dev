#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use uuid::Uuid;

use super::*;
use crate::push::{self, CommitTitle, Outcome, Prepared};
use crate::testing::{self, CallKind, FakeGitHub, MemoryHost, Scripted, TestClock};

const OWNER: &str = "acme";
const NAME: &str = "config";
const TOKEN: &str = "ghp_drift";
const CANARY_TEXT: &str = "secret-looking-value-42";
const CANARY_PATH: &str = "collections/k~canary-path.json";

/// A host serving a fixed export, counting its calls.
struct Export {
    files: BTreeMap<String, String>,
    calls: Mutex<Vec<String>>,
}

impl Export {
    fn new(pairs: &[(&str, &str)]) -> Self {
        Self {
            files: pairs.iter().map(|(p, t)| ((*p).to_owned(), (*t).to_owned())).collect(),
            calls: Mutex::new(Vec::new()),
        }
    }
}

impl DriftHost for Export {
    fn export<'a>(
        &'a self,
        _token: DriftExport,
        environment: &'a str,
    ) -> BoxFuture<'a, Result<BTreeMap<String, String>, Code>> {
        self.calls.lock().unwrap().push(environment.to_owned());
        let files = self.files.clone();
        Box::pin(async move { Ok(files) })
    }
}

fn connection() -> Connection {
    Connection {
        branch: String::new(),
        path: ".".to_owned(),
        environment: "default".to_owned(),
        branch_prefix: "kelta/save/".to_owned(),
        allow_public_repository: false,
    }
}

const BASE: [(&str, &str); 3] = [
    ("README.md", "# config\n"),
    ("collections/k~accounts.json", "old\n"),
    ("collections/k~gone.json", "gone\n"),
];

const EXPORT: [(&str, &str); 4] = [
    ("config-tree.json", "{\"manifest\": true}\n"),
    ("collections/k~accounts.json", "new\n"),
    ("environments/e~default.json", "{}\n"),
    ("environments/e~prod.json", "{\"other\": true}\n"),
];

fn world() -> (Arc<TestClock>, Arc<FakeGitHub>) {
    let clock = TestClock::new();
    let fake = FakeGitHub::new(&url::Url::parse(testing::API_BASE).unwrap(), clock.clone());
    fake.add_repository(OWNER, NAME, &BASE);
    fake.add_token(OWNER, NAME, TOKEN, true);
    (clock, fake)
}

#[tokio::test(start_paused = true)]
async fn unconfigured_runs_call_nothing() {
    let host = Export::new(&EXPORT);
    let output = run(None, &host).await.unwrap();
    assert_eq!(output, DriftOutput::unconfigured());
    assert_eq!(serde_json::to_value(&output).unwrap(), json!({"configured": false}));
    assert!(host.calls.lock().unwrap().is_empty(), "no export");

    // A configured run with a transport that answers nothing: the export comes first, and
    // nothing else is attempted after the first call fails.
    let script = Scripted::new();
    let client = testing::client_for(
        script.clone(),
        TestClock::new(),
        (OWNER, NAME),
        TOKEN,
        Duration::from_secs(60),
    )
    .unwrap();
    let connection = connection();
    let connected = Connected {
        client: &client,
        connection: &connection,
        max_tree_entries: 100,
    };
    assert_eq!(run(Some(connected), &host).await, Err(Code::Unreachable));
    assert_eq!(
        *host.calls.lock().unwrap(),
        ["default"],
        "the environment, not the overlay's path"
    );
    assert_eq!(script.seen().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn counts_match_a_push_on_the_same_head() {
    let (clock, fake) = world();
    let client = testing::client_for(
        fake.clone(),
        clock.clone(),
        (OWNER, NAME),
        TOKEN,
        Duration::from_secs(180),
    )
    .unwrap();
    let connection = connection();
    let host = Export::new(&EXPORT);
    let connected = Connected {
        client: &client,
        connection: &connection,
        max_tree_entries: 20_000,
    };
    let drift = run(Some(connected), &host).await.unwrap();
    let details = drift.details.clone().unwrap();
    assert!(drift.configured);
    assert!(!details.in_sync);
    assert_eq!(details.repository, "acme/config");
    assert_eq!(details.base_branch, "main");
    assert_eq!(details.environment, "default");
    let base = fake.branch(OWNER, NAME, "main").unwrap().commit;
    assert_eq!(details.commit, base);
    assert!(
        fake.requests().iter().all(|r| !r.kind.is_some_and(CallKind::write)),
        "drift writes nothing"
    );

    // A push on the same head counts the same.
    let overlay = connection.overlay().unwrap();
    let files = compare::files_for(host.files.clone(), &overlay);
    let prepared = Prepared {
        push_id: Uuid::nil(),
        connection: connection.clone(),
        files,
        title: CommitTitle::Given("t".to_owned()),
        summary: "s".to_owned(),
        max_request_bytes: 1 << 20,
        max_tree_entries: 20_000,
    };
    let memory = MemoryHost::new(&fake);
    let pushed = push::run(&client, &memory, &prepared).await.unwrap();
    assert_eq!(pushed.counts, details.counts);
    assert_eq!(pushed.base_commit, details.commit);
    assert!(matches!(pushed.outcome, Outcome::Committed { .. }));

    // Merged, the base holds what the environment holds.
    fake.merge_pull(OWNER, NAME, 1, true);
    let again = run(Some(connected), &host).await.unwrap().details.unwrap();
    assert!(again.in_sync);
    assert_eq!((again.counts.written, again.counts.removed), (0, 0));
    assert_eq!(again.counts.unchanged, 2);
}

#[tokio::test(start_paused = true)]
async fn stores_counts_only() {
    let (clock, fake) = world();
    // A public repository is read: drift sends nothing.
    fake.set_visibility(OWNER, NAME, "public");
    let client = testing::client_for(fake.clone(), clock, (OWNER, NAME), TOKEN, Duration::from_secs(180)).unwrap();
    let connection = connection();
    let mut export = EXPORT.to_vec();
    export.push((CANARY_PATH, CANARY_TEXT));
    let host = Export::new(&export);
    let connected = Connected {
        client: &client,
        connection: &connection,
        max_tree_entries: 20_000,
    };
    let output = run(Some(connected), &host).await.unwrap();
    let value = serde_json::to_value(&output).unwrap();
    // Sorted: the map keeps insertion order when a workspace enables `preserve_order`.
    let mut keys: Vec<&str> = value.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "baseBranch",
            "commit",
            "configured",
            "environment",
            "inSync",
            "removed",
            "repository",
            "unchanged",
            "written"
        ]
    );
    assert_eq!(value["written"], 3);
    assert_eq!(value["removed"], 1);
    assert_eq!(value["unchanged"], 0);
    assert_eq!(value["inSync"], false);
    assert!(
        value
            .as_object()
            .unwrap()
            .values()
            .all(|v| matches!(v, Value::Bool(_) | Value::Number(_) | Value::String(_)))
    );
    let text = value.to_string();
    for leaked in [CANARY_TEXT, CANARY_PATH, "k~accounts", "README", TOKEN] {
        assert!(!text.contains(leaked), "{leaked}");
        assert!(!format!("{output:?}").contains(leaked), "{leaked}");
    }
}

#[tokio::test(start_paused = true)]
async fn drift_needs_no_push_access_and_reports_its_codes() {
    let (clock, fake) = world();
    fake.add_token(OWNER, NAME, "ghp_read", false);
    let reader = testing::client_for(
        fake.clone(),
        clock.clone(),
        (OWNER, NAME),
        "ghp_read",
        Duration::from_secs(180),
    )
    .unwrap();
    let host = Export::new(&EXPORT);
    let base = Connection {
        branch: "develop".to_owned(),
        ..connection()
    };
    let connection = connection();
    let connected = |client, connection| Connected {
        client,
        connection,
        max_tree_entries: 20_000,
    };
    assert!(
        run(Some(connected(&reader, &connection)), &host)
            .await
            .unwrap()
            .configured
    );
    assert_eq!(
        run(Some(connected(&reader, &base)), &host).await,
        Err(Code::GitBranchNotFound)
    );
    fake.truncate_trees(true);
    assert_eq!(
        run(Some(connected(&reader, &connection)), &host).await,
        Err(Code::GitTreeTooLarge)
    );
}
