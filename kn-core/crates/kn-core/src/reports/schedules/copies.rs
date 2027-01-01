//! What the owner of a copy agreed to (kn-dev spec p11/06 R23), as one hash. Whoever changes any of
//! it, the next run finds another hash and sends nothing.

use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use super::form::{Recipient, What};

/// The hash of sending the report `title` with the definition hash `definition` as `what` says to
/// `recipients`. When it goes, and what its owner calls it, are not in it.
pub(super) fn hash(title: &str, definition: &str, what: &What, recipients: &[Recipient]) -> Vec<u8> {
    let mut named: Vec<Value> = recipients.iter().map(Recipient::json).collect();
    named.sort_by_key(Value::to_string);
    let mut attach: Vec<_> = what.attach.iter().collect();
    attach.sort();
    let condition = what.condition.as_ref().map(|condition| json!(condition));
    let agreed = json!([
        title,
        definition,
        what.parameters,
        named,
        what.channels,
        attach,
        condition,
        what.summary,
    ]);
    Sha256::digest(core_calculations::hash::of(&agreed).as_bytes()).to_vec()
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    /// R23: each of the things agreed to changes it, and their order does not.
    #[test]
    fn everything_agreed_to_is_in_the_hash() {
        let (one, other) = (Recipient::User(Uuid::now_v7()), Recipient::Chat("team".to_owned()));
        let both = [one.clone(), other.clone()];
        let what = What::new();
        let agreed = hash("Sales", "abc", &what, &both);
        assert_eq!(agreed, hash("Sales", "abc", &what, &[other, one.clone()]));
        let changed = |change: fn(&mut What)| {
            let mut what = what.clone();
            change(&mut what);
            hash("Sales", "abc", &what, &both)
        };
        let different = [
            hash("Sales!", "abc", &what, &both),
            hash("Sales", "abd", &what, &both),
            hash("Sales", "abc", &what, &[one]),
            changed(|what| what.channels = vec!["email".to_owned()]),
            changed(|what| what.summary = false),
            changed(|what| {
                what.parameters.insert("region".to_owned(), json!("north"));
            }),
            changed(|what| what.attach = serde_json::from_value(json!([{"format": "pdf"}])).unwrap()),
            changed(|what| {
                what.condition = serde_json::from_value(json!({"dataset": "a", "is": "notEmpty"})).unwrap();
            }),
        ];
        for (place, other) in different.iter().enumerate() {
            assert_ne!(&agreed, other, "{place}");
        }
    }
}
