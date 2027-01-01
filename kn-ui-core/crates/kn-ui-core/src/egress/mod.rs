//! Egress (kn-dev spec p2/46 R9, R44, R60; a security path): the one module that builds the
//! effects that leave the core for the network or another app, and the URL policy applied before
//! any of them. An `http` effect names only a workspace-relative `/api/…` or `/modules/…` path; an
//! `openExternal` URL is `http`, `https`, `mailto` or `tel`; a module redirect goes only to a host
//! its route declares; an `upload` goes over HTTPS to a listed origin; `navigate` names only a
//! route the manifest lists. A refused URL emits no effect.

use serde_json::{Map, Value};

use crate::io::{HttpCont, Io, Pending, PendingKind, TimerCont, UPLOAD_TIMEOUT_MS, effect_id};
use crate::json::{object, str_of};

pub(crate) mod frame;
#[cfg(test)]
mod tests;

// `openExternal` and a module redirect are emitted by the models of PR 2b (forms, the module
// route button, rich text links); their policy lands here first, tested on its own.

/// A request's parts.
pub(crate) struct Request {
    pub(crate) method: &'static str,
    pub(crate) path: String,
    pub(crate) query: Vec<(String, String)>,
    pub(crate) headers: Map<String, Value>,
    pub(crate) body: Option<Value>,
    pub(crate) timeout_ms: u64,
}

impl Request {
    pub(crate) fn get(
        path: impl Into<String>,
        query: Vec<(String, String)>,
        timeout_ms: u64,
    ) -> Self {
        Self {
            method: "GET",
            path: path.into(),
            query,
            headers: Map::new(),
            body: None,
            timeout_ms,
        }
    }

    pub(crate) fn post(path: impl Into<String>, body: Value, timeout_ms: u64) -> Self {
        Self {
            method: "POST",
            path: path.into(),
            query: Vec::new(),
            headers: Map::new(),
            body: Some(body),
            timeout_ms,
        }
    }
}

/// The largest file a `files.save` download reads (256 MiB), as the web's data table did.
pub(crate) const MAX_SAVE_BYTES: u64 = 268_435_456;

/// The headers a request may carry (R9): a closed set. `Idempotency-Key` is a module route's
/// create or completion (kn-dev spec p4/16 G1), a counter-derived UUID.
const HEADERS: [&str; 4] = ["If-Match", "Content-Type", "Accept", "Idempotency-Key"];

/// The headers of a presigned link an `upload` may send (`presigned-upload.v1`): never
/// `Content-Length` or a credential.
pub(crate) const UPLOAD_HEADERS: [&str; 3] =
    ["content-type", "x-amz-checksum-sha256", "if-none-match"];

/// A workspace file the host saves (`files.save` of `/api/…`, kn-dev spec p8/26 R26).
pub(crate) struct SaveRequest<'a> {
    /// `/api/{collection}/_export`, `/api/bulk-jobs/{id}/results` or
    /// `/api/report-files/{id}/content`.
    pub(crate) path: &'a str,
    pub(crate) query: &'a [(String, String)],
    /// The one media type asked for: [`save_type_allowed`].
    pub(crate) accept: &'a str,
    /// The file's name when the answer names none.
    pub(crate) name: &'a str,
}

/// Whether `path` is one of the three workspace files a `files.save` may fetch from `/api/`: a
/// collection's `_export` (`/api/<name>/_export`), a bulk job's results
/// (`/api/bulk-jobs/<id>/results`) or the caller's own report file
/// (`/api/report-files/<id>/content`, kn-dev spec p11/05 R27), each segment plain letters, digits,
/// `-` and `_`.
pub(crate) fn save_path_allowed(path: &str) -> bool {
    let plain = |segment: &str| {
        !segment.is_empty()
            && segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    if !request_path_allowed(path) {
        return false;
    }
    let segments: Vec<&str> = path.trim_start_matches("/api/").split('/').collect();
    match segments[..] {
        [name, "_export"] => plain(name),
        ["bulk-jobs", id, "results"] | ["report-files", id, "content"] => plain(id),
        _ => false,
    }
}

/// Whether a saved file of `path` may be asked for as `accept`: a report's file is a PDF, a workbook
/// or a CSV, any other a CSV or JSON.
fn save_type_allowed(path: &str, accept: &str) -> bool {
    if path.starts_with("/api/report-files/") {
        matches!(
            accept,
            "application/pdf"
                | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
                | "text/csv"
        )
    } else {
        matches!(accept, "text/csv" | "application/json")
    }
}

/// A query pair a saved file's request may carry: a list `filter[…]`, or one of the export's own
/// parameters, with no control character in its value.
fn save_query_allowed(name: &str, value: &str) -> bool {
    let named = name.starts_with("filter[") && name.ends_with(']') && name.len() <= 200
        || matches!(
            name,
            "sort" | "exportColumns" | "fileFormat" | "headerLabels" | "includeIds" | "addBom"
        );
    named && !name.chars().any(char::is_control) && !value.chars().any(char::is_control)
}

/// What a file handle looks like (`f<n>`).
fn file_handle(file: &str) -> bool {
    file.strip_prefix('f').is_some_and(|digits| {
        !digits.is_empty()
            && digits.len() <= 19
            && !digits.starts_with('0')
            && digits.bytes().all(|b| b.is_ascii_digit())
    })
}

/// Whether `path` is one the host may send: workspace-relative under `/api/` or `/modules/`, with
/// no scheme, authority, query, fragment, backslash, control character or dot segment. The host
/// adds `/{slug}` and its own origin; the core never names one.
pub(crate) fn request_path_allowed(path: &str) -> bool {
    (path.starts_with("/api/") || path.starts_with("/modules/"))
        && !path.starts_with("//")
        && !path.contains(['?', '#', '\\'])
        && !path.chars().any(|c| c.is_control() || c.is_whitespace())
        && path.split('/').all(|segment| {
            let decoded = segment.to_ascii_lowercase().replace("%2e", ".");
            decoded != "." && decoded != ".."
        })
        && !path.to_ascii_lowercase().contains("%2f")
        && !path.to_ascii_lowercase().contains("%5c")
}

/// Kn-dev spec p9/13 R14: a form field's `choicesFrom`, one named list of the workspace's own API:
/// `/api/` and one lowercase segment (`^/api/[a-z][a-z0-9-]*$`), so no module path, query, second
/// segment or encoding reaches a choices read, whatever the prop schema let through.
pub(crate) fn choices_path(path: &str) -> Option<&str> {
    let name = path.strip_prefix("/api/")?;
    let mut bytes = name.bytes();
    let first = bytes.next()?;
    (first.is_ascii_lowercase()
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && request_path_allowed(path))
    .then_some(path)
}

impl Io {
    /// One `http` effect and its guard `timer` (R13); `None` (and nothing emitted) for a request
    /// the policy refuses, which the caller answers as a failed read.
    pub(crate) fn http(&mut self, session: u64, request: Request, cont: HttpCont) -> Option<u64> {
        if !request_path_allowed(&request.path)
            || request
                .headers
                .keys()
                .any(|name| !HEADERS.contains(&name.as_str()))
        {
            return None;
        }
        if self.refuses(session, &request) {
            return Some(self.refuse(session, PendingKind::Http(cont)));
        }
        let id = self.next_effect();
        let mut effect = object([
            ("kind", Value::from("http")),
            ("id", Value::from(effect_id(id))),
            ("method", Value::from(request.method)),
            ("path", Value::from(request.path)),
            (
                "query",
                Value::Array(
                    request
                        .query
                        .into_iter()
                        .map(|(name, value)| Value::Array(vec![name.into(), value.into()]))
                        .collect(),
                ),
            ),
            ("headers", Value::Object(request.headers)),
            ("timeoutMs", Value::from(request.timeout_ms)),
        ]);
        if let (Some(body), Some(map)) = (request.body, effect.as_object_mut()) {
            map.insert("body".to_owned(), body);
        }
        self.effects.push(effect);
        self.timer(session, request.timeout_ms, TimerCont::Guard { http: id });
        self.pending.insert(
            id,
            Pending {
                session,
                kind: PendingKind::Http(cont),
            },
        );
        Some(id)
    }

    /// One `upload` effect and its guard `timer` (R9, R13, R44); `None` (nothing emitted) unless
    /// the URL is HTTPS on one of `origins` (`edge.connect-origins`), the headers are the link's
    /// closed set and `file` is a handle.
    pub(crate) fn upload(
        &mut self,
        session: u64,
        url: &str,
        headers: Map<String, Value>,
        file: &str,
        origins: &[&str],
        cont: HttpCont,
    ) -> Option<u64> {
        if !upload_allowed(url, origins)
            || !file_handle(file)
            || headers
                .iter()
                .any(|(name, value)| !UPLOAD_HEADERS.contains(&name.as_str()) || !value.is_string())
        {
            return None;
        }
        if self.refuses_upload(session) {
            return Some(self.refuse(session, PendingKind::Upload(cont)));
        }
        let id = self.next_effect();
        self.effects.push(object([
            ("kind", Value::from("upload")),
            ("id", Value::from(effect_id(id))),
            ("url", Value::from(url)),
            ("headers", Value::Object(headers)),
            ("file", Value::from(file)),
            ("timeoutMs", Value::from(UPLOAD_TIMEOUT_MS)),
        ]));
        self.timer(session, UPLOAD_TIMEOUT_MS, TimerCont::Guard { http: id });
        self.pending.insert(
            id,
            Pending {
                session,
                kind: PendingKind::Upload(cont),
            },
        );
        Some(id)
    }

    /// A `files.save` of a module route's file (kn-dev spec p4/16 G9) and its guard `timer`: the
    /// host `GET`s the workspace-relative `/modules/…` `path` through its client, at most
    /// [`MAX_SAVE_BYTES`], and saves the bytes on the user's device, named by the answer's
    /// `Content-Disposition`, else `name`. The bytes never enter the core: the host answers as a
    /// request, with the error document of a non-`2xx`. `None` (nothing emitted) for a path the
    /// policy refuses.
    pub(crate) fn download(
        &mut self,
        session: u64,
        path: &str,
        name: &str,
        cont: HttpCont,
    ) -> Option<u64> {
        if !path.starts_with("/modules/") || !request_path_allowed(path) {
            return None;
        }
        let id = self.next_effect();
        self.effects.push(object([
            ("kind", Value::from("files.save")),
            ("id", Value::from(effect_id(id))),
            ("path", Value::from(path)),
            ("name", Value::from(name)),
            ("maxBytes", Value::from(MAX_SAVE_BYTES)),
            ("timeoutMs", Value::from(UPLOAD_TIMEOUT_MS)),
        ]));
        self.timer(session, UPLOAD_TIMEOUT_MS, TimerCont::Guard { http: id });
        self.pending.insert(
            id,
            Pending {
                session,
                kind: PendingKind::Upload(cont),
            },
        );
        Some(id)
    }

    /// A `files.save` of one of the workspace's own files (kn-dev spec p8/26 R26): a list's
    /// `GET /api/{collection}/_export`, a bulk job's `GET /api/bulk-jobs/{id}/results` or a report
    /// file's content, by the `accept` it names, with the request's `query` pairs. The
    /// host `GET`s it through its client and saves the bytes on the device, no more than
    /// [`MAX_SAVE_BYTES`]; no byte enters the core. A read-only session never emits it, and a path,
    /// a query name or an `accept` outside [`save_path_allowed`], [`save_query_allowed`] and
    /// [`save_type_allowed`] is refused (`None`, nothing emitted).
    pub(crate) fn save(
        &mut self,
        session: u64,
        file: &SaveRequest<'_>,
        cont: HttpCont,
    ) -> Option<u64> {
        if self.read_only.contains(&session)
            || !save_path_allowed(file.path)
            || !save_type_allowed(file.path, file.accept)
            || !file
                .query
                .iter()
                .all(|(name, value)| save_query_allowed(name, value))
        {
            return None;
        }
        let id = self.next_effect();
        self.effects.push(object([
            ("kind", Value::from("files.save")),
            ("id", Value::from(effect_id(id))),
            ("path", Value::from(file.path)),
            (
                "query",
                Value::Array(
                    file.query
                        .iter()
                        .map(|(name, value)| {
                            Value::Array(vec![
                                Value::from(name.as_str()),
                                Value::from(value.as_str()),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("accept", Value::from(file.accept)),
            ("name", Value::from(file.name)),
            ("maxBytes", Value::from(MAX_SAVE_BYTES)),
            ("timeoutMs", Value::from(UPLOAD_TIMEOUT_MS)),
        ]));
        self.timer(session, UPLOAD_TIMEOUT_MS, TimerCont::Guard { http: id });
        self.pending.insert(
            id,
            Pending {
                session,
                kind: PendingKind::Upload(cont),
            },
        );
        Some(id)
    }

    /// A `navigate` effect to a route the manifest lists; false (nothing emitted) otherwise.
    pub(crate) fn navigate(
        &mut self,
        manifest: &Value,
        route: &str,
        params: Map<String, Value>,
        replace: bool,
    ) -> bool {
        if !route_listed(manifest, route) {
            return false;
        }
        self.effects.push(object([
            ("kind", Value::from("navigate")),
            ("route", Value::from(route)),
            ("params", Value::Object(params)),
            ("replace", Value::Bool(replace)),
        ]));
        true
    }

    /// A `routeQuery` effect (kn-dev spec p8/34 R2): the list's whole query for the address of the
    /// page session `session` is on. It names no destination: the host replaces the current
    /// history entry's query and nothing else.
    pub(crate) fn route_query(&mut self, session: u64, query: Map<String, Value>) {
        self.effects.push(object([
            ("kind", Value::from("routeQuery")),
            ("session", Value::from(format!("s{session}"))),
            ("query", Value::Object(query)),
        ]));
    }

    /// A `routeQuery` effect that names what it owns. A drawer's (kn-dev spec p8/28 R13): `query`
    /// holds `panel` and `panelValue` only (none: the drawer closed); `history` is `push` (open),
    /// `pop` (close) or `replace` (one drawer for another). A report page's (kn-dev spec p11/02
    /// R34): `query` holds every `p.<key>` parameter; `history` is `parameters` (one new entry).
    /// The host changes those parameters and keeps the rest.
    pub(crate) fn route_query_history(
        &mut self,
        session: u64,
        query: Map<String, Value>,
        history: &str,
    ) {
        self.effects.push(object([
            ("kind", Value::from("routeQuery")),
            ("session", Value::from(format!("s{session}"))),
            ("query", Value::Object(query)),
            ("history", Value::from(history)),
        ]));
    }

    /// A `report.build` effect (kn-dev spec p11/07 R12): a report no one has saved yet, for the
    /// host's report builder, and what of the list it does not hold. It names no destination.
    pub(crate) fn report_build(&mut self, definition: Value, left_out: Vec<String>) {
        self.effects.push(object([
            ("kind", Value::from("report.build")),
            ("definition", definition),
            ("leftOut", Value::from(left_out)),
        ]));
    }

    /// An `openExternal` effect for a URL that passes [`external_url`]; false otherwise.
    pub(crate) fn open_external(&mut self, url: &str, new_tab: bool) -> bool {
        let Some(url) = external_url(url) else {
            return false;
        };
        self.effects.push(object([
            ("kind", Value::from("openExternal")),
            ("url", Value::from(url)),
            ("newTab", Value::Bool(new_tab)),
            ("replace", Value::Bool(!new_tab)),
        ]));
        true
    }
}

/// Whether the manifest lists `route` (its `routes`: route names, or objects with a `name`).
pub(crate) fn route_listed(manifest: &Value, route: &str) -> bool {
    manifest
        .get("routes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|entry| entry.as_str().or_else(|| str_of(entry, "name")) == Some(route))
}

#[cfg_attr(not(test), allow(dead_code))]
/// The parts of an absolute URL this policy reads; `None` for anything it does not parse.
struct Absolute<'a> {
    scheme: String,
    /// The authority (`//…` up to the path), absent for `mailto:` and `tel:`.
    authority: Option<&'a str>,
}

#[cfg_attr(not(test), allow(dead_code))]
fn absolute(url: &str) -> Option<Absolute<'_>> {
    if url.is_empty()
        || url.len() > 2048
        || url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return None;
    }
    let colon = url.find(':')?;
    let scheme = &url[..colon];
    let mut chars = scheme.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        || !chars.all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    {
        return None;
    }
    let rest = &url[colon + 1..];
    let authority = rest
        .strip_prefix("//")
        .map(|after| after.split(['/', '?', '#']).next().unwrap_or_default());
    Some(Absolute {
        scheme: scheme.to_ascii_lowercase(),
        authority,
    })
}

#[cfg_attr(not(test), allow(dead_code))]
/// The URL `openExternal` may open (ops/ui-portability R23): `http` or `https` with a host and no
/// userinfo, or `mailto:` / `tel:` with something after the colon. Every other scheme
/// (`javascript:`, `data:`, `file:`, `blob:`, an app's own) is refused.
pub(crate) fn external_url(url: &str) -> Option<&str> {
    let parsed = absolute(url)?;
    let ok = match parsed.scheme.as_str() {
        "http" | "https" => parsed
            .authority
            .is_some_and(|authority| !authority.is_empty() && !authority.contains('@')),
        "mailto" | "tel" => parsed.authority.is_none() && url.len() > parsed.scheme.len() + 1,
        _ => false,
    };
    ok.then_some(url)
}

/// A module route's redirect answer (kn-dev spec p4/12 C19, C20): an absolute `https` URL with no
/// userinfo and no explicit port whose host is one the route's `redirect` answer declares.
pub(crate) fn redirect_target<'u>(url: &'u str, route: &Value) -> Option<&'u str> {
    let answer = route.get("answer")?;
    if str_of(answer, "kind") != Some("redirect") {
        return None;
    }
    let parsed = absolute(url)?;
    let authority = parsed.authority?;
    if parsed.scheme != "https" || authority.contains(['@', ':']) || authority.is_empty() {
        return None;
    }
    let host = authority.to_ascii_lowercase();
    answer
        .get("hosts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .any(|listed| listed.eq_ignore_ascii_case(&host))
        .then_some(url)
}

/// The URL an image may load from (kn-dev spec p2/45 R20, R24): `https` with a host, no userinfo,
/// at most 2048 characters. A `kn.image` URL, a download link's and a map tile's pass here before
/// a renderer is given them, so an `http:` (or any other) URL never reaches an `img`; the shell's
/// CSP (`img-src`, `edge.image-origins`) still decides which hosts load.
pub(crate) fn image_url(url: &str) -> Option<&str> {
    let parsed = absolute(url)?;
    let authority = parsed.authority?;
    (parsed.scheme == "https" && !authority.is_empty() && !authority.contains('@')).then_some(url)
}

/// Whether an `upload` may go to `url` (kn-dev spec p2/45 R4): HTTPS, no userinfo, and its origin
/// (`https://host[:port]`) one of `edge.connect-origins`.
pub(crate) fn upload_allowed(url: &str, origins: &[&str]) -> bool {
    let Some(parsed) = absolute(url) else {
        return false;
    };
    let Some(authority) = parsed.authority else {
        return false;
    };
    if parsed.scheme != "https" || authority.is_empty() || authority.contains('@') {
        return false;
    }
    let origin = format!("https://{}", authority.to_ascii_lowercase());
    let origin = origin.strip_suffix(":443").unwrap_or(&origin);
    origins
        .iter()
        .any(|listed| listed.trim_end_matches('/').eq_ignore_ascii_case(origin))
}
