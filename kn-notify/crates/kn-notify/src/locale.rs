//! Locale matching preserves authored variants while comparing tags case-insensitively.
use std::collections::BTreeMap;

/// A malformed send locale or corrupt/ambiguous Core variant response.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Send locale is outside the approved BCP 47 subset.
    #[error("Invalid locale tag")]
    InvalidRequested,
    /// Stored variants must use the same narrow grammar.
    #[error("Invalid template variant locale")]
    InvalidVariant,
    /// Core's case-insensitive uniqueness invariant was violated.
    #[error("Ambiguous template variant locale")]
    AmbiguousVariant,
}

/// Normalizes comparison only: ASCII lower-case and `_` as `-`. Stored spelling is untouched.
pub fn normalize(locale: &str) -> Option<String> {
    if locale.len() > 35 || !locale.is_ascii() {
        return None;
    }
    let normalized = locale.replace('_', "-").to_ascii_lowercase();
    let mut parts = normalized.split('-');
    let language = parts.next()?;
    if !(2..=3).contains(&language.len()) || !language.bytes().all(|byte| byte.is_ascii_lowercase())
    {
        return None;
    }
    if !parts.all(|part| {
        (2..=8).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_alphanumeric())
    }) {
        return None;
    }
    Some(normalized)
}

/// At most three normalized comparison candidates sent to Core; order is significant.
pub fn candidates(
    requested: Option<&str>,
    tenant_default: &str,
    module_default: &str,
) -> Result<Vec<String>, Error> {
    let first = match requested {
        Some(locale) => Some(normalize(locale).ok_or(Error::InvalidRequested)?),
        None => normalize(tenant_default),
    };
    let mut result = Vec::with_capacity(3);
    if let Some(first) = first {
        let primary = first.split('-').next().unwrap_or_default().to_owned();
        result.push(first);
        if !result.contains(&primary) {
            result.push(primary);
        }
    }
    if let Some(default) = normalize(module_default)
        && !result.contains(&default)
    {
        result.push(default);
    }
    Ok(result)
}

/// Chooses send/tenant locale, its primary language, then exactly the configured default.
/// The returned value is the original stored locale spelling, suitable for the message log.
pub fn choose<'a>(
    available: impl IntoIterator<Item = &'a str>,
    requested: Option<&str>,
    tenant_default: &str,
    module_default: &str,
) -> Result<Option<&'a str>, Error> {
    let mut variants = BTreeMap::new();
    for authored in available {
        let normalized = normalize(authored).ok_or(Error::InvalidVariant)?;
        if variants.insert(normalized, authored).is_some() {
            return Err(Error::AmbiguousVariant);
        }
    }
    for candidate in candidates(requested, tenant_default, module_default)? {
        if let Some(locale) = variants.get(&candidate) {
            return Ok(Some(*locale));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wire_candidates_are_deduplicated_and_never_exceed_three() {
        assert_eq!(
            candidates(Some("de_CH"), "fr", "en"),
            Ok(vec!["de-ch".into(), "de".into(), "en".into()])
        );
        assert_eq!(
            candidates(Some("en_US"), "de", "en"),
            Ok(vec!["en-us".into(), "en".into()])
        );
        assert_eq!(candidates(None, "en", "en"), Ok(vec!["en".into()]));
    }
    #[test]
    fn exact_matches_ignore_case_and_underscore_but_preserve_authored_case() {
        assert_eq!(
            choose(["en-US", "en", "de"], Some("EN_us"), "de_CH", "en"),
            Ok(Some("en-US"))
        );
        assert_eq!(
            choose(["de-CH", "en"], None, "de_CH", "en"),
            Ok(Some("de-CH"))
        );
    }
    #[test]
    fn requested_primary_then_exact_module_default_are_the_only_fallbacks() {
        assert_eq!(
            choose(["de", "en"], Some("de-CH"), "fr", "en"),
            Ok(Some("de"))
        );
        assert_eq!(
            choose(["en", "zh-Hant"], Some("zh-Hant-HK"), "fr", "en"),
            Ok(Some("en"))
        );
        assert_eq!(choose(["de", "fr"], Some("es-MX"), "de", "fr-CA"), Ok(None));
    }
    #[test]
    fn missing_variants_and_invalid_tenant_default_do_not_fabricate_a_locale() {
        assert_eq!(choose([], Some("en"), "de", "en"), Ok(None));
        assert_eq!(choose(["en"], None, "not a locale", "en"), Ok(Some("en")));
        assert_eq!(choose(["fr"], None, "not a locale", "en"), Ok(None));
    }
    #[test]
    fn malformed_or_ambiguous_variants_are_not_chosen_arbitrarily() {
        assert_eq!(
            choose(["en-US", "en-us"], Some("en"), "en", "en"),
            Err(Error::AmbiguousVariant)
        );
        assert_eq!(
            choose(["en-x"], Some("en"), "en", "en"),
            Err(Error::InvalidVariant)
        );
        assert_eq!(
            choose(["en"], Some("en--US"), "en", "en"),
            Err(Error::InvalidRequested)
        );
        for invalid in [
            "",
            "e",
            "english",
            "en x",
            "en-US!",
            "éé",
            "en-123456789",
            "en-",
        ] {
            assert!(normalize(invalid).is_none(), "{invalid}");
        }
    }
}
