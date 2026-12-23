//! `POST /{slug}/api/config-git-pushes` (spec p3/15 C4): checks, in order, the caller's export
//! admission (`403`), the connection (`409 CONFIG_GIT_NOT_CONFIGURED`) and one live push per tenant
//! (`409 CONFIG_GIT_PUSH_IN_PROGRESS` with `meta.pushId`). Then, in one `TenantTx`: the `QUEUED`
//! row with the connection's copy, read from the rows (never a cached view), the queue job, the
//! audit event `config-git.push-requested`, and the pruning to `config.git.pushes.keep`. It
//! answers `201`, `Location` and the row.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::body::{Target, resource_object_value};
use core_authz::config_export::export_caller;
use core_authz::error::{ApiError, created, meta};
use core_metadata::store::{self as records, Tx};
use core_settings::api::RequestHead;
use kn_audit::Target as AuditTarget;
use kn_audit::details::ConfigGitPushRequested;
use kn_jobs::NewJob;
use kn_jsonapi::LinkBuilder;
use kn_service::assertion::Amr;
use serde_json::{Value, json};
use uuid::Uuid;

use super::store::{self, NewPush};
use super::{CONFIG_GIT_PUSHES, ConfigGit, IN_PROGRESS, NOT_CONFIGURED, PUSH_KIND, connection};

/// A title's longest length, in characters.
const TITLE_MAX: usize = 200;

/// `GET /{slug}/api/config-git-pushes`: the generic log list (the static `POST` would otherwise
/// shadow it).
pub(super) async fn list(
    State(state): State<ConfigGit>,
    request_id: kn_service::RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
) -> Response {
    core_api::records::list(
        State(state.records.clone()),
        request_id,
        head,
        Path((slug, CONFIG_GIT_PUSHES.to_owned())),
    )
    .await
}

fn bad_title(detail: &str) -> ApiError {
    ApiError::at(
        StatusCode::BAD_REQUEST,
        "INVALID_PAYLOAD",
        detail,
        "/data/attributes/title",
    )
}

/// The optional `title` of a `config-git-pushes` create document; any other member is refused.
fn parse(bytes: &[u8]) -> Result<Option<String>, ApiError> {
    let body: Value =
        serde_json::from_slice(bytes).map_err(|_| ApiError::invalid("The body is not a JSON:API document"))?;
    let data = resource_object_value(body, Target::Create(CONFIG_GIT_PUSHES))?;
    if let Some(name) = data.keys().find(|name| !matches!(name.as_str(), "type" | "attributes")) {
        return Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD",
            "A push takes only the attribute title",
            &format!("/data/{name}"),
        ));
    }
    let Some(attributes) = data.get("attributes") else {
        return Ok(None);
    };
    let attributes = attributes.as_object().ok_or_else(|| {
        ApiError::at(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD",
            "The attributes are not an object",
            "/data/attributes",
        )
    })?;
    if let Some(name) = attributes.keys().find(|name| name.as_str() != "title") {
        return Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            core_metadata::pipeline::UNKNOWN_ATTRIBUTE,
            "A push takes only the attribute title",
            &format!("/data/attributes/{name}"),
        ));
    }
    match attributes.get("title") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(title)) => {
            let length = title.chars().count();
            if length == 0 || length > TITLE_MAX {
                return Err(bad_title("The title has 1 to 200 characters"));
            }
            if title.contains(['\n', '\r']) {
                return Err(bad_title("The title has no line break"));
            }
            Ok(Some(title.clone()))
        }
        Some(_) => Err(bad_title("The title is a string")),
    }
}

fn in_progress(state: &ConfigGit, push: Uuid) -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        IN_PROGRESS,
        "A save to git is already queued or running",
    )
    .with_meta(meta(&[(
        "pushId",
        json!(state.records.wire_id(CONFIG_GIT_PUSHES, push)),
    )]))
}

fn database(error: sqlx::Error) -> ApiError {
    ApiError::internal(&error)
}

/// `POST /{slug}/api/config-git-pushes`: see the module docs.
pub(super) async fn create(
    State(state): State<ConfigGit>,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = export_caller(&state.authz, &head).await?;
    let title = parse(&bytes)?;
    let user = caller.principal.user_id;
    // `via` names the credential: a session, or a token. A service principal's token is a token
    // (spec p4/02 C18); the actor's `userType` says it is a service.
    let via = match caller.amr {
        Some(Amr::Oidc) => "session",
        _ => "pat",
    };
    let limits = state.limits();
    let mut tx = state
        .db
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("kn-core:config_git/request"),
        )
        .await?;
    let Some(copy) = connection::current(&mut tx, &state.settings).await.map_err(database)? else {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            NOT_CONFIGURED,
            "Choose a github-token credential in config.git.credential first",
        ));
    };
    if let Some(live) = store::live(&mut tx).await.map_err(database)? {
        return Err(in_progress(&state, live));
    }
    let id = Uuid::now_v7();
    let push = NewPush {
        id,
        title: title.as_deref(),
        copy: &copy,
        via,
        requested_by: user,
    };
    if !store::insert(&mut tx, &push).await.map_err(database)? {
        // Another request won the partial unique index after the check above.
        let live = store::live(&mut tx).await.map_err(database)?;
        return Err(live.map_or_else(
            || ApiError::busy(&"a concurrent save to git"),
            |live| in_progress(&state, live),
        ));
    }
    let queue = core_jobs::engine::queue();
    // Kn-dev spec p9/06 R6: a push is root-only work, the platform's own.
    let system = kn_jobs::NodeContext::system(tx.tenant(), "core.config-git.push");
    queue
        .enqueue(
            &mut tx,
            &system,
            NewJob::new(PUSH_KIND, json!({ "pushId": id.to_string() })).with_policy(limits.policy()),
        )
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let audit = state
        .emitter
        .audit()
        .ok_or_else(|| ApiError::internal(&"the git connector needs the audit queue"))?;
    let actor = core_metadata::Actor::User {
        tenant_id: caller.tenant.id,
        user_id: user,
        via: None,
        credential: Default::default(),
    };
    let event = core_metadata::audit::builder("config-git.push-requested", &actor, None, caller.client.as_ref())
        .target(Some(AuditTarget::new(CONFIG_GIT_PUSHES, id.to_string(), title.clone())))
        .details(&ConfigGitPushRequested {
            via: via.to_owned(),
            credential: copy.credential_name.clone(),
            repository: copy.repository.clone(),
            environment: copy.connection.environment.clone(),
        })
        .build()
        .map_err(|e| ApiError::internal(&e))?;
    let pending = core_metadata::audit::record(audit, &mut Tx::Tenant(&mut tx), event).await?;
    store::prune(&mut tx, limits.keep).await.map_err(database)?;
    let registry = state.records.engine().pipeline().registry();
    let collection = registry
        .get(CONFIG_GIT_PUSHES)
        .ok_or_else(|| ApiError::internal(&"the config-git-pushes collection is not registered"))?
        .clone();
    let row = records::find(&mut Tx::Tenant(&mut tx), &collection, id, false)
        .await?
        .ok_or_else(|| ApiError::internal(&"a queued push is missing"))?;
    let resource = core_metadata::resource::resource(&collection, &row, &LinkBuilder::new(&slug))
        .map_err(|e| ApiError::internal(&e))?;
    state
        .emitter
        .outbox()
        .commit(tx, vec![pending])
        .await
        .map_err(|e| ApiError::internal(&e))?;
    queue.wake();
    let mut response = created(json!({ "data": resource }));
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn body(value: Value) -> Vec<u8> {
        serde_json::to_vec(&value).unwrap()
    }

    fn pointer(error: &ApiError) -> String {
        let body = serde_json::to_value(error.errors()).unwrap();
        body.pointer("/0/source/pointer")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    }

    #[test]
    fn a_title_is_optional_and_checked() {
        assert_eq!(
            parse(&body(json!({"data": {"type": "config-git-pushes"}}))).unwrap(),
            None
        );
        assert_eq!(
            parse(&body(
                json!({"data": {"type": "config-git-pushes", "attributes": {"title": "Q3"}}})
            ))
            .unwrap(),
            Some("Q3".to_owned())
        );
        for title in [json!(""), json!("a\nb"), json!("x".repeat(201)), json!(3)] {
            let error = parse(&body(
                json!({"data": {"type": "config-git-pushes", "attributes": {"title": title}}}),
            ))
            .unwrap_err();
            assert_eq!(error.status(), StatusCode::BAD_REQUEST);
            assert_eq!(pointer(&error), "/data/attributes/title");
        }
        assert!(
            parse(&body(
                json!({"data": {"type": "config-git-pushes", "attributes": {"title": "x".repeat(200)}}})
            ))
            .is_ok()
        );
    }

    #[test]
    fn other_members_are_refused() {
        let error = parse(&body(
            json!({"data": {"type": "config-git-pushes", "attributes": {"status": "SUCCEEDED"}}}),
        ))
        .unwrap_err();
        assert_eq!(pointer(&error), "/data/attributes/status");
        let error = parse(&body(
            json!({"data": {"type": "config-git-pushes", "relationships": {}}}),
        ))
        .unwrap_err();
        assert_eq!(pointer(&error), "/data/relationships");
        let error = parse(&body(json!({"data": {"type": "credential-tests"}}))).unwrap_err();
        assert_eq!(error.status(), StatusCode::CONFLICT);
    }
}
