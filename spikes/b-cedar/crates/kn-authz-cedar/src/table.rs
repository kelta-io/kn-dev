//! Decision-table rows: one Cerbos-shaped check (principal, resource kind + attributes,
//! action) and the expected effect. Kept in Cerbos request shape so the same row drives the
//! real PDP and the Cedar host mapping.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    SystemFeature,
    Collection,
    Field,
    Record,
}

impl Kind {
    pub fn cerbos_name(self) -> &'static str {
        match self {
            Kind::SystemFeature => "system_feature",
            Kind::Collection => "collection",
            Kind::Field => "field",
            Kind::Record => "record",
        }
    }

    /// Action prefix in the Cedar schema: Cedar actions span resource types, so each Cerbos
    /// resource kind gets its own action namespace.
    pub fn action_prefix(self) -> &'static str {
        match self {
            Kind::SystemFeature => "feature",
            Kind::Collection => "collection",
            Kind::Field => "field",
            Kind::Record => "record",
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PrincipalIn {
    /// `P.id` (the email)
    pub id: String,
    /// `P.attr`
    pub attr: Map<String, Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ResourceIn {
    pub id: String,
    pub attr: Map<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Effect {
    Allow,
    Deny,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Row {
    pub n: usize,
    /// policy scope = tenant whose policy set answers
    pub scope: String,
    pub kind: Kind,
    pub action: String,
    pub principal: PrincipalIn,
    pub resource: ResourceIn,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// what the real Cerbos PDP answered
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cerbos: Option<Effect>,
    /// what `CerbosGeneratedPolicyIT` asserts, for rows it covers
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub it_expected: Option<Effect>,
    /// the PDP answered with an error (the worker fails closed: deny + breaker failure)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cerbos_error: Option<String>,
}
