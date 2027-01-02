#![allow(clippy::unwrap_used)]

use kn_settings::Settings;

use super::*;
use crate::scripts::testing;

fn tenant() -> TenantId {
    TenantId::from_uuid(Uuid::now_v7()).unwrap()
}

async fn view(settings: &Settings, tenant: TenantId) -> View {
    settings.tenant(tenant).await.unwrap()
}

fn context_of_test() -> Context {
    Context {
        request_id: RequestId::generate(),
        path: "/api/flow-script-evaluations".to_owned(),
        links: kn_jsonapi::LinkBuilder::new("tenant"),
        retry_after_secs: 30,
    }
}

fn trial(source: &str, input: Option<Value>) -> Trial {
    Trial {
        source: source.to_owned(),
        input,
    }
}

async fn answer_of(response: Response) -> (StatusCode, Value, Option<String>) {
    let retry = response
        .headers()
        .get(header::RETRY_AFTER)
        .map(|value| value.to_str().unwrap().to_owned());
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap(), retry)
}

/// R23: with no free place the trial is refused at once, to try again.
#[tokio::test]
async fn busy() {
    let settings = testing::settings(&[("wasm.slot-wait-ms", json!(1))]).await;
    let (scripts, sandbox) = testing::scripts(settings.clone()).await;
    let tenant = tenant();
    let view = view(&settings, tenant).await;
    // Compiled already: the run itself finds no place.
    let trial = trial("export default () => 1", Some(json!(null)));
    let first = evaluate(&scripts, &view, tenant, &trial).await.unwrap();
    assert_eq!(first["status"], "SUCCEEDED", "{first:?}");
    let held = testing::occupy(&scripts, &sandbox).await;
    let error = evaluate(&scripts, &view, tenant, &trial).await.unwrap_err();
    let (status, body, retry) = answer_of(context_of_test().error(error)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["errors"][0]["code"], SCRIPT_BUSY, "{body}");
    assert_eq!(retry.as_deref(), Some("1"));
    for call in held {
        call.await.unwrap();
    }
}

/// R23: a source or an input over its limit is the request's own error, at its attribute.
#[tokio::test]
async fn too_large() {
    let settings = testing::settings(&[
        ("wasm.script.max-source-bytes", json!(1024)),
        ("flows.run.max-state-bytes", json!(65_536)),
    ])
    .await;
    let (scripts, _) = testing::scripts(settings.clone()).await;
    let tenant = tenant();
    let view = view(&settings, tenant).await;
    for (trial, pointer, limit) in [
        (trial(&"/".repeat(1025), None), "/data/attributes/source", 1024),
        (
            trial("export default () => 1", Some(json!("x".repeat(65_536)))),
            "/data/attributes/input",
            65_536,
        ),
    ] {
        let error = evaluate(&scripts, &view, tenant, &trial).await.unwrap_err();
        let (status, body, _) = answer_of(context_of_test().error(error)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        let error = &body["errors"][0];
        assert_eq!(error["code"], "maxBytes", "{body}");
        assert_eq!(error["source"]["pointer"], pointer, "{body}");
        assert_eq!(error["meta"]["limit"], limit, "{body}");
    }
}

/// R18, R21: switched off, a source is still checked, and nothing runs.
#[tokio::test]
async fn switched_off_only_checks() {
    let settings = testing::settings(&[("wasm.script.enabled", json!(false))]).await;
    let (scripts, _) = testing::scripts(settings.clone()).await;
    let tenant = tenant();
    let view = view(&settings, tenant).await;
    let source = "export default () => 1";
    let checked = evaluate(&scripts, &view, tenant, &trial(source, None)).await.unwrap();
    assert_eq!(Value::Object(checked), json!({"status": "VALID"}));
    let run = evaluate(&scripts, &view, tenant, &trial(source, Some(json!(1))))
        .await
        .unwrap();
    assert_eq!(run["error"]["name"], DISABLED, "{run:?}");
    let bad = evaluate(&scripts, &view, tenant, &trial("export default (", Some(json!(1))))
        .await
        .unwrap();
    assert_eq!(bad["error"]["name"], INVALID, "{bad:?}");
    assert_eq!(bad["error"]["line"], 1, "{bad:?}");
}

/// The body holds `source` and `input`, and nothing else.
#[test]
fn a_trial_is_read_strictly() {
    let read = |attributes: Value| {
        Trial::read(
            json!({"data": {"type": TYPE, "attributes": attributes}})
                .to_string()
                .as_bytes(),
        )
    };
    assert!(read(json!({"source": "x"})).unwrap().input.is_none());
    assert_eq!(
        read(json!({"source": "x", "input": null})).unwrap().input,
        Some(Value::Null)
    );
    for refused in [json!({}), json!({"source": 1}), json!({"source": "x", "tenant": "y"})] {
        assert!(read(refused.clone()).is_err(), "{refused}");
    }
}
