//! The error names of the step (R14) and the status mapping of a provider's answer.

/// Every name the tool raises, catchable by a flow's `Catch`.
pub const NAMES: [&str; 17] = [
    "Llm.Unavailable",
    "Llm.RateLimited",
    "Llm.Refused",
    "Llm.CredentialUnavailable",
    "Llm.DestinationBlocked",
    "Llm.ResponseTooLarge",
    "Llm.InvalidResponse",
    "Llm.OutputInvalid",
    "Llm.OutputTruncated",
    "Llm.Blocked",
    "Llm.Disabled",
    "Llm.BudgetExceeded",
    "Llm.LimitExceeded",
    "Llm.PromptRetired",
    "Llm.ReplayMiss",
    "Llm.Rejected",
    "Llm.ReviewRequired",
];

/// The error a provider's HTTP status maps to (R12: a redirect is `Unavailable`; R14).
/// `None` for a `2xx`.
#[must_use]
pub fn of_status(status: u16) -> Option<&'static str> {
    match status {
        200..=299 => None,
        429 => Some("Llm.RateLimited"),
        300..=399 | 500..=599 => Some("Llm.Unavailable"),
        _ => Some("Llm.Refused"),
    }
}

/// The `cause` of a refusal by status: the class only, never the body (R14).
#[must_use]
pub fn status_cause(status: u16) -> &'static str {
    match status {
        300..=399 => "redirect",
        400..=499 => "4xx",
        500..=599 => "5xx",
        _ => "status",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_to_name() {
        assert_eq!(of_status(200), None);
        assert_eq!(of_status(301), Some("Llm.Unavailable"));
        assert_eq!(of_status(429), Some("Llm.RateLimited"));
        assert_eq!(of_status(400), Some("Llm.Refused"));
        assert_eq!(of_status(401), Some("Llm.Refused"));
        assert_eq!(of_status(503), Some("Llm.Unavailable"));
        assert_eq!(status_cause(302), "redirect");
        assert_eq!(status_cause(404), "4xx");
        assert!(NAMES.iter().all(|n| n.starts_with("Llm.")));
    }
}
