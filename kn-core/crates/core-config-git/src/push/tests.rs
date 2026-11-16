#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::compare::blob_id;
use crate::testing::{self, CallKind, FakeFile, FakeGitHub, Fault, HostCrash, HostEvent, MemoryHost, TestClock};

const OWNER: &str = "acme";
const NAME: &str = "config";
const TOKEN: &str = "ghp_push";
const SAVE: &str = "kelta/save/default";
const SAVE_REF: &str = "refs/heads/kelta/save/default";

const BASE: [(&str, &str); 4] = [
    ("README.md", "# config\n"),
    ("collections/k~accounts.json", "old\n"),
    ("collections/k~gone.json", "gone\n"),
    ("environments/e~prod.json", "{\"prod\": true}\n"),
];

const EXPORT: [(&str, &str); 3] = [
    ("collections/k~accounts.json", "new\n"),
    ("collections/k~contacts.json", "contacts\n"),
    ("environments/e~default.json", "{}\n"),
];

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(p, t)| ((*p).to_owned(), (*t).to_owned())).collect()
}

struct World {
    clock: Arc<TestClock>,
    fake: Arc<FakeGitHub>,
    host: MemoryHost,
    base: String,
}

impl World {
    fn new(files: &[(&str, &str)]) -> Self {
        let clock = TestClock::new();
        let fake = FakeGitHub::new(&url::Url::parse(testing::API_BASE).unwrap(), clock.clone());
        let base = fake.add_repository(OWNER, NAME, files).unwrap_or_default();
        fake.add_token(OWNER, NAME, TOKEN, true);
        let host = MemoryHost::new(&fake);
        Self {
            clock,
            fake,
            host,
            base,
        }
    }

    fn client(&self) -> Client {
        self.client_with(TOKEN)
    }

    fn client_with(&self, token: &str) -> Client {
        testing::client_for(
            self.fake.clone(),
            self.clock.clone(),
            (OWNER, NAME),
            token,
            Duration::from_secs(180),
        )
        .unwrap()
    }

    async fn push(&self, prepared: &Prepared) -> Result<Pushed, Failure> {
        run(&self.client(), &self.host, prepared).await
    }

    fn writes(&self) -> Vec<testing::Logged> {
        self.fake
            .requests()
            .into_iter()
            .filter(|logged| logged.kind.is_some_and(CallKind::write))
            .collect()
    }

    fn kinds(&self) -> Vec<CallKind> {
        self.fake.requests().iter().filter_map(|logged| logged.kind).collect()
    }

    fn save(&self) -> testing::BranchView {
        self.fake.branch(OWNER, NAME, SAVE).unwrap()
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

fn prepared(files: &[(&str, &str)]) -> Prepared {
    Prepared {
        push_id: Uuid::from_u128(0x0193_0000_0000_7000_8000_0000_0000_0001),
        connection: connection(),
        files: map(files),
        title: CommitTitle::Message("Configuration from {environment}".to_owned()),
        summary: "Saved from Kelta Next: {written} written, {removed} removed.".to_owned(),
        max_request_bytes: 16 << 20,
        max_tree_entries: 20_000,
    }
}

/// The base's files after `EXPORT` is saved on it.
fn saved_on_base() -> BTreeMap<String, String> {
    map(&[
        ("README.md", "# config\n"),
        ("collections/k~accounts.json", "new\n"),
        ("collections/k~contacts.json", "contacts\n"),
        ("environments/e~default.json", "{}\n"),
        ("environments/e~prod.json", "{\"prod\": true}\n"),
    ])
}

fn committed(pushed: &Pushed) -> (&str, u64) {
    match &pushed.outcome {
        Outcome::Committed { commit, pull_request } => (commit.as_str(), pull_request.number),
        other => panic!("not committed: {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn one_commit_on_the_base_head() {
    let world = World::new(&BASE);
    let prepared = prepared(&EXPORT);
    let pushed = world.push(&prepared).await.unwrap();
    let (commit, number) = committed(&pushed);
    assert_eq!(pushed.base_branch, "main");
    assert_eq!(pushed.base_commit, world.base);
    assert_eq!(pushed.branch, SAVE);
    assert_eq!(
        pushed.counts,
        Counts {
            written: 3,
            removed: 1,
            unchanged: 0
        }
    );
    assert_eq!(number, 1);

    let save = world.save();
    assert_eq!(save.commit, commit);
    assert_eq!(save.parents, std::slice::from_ref(&world.base));
    let mut expected = saved_on_base();
    expected.remove("collections/k~gone.json");
    assert_eq!(save.files, expected);
    assert_eq!(
        world.fake.branch(OWNER, NAME, "main").unwrap().commit,
        world.base,
        "the base is never written"
    );

    let pulls = world.fake.pulls(OWNER, NAME);
    assert_eq!(pulls.len(), 1);
    assert_eq!(pulls[0].title, "Configuration from default");
    assert_eq!(
        pulls[0].body,
        format!(
            "Saved from Kelta Next: 3 written, 1 removed.\n\nKelta push {}",
            prepared.push_id
        )
    );
    assert_eq!(
        (pulls[0].head.as_str(), pulls[0].base.as_str(), pulls[0].state.as_str()),
        (SAVE, "main", "open")
    );
    match &pushed.outcome {
        Outcome::Committed { pull_request, .. } => {
            assert_eq!(pull_request.url.as_str(), "https://github-stand-in/acme/config/pull/1");
        }
        Outcome::NoChanges { .. } => unreachable!(),
    }

    let writes: Vec<Option<CallKind>> = world.writes().iter().map(|w| w.kind).collect();
    assert_eq!(
        writes,
        [
            Some(CallKind::CreateTree),
            Some(CallKind::CreateCommit),
            Some(CallKind::CreateRef),
            Some(CallKind::CreatePull)
        ]
    );
    let refs: Vec<Option<String>> = world
        .writes()
        .iter()
        .filter_map(|w| w.ref_name.clone().map(Some))
        .collect();
    assert_eq!(refs, [Some(SAVE_REF.to_owned())]);
    assert!(
        world
            .fake
            .requests()
            .iter()
            .all(|r| r.ref_name.as_deref() != Some("refs/heads/main"))
    );

    // The content was audited before the first tree call, after the recheck.
    let events = world.host.events();
    assert_eq!(events[0], HostEvent::Recheck);
    match &events[1] {
        HostEvent::ContentSent {
            writes_before,
            progress,
        } => {
            assert_eq!(*writes_before, 0);
            assert_eq!(progress.branch.as_deref(), Some(SAVE));
            assert_eq!(progress.base_commit.as_deref(), Some(world.base.as_str()));
            assert_eq!(progress.counts, Some(pushed.counts));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        events[2..],
        [
            HostEvent::Pending(commit.to_owned()),
            HostEvent::Commit(commit.to_owned())
        ]
    );
    assert_eq!(world.host.row(SAVE).commit.as_deref(), Some(commit));
    assert_eq!(world.host.row(SAVE).pending, None);
}

#[tokio::test(start_paused = true)]
async fn the_message_carries_the_trailer_and_no_name() {
    let world = World::new(&BASE);
    let prepared = prepared(&EXPORT);
    world.push(&prepared).await.unwrap();
    assert_eq!(
        world.save().message,
        format!(
            "Configuration from default\n\nSaved from Kelta Next: 3 written, 1 removed.\n\nKelta-Push: {}",
            prepared.push_id
        )
    );
    // No author or committer is sent: GitHub uses the token's account.
    let commit = world
        .writes()
        .into_iter()
        .find(|w| w.kind == Some(CallKind::CreateCommit))
        .unwrap();
    assert_eq!(commit.keys, ["message", "parents", "tree"]);
    let pull = world
        .writes()
        .into_iter()
        .find(|w| w.kind == Some(CallKind::CreatePull))
        .unwrap();
    assert_eq!(pull.keys, ["base", "body", "head", "title"]);

    // A given title is used as it is.
    let world = World::new(&BASE);
    let given = Prepared {
        title: CommitTitle::Given("Release {environment} {written}".to_owned()),
        ..prepared.clone()
    };
    world.push(&given).await.unwrap();
    assert!(
        world
            .save()
            .message
            .starts_with("Release {environment} {written}\n\nSaved from Kelta Next: 3 written")
    );
    assert_eq!(
        world.fake.pulls(OWNER, NAME)[0].title,
        "Release {environment} {written}"
    );
}

#[test]
fn batches_stay_under_the_request_limit() {
    let changes = Changes {
        written: (0..30)
            .map(|i| (format!("collections/k~{i:02}.json"), "x".repeat(50)))
            .chain([("collections/k~big.json".to_owned(), "y".repeat(5000))])
            .collect(),
        removed: vec!["collections/k~old.json".to_owned()],
        unchanged: 0,
    };
    let batches = batches(&changes, "tenants/dev", 1000);
    assert!(batches.len() > 3);
    let mut paths: Vec<String> = Vec::new();
    for batch in &batches {
        let size: usize = 56 + batch.iter().map(TreeChange::request_bytes).sum::<usize>();
        let big = batch
            .iter()
            .any(|c| matches!(c, TreeChange::Write { path, .. } if path.ends_with("k~big.json")));
        if big {
            assert_eq!(batch.len(), 1, "an entry over the limit goes alone");
        } else {
            assert!(size <= 1000, "{size}");
        }
        for change in batch {
            let (TreeChange::Write { path, .. } | TreeChange::Remove { path }) = change;
            assert!(path.starts_with("tenants/dev/collections/"));
            paths.push(path.clone());
        }
    }
    assert_eq!(paths.len(), 32);
    paths.dedup();
    assert_eq!(paths.len(), 32);
    let root = batches_for_root();
    assert_eq!(root, ["a.json"]);
}

fn batches_for_root() -> Vec<String> {
    let changes = Changes {
        written: vec![("a.json".to_owned(), "1".to_owned())],
        removed: Vec::new(),
        unchanged: 0,
    };
    batches(&changes, ".", 1 << 20)
        .into_iter()
        .flatten()
        .map(|change| match change {
            TreeChange::Write { path, .. } | TreeChange::Remove { path } => path,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn large_change_sets_chain_tree_calls() {
    let world = World::new(&BASE);
    let files: Vec<(String, String)> = (0..40)
        .map(|i| {
            (
                format!("collections/k~item{i:02}.json"),
                format!("{{\"n\": {i}, \"pad\": \"{}\"}}\n", "p".repeat(80)),
            )
        })
        .collect();
    let pairs: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    let prepared = Prepared {
        max_request_bytes: 1500,
        ..prepared(&pairs)
    };
    let pushed = world.push(&prepared).await.unwrap();
    assert_eq!(pushed.counts.written, 40);
    assert_eq!(pushed.counts.removed, 2);
    let trees = world.kinds().iter().filter(|k| **k == CallKind::CreateTree).count();
    assert!(trees > 3, "{trees} tree calls");
    let save = world.save();
    assert_eq!(
        save.parents,
        std::slice::from_ref(&world.base),
        "one commit, whatever the tree calls"
    );
    let mut expected = map(&pairs);
    expected.insert("README.md".to_owned(), "# config\n".to_owned());
    expected.insert("environments/e~prod.json".to_owned(), "{\"prod\": true}\n".to_owned());
    assert_eq!(save.files, expected);
}

#[tokio::test(start_paused = true)]
async fn absent_branch_is_created_and_own_head_is_fast_forwarded() {
    let world = World::new(&BASE);
    let first = world.push(&prepared(&EXPORT)).await.unwrap();
    let (first_commit, _) = committed(&first);
    let first_commit = first_commit.to_owned();
    world.fake.clear_requests();

    // The base moves, and the environment changes.
    let moved = world
        .fake
        .commit_as_someone_else(
            OWNER,
            NAME,
            "main",
            &[("docs/notes.md", Some(FakeFile::Text("n\n".to_owned())))],
        )
        .unwrap();
    let mut export = EXPORT.to_vec();
    export.push(("collections/k~leads.json", "leads\n"));
    let second = world.push(&prepared(&export)).await.unwrap();
    let (second_commit, number) = committed(&second);
    assert_eq!(second.base_commit, moved);
    assert_eq!(number, 1, "the open pull request is kept");
    assert_eq!(world.fake.pulls(OWNER, NAME).len(), 1);

    let save = world.save();
    assert_eq!(save.commit, second_commit);
    assert_eq!(
        save.parents,
        [first_commit, moved.clone()],
        "a fast-forward that merges the new base"
    );
    assert_eq!(save.files["docs/notes.md"], "n\n");
    assert_eq!(save.files["collections/k~leads.json"], "leads\n");

    let moves: Vec<(Option<String>, Option<bool>)> = world
        .writes()
        .iter()
        .filter(|w| w.kind == Some(CallKind::UpdateRef))
        .map(|w| (w.ref_name.clone(), w.force))
        .collect();
    assert_eq!(moves, [(Some(SAVE_REF.to_owned()), Some(false))]);
    assert!(!world.kinds().contains(&CallKind::CreateRef));
    assert!(!world.kinds().contains(&CallKind::CreatePull));
    assert_eq!(world.host.row(SAVE).commit.as_deref(), Some(second_commit));
}

#[tokio::test(start_paused = true)]
async fn a_foreign_head_is_refused_and_untouched() {
    let world = World::new(&BASE);
    world.push(&prepared(&EXPORT)).await.unwrap();
    let foreign = world
        .fake
        .commit_as_someone_else(
            OWNER,
            NAME,
            SAVE,
            &[("collections/k~accounts.json", Some(FakeFile::Text("hand\n".to_owned())))],
        )
        .unwrap();
    world.fake.clear_requests();
    let events = world.host.events().len();

    let mut export = EXPORT.to_vec();
    export.push(("collections/k~leads.json", "leads\n"));
    let failed = world.push(&prepared(&export)).await.unwrap_err();
    assert_eq!(failed.code, Code::GitBranchMoved);
    assert_eq!(failed.progress.branch.as_deref(), Some(SAVE));
    assert_eq!(world.save().commit, foreign);
    assert!(world.writes().is_empty());
    assert_eq!(world.host.events().len(), events, "no recheck, no content sent");

    // With nothing to change too: the branch is not ours to close a pull request on.
    let base_files: Vec<(&str, &str)> = BASE
        .iter()
        .filter(|(p, _)| p.starts_with("collections/"))
        .copied()
        .collect();
    let failed = world.push(&prepared(&base_files)).await.unwrap_err();
    assert_eq!(failed.code, Code::GitBranchMoved);
    assert!(world.writes().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_refused_fast_forward_is_branch_moved() {
    // Someone moves the branch between the read and the move.
    let world = World::new(&BASE);
    world.push(&prepared(&EXPORT)).await.unwrap();
    let fake = world.fake.clone();
    world.host.on_pending(move || {
        fake.commit_as_someone_else(OWNER, NAME, SAVE, &[("x.txt", Some(FakeFile::Text("x".to_owned())))]);
    });
    let mut export = EXPORT.to_vec();
    export.push(("collections/k~leads.json", "leads\n"));
    let failed = world.push(&prepared(&export)).await.unwrap_err();
    assert_eq!(failed.code, Code::GitBranchMoved);
    assert_eq!(world.save().files["x.txt"], "x");
    assert!(!world.save().files.contains_key("collections/k~leads.json"));

    // Someone creates it between the read and the create.
    let world = World::new(&BASE);
    let fake = world.fake.clone();
    world.host.on_pending(move || {
        fake.commit_as_someone_else(OWNER, NAME, SAVE, &[("x.txt", Some(FakeFile::Text("x".to_owned())))]);
    });
    let failed = world.push(&prepared(&EXPORT)).await.unwrap_err();
    assert_eq!(failed.code, Code::GitBranchMoved);
    assert!(world.fake.pulls(OWNER, NAME).is_empty());
    // And it stays someone else's.
    assert_eq!(
        world.push(&prepared(&EXPORT)).await.unwrap_err().code,
        Code::GitBranchMoved
    );
}

#[tokio::test(start_paused = true)]
async fn no_changes_closes_our_open_pull_request() {
    let world = World::new(&BASE);
    world.push(&prepared(&EXPORT)).await.unwrap();
    world.fake.clear_requests();
    // The environment is back to what the base holds.
    let base_files: Vec<(&str, &str)> = BASE
        .iter()
        .filter(|(p, _)| p.starts_with("collections/"))
        .copied()
        .collect();
    let pushed = world.push(&prepared(&base_files)).await.unwrap();
    assert_eq!(
        pushed.counts,
        Counts {
            written: 0,
            removed: 0,
            unchanged: 2
        }
    );
    match &pushed.outcome {
        Outcome::NoChanges {
            closed_pull_request: Some(pull),
        } => {
            assert_eq!(pull.number, 1);
            assert_eq!(pull.url.as_str(), "https://github-stand-in/acme/config/pull/1");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(world.fake.pulls(OWNER, NAME)[0].state, "closed");
    let writes: Vec<Option<CallKind>> = world.writes().iter().map(|w| w.kind).collect();
    assert_eq!(writes, [Some(CallKind::ClosePull)]);
    assert_eq!(world.host.events().last(), Some(&HostEvent::Recheck));

    // Again: nothing open, nothing written.
    world.fake.clear_requests();
    let again = world.push(&prepared(&base_files)).await.unwrap();
    assert_eq!(
        again.outcome,
        Outcome::NoChanges {
            closed_pull_request: None
        }
    );
    assert!(world.writes().is_empty());
}

#[tokio::test(start_paused = true)]
async fn no_changes_calls_no_write() {
    let world = World::new(&BASE);
    let base_files: Vec<(&str, &str)> = BASE
        .iter()
        .filter(|(p, _)| p.starts_with("collections/"))
        .copied()
        .collect();
    let pushed = world.push(&prepared(&base_files)).await.unwrap();
    assert_eq!(
        pushed.outcome,
        Outcome::NoChanges {
            closed_pull_request: None
        }
    );
    assert!(world.writes().is_empty());
    assert!(world.host.events().is_empty(), "no recheck, no content sent");
    assert_eq!(
        world.kinds(),
        [
            CallKind::Repository,
            CallKind::GetRef,
            CallKind::GetCommit,
            CallKind::GetTree,
            CallKind::GetRef
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn save_and_base_branch_conflict() {
    let world = World::new(&BASE);
    let configured = Prepared {
        connection: Connection {
            branch: SAVE.to_owned(),
            ..connection()
        },
        ..prepared(&EXPORT)
    };
    let failed = world.push(&configured).await.unwrap_err();
    assert_eq!(failed.code, Code::GitBranchConflict);
    assert!(world.fake.requests().is_empty(), "before any call");

    let world = World::new(&BASE);
    world.fake.set_default_branch(OWNER, NAME, SAVE);
    let failed = world.push(&prepared(&EXPORT)).await.unwrap_err();
    assert_eq!(failed.code, Code::GitBranchConflict);
    assert_eq!(failed.progress.base_branch.as_deref(), Some(SAVE));
    assert_eq!(world.kinds(), [CallKind::Repository]);
}

#[tokio::test(start_paused = true)]
async fn public_repositories_need_the_setting() {
    let world = World::new(&BASE);
    world.fake.set_visibility(OWNER, NAME, "public");
    let failed = world.push(&prepared(&EXPORT)).await.unwrap_err();
    assert_eq!(failed.code, Code::GitRepositoryPublic);
    assert_eq!(world.kinds(), [CallKind::Repository]);

    let allowed = Prepared {
        connection: Connection {
            allow_public_repository: true,
            ..connection()
        },
        ..prepared(&EXPORT)
    };
    committed(&world.push(&allowed).await.unwrap());

    let world = World::new(&BASE);
    world.fake.set_visibility(OWNER, NAME, "internal");
    committed(&world.push(&prepared(&EXPORT)).await.unwrap());
}

#[tokio::test(start_paused = true)]
async fn the_repository_decides_before_any_write() {
    // A read-only token.
    let world = World::new(&BASE);
    world.fake.add_token(OWNER, NAME, "ghp_read", false);
    let failed = run(&world.client_with("ghp_read"), &world.host, &prepared(&EXPORT))
        .await
        .unwrap_err();
    assert_eq!(failed.code, Code::InsufficientAccess);
    assert_eq!(world.kinds(), [CallKind::Repository]);

    // A rejected token.
    let failed = run(&world.client_with("ghp_unknown"), &world.host, &prepared(&EXPORT))
        .await
        .unwrap_err();
    assert_eq!(failed.code, Code::Rejected);

    // An empty repository, a missing base branch, a truncated tree, a redirect.
    let empty = World::new(&[]);
    assert_eq!(
        empty.push(&prepared(&EXPORT)).await.unwrap_err().code,
        Code::GitRepositoryEmpty
    );
    let world = World::new(&BASE);
    let develop = Prepared {
        connection: Connection {
            branch: "develop".to_owned(),
            ..connection()
        },
        ..prepared(&EXPORT)
    };
    let failed = world.push(&develop).await.unwrap_err();
    assert_eq!(failed.code, Code::GitBranchNotFound);
    assert_eq!(failed.progress.base_branch.as_deref(), Some("develop"));
    world.fake.truncate_trees(true);
    assert_eq!(
        world.push(&prepared(&EXPORT)).await.unwrap_err().code,
        Code::GitTreeTooLarge
    );
    world.fake.truncate_trees(false);
    world.fake.redirect(true);
    assert_eq!(
        world.push(&prepared(&EXPORT)).await.unwrap_err().code,
        Code::UnexpectedAnswer
    );
    assert!(world.writes().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_tree_path_keeps_everything_outside_it() {
    let world = World::new(&[
        ("README.md", "# repo\n"),
        ("tenants/dev/collections/k~gone.json", "gone\n"),
        ("tenants/dev/notes.txt", "kept\n"),
        ("tenants/prod/collections/k~p.json", "p\n"),
    ]);
    let prepared = Prepared {
        connection: Connection {
            path: "tenants/dev".to_owned(),
            ..connection()
        },
        ..prepared(&EXPORT)
    };
    let pushed = world.push(&prepared).await.unwrap();
    assert_eq!(pushed.counts.removed, 1);
    let files = world.save().files;
    let paths: Vec<&str> = files.keys().map(String::as_str).collect();
    assert_eq!(
        paths,
        [
            "README.md",
            "tenants/dev/collections/k~accounts.json",
            "tenants/dev/collections/k~contacts.json",
            "tenants/dev/environments/e~default.json",
            "tenants/dev/notes.txt",
            "tenants/prod/collections/k~p.json",
        ]
    );
    assert_eq!(files["tenants/dev/collections/k~accounts.json"], "new\n");
}

#[tokio::test(start_paused = true)]
async fn a_refused_recheck_writes_nothing() {
    for code in [Code::NotPermitted, Code::ConfigGitConnectionChanged] {
        let world = World::new(&BASE);
        world.host.refuse_recheck(Some(code));
        let failed = world.push(&prepared(&EXPORT)).await.unwrap_err();
        assert_eq!(failed.code, code);
        assert!(world.writes().is_empty());
        assert!(
            !world
                .host
                .events()
                .iter()
                .any(|e| matches!(e, HostEvent::ContentSent { .. }))
        );
    }

    // Before closing a pull request too.
    let world = World::new(&BASE);
    world.push(&prepared(&EXPORT)).await.unwrap();
    world.host.refuse_recheck(Some(Code::NotPermitted));
    let base_files: Vec<(&str, &str)> = BASE
        .iter()
        .filter(|(p, _)| p.starts_with("collections/"))
        .copied()
        .collect();
    assert_eq!(
        world.push(&prepared(&base_files)).await.unwrap_err().code,
        Code::NotPermitted
    );
    assert_eq!(world.fake.pulls(OWNER, NAME)[0].state, "open");
}

/// A crash right after a step.
#[derive(Clone, Copy, Debug)]
enum Crash {
    Fake(CallKind),
    Host(HostCrash),
}

#[tokio::test(start_paused = true)]
async fn a_crash_after_each_step_resumes_without_duplicates() {
    let steps = [
        Crash::Fake(CallKind::CreateTree),
        Crash::Fake(CallKind::CreateCommit),
        Crash::Host(HostCrash::AfterPending),
        Crash::Fake(CallKind::CreateRef),
        Crash::Fake(CallKind::UpdateRef),
        Crash::Host(HostCrash::AfterCommit),
        Crash::Fake(CallKind::CreatePull),
    ];
    for step in steps {
        for existing in [false, true] {
            if matches!(step, Crash::Fake(CallKind::CreateRef | CallKind::CreatePull)) && existing {
                continue;
            }
            if matches!(step, Crash::Fake(CallKind::UpdateRef)) && !existing {
                continue;
            }
            let world = World::new(&BASE);
            if existing {
                // An earlier save made the branch and its pull request.
                world.push(&prepared(&EXPORT[..1])).await.unwrap();
            }
            match step {
                Crash::Fake(kind) => world.fake.fault(kind, Fault::LoseAnswer),
                Crash::Host(crash) => world.host.crash(crash),
            }
            let failed = world.push(&prepared(&EXPORT)).await.unwrap_err();
            assert_eq!(failed.code, Code::Unreachable, "{step:?} existing {existing}");
            assert!(failed.code.retried());

            let resumed = world.push(&prepared(&EXPORT)).await.unwrap();
            let (commit, number) = committed(&resumed);
            assert_eq!(number, 1, "{step:?} existing {existing}");
            let branches = world.fake.branches(OWNER, NAME);
            assert_eq!(branches, ["kelta/save/default", "main"], "{step:?} existing {existing}");
            let pulls = world.fake.pulls(OWNER, NAME);
            assert_eq!(pulls.len(), 1, "{step:?} existing {existing}");
            assert_eq!(pulls[0].state, "open");
            let save = world.save();
            assert_eq!(save.commit, commit);
            let mut expected = saved_on_base();
            expected.remove("collections/k~gone.json");
            assert_eq!(save.files, expected, "{step:?} existing {existing}");
            assert!(save.parents.contains(&world.base));
            assert_eq!(world.fake.branch(OWNER, NAME, "main").unwrap().commit, world.base);
            assert_eq!(world.host.row(SAVE).commit.as_deref(), Some(commit));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn retried_codes_and_final_codes() {
    // Retried: a `5xx`, no connection, one call past its timeout. The next attempt succeeds.
    let world = World::new(&BASE);
    world.fake.server_error_on_call(1);
    let failed = world.push(&prepared(&EXPORT)).await.unwrap_err();
    assert_eq!(failed.code, Code::GitServerError);
    assert!(failed.code.retried());
    assert_eq!(failed.progress.branch.as_deref(), Some(SAVE));
    assert_eq!(failed.progress.base_branch, None);

    world.fake.fault(CallKind::GetTree, Fault::Unreachable);
    let failed = world.push(&prepared(&EXPORT)).await.unwrap_err();
    assert_eq!(failed.code, Code::Unreachable);
    assert_eq!(failed.progress.base_commit.as_deref(), Some(world.base.as_str()));
    assert_eq!(failed.progress.counts, None);

    world.fake.latency(Duration::from_secs(16));
    assert_eq!(world.push(&prepared(&EXPORT)).await.unwrap_err().code, Code::Timeout);
    world.fake.latency(Duration::ZERO);
    committed(&world.push(&prepared(&EXPORT)).await.unwrap());

    // Final: a refused write, an unexpected answer.
    let world = World::new(&BASE);
    world.fake.fault(CallKind::CreateTree, Fault::Status(404));
    let failed = world.push(&prepared(&EXPORT)).await.unwrap_err();
    assert_eq!(failed.code, Code::InsufficientAccess);
    assert!(!failed.code.retried());
    assert_eq!(failed.progress.counts.map(|c| c.written), Some(3));
    world.fake.fault(CallKind::CreateCommit, Fault::Status(422));
    let failed = world.push(&prepared(&EXPORT)).await.unwrap_err();
    assert_eq!(failed.code, Code::UnexpectedAnswer);
    assert!(!failed.code.retried());
}

#[tokio::test(start_paused = true)]
async fn the_branch_stays_ours_after_a_failed_pull_request() {
    let world = World::new(&BASE);
    world.fake.fault(CallKind::CreatePull, Fault::Status(403));
    let failed = world.push(&prepared(&EXPORT)).await.unwrap_err();
    assert_eq!(failed.code, Code::InsufficientAccess);
    let moved = failed.progress.commit.clone().unwrap();
    assert_eq!(world.save().commit, moved);
    assert!(world.fake.pulls(OWNER, NAME).is_empty());

    let pushed = world.push(&prepared(&EXPORT)).await.unwrap();
    let (commit, number) = committed(&pushed);
    assert_eq!(number, 1);
    assert_eq!(world.save().parents, [moved, world.base.clone()]);
    assert_eq!(world.save().commit, commit);
}

#[tokio::test(start_paused = true)]
async fn an_existing_pull_request_answer_is_read_again() {
    // `422` on create: another attempt opened it in between.
    let world = World::new(&BASE);
    world.fake.fault(CallKind::CreatePull, Fault::Status(422));
    let failed = world.push(&prepared(&EXPORT)).await.unwrap_err();
    assert_eq!(
        failed.code,
        Code::UnexpectedAnswer,
        "a 422 with none open is unexpected"
    );
    let pushed = world.push(&prepared(&EXPORT)).await.unwrap();
    assert_eq!(committed(&pushed).1, 1);
}

#[tokio::test(start_paused = true)]
async fn the_push_is_send_and_unchanged_files_are_not_sent() {
    fn send<T: Send>(value: T) -> T {
        value
    }
    let world = World::new(&BASE);
    let mut files = EXPORT.to_vec();
    files.push(("README.md", "# config\n"));
    let client = world.client();
    let pushed = send(run(&client, &world.host, &prepared(&files))).await.unwrap();
    assert_eq!(pushed.counts.unchanged, 1);
    assert_eq!(world.save().files["README.md"], "# config\n");
    assert_eq!(blob_id(b"# config\n"), testing::blob("# config\n"));
}
