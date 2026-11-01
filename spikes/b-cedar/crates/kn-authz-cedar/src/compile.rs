//! The policy compiler: one tenant's authorization inputs → a Cedar schema + policy set.
//!
//! Inputs are what `CerbosPolicySyncService.syncTenant` loads (profiles with system / object /
//! field permissions, active collections, custom rules) plus the collection metadata the Cedar
//! schema needs (field types, owner field and owner scope). Record shares are runtime data:
//! the schema gives every record type share attributes the host fills per record.
//!
//! Shape (one tenant):
//! - `User in [Profile]` — the derived role `profile_<id>` becomes entity membership; the
//!   tenant guard stays a `principal.tenantId == "<t>"` condition, as in the Cerbos policies.
//! - one Cedar action per (Cerbos resource kind, action): `record:read`, `collection:edit`,
//!   `field:unmask`, `feature:API_ACCESS`.
//! - one record entity type per active collection (`Rec_<name>`), typed attributes from the
//!   field metadata, plus `AnyRecord` for a collection name that is not an active collection.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::str::FromStr;

use cedar_policy::{Policy, PolicyId, PolicySet, Schema, ValidationMode, Validator};
use serde::Serialize;
use serde_json::{Value, json};

use crate::cel_derive;
use crate::cel_fallback::CelHost;
use crate::cel_translate::{self, Env, FieldTy, Translator, cedar_str};
use crate::model::{CRUD, Fixture, OwnerScope};

pub const SHARE_READ_USERS: &str = "shareReadUsers";
pub const SHARE_READ_GROUPS: &str = "shareReadGroups";
pub const SHARE_EDIT_USERS: &str = "shareEditUsers";
pub const SHARE_EDIT_GROUPS: &str = "shareEditGroups";
const RESERVED_ATTRS: [&str; 7] =
    ["$id", "collectionId", "tenantId", SHARE_READ_USERS, SHARE_READ_GROUPS, SHARE_EDIT_USERS, SHARE_EDIT_GROUPS];

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// evaluate every custom-rule condition with the `cel` crate instead of translating it
    pub force_cel_fallback: bool,
}

#[derive(Debug, Clone)]
pub struct RecType {
    pub collection: String,
    pub type_name: String,
    pub fields: BTreeMap<String, FieldTy>,
    pub owner_field: Option<String>,
    pub owner_scope: OwnerScope,
    pub owner_scope_reads: bool,
}

#[derive(Clone)]
pub struct FallbackRule {
    pub id: String,
    pub profile_id: String,
    pub type_name: String,
    /// `None` = `*`
    pub actions: Option<Vec<String>>,
    pub cel: String,
    pub program: std::sync::Arc<cel::Program>,
}

/// What the request host needs: the entity type per collection name and the declared actions.
#[derive(Clone)]
pub struct Host {
    pub tenant: String,
    pub types: BTreeMap<String, RecType>,
    pub feature_actions: BTreeSet<String>,
    pub fallback: Vec<FallbackRule>,
    /// the record policy's `constants.local` (custom-rule CEL may read `C.*`)
    pub constants: Value,
    pub cel: CelHost,
}

#[derive(Debug, Clone, Serialize)]
pub struct RuleReport {
    pub id: String,
    pub profile_id: String,
    pub collection_ref: String,
    pub action: String,
    pub effect_in: String,
    /// permit | forbid | skipped
    pub effect_out: String,
    pub cel: Option<String>,
    /// translated | cel-fallback | no-condition | invalid | disabled | unknown-effect
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cedar: Option<String>,
    pub constructs: Vec<String>,
    /// differs from the reference generator on purpose (see `RESULT.md`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deviation: Option<String>,
}

pub struct Compiled {
    pub tenant: String,
    pub schema_src: String,
    pub schema: Schema,
    pub policy_src: String,
    pub policies: PolicySet,
    pub host: Host,
    pub rules: Vec<RuleReport>,
    pub validation_errors: Vec<String>,
    pub validation_warnings: usize,
    pub slices: crate::slice::Slices,
}

#[derive(Debug, thiserror::Error)]
pub enum CompileError {
    #[error("schema: {0}")]
    Schema(String),
    #[error("policy {id}: {err}\n{src}")]
    Policy { id: String, err: String, src: String },
}

/// `Rec_` + the collection name with `_` → `__`, `-` → `_h`, other non-alphanumerics →
/// `_x<hex>_` (injective, always a valid Cedar identifier).
pub fn rec_type_name(collection: &str) -> String {
    let mut s = String::from("Rec_");
    for c in collection.chars() {
        match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' => s.push(c),
            '_' => s.push_str("__"),
            '-' => s.push_str("_h"),
            other => {
                let _ = write!(s, "_x{:x}_", other as u32);
            }
        }
    }
    s
}

pub const ANY_RECORD: &str = "AnyRecord";

/// Field entity id: the (collection, field) pair as a JSON array — unambiguous for any names.
pub fn field_uid(collection: &str, field: &str) -> String {
    serde_json::to_string(&[collection, field]).unwrap_or_default()
}

fn cedar_ty(ty: FieldTy) -> &'static str {
    match ty {
        FieldTy::Str | FieldTy::DateTimeStr => "String",
        FieldTy::Bool => "Bool",
        FieldTy::Long => "Long",
        FieldTy::Decimal => "__cedar::decimal",
    }
}

fn record_actions(actions: &[&str]) -> String {
    let list: Vec<String> = actions.iter().map(|a| format!("Action::{}", cedar_str(&format!("record:{a}")))).collect();
    format!("[{}]", list.join(", "))
}

fn read_share() -> &'static str {
    "(principal.userId != \"\" && ((resource has shareReadUsers && resource.shareReadUsers.contains(principal.userId)) || \
(resource has shareReadGroups && principal has memberOf && resource.shareReadGroups.containsAny(principal.memberOf))))"
}

fn edit_share() -> &'static str {
    "(principal.userId != \"\" && ((resource has shareEditUsers && resource.shareEditUsers.contains(principal.userId)) || \
(resource has shareEditGroups && principal has memberOf && resource.shareEditGroups.containsAny(principal.memberOf))))"
}

/// Builds the `C.perms` / `C.viewAll` / `C.modifyAll` constants exactly as `buildCrudPolicy`.
fn record_constants(f: &Fixture) -> Value {
    let active: Vec<&str> = f.active_collections().map(|c| c.id.as_str()).collect();
    let mut perms = serde_json::Map::new();
    for p in &f.profiles {
        let mut by_action = serde_json::Map::new();
        for a in CRUD {
            by_action.insert(a.into(), json!([]));
        }
        let mut any = false;
        for id in &active {
            let Some(op) = p.object_permissions.get(*id) else { continue };
            let r = f.collection_ref(id);
            for a in CRUD {
                if op.allows(a) {
                    if let Some(Value::Array(v)) = by_action.get_mut(a) {
                        v.push(json!(r));
                    }
                    any = true;
                }
            }
        }
        if any {
            perms.insert(p.id.clone(), Value::Object(by_action));
        }
    }
    let view_all: Vec<&str> = f.profiles.iter().filter(|p| p.has_system("VIEW_ALL_DATA")).map(|p| p.id.as_str()).collect();
    let modify_all: Vec<&str> = f.profiles.iter().filter(|p| p.has_system("MODIFY_ALL_DATA")).map(|p| p.id.as_str()).collect();
    json!({"perms": perms, "viewAll": view_all, "modifyAll": modify_all})
}

struct Policies {
    items: Vec<(String, String)>,
}

impl Policies {
    fn add(&mut self, id: impl Into<String>, src: String) {
        self.items.push((id.into(), src));
    }
}

pub fn compile(f: &Fixture, opts: &Options) -> Result<Compiled, CompileError> {
    let t = f.tenant_id.as_str();
    let tguard = format!("principal.tenantId == {}", cedar_str(t));
    let cel = CelHost::new();

    // ---- entity types per collection -------------------------------------------------
    let mut types: BTreeMap<String, RecType> = BTreeMap::new();
    for c in f.active_collections() {
        let mut fields: BTreeMap<String, FieldTy> = BTreeMap::new();
        for (n, ty) in [("createdBy", FieldTy::Str), ("updatedBy", FieldTy::Str), ("createdAt", FieldTy::DateTimeStr), ("updatedAt", FieldTy::DateTimeStr)] {
            fields.insert(n.into(), ty);
        }
        for fd in &c.fields {
            if RESERVED_ATTRS.contains(&fd.name.as_str()) || fd.name.contains('@') {
                continue;
            }
            fields.insert(fd.name.clone(), FieldTy::from_kelta(&fd.ty));
        }
        types.insert(
            c.name.clone(),
            RecType {
                collection: c.name.clone(),
                type_name: rec_type_name(&c.name),
                fields,
                owner_field: c.owner_field.clone(),
                owner_scope: c.owner_scope,
                owner_scope_reads: c.owner_scope_reads,
            },
        );
    }

    let mut feature_actions: BTreeSet<String> = BTreeSet::new();
    for p in &f.profiles {
        for (perm, granted) in &p.system_permissions {
            if *granted {
                feature_actions.insert(perm.clone());
            }
        }
    }

    // ---- schema --------------------------------------------------------------------
    let mut s = String::new();
    s.push_str("entity Profile;\nentity Feature;\nentity Collection;\n");
    s.push_str(
        "entity User in [Profile] = {\n  \"email\": String,\n  \"tenantId\": String,\n  \"profileId\": String,\n  \"userId\": String,\n  \
\"geoCountry\"?: String,\n  \"groups\"?: Set<String>,\n  \"profileName\"?: String,\n  \"userType\"?: String,\n  \"memberOf\"?: Set<String>,\n};\n",
    );
    s.push_str("entity Field = { \"collectionId\": String, \"fieldId\": String };\n");
    let base = "  \"$id\": String,\n  \"collectionId\": String,\n  \"tenantId\"?: String,\n  \"shareReadUsers\"?: Set<String>,\n  \"shareReadGroups\"?: Set<String>,\n  \"shareEditUsers\"?: Set<String>,\n  \"shareEditGroups\"?: Set<String>,\n";
    let _ = write!(s, "entity {ANY_RECORD} = {{\n{base}}};\n");
    for rt in types.values() {
        let _ = write!(s, "entity {} = {{\n{base}", rt.type_name);
        for (name, ty) in &rt.fields {
            let _ = writeln!(s, "  {}?: {},", cedar_str(name), cedar_ty(*ty));
            if *ty == FieldTy::DateTimeStr {
                let _ = writeln!(s, "  {}?: __cedar::datetime,", cedar_str(&format!("{name}@ts")));
            }
        }
        s.push_str("};\n");
    }
    for fa in &feature_actions {
        let _ = writeln!(s, "action {} appliesTo {{ principal: [User], resource: [Feature] }};", cedar_str(&format!("feature:{fa}")));
    }
    let crud = |prefix: &str| CRUD.iter().map(|a| cedar_str(&format!("{prefix}:{a}"))).collect::<Vec<_>>().join(", ");
    let _ = writeln!(s, "action {} appliesTo {{ principal: [User], resource: [Collection] }};", crud("collection"));
    let _ = writeln!(s, "action \"field:read\", \"field:write\", \"field:unmask\" appliesTo {{ principal: [User], resource: [Field] }};");
    let mut rec_types: Vec<String> = vec![ANY_RECORD.to_string()];
    rec_types.extend(types.values().map(|r| r.type_name.clone()));
    let _ = writeln!(
        s,
        "action {} appliesTo {{\n  principal: [User],\n  resource: [{}],\n  context: {{ \"now\": __cedar::datetime, \"celTrue\": Set<String> }}\n}};",
        crud("record"),
        rec_types.join(", ")
    );
    let (schema, _warnings) = Schema::from_cedarschema_str(&s).map_err(|e| CompileError::Schema(format!("{e:?}")))?;

    // ---- policies ------------------------------------------------------------------
    let mut ps = Policies { items: Vec::new() };
    let view_all: Vec<&str> = f.profiles.iter().filter(|p| p.has_system("VIEW_ALL_DATA")).map(|p| p.id.as_str()).collect();
    let modify_all: Vec<&str> = f.profiles.iter().filter(|p| p.has_system("MODIFY_ALL_DATA")).map(|p| p.id.as_str()).collect();

    for p in &f.profiles {
        let prof = format!("Profile::{}", cedar_str(&p.id));
        // object permissions → collection + record CRUD
        for c in f.active_collections() {
            let Some(op) = p.object_permissions.get(&c.id) else { continue };
            let granted: Vec<&str> = CRUD.iter().copied().filter(|a| op.allows(a)).collect();
            if granted.is_empty() {
                continue;
            }
            let coll_actions: Vec<String> = granted.iter().map(|a| format!("Action::{}", cedar_str(&format!("collection:{a}")))).collect();
            ps.add(
                format!("crud:collection:{}:{}", p.id, c.id),
                format!(
                    "permit (principal in {prof}, action in [{}], resource == Collection::{}) when {{ {tguard} }};",
                    coll_actions.join(", "),
                    cedar_str(&c.id)
                ),
            );
            let name = f.collection_ref(&c.id);
            let ty = types.get(&name).map(|r| r.type_name.clone()).unwrap_or_else(|| ANY_RECORD.into());
            ps.add(
                format!("crud:record:{}:{}", p.id, c.id),
                format!("permit (principal in {prof}, action in {}, resource is {ty}) when {{ {tguard} }};", record_actions(&granted)),
            );
        }
        // system permissions
        let feats: Vec<String> = p
            .system_permissions
            .iter()
            .filter(|(_, g)| **g)
            .map(|(k, _)| format!("Action::{}", cedar_str(&format!("feature:{k}"))))
            .collect();
        if !feats.is_empty() {
            ps.add(format!("system:{}", p.id), format!("permit (principal in {prof}, action in [{}], resource) when {{ {tguard} }};", feats.join(", ")));
        }
        // field visibility
        for (coll, byfield) in &p.field_permissions {
            for (field, vis) in byfield {
                let actions: &[&str] = match vis.as_str() {
                    "HIDDEN" => &["read", "write"],
                    "READ_ONLY" => &["write"],
                    "MASKED" => &["unmask", "write"],
                    _ => continue,
                };
                let a: Vec<String> = actions.iter().map(|x| format!("Action::{}", cedar_str(&format!("field:{x}")))).collect();
                ps.add(
                    format!("field:{}:{coll}:{field}", p.id),
                    format!(
                        "forbid (principal in {prof}, action in [{}], resource == Field::{}) when {{ {tguard} }};",
                        a.join(", "),
                        cedar_str(&field_uid(coll, field))
                    ),
                );
            }
        }
    }
    for id in &view_all {
        ps.add(
            format!("viewAll:{id}"),
            format!(
                "permit (principal in Profile::{}, action in [Action::\"record:read\", Action::\"collection:read\"], resource) when {{ {tguard} }};",
                cedar_str(id)
            ),
        );
    }
    for id in &modify_all {
        ps.add(
            format!("modifyAll:{id}"),
            format!(
                "permit (principal in Profile::{}, action in [Action::\"record:create\", Action::\"record:edit\", Action::\"record:delete\", \
Action::\"collection:create\", Action::\"collection:edit\", Action::\"collection:delete\"], resource) when {{ {tguard} }};",
                cedar_str(id)
            ),
        );
    }
    // the field policy's default allow (role `user`, no tenant guard — as generated today)
    ps.add("field:default", "permit (principal, action in [Action::\"field:read\", Action::\"field:write\", Action::\"field:unmask\"], resource);".into());

    // record shares widen read/edit (RecordShareAccessService.widen)
    ps.add("share:read", format!("permit (principal, action == Action::\"record:read\", resource) when {{ {tguard} && {} }};", read_share()));
    ps.add("share:edit", format!("permit (principal, action == Action::\"record:edit\", resource) when {{ {tguard} && {} }};", edit_share()));

    // owner scope (TenantScopePolicy.ownerScope for reads, OwnerScopeGuardHook for writes)
    for rt in types.values() {
        let Some(owner) = &rt.owner_field else { continue };
        if rt.owner_scope == OwnerScope::None {
            continue;
        }
        let portal = "(principal has userType && principal.userType == \"PORTAL\")";
        let not_in = |ids: &[&str]| {
            if ids.is_empty() {
                "true".to_string()
            } else {
                format!("![{}].contains(principal.profileId)", ids.iter().map(|i| cedar_str(i)).collect::<Vec<_>>().join(", "))
            }
        };
        let (scoped_read, scoped_write) = match rt.owner_scope {
            OwnerScope::Portal => (portal.to_string(), portal.to_string()),
            _ => (format!("({portal} || {})", not_in(&view_all)), format!("({portal} || {})", not_in(&modify_all))),
        };
        let o = cedar_str(owner);
        let owns = format!("(resource has {o} && resource[{o}] == principal.userId)");
        if rt.owner_scope_reads {
            let visible = if rt.owner_scope == OwnerScope::All {
                format!("principal.userId != \"\" && ({owns} || {})", read_share())
            } else {
                format!("principal.userId != \"\" && {owns}")
            };
            ps.add(
                format!("owner:read:{}", rt.collection),
                format!("forbid (principal, action == Action::\"record:read\", resource is {}) when {{ {scoped_read} }} unless {{ {visible} }};", rt.type_name),
            );
        }
        // Reference parity: the write guard ignores record shares, so an EDIT share does not let
        // a non-owner edit or delete on an owner-scoped collection. Product decision pending
        // (RESULT.md §7.6); do not "fix" it here without changing the reference first.
        ps.add(
            format!("owner:write:{}", rt.collection),
            format!(
                "forbid (principal, action in [Action::\"record:edit\", Action::\"record:delete\"], resource is {}) when {{ {scoped_write} }} unless {{ principal.userId != \"\" && {owns} }};",
                rt.type_name
            ),
        );
        ps.add(
            format!("owner:create:{}", rt.collection),
            format!(
                "forbid (principal, action == Action::\"record:create\", resource is {}) when {{ {scoped_write} && (principal.userId == \"\" || (resource has {o} && resource[{o}] != principal.userId)) }};",
                rt.type_name
            ),
        );
    }

    // custom rules
    let constants = record_constants(f);
    let mut rules = Vec::new();
    let mut fallback = Vec::new();
    for r in &f.custom_rules {
        let coll_ref = f.collection_ref(&r.collection_id);
        let by_id = f.collections.iter().find(|c| c.id == r.collection_id);
        let cel_src = cel_derive::derive_rule_cel(r.condition.as_ref(), by_id);
        let mut rep = RuleReport {
            id: r.id.clone(),
            profile_id: r.profile_id.clone(),
            collection_ref: coll_ref.clone(),
            action: r.action.clone(),
            effect_in: r.effect.clone(),
            effect_out: "skipped".into(),
            cel: cel_src.clone(),
            outcome: String::new(),
            reason: None,
            cedar: None,
            constructs: cel_src.as_deref().map(cel_translate::constructs).unwrap_or_default(),
            deviation: None,
        };
        if !r.is_enabled() {
            rep.outcome = "disabled".into();
            rules.push(rep);
            continue;
        }
        let forbid = match r.effect.to_ascii_lowercase().as_str() {
            "effect_deny" | "deny" => true,
            "effect_allow" | "allow" => false,
            _ => {
                rep.outcome = "unknown-effect".into();
                rep.reason = Some("effect is neither allow nor deny; rule skipped (the reference treats it as ALLOW)".into());
                rep.deviation = Some("unknown effect skipped instead of ALLOW".into());
                rules.push(rep);
                continue;
            }
        };
        if r.effect.eq_ignore_ascii_case("deny") {
            rep.deviation = Some("effect 'deny' compiled to forbid; the reference generator emits EFFECT_ALLOW for it".into());
        }
        if cel_src.as_deref().is_some_and(cel_translate::escapes_collection_guard) {
            rep.deviation = Some(
                "top-level ||/?: escapes the reference's unparenthesized collection guard (the rule also applies to other collections there); Cedar confines it to its collection".into(),
            );
        }
        let (ty, coll_cond) = match types.get(&coll_ref) {
            Some(rt) => (rt.type_name.clone(), None),
            None => (ANY_RECORD.to_string(), Some(format!("resource.collectionId == {}", cedar_str(&coll_ref)))),
        };
        let fields = types.get(&coll_ref).map(|rt| rt.fields.clone()).unwrap_or_default();
        let actions: Option<Vec<String>> = if r.action == "*" { None } else { Some(vec![r.action.clone()]) };
        if let Some(a) = &actions {
            if !CRUD.contains(&a[0].as_str()) {
                rep.outcome = "unknown-action".into();
                rep.reason = Some(format!("action {:?} is outside the record action vocabulary", a[0]));
                rules.push(rep);
                continue;
            }
        }
        // condition → Cedar
        let cond: String = match &cel_src {
            None => {
                rep.outcome = "no-condition".into();
                "true".into()
            }
            Some(src) if src.trim().is_empty() => {
                rep.outcome = "no-condition".into();
                "true".into()
            }
            Some(src) => {
                let env = Env { fields: &fields, constants: &constants, tenant: t };
                let mut tr = Translator::new(&env);
                match (opts.force_cel_fallback, tr.translate(src)) {
                    (false, Ok(cedar)) => {
                        rep.outcome = "translated".into();
                        cedar
                    }
                    (_, Err(e)) if e.invalid => {
                        rep.outcome = "invalid".into();
                        rep.reason = Some(e.reason.clone());
                        rep.deviation = Some(if forbid {
                            "invalid CEL: the deny rule is kept as an unconditional forbid (fail closed); the reference fails every record check of the tenant".into()
                        } else {
                            "invalid CEL: the allow rule is dropped; the reference fails every record check of the tenant".into()
                        });
                        if forbid { "true".into() } else { "false".into() }
                    }
                    (force, res) => match cel.compile(src) {
                        Ok(program) => {
                            rep.outcome = "cel-fallback".into();
                            rep.reason = Some(match res {
                                Err(e) => e.reason,
                                Ok(_) if force => "forced".into(),
                                Ok(_) => String::new(),
                            });
                            fallback.push(FallbackRule {
                                id: r.id.clone(),
                                profile_id: r.profile_id.clone(),
                                type_name: ty.clone(),
                                actions: actions.clone(),
                                cel: src.clone(),
                                program: std::sync::Arc::new(program),
                            });
                            format!("context.celTrue.contains({})", cedar_str(&r.id))
                        }
                        Err(e) => {
                            rep.outcome = "invalid".into();
                            rep.reason = Some(format!("cel crate: {e}"));
                            if forbid { "true".into() } else { "false".into() }
                        }
                    },
                }
            }
        };
        let mut when = vec![tguard.clone()];
        if let Some(c) = &coll_cond {
            when.push(c.clone());
        }
        when.push(cond);
        let when = when.join(" && ");
        let prof = format!("Profile::{}", cedar_str(&r.profile_id));
        let acts: Vec<&str> = match &actions {
            Some(a) => vec![a[0].as_str()],
            None => CRUD.to_vec(),
        };
        if forbid {
            rep.effect_out = "forbid".into();
            // a share widens read/edit even over a deny rule: one forbid per action
            let mut texts = Vec::new();
            for a in &acts {
                let unless = match *a {
                    "read" => format!(" unless {{ {} }}", read_share()),
                    "edit" => format!(" unless {{ {} }}", edit_share()),
                    _ => String::new(),
                };
                let src = format!(
                    "forbid (principal in {prof}, action == Action::{}, resource is {ty}) when {{ {when} }}{unless};",
                    cedar_str(&format!("record:{a}"))
                );
                ps.add(format!("custom:{}:{a}", r.id), src.clone());
                texts.push(src);
            }
            rep.cedar = Some(texts.join("\n"));
        } else {
            rep.effect_out = "permit".into();
            let src = format!("permit (principal in {prof}, action in {}, resource is {ty}) when {{ {when} }};", record_actions(&acts));
            ps.add(format!("custom:{}", r.id), src.clone());
            rep.cedar = Some(src);
        }
        rules.push(rep);
    }

    // ---- assemble + validate ---------------------------------------------------------
    let mut policies = PolicySet::new();
    let mut policy_src = String::new();
    for (id, src) in &ps.items {
        let p = Policy::parse(Some(PolicyId::new(id)), src).map_err(|e| CompileError::Policy { id: id.clone(), err: format!("{e:?}"), src: src.clone() })?;
        policies.add(p).map_err(|e| CompileError::Policy { id: id.clone(), err: format!("{e}"), src: src.clone() })?;
        let _ = writeln!(policy_src, "// {id}\n{src}");
    }
    let validator = Validator::new(schema.clone());
    let result = validator.validate(&policies, ValidationMode::Strict);
    let validation_errors: Vec<String> = result.validation_errors().map(|e| format!("{e}")).collect();
    let validation_warnings = result.validation_warnings().count();

    Ok(Compiled {
        tenant: t.to_string(),
        schema_src: s,
        schema,
        policy_src,
        policies,
        host: Host { tenant: t.to_string(), types, feature_actions, fallback, constants, cel },
        rules,
        validation_errors,
        validation_warnings,
        slices: Default::default(),
    })
}

impl FromStr for Options {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        Ok(Options { force_cel_fallback: s == "cel" })
    }
}
