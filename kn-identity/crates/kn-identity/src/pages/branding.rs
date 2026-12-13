//! Which org node brands a tenant page (kn-dev spec p9/08 R15, R16, C10, C11).
//!
//! [`branding_node`] is the one function that decides it, in R15's order: (a) the node of the
//! assignment the authorization picked (02 R11), once it has picked one; (b) the `kn_org_node` of
//! the authorization request, read from the original authorize URL its pending state keeps; (c) a
//! page's own `kn_org_node` query parameter, on a page outside an authorization (the claim,
//! forgot-password, magic-link and verify-email pages the mailed links open, R17); (d) the root.
//!
//! The hint is unsigned and changes only how a page looks (R16): the node is sent to core's
//! sign-in read as `orgNode` and nothing else reads it. It never picks or preselects an
//! assignment, never changes the methods offered or a credential check, and never reaches a
//! token, a grant, a code or the audit log. A value that is not a UUID is ignored (C10: never an
//! `externalKey` or a name), and a node that is not the tenant's is the root, silently (C11: core
//! answers it so).

use uuid::Uuid;

use crate::web::{pairs, single};

/// The authorization and page parameter.
pub const PARAMETER: &str = "kn_org_node";

/// What a page knows that may brand it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Branding<'a> {
    /// (a) The node of the assignment the authorization picked (the consent step, and the MFA
    /// step of a sign-in for a picked assignment, 02 R33).
    pub picked: Option<Uuid>,
    /// (b) The original `<path of I>/oauth2/authorize?…` of the authorization the page belongs
    /// to, as its pending state keeps it. `Some` marks a page of an authorization: (c) is then
    /// never read.
    pub authorize_url: Option<&'a str>,
    /// (c) The page's own query string, on a page outside an authorization.
    pub page_query: Option<&'a str>,
}

impl<'a> Branding<'a> {
    /// A page of an authorization request: its picked node, if any, and its authorize URL.
    pub fn request(authorize_url: &'a str, picked: Option<Uuid>) -> Self {
        Self {
            picked,
            authorize_url: Some(authorize_url),
            page_query: None,
        }
    }

    /// A page outside an authorization, with its own query string.
    pub fn page(query: Option<&'a str>) -> Self {
        Self {
            page_query: query,
            ..Self::default()
        }
    }
}

/// The `kn_org_node` of a query string: a UUID sent once, else nothing (C10).
pub fn hint(query: &str) -> Option<Uuid> {
    single(&pairs(query), PARAMETER)
        .ok()
        .flatten()
        .and_then(|value| Uuid::try_parse(value).ok())
}

/// The `kn_org_node` an authorize URL carries.
pub fn hint_of(authorize_url: &str) -> Option<Uuid> {
    authorize_url.split_once('?').and_then(|(_, query)| hint(query))
}

/// R15: the node that brands a page of `tenant`, `None` for the root. The root's id is the
/// tenant's (01 C2), so a node equal to it is the root.
pub fn branding_node(tenant: Uuid, branding: Branding<'_>) -> Option<Uuid> {
    let node = match (branding.picked, branding.authorize_url) {
        // (a)
        (Some(picked), _) => Some(picked),
        // (b): a page of an authorization never reads its own query.
        (None, Some(url)) => hint_of(url),
        // (c)
        (None, None) => branding.page_query.and_then(hint),
    };
    // (d)
    node.filter(|node| *node != tenant && !node.is_nil())
}

/// `path` with `kn_org_node=<node>` added to its query, unless the node is the root (`None`): the
/// form action of a page outside an authorization, so its post is branded as it was, and the
/// mailed links of R17. A fragment stays last.
pub fn with_node(path: &str, node: Option<Uuid>) -> String {
    let Some(node) = node else {
        return path.to_owned();
    };
    let (base, fragment) = match path.split_once('#') {
        Some((base, fragment)) => (base, Some(fragment)),
        None => (path, None),
    };
    let sep = if base.contains('?') { '&' } else { '?' };
    let mut out = format!("{base}{sep}{PARAMETER}={node}");
    if let Some(fragment) = fragment {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const TENANT: Uuid = Uuid::from_u128(1);
    const NODE: Uuid = Uuid::from_u128(2);
    const OTHER: Uuid = Uuid::from_u128(3);

    fn url(query: &str) -> String {
        format!("/acme/oauth2/authorize?client_id=c&{query}")
    }

    #[test]
    fn the_order_is_picked_request_page_root() {
        let hinted = url(&format!("kn_org_node={NODE}"));
        let page = format!("kn_org_node={OTHER}");
        // (a) over (b).
        assert_eq!(
            branding_node(TENANT, Branding::request(&hinted, Some(OTHER))),
            Some(OTHER)
        );
        // (b).
        assert_eq!(branding_node(TENANT, Branding::request(&hinted, None)), Some(NODE));
        // A page of an authorization never takes its own query.
        let bare = url("");
        let request = Branding {
            page_query: Some(&page),
            ..Branding::request(&bare, None)
        };
        assert_eq!(branding_node(TENANT, request), None);
        // (c).
        assert_eq!(branding_node(TENANT, Branding::page(Some(&page))), Some(OTHER));
        // (d).
        assert_eq!(branding_node(TENANT, Branding::page(None)), None);
        assert_eq!(branding_node(TENANT, Branding::default()), None);
    }

    /// C10: only a UUID, sent once; the root (the tenant's id) and the nil id are the root.
    #[test]
    fn only_a_uuid_other_than_the_root_counts() {
        for query in [
            "kn_org_node=acme",
            "kn_org_node=",
            "kn_org_node=%00",
            "kn_org_node=00000000-0000-0000-0000-00000000000g",
            &format!("kn_org_node={NODE}&kn_org_node={NODE}"),
            &format!("kn_org_node={TENANT}"),
            &format!("kn_org_node={}", Uuid::nil()),
        ] {
            assert_eq!(branding_node(TENANT, Branding::page(Some(query))), None, "{query}");
        }
        assert_eq!(
            branding_node(TENANT, Branding::page(Some(&format!("a=b&kn_org_node={NODE}")))),
            Some(NODE)
        );
    }

    #[test]
    fn with_node_keeps_the_fragment_last() {
        assert_eq!(with_node("/acme/claim#tok", None), "/acme/claim#tok");
        assert_eq!(
            with_node("https://id.example/acme/claim#tok", Some(NODE)),
            format!("https://id.example/acme/claim?kn_org_node={NODE}#tok")
        );
        assert_eq!(
            with_node("/acme/forgot-password?auth_request=x", Some(NODE)),
            format!("/acme/forgot-password?auth_request=x&kn_org_node={NODE}")
        );
    }
}
