//! New-password rules (spec p1/09a → Passwords, C32): length, the bundled common-password list
//! (a whole-value match, ignoring case) and personal data. Today's messages are kept
//! (`PasswordPolicyService.java:134-188`).

use std::collections::HashSet;
use std::sync::OnceLock;

use serde::Deserialize;
use unicode_general_category::{GeneralCategory, get_general_category};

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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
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
    const ALL: [Self; 4] = [Self::Uppercase, Self::Lowercase, Self::Digit, Self::Symbol];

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
}
