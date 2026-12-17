//! Notification channels (kn-dev spec p10/13): the catalog, the providers, the categories and
//! the vocabulary of a delivery.
//!
//! A tenant tells a person something and the person hears it where they chose. The catalog of
//! channels (`notification-channels`, R1) is the platform's; the providers that carry a channel
//! (`channel-providers`, R2) and the categories a person opts in or out of
//! (`notification-categories`, R18) are the tenant's configuration, read here from core's tables
//! in the caller's `TenantTx`. kn-notify has no SMS or chat code: such a provider is a connector
//! operation (spec p10/16), called through core.
//!
pub mod pace;
pub mod provider;
pub mod render;
pub mod store;
pub mod worker;

use rust_decimal::Decimal;
use serde_json::{Map, Value};
use sqlx::Row as _;
use std::collections::BTreeMap;

/// The catalog's five seeded channels (R1).
pub const EMAIL: &str = "email";
/// Short messages to a verified number.
pub const SMS: &str = "sms";
/// A push to every device of the user.
pub const PUSH: &str = "push";
/// The in-app inbox.
pub const IN_APP: &str = "in-app";
/// A named chat room of a provider.
pub const CHAT: &str = "chat";
/// The permission a notification send needs (R25, R29).
pub const SEND_NOTIFICATIONS: &str = "SEND_NOTIFICATIONS";
/// The permission that reads the log and the usage (R43, R52).
pub const VIEW_NOTIFICATION_LOG: &str = "VIEW_NOTIFICATION_LOG";
/// The `ui-routes` key an inbox push opens when the template names none (R35, R37).
pub const INBOX_ROUTE: &str = "kn-notify.inbox";
/// The category a transactional template with none names (R13).
pub const DEFAULT_TRANSACTIONAL_CATEGORY: &str = "account";
/// The category a bulk template with none names (R13).
pub const DEFAULT_BULK_CATEGORY: &str = "activity";

/// A delivery's status, the closed vocabulary of R44.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Waiting for a worker.
    Queued,
    /// A worker holds the lease.
    Sending,
    /// A provider accepted it.
    Sent,
    /// A receipt says it arrived.
    Delivered,
    /// Terminal failure.
    Failed,
    /// A receipt after acceptance says it could not arrive.
    Bounced,
    /// Not attempted.
    Skipped,
}

impl Status {
    /// The stored and served spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "QUEUED",
            Self::Sending => "SENDING",
            Self::Sent => "SENT",
            Self::Delivered => "DELIVERED",
            Self::Failed => "FAILED",
            Self::Bounced => "BOUNCED",
            Self::Skipped => "SKIPPED",
        }
    }
    /// A status no work follows.
    pub fn terminal(self) -> bool {
        !matches!(self, Self::Queued | Self::Sending)
    }
}

/// Why a delivery was not attempted (R44's closed list).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    /// The user's preference, or the category's default, is off (R20).
    Preference,
    /// The tenant turned the channel off (R21).
    ChannelDisabled,
    /// The user has no address on the channel (R17).
    NoDestination,
    /// The template has no parts for the channel (R11).
    NoTemplatePart,
    /// The tenant has no enabled provider for the channel (R3).
    NoProvider,
    /// The user's daily cap on the channel is spent (R23).
    FrequencyCap,
}

impl Skip {
    /// The stored and served spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Preference => "PREFERENCE",
            Self::ChannelDisabled => "CHANNEL_DISABLED",
            Self::NoDestination => "NO_DESTINATION",
            Self::NoTemplatePart => "NO_TEMPLATE_PART",
            Self::NoProvider => "NO_PROVIDER",
            Self::FrequencyCap => "FREQUENCY_CAP",
        }
    }
}

/// Whose address a channel uses (R1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Addressing {
    /// A person's own address.
    User,
    /// A named target the provider row configures (R15).
    Target,
}

/// One row of `notification-channels`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Channel {
    /// The key.
    pub key: String,
    /// User or target.
    pub addressing: Addressing,
    /// The template part names the channel renders.
    pub parts: Vec<String>,
    /// Whether quiet hours may defer it (R22).
    pub quiet_hours: bool,
    /// The last step of the preference resolution (R20).
    pub default_enabled: bool,
}

/// What a provider is (R2).
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// A built-in transport: `smtp`, `apns`, `fcm` or `inbox`.
    Native(String),
    /// A connector operation (spec p10/16) called with a mapping (R6).
    Connector {
        /// The `connectors` item.
        connector: String,
        /// One of its operation keys.
        operation: String,
        /// Input member names to template strings.
        mapping: Map<String, Value>,
    },
}

/// One row of `channel-providers`.
#[derive(Clone, Debug, PartialEq)]
pub struct Provider {
    /// The natural key.
    pub name: String,
    /// The channel it carries.
    pub channel: String,
    /// Built in or a connector operation.
    pub kind: Kind,
    /// Lower first (R4).
    pub priority: i32,
    /// Whether it carries attempts.
    pub enabled: bool,
    /// The cost of one message in the tenant's own unit (R50).
    pub unit_cost: Decimal,
    /// The provider's own pace per minute (R8).
    pub max_per_minute: Option<u32>,
    /// A chat provider's targets: name to address (R15).
    pub targets: BTreeMap<String, String>,
}

/// One row of `notification-categories`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Category {
    /// The key.
    pub key: String,
    /// Cannot be switched off by a user (R18, R20).
    pub mandatory: bool,
    /// The tenant's default per channel (R20 step 4).
    pub defaults: BTreeMap<String, bool>,
    /// Ignores quiet hours (R22).
    pub urgent: bool,
}

/// The tenant's channel configuration, read once per send.
#[derive(Clone, Debug, Default)]
pub struct Config {
    /// The catalog.
    pub channels: Vec<Channel>,
    /// Every provider, ordered by channel, priority and name.
    pub providers: Vec<Provider>,
    /// The categories.
    pub categories: Vec<Category>,
}

/// A static storage error; database diagnostics may contain data and are dropped.
pub type Error = crate::store::Error;

impl Config {
    /// Reads the catalog, the providers and the categories of the transaction's tenant.
    pub async fn load(tx: &mut kn_db::TenantTx<'_>) -> Result<Self, Error> {
        let tenant = tx.tenant().as_uuid();
        let channels = sqlx::query(
            "SELECT key, addressing, parts, quiet_hours, default_enabled FROM public.notification_channel WHERE tenant_id=$1 ORDER BY key",
        )
        .bind(tenant)
        .fetch_all(tx.conn())
        .await?
        .iter()
        .map(|row| {
            let parts: Value = row.try_get("parts")?;
            Ok(Channel {
                key: row.try_get("key")?,
                addressing: if row.try_get::<&str, _>("addressing")? == "target" {
                    Addressing::Target
                } else {
                    Addressing::User
                },
                parts: parts
                    .as_array()
                    .map(|parts| parts.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                    .unwrap_or_default(),
                quiet_hours: row.try_get("quiet_hours")?,
                default_enabled: row.try_get("default_enabled")?,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
        let providers = sqlx::query(
            "SELECT name, channel, kind, native, connector, operation, mapping, priority, enabled, unit_cost, max_per_minute, targets FROM public.channel_provider WHERE tenant_id=$1 ORDER BY channel, priority, name",
        )
        .bind(tenant)
        .fetch_all(tx.conn())
        .await?
        .iter()
        .map(|row| {
            let kind = match row.try_get::<&str, _>("kind")? {
                "native" => Kind::Native(row.try_get::<Option<String>, _>("native")?.unwrap_or_default()),
                _ => Kind::Connector {
                    connector: row.try_get::<Option<String>, _>("connector")?.unwrap_or_default(),
                    operation: row.try_get::<Option<String>, _>("operation")?.unwrap_or_default(),
                    mapping: row
                        .try_get::<Option<Value>, _>("mapping")?
                        .and_then(|value| value.as_object().cloned())
                        .unwrap_or_default(),
                },
            };
            let targets = row
                .try_get::<Option<Value>, _>("targets")?
                .and_then(|value| value.as_object().cloned())
                .map(|object| {
                    object
                        .into_iter()
                        .filter_map(|(name, address)| address.as_str().map(|a| (name, a.to_owned())))
                        .collect()
                })
                .unwrap_or_default();
            Ok(Provider {
                name: row.try_get("name")?,
                channel: row.try_get("channel")?,
                kind,
                priority: row.try_get("priority")?,
                enabled: row.try_get("enabled")?,
                unit_cost: row
                    .try_get::<String, _>("unit_cost")?
                    .parse()
                    .unwrap_or(Decimal::ZERO),
                max_per_minute: row
                    .try_get::<Option<i32>, _>("max_per_minute")?
                    .and_then(|value| u32::try_from(value).ok()),
                targets,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
        let categories = sqlx::query(
            "SELECT key, mandatory, defaults, urgent FROM public.notification_category WHERE tenant_id=$1 ORDER BY key",
        )
        .bind(tenant)
        .fetch_all(tx.conn())
        .await?
        .iter()
        .map(|row| {
            let defaults: Value = row.try_get("defaults")?;
            Ok(Category {
                key: row.try_get("key")?,
                mandatory: row.try_get("mandatory")?,
                defaults: defaults
                    .as_object()
                    .map(|object| {
                        object
                            .iter()
                            .filter_map(|(channel, on)| on.as_bool().map(|on| (channel.clone(), on)))
                            .collect()
                    })
                    .unwrap_or_default(),
                urgent: row.try_get("urgent")?,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
        Ok(Self {
            channels,
            providers,
            categories,
        })
    }

    /// The catalog row of `key`.
    pub fn channel(&self, key: &str) -> Option<&Channel> {
        self.channels.iter().find(|channel| channel.key == key)
    }

    /// The category `key`, if the tenant has it.
    pub fn category(&self, key: &str) -> Option<&Category> {
        self.categories.iter().find(|category| category.key == key)
    }

    /// The enabled providers of `channel` in attempt order: `priority`, then `name` (R4).
    pub fn providers_of(&self, channel: &str) -> Vec<&Provider> {
        let mut found: Vec<&Provider> = self
            .providers
            .iter()
            .filter(|provider| provider.enabled && provider.channel == channel)
            .collect();
        found.sort_by(|a, b| {
            a.priority
                .cmp(&b.priority)
                .then_with(|| a.name.cmp(&b.name))
        });
        found
    }

    /// The provider named `name`.
    pub fn provider(&self, name: &str) -> Option<&Provider> {
        self.providers.iter().find(|provider| provider.name == name)
    }
}

/// The category a template names: its own, else `account` for a transactional template and
/// `activity` for a bulk one (R13: the stored default, derived so the flag and the category cannot
/// disagree on a template nobody classified).
pub fn category_of(explicit: Option<&str>, transactional: bool) -> &str {
    match explicit {
        Some(category) => category,
        None if transactional => DEFAULT_TRANSACTIONAL_CATEGORY,
        None => DEFAULT_BULK_CATEGORY,
    }
}

/// `true` for a channel key (`^[a-z][a-z0-9-]{0,30}$`).
pub fn is_channel_key(value: &str) -> bool {
    let mut bytes = value.bytes();
    value.len() <= 31
        && bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A provider row carries no secret (R53): a `mapping` member whose name looks like one is
/// refused by the connector's own mapping check; this is the check kn-notify applies to the row
/// before it uses it, so a row someone wrote around core never puts one in a request.
pub fn mapping_holds_no_secret_member(mapping: &Map<String, Value>) -> bool {
    const WORDS: [&str; 7] = [
        "secret",
        "password",
        "token",
        "apikey",
        "api_key",
        "authorization",
        "credential",
    ];
    mapping.keys().all(|name| {
        let lower = name.to_ascii_lowercase();
        !WORDS.iter().any(|word| lower.contains(word))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn config() -> Config {
        let provider = |name: &str, channel: &str, priority: i32, enabled: bool| Provider {
            name: name.to_owned(),
            channel: channel.to_owned(),
            kind: Kind::Connector {
                connector: "texting".into(),
                operation: "send-sms".into(),
                mapping: json!({"body": "{{ text }}", "to": "{{ to }}"})
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
            },
            priority,
            enabled,
            unit_cost: Decimal::ZERO,
            max_per_minute: None,
            targets: BTreeMap::new(),
        };
        Config {
            channels: vec![Channel {
                key: "sms".into(),
                addressing: Addressing::User,
                parts: vec!["text".into()],
                quiet_hours: true,
                default_enabled: true,
            }],
            providers: vec![
                provider("b-second", "sms", 10, true),
                provider("a-second", "sms", 10, true),
                provider("first", "sms", 1, true),
                provider("off", "sms", 0, false),
                provider("other-channel", "chat", 0, true),
            ],
            categories: vec![],
        }
    }

    /// R4: enabled providers of the channel by priority then name.
    #[test]
    fn providers_come_by_priority_then_name() {
        let config = config();
        let names: Vec<&str> = config
            .providers_of("sms")
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        assert_eq!(names, ["first", "a-second", "b-second"]);
        assert!(config.providers_of("push").is_empty());
    }

    /// R13: the derived category.
    #[test]
    fn the_category_is_derived_from_the_flag() {
        assert_eq!(category_of(None, true), "account");
        assert_eq!(category_of(None, false), "activity");
        assert_eq!(category_of(Some("marketing"), true), "marketing");
    }

    /// R53: a provider row holds no secret member.
    #[test]
    fn provider_row_holds_no_secret_member() {
        let mapping = |value: Value| value.as_object().cloned().unwrap_or_default();
        assert!(mapping_holds_no_secret_member(&mapping(
            json!({"to": "{{ to }}", "body": "{{ text }}"})
        )));
        for name in [
            "apiKey",
            "Authorization",
            "client_secret",
            "accessToken",
            "password",
        ] {
            assert!(
                !mapping_holds_no_secret_member(&mapping(json!({ name: "x" }))),
                "{name}"
            );
        }
    }

    /// R1: the key grammar.
    #[test]
    fn channel_keys() {
        assert!(is_channel_key("in-app") && is_channel_key("sms"));
        for bad in ["", "SMS", "1x", "a_b", &"a".repeat(32)] {
            assert!(!is_channel_key(bad), "{bad}");
        }
    }

    /// R44: the closed vocabulary.
    #[test]
    fn the_vocabulary_is_closed() {
        let statuses = [
            Status::Queued,
            Status::Sending,
            Status::Sent,
            Status::Delivered,
            Status::Failed,
            Status::Bounced,
            Status::Skipped,
        ];
        assert_eq!(
            statuses.map(Status::as_str),
            [
                "QUEUED",
                "SENDING",
                "SENT",
                "DELIVERED",
                "FAILED",
                "BOUNCED",
                "SKIPPED"
            ]
        );
        assert!(
            !Status::Queued.terminal() && !Status::Sending.terminal() && Status::Sent.terminal()
        );
        let skips = [
            Skip::Preference,
            Skip::ChannelDisabled,
            Skip::NoDestination,
            Skip::NoTemplatePart,
            Skip::NoProvider,
            Skip::FrequencyCap,
        ];
        assert_eq!(
            skips.map(Skip::as_str),
            [
                "PREFERENCE",
                "CHANNEL_DISABLED",
                "NO_DESTINATION",
                "NO_TEMPLATE_PART",
                "NO_PROVIDER",
                "FREQUENCY_CAP"
            ]
        );
    }
}
