//! The icon set's names (kn-dev spec p8/14 R3): kn-protocol `ui/icons/icon-names.json`, every
//! name, alias and `flag:<code>` of `icon-set.json`, embedded one per line by the build script.
//! kn-core's write check, the view props check (R5) and kn-ui-core all read this one list.

use std::sync::LazyLock;

/// The longest icon name (spec p2/22's limit).
pub const MAX_LENGTH: usize = 50;

/// Every valid name, sorted.
static NAMES: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut names: Vec<&'static str> = include_str!(concat!(env!("OUT_DIR"), "/icon-names.txt"))
        .split('\n')
        .filter(|name| !name.is_empty())
        .collect();
    names.sort_unstable();
    names
});

/// R3's grammar: `^(?:[a-z0-9]+(?:-[a-z0-9]+)*|flag:[a-z]{2})$`, at most 50 characters.
pub fn is_well_formed(name: &str) -> bool {
    if name.len() > MAX_LENGTH {
        return false;
    }
    if let Some(code) = name.strip_prefix("flag:") {
        return code.len() == 2 && code.bytes().all(|b| b.is_ascii_lowercase());
    }
    !name.is_empty()
        && name
            .split('-')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

/// Whether `name` is an icon of the set (R3): a name or alias of `icon-set.json`, or `flag:<code>`
/// with a listed code.
pub fn is_valid(name: &str) -> bool {
    is_well_formed(name) && NAMES.binary_search(&name).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_read() {
        assert!(NAMES.len() > 2000, "{}", NAMES.len());
        assert!(
            NAMES.iter().all(|name| is_well_formed(name)),
            "every listed name is well formed"
        );
        assert!(is_valid("house") && is_valid("flag:de") && !is_valid("flag:zz") && !is_valid("House"));
    }
}
