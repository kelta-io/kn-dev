//! The rule (kn-dev spec p5/05 C4): after a method succeeded, does the user take a challenge, an
//! enrolment, or nothing?

use serde::Deserialize;

use crate::core_client::sign_in::SignInMethod;

/// The method's `mfa` member as the sign-in data serves it (`auth-method-mfa.v1` 1.1).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rule {
    #[serde(default)]
    required: String,
    #[serde(default)]
    profiles: Vec<String>,
    #[serde(default)]
    accept_amr: Vec<String>,
}

/// The step C4 decides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// The user is enrolled: the challenge (step 1).
    Challenge,
    /// The rule requires a factor the user has not: the enrolment (step 2).
    Enrol,
    /// Nothing: the sign-in goes on. `idp` holds the IdP's `amr` values the rule accepted (step 2's
    /// exception), empty when the rule did not ask.
    Nothing {
        /// The accepted values, in the ID token's order, without duplicates.
        idp: Vec<String>,
    },
}

/// What the rule is judged on (C4, kn-dev spec p9/02 R33, p9/09 R27): the profile of the
/// assignment the grant will be bound to (core's lookup `profileName`, may be null) and whether
/// that assignment's node requires a second factor (`signInPolicy.mfaRequired`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Target<'a> {
    /// The profile.
    pub profile: Option<&'a str>,
    /// The node's `identity.mfa.required`, combined along its path by core (R24).
    pub node: bool,
}

impl<'a> Target<'a> {
    /// A profile with no node requirement (the root profile, a path without an assignment).
    pub fn of(profile: Option<&'a str>) -> Self {
        Self { profile, node: false }
    }

    /// The assignment's profile and its node's requirement.
    pub fn assignment(assignment: &'a crate::core_client::LiveAssignment) -> Self {
        Self {
            profile: Some(assignment.profile_name.as_str()),
            node: assignment.node_mfa(),
        }
    }
}

/// C4 for `target` after `method` succeeded. The rule asks a factor when the method's rule asks
/// one for the profile, or (kn-dev spec p9/09 R27) the node requires one; it is satisfied as C4
/// states either way. `enrolled`: the user has a factor. `idp_amr`: the verified ID token's `amr`
/// (an `oidc` method only; `None` for any other method or a missing or non-array claim).
pub fn decide(method: &SignInMethod, target: Target<'_>, enrolled: bool, idp_amr: Option<&[String]>) -> Step {
    let profile = target.profile;
    if enrolled {
        return Step::Challenge;
    }
    // A rule that does not read is no rule a tenant could have saved: the schema checks it at
    // write. Read as `never` would open sign-in; read as `always` would lock it. The schema and
    // core's hook leave only the three values, so an unreadable rule is a platform fault: enrol.
    let rule: Rule = match serde_json::from_value(method.mfa.clone()) {
        Ok(rule) => rule,
        Err(_) => return Step::Enrol,
    };
    let required = target.node
        || match rule.required.as_str() {
            "always" => true,
            "profiles" => profile.is_some_and(|p| rule.profiles.iter().any(|n| n == p)),
            "never" | "" => false,
            _ => true,
        };
    if !required {
        return Step::Nothing { idp: Vec::new() };
    }
    if method.kind == crate::core_client::sign_in::OIDC_KIND && !rule.accept_amr.is_empty() {
        let mut matched: Vec<String> = Vec::new();
        for value in idp_amr.unwrap_or_default() {
            if rule.accept_amr.iter().any(|a| a == value) && !matched.contains(value) {
                matched.push(value.clone());
            }
        }
        if !matched.is_empty() {
            return Step::Nothing { idp: matched };
        }
    }
    Step::Enrol
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn method(kind: &str, mfa: serde_json::Value) -> SignInMethod {
        let mut m = SignInMethod::seeded_password();
        m.kind = kind.to_owned();
        m.mfa = mfa;
        m
    }

    fn amr(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| (*v).to_owned()).collect()
    }

    #[test]
    fn every_branch() {
        let never = method("password", json!({"required": "never"}));
        let always = method("password", json!({"required": "always"}));
        let profiles = method("password", json!({"required": "profiles", "profiles": ["Admins"]}));
        let accepting = method("oidc", json!({"required": "always", "acceptAmr": ["hwk", "mfa"]}));
        let nothing = Step::Nothing { idp: Vec::new() };
        // Step 1: an enrolled user is challenged, whatever the rule or the IdP says.
        assert_eq!(decide(&never, Target::of(None), true, None), Step::Challenge);
        assert_eq!(
            decide(&accepting, Target::of(None), true, Some(&amr(&["mfa"]))),
            Step::Challenge
        );
        // Step 2: always, and profiles with a matching profile.
        assert_eq!(decide(&always, Target::of(None), false, None), Step::Enrol);
        assert_eq!(decide(&profiles, Target::of(Some("Admins")), false, None), Step::Enrol);
        // A null profile never matches; another profile does not either.
        assert_eq!(decide(&profiles, Target::of(None), false, None), nothing);
        assert_eq!(
            decide(&profiles, Target::of(Some("Standard User")), false, None),
            nothing
        );
        // Step 3.
        assert_eq!(decide(&never, Target::of(Some("Admins")), false, None), nothing);
        // Not enrolled, `acceptAmr` matched: nothing, with the matched values.
        assert_eq!(
            decide(
                &accepting,
                Target::of(None),
                false,
                Some(&amr(&["pwd", "mfa", "hwk", "mfa"]))
            ),
            Step::Nothing {
                idp: amr(&["mfa", "hwk"])
            }
        );
        // Not matched, missing, or on a method that is not `oidc`: the enrolment.
        assert_eq!(
            decide(&accepting, Target::of(None), false, Some(&amr(&["pwd"]))),
            Step::Enrol
        );
        assert_eq!(decide(&accepting, Target::of(None), false, None), Step::Enrol);
        let password_accepting = method("password", json!({"required": "always", "acceptAmr": ["mfa"]}));
        assert_eq!(
            decide(&password_accepting, Target::of(None), false, Some(&amr(&["mfa"]))),
            Step::Enrol
        );
        // An unreadable rule fails closed.
        assert_eq!(
            decide(&method("password", json!("always")), Target::of(None), false, None),
            Step::Enrol
        );
        // Kn-dev spec p9/09 R27: a node that requires a factor asks one under a rule of `never`,
        // and the method's `acceptAmr` satisfies it as it satisfies the method's own rule.
        let node = Target {
            profile: Some("Standard User"),
            node: true,
        };
        assert_eq!(decide(&never, node, false, None), Step::Enrol);
        assert_eq!(decide(&never, node, true, None), Step::Challenge);
        let accepting_never = method("oidc", json!({"required": "never", "acceptAmr": ["hwk"]}));
        assert_eq!(
            decide(&accepting_never, node, false, Some(&amr(&["hwk"]))),
            Step::Nothing { idp: amr(&["hwk"]) }
        );
        assert_eq!(decide(&accepting_never, node, false, Some(&amr(&["pwd"]))), Step::Enrol);
    }
}
