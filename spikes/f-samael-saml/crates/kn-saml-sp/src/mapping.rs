//! Attribute mapping, mirroring today's `FederatedUserMapper.mapSamlUser` (plus groups).

use crate::config::ProviderConfig;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct MappedUser {
    pub email: Option<String>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub display_name: Option<String>,
    pub groups: Vec<String>,
    pub profile: Option<String>,
}

type Attr = (String, Option<String>, Vec<String>);
type Attrs = [Attr];

/// Today matches the attribute `Name` only; the spike also accepts `FriendlyName`.
/// Values of every attribute with that name are merged: IdPs send a multi-valued attribute
/// either as one `Attribute` with N values or as N `Attribute`s (Keycloak's group mapper
/// with `single=false`).
fn values(attrs: &Attrs, name: &str) -> Option<Vec<String>> {
    let by = |pick: &dyn Fn(&Attr) -> bool| -> Vec<String> {
        attrs.iter().filter(|a| pick(a)).flat_map(|(_, _, v)| v.iter().cloned()).collect()
    };
    let named = by(&|(n, _, _)| n == name);
    let found = if named.is_empty() { by(&|(_, f, _)| f.as_deref() == Some(name)) } else { named };
    (!found.is_empty()).then_some(found)
}

fn first(attrs: &Attrs, names: &[&str]) -> Option<String> {
    names
        .iter()
        .filter_map(|n| values(attrs, n))
        .flat_map(|v| v.into_iter())
        .find(|v| !v.trim().is_empty())
}

pub fn map_user(cfg: &ProviderConfig, name_id: &str, attrs: &Attrs) -> MappedUser {
    let configured = |c: &Option<String>| c.as_deref().and_then(|n| first(attrs, &[n]));
    let email = configured(&cfg.email_attribute)
        .or_else(|| {
            first(attrs, &[
                "email",
                "emailAddress",
                "mail",
                "urn:oid:0.9.2342.19200300.100.1.3",
                "http://schemas.xmlsoap.org/ws/2005/05/identity/claims/emailaddress",
            ])
        })
        .or_else(|| name_id.contains('@').then(|| name_id.to_string()));
    let first_name = configured(&cfg.first_name_attribute).or_else(|| {
        first(attrs, &[
            "firstName",
            "givenName",
            "urn:oid:2.5.4.42",
            "http://schemas.xmlsoap.org/ws/2005/05/identity/claims/givenname",
        ])
    });
    let last_name = configured(&cfg.last_name_attribute).or_else(|| {
        first(attrs, &[
            "lastName",
            "surname",
            "sn",
            "urn:oid:2.5.4.4",
            "http://schemas.xmlsoap.org/ws/2005/05/identity/claims/surname",
        ])
    });
    let display_name = first(attrs, &["displayName", "name", "cn"]).or_else(|| match (&first_name, &last_name) {
        (Some(f), Some(l)) => Some(format!("{f} {l}")),
        (Some(f), None) => Some(f.clone()),
        _ => email.clone(),
    });
    let groups = values(attrs, cfg.groups_attribute.as_deref().unwrap_or("groups")).unwrap_or_default();
    let profile = configured(&cfg.profile_attribute);
    MappedUser { email, first_name, last_name, display_name, groups, profile }
}
