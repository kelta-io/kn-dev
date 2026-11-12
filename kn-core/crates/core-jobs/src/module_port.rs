//! The module job port's caller (spec p3/04 C15): core's scheduler and queue own every run; for a
//! `job-types` entry whose `owner` is `module:<id>`, the run handler posts the run to the module's
//! internal `POST /internal/jobs/runs` (kn-protocol `job-run.v1`: `runId`, `tenantId`, `jobType`,
//! `dueAt`, `parameters`) with the internal token and a deadline of the run's remaining timeout
//! (rule 8). The module answers `{output}`, which core stores on the run. A timeout, a refused
//! connection, a `5xx` or a malformed answer is transient (the type's retry); a `4xx` fails the
//! run `HANDLER_FAILED` with the module's code. No redirect is followed and at most
//! [`MAX_ANSWER`] bytes are read. The run id is the module's idempotency key.

use std::collections::HashMap;

use kn_config::Secret;
use serde_json::{Value, json};
use url::Url;

use crate::run::{TypeFailure, TypeOutput, TypeRun};

/// The module's route.
pub const PATH: &str = "/internal/jobs/runs";

/// The most answer bytes read.
pub const MAX_ANSWER: usize = 65_536;

/// The modules core reaches, by id, and the internal token.
#[derive(Clone)]
pub struct ModulePort {
    http: reqwest::Client,
    token: Secret<String>,
    endpoints: HashMap<String, Url>,
}

impl std::fmt::Debug for ModulePort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModulePort")
            .field("modules", &self.endpoints.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl ModulePort {
    /// The port to `modules` (`(id, internal listener)`), sending `token`. A base that cannot
    /// take the route is left out.
    pub fn new(token: Secret<String>, modules: impl IntoIterator<Item = (String, Url)>) -> Self {
        let endpoints = modules
            .into_iter()
            .filter_map(|(id, base)| base.join(PATH).ok().map(|url| (id, url)))
            .collect();
        Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default(),
            token,
            endpoints,
        }
    }

    /// No module.
    pub fn none() -> Self {
        Self::new(Secret::new(String::new()), [])
    }

    /// Whether `module` is reachable.
    pub fn reaches(&self, module: &str) -> bool {
        self.endpoints.contains_key(module)
    }

    /// Runs `run` of type `job_type` in `module`.
    pub async fn run(&self, module: &str, job_type: &str, run: TypeRun<'_>) -> Result<TypeOutput, TypeFailure> {
        let Some(endpoint) = self.endpoints.get(module) else {
            return Err(TypeFailure::Failed(format!("module {module} is not reachable")));
        };
        let body = json!({
            "runId": run.run_id,
            "tenantId": run.tenant.id().as_uuid(),
            "jobType": job_type,
            "dueAt": run.due_at.to_string(),
            "parameters": run.parameters,
        });
        let remaining = run.deadline.saturating_duration_since(tokio::time::Instant::now());
        let call = async {
            let mut response = self
                .http
                .post(endpoint.clone())
                .header("authorization", format!("Bearer {}", self.token.expose()))
                .header("content-type", "application/json")
                .body(body.to_string())
                .send()
                .await
                .map_err(|e| TypeFailure::Transient(format!("module {module}: {}", e.without_url())))?;
            let status = response.status().as_u16();
            let mut read = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|e| TypeFailure::Transient(format!("module {module}: {}", e.without_url())))?
            {
                if read.len() + chunk.len() > MAX_ANSWER {
                    return Err(TypeFailure::Transient(format!(
                        "module {module}: the answer is too large"
                    )));
                }
                read.extend_from_slice(&chunk);
            }
            answer(module, status, &read)
        };
        match tokio::time::timeout(remaining, call).await {
            Ok(result) => result,
            Err(_) => Err(TypeFailure::Transient(format!(
                "module {module} did not answer in time"
            ))),
        }
    }
}

/// The run's outcome from the module's `status` and `body`.
fn answer(module: &str, status: u16, body: &[u8]) -> Result<TypeOutput, TypeFailure> {
    match status {
        200 => {
            let output = serde_json::from_slice::<Value>(body)
                .ok()
                .and_then(|mut v| v.get_mut("output").map(Value::take))
                .filter(Value::is_object)
                .ok_or_else(|| TypeFailure::Transient(format!("module {module}: a malformed answer")))?;
            let dry_run = output.get("dryRun").and_then(Value::as_bool);
            Ok(TypeOutput { output, dry_run })
        }
        400..=499 => {
            let error = serde_json::from_slice::<Value>(body).ok();
            let first = error.as_ref().and_then(|e| e.pointer("/errors/0"));
            let code = first
                .and_then(|e| e.get("code"))
                .and_then(Value::as_str)
                .unwrap_or("REFUSED");
            let detail = first
                .and_then(|e| e.get("detail"))
                .and_then(Value::as_str)
                .unwrap_or("");
            Err(TypeFailure::Failed(format!(
                "module {module} answered {status} {code}: {detail}"
            )))
        }
        _ => Err(TypeFailure::Transient(format!("module {module} answered {status}"))),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use kn_db::{SchemaName, TenantId, TenantScope};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::time::Instant;
    use uuid::Uuid;

    use super::*;

    const TOKEN: &str = "port-test-token";

    /// A stand-in module on loopback: it reads each request, waits `delay`, then answers `status`
    /// with `body`. Returns its base and the requests it read.
    async fn module(status: u16, body: &'static str, delay: Duration) -> (Url, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let kept = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let kept = kept.clone();
                tokio::spawn(async move {
                    let request = read_request(&mut socket).await;
                    kept.lock().unwrap().push(request);
                    tokio::time::sleep(delay).await;
                    let answer = format!(
                        "HTTP/1.1 {status} Answer\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
                         connection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(answer.as_bytes()).await;
                });
            }
        });
        (base, seen)
    }

    /// One request: its head and its `content-length` body.
    async fn read_request(socket: &mut tokio::net::TcpStream) -> String {
        let mut read = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = socket.read(&mut buf).await.unwrap_or(0);
            if n == 0 {
                break;
            }
            read.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&read).into_owned();
            if let Some(end) = text.find("\r\n\r\n") {
                let length = text[..end]
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if read.len() >= end + 4 + length {
                    break;
                }
            }
        }
        String::from_utf8_lossy(&read).into_owned()
    }

    fn port(base: Url) -> ModulePort {
        ModulePort::new(Secret::new(TOKEN.to_owned()), [("kn-notify".to_owned(), base)])
    }

    fn tenant() -> TenantScope {
        TenantScope::new(
            TenantId::from_uuid(Uuid::now_v7()).unwrap(),
            SchemaName::parse("tenant_port").unwrap(),
        )
    }

    fn run<'a>(tenant: &'a TenantScope, parameters: &'a Value, deadline: Instant) -> TypeRun<'a> {
        TypeRun {
            tenant,
            run_id: Uuid::now_v7(),
            parameters,
            run_as: None,
            due_at: jiff::Timestamp::UNIX_EPOCH,
            deadline,
            attempt: 1,
        }
    }

    /// C15: the port posts `job-run.v1` with the internal token and returns the module's output; a
    /// module slower than the run's remaining time is a transient failure at that deadline.
    #[tokio::test]
    async fn a_module_type_runs_through_the_port_with_the_remaining_deadline() {
        let (base, seen) = module(200, r#"{"output":{"dryRun":true,"matched":3}}"#, Duration::ZERO).await;
        let tenant = tenant();
        let parameters = json!({});
        let deadline = Instant::now() + Duration::from_secs(10);
        let done = port(base)
            .run(
                "kn-notify",
                "notify.email-log.retention",
                run(&tenant, &parameters, deadline),
            )
            .await
            .unwrap();
        assert_eq!(done.output, json!({"dryRun": true, "matched": 3}));
        assert_eq!(done.dry_run, Some(true));
        let request = seen.lock().unwrap().remove(0);
        assert!(
            request.starts_with("POST /internal/jobs/runs HTTP/1.1\r\n"),
            "{request}"
        );
        assert!(
            request
                .to_ascii_lowercase()
                .contains(&format!("authorization: bearer {TOKEN}")),
            "{request}"
        );
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["tenantId"], json!(tenant.id().as_uuid()));
        assert_eq!(body["jobType"], "notify.email-log.retention");
        assert_eq!(body["dueAt"], "1970-01-01T00:00:00Z");
        assert_eq!(body["parameters"], json!({}));
        assert!(body["runId"].is_string());

        let (slow, _) = module(200, r#"{"output":{}}"#, Duration::from_secs(30)).await;
        let started = Instant::now();
        let failure = port(slow)
            .run(
                "kn-notify",
                "notify.email-log.retention",
                run(&tenant, &parameters, started + Duration::from_millis(300)),
            )
            .await;
        assert!(matches!(failure, Err(TypeFailure::Transient(_))), "{failure:?}");
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    }

    /// C15: a timeout, a refused connection and a `5xx` are transient (the type's retry); a `4xx`
    /// fails the run with the module's code.
    #[tokio::test]
    async fn timeout_and_5xx_are_transient_4xx_fails() {
        let tenant = tenant();
        let parameters = json!({});
        let deadline = || Instant::now() + Duration::from_secs(10);
        let (unavailable, _) = module(503, "", Duration::ZERO).await;
        let failure = port(unavailable)
            .run(
                "kn-notify",
                "notify.email-log.retention",
                run(&tenant, &parameters, deadline()),
            )
            .await;
        assert!(matches!(failure, Err(TypeFailure::Transient(_))), "{failure:?}");
        let (refusing, _) = module(
            404,
            r#"{"errors":[{"status":"404","code":"TENANT_NOT_FOUND","detail":"no such tenant"}]}"#,
            Duration::ZERO,
        )
        .await;
        let failure = port(refusing)
            .run(
                "kn-notify",
                "notify.email-log.retention",
                run(&tenant, &parameters, deadline()),
            )
            .await;
        assert_eq!(
            failure,
            Err(TypeFailure::Failed(
                "module kn-notify answered 404 TENANT_NOT_FOUND: no such tenant".to_owned()
            ))
        );
        // Nobody listens on a port just released.
        let closed = {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap()
        };
        let failure = port(closed)
            .run(
                "kn-notify",
                "notify.email-log.retention",
                run(&tenant, &parameters, deadline()),
            )
            .await;
        assert!(matches!(failure, Err(TypeFailure::Transient(_))), "{failure:?}");
        let (slow, _) = module(200, r#"{"output":{}}"#, Duration::from_secs(30)).await;
        let failure = port(slow)
            .run(
                "kn-notify",
                "notify.email-log.retention",
                run(&tenant, &parameters, Instant::now() + Duration::from_millis(200)),
            )
            .await;
        assert!(matches!(failure, Err(TypeFailure::Transient(_))), "{failure:?}");
        // A module the port does not reach fails the run.
        let failure = ModulePort::none()
            .run(
                "kn-notify",
                "notify.email-log.retention",
                run(&tenant, &parameters, deadline()),
            )
            .await;
        assert!(matches!(failure, Err(TypeFailure::Failed(_))), "{failure:?}");
    }

    #[test]
    fn an_answer_is_output_a_4xx_fails_and_the_rest_is_transient() {
        let ok = answer("kn-notify", 200, br#"{"output":{"dryRun":true,"matched":0}}"#).unwrap();
        assert_eq!(ok.dry_run, Some(true));
        assert_eq!(ok.output, json!({"dryRun": true, "matched": 0}));
        let refused = answer(
            "kn-notify",
            400,
            br#"{"errors":[{"status":"400","code":"UNKNOWN_JOB_TYPE","detail":"no such type"}]}"#,
        );
        assert_eq!(
            refused,
            Err(TypeFailure::Failed(
                "module kn-notify answered 400 UNKNOWN_JOB_TYPE: no such type".to_owned()
            ))
        );
        assert!(matches!(answer("kn-notify", 503, b""), Err(TypeFailure::Transient(_))));
        assert!(matches!(
            answer("kn-notify", 200, b"{}"),
            Err(TypeFailure::Transient(_))
        ));
        assert!(matches!(
            answer("kn-notify", 200, br#"{"output":[]}"#),
            Err(TypeFailure::Transient(_))
        ));
        assert!(matches!(answer("kn-notify", 302, b""), Err(TypeFailure::Transient(_))));
    }
}
