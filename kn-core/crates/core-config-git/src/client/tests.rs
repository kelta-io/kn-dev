#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use super::*;
use crate::testing::{self, FakeGitHub, RateLimit, Scripted, TestClock};
use crate::{Connection, push};

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const OTHER: &str = "89abcdef0123456789abcdef0123456789abcdef";

fn destination(api_base: &str, owner: &str, name: &str) -> Destination {
    Destination {
        api_base: Url::parse(api_base).unwrap(),
        owner: owner.to_owned(),
        name: name.to_owned(),
    }
}

fn client_with(transport: Arc<dyn Transport>, deadline: Duration) -> Client {
    testing::client_for(transport, TestClock::new(), ("acme", "config"), "ghp_test", deadline).unwrap()
}

fn scripted(deadline: Duration) -> (Arc<Scripted>, Client) {
    let script = Scripted::new();
    let client = client_with(script.clone(), deadline);
    (script, client)
}

/// Every §7 call, run for its code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Repository,
    Ref,
    Commit,
    Tree,
    CreateTree,
    CreateCommit,
    CreateRef,
    UpdateRef,
    FindPull,
    CreatePull,
    ClosePull,
}

const OPS: [Op; 11] = [
    Op::Repository,
    Op::Ref,
    Op::Commit,
    Op::Tree,
    Op::CreateTree,
    Op::CreateCommit,
    Op::CreateRef,
    Op::UpdateRef,
    Op::FindPull,
    Op::CreatePull,
    Op::ClosePull,
];

impl Op {
    fn git_data(self) -> bool {
        !matches!(
            self,
            Self::Repository | Self::FindPull | Self::CreatePull | Self::ClosePull
        )
    }

    fn success(self) -> u16 {
        match self {
            Self::CreateTree | Self::CreateCommit | Self::CreateRef | Self::CreatePull => 201,
            _ => 200,
        }
    }

    /// A well-formed success body.
    fn body(self) -> String {
        match self {
            Self::Repository => {
                r#"{"default_branch":"main","visibility":"private","permissions":{"push":true}}"#.to_owned()
            }
            Self::Ref => format!(r#"{{"object":{{"sha":"{SHA}"}}}}"#),
            Self::Commit => format!(r#"{{"tree":{{"sha":"{SHA}"}}}}"#),
            Self::Tree => {
                format!(r#"{{"tree":[{{"path":"a","mode":"100644","type":"blob","sha":"{SHA}"}}],"truncated":false}}"#)
            }
            Self::CreateTree | Self::CreateCommit => format!(r#"{{"sha":"{SHA}"}}"#),
            Self::CreateRef | Self::UpdateRef => "{}".to_owned(),
            Self::FindPull => r#"[{"number":3}]"#.to_owned(),
            Self::CreatePull | Self::ClosePull => r#"{"number":3}"#.to_owned(),
        }
    }

    /// Runs the call; `Ok` carries a short rendering of the value.
    async fn run(self, client: &Client) -> Result<String, Code> {
        let change = [TreeChange::Write {
            path: "a".to_owned(),
            content: "x".to_owned(),
        }];
        Ok(match self {
            Self::Repository => format!("{:?}", client.repository().await?),
            Self::Ref => format!("{:?}", client.branch_head("main").await?),
            Self::Commit => client.commit_tree(SHA).await?,
            Self::Tree => format!("{:?}", client.tree(SHA, true).await?),
            Self::CreateTree => client.create_tree(SHA, &change).await?,
            Self::CreateCommit => client.create_commit("m", SHA, &[OTHER.to_owned()]).await?,
            Self::CreateRef => format!("{:?}", client.create_ref("kelta/save/default", SHA).await?),
            Self::UpdateRef => format!("{:?}", client.update_ref("kelta/save/default", SHA).await?),
            Self::FindPull => format!("{:?}", client.find_open_pull("kelta/save/default", "main").await?),
            Self::CreatePull => format!(
                "{:?}",
                client.create_pull("t", "kelta/save/default", "main", "b").await?
            ),
            Self::ClosePull => format!("{:?}", client.close_pull(3).await?),
        })
    }

    /// The code a non-success `status` maps to; `None` when the call takes it as an answer.
    fn expected(self, status: u16) -> Option<Code> {
        Some(match status {
            401 => Code::Rejected,
            403 if self == Self::Repository => Code::Rejected,
            403 => Code::InsufficientAccess,
            404 if self == Self::Repository => Code::GitRepositoryNotFound,
            404 if self == Self::Ref => return None,
            404 => Code::InsufficientAccess,
            409 if self.git_data() => Code::GitRepositoryEmpty,
            422 if matches!(self, Self::CreateRef | Self::UpdateRef) => Code::GitBranchMoved,
            422 if self == Self::CreatePull => return None,
            500..=599 => Code::GitServerError,
            _ => Code::UnexpectedAnswer,
        })
    }
}

#[tokio::test(start_paused = true)]
async fn codes_for_each_answer() {
    for op in OPS {
        for status in [401, 403, 404, 409, 422, 301, 302, 307, 400, 418, 500, 502, 503] {
            let (script, client) = scripted(Duration::from_secs(60));
            script.push(
                status,
                &[("location", "https://elsewhere.example/")],
                r#"{"message":"no"}"#,
            );
            let result = op.run(&client).await;
            match op.expected(status) {
                Some(code) => assert_eq!(result, Err(code), "{op:?} {status}"),
                None => assert!(result.is_ok(), "{op:?} {status}: {result:?}"),
            }
            assert_eq!(script.seen().len(), 1, "a 3xx is never followed: {op:?} {status}");
        }

        // The success status with a well-formed body, then with a malformed one.
        let (script, client) = scripted(Duration::from_secs(60));
        script.push(op.success(), &[], &op.body());
        assert!(op.run(&client).await.is_ok(), "{op:?}");
        let (script, client) = scripted(Duration::from_secs(60));
        script.push(op.success(), &[], "not json");
        let malformed = op.run(&client).await;
        if matches!(op, Op::CreateRef | Op::UpdateRef) {
            assert!(malformed.is_ok(), "the ref answers are not read");
        } else {
            assert_eq!(malformed, Err(Code::UnexpectedAnswer), "{op:?}");
        }

        // Another 2xx than the call's own.
        let (script, client) = scripted(Duration::from_secs(60));
        let other = if op.success() == 201 { 200 } else { 201 };
        script.push(other, &[], &op.body());
        assert_eq!(op.run(&client).await, Err(Code::UnexpectedAnswer), "{op:?} {other}");

        // No answer.
        for (error, code) in [
            (TransportError::Blocked, Code::DestinationBlocked),
            (TransportError::Unreachable, Code::Unreachable),
            (TransportError::Timeout, Code::Timeout),
            (TransportError::Tls, Code::TlsFailed),
            (TransportError::Protocol, Code::UnexpectedAnswer),
            (TransportError::Request, Code::UnexpectedAnswer),
        ] {
            let (script, client) = scripted(Duration::from_secs(60));
            script.fail(error);
            assert_eq!(op.run(&client).await, Err(code), "{op:?} {error:?}");
        }

        // Over the cap: only a tree listing is too large a tree.
        let (script, client) = scripted(Duration::from_secs(60));
        script.fail(TransportError::TooLarge);
        let expected = if op == Op::Tree {
            Code::GitTreeTooLarge
        } else {
            Code::UnexpectedAnswer
        };
        assert_eq!(op.run(&client).await, Err(expected), "{op:?} too large");
    }
}

#[tokio::test(start_paused = true)]
async fn the_fake_answers_map_the_same_way() {
    let clock = TestClock::new();
    let fake = FakeGitHub::new(&Url::parse(testing::API_BASE).unwrap(), clock.clone());
    fake.add_repository("acme", "config", &[("a.json", "1")]);
    fake.add_repository("acme", "empty", &[]);
    fake.add_repository("acme", "secret", &[("b.json", "2")]);
    fake.add_token("acme", "config", "ghp_rw", true);
    fake.add_token("acme", "empty", "ghp_rw", true);
    fake.add_token("acme", "secret", "ghp_other", true);
    let client = |repository: (&'static str, &'static str), token: &str| {
        testing::client_for(fake.clone(), clock.clone(), repository, token, Duration::from_secs(60)).unwrap()
    };
    assert_eq!(
        client(("acme", "config"), "ghp_unknown").repository().await,
        Err(Code::Rejected)
    );
    assert_eq!(
        client(("acme", "secret"), "ghp_rw").repository().await,
        Err(Code::GitRepositoryNotFound)
    );
    assert_eq!(
        client(("acme", "empty"), "ghp_rw").branch_head("main").await,
        Err(Code::GitRepositoryEmpty)
    );
    fake.redirect(true);
    assert_eq!(
        client(("acme", "config"), "ghp_rw").repository().await,
        Err(Code::UnexpectedAnswer)
    );
    fake.redirect(false);
    fake.server_error_on_call(1);
    assert_eq!(
        client(("acme", "config"), "ghp_rw").repository().await,
        Err(Code::GitServerError)
    );
    assert!(client(("acme", "config"), "ghp_rw").repository().await.is_ok());
}

/// A rate-limited call: its headers, status and the wait it takes.
type RateCase = (Op, Vec<(&'static str, String)>, u16, u64);

#[tokio::test(start_paused = true)]
async fn rate_limits_come_first() {
    let now = TestClock::START_SECOND;
    let cases: Vec<RateCase> = vec![
        // A secondary limit on a write would otherwise be `INSUFFICIENT_ACCESS`.
        (Op::CreateTree, vec![("retry-after", "5".to_owned())], 403, 5),
        // The primary limit on the repository read would otherwise be `REJECTED`.
        (
            Op::Repository,
            vec![
                ("x-ratelimit-remaining", "0".to_owned()),
                ("x-ratelimit-reset", (now + 30).to_string()),
            ],
            403,
            30,
        ),
        (Op::Ref, vec![("retry-after", "7".to_owned())], 429, 7),
        (Op::FindPull, vec![], 429, 60),
        // The longer of the two.
        (
            Op::Commit,
            vec![
                ("retry-after", "5".to_owned()),
                ("x-ratelimit-remaining", "0".to_owned()),
                ("x-ratelimit-reset", (now + 20).to_string()),
            ],
            429,
            20,
        ),
        // A secondary limit's reset is the primary window's: only `retry-after` counts.
        (
            Op::CreatePull,
            vec![
                ("retry-after", "10".to_owned()),
                ("x-ratelimit-remaining", "4000".to_owned()),
                ("x-ratelimit-reset", (now + 3000).to_string()),
            ],
            403,
            10,
        ),
        // A reset already past still waits the minimum.
        (
            Op::Tree,
            vec![
                ("x-ratelimit-remaining", "0".to_owned()),
                ("x-ratelimit-reset", (now - 5).to_string()),
            ],
            403,
            1,
        ),
    ];
    for (op, headers, status, wait) in cases {
        let (script, client) = scripted(Duration::from_secs(180));
        let pairs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
        script.push(status, &pairs, r#"{"message":"rate limited"}"#);
        script.push(op.success(), &[], &op.body());
        let start = Instant::now();
        assert!(op.run(&client).await.is_ok(), "{op:?}");
        assert_eq!(start.elapsed(), Duration::from_secs(wait), "{op:?}");
        assert_eq!(script.seen().len(), 2, "{op:?} repeats once");
    }

    // A `403` with remaining budget and no `retry-after` is no rate limit.
    let (script, client) = scripted(Duration::from_secs(180));
    script.push(403, &[("x-ratelimit-remaining", "4999")], "{}");
    assert_eq!(client.repository().await, Err(Code::Rejected));
}

#[tokio::test(start_paused = true)]
async fn waits_fit_the_deadline_or_fail() {
    // A wait that would end at or past the deadline fails at once.
    for (status, headers) in [
        (429, vec![]),
        (403, vec![("retry-after", "30".to_owned())]),
        // Too long for an `Instant`: refused, never a panic.
        (429, vec![("retry-after", u64::MAX.to_string())]),
        (
            403,
            vec![
                ("x-ratelimit-remaining", "0".to_owned()),
                ("x-ratelimit-reset", (TestClock::START_SECOND + 3600).to_string()),
            ],
        ),
    ] {
        let (script, client) = scripted(Duration::from_secs(30));
        let pairs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
        script.push(status, &pairs, "{}");
        let start = Instant::now();
        assert_eq!(client.repository().await, Err(Code::GitRateLimited));
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert_eq!(script.seen().len(), 1);
    }

    // One that ends before it is waited, and the call repeated.
    let (script, client) = scripted(Duration::from_secs(30));
    script.push(403, &[("retry-after", "29")], "{}");
    script.push(200, &[], &Op::Repository.body());
    assert!(client.repository().await.is_ok());

    // The fake's primary limit, an hour away, against a three-minute attempt.
    let clock = TestClock::new();
    let fake = FakeGitHub::new(&Url::parse(testing::API_BASE).unwrap(), clock.clone());
    fake.add_repository("acme", "config", &[("a.json", "1")]);
    fake.add_token("acme", "config", "ghp_rw", true);
    fake.rate_limit(RateLimit::Primary { reset_in: 3600 }, usize::MAX);
    let client = testing::client_for(
        fake.clone(),
        clock,
        ("acme", "config"),
        "ghp_rw",
        Duration::from_secs(180),
    )
    .unwrap();
    let start = Instant::now();
    assert_eq!(client.repository().await, Err(Code::GitRateLimited));
    assert_eq!(start.elapsed(), Duration::ZERO);
    fake.rate_limit(RateLimit::Secondary { retry_after: 3 }, 2);
    assert!(client.repository().await.is_ok());
    assert_eq!(start.elapsed(), Duration::from_secs(6));

    // One call past `call-timeout-ms` is `TIMEOUT`.
    let (script, client) = scripted(Duration::from_secs(60));
    script.push_after(Duration::from_secs(16), 200, &Op::Repository.body());
    assert_eq!(client.repository().await, Err(Code::Timeout));

    // A call the deadline cuts short is `DEADLINE_EXCEEDED`, and so is any call after it.
    let (script, client) = scripted(Duration::from_secs(10));
    script.push_after(Duration::from_secs(12), 200, &Op::Repository.body());
    assert_eq!(client.repository().await, Err(Code::DeadlineExceeded));
    assert_eq!(client.repository().await, Err(Code::DeadlineExceeded));
    assert_eq!(script.seen().len(), 1, "nothing is sent past the deadline");
}

#[tokio::test(start_paused = true)]
async fn answers_are_validated() {
    async fn one(op: Op, body: &str) -> Result<String, Code> {
        let (script, client) = scripted(Duration::from_secs(60));
        script.push(op.success(), &[], body);
        op.run(&client).await
    }
    let repository = |branch: &str, visibility: &str| {
        format!(r#"{{"default_branch":"{branch}","visibility":"{visibility}","permissions":{{"push":true}}}}"#)
    };
    for visibility in ["public", "private", "internal"] {
        assert!(one(Op::Repository, &repository("main", visibility)).await.is_ok());
    }
    assert_eq!(
        one(Op::Repository, &repository("main", "secret")).await,
        Err(Code::UnexpectedAnswer)
    );
    assert_eq!(
        one(Op::Repository, r#"{"default_branch":"main","visibility":"private"}"#).await,
        Err(Code::UnexpectedAnswer)
    );
    assert_eq!(
        one(
            Op::Repository,
            r#"{"default_branch":"main","visibility":"private","permissions":{"push":"yes"}}"#
        )
        .await,
        Err(Code::UnexpectedAnswer)
    );

    // A default branch outside the grammar fails only where it is used.
    for bad in ["a..b", "x.lock", "", "feature/ü", "a b"] {
        let (script, client) = scripted(Duration::from_secs(60));
        script.push(200, &[], &repository(bad, "private"));
        let answer = client.repository().await.unwrap();
        assert_eq!(answer.default_branch, None, "{bad}");
        let mut connection = Connection {
            branch: String::new(),
            path: ".".to_owned(),
            environment: "default".to_owned(),
            branch_prefix: "kelta/save/".to_owned(),
            allow_public_repository: false,
        };
        assert_eq!(connection.base_branch(&answer), Err(Code::UnexpectedAnswer));
        connection.branch = "main".to_owned();
        assert_eq!(connection.base_branch(&answer).unwrap(), "main");
    }

    let upper = SHA.to_uppercase();
    for bad_sha in [upper.as_str(), &SHA[1..], "../../etc", ""] {
        assert_eq!(
            one(Op::Ref, &format!(r#"{{"object":{{"sha":"{bad_sha}"}}}}"#)).await,
            Err(Code::UnexpectedAnswer)
        );
        assert_eq!(
            one(Op::Commit, &format!(r#"{{"tree":{{"sha":"{bad_sha}"}}}}"#)).await,
            Err(Code::UnexpectedAnswer)
        );
        assert_eq!(
            one(Op::CreateTree, &format!(r#"{{"sha":"{bad_sha}"}}"#)).await,
            Err(Code::UnexpectedAnswer)
        );
        assert_eq!(
            one(Op::CreateCommit, &format!(r#"{{"sha":"{bad_sha}"}}"#)).await,
            Err(Code::UnexpectedAnswer)
        );
        assert_eq!(
            one(
                Op::Tree,
                &format!(
                    r#"{{"tree":[{{"path":"a","mode":"100644","type":"blob","sha":"{bad_sha}"}}],"truncated":false}}"#
                )
            )
            .await,
            Err(Code::UnexpectedAnswer)
        );
    }
    for (mode, kind) in [
        ("100000", "blob"),
        ("040000", "blob"),
        ("100644", "tree"),
        ("160000", "blob"),
    ] {
        let body =
            format!(r#"{{"tree":[{{"path":"a","mode":"{mode}","type":"{kind}","sha":"{SHA}"}}],"truncated":false}}"#);
        assert_eq!(one(Op::Tree, &body).await, Err(Code::UnexpectedAnswer), "{mode} {kind}");
    }
    assert_eq!(one(Op::Tree, r#"{"tree":[]}"#).await, Err(Code::UnexpectedAnswer));

    for number in ["0", "-1", "\"1\"", "1.5", "null", "18446744073709551616"] {
        assert_eq!(
            one(Op::FindPull, &format!(r#"[{{"number":{number}}}]"#)).await,
            Err(Code::UnexpectedAnswer),
            "{number}"
        );
        assert_eq!(
            one(Op::CreatePull, &format!(r#"{{"number":{number}}}"#)).await,
            Err(Code::UnexpectedAnswer),
            "{number}"
        );
    }
    assert_eq!(one(Op::FindPull, "[]").await.unwrap(), "None");
    assert_eq!(
        one(Op::FindPull, r#"[{"number":4},{"number":9}]"#).await.unwrap(),
        "Some(4)"
    );
}

#[test]
fn the_pull_request_link_is_derived() {
    let link = |api_base: &str| {
        let client = Client::new(
            Scripted::new(),
            TestClock::new(),
            destination(api_base, "acme", "config"),
            Secret::new("t".to_owned()),
            Limits {
                call_timeout: Duration::from_secs(1),
                max_response_bytes: 1,
            },
            Instant::now(),
        )
        .unwrap();
        client.pull_request_url(7).unwrap().to_string()
    };
    assert_eq!(link("https://api.github.com"), "https://github.com/acme/config/pull/7");
    assert_eq!(link("https://api.github.com/"), "https://github.com/acme/config/pull/7");
    assert_eq!(
        link("https://ghe.example.test/api/v3"),
        "https://ghe.example.test/acme/config/pull/7"
    );
    assert_eq!(
        link("https://ghe.example.test/api/v3/"),
        "https://ghe.example.test/acme/config/pull/7"
    );
    assert_eq!(
        link("https://git.example.test:8443/github/api/v3"),
        "https://git.example.test:8443/github/acme/config/pull/7"
    );
    assert_eq!(
        link("https://github-stand-in"),
        "https://github-stand-in/acme/config/pull/7"
    );
    assert_eq!(
        link("https://api.github.com:8443"),
        "https://api.github.com:8443/acme/config/pull/7"
    );
}

#[tokio::test(start_paused = true)]
async fn the_client_cannot_address_another_repository() {
    // The destination itself: only the binding's grammar.
    for (owner, name) in [
        ("acme/../other", "config"),
        ("..", "config"),
        (".", "config"),
        ("acme%2Fother", "config"),
        ("", "config"),
        ("acme", ".."),
        ("acme", "."),
        ("acme", "config/../../other/secret"),
        ("acme", "%2E%2E"),
        ("acme", "a/b"),
        ("acme", ""),
    ] {
        let made = Client::new(
            Scripted::new(),
            TestClock::new(),
            destination(testing::API_BASE, owner, name),
            Secret::new("t".to_owned()),
            Limits {
                call_timeout: Duration::from_secs(1),
                max_response_bytes: 1,
            },
            Instant::now(),
        );
        assert_eq!(made.err(), Some(Code::CredentialUnavailable), "{owner}/{name}");
    }
    for base in [
        "http://api.github.com",
        "https://user:pw@api.github.com",
        "https://api.github.com/?x=1",
        "https://api.github.com/#f",
    ] {
        let made = Client::new(
            Scripted::new(),
            TestClock::new(),
            destination(base, "acme", "config"),
            Secret::new("t".to_owned()),
            Limits {
                call_timeout: Duration::from_secs(1),
                max_response_bytes: 1,
            },
            Instant::now(),
        );
        assert_eq!(made.err(), Some(Code::CredentialUnavailable), "{base}");
    }

    // A branch is one segment; a value outside the grammar is never sent.
    let (script, client) = scripted(Duration::from_secs(60));
    script.push(404, &[], "{}");
    assert_eq!(client.branch_head("kelta/save/default").await, Ok(None));
    for bad in [
        "../../other/secret",
        "a/../../b",
        "a%2F..",
        ".",
        "..",
        "",
        "/main",
        "main/",
    ] {
        assert_eq!(client.branch_head(bad).await, Err(Code::InternalError), "{bad}");
        assert_eq!(client.update_ref(bad, SHA).await, Err(Code::InternalError), "{bad}");
        assert_eq!(
            client.find_open_pull(bad, "main").await,
            Err(Code::InternalError),
            "{bad}"
        );
    }
    for bad in ["../../../other", "..", &SHA.to_uppercase()] {
        assert_eq!(client.commit_tree(bad).await, Err(Code::InternalError), "{bad}");
        assert_eq!(client.tree(bad, true).await, Err(Code::InternalError), "{bad}");
    }
    let seen = script.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].url.as_str(),
        "https://github-stand-in/repos/acme/config/git/ref/heads/kelta%2Fsave%2Fdefault"
    );

    // A base with a path keeps it; every URL is below the repository.
    let enterprise = Client::new(
        script.clone(),
        TestClock::new(),
        destination("https://ghe.example.test/api/v3/", "acme", "config"),
        Secret::new("t".to_owned()),
        Limits {
            call_timeout: Duration::from_secs(1),
            max_response_bytes: 1 << 20,
        },
        Instant::now() + Duration::from_secs(60),
    )
    .unwrap();
    script.push(200, &[], &Op::FindPull.body());
    enterprise.find_open_pull("kelta/save/default", "main").await.unwrap();
    assert_eq!(
        script.seen()[1].url.as_str(),
        "https://ghe.example.test/api/v3/repos/acme/config/pulls?head=acme%3Akelta%2Fsave%2Fdefault&base=main&state=open"
    );

    // The fake resolves the `%2F` form as the branch, and the token reaches no other repository.
    let clock = TestClock::new();
    let fake = FakeGitHub::new(&Url::parse(testing::API_BASE).unwrap(), clock.clone());
    let head = fake.add_repository("acme", "config", &[("a.json", "1")]).unwrap();
    fake.add_repository("acme", "secret", &[("b.json", "2")]);
    fake.add_token("acme", "config", "ghp_rw", true);
    let client = testing::client_for(
        fake.clone(),
        clock.clone(),
        ("acme", "config"),
        "ghp_rw",
        Duration::from_secs(60),
    )
    .unwrap();
    client.create_ref("kelta/save/default", &head).await.unwrap();
    assert_eq!(client.branch_head("kelta/save/default").await.unwrap(), Some(head));
    assert!(
        fake.branches("acme", "config")
            .contains(&"kelta/save/default".to_owned())
    );
    let other = testing::client_for(
        fake.clone(),
        clock,
        ("acme", "secret"),
        "ghp_rw",
        Duration::from_secs(60),
    )
    .unwrap();
    assert_eq!(other.repository().await, Err(Code::GitRepositoryNotFound));
    assert!(
        fake.requests()
            .iter()
            .all(|logged| logged.path.starts_with("/repos/acme/"))
    );
}

#[tokio::test(start_paused = true)]
async fn the_headers_are_githubs() {
    let (script, client) = scripted(Duration::from_secs(60));
    script.push(200, &[], &Op::Repository.body());
    script.push(201, &[], &Op::CreateTree.body());
    client.repository().await.unwrap();
    client
        .create_tree(
            SHA,
            &[TreeChange::Remove {
                path: "gone.json".to_owned(),
            }],
        )
        .await
        .unwrap();
    let seen = script.seen();
    for request in &seen {
        let headers = &request.headers;
        let authorization = headers.get(header::AUTHORIZATION).unwrap();
        assert_eq!(authorization, "Bearer ghp_test");
        assert!(authorization.is_sensitive());
        assert_eq!(headers.get(header::ACCEPT).unwrap(), "application/vnd.github+json");
        assert_eq!(headers.get(API_VERSION_HEADER).unwrap(), "2022-11-28");
        assert_eq!(headers.get(header::USER_AGENT).unwrap(), "kelta-next-config-git");
        assert!(!format!("{request:?}").contains("ghp_test"));
    }
    assert_eq!(seen[0].method, Method::GET);
    assert!(seen[0].body.is_none());
    assert_eq!(seen[1].method, Method::POST);
    assert_eq!(seen[1].headers.get(header::CONTENT_TYPE).unwrap(), "application/json");
    let body: Value = serde_json::from_slice(seen[1].body.as_ref().unwrap()).unwrap();
    assert_eq!(
        body,
        json!({"base_tree": SHA, "tree": [{"path": "gone.json", "mode": "100644", "type": "blob", "sha": null}]})
    );
    assert!(!format!("{client:?}").contains("ghp_test"));
}

#[tokio::test(start_paused = true)]
async fn bodies_are_never_kept() {
    const CANARY: &str = "ghp_CANARY_7f3e9b1c";
    let mut outputs: Vec<String> = Vec::new();

    // Every refusal, its body and a header echoing the token.
    for op in OPS {
        for status in [301, 401, 403, 404, 409, 422, 429, 500, 200, 201] {
            let script = Scripted::new();
            let client = testing::client_for(
                script.clone(),
                TestClock::new(),
                ("acme", "config"),
                CANARY,
                Duration::from_secs(5),
            )
            .unwrap();
            let echo = format!(r#"{{"message":"bad credentials: Bearer {CANARY}","documentation_url":"{CANARY}"}}"#);
            script.push(
                status,
                &[("location", &format!("https://x.example/{CANARY}")), ("x-echo", CANARY)],
                &echo,
            );
            let result = op.run(&client).await;
            outputs.push(format!("{result:?}"));
            if let Err(code) = result {
                outputs.push(code.to_string());
            }
            outputs.push(format!("{client:?}"));
            outputs.extend(script.seen().iter().map(|request| format!("{request:?}")));
        }
    }

    // A push against a server that echoes the token in every refusal.
    let clock = TestClock::new();
    let fake = FakeGitHub::new(&Url::parse(testing::API_BASE).unwrap(), clock.clone());
    fake.add_repository("acme", "config", &[("README.md", "r\n")]);
    fake.add_token("acme", "config", CANARY, true);
    fake.echo_token(true);
    let host = testing::MemoryHost::new(&fake);
    let prepared = push::Prepared {
        push_id: uuid::Uuid::nil(),
        connection: Connection {
            branch: String::new(),
            path: ".".to_owned(),
            environment: "default".to_owned(),
            branch_prefix: "kelta/save/".to_owned(),
            allow_public_repository: false,
        },
        files: [("collections/k~a.json".to_owned(), "{}\n".to_owned())]
            .into_iter()
            .collect(),
        title: push::CommitTitle::Given("t".to_owned()),
        summary: "s".to_owned(),
        max_request_bytes: 1 << 20,
        max_tree_entries: 100,
    };
    for fault in [
        testing::CallKind::CreateTree,
        testing::CallKind::CreatePull,
        testing::CallKind::Repository,
    ] {
        fake.fault(fault, testing::Fault::Status(403));
        let client = testing::client_for(
            fake.clone(),
            clock.clone(),
            ("acme", "config"),
            CANARY,
            Duration::from_secs(60),
        )
        .unwrap();
        let failed = push::run(&client, &host, &prepared).await.unwrap_err();
        outputs.push(format!("{failed:?}"));
    }
    let client = testing::client_for(
        fake.clone(),
        clock.clone(),
        ("acme", "config"),
        CANARY,
        Duration::from_secs(60),
    )
    .unwrap();
    outputs.push(format!("{:?}", push::run(&client, &host, &prepared).await));
    let wrong = testing::client_for(
        fake.clone(),
        clock,
        ("acme", "config"),
        "ghp_wrong",
        Duration::from_secs(60),
    )
    .unwrap();
    outputs.push(format!("{:?}", push::run(&wrong, &host, &prepared).await));
    outputs.push(format!("{:?}", fake.requests()));
    outputs.push(format!("{:?}", host.events()));
    outputs.push(format!("{prepared:?}"));

    for output in &outputs {
        assert!(!output.contains(CANARY), "{output}");
        assert!(!output.contains("CANARY"), "{output}");
    }
    assert!(outputs.iter().any(|output| output.contains("Rejected")));
}

#[test]
fn modes_round_trip() {
    for mode in [Mode::File, Mode::Executable, Mode::Tree, Mode::Symlink, Mode::Submodule] {
        assert_eq!(Mode::from_api(mode.api_mode(), mode.api_type()), Some(mode));
    }
}

#[test]
fn the_save_branch_and_overlay_follow_the_connection() {
    let connection = Connection {
        branch: String::new(),
        path: ".".to_owned(),
        environment: "staging".to_owned(),
        branch_prefix: "kelta/save/".to_owned(),
        allow_public_repository: false,
    };
    assert_eq!(connection.save_branch().unwrap(), "kelta/save/staging");
    assert_eq!(connection.overlay().unwrap(), "environments/e~staging.json");
    let bad_prefix = Connection {
        branch_prefix: "kelta".to_owned(),
        ..connection.clone()
    };
    assert_eq!(bad_prefix.save_branch(), Err(Code::InternalError));
    let bad_environment = Connection {
        environment: "Prod".to_owned(),
        ..connection
    };
    assert_eq!(bad_environment.overlay(), Err(Code::InternalError));
}
