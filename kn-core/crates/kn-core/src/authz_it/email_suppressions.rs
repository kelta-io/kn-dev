//! Kn-dev spec p5/13 C1, C5: `email-suppressions` through the record API, as an admin writes it.
use super::*;

const COLLECTION: &str = "email-suppressions";

fn codes(body: &Value) -> Vec<String> {
    body["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|error| error["code"].as_str().map(str::to_owned))
        .collect()
}

/// C1: an address with an upper-case letter is refused by the collection's pattern, so every
/// stored address is lower case; a second entry of an address is the generic unique refusal; the
/// default reason is `MANUAL`, `systemMaintained` fields are the native module's alone, and an
/// entry is added and removed (System Administrator).
#[sqlx::test(migrations = false)]
async fn email_suppressions_address_pattern_refuses_upper_case(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h
        .post(&h.a, h.a.admin, COLLECTION, json!({"address": "Ada@Example.com"}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(codes(&body), ["pattern"], "{body}");
    assert_eq!(body["errors"][0]["source"]["pointer"], "/data/attributes/address");

    let (status, body) = h
        .post(&h.a, h.a.admin, COLLECTION, json!({"address": "ada@example.com"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["reason"], "MANUAL");
    let id = body["data"]["id"].as_str().unwrap().to_owned();

    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            COLLECTION,
            json!({"address": "ada@example.com", "reason": "BOUNCE"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(codes(&body), ["unique"], "{body}");

    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            COLLECTION,
            json!({"address": "bob@example.com", "feedbackId": "x"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(codes(&body), ["systemMaintained"], "{body}");

    let (status, body) = h.delete(&h.a, h.a.admin, COLLECTION, &id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}
