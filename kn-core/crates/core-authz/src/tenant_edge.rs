//! Core-owned tenant route document generation (p2/14). Only config lifecycle calls this
//! pure generator; the edge never compiles grants or accepts caller-supplied Cedar.

use std::str::FromStr as _;

use cedar_policy::{
    Entities, Entity, EntityId, EntityTypeName, EntityUid, Policy, PolicyId, PolicySet, RestrictedExpression,
    ValidationMode, Validator,
};
use core_identity_data::me::MANAGE_TENANTS;
use serde::Serialize;
use serde_json::{Value, json};

use crate::compiler::{Input, Refused};
use crate::snapshot::MetadataVersion;

/// The internal tenant route document (kn-protocol tenant-edge-route-policies.v1).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyDocument {
    tenant_id: uuid::Uuid,
    generation: u64,
    input_hash: String,
    schema: String,
    policies: String,
    entities: Value,
    /// Present only on a tenant open to guests, so a tenant with no guests sends the document an
    /// edge of the previous contract accepts (spec p2/25 § 7: optional, the edge deploys first).
    #[serde(skip_serializing_if = "Option::is_none")]
    guest: Option<GuestEntry>,
    /// The tenant's served module routes (kn-dev spec p4/06 C8): the derived routes of its
    /// `active` installs, sorted by `id`, always present. The edge matches them under
    /// `/{slug}/modules/…`; one that predates the member loads it as empty.
    module_routes: Vec<Value>,
}

/// `guest` of the document: the grant fact only, a pure function of the compiler input. The budgets
/// are the edge's, per request (spec p2/25 → Budget).
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct GuestEntry {
    enabled: bool,
    profile_id: uuid::Uuid,
}

fn refused(error: impl std::fmt::Display) -> Refused {
    Refused(error.to_string().chars().take(1024).collect())
}

fn uid(kind: &str, id: impl ToString) -> Result<EntityUid, Refused> {
    Ok(EntityUid::from_type_name_and_id(
        EntityTypeName::from_str(kind).map_err(refused)?,
        EntityId::new(id.to_string()),
    ))
}

fn attr(left: Value, name: &str) -> Value {
    json!({".": {"left": left, "attr": name}})
}
fn and(left: Value, right: Value) -> Value {
    json!({"&&": {"left": left, "right": right}})
}
fn eq(left: Value, right: Value) -> Value {
    json!({"==": {"left": left, "right": right}})
}

impl PolicyDocument {
    /// Builds and strictly validates the same tenant/profile binding that the edge consumes.
    /// Record data and credentials never enter this document.
    pub(crate) fn compile(input: &Input, metadata: MetadataVersion) -> Result<Self, Refused> {
        // The protocol caps entity JSON at100000 entries, including Tenant/action entities.
        if input.profiles.len() > 99_998 {
            return Err(refused("tenant policy entity count exceeds contract"));
        }
        let principal = json!({"Var": "principal"});
        let resource = json!({"Var": "resource"});
        let profile = attr(principal.clone(), "profile");
        let permissions = attr(profile.clone(), "permissions");
        let permission = attr(resource.clone(), "permission");
        let route_permission = json!({"if-then-else": {
            "if": {"has": {"left": resource, "attr": "permission"}},
            "then": {"if-then-else": {
                "if": eq(permission.clone(), json!({"Value": MANAGE_TENANTS})),
                "then": attr(principal.clone(), "platformAdmin"),
                "else": {"contains": {"left": permissions.clone(), "right": permission}},
            }},
            "else": {"Value": true},
        }});
        let guards = and(
            json!({"has": {"left": principal.clone(), "attr": "tenant"}}),
            json!({"has": {"left": principal.clone(), "attr": "profile"}}),
        );
        let expected = json!({"Value": {"__entity": {"type": "Tenant", "id": input.tenant.to_string()}}});
        let binding = and(
            eq(attr(principal.clone(), "tenant"), expected),
            eq(attr(profile, "tenant"), attr(principal, "tenant")),
        );
        let admission = and(
            json!({"contains": {"left": permissions, "right": {"Value": "API_ACCESS"}}}),
            route_permission,
        );
        let policy = Policy::from_json(Some(PolicyId::new("tenant-admission")), json!({
            "effect": "permit", "principal": {"op": "All"},
            "action": {"op": "==", "entity": {"type": "Action", "id": "route"}},
            "resource": {"op": "All"}, "conditions": [{"kind": "when", "body": and(guards, and(binding, admission))}],
        })).map_err(refused)?;
        let mut policies = PolicySet::new();
        policies.add(policy).map_err(refused)?;
        let schema = kn_routes::policies::schema();
        let validation = Validator::new(schema.clone()).validate(&policies, ValidationMode::Strict);
        if !validation.validation_passed() {
            return Err(refused(
                validation
                    .validation_errors()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; "),
            ));
        }
        let tenant = uid("Tenant", input.tenant)?;
        let mut entities = vec![Entity::new_no_attrs(tenant.clone(), Default::default())];
        for (id, profile) in &input.profiles {
            entities.push(
                Entity::new(
                    uid("Profile", id)?,
                    [
                        (
                            "tenant".to_owned(),
                            RestrictedExpression::new_entity_uid(tenant.clone()),
                        ),
                        (
                            "permissions".to_owned(),
                            RestrictedExpression::new_set(
                                profile
                                    .permissions
                                    .iter()
                                    .cloned()
                                    .map(RestrictedExpression::new_string),
                            ),
                        ),
                    ]
                    .into_iter()
                    .collect(),
                    Default::default(),
                )
                .map_err(refused)?,
            );
        }
        let entities = Entities::from_entities(entities, Some(schema))
            .map_err(refused)?
            .to_json_value()
            .map_err(refused)?;
        let input_hash = metadata.input_hash.0.iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(Self {
            tenant_id: input.tenant.as_uuid(),
            generation: metadata.generation.value(),
            input_hash,
            schema: kn_routes::policies::SCHEMA_TEXT.to_owned(),
            policies: policies.to_string(),
            entities,
            guest: input
                .guest_profile
                .filter(|id| {
                    input.profiles.get(id).is_some_and(|profile| {
                        input.collections.iter().any(|collection| {
                            crate::compiler::guest_grants(profile, collection, crate::access::Action::Read)
                                || crate::compiler::guest_grants(profile, collection, crate::access::Action::Create)
                        })
                    })
                })
                .map(|profile_id| GuestEntry {
                    enabled: true,
                    profile_id,
                }),
            module_routes: input.module_routes.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    /// Answers the tenant document's one external `$ref`, kn-protocol `edge-route.v1`, from the
    /// vendored copy.
    struct EdgeRouteSchema;

    impl jsonschema::Retrieve for EdgeRouteSchema {
        fn retrieve(&self, uri: &jsonschema::Uri<String>) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
            if uri.path().as_str().ends_with("/edge-route.v1.schema.json") {
                Ok(serde_json::from_str(include_str!(
                    "../schemas/edge-route.v1.schema.json"
                ))?)
            } else {
                Err(format!("unknown schema {uri}").into())
            }
        }
    }

    use super::*;
    use crate::access::{CatalogEntry, CollectionAccess};
    use crate::compiler::{CollectionInput, Compiled, ProfileInput};
    use crate::snapshot::Generation;
    use cedar_policy::{Authorizer, Context, Decision, Request, Schema};
    use kn_db::TenantId;
    use std::collections::{BTreeMap, BTreeSet};
    use uuid::Uuid;

    fn input(permissions: &[&str]) -> (Input, Uuid) {
        let profile = Uuid::now_v7();
        (
            Input {
                tenant: TenantId::generate(),
                generation: Generation::new(7).unwrap(),
                profiles: BTreeMap::from([(
                    profile,
                    ProfileInput {
                        permissions: permissions.iter().map(|p| (*p).to_owned()).collect(),
                        objects: BTreeMap::new(),
                        field_grants: BTreeMap::new(),
                        hidden_fields: BTreeSet::new(),
                        read_only_fields: BTreeSet::new(),
                        user_collections: crate::access::Crud::default(),
                        direct_actions: std::collections::BTreeSet::new(),
                        read_only: std::collections::BTreeSet::new(),
                    },
                )]),
                catalog: ["API_ACCESS", "SYNTHETIC_ROUTE"]
                    .into_iter()
                    .map(|name| CatalogEntry {
                        name: name.into(),
                        platform_only: false,
                        data_actions: BTreeSet::new(),
                        copies: Vec::new(),
                    })
                    .collect(),
                collections: vec![CollectionInput {
                    id: Uuid::now_v7(),
                    access: CollectionAccess {
                        name: "items".into(),
                        system: false,
                        read_only: false,
                        read_permission: None,
                        write_permission: None,
                        create_permission: None,
                        writers: None,
                    },
                    owner: None,
                    config: false,
                    closed: false,
                }],
                fields: BTreeMap::new(),
                field_rows: Vec::new(),
                guest_profile: None,
                module_routes: Vec::new(),
            },
            profile,
        )
    }

    fn document(input: &Input) -> PolicyDocument {
        let compiled = Compiled::compile(input).unwrap();
        PolicyDocument::compile(input, compiled.metadata()).unwrap()
    }

    fn allows(
        doc: &PolicyDocument,
        tenant: TenantId,
        profile: Option<Uuid>,
        route_permission: &str,
        platform_admin: bool,
    ) -> bool {
        let (schema, _) = Schema::from_cedarschema_str(&doc.schema).unwrap();
        let policies = PolicySet::from_str(&doc.policies).unwrap();
        let mut attrs = [
            (
                "tenant".to_owned(),
                RestrictedExpression::new_entity_uid(uid("Tenant", tenant).unwrap()),
            ),
            // This intentionally stale bag must never authorize the tenant set.
            (
                "permissions".to_owned(),
                RestrictedExpression::new_set(
                    ["API_ACCESS", "SYNTHETIC_ROUTE", MANAGE_TENANTS]
                        .into_iter()
                        .map(|s| RestrictedExpression::new_string(s.to_owned())),
                ),
            ),
            (
                "userType".to_owned(),
                RestrictedExpression::new_string("INTERNAL".to_owned()),
            ),
            (
                "platformAdmin".to_owned(),
                RestrictedExpression::new_bool(platform_admin),
            ),
        ]
        .into_iter()
        .collect::<std::collections::HashMap<_, _>>();
        if let Some(profile) = profile {
            attrs.insert(
                "profile".to_owned(),
                RestrictedExpression::new_entity_uid(uid("Profile", profile).unwrap()),
            );
        }
        let user = uid("User", Uuid::now_v7()).unwrap();
        let route = uid("Route", "synthetic").unwrap();
        let entities = Entities::from_json_value(doc.entities.clone(), Some(&schema))
            .unwrap()
            .add_entities(
                [
                    Entity::new(user.clone(), attrs, Default::default()).unwrap(),
                    Entity::new(
                        route.clone(),
                        [
                            ("id".to_owned(), RestrictedExpression::new_string("synthetic".into())),
                            ("tags".to_owned(), RestrictedExpression::new_set([])),
                            (
                                "permission".to_owned(),
                                RestrictedExpression::new_string(route_permission.to_owned()),
                            ),
                        ]
                        .into_iter()
                        .collect(),
                        Default::default(),
                    )
                    .unwrap(),
                ],
                Some(&schema),
            )
            .unwrap();
        let request = Request::new(
            user,
            uid("Action", "route").unwrap(),
            route,
            Context::from_pairs([("amr".to_owned(), RestrictedExpression::new_string("oidc".into()))]).unwrap(),
            Some(&schema),
        )
        .unwrap();
        let response = Authorizer::new().is_authorized(&request, &policies, &entities);
        response.decision() == Decision::Allow && response.diagnostics().errors().next().is_none()
    }

    #[test]
    fn current_grants_override_cached_permission_names_and_bind_the_profile_tenant() {
        let (mut input, profile) = input(&["API_ACCESS", "SYNTHETIC_ROUTE"]);
        assert!(allows(
            &document(&input),
            input.tenant,
            Some(profile),
            "SYNTHETIC_ROUTE",
            false
        ));
        input
            .profiles
            .get_mut(&profile)
            .unwrap()
            .permissions
            .remove("SYNTHETIC_ROUTE");
        assert!(!allows(
            &document(&input),
            input.tenant,
            Some(profile),
            "SYNTHETIC_ROUTE",
            false
        ));
        input.profiles.get_mut(&profile).unwrap().permissions = BTreeSet::from(["SYNTHETIC_ROUTE".into()]);
        input.profiles.get_mut(&profile).unwrap().objects.insert(
            input.collections[0].id,
            crate::access::Crud {
                create: true,
                read: true,
                edit: true,
                delete: true,
            },
        );
        assert!(!allows(
            &document(&input),
            input.tenant,
            Some(profile),
            "SYNTHETIC_ROUTE",
            false
        ));
        input.profiles.get_mut(&profile).unwrap().permissions =
            BTreeSet::from(["API_ACCESS".into(), "SYNTHETIC_ROUTE".into()]);
        let doc = document(&input);
        assert!(!allows(&doc, input.tenant, None, "SYNTHETIC_ROUTE", false));
        assert!(!allows(
            &doc,
            input.tenant,
            Some(Uuid::now_v7()),
            "SYNTHETIC_ROUTE",
            false
        ));
        assert!(!allows(
            &doc,
            TenantId::generate(),
            Some(profile),
            "SYNTHETIC_ROUTE",
            false
        ));
    }

    #[test]
    fn generated_document_matches_contract_and_admin_remains_a_separate_authenticated_fact() {
        let (input, profile) = input(&["API_ACCESS"]);
        let doc = document(&input);
        let schema: Value =
            serde_json::from_str(include_str!("../schemas/tenant-edge-route-policies.v1.schema.json")).unwrap();
        let value = serde_json::to_value(&doc).unwrap();
        let validator = jsonschema::draft202012::options()
            .should_validate_formats(true)
            .with_retriever(EdgeRouteSchema)
            .build(&schema)
            .unwrap();
        let errors: Vec<_> = validator.iter_errors(&value).map(|error| error.to_string()).collect();
        assert!(errors.is_empty(), "{errors:?}");
        // Kn-dev spec p4/06 C8: `moduleRoutes` is always present, and each entry is an
        // `edge-route.v1` route.
        assert_eq!(value["moduleRoutes"], json!([]));
        let mut served = input.clone();
        served.module_routes = vec![json!({
            "id": "module.acc-billing.stripe-webhook", "owner": "module:acc-billing", "base": "root",
            "tenant": true, "path": "/modules/acc-billing/webhooks/stripe", "methods": ["POST"],
            "target": {"service": "kn-core"}, "auth": "public", "kind": "http",
            "timeouts": {"readMs": 35000}, "maxBodyBytes": 524288, "forwardCredentials": false,
            "cors": "edge", "responseHeaders": "module",
        })];
        let with_routes = serde_json::to_value(document(&served)).unwrap();
        let errors: Vec<_> = validator
            .iter_errors(&with_routes)
            .map(|error| error.to_string())
            .collect();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(with_routes["moduleRoutes"], json!(served.module_routes));
        assert_ne!(
            with_routes["inputHash"], value["inputHash"],
            "inputHash covers moduleRoutes"
        );
        let mut foreign = with_routes.clone();
        foreign["moduleRoutes"][0]["target"] = json!({"service": "acc-billing"});
        assert!(!validator.is_valid(&foreign), "a module route's entries are checked");
        let mut invalid = value.clone();
        invalid["tenantId"] = json!("not-a-uuid");
        assert!(!validator.is_valid(&invalid));
        invalid = value.clone();
        invalid["entities"][0]["uid"]["type"] = json!("");
        assert!(!validator.is_valid(&invalid), "entity uid local refs must be validated");
        assert_eq!(value["generation"], 7);
        assert_eq!(value["tenantId"], input.tenant.as_uuid().to_string());
        assert!(allows(&doc, input.tenant, Some(profile), MANAGE_TENANTS, true));
        assert!(!allows(&doc, input.tenant, Some(profile), MANAGE_TENANTS, false));
    }
}
