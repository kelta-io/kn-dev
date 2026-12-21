//! What a record page's metadata reads cost on a tenant of realistic size (ops/request-latency):
//! 160 user collections of 40 fields, lookups between them and a profile with grants on each.
//! `#[ignore]`d: it times the routes and prints the medians, nightly runs it as a smoke test.
//! `cargo nextest run -p kn-core --release --run-ignored only request_cpu --no-capture`.

use std::time::{Duration, Instant};

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use super::{Harness, T, definition, definitions_path, read};

const COLLECTIONS: usize = 160;
const FIELDS: usize = 40;
const ROUNDS: usize = 15;

pub(crate) fn name(i: usize) -> String {
    format!("c{i:03}")
}

/// Collection `i`: `FIELDS` fields, the first a lookup of `c000` (a page's many related lists),
/// two more lookups of earlier collections.
fn collection(i: usize) -> Value {
    let mut fields = vec![json!({"name": "title", "type": "STRING", "required": true})];
    if i > 0 {
        fields.push(json!({"name": "root", "type": "LOOKUP", "reference": {"collection": name(0)}}));
        fields.push(json!({"name": "previous", "type": "LOOKUP", "reference": {"collection": name(i - 1)}}));
        fields.push(json!({"name": "half", "type": "LOOKUP", "reference": {"collection": name(i / 2)}}));
    }
    let kinds = [
        "STRING", "INTEGER", "BOOLEAN", "DATE", "DOUBLE", "DATETIME", "EMAIL", "TEXT",
    ];
    let mut n = 0;
    while fields.len() < FIELDS {
        fields.push(json!({"name": format!("f{n:02}"), "type": kinds[n % kinds.len()]}));
        n += 1;
    }
    let mut body = definition(&name(i), Value::Array(fields));
    body["data"]["attributes"]["displayName"] = json!(format!("Collection {i}"));
    body
}

/// A tenant of `COLLECTIONS` collections, and a Standard User who may read and edit each.
pub(crate) async fn sized(h: &Harness) -> uuid::Uuid {
    let started = Instant::now();
    for i in 0..COLLECTIONS {
        let (status, body) = h
            .call(
                Method::POST,
                &definitions_path(&h.a, None),
                &h.a,
                Some(h.a.admin),
                Some(collection(i)),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    // Kn-dev spec p8/23 R1: `c000` names the most related lists a collection may (20).
    let root = h.collection_id(&h.a, &name(0)).await;
    let lists: Vec<Value> = (1..=20)
        .map(|i| json!({"collection": name(i), "field": "root"}))
        .collect();
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("/{}/api/collections/{root}", h.a.slug),
            &h.a,
            Some(h.a.admin),
            Some(json!({"data": {"type": "collections", "id": root, "attributes": {"relatedLists": lists}}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let profile = h.profile(&h.a, "Standard User").await.to_string();
    for i in 0..COLLECTIONS {
        let id = h.collection_id(&h.a, &name(i)).await;
        let object = json!({"profileId": profile, "collectionId": id,
            "canCreate": true, "canRead": true, "canEdit": true});
        let (status, body) = h.post(&h.a, h.a.admin, "profile-object-permissions", object).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let user = h.user(&h.a, "standard@tenant-a.example.com", "Standard User").await;
    eprintln!("sized tenant in {:?}", started.elapsed());
    user
}

impl Harness {
    /// A `GET` of `path` with `If-None-Match` when given: the status, the `ETag` and the time.
    pub(crate) async fn timed_get(
        &self,
        path: &str,
        tenant: &T,
        user: uuid::Uuid,
        etag: Option<&str>,
    ) -> (StatusCode, Option<String>, Duration) {
        let assertion = self.running.assertion(tenant.uuid(), Some(user), "GET", path);
        let mut request = self
            .http
            .get(self.running.url(path))
            .header(kn_service::assertion::HEADER, assertion)
            .header("accept", "application/vnd.api+json");
        if let Some(etag) = etag {
            request = request.header("if-none-match", etag);
        }
        let started = Instant::now();
        let response = request.send().await.unwrap();
        let status = response.status();
        let tag = response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let _ = response.bytes().await.unwrap();
        (status, tag, started.elapsed())
    }
}

fn median(mut times: Vec<Duration>) -> Duration {
    times.sort();
    times[times.len() / 2]
}

async fn time(h: &Harness, label: &str, path: &str, user: uuid::Uuid, conditional: bool) {
    let (status, tag, _) = h.timed_get(path, &h.a, user, None).await;
    assert_eq!(status, StatusCode::OK, "{label}");
    let mut times = Vec::new();
    for _ in 0..ROUNDS {
        let (status, _, took) = h
            .timed_get(path, &h.a, user, if conditional { tag.as_deref() } else { None })
            .await;
        assert_eq!(
            status,
            if conditional {
                StatusCode::NOT_MODIFIED
            } else {
                StatusCode::OK
            },
            "{label}"
        );
        times.push(took);
    }
    eprintln!("TIMING {label}: median {:?}", median(times));
}

#[sqlx::test(migrations = false)]
#[ignore = "a timing run on a large tenant (ops/request-latency); nightly"]
async fn record_page_metadata_reads(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let standard = sized(&h).await;
    let one = definitions_path(&h.a, Some(&name(0)));
    let leaf = definitions_path(&h.a, Some(&name(COLLECTIONS - 1)));
    let me = format!("/{}/api/me?include=permissions", h.a.slug);
    let manifest = format!("/{}/api/ui/manifest", h.a.slug);
    let list = format!(
        "/{}/api/collection-definitions?filter[name][in]={}",
        h.a.slug,
        (0..10).map(name).collect::<Vec<_>>().join(",")
    );
    for (who, user) in [("admin", h.a.admin), ("standard", standard)] {
        time(&h, &format!("{who} definition c000 200"), &one, user, false).await;
        time(&h, &format!("{who} definition c000 304"), &one, user, true).await;
        time(&h, &format!("{who} definition leaf 304"), &leaf, user, true).await;
        time(&h, &format!("{who} definitions list of 10"), &list, user, false).await;
        time(&h, &format!("{who} me"), &me, user, false).await;
        time(&h, &format!("{who} manifest"), &manifest, user, false).await;
    }
    let (_, body) = read(h.send(Method::GET, &one, &h.a, Some(standard), None).await).await;
    assert!(body["data"]["attributes"]["relatedLists"].as_array().unwrap().len() == 20);
}
