//! The closed admission vocabulary for the native kn-files public-media routes (p6/15 B3).
//! Classification binds both the signed edge target and the native module call to the same operation.

use serde::{Deserialize, Serialize};

/// The sole native distribution that can receive media admission.
pub const MODULE: &str = "kn-files";
/// The root-tenant relative prefix of the native Files routes.
pub const PREFIX: &str = "/modules/kn-files";

/// The four exact operations whose edge Guest debit can be signed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GuestMediaAdmission {
    /// Reserve a new anonymous upload; spends a record attempt.
    Intake,
    /// Complete the matching pending upload; spends a call only.
    Completion,
    /// List published images for a single catalog parent.
    List,
    /// Stream one published passive image.
    Content,
}

impl GuestMediaAdmission {
    /// Classify the native distribution route key.
    pub fn for_key(key: &str) -> Option<Self> {
        Some(match key {
            "public-media-uploads" => Self::Intake,
            "public-media-completions" => Self::Completion,
            "public-media-list" => Self::List,
            "public-media-content" => Self::Content,
            _ => return None,
        })
    }

    /// Classify an exact module-relative request path and method.
    pub fn for_request(method: &str, path: &str) -> Option<Self> {
        [Self::Intake, Self::Completion, Self::List, Self::Content]
            .into_iter()
            .find(|operation| operation.matches(method, path))
    }

    /// The only admitted HTTP method for this operation.
    pub const fn method(self) -> &'static str {
        match self {
            Self::Intake | Self::Completion => "POST",
            Self::List | Self::Content => "GET",
        }
    }

    /// The exact derived route pattern below the module prefix.
    pub const fn pattern(self) -> &'static str {
        match self {
            Self::Intake => "/public-media-uploads",
            Self::Completion => "/public-media-uploads/*/completions",
            Self::List => "/public-media",
            Self::Content => "/public-media/*/content",
        }
    }

    /// Match an actual module-relative request path, excluding its query. The resource id is
    /// validated independently by kn-files. No wildcard may consume multiple path segments.
    pub fn matches(self, method: &str, path: &str) -> bool {
        if method != self.method() {
            return false;
        }
        match self.pattern().split_once('*') {
            None => path == self.pattern(),
            Some((prefix, suffix)) => path
                .strip_prefix(prefix)
                .and_then(|rest| rest.strip_suffix(suffix))
                .is_some_and(|id| !id.is_empty() && !id.contains('/') && !id.contains('\\')),
        }
    }

    /// Verify a root tenant target of the exact native route. The assertion independently
    /// binds the tenant UUID and the entire path/query to the forwarded request.
    pub fn edge_target<'a>(self, method: &str, target: &'a str) -> Option<&'a str> {
        let path = target.split_once('?').map_or(target, |(path, _)| path);
        let (slug, rest) = path.strip_prefix('/')?.split_once('/')?;
        if slug.is_empty() {
            return None;
        }
        let rest = rest.strip_prefix(PREFIX.trim_start_matches('/'))?;
        self.matches(method, rest).then_some(slug)
    }

    /// Require the public URL and native request to designate the same resource and query.
    pub fn native_target(self, method: &str, below: &str, slug: &str, public_url: &str) -> bool {
        let Some(rest) = below.strip_prefix("/routes") else {
            return false;
        };
        let Ok(url) = url::Url::parse(public_url) else {
            return false;
        };
        let path = rest.split_once('?').map_or(rest, |(path, _)| path);
        let query = rest.split_once('?').map(|(_, query)| query);
        self.matches(method, path)
            && matches!(url.scheme(), "http" | "https")
            && url.fragment().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == format!("/{slug}{PREFIX}{path}")
            && url.query() == query
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_matches_only_its_exact_route() {
        let op = GuestMediaAdmission::Completion;
        assert_eq!(
            op.edge_target("POST", "/acme/modules/kn-files/public-media-uploads/id/completions"),
            Some("acme")
        );
        for target in [
            "/acme/modules/other/public-media-uploads/id/completions",
            "/acme/modules/kn-files/public-media-uploads/id/extra/completions",
            "/acme/modules/kn-files/public-media-uploads//completions",
            "/acme/modules/kn-files/public-media-uploads/id/approvals",
        ] {
            assert_eq!(op.edge_target("POST", target), None);
        }
        assert_eq!(
            op.edge_target("GET", "/acme/modules/kn-files/public-media-uploads/id/completions"),
            None
        );
        assert!(op.native_target(
            "POST",
            "/routes/public-media-uploads/id/completions",
            "acme",
            "https://example.com/acme/modules/kn-files/public-media-uploads/id/completions"
        ));
        assert!(!op.native_target(
            "POST",
            "/routes/public-media-uploads/id/completions",
            "another",
            "https://example.com/acme/modules/kn-files/public-media-uploads/id/completions"
        ));
        assert!(!op.native_target(
            "POST",
            "/routes/public-media-uploads/id/completions",
            "acme",
            "https://example.com/acme/modules/kn-files/public-media-uploads/other/completions"
        ));
        assert!(serde_json::from_str::<GuestMediaAdmission>("\"publish\"").is_err());
    }
}
