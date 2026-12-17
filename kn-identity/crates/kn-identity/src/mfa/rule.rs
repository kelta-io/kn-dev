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
    /// (`auth-method-mfa.v1` 1.2, kn-dev spec p10/14 R13) Broker `acr` values compared byte for byte.
    #[serde(default)]
    accept_acr: Vec<String>,
}

/// What the verified ID token of an `oidc` method says about the provider's own authentication:
/// its `amr` (kn-dev spec p5/05 C3) and its `acr` (kn-dev spec p10/14 R14).
#[derive(Clone, Copy, Debug, Default)]
pub struct Idp<'a> {
    /// The `amr` claim, when an array of strings.
    pub amr: Option<&'a [String]>,
    /// The `acr` claim, when a string.
    pub acr: Option<&'a str>,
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
        /// (kn-dev spec p10/14 R14) The ID token's `acr` equalled an `acceptAcr` value.
        acr_matched: bool,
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
pub fn decide(method: &SignInMethod, target: Target<'_>, enrolled: bool, idp: Idp<'_>) -> Step {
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
        return Step::Nothing {
            idp: Vec::new(),
            acr_matched: false,
        };
    }
    if method.kind == crate::core_client::sign_in::OIDC_KIND {
        let mut matched: Vec<String> = Vec::new();
        for value in idp.amr.unwrap_or_default() {
            if rule.accept_amr.iter().any(|a| a == value) && !matched.contains(value) {
                matched.push(value.clone());
            }
        }
        let acr_matched = idp.acr.is_some_and(|acr| rule.accept_acr.iter().any(|a| a == acr));
        if !matched.is_empty() || acr_matched {
            return Step::Nothing {
                idp: matched,
                acr_matched,
            };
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

    fn amr_only(values: &[String]) -> Idp<'_> {
        Idp {
            amr: Some(values),
            acr: None,
        }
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
        let nothing = Step::Nothing {
            idp: Vec::new(),
            acr_matched: false,
        };
        // Step 1: an enrolled user is challenged, whatever the rule or the IdP says.
        assert_eq!(decide(&never, Target::of(None), true, Idp::default()), Step::Challenge);
        assert_eq!(
            decide(&accepting, Target::of(None), true, amr_only(&amr(&["mfa"]))),
            Step::Challenge
        );
        // Step 2: always, and profiles with a matching profile.
        assert_eq!(decide(&always, Target::of(None), false, Idp::default()), Step::Enrol);
        assert_eq!(
            decide(&profiles, Target::of(Some("Admins")), false, Idp::default()),
            Step::Enrol
        );
        // A null profile never matches; another profile does not either.
        assert_eq!(decide(&profiles, Target::of(None), false, Idp::default()), nothing);
        assert_eq!(
            decide(&profiles, Target::of(Some("Standard User")), false, Idp::default()),
            nothing
        );
        // Step 3.
        assert_eq!(
            decide(&never, Target::of(Some("Admins")), false, Idp::default()),
            nothing
        );
        // Not enrolled, `acceptAmr` matched: nothing, with the matched values.
        assert_eq!(
            decide(
                &accepting,
                Target::of(None),
                false,
                amr_only(&amr(&["pwd", "mfa", "hwk", "mfa"]))
            ),
            Step::Nothing {
                idp: amr(&["mfa", "hwk"]),
                acr_matched: false,
            }
        );
        // Not matched, missing, or on a method that is not `oidc`: the enrolment.
        assert_eq!(
            decide(&accepting, Target::of(None), false, amr_only(&amr(&["pwd"]))),
            Step::Enrol
        );
        assert_eq!(decide(&accepting, Target::of(None), false, Idp::default()), Step::Enrol);
        let password_accepting = method("password", json!({"required": "always", "acceptAmr": ["mfa"]}));
        assert_eq!(
            decide(&password_accepting, Target::of(None), false, amr_only(&amr(&["mfa"]))),
            Step::Enrol
        );
        // An unreadable rule fails closed.
        assert_eq!(
            decide(
                &method("password", json!("always")),
                Target::of(None),
                false,
                Idp::default()
            ),
            Step::Enrol
        );
        // Kn-dev spec p9/09 R27: a node that requires a factor asks one under a rule of `never`,
        // and the method's `acceptAmr` satisfies it as it satisfies the method's own rule.
        let node = Target {
            profile: Some("Standard User"),
            node: true,
        };
        assert_eq!(decide(&never, node, false, Idp::default()), Step::Enrol);
        assert_eq!(decide(&never, node, true, Idp::default()), Step::Challenge);
        let accepting_never = method("oidc", json!({"required": "never", "acceptAmr": ["hwk"]}));
        assert_eq!(
            decide(&accepting_never, node, false, amr_only(&amr(&["hwk"]))),
            Step::Nothing {
                idp: amr(&["hwk"]),
                acr_matched: false
            }
        );
        assert_eq!(
            decide(&accepting_never, node, false, amr_only(&amr(&["pwd"]))),
            Step::Enrol
        );
    }

    /// Kn-dev spec p10/14 R13, R14: `acceptAcr` skips the enrolment of a user who is not enrolled,
    /// byte for byte; an enrolled user is always challenged; a `password` method ignores it.
    #[test]
    fn accept_acr() {
        let accepting = method("oidc", json!({"required": "always", "acceptAcr": ["urn:mfa", "loa3"]}));
        let acr = |value: &'static str| Idp {
            amr: None,
            acr: Some(value),
        };
        assert_eq!(
            decide(&accepting, Target::of(None), false, acr("loa3")),
            Step::Nothing {
                idp: Vec::new(),
                acr_matched: true
            }
        );
        // Byte for byte: no case folding, no trimming, no prefix match.
        for near in ["LOA3", "loa3 ", "loa", "urn:mfa:x", ""] {
            assert_eq!(
                decide(&accepting, Target::of(None), false, acr(near)),
                Step::Enrol,
                "{near}"
            );
        }
        assert_eq!(decide(&accepting, Target::of(None), false, Idp::default()), Step::Enrol);
        assert_eq!(decide(&accepting, Target::of(None), true, acr("loa3")), Step::Challenge);
        let password = method("password", json!({"required": "always", "acceptAcr": ["loa3"]}));
        assert_eq!(decide(&password, Target::of(None), false, acr("loa3")), Step::Enrol);
        // Either list satisfies a rule that holds both.
        let both = method(
            "oidc",
            json!({"required": "always", "acceptAmr": ["hwk"], "acceptAcr": ["loa3"]}),
        );
        let values = amr(&["hwk"]);
        assert_eq!(
            decide(&both, Target::of(None), false, amr_only(&values)),
            Step::Nothing {
                idp: amr(&["hwk"]),
                acr_matched: false
            }
        );
        // A node that requires a factor is satisfied by the recorded provider factor (R16).
        let node = Target {
            profile: None,
            node: true,
        };
        let never = method("oidc", json!({"required": "never", "acceptAcr": ["loa3"]}));
        assert_eq!(
            decide(&never, node, false, acr("loa3")),
            Step::Nothing {
                idp: Vec::new(),
                acr_matched: true
            }
        );
    }
}
