//! The regular expressions of a view's schemas (kn-dev spec p8/37 R17b). A view's author writes
//! them, so both what they hold and the work of compiling them are bounded.

use std::cell::RefCell;
use std::collections::BTreeMap;

use regex::{Regex, RegexBuilder};

/// The largest compiled form of one pattern.
pub const MAX_PATTERN_BYTES: usize = 1 << 20;
/// What the patterns of one [`Patterns`] take together at most.
pub const MAX_TOTAL_PATTERN_BYTES: usize = 8 << 20;
/// The sizes a pattern is compiled within, the smallest that holds it first: `regex` does not tell
/// a compiled pattern's size, so it is counted by the size it was given.
const PATTERN_SIZES: [usize; 4] = [16 << 10, 64 << 10, 256 << 10, MAX_PATTERN_BYTES];

/// `pattern` compiled within `limit` bytes, and the matcher's own tables within as many.
fn compiled(pattern: &str, limit: usize) -> Result<Regex, regex::Error> {
    RegexBuilder::new(pattern)
        .size_limit(limit)
        .dfa_size_limit(limit)
        .build()
}

/// `pattern` compiled within [`MAX_PATTERN_BYTES`].
pub fn bounded_regex(pattern: &str) -> Option<Regex> {
    compiled(pattern, MAX_PATTERN_BYTES).ok()
}

/// The compiled patterns of one UI core session, or of one check of a view, dropped with it:
/// nothing of them outlives it.
#[derive(Default)]
pub struct Patterns(RefCell<Held>);

#[derive(Default)]
struct Held {
    /// By pattern text; `None` for one that does not compile or is over a bound.
    compiled: BTreeMap<String, Option<Regex>>,
    /// The bytes counted: every pattern's text, and the largest size it was compiled within,
    /// also when it did not fit, since compiling it took that work.
    bytes: usize,
}

impl Patterns {
    /// Whether `pattern` (a JSON Schema `pattern`, unanchored) matches; a pattern that does not
    /// compile, or is over either bound, matches nothing.
    pub fn matches(&self, pattern: &str, value: &str) -> bool {
        let mut held = self.0.borrow_mut();
        if let Some(known) = held.compiled.get(pattern) {
            return known.as_ref().is_some_and(|regex| regex.is_match(value));
        }
        let left = MAX_TOTAL_PATTERN_BYTES.saturating_sub(held.bytes);
        let Some(left) = left.checked_sub(pattern.len()) else {
            return false;
        };
        let (mut found, mut counted) = (None, 0);
        for size in PATTERN_SIZES.into_iter().take_while(|size| *size <= left) {
            match compiled(pattern, size) {
                Ok(regex) => {
                    (found, counted) = (Some(regex), size);
                    break;
                }
                Err(regex::Error::CompiledTooBig(_)) => counted = size,
                Err(_) => break,
            }
        }
        let matches = found.as_ref().is_some_and(|regex| regex.is_match(value));
        held.bytes += pattern.len() + counted;
        held.compiled.insert(pattern.to_owned(), found);
        matches
    }

    /// How many patterns are held, those that match nothing included.
    pub fn len(&self) -> usize {
        self.0.borrow().compiled.len()
    }

    /// Whether none is held.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The bytes counted for them, at most [`MAX_TOTAL_PATTERN_BYTES`].
    pub fn bytes(&self) -> usize {
        self.0.borrow().bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kn-dev spec p8/37 R17b: patterns too large to compile are counted by the work they took, so
    /// a view full of them is checked in bounded time.
    #[test]
    fn a_refused_pattern_is_counted() {
        let patterns = Patterns::default();
        for n in 0..1000 {
            assert!(!patterns.matches(&format!(r"^(\w{{1000}}{n})?$"), ""));
        }
        assert!(patterns.bytes() <= MAX_TOTAL_PATTERN_BYTES);
        assert!(!patterns.matches("^a$", "a") || patterns.bytes() < MAX_TOTAL_PATTERN_BYTES);
        let small = Patterns::default();
        assert!(!small.matches("(", "(") && small.bytes() == 1, "no work to count");
    }
}
