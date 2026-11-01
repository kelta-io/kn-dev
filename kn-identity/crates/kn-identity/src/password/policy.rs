//! New-password rules (spec p1/09a → Passwords, C32): length, the bundled common-password list
//! (a whole-value match, ignoring case) and personal data. Today's messages are kept
//! (`PasswordPolicyService.java:134-188`).

use std::collections::HashSet;
use std::sync::OnceLock;

/// The bundled list (`data/common-passwords.txt`): data of the package, not a setting.
pub const COMMON_PASSWORDS: &str = include_str!("../../data/common-passwords.txt");

/// The rules of one context (`identity.password.*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rules {
    /// The shortest password, in characters.
    pub min_length: usize,
    /// The longest password, in characters.
    pub max_length: usize,
    /// Refuse a listed password.
    pub dictionary_check: bool,
    /// Refuse a password holding part of the email or name.
    pub personal_data_check: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            min_length: 15,
            max_length: 128,
            dictionary_check: true,
            personal_data_check: true,
        }
    }
}

/// The list, lower-cased, read once.
pub fn common_passwords() -> &'static HashSet<String> {
    static LIST: OnceLock<HashSet<String>> = OnceLock::new();
    LIST.get_or_init(|| {
        COMMON_PASSWORDS
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with("# ") && *line != "#")
            .map(str::to_lowercase)
            .collect()
    })
}

/// The segments of at least 3 characters of the email's local part (split on `.`, `+`, `_`,
/// `-`) and of the display name (split on whitespace and the same marks), lower-cased.
fn personal_segments(email: &str, display_name: &str) -> Vec<String> {
    let local = email.split('@').next().unwrap_or_default();
    local
        .split(['.', '+', '_', '-'])
        .chain(display_name.split(|c: char| c.is_whitespace() || matches!(c, '.' | '+' | '_' | '-')))
        .map(str::to_lowercase)
        .filter(|s| s.chars().count() >= 3)
        .collect()
}

/// Every rule `password` fails, in today's words; empty when it passes.
pub fn violations(rules: &Rules, password: &str, email: &str, display_name: &str) -> Vec<String> {
    let mut violations = Vec::new();
    let length = password.chars().count();
    if length < rules.min_length {
        violations.push(format!("Password must be at least {} characters", rules.min_length));
    }
    if length > rules.max_length {
        violations.push(format!("Password must be at most {} characters", rules.max_length));
    }
    let lower = password.to_lowercase();
    if rules.dictionary_check && common_passwords().contains(&lower) {
        violations.push("Password is too common".to_owned());
    }
    if rules.personal_data_check
        && personal_segments(email, display_name)
            .iter()
            .any(|segment| lower.contains(segment.as_str()))
    {
        violations.push("Password must not contain your name or email".to_owned());
    }
    violations
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_list_has_at_least_10000_entries() {
        assert!(common_passwords().len() >= 10_000, "{}", common_passwords().len());
        assert!(common_passwords().contains("password"));
    }

    /// C32: the whole value, ignoring case; a passphrase holding a listed word passes.
    #[test]
    fn dictionary_is_a_whole_value_match() {
        let rules = Rules {
            min_length: 8,
            ..Rules::default()
        };
        assert_eq!(
            violations(&rules, "Password1", "a@x.test", "A"),
            ["Password is too common"]
        );
        assert!(violations(&rules, "correct password horse battery", "a@x.test", "A").is_empty());
    }

    #[test]
    fn length_bounds() {
        let rules = Rules::default();
        assert_eq!(
            violations(&rules, "fourteen-chars", "a@x.test", "A"),
            ["Password must be at least 15 characters"]
        );
        assert!(violations(&rules, "fifteen-chars-x", "a@x.test", "A").is_empty());
        assert_eq!(violations(&rules, &"z".repeat(129), "a@x.test", "A").len(), 1);
    }

    #[test]
    fn personal_data() {
        let rules = Rules::default();
        assert_eq!(
            violations(&rules, "my-name-is-jordan-smith", "jordan.smith@x.test", "Jordan Smith"),
            ["Password must not contain your name or email"]
        );
        // Segments under 3 characters are ignored.
        assert!(violations(&rules, "lorem ipsum dolor jo", "jo@x.test", "Jo").is_empty());
    }
}
