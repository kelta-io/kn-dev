//! Verified email domains (kn-dev spec p9/09 R2, R15): a mail domain's shape and how it matches
//! an email. A security path: a node-bound identity provider speaks only for the `ACTIVE` domains
//! of its subtree, and this is the one match rule core and kn-identity share.
//!
//! A domain is a host of slice p9/10's R1 shape ([`crate::domains::host::parse`]: ASCII, A-labels,
//! lower case folded, at least two labels) and is refused when p9/10's R2 reserves it (a public
//! suffix, a special-use name, the platform's own hosts). It matches an email when it equals the
//! part after the email's **last** `@`, ASCII lower-cased: there is no subdomain match, and an
//! email that is not ASCII after its last `@` matches nothing (p5/07's `emailDomains` rule).
//! The proof is p9/10's ([`crate::domains::proof`]); neither proof stands in for the other (R11):
//! each row has its own token.

use crate::domains::host::{self, Refusal};

/// The longest email the discovery form reads (R21); longer is a miss.
pub const MAX_EMAIL: usize = 320;

/// R2: `raw` as a stored domain (folded to lower case), or why it is refused. The reserved list
/// is the caller's ([`crate::domains::host::Reserved`]), read from the platform settings.
pub fn parse(raw: &str) -> Result<String, Refusal> {
    host::parse(raw)
}

/// The domain of `email`: the part after its last `@`, ASCII lower-cased. `None` without an `@`,
/// with nothing after it, past [`MAX_EMAIL`] characters, or when that part is not ASCII.
pub fn domain_of(email: &str) -> Option<String> {
    if email.chars().count() > MAX_EMAIL {
        return None;
    }
    let (_, domain) = email.rsplit_once('@')?;
    if domain.is_empty() || !domain.is_ascii() {
        return None;
    }
    Some(domain.to_ascii_lowercase())
}

/// Whether the stored `domain` matches `email` (R2, R15): equality with [`domain_of`], never a
/// subdomain or a suffix.
pub fn matches(domain: &str, email: &str) -> bool {
    domain_of(email).is_some_and(|d| d == domain)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R2: a domain is a host of p9/10's R1 shape, folded to lower case.
    #[test]
    fn shape_is_the_host_rule() {
        assert_eq!(parse("Customer.Example").as_deref(), Ok("customer.example"));
        assert_eq!(parse("xn--bcher-kva.example").as_deref(), Ok("xn--bcher-kva.example"));
        for bad in [
            "localhost",
            "customer.example.",
            "*.customer.example",
            "user@customer.example",
            "customer.example:25",
            "192.0.2.10",
            "bücher.example",
            "under_score.example",
        ] {
            assert_eq!(parse(bad), Err(Refusal::Invalid), "{bad}");
        }
        assert_eq!(parse(""), Err(Refusal::Required));
    }

    /// R2, R15: the part after the last `@`, ASCII lower-cased, equals the domain; nothing else.
    #[test]
    fn matches_only_the_exact_domain() {
        assert!(matches("customer.example", "ada@customer.example"));
        assert!(matches("customer.example", "Ada@CUSTOMER.Example"));
        assert!(matches("customer.example", "\"a@b\"@customer.example"));
        assert!(
            !matches("customer.example", "ada@eu.customer.example"),
            "no subdomain match"
        );
        assert!(!matches("customer.example", "ada@customer.example.org"));
        assert!(!matches("customer.example", "ada@notcustomer.example"));
        assert!(!matches("customer.example", "customer.example"), "no @");
        assert!(!matches("customer.example", "ada@customer.example@other.example"));
        assert!(!matches("customer.example", "ada@"));
        let long = format!("{}@customer.example", "a".repeat(MAX_EMAIL));
        assert!(!matches("customer.example", &long), "past 320 characters");
        assert_eq!(domain_of("ada@Customer.Example").as_deref(), Some("customer.example"));
        assert_eq!(domain_of("ada@bücher.example"), None);
    }
}
