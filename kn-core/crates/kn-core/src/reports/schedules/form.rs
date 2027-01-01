//! What a schedule says (kn-dev spec p11/06 R1, R3, R6, R7): its members read from a request, or a
//! change laid over what is stored, and the checks that need no report. Everything a caller can get
//! wrong by itself is refused here, each at its member.

use std::collections::BTreeSet;

use axum::http::StatusCode;
use core_api::error::ApiError;
use core_calendars::slots::OnNonWorkingDay;
use core_jobs::cron::{self, Cron};
use core_reporting::condition::{Condition, Repeat};
use jiff::Timestamp;
use kn_jsonapi::Source;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::super::contents::Format;
use super::super::{Records, malformed};

/// The attributes a schedule's request may have.
pub(super) const ATTRIBUTES: &[&str] = &[
    "name",
    "cron",
    "timeZone",
    "calendar",
    "onNonWorkingDay",
    "parameters",
    "condition",
    "channels",
    "attach",
    "summary",
    "data",
    "recipients",
    "active",
    "confirmed",
];
/// Those of a test (R28).
pub(super) const TESTED: &[&str] = &["timeZone", "parameters", "condition", "channels", "attach", "summary"];
/// The channels a person is reached on.
const CHANNELS: [&str; 3] = ["email", "in-app", "push"];
/// The slots that are looked at for how close together they are (R6).
const LOOKED_AT: usize = 50;

/// Whose figures everyone gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(in crate::reports) enum Data {
    /// Each their own.
    Own,
    /// The owner's.
    Copy,
}

impl Data {
    pub(super) fn name(self) -> &'static str {
        match self {
            Data::Own => "own",
            Data::Copy => "copy",
        }
    }
}

/// A file that goes with the mail.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::reports) struct Attach {
    pub(super) format: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) dataset: Option<String>,
}

impl Attach {
    /// What it is; `None` for one this build does not know.
    pub(super) fn kind(&self) -> Option<Format> {
        Format::named(&self.format)
    }
}

/// Whom a schedule names, by stored ids.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Recipient {
    User(Uuid),
    Profile(Uuid),
    Node { id: Uuid, below: bool },
    Address(String),
    Chat(String),
}

/// A schedule without its report and its owner.
#[derive(Clone, Debug)]
pub(super) struct Form {
    pub(super) name: Option<String>,
    pub(super) cron: String,
    pub(super) time_zone: String,
    pub(super) calendar: Option<String>,
    pub(super) on_non_working_day: String,
    pub(super) what: What,
    pub(super) data: Data,
    pub(super) recipients: Vec<Recipient>,
    pub(super) active: bool,
}

/// What goes out, whoever gets it: all that a test has too, and what is kept with one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct What {
    pub(super) time_zone: String,
    pub(super) parameters: Map<String, Value>,
    pub(super) condition: Option<Condition>,
    pub(super) channels: Vec<String>,
    pub(super) attach: Vec<Attach>,
    pub(super) summary: bool,
}

fn refused(code: &str, pointer: &str, detail: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, code, detail)
        .with_source(Source::Pointer(format!("/data/attributes/{pointer}")))
}

pub(super) fn no_such_recipient(place: usize, detail: &str) -> ApiError {
    refused("reportScheduleRecipient", &format!("recipients/{place}"), detail)
}

pub(super) fn unfit(member: &str) -> ApiError {
    refused(
        "reportScheduleCondition",
        &format!("condition/{member}"),
        "The report cannot answer this condition.",
    )
}

fn wrong(pointer: &str, detail: &str) -> ApiError {
    malformed(&format!("/data/attributes/{pointer}"), detail)
}

fn text(value: &Value, pointer: &str, most: usize) -> Result<String, ApiError> {
    let text = value.as_str().map(str::trim).filter(|text| !text.is_empty());
    text.filter(|text| text.chars().count() <= most)
        .map(str::to_owned)
        .ok_or_else(|| wrong(pointer, &format!("This is a text of 1 to {most} characters.")))
}

/// Whether `text` is one mail address, and no more. It is stored and compared in lower case.
fn address(text: &str) -> Option<String> {
    let text = text.trim();
    let (local, domain) = text.rsplit_once('@')?;
    let plain = |c: char| c.is_ascii_graphic() && !matches!(c, '<' | '>' | ',' | ';' | ':' | '"' | '(' | ')' | '@');
    let fits = text.len() <= 254
        && (1..=64).contains(&local.len())
        && local.chars().all(plain)
        && domain.contains('.')
        && domain.split('.').all(|label| {
            (1..=63).contains(&label.len()) && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        });
    fits.then(|| text.to_ascii_lowercase())
}

/// The domain of a stored address.
pub(super) fn domain(address: &str) -> &str {
    address.rsplit_once('@').map_or("", |(_, domain)| domain)
}

impl Recipient {
    fn read(state: &Records, place: usize, value: &Value) -> Result<Recipient, ApiError> {
        let broken = |detail: &str| wrong(&format!("recipients/{place}"), detail);
        let object = value.as_object().ok_or_else(|| broken("A recipient is an object."))?;
        let kind = object.get("kind").and_then(Value::as_str).unwrap_or_default();
        let allowed: &[&str] = match kind {
            "user" | "profile" => &["kind", "id"],
            "node" => &["kind", "id", "includeBelow"],
            "address" => &["kind", "address"],
            "chat" => &["kind", "target"],
            _ => return Err(broken("The kind is user, profile, node, address or chat.")),
        };
        // `name` and `stopped` are served beside it, and a form may send back what it was given.
        let known = |key: &str| allowed.contains(&key) || matches!(key, "name" | "stopped");
        if let Some(key) = object.keys().find(|key| !known(key)) {
            return Err(broken(&format!("{key} is not part of a recipient of this kind.")));
        }
        let id = |collection: &str| {
            let id = object.get("id").and_then(Value::as_str);
            id.and_then(|id| state.stored_id(collection, id))
                .ok_or_else(|| no_such_recipient(place, "There is nobody with this id to send to."))
        };
        Ok(match kind {
            "user" => Recipient::User(id("users")?),
            "profile" => Recipient::Profile(id("profiles")?),
            "node" => {
                let below = match object.get("includeBelow") {
                    None => false,
                    Some(Value::Bool(below)) => *below,
                    Some(_) => return Err(broken("includeBelow is true or false.")),
                };
                Recipient::Node {
                    id: id("org-nodes")?,
                    below,
                }
            }
            "address" => {
                let given = object.get("address").and_then(Value::as_str).and_then(address);
                Recipient::Address(
                    given.ok_or_else(|| {
                        wrong(&format!("recipients/{place}/address"), "This is not one mail address.")
                    })?,
                )
            }
            _ => {
                let target = object.get("target").and_then(Value::as_str).unwrap_or_default();
                let named = (1..=63).contains(&target.len())
                    && target
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
                if !named {
                    return Err(no_such_recipient(
                        place,
                        "The workspace has no chat channel of this name.",
                    ));
                }
                Recipient::Chat(target.to_owned())
            }
        })
    }

    /// The one it is about, whatever else is said of it: no schedule names anyone twice.
    fn same(&self) -> (u8, String) {
        match self {
            Recipient::User(id) => (0, id.to_string()),
            Recipient::Profile(id) => (1, id.to_string()),
            Recipient::Node { id, .. } => (2, id.to_string()),
            Recipient::Address(address) => (3, address.clone()),
            Recipient::Chat(target) => (4, target.clone()),
        }
    }

    /// For the hash of what was confirmed.
    pub(super) fn json(&self) -> Value {
        match self {
            Recipient::User(id) => json!(["user", id]),
            Recipient::Profile(id) => json!(["profile", id]),
            Recipient::Node { id, below } => json!(["node", id, below]),
            Recipient::Address(address) => json!(["address", address]),
            Recipient::Chat(target) => json!(["chat", target]),
        }
    }
}

/// The recipients a request names, each once.
pub(super) fn recipients(state: &Records, value: &Value) -> Result<Vec<Recipient>, ApiError> {
    let items = value
        .as_array()
        .filter(|items| items.len() <= 200)
        .ok_or_else(|| wrong("recipients", "The recipients are a list of 1 to 200."))?;
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(items.len());
    for (place, item) in items.iter().enumerate() {
        let recipient = Recipient::read(state, place, item)?;
        if !seen.insert(recipient.same()) {
            return Err(no_such_recipient(place, "This one is named twice."));
        }
        out.push(recipient);
    }
    Ok(out)
}

impl What {
    /// Whether a message may have the words a model wrote. The log of model calls says for whom one was
    /// made; with a condition that is for whom it held, so only their owner gets them then (R13).
    pub(super) fn has_summary(&self, of_owner: bool) -> bool {
        self.summary && (of_owner || self.condition.is_none())
    }

    /// What a new one starts from.
    pub(super) fn new() -> What {
        What {
            time_zone: String::new(),
            parameters: Map::new(),
            condition: None,
            channels: vec!["email".to_owned(), "in-app".to_owned()],
            attach: Vec::new(),
            summary: true,
        }
    }

    /// Lays the members `given` names over it.
    pub(super) fn take(&mut self, given: &Map<String, Value>) -> Result<(), ApiError> {
        if let Some(zone) = given.get("timeZone") {
            let zone = text(zone, "timeZone", 64)?;
            cron::zone(&zone).map_err(|error| refused("timeZoneUnknown", "timeZone", &error.to_string()))?;
            self.time_zone = zone;
        }
        if let Some(parameters) = given.get("parameters") {
            self.parameters = parameters
                .as_object()
                .cloned()
                .ok_or_else(|| wrong("parameters", "The parameters are an object, by key."))?;
        }
        match given.get("condition") {
            None => {}
            Some(Value::Null) => self.condition = None,
            Some(condition) => {
                let condition = Condition::deserialize(condition)
                    .map_err(|_| wrong("condition", "A condition names a dataset and what has to hold."))?;
                self.condition = Some(condition);
            }
        }
        if let Some(channels) = given.get("channels") {
            let named: Option<BTreeSet<&str>> = channels
                .as_array()
                .and_then(|channels| channels.iter().map(Value::as_str).collect());
            let named = named
                .filter(|named| !named.is_empty() && named.iter().all(|name| CHANNELS.contains(name)))
                .filter(|named| channels.as_array().is_some_and(|all| all.len() == named.len()))
                .ok_or_else(|| {
                    wrong(
                        "channels",
                        "The channels are some of email, in-app and push, each once.",
                    )
                })?;
            self.channels = CHANNELS
                .iter()
                .filter(|name| named.contains(*name))
                .map(|name| (*name).to_owned())
                .collect();
        }
        if let Some(attach) = given.get("attach") {
            let files: Vec<Attach> =
                Vec::deserialize(attach).map_err(|_| wrong("attach", "The files are a list, each with its format."))?;
            let mut formats = BTreeSet::new();
            for (place, file) in files.iter().enumerate() {
                let at = format!("attach/{place}");
                let kind = file
                    .kind()
                    .ok_or_else(|| wrong(&format!("{at}/format"), "The format is pdf, xlsx or csv."))?;
                if !formats.insert(file.format.as_str()) {
                    return Err(wrong(&at, "Each format goes once."));
                }
                if file.dataset.is_some() && kind != Format::Csv {
                    return Err(wrong(&format!("{at}/dataset"), "Only a CSV is of one dataset."));
                }
            }
            self.attach = files;
        }
        match given.get("summary") {
            None => {}
            Some(Value::Bool(summary)) => self.summary = *summary,
            Some(_) => return Err(wrong("summary", "This is true or false.")),
        }
        Ok(())
    }
}

impl Form {
    /// What a request without more would make, for `user` alone.
    pub(super) fn new(user: Uuid) -> Form {
        Form {
            name: None,
            cron: String::new(),
            time_zone: String::new(),
            calendar: None,
            on_non_working_day: "run".to_owned(),
            what: What::new(),
            data: Data::Own,
            recipients: vec![Recipient::User(user)],
            active: true,
        }
    }

    /// Lays the members `given` names over it.
    pub(super) fn take(&mut self, state: &Records, given: &Map<String, Value>) -> Result<(), ApiError> {
        self.what.take(given)?;
        self.time_zone.clone_from(&self.what.time_zone);
        match given.get("name") {
            None => {}
            Some(Value::Null) => self.name = None,
            Some(name) => self.name = Some(text(name, "name", 200)?),
        }
        if let Some(cron) = given.get("cron") {
            self.cron = text(cron, "cron", 100)?;
        }
        match given.get("calendar") {
            None => {}
            Some(Value::Null) => self.calendar = None,
            Some(calendar) => self.calendar = Some(text(calendar, "calendar", 63)?),
        }
        if let Some(mode) = given.get("onNonWorkingDay") {
            let mode = mode.as_str().filter(|mode| OnNonWorkingDay::parse(mode).is_some());
            self.on_non_working_day = mode
                .ok_or_else(|| wrong("onNonWorkingDay", "This is run, skip, next or previous."))?
                .to_owned();
        }
        match given.get("data").map(Value::as_str) {
            None => {}
            Some(Some("own")) => self.data = Data::Own,
            Some(Some("copy")) => self.data = Data::Copy,
            Some(_) => return Err(wrong("data", "This is own or copy.")),
        }
        if let Some(recipients) = given.get("recipients") {
            self.recipients = self::recipients(state, recipients)?;
            if self.recipients.is_empty() {
                return Err(wrong("recipients", "Name at least one recipient."));
            }
        }
        match given.get("active") {
            None => {}
            Some(Value::Bool(active)) => self.active = *active,
            Some(_) => return Err(wrong("active", "This is true or false.")),
        }
        Ok(())
    }

    /// Its cron and zone, and that they fit `least` minutes between two slots (R6).
    pub(super) fn slots(&self, least: u64) -> Result<Slots, ApiError> {
        let schedule = Cron::parse(&self.cron).map_err(|error| refused("cronInvalid", "cron", &error.to_string()))?;
        if self.time_zone.is_empty() {
            return Err(wrong("timeZone", "A schedule needs a time zone."));
        }
        let zone =
            cron::zone(&self.time_zone).map_err(|error| refused("timeZoneUnknown", "timeZone", &error.to_string()))?;
        if self.calendar.is_none() && self.on_non_working_day != "run" {
            return Err(refused(
                "calendarRequired",
                "onNonWorkingDay",
                "A schedule that skips or moves on a non-working day needs a calendar.",
            ));
        }
        let slots = Slots { schedule, zone };
        let closest = slots.closest(Timestamp::now());
        if closest.is_some_and(|seconds| seconds < i64::try_from(least * 60).unwrap_or(i64::MAX)) {
            return Err(refused(
                "reportScheduleTooOften",
                "cron",
                &format!("A report is sent at most every {least} minutes."),
            ));
        }
        Ok(slots)
    }
}

/// When a schedule runs, without its calendar.
pub(super) struct Slots {
    pub(super) schedule: Cron,
    pub(super) zone: jiff::tz::TimeZone,
}

impl Slots {
    fn after(&self, now: Timestamp) -> impl Iterator<Item = Timestamp> + '_ {
        std::iter::successors(self.schedule.next_after(now, &self.zone), |slot| {
            self.schedule.next_after(*slot, &self.zone)
        })
    }

    /// The seconds between the two slots closest to each other.
    fn closest(&self, now: Timestamp) -> Option<i64> {
        let slots: Vec<Timestamp> = self.after(now).take(LOOKED_AT).collect();
        slots
            .windows(2)
            .map(|pair| pair[1].duration_since(pair[0]).as_secs())
            .min()
    }

    /// Whether it runs more than once a day, which makes [`Repeat::OnChange`] the default (R7).
    fn often(&self, now: Timestamp) -> bool {
        self.closest(now).is_some_and(|seconds| seconds < 23 * 3600)
    }
}

/// How `condition` repeats on a schedule of `cron` in `zone`.
pub(super) fn repeat(condition: &Condition, cron: &str, zone: &str) -> Repeat {
    condition.repeat.unwrap_or_else(|| {
        let slots = Cron::parse(cron)
            .and_then(|schedule| {
                Ok(Slots {
                    schedule,
                    zone: cron::zone(zone)?,
                })
            })
            .ok();
        if slots.is_some_and(|slots| slots.often(Timestamp::now())) {
            Repeat::OnChange
        } else {
            Repeat::Always
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slots(cron: &str) -> Slots {
        Slots {
            schedule: Cron::parse(cron).unwrap(),
            zone: jiff::tz::TimeZone::UTC,
        }
    }

    /// R6: the closest two of the next slots count, not the usual distance.
    #[test]
    fn the_closest_two_slots_count() {
        let now: Timestamp = "2026-03-02T00:00:00Z".parse().unwrap();
        assert_eq!(slots("0 8 * * 1").closest(now), Some(7 * 86_400));
        assert_eq!(slots("*/20 * * * *").closest(now), Some(1200));
        // 59 past and on the hour are a minute apart.
        assert_eq!(slots("0,59 8 * * *").closest(now), Some(59 * 60));
        assert_eq!(slots("59,0 * * * *").closest(now), Some(60));
        assert!(!slots("0 8 * * *").often(now) && slots("0 8,16 * * *").often(now));
    }

    /// R25: one address and nothing a mail program would read as more.
    #[test]
    fn addresses_are_one_address() {
        assert_eq!(address(" Ada@Example.COM "), Some("ada@example.com".to_owned()));
        for wrong in [
            "ada",
            "ada@example",
            "ada@example.com, b@example.com",
            "Ada <ada@example.com>",
            "ada@example.com\nBcc: b@example.com",
            "@example.com",
            "a@b@example.com",
            "ada@exa mple.com",
        ] {
            assert_eq!(address(wrong), None, "{wrong}");
        }
        assert_eq!(domain("ada@sub.example.com"), "sub.example.com");
    }

    /// A channel list keeps one order and has each channel once.
    /// R13: no call to a model for somebody else tells that a condition held for them.
    #[test]
    fn a_condition_keeps_the_summary_to_the_owner() {
        let mut what = What::new();
        assert!(what.has_summary(true) && what.has_summary(false));
        what.condition = Some(serde_json::from_value(json!({"dataset": "visits", "is": "notEmpty"})).unwrap());
        assert!(what.has_summary(true) && !what.has_summary(false));
        what.summary = false;
        assert!(!what.has_summary(true));
    }

    #[test]
    fn channels_are_some_of_three() {
        let mut what = What::new();
        let take =
            |what: &mut What, channels: Value| what.take(json!({"channels": channels}).as_object().unwrap()).is_ok();
        assert!(take(&mut what, json!(["push", "email"])));
        assert_eq!(what.channels, ["email", "push"]);
        for wrong in [json!([]), json!(["chat"]), json!(["email", "email"]), json!("email")] {
            assert!(!take(&mut what, wrong.clone()), "{wrong}");
        }
    }
}
