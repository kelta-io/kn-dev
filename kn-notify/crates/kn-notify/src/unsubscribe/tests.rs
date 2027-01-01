#![allow(clippy::unwrap_used, clippy::expect_used)]
//! kn-dev spec p5/13 C8–C11: the unsubscribe pages on the `api::tests` stand-in.
use super::*;
use crate::{api::tests::Stack, ports::it::Captured};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::sync::atomic::Ordering;

const ADDRESS: &str = "reader@example.com";

/// A valid link of tenant A and its path.
fn link(stack: &Stack) -> (String, String) {
    let token = token::seal(&stack.api.keys, stack.core.a, Uuid::now_v7(), ADDRESS).unwrap();
    let path = format!("/alpha/notify/unsubscribe?t={token}");
    (token, path)
}

async fn body(response: reqwest::Response) -> (reqwest::StatusCode, HeaderMap, String) {
    let status = response.status();
    let headers = response.headers().clone();
    (status, headers, response.text().await.unwrap())
}

/// C11: every page header is kn-notify's own, on a valid, an invalid and an unavailable page.
#[sqlx::test(migrations = false)]
async fn page_headers_set_by_kn_notify(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let (_, path) = link(&stack);
    for (path, status) in [
        (path.as_str(), 200),
        ("/alpha/notify/unsubscribe?t=bad", 400),
        ("/alpha/notify/unsubscribe", 400),
    ] {
        let (got, headers, _) = body(
            stack
                .public(Method::GET, path, stack.core.a)
                .send()
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(got.as_u16(), status, "{path}");
        assert_eq!(headers["content-type"], "text/html; charset=utf-8");
        assert_eq!(headers["cache-control"], "no-store");
        assert_eq!(headers["referrer-policy"], "no-referrer");
        assert_eq!(headers["x-content-type-options"], "nosniff");
        assert_eq!(headers["x-robots-tag"], "noindex");
        assert_eq!(
            headers["content-security-policy"],
            "sandbox allow-forms; default-src 'none'; style-src 'unsafe-inline'; img-src data:; form-action https://kn.test/alpha/notify/unsubscribe; frame-ancestors 'none'; base-uri 'none'"
        );
    }
    // HEAD answers the same headers and no body.
    let (status, headers, text) = body(
        stack
            .public(Method::HEAD, &path, stack.core.a)
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(headers["cache-control"], "no-store");
    assert!(text.is_empty());
    assert!(stack.core.upserts.lock().unwrap().is_empty());
    stack.stop().await;
}

/// C10: the page is the variant of the request's `Accept-Language`, else the tenant's default.
#[sqlx::test(migrations = false)]
async fn pages_render_the_accept_language_variant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let (_, path) = link(&stack);
    let (_, _, german) = body(
        stack
            .public(Method::GET, &path, stack.core.a)
            .header("accept-language", "fr;q=0.2, de")
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert!(german.contains("<html lang=\"de\">"), "{german}");
    assert!(german.contains("<h1>de confirm</h1>"), "{german}");
    let (_, _, english) = body(
        stack
            .public(Method::GET, &path, stack.core.a)
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert!(english.contains("<html lang=\"en\">"), "{english}");
    assert!(
        english.contains("<p>en confirm alpha Company</p>"),
        "{english}"
    );
    assert!(english.contains("<form method=\"post\"><button type=\"submit\">"));
    stack.stop().await;
}

/// C10: a failed template read serves the fixed English page with the same status.
#[sqlx::test(migrations = false)]
async fn template_read_failure_uses_the_fixed_page(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    stack.core.templates.store(false, Ordering::SeqCst);
    let (_, path) = link(&stack);
    let (status, _, text) = body(
        stack
            .public(Method::GET, &path, stack.core.a)
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, 200);
    assert!(text.contains("<h1>Unsubscribe</h1>"), "{text}");
    assert!(text.contains("<form method=\"post\">"));
    let (status, _, text) = body(
        stack
            .public(Method::GET, "/alpha/notify/unsubscribe?t=x", stack.core.a)
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, 400);
    assert!(text.contains("This link does not work"), "{text}");
    stack.stop().await;
}

/// C10: the subject is text in `<title>`, `<h1>` and the button, never markup.
#[sqlx::test(migrations = false)]
async fn subject_is_text_escaped(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let (_, path) = link(&stack);
    let (_, _, text) = body(
        stack
            .public(Method::GET, &path, stack.core.a)
            .send()
            .await
            .unwrap(),
    )
    .await;
    let escaped = "confirm &lt;b&gt;&amp;&lt;/b&gt;";
    assert!(
        text.contains(&format!("<title>{escaped}</title>")),
        "{text}"
    );
    assert!(text.contains(&format!("<h1>{escaped}</h1>")));
    assert!(text.contains(&format!("<button type=\"submit\">{escaped}</button>")));
    assert!(!text.contains("<b>"));
    stack.stop().await;
}

/// C10: the page body keeps only the allowlist.
#[sqlx::test(migrations = false)]
async fn page_html_is_sanitized(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let (_, path) = link(&stack);
    let (_, _, text) = body(
        stack
            .public(Method::GET, &path, stack.core.a)
            .header("accept-language", "de")
            .send()
            .await
            .unwrap(),
    )
    .await;
    for refused in [
        "<script",
        "alert(1)",
        "http-equiv",
        "evil.example.com",
        "javascript:",
        "onclick",
        "<input",
    ] {
        assert!(!text.contains(refused), "{refused} in {text}");
    }
    // Only the page's own form and its one charset/viewport metas remain.
    assert_eq!(text.matches("<form").count(), 1);
    assert!(text.contains("href=\"https://ok.example.com\""), "{text}");
    assert!(text.contains("style=\"color:red\""));
    assert!(text.contains("src=\"data:image/png;base64,AA==\""));
    // The allowlist, unit by unit.
    assert_eq!(
        sanitize("<a href=\"data:text/html,x\">d</a>"),
        "<a rel=\"noopener noreferrer\">d</a>"
    );
    assert_eq!(
        sanitize("<a href=\"/relative\">r</a>"),
        "<a rel=\"noopener noreferrer\">r</a>"
    );
    assert_eq!(sanitize("<style>p{}</style><p>t</p>"), "<p>t</p>");
    // D19: a scheme hidden by controls, an unclosed element, a stray end tag, comments,
    // entities and a raw-text element's content.
    assert_eq!(
        sanitize("<a href=\" java\tscript:x()\">j</a><a href=\"\tHTTPS://ok.example.com\">o</a>"),
        "<a rel=\"noopener noreferrer\">j</a><a href=\"\tHTTPS://ok.example.com\" rel=\"noopener noreferrer\">o</a>"
    );
    assert_eq!(
        sanitize("<div><b>x</p></div><i>open"),
        "<div><b>x</b></div><i>open</i>"
    );
    assert_eq!(
        sanitize("<!-- c --><p onclick=\"x()\">&lt;&amp;</p>"),
        "<p>&lt;&amp;</p>"
    );
    assert_eq!(
        sanitize("<textarea><p>t</p></textarea><title>x</title><noscript><b>n</b></noscript>ok"),
        "ok"
    );
    assert_eq!(
        sanitize("<img src=\"https://evil.example.com/p.png\" alt=\"a&quot;b\">"),
        "<img alt=\"a&quot;b\">"
    );
    assert_eq!(sanitize("<form><input name=\"x\">kept</form>"), "kept");
    stack.stop().await;
}

/// C9, R8: a write core does not take is `503` with `Retry-After`, and the next try writes.
#[sqlx::test(migrations = false)]
async fn core_failure_is_503_with_retry_after(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let (_, path) = link(&stack);
    stack.core.records_down.store(true, Ordering::SeqCst);
    let (status, headers, text) = body(
        stack
            .public(Method::POST, &path, stack.core.a)
            .body("List-Unsubscribe=One-Click")
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, 503);
    assert_eq!(headers["retry-after"], "60");
    assert_eq!(headers["cache-control"], "no-store");
    assert!(text.contains("<html"));
    assert!(stack.core.suppressions.lock().unwrap().is_empty());
    stack.core.records_down.store(false, Ordering::SeqCst);
    let response = stack
        .public(Method::POST, &path, stack.core.a)
        .body("List-Unsubscribe=One-Click")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        stack
            .core
            .suppressions
            .lock()
            .unwrap()
            .get(&(stack.core.a, ADDRESS.to_owned()))
            .map(String::as_str),
        Some("UNSUBSCRIBE")
    );
    let upsert = stack.core.upserts.lock().unwrap()[0].clone();
    assert_eq!(upsert["create"]["reason"], "UNSUBSCRIBE");
    assert!(upsert["create"]["message"].is_string());
    assert!(upsert["widen"].is_null());
    stack.stop().await;
}

/// C9: no log line or span carries the address or the token.
#[sqlx::test(migrations = false)]
async fn no_address_or_token_in_logs(pool: PgPoolOptions, connect: PgConnectOptions) {
    let captured = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_span_events(tracing_subscriber::fmt::format::FmtSpan::FULL)
        .with_writer(captured.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let stack = Stack::new(pool, connect).await;
    let (token, path) = link(&stack);
    for method in [Method::GET, Method::POST] {
        let response = stack
            .public(method, &path, stack.core.a)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
    }
    stack.stop().await;
    let text = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    for secret in [ADDRESS, token.as_str()] {
        assert!(!text.contains(secret), "{secret} was logged");
    }
}

/// Kn-dev spec p11/06 R19: the link of a report's mail stops one schedule for one recipient. Opening it
/// changes nothing; the button and the mail program's one click ask core; the address is never
/// suppressed, and when core does not answer the page says so and nothing else is done.
#[sqlx::test(migrations = false)]
async fn a_stop_names_one_schedule(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let (tenant, schedule, person) = (stack.core.a, Uuid::now_v7(), Uuid::now_v7());
    let path = |user: Option<Uuid>| {
        let token = token::seal_stop(&stack.api.keys, tenant, schedule, user, ADDRESS).unwrap();
        format!("/alpha/notify/unsubscribe?t={token}")
    };
    let call = async |method: Method, path: &str, tenant: Uuid| {
        let response = stack.public(method, path, tenant);
        body(
            response
                .body("List-Unsubscribe=One-Click")
                .send()
                .await
                .unwrap(),
        )
        .await
    };
    for method in [Method::GET, Method::HEAD] {
        let (status, headers, text) = call(method.clone(), &path(Some(person)), tenant).await;
        assert_eq!(status, 200);
        assert_eq!(headers["cache-control"], "no-store");
        if method == Method::GET {
            assert!(text.contains("Only this report stops."), "{text}");
            assert!(text.contains("<form method=\"post\">"), "{text}");
        }
    }
    assert!(stack.core.stops.lock().unwrap().is_empty());

    stack.core.records_down.store(true, Ordering::SeqCst);
    let (status, headers, text) = call(Method::POST, &path(Some(person)), tenant).await;
    assert_eq!(
        (status.as_u16(), &headers["retry-after"]),
        (503, &"60".parse().unwrap())
    );
    assert!(!text.contains("has stopped"), "{text}");
    stack.core.records_down.store(false, Ordering::SeqCst);
    assert!(stack.core.stops.lock().unwrap().is_empty());

    for user in [Some(person), None] {
        let (status, _, text) = call(Method::POST, &path(user), tenant).await;
        assert_eq!(status, 200);
        assert!(text.contains("This report has stopped for you."), "{text}");
        assert!(!text.contains("<form"), "{text}");
    }
    assert_eq!(
        *stack.core.stops.lock().unwrap(),
        [
            json!({"tenantId": tenant, "scheduleId": schedule, "userId": person}),
            json!({"tenantId": tenant, "scheduleId": schedule, "address": ADDRESS}),
        ]
    );
    // A link of another workspace is no link here.
    let other = path(None).replace("/alpha/", "/beta/");
    let (status, ..) = call(Method::POST, &other, stack.core.b).await;
    assert_eq!(status, 400);
    assert_eq!(stack.core.stops.lock().unwrap().len(), 2);
    assert!(stack.core.upserts.lock().unwrap().is_empty());
    assert!(stack.core.suppressions.lock().unwrap().is_empty());
    stack.stop().await;
}
