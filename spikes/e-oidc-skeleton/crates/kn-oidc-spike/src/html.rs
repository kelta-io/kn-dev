//! The two HTML pages: sign-in form and error page.
//!
//! Selectors the conformance suite's scripted browser uses: `#username`, `#password` and the
//! submit button `#submit`. Today's `login.html` has the first two and a `button.btn-primary`
//! with no id; the spike keeps that class and text ("Sign In") and adds the id.
//! The form posts `auth_request`, `username` and `password` to `/login`. Today's form posts a
//! hidden `authorize_url` instead of an opaque `auth_request` id.

use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::util::html_escape;

const STYLE: &str = "body{font-family:system-ui,sans-serif;max-width:24rem;margin:4rem auto;padding:0 1rem}\
label{display:block;margin-top:1rem}input{width:100%;padding:.5rem;box-sizing:border-box}\
button{margin-top:1.5rem;padding:.6rem 1.2rem}.error{color:#b00020}";

fn page(status: StatusCode, title: &str, body: &str) -> Response {
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{}</title><style>{STYLE}</style></head><body>{body}</body></html>",
        html_escape(title)
    );
    (
        status,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_FRAME_OPTIONS, "DENY"),
        ],
        html,
    )
        .into_response()
}

pub fn login(auth_request: &str, login_hint: Option<&str>, error: Option<&str>) -> Response {
    let error_html = error
        .map(|e| format!("<p class=\"error\" id=\"error\">{}</p>", html_escape(e)))
        .unwrap_or_default();
    let body = format!(
        "<h1>Sign in</h1>{error_html}\
         <form method=\"post\" action=\"/login\">\
         <input type=\"hidden\" name=\"auth_request\" value=\"{}\">\
         <label for=\"username\">Username</label>\
         <input type=\"text\" id=\"username\" name=\"username\" autocomplete=\"username\" value=\"{}\" required autofocus>\
         <label for=\"password\">Password</label>\
         <input type=\"password\" id=\"password\" name=\"password\" autocomplete=\"current-password\" required>\
         <button type=\"submit\" id=\"submit\" class=\"btn-primary\">Sign In</button>\
         </form>",
        html_escape(auth_request),
        html_escape(login_hint.unwrap_or("")),
    );
    let status = if error.is_some() {
        StatusCode::UNAUTHORIZED
    } else {
        StatusCode::OK
    };
    page(status, "Sign in", &body)
}

/// Shown instead of redirecting when the client or the redirect URI cannot be trusted.
pub fn error(status: StatusCode, message: &str) -> Response {
    let body = format!(
        "<h1>Sign-in error</h1><p id=\"error\">{}</p>",
        html_escape(message)
    );
    page(status, "Sign-in error", &body)
}
