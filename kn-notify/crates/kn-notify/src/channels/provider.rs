//! Provider choice with a breaker per provider (kn-dev spec p10/13 R4, R5, R7).
//!
//! One attempt is carried by exactly one provider: the first enabled one of the channel, by
//! `priority` then `name`, whose breaker is not open. A provider-class failure counts against its
//! breaker and the **next attempt** goes to the next provider; a recipient-class failure is
//! terminal and never fails over. The breaker is per process and per tenant, as spec p8/01 R27's
//! tenant-database breaker is: it opens after `notify.provider.breaker-failures` consecutive
//! provider-class failures and half-opens after `notify.provider.breaker-seconds`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::{Config, Provider};

/// How an attempt ended, by who is to blame (R5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The provider accepted the message.
    Accepted,
    /// The provider is at fault (connect, timeout, `5xx`, a rejected credential, a connector's
    /// `Connector.Unavailable`): counts against the breaker, the next attempt tries the next one.
    ProviderFailure,
    /// The recipient is at fault (an invalid number or token): terminal `FAILED`
    /// `RECIPIENT_REJECTED`, no failover.
    RecipientRejected,
}

impl Outcome {
    /// The last error code of a failed delivery, if the outcome ends it (R5, R44).
    pub fn terminal_code(self) -> Option<&'static str> {
        match self {
            Self::RecipientRejected => Some("RECIPIENT_REJECTED"),
            _ => None,
        }
    }
}

/// One provider's breaker state.
#[derive(Clone, Copy, Debug, Default)]
struct State {
    failures: u32,
    opened_at: Option<Instant>,
}

/// The breakers of one process: tenant and provider name to state.
#[derive(Debug, Default)]
pub struct Breakers {
    states: Mutex<HashMap<(uuid::Uuid, String), State>>,
}

/// The breaker's two settings (R7).
#[derive(Clone, Copy, Debug)]
pub struct BreakerSettings {
    /// Consecutive provider-class failures that open it.
    pub failures: u32,
    /// How long it stays open before one probe is let through.
    pub open_for: Duration,
}

impl Default for BreakerSettings {
    fn default() -> Self {
        Self {
            failures: 5,
            open_for: Duration::from_secs(60),
        }
    }
}

impl Breakers {
    /// Whether the provider may carry an attempt at `now`: closed, or open for longer than
    /// `open_for` (half-open: the next attempt is the probe).
    pub fn allows(
        &self,
        tenant: uuid::Uuid,
        provider: &str,
        settings: BreakerSettings,
        now: Instant,
    ) -> bool {
        let states = self
            .states
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match states.get(&(tenant, provider.to_owned())) {
            Some(State {
                opened_at: Some(opened),
                ..
            }) => now.saturating_duration_since(*opened) >= settings.open_for,
            _ => true,
        }
    }

    /// Records the outcome of one attempt.
    pub fn record(
        &self,
        tenant: uuid::Uuid,
        provider: &str,
        outcome: Outcome,
        settings: BreakerSettings,
        now: Instant,
    ) {
        let mut states = self
            .states
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = states.entry((tenant, provider.to_owned())).or_default();
        match outcome {
            Outcome::ProviderFailure => {
                state.failures = state.failures.saturating_add(1);
                // A failed probe re-opens at once; otherwise the threshold decides.
                if state.opened_at.is_some() || state.failures >= settings.failures.max(1) {
                    state.opened_at = Some(now);
                }
            }
            // A recipient's fault says nothing about the provider; success closes the breaker.
            Outcome::RecipientRejected | Outcome::Accepted => *state = State::default(),
        }
    }

    /// The channels' open breakers, for the gauge `notify_provider_breaker_open{channel}` (R57).
    pub fn open_count(&self, settings: BreakerSettings, now: Instant) -> usize {
        let states = self
            .states
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        states
            .values()
            .filter(|s| {
                s.opened_at
                    .is_some_and(|at| now.saturating_duration_since(at) < settings.open_for)
            })
            .count()
    }
}

/// The provider that carries the next attempt of `channel`: the first enabled one by priority then
/// name whose breaker is closed (R4). `None` when the channel has no provider (`NO_PROVIDER`) or
/// every breaker is open (a transient `PROVIDER_UNAVAILABLE`, R7); tell them apart with
/// [`Config::providers_of`].
pub fn choose<'a>(
    config: &'a Config,
    channel: &str,
    tenant: uuid::Uuid,
    breakers: &Breakers,
    settings: BreakerSettings,
    now: Instant,
) -> Option<&'a Provider> {
    config
        .providers_of(channel)
        .into_iter()
        .find(|provider| breakers.allows(tenant, &provider.name, settings, now))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::super::tests::config;
    use super::*;

    const TENANT: uuid::Uuid = uuid::Uuid::nil();

    fn name(config: &Config, breakers: &Breakers, now: Instant) -> Option<String> {
        choose(
            config,
            "sms",
            TENANT,
            breakers,
            BreakerSettings::default(),
            now,
        )
        .map(|p| p.name.clone())
    }

    /// R4, R7: the first provider whose breaker is closed carries the attempt.
    #[test]
    fn first_closed_breaker_wins() {
        let config = config();
        let breakers = Breakers::default();
        let settings = BreakerSettings::default();
        let now = Instant::now();
        assert_eq!(name(&config, &breakers, now).as_deref(), Some("first"));
        for _ in 0..settings.failures {
            breakers.record(TENANT, "first", Outcome::ProviderFailure, settings, now);
        }
        assert_eq!(name(&config, &breakers, now).as_deref(), Some("a-second"));
        // A tenant's breaker is its own.
        assert!(breakers.allows(uuid::Uuid::from_u128(1), "first", settings, now));
    }

    /// R5: a recipient's fault never opens a breaker and success closes it.
    #[test]
    fn recipient_failure_is_terminal() {
        let breakers = Breakers::default();
        let settings = BreakerSettings::default();
        let now = Instant::now();
        for _ in 0..20 {
            breakers.record(TENANT, "first", Outcome::RecipientRejected, settings, now);
        }
        assert!(breakers.allows(TENANT, "first", settings, now));
        assert_eq!(
            Outcome::RecipientRejected.terminal_code(),
            Some("RECIPIENT_REJECTED")
        );
        assert_eq!(Outcome::ProviderFailure.terminal_code(), None);
        for _ in 0..4 {
            breakers.record(TENANT, "first", Outcome::ProviderFailure, settings, now);
        }
        breakers.record(TENANT, "first", Outcome::Accepted, settings, now);
        breakers.record(TENANT, "first", Outcome::ProviderFailure, settings, now);
        assert!(
            breakers.allows(TENANT, "first", settings, now),
            "success reset the count"
        );
    }

    /// R7: open, then half-open after the window, and a failed probe re-opens at once.
    #[test]
    fn breaker_half_opens() {
        let breakers = Breakers::default();
        let settings = BreakerSettings {
            failures: 2,
            open_for: Duration::from_secs(60),
        };
        let start = Instant::now();
        breakers.record(TENANT, "first", Outcome::ProviderFailure, settings, start);
        breakers.record(TENANT, "first", Outcome::ProviderFailure, settings, start);
        assert!(!breakers.allows(TENANT, "first", settings, start + Duration::from_secs(59)));
        let later = start + Duration::from_secs(61);
        assert!(breakers.allows(TENANT, "first", settings, later));
        breakers.record(TENANT, "first", Outcome::ProviderFailure, settings, later);
        assert!(!breakers.allows(TENANT, "first", settings, later + Duration::from_secs(1)));
        assert_eq!(
            breakers.open_count(settings, later + Duration::from_secs(1)),
            1
        );
    }

    /// R3, R7: no provider row, or every breaker open, is no choice.
    #[test]
    fn no_choice_without_a_closed_provider() {
        let config = config();
        let breakers = Breakers::default();
        assert!(
            choose(
                &config,
                "push",
                TENANT,
                &breakers,
                BreakerSettings::default(),
                Instant::now()
            )
            .is_none()
        );
    }
}
