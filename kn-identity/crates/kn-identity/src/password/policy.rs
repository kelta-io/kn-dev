//! New-password rules (spec p1/09a → Passwords, C32): length, the bundled common-password list
//! (a whole-value match, ignoring case) and personal data. Today's messages are kept
//! (`PasswordPolicyService.java:134-188`).

use std::collections::HashSet;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use unicode_general_category::{GeneralCategory, get_general_category};

use crate::core_client::NodePasswordPolicy;
use crate::pages::copy::{Key, Message};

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
    /// `identity.password.required-character-classes` (kn-dev spec p5/04 C9).
    pub classes: Classes,
}

/// One class of `identity.password.required-character-classes`, by Unicode general category
/// (kn-dev spec p5/04 C9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CharacterClass {
    /// `Lu`.
    Uppercase,
    /// `Ll`.
    Lowercase,
    /// `Nd`.
    Digit,
    /// Not a letter (`L*`) and not a number (`N*`): spaces and marks (`M*`) count.
    Symbol,
}

impl CharacterClass {
    /// Every class, in the order the messages list them.
    pub const ALL: [Self; 4] = [Self::Uppercase, Self::Lowercase, Self::Digit, Self::Symbol];

    fn bit(self) -> u8 {
        1 << self as u8
    }

    /// Whether `c` is of this class. `Lo`, `Lm` and `Lt` letters are neither upper- nor
    /// lowercase; nothing is normalized.
    pub fn holds(self, c: char) -> bool {
        use GeneralCategory as G;
        let category = get_general_category(c);
        match self {
            Self::Uppercase => category == G::UppercaseLetter,
            Self::Lowercase => category == G::LowercaseLetter,
            Self::Digit => category == G::DecimalNumber,
            Self::Symbol => !matches!(
                category,
                G::UppercaseLetter
                    | G::LowercaseLetter
                    | G::TitlecaseLetter
                    | G::ModifierLetter
                    | G::OtherLetter
                    | G::DecimalNumber
                    | G::LetterNumber
                    | G::OtherNumber
            ),
        }
    }

    fn message(self) -> Key {
        match self {
            Self::Uppercase => NO_UPPERCASE,
            Self::Lowercase => NO_LOWERCASE,
            Self::Digit => NO_DIGIT,
            Self::Symbol => NO_SYMBOL,
        }
    }
}

/// The set of required classes (a value, so [`Rules`] stays `Copy`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Classes(u8);

impl Classes {
    /// The set of `list`.
    pub fn of(list: &[CharacterClass]) -> Self {
        Self(list.iter().fold(0, |set, class| set | class.bit()))
    }

    /// Whether `class` is required.
    pub fn contains(self, class: CharacterClass) -> bool {
        self.0 & class.bit() != 0
    }
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            min_length: 15,
            max_length: 128,
            dictionary_check: true,
            personal_data_check: true,
            classes: Classes::default(),
        }
    }
}

/// Kn-dev spec p9/09 R29: the strictest combination of two password policies: the larger
/// `minLength` and `historyDepth`, the union of the classes, each check when either asks it, and
/// the smaller non-zero `maxAgeDays` (0 when both are 0).
pub fn strictest_node(a: &NodePasswordPolicy, b: &NodePasswordPolicy) -> NodePasswordPolicy {
    let mut classes = a.required_character_classes.clone();
    for class in &b.required_character_classes {
        if !classes.contains(class) {
            classes.push(*class);
        }
    }
    NodePasswordPolicy {
        min_length: a.min_length.max(b.min_length),
        required_character_classes: classes,
        history_depth: a.history_depth.max(b.history_depth),
        max_age_days: shortest_age(a.max_age_days, b.max_age_days),
        dictionary_check: a.dictionary_check || b.dictionary_check,
        personal_data_check: a.personal_data_check || b.personal_data_check,
    }
}

/// The smaller non-zero of two maximum ages in days (0: never expires); 0 when both are 0.
pub fn shortest_age(a: u32, b: u32) -> u32 {
    match (a, b) {
        (0, other) | (other, 0) => other,
        (a, b) => a.min(b),
    }
}

/// Kn-dev spec p9/09 R29: the node policies of `live`, the user's live assignments (each combined
/// by core along its node's path, R25). An assignment core answered no policy for takes the
/// tenant's, which the caller already holds.
pub fn node_policies(live: &[crate::core_client::LiveAssignment]) -> Vec<&NodePasswordPolicy> {
    live.iter()
        .filter_map(|a| a.sign_in_policy.as_ref()?.password.as_ref())
        .collect()
}

/// Kn-dev spec p9/09 R29: `rules` tightened by every policy of `nodes`: the larger minimum
/// length, each check when any asks it, and every class any requires. The maximum length stays
/// the tenant's.
pub fn tightened(mut rules: Rules, nodes: &[&NodePasswordPolicy]) -> Rules {
    let mut classes: Vec<CharacterClass> = CharacterClass::ALL
        .into_iter()
        .filter(|class| rules.classes.contains(*class))
        .collect();
    for node in nodes {
        rules.min_length = rules
            .min_length
            .max(usize::try_from(node.min_length).unwrap_or(usize::MAX));
        rules.dictionary_check |= node.dictionary_check;
        rules.personal_data_check |= node.personal_data_check;
        classes.extend(node.required_character_classes.iter().copied());
    }
    rules.classes = Classes::of(&classes);
    rules
}

/// Kn-dev spec p9/09 R29: `depth` deepened by every policy of `nodes`.
pub fn deepest(depth: u32, nodes: &[&NodePasswordPolicy]) -> u32 {
    nodes.iter().map(|n| n.history_depth).fold(depth, u32::max)
}

/// Kn-dev spec p9/09 R29: the history depth a person's node policies ask beyond the tenant's,
/// recorded on the credential at each set so the tenant's prune keeps it: the deepest of the
/// non-root assignments' policies (a root assignment's is the tenant's own), `None` with none.
pub fn node_depth(tenant: uuid::Uuid, live: &[crate::core_client::LiveAssignment]) -> Option<u32> {
    live.iter()
        .filter(|a| a.org_node_id != tenant)
        .filter_map(|a| a.sign_in_policy.as_ref()?.password.as_ref())
        .map(|p| p.history_depth)
        .max()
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

/// The copy key of a password shorter than the minimum (`{min}`).
pub const TOO_SHORT: Key = Key("module.kn-identity.password.too-short");
/// The copy key of a password longer than the maximum (`{max}`).
pub const TOO_LONG: Key = Key("module.kn-identity.password.too-long");
/// The copy key of a listed password.
pub const TOO_COMMON: Key = Key("module.kn-identity.password.too-common");
/// The copy key of a password holding the user's name or email.
pub const PERSONAL_DATA: Key = Key("module.kn-identity.password.personal-data");
/// The copy key of a password without an uppercase letter (kn-dev spec p5/04 C9).
pub const NO_UPPERCASE: Key = Key("module.kn-identity.password.needs-uppercase");
/// The copy key of a password without a lowercase letter.
pub const NO_LOWERCASE: Key = Key("module.kn-identity.password.needs-lowercase");
/// The copy key of a password without a digit.
pub const NO_DIGIT: Key = Key("module.kn-identity.password.needs-digit");
/// The copy key of a password without a special character.
pub const NO_SYMBOL: Key = Key("module.kn-identity.password.needs-symbol");

/// Every rule `password` fails, as copy keys with their values (a page shows the tenant's text,
/// an API error the packaged `en` one: [`Message::en`]); empty when it passes.
pub fn violations(rules: &Rules, password: &str, email: &str, display_name: &str) -> Vec<Message> {
    let mut violations = Vec::new();
    let length = password.chars().count();
    if length < rules.min_length {
        violations.push(Message::with(TOO_SHORT, vec![("min", rules.min_length.to_string())]));
    }
    if length > rules.max_length {
        violations.push(Message::with(TOO_LONG, vec![("max", rules.max_length.to_string())]));
    }
    let lower = password.to_lowercase();
    if rules.dictionary_check && common_passwords().contains(&lower) {
        violations.push(TOO_COMMON.into());
    }
    if rules.personal_data_check
        && personal_segments(email, display_name)
            .iter()
            .any(|segment| lower.contains(segment.as_str()))
    {
        violations.push(PERSONAL_DATA.into());
    }
    for class in CharacterClass::ALL {
        if rules.classes.contains(class) && !password.chars().any(|c| class.holds(c)) {
            violations.push(class.message().into());
        }
    }
    violations
}

/// [`violations`] in today's `en` words.
pub fn violation_texts(rules: &Rules, password: &str, email: &str, display_name: &str) -> Vec<String> {
    violations(rules, password, email, display_name)
        .iter()
        .map(Message::en)
        .collect()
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
            violation_texts(&rules, "Password1", "a@x.test", "A"),
            ["Password is too common"]
        );
        assert!(violation_texts(&rules, "correct password horse battery", "a@x.test", "A").is_empty());
    }

    #[test]
    fn length_bounds() {
        let rules = Rules::default();
        assert_eq!(
            violation_texts(&rules, "fourteen-chars", "a@x.test", "A"),
            ["Password must be at least 15 characters"]
        );
        assert!(violation_texts(&rules, "fifteen-chars-x", "a@x.test", "A").is_empty());
        assert_eq!(violation_texts(&rules, &"z".repeat(129), "a@x.test", "A").len(), 1);
    }

    #[test]
    fn personal_data() {
        let rules = Rules::default();
        assert_eq!(
            violation_texts(&rules, "my-name-is-jordan-smith", "jordan.smith@x.test", "Jordan Smith"),
            ["Password must not contain your name or email"]
        );
        // Segments under 3 characters are ignored.
        assert!(violation_texts(&rules, "lorem ipsum dolor jo", "jo@x.test", "Jo").is_empty());
    }

    /// kn-dev spec p5/04 C9: Unicode general categories, no normalization.
    #[test]
    fn character_classes_follow_unicode_categories() {
        use CharacterClass::*;
        assert!(Uppercase.holds('A') && Uppercase.holds('Ä') && Uppercase.holds('Ω'));
        assert!(Lowercase.holds('a') && Lowercase.holds('ß') && Lowercase.holds('ω'));
        assert!(Digit.holds('7') && Digit.holds('٣'));
        // Lo, Lm and Lt are neither upper- nor lowercase, and not symbols.
        for c in ['字', 'ʰ', 'ǅ'] {
            assert!(!Uppercase.holds(c) && !Lowercase.holds(c) && !Symbol.holds(c), "{c}");
        }
        // A space, punctuation and a combining mark are symbols; a letter number is not.
        for c in [' ', '!', '€', '\u{0301}'] {
            assert!(Symbol.holds(c), "{c:?}");
        }
        assert!(!Symbol.holds('Ⅻ') && !Digit.holds('Ⅻ'));
    }

    #[test]
    fn each_missing_class_is_one_message() {
        let rules = Rules {
            min_length: 1,
            dictionary_check: false,
            personal_data_check: false,
            classes: Classes::of(&CharacterClass::ALL),
            ..Rules::default()
        };
        assert_eq!(
            violation_texts(&rules, "abc", "", ""),
            [
                "Password must contain at least one uppercase letter",
                "Password must contain at least one digit",
                "Password must contain at least one special character",
            ]
        );
        assert!(violation_texts(&rules, "aB3 ", "", "").is_empty());
        let none = Rules {
            classes: Classes::default(),
            ..rules
        };
        assert!(violation_texts(&none, "abc", "", "").is_empty());
    }

    fn node(
        min: u32,
        classes: &[CharacterClass],
        depth: u32,
        age: u32,
        dictionary: bool,
        personal: bool,
    ) -> NodePasswordPolicy {
        NodePasswordPolicy {
            min_length: min,
            required_character_classes: classes.to_vec(),
            history_depth: depth,
            max_age_days: age,
            dictionary_check: dictionary,
            personal_data_check: personal,
        }
    }

    /// Kn-dev spec p9/09 R29: the largest `minLength` and `historyDepth`, the union of the
    /// classes, each check when any asks it, and the smallest non-zero `maxAgeDays`.
    #[test]
    fn strictest_combination() {
        use CharacterClass::{Digit, Symbol, Uppercase};
        let a = node(14, &[Uppercase], 3, 90, false, true);
        let b = node(20, &[Digit, Uppercase], 8, 0, true, false);
        let both = strictest_node(&a, &b);
        assert_eq!(both.min_length, 20);
        assert_eq!(both.history_depth, 8);
        assert_eq!(both.max_age_days, 90, "0 never expires: the other age wins");
        assert!(both.dictionary_check && both.personal_data_check);
        assert_eq!(both.required_character_classes, vec![Uppercase, Digit]);
        assert_eq!(shortest_age(0, 0), 0);
        assert_eq!(shortest_age(30, 90), 30);
        // The tenant's rules tightened by every node's; the maximum length stays the tenant's.
        let tenant = Rules {
            min_length: 15,
            max_length: 64,
            dictionary_check: false,
            personal_data_check: false,
            classes: Classes::of(&[Symbol]),
        };
        let c = node(12, &[], 1, 0, false, false);
        let rules = tightened(tenant, &[&a, &b, &c]);
        assert_eq!(rules.min_length, 20);
        assert_eq!(rules.max_length, 64);
        assert!(rules.dictionary_check && rules.personal_data_check);
        for class in [Uppercase, Digit, Symbol] {
            assert!(rules.classes.contains(class), "{class:?}");
        }
        assert!(!rules.classes.contains(CharacterClass::Lowercase));
        assert_eq!(deepest(3, &[&a, &b, &c]), 8);
        assert_eq!(deepest(12, &[&a]), 12, "a node never lowers the tenant's depth");
        // No live assignment: the tenant's.
        assert_eq!(tightened(tenant, &[]), tenant);
        assert_eq!(deepest(3, &[]), 3);
    }
}
