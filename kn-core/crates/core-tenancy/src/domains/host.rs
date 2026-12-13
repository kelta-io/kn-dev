//! The host of a custom domain (kn-dev spec p9/10 R1, R2, C16): an ASCII DNS host name, folded to
//! lower case and otherwise taken as sent, and the hosts no tenant may hold.

/// The field codes of R1 and R2 (kn-protocol `errors.yaml` → constraints).
pub const INVALID_HOST: &str = "invalidHost";
/// See [`INVALID_HOST`].
pub const RESERVED_HOST: &str = "reservedHost";
/// A missing or empty host (R1).
pub const REQUIRED: &str = "required";

/// The longest host, in characters (R1).
pub const MAX_LENGTH: usize = 253;
/// The longest label.
pub const MAX_LABEL: usize = 63;
/// The most labels.
pub const MAX_LABELS: usize = 127;

/// The special-use names that are reserved with every host under them (RFC 6761, 6762, 7686).
/// `test` and `example` stay allowed: test stacks and docs use them, and no public CA issues
/// for them (R2).
pub const SPECIAL_USE: &[&str] = &["localhost", "local", "internal", "invalid", "arpa", "onion"];

/// Why a host was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// `400 required`: missing or empty.
    Required,
    /// `400 invalidHost`: not an ASCII DNS host name of R1's shape.
    Invalid,
    /// `400 reservedHost`: R2.
    Reserved,
}

impl Refusal {
    /// The field code.
    pub fn code(self) -> &'static str {
        match self {
            Refusal::Required => REQUIRED,
            Refusal::Invalid => INVALID_HOST,
            Refusal::Reserved => RESERVED_HOST,
        }
    }

    /// The error's detail.
    pub fn detail(self) -> &'static str {
        match self {
            Refusal::Required => "Field is required",
            Refusal::Invalid => {
                "The host must be an ASCII DNS host name (A-labels), without a port, a path or a trailing dot"
            }
            Refusal::Reserved => {
                "The host is reserved: a public suffix, a special-use name or one of the platform's own hosts"
            }
        }
    }
}

/// R1: the host folded to lower case, or why it is refused. Nothing but the case is normalized.
pub fn parse(raw: &str) -> Result<String, Refusal> {
    if raw.is_empty() {
        return Err(Refusal::Required);
    }
    if !raw.is_ascii() {
        return Err(Refusal::Invalid);
    }
    let host = raw.to_ascii_lowercase();
    if host.len() > MAX_LENGTH {
        return Err(Refusal::Invalid);
    }
    let labels: Vec<&str> = host.split('.').collect();
    if !(2..=MAX_LABELS).contains(&labels.len()) {
        return Err(Refusal::Invalid);
    }
    for label in &labels {
        if !label_ok(label) {
            return Err(Refusal::Invalid);
        }
    }
    let last = labels[labels.len() - 1];
    if !(last.bytes().all(|b| b.is_ascii_lowercase()) || last.starts_with("xn--")) {
        // Also refuses every IPv4 literal: its last label is digits.
        return Err(Refusal::Invalid);
    }
    Ok(host)
}

/// One label of R1: 1–63 of `a-z`, `0-9` and `-`, not starting or ending with `-`; an `xn--`
/// label a valid IDNA 2008 A-label; any other `??--` label refused (IDNA's reserved labels).
fn label_ok(label: &str) -> bool {
    if label.is_empty() || label.len() > MAX_LABEL {
        return false;
    }
    if !label
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return false;
    }
    if label.starts_with('-') || label.ends_with('-') {
        return false;
    }
    if let Some(encoded) = label.strip_prefix("xn--") {
        return a_label_ok(label, encoded);
    }
    label.get(2..4) != Some("--")
}

/// A valid A-label: its Punycode decodes to a label that is not plain ASCII, and UTS 46
/// (non-transitional, STD3 rules, hyphens checked) maps it back to exactly this label.
fn a_label_ok(label: &str, encoded: &str) -> bool {
    let Some(decoded) = idna::punycode::decode_to_string(encoded) else {
        return false;
    };
    if decoded.is_empty() || decoded.is_ascii() {
        return false;
    }
    matches!(idna::domain_to_ascii_strict(label), Ok(ascii) if ascii == label)
}

/// What R2 reserves beyond the special-use names and the Public Suffix List: the platform's own
/// hosts (the public base, the issuer base, `domains.routing-target`) and
/// `domains.reserved-suffixes`, each with every host under it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reserved {
    /// Hosts reserved with every host under them, lower case.
    pub suffixes: Vec<String>,
}

impl Reserved {
    /// The platform's hosts and the setting's entries; blanks are skipped, the rest folded.
    pub fn new<I, S>(suffixes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut suffixes: Vec<String> = suffixes
            .into_iter()
            .map(|s| s.as_ref().trim().trim_end_matches('.').to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        suffixes.sort();
        suffixes.dedup();
        Self { suffixes }
    }

    /// R2 for a host [`parse`] accepted.
    pub fn refuses(&self, host: &str) -> bool {
        under_any(host, SPECIAL_USE.iter().copied())
            || under_any(host, self.suffixes.iter().map(String::as_str))
            || is_public_suffix(host)
    }
}

/// Whether `host` is one of `names` or under one.
fn under_any<'a>(host: &str, mut names: impl Iterator<Item = &'a str>) -> bool {
    names.any(|name| host == name || host.strip_suffix(name).is_some_and(|rest| rest.ends_with('.')))
}

/// Whether `host` is itself a public suffix of the Public Suffix List, ICANN or private section
/// (`co.uk`, `github.io`). The default `*` rule does not count: an unknown TLD is no listed
/// suffix.
pub fn is_public_suffix(host: &str) -> bool {
    psl::suffix(host.as_bytes()).is_some_and(|suffix| suffix.is_known() && suffix.as_bytes() == host.as_bytes())
}

/// The host part of a URL's authority (`https://auth.example.com:8443/x` → `auth.example.com`),
/// lower case, for R2's platform hosts; `None` when it has none.
pub fn host_of_url(url: &str) -> Option<String> {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let host = if let Some(stripped) = authority.strip_prefix('[') {
        stripped.split(']').next()?
    } else {
        authority.split(':').next()?
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invalid(host: &str) {
        assert_eq!(parse(host), Err(Refusal::Invalid), "{host}");
    }

    /// R1: the labels' shape, the length and the last label.
    #[test]
    fn label_rules() {
        assert_eq!(
            parse("Portal.Customer.Example").as_deref(),
            Ok("portal.customer.example")
        );
        assert_eq!(parse("a-b.c0.example").as_deref(), Ok("a-b.c0.example"));
        invalid("localhost");
        invalid("trailing.example.test.");
        invalid("*.wild.example.test");
        invalid("port.example.test:443");
        invalid("https://scheme.example.test");
        invalid("path.example.test/app");
        invalid(&format!("{}.example.test", "a".repeat(64)));
        assert!(parse(&format!("{}.example.test", "a".repeat(63))).is_ok());
        invalid("-dash.example.test");
        invalid("dash-.example.test");
        invalid("under_score.example.test");
        invalid("bücher.example.test");
        invalid("space x.example.test");
        invalid("a..example.test");
        invalid("example.123");
        // 125 labels in 251 characters: within both bounds (128 labels never fit in 253).
        let long = format!("{}.test", ["a"; 124].join("."));
        assert!(long.len() <= MAX_LENGTH);
        assert!(parse(&long).is_ok());
        let too_long = format!("{}.example", ["abcdefghi"; 25].join("."));
        assert!(too_long.len() > MAX_LENGTH);
        invalid(&too_long);
    }

    /// R1: an `xn--` label must be a valid A-label.
    #[test]
    fn a_bad_a_label_is_refused() {
        // U+0080, a control character IDNA 2008 disallows.
        invalid("xn--a.bad.example.test");
        invalid("xn--.example.test");
        // Decodes to plain ASCII.
        invalid("xn--abc-.example.test");
        assert_eq!(parse("xn--bcher-kva.example").as_deref(), Ok("xn--bcher-kva.example"));
        assert_eq!(parse("shop.xn--p1ai").as_deref(), Ok("shop.xn--p1ai"), "an A-label TLD");
    }

    /// R1: IDNA 2008's reserved `??--` labels other than `xn--`.
    #[test]
    fn reserved_hyphen_labels_are_refused() {
        invalid("ab--cd.example.test");
        invalid("zz--x.example.test");
        assert!(
            parse("abc--d.example.test").is_ok(),
            "only the third and fourth characters"
        );
    }

    /// R1: missing or empty is `required`, not `invalidHost`.
    #[test]
    fn empty_is_required() {
        assert_eq!(parse(""), Err(Refusal::Required));
        assert_eq!(Refusal::Required.code(), "required");
    }

    /// R1: no IP literal, v4 or v6.
    #[test]
    fn ip_literals_are_refused() {
        invalid("192.0.2.10");
        invalid("[2001:db8::1]");
        invalid("2001:db8::1");
        invalid("::1");
    }

    /// R2: a reserved entry covers itself and every host under it, never a sibling that only
    /// ends with the same characters.
    #[test]
    fn reserved_suffixes_cover_subdomains() {
        let reserved = Reserved::new(["Kelta.Example.", "", "auth.platform.test"]);
        assert!(reserved.refuses("kelta.example"));
        assert!(reserved.refuses("a.b.kelta.example"));
        assert!(!reserved.refuses("notkelta.example"));
        assert!(reserved.refuses("auth.platform.test"));
        assert!(!reserved.refuses("platform.test"));
    }

    /// R2: the Public Suffix List's ICANN and private sections; a name under one is allowed.
    #[test]
    fn public_suffixes_from_both_sections() {
        let reserved = Reserved::default();
        assert!(reserved.refuses("co.uk"));
        assert!(reserved.refuses("github.io"));
        assert!(!reserved.refuses("customer.co.uk"));
        assert!(!reserved.refuses("someone.github.io"));
        assert!(!reserved.refuses("portal.customer.example"));
        assert!(!reserved.refuses("d1-run.domains.example.test"));
    }

    /// R2: the special-use names and every host under them; `test` and `example` stay allowed.
    #[test]
    fn special_use_names_are_reserved() {
        let reserved = Reserved::default();
        for host in [
            "printer.local",
            "a.internal",
            "x.invalid",
            "10.in-addr.arpa",
            "abc.onion",
            "a.localhost",
        ] {
            assert!(reserved.refuses(host), "{host}");
        }
        assert!(!reserved.refuses("shop.example"));
        assert!(!reserved.refuses("shop.test"));
    }

    /// R2: the routing target, like every platform host, is reserved with what is under it.
    #[test]
    fn the_routing_target_is_reserved() {
        let target = host_of_url("hosts.platform.example").unwrap();
        let reserved = Reserved::new([
            host_of_url("https://app.platform.example:8443/base").unwrap(),
            host_of_url("https://auth.platform.example/").unwrap(),
            target,
        ]);
        assert!(reserved.refuses("hosts.platform.example"));
        assert!(reserved.refuses("x.hosts.platform.example"));
        assert!(reserved.refuses("app.platform.example"));
        assert!(!reserved.refuses("platform.example"));
        assert_eq!(host_of_url("http://[::1]:80/"), Some("::1".to_owned()));
        assert_eq!(
            host_of_url("https://u:p@Host.Example/x").as_deref(),
            Some("host.example")
        );
    }
}
