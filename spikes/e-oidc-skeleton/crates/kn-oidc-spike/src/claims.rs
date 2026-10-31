//! Which user claims go where: scope claims (OIDC Core 5.4) and the `claims` request parameter
//! (OIDC Core 5.5).

use serde_json::{Map, Value, json};

use crate::config::User;

pub const PROFILE_CLAIMS: &[&str] = &[
    "name",
    "family_name",
    "given_name",
    "middle_name",
    "nickname",
    "preferred_username",
    "profile",
    "picture",
    "website",
    "gender",
    "birthdate",
    "zoneinfo",
    "locale",
    "updated_at",
];
pub const EMAIL_CLAIMS: &[&str] = &["email", "email_verified"];
pub const ADDRESS_CLAIMS: &[&str] = &["address"];
pub const PHONE_CLAIMS: &[&str] = &["phone_number", "phone_number_verified"];

/// Scopes this provider knows. Others are dropped from the grant (RFC 6749 3.3).
pub const SCOPES: &[&str] = &["openid", "profile", "email", "address", "phone"];

pub fn all_claim_names() -> Vec<&'static str> {
    let mut v = vec![
        "sub",
        "iss",
        "aud",
        "exp",
        "iat",
        "auth_time",
        "nonce",
        "acr",
        "amr",
        "azp",
        "sid",
        "at_hash",
    ];
    for set in [PROFILE_CLAIMS, EMAIL_CLAIMS, ADDRESS_CLAIMS, PHONE_CLAIMS] {
        v.extend_from_slice(set);
    }
    v
}

fn scope_claims(scope: &[String]) -> Vec<&'static str> {
    let mut out = Vec::new();
    for s in scope {
        match s.as_str() {
            "profile" => out.extend_from_slice(PROFILE_CLAIMS),
            "email" => out.extend_from_slice(EMAIL_CLAIMS),
            "address" => out.extend_from_slice(ADDRESS_CLAIMS),
            "phone" => out.extend_from_slice(PHONE_CLAIMS),
            _ => {}
        }
    }
    out
}

/// The parsed `claims` request parameter: claim names asked for per target. Value constraints
/// (`value`, `values`) and `essential` are accepted and not enforced; the user has one value
/// per claim, so the provider can only return it or not.
#[derive(Debug, Clone, Default)]
pub struct ClaimsRequest {
    pub userinfo: Vec<String>,
    pub id_token: Vec<String>,
}

impl ClaimsRequest {
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        let v: Value = serde_json::from_str(text).map_err(|_| "claims is not JSON")?;
        let obj = v.as_object().ok_or("claims is not a JSON object")?;
        let names = |target: &str| -> Result<Vec<String>, &'static str> {
            match obj.get(target) {
                None | Some(Value::Null) => Ok(Vec::new()),
                Some(Value::Object(m)) => {
                    for spec in m.values() {
                        if !(spec.is_null() || spec.is_object()) {
                            return Err("claims member must be null or an object");
                        }
                    }
                    Ok(m.keys().cloned().collect())
                }
                Some(_) => Err("claims target must be an object"),
            }
        };
        Ok(Self {
            userinfo: names("userinfo")?,
            id_token: names("id_token")?,
        })
    }
}

fn pick(
    user: &User,
    names: impl IntoIterator<Item = impl AsRef<str>>,
    out: &mut Map<String, Value>,
) {
    for n in names {
        let n = n.as_ref();
        if let Some(v) = user.claims.get(n) {
            out.insert(n.to_owned(), v.clone());
        }
    }
}

/// `/userinfo` body: `sub`, the scope claims, and claims asked for with `claims.userinfo`.
pub fn userinfo(user: &User, scope: &[String], req: &ClaimsRequest) -> Value {
    let mut out = Map::new();
    out.insert("sub".into(), json!(user.sub));
    pick(user, scope_claims(scope), &mut out);
    pick(user, &req.userinfo, &mut out);
    Value::Object(out)
}

/// Kelta claims carried in tokens today (tenant, profile, user type).
pub const KELTA_CLAIMS: &[&str] = &["tenant_id", "profile_id", "profile_name", "user_type"];

/// Extra ID-token claims: anything asked for with `claims.id_token`, plus the client's
/// `id_token_claims` list. A standard claim on that list is added only when the grant's scope
/// covers it; a Kelta claim needs no scope.
pub fn id_token_extra(
    user: &User,
    scope: &[String],
    req: &ClaimsRequest,
    client_claims: &[String],
) -> Map<String, Value> {
    let mut out = Map::new();
    let in_scope = scope_claims(scope);
    let mut kelta = Map::new();
    kelta_claims(user, &mut kelta);
    for name in client_claims {
        if let Some(v) = kelta.get(name) {
            out.insert(name.clone(), v.clone());
        } else if in_scope.contains(&name.as_str()) {
            pick(user, [name], &mut out);
        }
    }
    pick(user, &req.id_token, &mut out);
    out
}

/// Kelta claims carried in access tokens today (tenant, profile, user type).
pub fn kelta_claims(user: &User, out: &mut Map<String, Value>) {
    out.insert("tenant_id".into(), json!(user.tenant_id));
    out.insert("profile_id".into(), json!(user.profile_id));
    out.insert("profile_name".into(), json!(user.profile_name));
    out.insert("user_type".into(), json!(user.user_type));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claims_request() {
        let r = ClaimsRequest::parse(r#"{"userinfo":{"name":{"essential":true},"email":null},"id_token":{"auth_time":{"essential":true}}}"#).unwrap();
        assert_eq!(r.userinfo.len(), 2);
        assert_eq!(r.id_token, vec!["auth_time".to_string()]);
        assert!(ClaimsRequest::parse("[]").is_err());
        assert!(ClaimsRequest::parse(r#"{"userinfo":{"name":true}}"#).is_err());
    }
}
