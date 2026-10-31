//! Request-keyed policy slices. Cedar's authorizer evaluates every policy of the set it is
//! given (~0.9 µs each here), and a tenant set is O(profiles × collections). A policy whose
//! *scope* cannot match the request cannot be satisfied, so the host keeps, per
//! (caller profile, action, resource type), only the policies whose scope can match: principal
//! `Any` or `in` the caller's profile (a user has exactly one profile parent), action `Any` /
//! equal / listed (the schema has no action groups), resource `Any` / of the request's type.
//! Excluding the rest cannot change the decision.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use cedar_policy::{ActionConstraint, EntityUid, PolicySet, PrincipalConstraint, ResourceConstraint};

use crate::compile::Compiled;

#[derive(Default)]
pub struct Slices {
    cache: Mutex<HashMap<(String, String, String), Arc<PolicySet>>>,
}

impl Slices {
    pub fn len(&self) -> usize {
        self.cache.lock().map(|c| c.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Compiled {
    pub fn slice(&self, profile: &str, action: &EntityUid, resource_type: &str) -> Arc<PolicySet> {
        let key = (profile.to_string(), action.to_string(), resource_type.to_string());
        if let Ok(cache) = self.slices.cache.lock() {
            if let Some(ps) = cache.get(&key) {
                return ps.clone();
            }
        }
        let mut ps = PolicySet::new();
        for p in self.policies.policies() {
            let principal_ok = match p.principal_constraint() {
                PrincipalConstraint::Any | PrincipalConstraint::Is(_) => true,
                PrincipalConstraint::In(e) | PrincipalConstraint::IsIn(_, e) => {
                    e.type_name().to_string() != "Profile" || e.id().unescaped() == profile
                }
                PrincipalConstraint::Eq(_) => true,
            };
            let action_ok = match p.action_constraint() {
                ActionConstraint::Any => true,
                ActionConstraint::Eq(a) => &a == action,
                ActionConstraint::In(list) => list.iter().any(|a| a == action),
            };
            let resource_ok = match p.resource_constraint() {
                ResourceConstraint::Any | ResourceConstraint::In(_) => true,
                ResourceConstraint::Eq(e) => e.type_name().to_string() == resource_type,
                ResourceConstraint::Is(t) | ResourceConstraint::IsIn(t, _) => t.to_string() == resource_type,
            };
            if principal_ok && action_ok && resource_ok {
                let _ = ps.add(p.clone());
            }
        }
        let ps = Arc::new(ps);
        if let Ok(mut cache) = self.slices.cache.lock() {
            cache.insert(key, ps.clone());
        }
        ps
    }
}
