//! `GET /{slug}/api/launchable-flows` (kn-dev spec p8/19 R14, R15): the flows the caller may
//! launch now, by R7's one rule, five attributes each, every answer `private, no-store`.

use super::flow_launch::{QUOTES, REP, World, done, launched_by};
use super::*;

/// R14: the rep lists exactly the flows that name their profile, each with five attributes and
/// `links.self` only; the admin lists every active flow; `/{id}` is the list's resource.
#[sqlx::test(migrations = false)]
async fn serves_five_attributes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let schema = json!({"type": "object", "properties": {"message": {"type": "string"}}});
    let with_input = w
        .flow_with(
            "with-input",
            launched_by(&[REP], None),
            done(),
            json!({"inputSchema": schema}),
        )
        .await;
    let bare = w.flow("bare", json!({"type": "manual", "config": {}}), done()).await;
    let (status, body) = w.get(w.rep, "launchable-flows").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let names: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|flow| flow["attributes"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["look-quote", "send-quote", "with-input"], "{body}");
    let listed = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|flow| flow["id"] == json!(with_input))
        .unwrap()
        .clone();
    let mut keys: Vec<&String> = listed.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["attributes", "id", "links", "type"], "{listed}");
    assert_eq!(listed["type"], "launchable-flows");
    assert_eq!(
        listed["attributes"],
        json!({"name": "with-input", "displayName": "with-input", "description": null,
            "collection": QUOTES, "inputSchema": schema}),
        "{listed}"
    );
    let (status, one) = w.get(w.rep, &format!("launchable-flows/{with_input}")).await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["data"], listed);
    let (status, body) = w.get(w.h.b.admin, "launchable-flows?filter[name][eq]=bare").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"][0]["id"],
        json!(bare),
        "the admin lists every active flow: {body}"
    );
    let (status, body) = w
        .get(
            w.rep,
            "launchable-flows?fields[launchable-flows]=displayName&sort=-name&page[size]=1",
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"][0]["attributes"],
        json!({"displayName": "with-input"}),
        "{body}"
    );
    assert!(body["links"]["next"].is_string(), "{body}");
}

/// R15: an unknown id, a flow the caller may not launch and a malformed id are one `404`.
#[sqlx::test(migrations = false)]
async fn unknown_and_not_launchable_are_one_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let (status, baseline) = w.get(w.agent, &format!("launchable-flows/{}", w.send)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{baseline}");
    let baseline = super::flow_launch::refusal(&baseline);
    for id in [Uuid::now_v7().to_string(), "not-an-id".to_owned()] {
        let (status, body) = w.get(w.rep, &format!("launchable-flows/{id}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(super::flow_launch::refusal(&body), baseline, "{body}");
    }
    let (status, body) = w.get(w.agent, "launchable-flows").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"], json!([]), "{body}");
}

/// R15: the list takes its five parameters and nothing else; a guest is `401`.
#[sqlx::test(migrations = false)]
async fn parameters_are_closed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    for query in [
        "filter[active][eq]=true",
        "filter[name][eq]=a,b",
        "sort=description",
        "page[size]=201",
        "page[after]=nope",
        "include=versions",
        "fields[launchable-flows]=definition",
    ] {
        let (status, body) = w.get(w.rep, &format!("launchable-flows?{query}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
    }
    let (status, body) = w.get(w.rep, &format!("launchable-flows/{}?sort=name", w.send)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let path = api_path(&w.h.b, "launchable-flows");
    let (status, body) = w.h.call(Method::GET, &path, &w.h.b, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

/// R15: every answer, a `404` included, is `Cache-Control: private, no-store`.
#[sqlx::test(migrations = false)]
async fn no_store(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    for rest in [
        "launchable-flows".to_owned(),
        format!("launchable-flows/{}", w.send),
        format!("launchable-flows/{}", Uuid::now_v7()),
    ] {
        let response =
            w.h.send(Method::GET, &api_path(&w.h.b, &rest), &w.h.b, Some(w.rep), None)
                .await;
        assert_eq!(response.headers()["cache-control"], "private, no-store", "{rest}");
    }
}
