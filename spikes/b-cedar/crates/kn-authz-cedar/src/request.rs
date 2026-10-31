//! The request host: a Cerbos-shaped check (principal, resource kind + attributes, action) →
//! Cedar request + entities, typed by the tenant schema, then the decision.

use std::collections::{HashMap, HashSet};
use std::str::FromStr;

use cedar_policy::{Authorizer, Context, Decision, Entities, Entity, EntityUid, Request, RestrictedExpression};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::cel_translate::{FieldTy, decimal_lit, rfc3339_to_cedar};
use crate::compile::{ANY_RECORD, Compiled, SHARE_EDIT_GROUPS, SHARE_EDIT_USERS, SHARE_READ_GROUPS, SHARE_READ_USERS, field_uid};
use crate::table::{Effect, Kind, PrincipalIn, ResourceIn};

/// Per-record share grants (record_share rows resolved for the record).
#[derive(Debug, Clone, Default, Serialize)]
pub struct Shares {
    pub read_users: Vec<String>,
    pub read_groups: Vec<String>,
    pub edit_users: Vec<String>,
    pub edit_groups: Vec<String>,
}

pub struct Check<'a> {
    pub kind: Kind,
    pub action: &'a str,
    pub principal: &'a PrincipalIn,
    pub resource: &'a ResourceIn,
    pub shares: Option<&'a Shares>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Outcome {
    pub effect: Effect,
    /// policies that determined the decision
    pub reasons: Vec<String>,
    pub errors: Vec<String>,
    /// the host answered without Cedar (undeclared action, missing required attribute)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_deny: Option<String>,
    /// attribute values the schema type could not hold exactly
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub coercions: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cel_true: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cel_errors: Vec<String>,
}

pub struct Prepared {
    pub request: Request,
    pub entities: Entities,
    pub coercions: Vec<String>,
    pub cel_true: Vec<String>,
    pub cel_errors: Vec<String>,
    /// (caller profile, action, resource type) — the policy slice key
    pub slice_key: (String, EntityUid, String),
}

fn uid(ty: &str, id: &str) -> EntityUid {
    let tn = cedar_policy::EntityTypeName::from_str(ty).expect("entity type name");
    EntityUid::from_type_name_and_id(tn, cedar_policy::EntityId::new(id))
}

pub fn action_uid(prefix: &str, action: &str) -> EntityUid {
    uid("Action", &format!("{prefix}:{action}"))
}

fn str_set(items: &[String]) -> RestrictedExpression {
    RestrictedExpression::new_set(items.iter().map(|s| RestrictedExpression::new_string(s.clone())))
}

pub struct Clock {
    pub cedar_now: String,
    pub chrono_now: chrono::DateTime<chrono::FixedOffset>,
    /// the record-action context with no cel-fallback hits, built once per tick: evaluating
    /// the `datetime` extension constructor costs ~10 µs
    pub record_ctx: Context,
}

impl Clock {
    pub fn now() -> Self {
        let n = chrono::Utc::now().fixed_offset();
        let ms = n.timestamp_millis();
        let n = chrono::DateTime::from_timestamp_millis(ms).map(|d| d.fixed_offset()).unwrap_or(n);
        let cedar_now = n.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
        let record_ctx = Context::from_pairs([
            ("now".to_string(), RestrictedExpression::new_datetime(cedar_now.clone())),
            ("celTrue".to_string(), RestrictedExpression::new_set([])),
        ])
        .unwrap_or_else(|_| Context::empty());
        Clock { cedar_now, chrono_now: n, record_ctx }
    }
}

impl Compiled {
    /// Builds the principal entity: `User::"<email>" in Profile::"<profileId>"`.
    pub fn principal_entity(&self, p: &PrincipalIn) -> Result<(EntityUid, Entity), String> {
        let s = |k: &str| p.attr.get(k).and_then(Value::as_str).map(str::to_string);
        let (Some(tenant), Some(profile), Some(user)) = (s("tenantId"), s("profileId"), s("userId")) else {
            return Err("principal lacks tenantId/profileId/userId".into());
        };
        let mut attrs: HashMap<String, RestrictedExpression> = HashMap::new();
        attrs.insert("email".into(), RestrictedExpression::new_string(p.id.clone()));
        attrs.insert("tenantId".into(), RestrictedExpression::new_string(tenant));
        attrs.insert("profileId".into(), RestrictedExpression::new_string(profile.clone()));
        attrs.insert("userId".into(), RestrictedExpression::new_string(user));
        for k in ["geoCountry", "profileName", "userType"] {
            if let Some(v) = s(k) {
                attrs.insert(k.into(), RestrictedExpression::new_string(v));
            }
        }
        for k in ["groups", "memberOf"] {
            if let Some(Value::Array(a)) = p.attr.get(k) {
                let items: Vec<String> = a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
                attrs.insert(k.into(), str_set(&items));
            }
        }
        let puid = uid("User", &p.id);
        let parents: HashSet<EntityUid> = [uid("Profile", &profile)].into_iter().collect();
        let e = Entity::new(puid.clone(), attrs, parents).map_err(|e| e.to_string())?;
        Ok((puid, e))
    }

    /// Builds a record entity from Cerbos-shaped attributes; returns the coercion notes.
    pub fn record_entity(&self, r: &ResourceIn, shares: Option<&Shares>) -> Result<(EntityUid, Entity, Vec<String>), String> {
        let Some(coll) = r.attr.get("collectionId").and_then(Value::as_str) else {
            return Err("record without collectionId".into());
        };
        let rt = self.host.types.get(coll);
        let ty = rt.map(|t| t.type_name.as_str()).unwrap_or(ANY_RECORD);
        let mut attrs: HashMap<String, RestrictedExpression> = HashMap::new();
        let mut notes = Vec::new();
        attrs.insert("$id".into(), RestrictedExpression::new_string(r.id.clone()));
        attrs.insert("collectionId".into(), RestrictedExpression::new_string(coll.to_string()));
        if let Some(t) = r.attr.get("tenantId").and_then(Value::as_str) {
            attrs.insert("tenantId".into(), RestrictedExpression::new_string(t.to_string()));
        }
        if let Some(rt) = rt {
            for (k, v) in &r.attr {
                let Some(fty) = rt.fields.get(k) else { continue };
                match (fty, v) {
                    (_, Value::Null) => {}
                    (FieldTy::Str, Value::String(s)) => {
                        attrs.insert(k.clone(), RestrictedExpression::new_string(s.clone()));
                    }
                    (FieldTy::DateTimeStr, Value::String(s)) => {
                        attrs.insert(k.clone(), RestrictedExpression::new_string(s.clone()));
                        if let Some(dt) = rfc3339_to_cedar(s) {
                            attrs.insert(format!("{k}@ts"), RestrictedExpression::new_datetime(dt));
                        }
                    }
                    (FieldTy::Bool, Value::Bool(b)) => {
                        attrs.insert(k.clone(), RestrictedExpression::new_bool(*b));
                    }
                    (FieldTy::Long, Value::Number(n)) => {
                        let x = n.as_f64().unwrap_or(f64::NAN);
                        match n.as_i64() {
                            Some(i) => {
                                attrs.insert(k.clone(), RestrictedExpression::new_long(i));
                            }
                            None if x.fract() == 0.0 && x.abs() < 9.0e18 => {
                                attrs.insert(k.clone(), RestrictedExpression::new_long(x as i64));
                            }
                            None => notes.push(format!("{k}: {x} is not an integer; omitted")),
                        }
                    }
                    (FieldTy::Decimal, Value::Number(n)) => {
                        let x = n.as_f64().unwrap_or(f64::NAN);
                        match decimal_lit(x) {
                            Some(d) => {
                                let inner = d.trim_start_matches("decimal(\"").trim_end_matches("\")").to_string();
                                attrs.insert(k.clone(), RestrictedExpression::new_decimal(inner));
                            }
                            None if x.is_finite() && (x * 10_000.0).abs() <= 9.2e18 => {
                                let rounded = (x * 10_000.0).round() / 10_000.0;
                                notes.push(format!("{k}: {x} rounded to 4 decimal places"));
                                if let Some(d) = decimal_lit(rounded) {
                                    let inner = d.trim_start_matches("decimal(\"").trim_end_matches("\")").to_string();
                                    attrs.insert(k.clone(), RestrictedExpression::new_decimal(inner));
                                }
                            }
                            None => notes.push(format!("{k}: {x} outside the Cedar decimal range; omitted")),
                        }
                    }
                    (_, other) => notes.push(format!("{k}: {other} does not fit the {fty:?} field; omitted")),
                }
            }
        }
        if let Some(s) = shares {
            for (k, v) in [
                (SHARE_READ_USERS, &s.read_users),
                (SHARE_READ_GROUPS, &s.read_groups),
                (SHARE_EDIT_USERS, &s.edit_users),
                (SHARE_EDIT_GROUPS, &s.edit_groups),
            ] {
                attrs.insert(k.into(), str_set(v));
            }
        }
        let ruid = uid(ty, &r.id);
        let e = Entity::new(ruid.clone(), attrs, HashSet::new()).map_err(|e| e.to_string())?;
        Ok((ruid, e, notes))
    }

    /// The fallback rules that apply to this record request, evaluated with the `cel` crate.
    fn cel_true(&self, c: &Check<'_>, type_name: &str, clock: &Clock) -> (Vec<String>, Vec<String>) {
        let profile = c.principal.attr.get("profileId").and_then(Value::as_str).unwrap_or("");
        let mut yes = Vec::new();
        let mut errs = Vec::new();
        let mut p_json: Option<Value> = None;
        let mut r_json: Option<Value> = None;
        for fr in &self.host.fallback {
            if fr.profile_id != profile || fr.type_name != type_name {
                continue;
            }
            if let Some(a) = &fr.actions {
                if !a.iter().any(|x| x == c.action) {
                    continue;
                }
            }
            let p = p_json.get_or_insert_with(|| json!({"id": c.principal.id, "roles": ["user"], "attr": c.principal.attr}));
            let r = r_json.get_or_insert_with(|| json!({"id": c.resource.id, "kind": "record", "attr": c.resource.attr}));
            match self.host.cel.eval(&fr.program, p, r, &self.host.constants, clock.chrono_now) {
                Ok(true) => yes.push(fr.id.clone()),
                Ok(false) => {}
                Err(e) => errs.push(format!("{}: {e}", fr.id)),
            }
        }
        (yes, errs)
    }

    pub fn prepare(&self, c: &Check<'_>, clock: &Clock) -> Result<Prepared, String> {
        self.prepare_with(c, clock, true)
    }

    /// `validate = false` skips schema conformance checks of the request and entities (the
    /// host built them from the same schema, so they hold by construction).
    pub fn prepare_with(&self, c: &Check<'_>, clock: &Clock, validate: bool) -> Result<Prepared, String> {
        let schema = if validate { Some(&self.schema) } else { None };
        let (puid, pent) = self.principal_entity(c.principal)?;
        let mut entities = vec![pent];
        let mut coercions = Vec::new();
        let mut cel_true = Vec::new();
        let mut cel_errors = Vec::new();
        let (action, ruid, context) = match c.kind {
            Kind::SystemFeature => {
                if !self.host.feature_actions.contains(c.action) {
                    return Err(format!("undeclared action feature:{}", c.action));
                }
                (action_uid("feature", c.action), uid("Feature", &c.resource.id), Context::empty())
            }
            Kind::Collection => {
                if !crate::model::CRUD.contains(&c.action) {
                    return Err(format!("undeclared action collection:{}", c.action));
                }
                let Some(id) = c.resource.attr.get("collectionId").and_then(Value::as_str) else {
                    return Err("collection check without collectionId".into());
                };
                (action_uid("collection", c.action), uid("Collection", id), Context::empty())
            }
            Kind::Field => {
                if !["read", "write", "unmask"].contains(&c.action) {
                    return Err(format!("undeclared action field:{}", c.action));
                }
                let s = |k: &str| c.resource.attr.get(k).and_then(Value::as_str).map(str::to_string);
                let (Some(coll), Some(field)) = (s("collectionId"), s("fieldId")) else {
                    return Err("field check without collectionId/fieldId".into());
                };
                let fuid = uid("Field", &field_uid(&coll, &field));
                let mut attrs = HashMap::new();
                attrs.insert("collectionId".to_string(), RestrictedExpression::new_string(coll));
                attrs.insert("fieldId".to_string(), RestrictedExpression::new_string(field));
                entities.push(Entity::new(fuid.clone(), attrs, HashSet::new()).map_err(|e| e.to_string())?);
                (action_uid("field", c.action), fuid, Context::empty())
            }
            Kind::Record => {
                if !crate::model::CRUD.contains(&c.action) {
                    return Err(format!("undeclared action record:{}", c.action));
                }
                let (ruid, rent, notes) = self.record_entity(c.resource, c.shares)?;
                coercions = notes;
                entities.push(rent);
                let tn = ruid.type_name().to_string();
                let (yes, errs) = self.cel_true(c, &tn, clock);
                cel_true = yes;
                cel_errors = errs;
                let ctx = if cel_true.is_empty() {
                    clock.record_ctx.clone()
                } else {
                    Context::from_pairs([
                        ("now".to_string(), RestrictedExpression::new_datetime(clock.cedar_now.clone())),
                        ("celTrue".to_string(), str_set(&cel_true)),
                    ])
                    .map_err(|e| e.to_string())?
                };
                (action_uid("record", c.action), ruid, ctx)
            }
        };
        let profile = c.principal.attr.get("profileId").and_then(Value::as_str).unwrap_or("").to_string();
        let slice_key = (profile, action.clone(), ruid.type_name().to_string());
        let request = Request::new(puid, action, ruid, context, schema).map_err(|e| e.to_string())?;
        let entities = Entities::from_entities(entities, schema).map_err(|e| e.to_string())?;
        Ok(Prepared { request, entities, coercions, cel_true, cel_errors, slice_key })
    }

    /// Decides against the request's policy slice (see `slice`).
    pub fn decide(&self, authorizer: &Authorizer, c: &Check<'_>, clock: &Clock) -> Outcome {
        self.decide_with(authorizer, c, clock, true)
    }

    pub fn decide_with(&self, authorizer: &Authorizer, c: &Check<'_>, clock: &Clock, sliced: bool) -> Outcome {
        match self.prepare(c, clock) {
            Err(why) => Outcome {
                effect: Effect::Deny,
                reasons: vec![],
                errors: vec![],
                host_deny: Some(why),
                coercions: vec![],
                cel_true: vec![],
                cel_errors: vec![],
            },
            Ok(p) => {
                let slice;
                let set = if sliced {
                    slice = self.slice(&p.slice_key.0, &p.slice_key.1, &p.slice_key.2);
                    slice.as_ref()
                } else {
                    &self.policies
                };
                let resp = authorizer.is_authorized(&p.request, set, &p.entities);
                Outcome {
                    effect: if resp.decision() == Decision::Allow { Effect::Allow } else { Effect::Deny },
                    reasons: resp.diagnostics().reason().map(|id| id.to_string()).collect(),
                    errors: resp.diagnostics().errors().map(|e| e.to_string()).collect(),
                    host_deny: None,
                    coercions: p.coercions,
                    cel_true: p.cel_true,
                    cel_errors: p.cel_errors,
                }
            }
        }
    }
}

pub fn map_of(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}
