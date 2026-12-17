//! Lifecycles over the real hooks (kn-dev spec p10/01): the tests that need the definition
//! version, the registries and the migrations together.

use super::*;
use core_model::LIFECYCLES;

fn stage_fields() -> Value {
    json!([
        {"name": "name", "type": "STRING", "required": true, "unique": true},
        {"name": "amount", "type": "INTEGER"},
        {"name": "stage", "type": "PICKLIST", "picklist": {
            "values": [{"value": "draft"}, {"value": "sent"}, {"value": "accepted"}, {"value": "void"}],
            "restricted": true
        }},
    ])
}

fn quote_lifecycle() -> Value {
    json!({
        "name": "quote-flow",
        "collection": "quotes",
        "field": "stage",
        "initialState": "draft",
        "states": [
            {"name": "draft"}, {"name": "sent"}, {"name": "accepted", "final": true}, {"name": "void", "final": true}
        ],
        "transitions": [
            {"name": "send", "displayName": "Send", "from": ["draft"], "to": "sent",
             "guard": "amount > 0", "guardMessage": "The amount must be above zero"},
            {"name": "accept", "from": ["sent"], "to": "accepted", "reason": "optional"},
            {"name": "withdraw", "from": ["draft", "sent"], "to": "void", "reason": "required"}
        ],
    })
}

/// A lifecycle committed with its echo, or the pipeline's refusal.
async fn lifecycle(h: &Harness, attributes: Value) -> Result<Uuid, core_metadata::WriteError> {
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let lifecycles = h.pipeline.registry().get(LIFECYCLES).unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let written = h
        .pipeline
        .create(&mut Tx::Tenant(&mut tx), &request, lifecycles, record(attributes))
        .await?;
    let id = id_of(&written.record);
    h.commit(tx, written.pending, true).await;
    Ok(id)
}

fn firing(id: &str, transition: &str, attributes: Value) -> Value {
    let mut attrs = json!({"transition": transition});
    attrs
        .as_object_mut()
        .unwrap()
        .extend(attributes.as_object().unwrap().clone());
    json!({"data": {
        "type": "record-transitions",
        "attributes": attrs,
        "relationships": {"record": {"data": {"type": "quotes", "id": id}}},
    }})
}

/// R11, R12, R14, R15, R17, R18: a create takes the initial state, a direct write of the stage is
/// refused, a firing moves the record and writes one transition record, and a record in another
/// state is `409` with the allowed list.
#[sqlx::test(migrations = false)]
async fn a_transition_is_the_one_writer_of_the_stage(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("quotes", Some("name"), stage_fields(), true).await;
    lifecycle(&h, quote_lifecycle()).await.unwrap();
    let created = h.create("quotes", json!({"name": "q1", "amount": 5})).await;
    assert_eq!(created["attributes"]["stage"], "draft", "{created}");
    let id = super::id(&created);

    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("quotes/{id}"),
            Some(document(json!({"stage": "sent"}))),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "transitionManaged"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["source"]["pointer"], "/data/attributes/stage");
    // The stored value resent is no change.
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("quotes/{id}"),
            Some(document(json!({"stage": "draft", "amount": 6}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // Another create state is refused.
    let (status, body) = h
        .call(
            Method::POST,
            "quotes",
            Some(document(json!({"name": "q2", "stage": "sent"}))),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "transitionManaged"),
        "{body}"
    );

    // The firing.
    let (status, body) = h
        .call(Method::POST, "record-transitions", Some(firing(&id, "send", json!({}))))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["type"], "record-transitions");
    assert_eq!(body["data"]["attributes"]["fromState"], "draft");
    assert_eq!(body["data"]["attributes"]["toState"], "sent");
    assert!(body["data"]["meta"]["record"]["etag"].is_string());
    let (_, record) = h.call(Method::GET, &format!("quotes/{id}"), None).await;
    assert_eq!(record["data"]["attributes"]["stage"], "sent");
    // `send` leaves `draft` only.
    let (status, body) = h
        .call(Method::POST, "record-transitions", Some(firing(&id, "send", json!({}))))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "TRANSITION_NOT_ALLOWED"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["meta"]["state"], "sent");
    assert_eq!(
        body["errors"][0]["meta"]["allowedTransitions"],
        json!(["accept", "withdraw"])
    );
    // The history: the create row and the firing.
    let (status, body) = h
        .call(
            Method::GET,
            &format!("record-transitions?filter[collection][eq]=quotes&filter[record][eq]={id}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 2, "{body}");
    h.stop().await;
}

/// R5, R15, R7: a false guard is `422` with the author's message, a required reason is `400`, and
/// nothing is written by a refusal.
#[sqlx::test(migrations = false)]
async fn guards_and_statements_are_checked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("quotes", Some("name"), stage_fields(), true).await;
    lifecycle(&h, quote_lifecycle()).await.unwrap();
    let created = h.create("quotes", json!({"name": "q1", "amount": 0})).await;
    let id = super::id(&created);
    let (status, body) = h
        .call(Method::POST, "record-transitions", Some(firing(&id, "send", json!({}))))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "TRANSITION_GUARD_FAILED"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["detail"], "The amount must be above zero");
    let (status, body) = h
        .call(
            Method::POST,
            "record-transitions",
            Some(firing(&id, "withdraw", json!({}))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"][0]["source"]["pointer"], "/data/attributes/reason");
    let (status, body) = h
        .call(
            Method::POST,
            "record-transitions",
            Some(firing(&id, "withdraw", json!({"reason": "late"}))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["reason"], "late");
    h.stop().await;
}

/// R3, R4, R9: a graph with a state the picklist lacks, a state no path reaches, a self-transition
/// or a transition out of a final state is refused whole.
#[sqlx::test(migrations = false)]
async fn a_bad_graph_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("quotes", Some("name"), stage_fields(), true).await;
    let mut unreachable = quote_lifecycle();
    unreachable["transitions"].as_array_mut().unwrap().remove(1);
    let refused = lifecycle(&h, unreachable).await.unwrap_err();
    let core_metadata::WriteError::Validation(errors) = refused else {
        panic!("{refused:?}")
    };
    assert!(
        errors
            .iter()
            .any(|e| e.code() == "lifecycleState" && e.meta.contains_key("unreachable")),
        "{errors:?}"
    );
    let mut escape = quote_lifecycle();
    escape["transitions"][1]["from"] = json!(["accepted"]);
    assert!(lifecycle(&h, escape).await.is_err());
    let mut selfie = quote_lifecycle();
    selfie["transitions"][0]["to"] = json!("draft");
    assert!(lifecycle(&h, selfie).await.is_err());
    let mut other = quote_lifecycle();
    other["states"][0]["name"] = json!("nope");
    assert!(lifecycle(&h, other).await.is_err());
    // A system collection takes none.
    let mut system = quote_lifecycle();
    system["collection"] = json!("users");
    assert!(lifecycle(&h, system).await.is_err());
    h.stop().await;
}

/// R26: the stage history is append-only: a `PATCH` or `DELETE` of a transition record is refused.
#[sqlx::test(migrations = false)]
async fn the_stage_history_is_append_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("quotes", Some("name"), stage_fields(), true).await;
    lifecycle(&h, quote_lifecycle()).await.unwrap();
    let created = h.create("quotes", json!({"name": "q1", "amount": 5})).await;
    let id = super::id(&created);
    let (_, fired) = h
        .call(Method::POST, "record-transitions", Some(firing(&id, "send", json!({}))))
        .await;
    let row = fired["data"]["id"].as_str().unwrap().to_owned();
    let (status, _) = h
        .call(
            Method::PATCH,
            &format!("record-transitions/{row}"),
            Some(json!({"data": {"type": "record-transitions", "id": row, "attributes": {"reason": "x"}}})),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = h.call(Method::DELETE, &format!("record-transitions/{row}"), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    h.stop().await;
}
