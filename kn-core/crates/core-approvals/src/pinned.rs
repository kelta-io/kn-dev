//! The copy of a process a request keeps (kn-dev spec p3/11 C4): its steps, approvers, field
//! updates, editability, recall and self-approval, and the step that started. Stored as the
//! request's server-only `pinned` attribute; config history is never read again.

use core_metadata::WriteError;
use core_metadata::store::Record;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// A process as a request pinned it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pinned {
    /// The process's name.
    pub process: String,
    /// The ordered steps.
    pub steps: Vec<Step>,
    /// Each outcome's field updates.
    #[serde(default)]
    pub field_updates: FieldUpdates,
    /// The lifecycle transition each outcome fires (kn-dev spec p10/01 R22).
    #[serde(default, skip_serializing_if = "OutcomeTransitions::is_empty")]
    pub outcome_transitions: OutcomeTransitions,
    /// `LOCKED` or `ADMIN_ONLY`.
    pub record_editability: String,
    /// Whether the submitter recalls.
    pub allow_recall: bool,
    /// Whether the submitter is an approver.
    pub allow_self_approval: bool,
    /// The field whose user submits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submitter_field: Option<String>,
    /// The started step, while the request is pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<Current>,
}

/// A started step and the approvers it assigned.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Current {
    /// Its position in [`Pinned::steps`].
    pub index: usize,
    /// The assigned approvers, in entry order.
    pub approvers: Vec<Uuid>,
}

/// One step (C2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    /// Unique in the process.
    pub name: String,
    /// A BOOLEAN formula; absent: always.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    /// The approver entries.
    pub approvers: Vec<Approver>,
    /// Every entry must resolve and approve.
    #[serde(default)]
    pub require_all: bool,
    /// A decision on this step is always a touch (kn-dev spec p10/19 R13).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub touch: bool,
}

/// One approver entry: exactly one member is set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Approver {
    /// A user by email.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// A single-valued `LOOKUP` to `users` on the collection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// The submitter's manager.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submitter_manager: Option<bool>,
    /// A `reach-relations` item by name (kn-dev spec p10/10 R3), with [`Approver::subject`]: the
    /// users the relation relates to the record's subject when the step starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach: Option<String>,
    /// The field of the process's collection that names the subject of [`Approver::reach`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
}

/// The field updates of each outcome (C9).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FieldUpdates {
    /// On submit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub submit: Vec<Update>,
    /// When the request is approved.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approve: Vec<Update>,
    /// When it is rejected.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reject: Vec<Update>,
    /// When it is recalled.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recall: Vec<Update>,
}

/// The lifecycle transition of each outcome (kn-dev spec p10/01 R22), the counterpart of
/// [`FieldUpdates`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutcomeTransitions {
    /// On submit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submit: Option<TransitionRef>,
    /// When the request is approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approve: Option<TransitionRef>,
    /// When it is rejected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reject: Option<TransitionRef>,
    /// When it is recalled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recall: Option<TransitionRef>,
}

/// A lifecycle's transition, by name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransitionRef {
    /// The lifecycle.
    pub lifecycle: String,
    /// The transition.
    pub transition: String,
}

impl OutcomeTransitions {
    /// The transition of `outcome`.
    pub fn of(&self, outcome: Outcome) -> Option<&TransitionRef> {
        match outcome {
            Outcome::Submit => self.submit.as_ref(),
            Outcome::Approve => self.approve.as_ref(),
            Outcome::Reject => self.reject.as_ref(),
            Outcome::Recall => self.recall.as_ref(),
        }
    }

    /// Whether no outcome fires one.
    pub fn is_empty(&self) -> bool {
        Outcome::ALL.into_iter().all(|outcome| self.of(outcome).is_none())
    }
}

/// One field and its value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Update {
    /// The field.
    pub field: String,
    /// Its value.
    pub value: Value,
}

/// The four points where field updates apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Submit.
    Submit,
    /// The request is approved.
    Approve,
    /// It is rejected.
    Reject,
    /// It is recalled.
    Recall,
}

impl Outcome {
    /// The `fieldUpdates` member, and `meta.outcome`.
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Submit => "submit",
            Outcome::Approve => "approve",
            Outcome::Reject => "reject",
            Outcome::Recall => "recall",
        }
    }

    /// Every outcome, in `fieldUpdates` order.
    pub const ALL: [Outcome; 4] = [Outcome::Submit, Outcome::Approve, Outcome::Reject, Outcome::Recall];
}

impl FieldUpdates {
    /// The updates of `outcome`.
    pub fn of(&self, outcome: Outcome) -> &[Update] {
        match outcome {
            Outcome::Submit => &self.submit,
            Outcome::Approve => &self.approve,
            Outcome::Reject => &self.reject,
            Outcome::Recall => &self.recall,
        }
    }

    /// Every field an outcome writes.
    pub fn fields(&self) -> impl Iterator<Item = &str> {
        Outcome::ALL
            .into_iter()
            .flat_map(move |outcome| self.of(outcome).iter().map(|update| update.field.as_str()))
    }
}

fn corrupt(what: &str) -> WriteError {
    WriteError::Internal(format!("an approval {what} does not parse"))
}

impl Pinned {
    /// The pin of process `process` (a stored `approval-processes` record).
    pub fn of_process(process: &Record) -> Result<Self, WriteError> {
        let text = |name: &str| process.get(name).and_then(Value::as_str).map(str::to_owned);
        let flag = |name: &str, default: bool| process.get(name).and_then(Value::as_bool).unwrap_or(default);
        let steps = process.get("steps").cloned().unwrap_or(Value::Null);
        let field_updates = match process.get("fieldUpdates") {
            None | Some(Value::Null) => FieldUpdates::default(),
            Some(updates) => serde_json::from_value(updates.clone()).map_err(|_| corrupt("process's fieldUpdates"))?,
        };
        let outcome_transitions = match process.get("outcomeTransitions") {
            None | Some(Value::Null) => OutcomeTransitions::default(),
            Some(value) => {
                serde_json::from_value(value.clone()).map_err(|_| corrupt("process's outcomeTransitions"))?
            }
        };
        Ok(Self {
            process: text("name").ok_or_else(|| corrupt("process's name"))?,
            steps: serde_json::from_value(steps).map_err(|_| corrupt("process's steps"))?,
            field_updates,
            outcome_transitions,
            record_editability: text("recordEditability").unwrap_or_else(|| "LOCKED".to_owned()),
            allow_recall: flag("allowRecall", true),
            allow_self_approval: flag("allowSelfApproval", false),
            submitter_field: text("submitterField").filter(|f| !f.is_empty()),
            current: None,
        })
    }

    /// The pin of request `request` (a stored `approval-requests` record).
    pub fn of_request(request: &Record) -> Result<Self, WriteError> {
        let pinned = request.get("pinned").cloned().unwrap_or(Value::Null);
        serde_json::from_value(pinned).map_err(|_| corrupt("request's pin"))
    }

    /// The stored form.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// Every field of the collection the pin names: approver fields, `submitterField` and the
    /// field-update fields (C4).
    pub fn fields(&self) -> impl Iterator<Item = &str> {
        self.steps
            .iter()
            .flat_map(|step| step.approvers.iter().filter_map(|a| a.field.as_deref()))
            .chain(self.submitter_field.as_deref())
            .chain(self.field_updates.fields())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    fn process() -> Record {
        json!({
            "name": "expense",
            "steps": [{"name": "Manager", "approvers": [{"submitterManager": true}, {"field": "reviewer"}]}],
            "fieldUpdates": {"approve": [{"field": "stage", "value": "Approved"}]},
            "submitterField": "owner",
        })
        .as_object()
        .unwrap()
        .clone()
    }

    #[test]
    fn a_pin_keeps_the_process_and_its_defaults() {
        let pinned = Pinned::of_process(&process()).unwrap();
        assert_eq!(pinned.process, "expense");
        assert_eq!(pinned.record_editability, "LOCKED");
        assert!(pinned.allow_recall && !pinned.allow_self_approval);
        assert!(!pinned.steps[0].require_all);
        assert_eq!(pinned.field_updates.of(Outcome::Approve)[0].value, json!("Approved"));
        assert_eq!(pinned.fields().collect::<Vec<_>>(), ["reviewer", "owner", "stage"]);
    }

    #[test]
    fn config_retention_does_not_touch_a_pin() {
        // The request holds the whole copy: reading it back needs no process row or history.
        let mut pinned = Pinned::of_process(&process()).unwrap();
        pinned.current = Some(Current {
            index: 0,
            approvers: vec![Uuid::nil()],
        });
        let request = json!({"pinned": pinned.to_value()}).as_object().unwrap().clone();
        assert_eq!(Pinned::of_request(&request).unwrap(), pinned);
    }
}
