//! The `credentials` contributor (kn-dev spec p4/04 C22, C23, C25): a package may ship
//! `credential-types` rows of its own, a manifest `credentials[]` entry names a credential by its
//! `name` and a type of the tenant's catalog or the package, and a credential's secret is bound to
//! the hosts the admin consented to. The apply writes nothing: the rows are the package's, and the
//! consent record holds the `credentials` and `egress` the read capability checks
//! (`modules.credential`, C24).
//!
//! [`host_bindings`] is the one rule for "which properties of a type bind its secret to a host";
//! the plan's `CREDENTIAL_UNBOUND` warning and the read's destination check ([`bound_to`]) both
//! use it.

use std::collections::BTreeMap;

use core_metadata::graph::NodeId;
use core_vault::seal::Normalization;
use core_vault::types::BINDING;
use serde_json::{Map, Value, json};

use super::Planned;
use crate::installs::Finding;
use crate::plan::Items;

/// The config type of a credential type's row.
pub const CREDENTIAL_TYPES: &str = "credential-types";

/// A binding property whose value names a host: its name, and `Hostname` or `Uri`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostBinding {
    /// The property's name in a credential's `properties`.
    pub name: String,
    /// How its value names the host: [`Normalization::Hostname`] or [`Normalization::Uri`].
    pub form: Normalization,
}

/// The host-valued binding properties of the `credential-types` row `kind` (C25): each
/// `propertiesSchema.properties` entry with `x-kn-secret-binding: true` whose `format` is `uri` or
/// `hostname`, by name. Empty when the type binds its secret to no host.
pub fn host_bindings(kind: &Map<String, Value>) -> Vec<HostBinding> {
    kind.get("propertiesSchema")
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, member)| member.get(BINDING) == Some(&Value::Bool(true)))
        .filter_map(|(name, member)| {
            let form = Normalization::of_format(member.get("format").and_then(Value::as_str));
            matches!(form, Normalization::Hostname | Normalization::Uri).then(|| HostBinding {
                name: name.clone(),
                form,
            })
        })
        .collect()
}

/// A host name as the comparison reads it: lowercased, one trailing dot dropped.
fn host_name(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    lower.strip_suffix('.').map(str::to_owned).unwrap_or(lower)
}

/// The host of a binding value, and the port a URL names explicitly.
fn destination(form: Normalization, value: &str) -> Option<(String, Option<u16>)> {
    match form {
        Normalization::Hostname => {
            let host = host_name(value);
            (!host.is_empty() && !host.contains([':', '/', '@'])).then_some((host, None))
        }
        Normalization::Uri => {
            let url = url::Url::parse(value).ok()?;
            Some((host_name(url.host_str()?), url.port()))
        }
        Normalization::Exact => None,
    }
}

/// The `host` and port of a consent's egress entry (`host:port`).
fn entry(text: &str) -> Option<(String, u16)> {
    let (host, port) = text.rsplit_once(':')?;
    Some((host_name(host), port.parse().ok()?))
}

/// Why a credential is not bound to a consented host, for the log: never a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotBound(pub &'static str);

/// The destination check of a credential read (C25): for each host-valued binding property of
/// the credential's type `kind`, the host of its value in `properties` is the host of one of
/// `egress` (the consent's `host:port` entries); a URL that names a port needs that exact
/// `host:port`. A type with no such property has no check. A host-valued binding property with
/// no value, or one that does not name a host, is refused: the secret would be bound to nothing.
///
/// # Errors
/// [`NotBound`], with the reason.
pub fn bound_to(kind: &Map<String, Value>, properties: &Value, egress: &[String]) -> Result<(), NotBound> {
    let consented: Vec<(String, u16)> = egress.iter().filter_map(|text| entry(text)).collect();
    for binding in host_bindings(kind) {
        let Some(value) = properties.get(&binding.name).and_then(Value::as_str) else {
            return Err(NotBound("a host-valued binding property has no value"));
        };
        let Some((host, port)) = destination(binding.form, value) else {
            return Err(NotBound("a host-valued binding property names no host"));
        };
        let listed = consented
            .iter()
            .any(|(to, at)| *to == host && port.is_none_or(|port| port == *at));
        if !listed {
            return Err(NotBound("the credential's host is not a consented egress host"));
        }
    }
    Ok(())
}

/// The regex backtrack limit of a packaged type's patterns.
const BACKTRACK: usize = core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;

fn row_finding(detail: String, items: &Items, node: &NodeId, member: &str) -> Finding {
    let mut meta = Map::new();
    meta.insert("type".to_owned(), json!(node.kind));
    meta.insert("key".to_owned(), json!(node.key));
    meta.insert(
        "file".to_owned(),
        json!(items.files.get(node).cloned().unwrap_or_default()),
    );
    meta.insert("member".to_owned(), json!(member));
    Finding::new("MODULE_CREDENTIAL_TYPE_INVALID", detail).with_meta(Value::Object(meta))
}

/// The plan of a version's credential types and credentials (C22, C23, C25). Each packaged
/// `credential-types` row is the module's (`owner`), a tenant type (`scopes`), keyed under the
/// module's id, has no test and keeps the entry contract (kn-protocol
/// `credential-type-schema.v1`: `meta.pointer` names the member at fault, a `format` outside
/// `uri` and `hostname` among them, so the catalog never stores a type it cannot read); each manifest `credentials[]` entry's `type` is a row of
/// `tenant_types` (the tenant catalog's `credential-types` rows, by key) or of the package; and an
/// entry whose type binds its secret to no host gets the warning `CREDENTIAL_UNBOUND`.
pub fn plan(
    module_id: &str,
    manifest: &Value,
    items: &Items,
    tenant_types: &BTreeMap<String, Map<String, Value>>,
) -> Planned {
    let mut out = Planned::default();
    let owner = format!("module:{module_id}");
    let prefix = format!("{module_id}-");
    for (node, row) in items.items.iter().filter(|(node, _)| node.kind == CREDENTIAL_TYPES) {
        let mut invalid = |member: &str, detail: String| {
            out.blockers.push(row_finding(detail, items, node, member));
        };
        if !node.key.starts_with(&prefix) {
            invalid(
                "key",
                format!("Credential type {} does not start with {prefix}", node.key),
            );
        }
        if row.get("owner").and_then(Value::as_str) != Some(owner.as_str()) {
            invalid("owner", format!("Credential type {} is not owned by {owner}", node.key));
        }
        if row.get("scopes") != Some(&json!(["tenant"])) {
            invalid(
                "scopes",
                format!("Credential type {} has the scope tenant only", node.key),
            );
        }
        if !matches!(row.get("testable"), None | Some(Value::Null | Value::Bool(false))) {
            invalid(
                "testable",
                format!("Credential type {} of a module has no test", node.key),
            );
        }
        for problem in core_vault::types::entry_findings(row, BACKTRACK) {
            let member = problem
                .pointer
                .trim_start_matches('/')
                .split('/')
                .next()
                .unwrap_or_default()
                .to_owned();
            let mut finding = row_finding(
                format!("Credential type {}: {}", node.key, problem.detail),
                items,
                node,
                &member,
            );
            if let Some(Value::Object(meta)) = finding.meta.as_mut() {
                meta.insert("pointer".to_owned(), json!(problem.pointer));
            }
            out.blockers.push(finding);
        }
    }
    let declared = manifest.get("credentials").and_then(Value::as_array);
    for (n, entry) in declared.into_iter().flatten().enumerate() {
        let key = entry.get("key").and_then(Value::as_str).unwrap_or_default();
        let kind = entry.get("type").and_then(Value::as_str).unwrap_or_default();
        // The package's row is the one the tenant holds once this plan is applied.
        let resolved = items
            .items
            .get(&NodeId::new(CREDENTIAL_TYPES, kind))
            .or_else(|| tenant_types.get(kind));
        match resolved {
            None => out.blockers.push(Finding::at(
                "CREDENTIAL_TYPE_UNKNOWN",
                format!("Credential type {kind} does not exist"),
                &format!("/credentials/{n}/type"),
            )),
            Some(row) if host_bindings(row).is_empty() => out.warnings.push(Finding::at(
                "CREDENTIAL_UNBOUND",
                format!("Credential {key} is not bound to a destination"),
                &format!("/credentials/{n}"),
            )),
            Some(_) => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn items(rows: &[Value]) -> Items {
        let mut items = Items::default();
        for row in rows {
            let node = NodeId::new(CREDENTIAL_TYPES, row["key"].as_str().unwrap());
            items
                .files
                .insert(node.clone(), "records/credential-types.json".to_owned());
            items.items.insert(node, row.as_object().cloned().unwrap());
        }
        items
    }

    fn api_key(key: &str) -> Value {
        json!({
            "key": key, "displayName": "API key", "owner": "module:acc-example", "scopes": ["tenant"],
            "propertiesSchema": {"type": "object", "additionalProperties": false, "properties": {
                "baseUrl": {"type": "string", "format": "uri", "x-kn-secret-binding": true},
                "account": {"type": "string", "x-kn-secret-binding": true},
                "region": {"type": "string", "format": "hostname"}}},
            "secretSchema": {"type": "object", "additionalProperties": false, "properties": {
                "apiKey": {"type": "string", "writeOnly": true}}},
            "testable": false
        })
    }

    fn unbound(key: &str) -> Value {
        let mut row = api_key(key);
        row["propertiesSchema"]["properties"]
            .as_object_mut()
            .unwrap()
            .remove("baseUrl");
        row
    }

    fn tenant(rows: &[Value]) -> BTreeMap<String, Map<String, Value>> {
        rows.iter()
            .map(|row| {
                (
                    row["key"].as_str().unwrap().to_owned(),
                    row.as_object().cloned().unwrap(),
                )
            })
            .collect()
    }

    fn blockers(planned: &Planned) -> Vec<(&'static str, String)> {
        planned
            .blockers
            .iter()
            .map(|f| {
                let meta = f.meta.clone().unwrap_or(Value::Null);
                let at = f
                    .pointer
                    .clone()
                    .or_else(|| meta.get("member").and_then(Value::as_str).map(str::to_owned));
                (f.code, at.unwrap_or_default())
            })
            .collect()
    }

    fn warnings(planned: &Planned) -> Vec<(&'static str, String)> {
        planned
            .warnings
            .iter()
            .map(|f| (f.code, f.pointer.clone().unwrap_or_default()))
            .collect()
    }

    #[test]
    fn a_packaged_type_and_its_credential_plan_clean() {
        let manifest = json!({"credentials": [{"key": "stripe", "type": "acc-example-api-key"}]});
        let planned = plan(
            "acc-example",
            &manifest,
            &items(&[api_key("acc-example-api-key")]),
            &BTreeMap::new(),
        );
        assert_eq!(planned, Planned::default());
        // No manifest list and no packaged row is clean too.
        assert_eq!(
            plan("acc-example", &json!({}), &Items::default(), &BTreeMap::new()),
            Planned::default()
        );
    }

    /// C22.
    #[test]
    fn a_packaged_type_is_the_modules_own_tenant_type_without_a_test() {
        let mut bad = api_key("other-api-key");
        bad["owner"] = json!("core");
        bad["scopes"] = json!(["tenant", "platform"]);
        bad["testable"] = json!(true);
        let planned = plan("acc-example", &json!({}), &items(&[bad]), &BTreeMap::new());
        assert_eq!(
            blockers(&planned),
            [
                ("MODULE_CREDENTIAL_TYPE_INVALID", "key".to_owned()),
                ("MODULE_CREDENTIAL_TYPE_INVALID", "owner".to_owned()),
                ("MODULE_CREDENTIAL_TYPE_INVALID", "scopes".to_owned()),
                ("MODULE_CREDENTIAL_TYPE_INVALID", "testable".to_owned()),
            ]
        );
        assert_eq!(
            planned.blockers[0].meta,
            Some(json!({
                "type": "credential-types", "key": "other-api-key",
                "file": "records/credential-types.json", "member": "key"
            }))
        );
        // Another module's owner and a key that only starts with the id, not `<id>-`.
        let mut foreign = api_key("acc-examples-key");
        foreign["owner"] = json!("module:acc-examples");
        let planned = plan("acc-example", &json!({}), &items(&[foreign]), &BTreeMap::new());
        assert_eq!(
            blockers(&planned),
            [
                ("MODULE_CREDENTIAL_TYPE_INVALID", "key".to_owned()),
                ("MODULE_CREDENTIAL_TYPE_INVALID", "owner".to_owned()),
            ]
        );
        // `testable` absent is no test.
        let mut absent = api_key("acc-example-api-key");
        absent.as_object_mut().unwrap().remove("testable");
        let planned = plan("acc-example", &json!({}), &items(&[absent]), &BTreeMap::new());
        assert_eq!(planned.blockers, []);
    }

    /// C22: a packaged type outside the entry contract (a `format` the vault does not support)
    /// is refused at the plan, at the member's pointer, naming the format.
    #[test]
    fn a_packaged_type_with_an_unsupported_format_is_refused() {
        let mut bad = api_key("acc-example-api-key");
        bad["propertiesSchema"]["properties"]["region"]["format"] = json!("date-time");
        let planned = plan("acc-example", &json!({}), &items(&[bad]), &BTreeMap::new());
        assert_eq!(
            blockers(&planned),
            [("MODULE_CREDENTIAL_TYPE_INVALID", "propertiesSchema".to_owned())]
        );
        let meta = planned.blockers[0].meta.clone().unwrap();
        assert_eq!(meta["pointer"], json!("/propertiesSchema/properties/region/format"));
        assert!(
            planned.blockers[0].detail.contains("\"date-time\" is not supported"),
            "{planned:?}"
        );
    }

    /// C23.
    #[test]
    fn a_credential_names_a_type_of_the_tenant_or_the_package() {
        let manifest = json!({"credentials": [
            {"key": "stripe", "type": "acc-example-api-key"},
            {"key": "repo", "type": "tenant-token"},
            {"key": "ghost", "type": "nowhere"},
        ]});
        let planned = plan(
            "acc-example",
            &manifest,
            &items(&[api_key("acc-example-api-key")]),
            &tenant(&[api_key("tenant-token")]),
        );
        assert_eq!(
            blockers(&planned),
            [("CREDENTIAL_TYPE_UNKNOWN", "/credentials/2/type".to_owned())]
        );
        assert_eq!(planned.warnings, []);
    }

    /// C25.
    #[test]
    fn a_type_without_a_host_binding_warns() {
        let manifest = json!({"credentials": [
            {"key": "stripe", "type": "acc-example-api-key"},
            {"key": "signing", "type": "acc-example-opaque"},
            {"key": "legacy", "type": "tenant-opaque"},
        ]});
        let planned = plan(
            "acc-example",
            &manifest,
            &items(&[api_key("acc-example-api-key"), unbound("acc-example-opaque")]),
            &tenant(&[unbound("tenant-opaque")]),
        );
        assert_eq!(planned.blockers, []);
        assert_eq!(
            warnings(&planned),
            [
                ("CREDENTIAL_UNBOUND", "/credentials/1".to_owned()),
                ("CREDENTIAL_UNBOUND", "/credentials/2".to_owned()),
            ]
        );
    }

    #[test]
    fn host_bindings_are_the_bound_uri_and_hostname_properties() {
        let row = api_key("acc-example-api-key");
        // `account` is bound but names no host; `region` names a host but is not bound.
        assert_eq!(
            host_bindings(row.as_object().unwrap()),
            [HostBinding {
                name: "baseUrl".to_owned(),
                form: Normalization::Uri
            }]
        );
        let smtp = json!({"propertiesSchema": {"properties": {
            "host": {"type": "string", "format": "hostname", "x-kn-secret-binding": true},
            "flag": {"type": "string", "format": "uri", "x-kn-secret-binding": "true"}}}});
        assert_eq!(
            host_bindings(smtp.as_object().unwrap()),
            [HostBinding {
                name: "host".to_owned(),
                form: Normalization::Hostname
            }]
        );
        assert_eq!(host_bindings(&Map::new()), []);
    }

    #[test]
    fn a_bound_host_is_a_consented_one() {
        let row = api_key("acc-example-api-key");
        let kind = row.as_object().unwrap();
        let egress = ["module.example.test:8443".to_owned(), "api.example.test:443".to_owned()];
        let check = |url: &str| bound_to(kind, &json!({"baseUrl": url, "account": "a"}), &egress);
        // The host alone when the URL names no port, whatever the entry's port.
        assert_eq!(check("https://api.example.test/v1"), Ok(()));
        assert_eq!(check("https://API.example.test."), Ok(()));
        assert_eq!(check("https://module.example.test/"), Ok(()));
        // An explicit port is that exact `host:port`.
        assert_eq!(check("https://module.example.test:8443/x"), Ok(()));
        assert!(check("https://module.example.test:9443/x").is_err());
        assert!(check("https://api.example.test:8443").is_err());
        // Another host, a suffix or a prefix of a consented one, a user-info trick.
        assert!(check("https://other.example.test").is_err());
        assert!(check("https://evil-api.example.test").is_err());
        assert!(check("https://api.example.test.evil.test").is_err());
        assert!(check("https://api.example.test@evil.test/").is_err());
        // No value, a value that is not a URL, a value that is not a string.
        assert!(check("not a url").is_err());
        assert!(bound_to(kind, &json!({"account": "a"}), &egress).is_err());
        assert!(bound_to(kind, &json!({"baseUrl": 7}), &egress).is_err());
        // No consented host at all.
        assert!(bound_to(kind, &json!({"baseUrl": "https://api.example.test"}), &[]).is_err());
    }

    #[test]
    fn a_hostname_binding_and_an_unbound_type() {
        let smtp = json!({"propertiesSchema": {"properties": {
            "host": {"type": "string", "format": "hostname", "x-kn-secret-binding": true}}}});
        let kind = smtp.as_object().unwrap();
        let egress = ["smtp.example.test:587".to_owned()];
        assert_eq!(bound_to(kind, &json!({"host": "SMTP.example.test."}), &egress), Ok(()));
        assert!(bound_to(kind, &json!({"host": "mail.example.test"}), &egress).is_err());
        assert!(bound_to(kind, &json!({"host": "smtp.example.test:587"}), &egress).is_err());
        assert!(bound_to(kind, &json!({"host": ""}), &egress).is_err());
        // A type with no host-valued binding property has no check.
        let row = unbound("acc-example-opaque");
        assert_eq!(
            bound_to(row.as_object().unwrap(), &json!({"account": "a"}), &[]),
            Ok(())
        );
    }
}
