//! Lifecycle unit tests (kn-dev spec p10/01): the transition checks in their order, the guards on
//! stored values, the closed failure of a guard, stage 4b, the graph and the list a read serves.

#![allow(clippy::unwrap_used)]

use core_model::{LifecycleState, Need};
use kn_settings::{Layers, Registry, Settings, testing::StaticLayers};

use super::*;
use crate::actor::{Actor, PlatformWriter};

fn transition(name: &str, from: &[&str], to: &str) -> Transition {
    Transition {
        name: name.to_owned(),
        display_name: name.to_owned(),
        from: from.iter().map(|s| (*s).to_owned()).collect(),
        to: to.to_owned(),
        guard: None,
        guard_message: None,
        permission: None,
        reason: Need::None,
        effective_date: Need::None,
        inputs: Vec::new(),
        set: Vec::new(),
        approval_only: false,
    }
}

fn lifecycle(transitions: Vec<Transition>) -> Lifecycle {
    let state = |name: &str, is_final: bool| LifecycleState {
        name: name.to_owned(),
        is_final,
    };
    Lifecycle {
        name: "flow".to_owned(),
        field: "stage".to_owned(),
        initial_state: "draft".to_owned(),
        create_states: vec!["draft".to_owned()],
        states: vec![state("draft", false), state("sent", false), state("done", true)],
        transitions,
    }
}

fn tools(lifecycle: Lifecycle) -> Collection {
    let mut collection = crate::testing::registry_with(crate::testing::TEST_FILES, Vec::new())
        .get("tools")
        .unwrap()
        .clone();
    collection.lifecycles = vec![lifecycle];
    collection
}

fn settings() -> Settings {
    Settings::new(Arc::new(StaticLayers::new(Layers::default())), Registry::fallback([]))
}

fn record(value: &Value) -> Record {
    value.as_object().unwrap().clone()
}

fn firing(transition: &str) -> Firing {
    Firing {
        transition: transition.to_owned(),
        ..Firing::default()
    }
}

fn code(error: &WriteError) -> String {
    match error {
        WriteError::Conflict { code, .. } => (*code).to_owned(),
        WriteError::Validation(errors) => errors[0].code.clone().unwrap_or_default(),
        WriteError::Forbidden(_) => "FORBIDDEN".to_owned(),
        WriteError::Rule(errors) => errors[0].code.clone().unwrap_or_default(),
        other => other.code().to_owned(),
    }
}

/// What `admit` answers for `firing` of `transition` on a record in `state`, as a caller who holds
/// no permission (`approval` false) or as an approval outcome.
fn admitted(transition: &Transition, state: &str, firing: &Firing, approval: bool) -> Result<(), WriteError> {
    let collection = tools(lifecycle(vec![transition.clone()]));
    let lifecycle = &collection.lifecycles[0];
    let request = Request::platform(PlatformWriter::APPROVALS, None, None);
    let before = record(&json!({"id": "00000000-0000-0000-0000-000000000001", "stage": state}));
    admit(&request, &collection, lifecycle, transition, &before, firing, approval)
}

/// R15 steps 5 to 7: the state first, then the permission, then the statement, the date and the
/// inputs; the first failing step answers.
#[test]
fn check_order() {
    let mut send = transition("send", &["draft"], "sent");
    send.permission = Some("SEND_QUOTES".to_owned());
    send.reason = Need::Required;
    send.effective_date = Need::Required;
    send.inputs = vec!["size".to_owned()];

    // Wrong state, and every later step would fail too: the state answers, with the way out.
    let error = admitted(&send, "sent", &firing("send"), false).unwrap_err();
    assert_eq!(code(&error), TRANSITION_NOT_ALLOWED);
    let WriteError::Conflict { meta, .. } = &error else {
        panic!("{error:?}")
    };
    assert_eq!(meta["state"], "sent");
    assert_eq!(meta["transition"], "send");
    assert_eq!(meta["allowedTransitions"], json!([]));

    // Right state, permission not held, statement missing: the permission answers, and says nothing of it.
    let error = admitted(&send, "draft", &firing("send"), false).unwrap_err();
    assert_eq!(code(&error), "FORBIDDEN");
    assert!(!format!("{error:?}").contains("SEND_QUOTES"), "{error:?}");

    // An approval outcome needs no permission: the statement and the date answer, in order.
    let error = admitted(&send, "draft", &firing("send"), true).unwrap_err();
    let WriteError::Validation(errors) = &error else {
        panic!("{error:?}")
    };
    let fields: Vec<_> = errors.iter().map(|e| e.field.clone().unwrap()).collect();
    assert_eq!(fields, ["reason", "effectiveDate"]);

    // An input the transition does not list is named at its own pointer.
    let mut sent = firing("send");
    sent.reason = Some("because".to_owned());
    sent.effective_date = Some("2026-12-16".to_owned());
    sent.fields = record(&json!({"code": "x"}));
    let error = admitted(&send, "draft", &sent, true).unwrap_err();
    let WriteError::Validation(errors) = &error else {
        panic!("{error:?}")
    };
    assert_eq!(errors[0].field.as_deref(), Some("fields/code"));
    assert_eq!(errors[0].code.as_deref(), Some("unknownAttribute"));
    sent.fields = record(&json!({"size": 4}));
    admitted(&send, "draft", &sent, true).unwrap();

    // A statement a transition does not take is refused too.
    let plain = transition("plain", &["draft"], "sent");
    let mut said = firing("plain");
    said.reason = Some("x".to_owned());
    assert_eq!(
        code(&admitted(&plain, "draft", &said, false).unwrap_err()),
        "unknownAttribute"
    );
}

/// R8, R18: an `approvalOnly` transition fired directly is `TRANSITION_NOT_ALLOWED`, and an
/// approval admits it.
#[test]
fn an_approval_only_transition_is_admitted_by_an_approval_alone() {
    let mut submit = transition("submit", &["draft"], "sent");
    submit.approval_only = true;
    let error = admitted(&submit, "draft", &firing("submit"), false).unwrap_err();
    assert_eq!(code(&error), TRANSITION_NOT_ALLOWED);
    admitted(&submit, "draft", &firing("submit"), true).unwrap();
}

async fn evaluated(
    transition: &Transition,
    before: &Value,
    after: &Value,
) -> BTreeMap<(String, String), Result<Value, Diagnostic>> {
    let collection = tools(lifecycle(vec![transition.clone()]));
    Stage::new(settings())
        .evaluate(&collection, None, &record(before), &record(after), None)
        .await
        .unwrap()
}

fn guarded(guard: &str) -> Transition {
    let mut t = transition("send", &["draft"], "sent");
    t.guard = Some(guard.to_owned());
    t.guard_message = Some("not yet".to_owned());
    t
}

fn key() -> (String, String) {
    ("flow".to_owned(), "send".to_owned())
}

/// R5, R30: a guard reads the record as the pipeline holds it, a field the caller may not read
/// included, and `PRIORVALUE` reads the stored value, not the one the write carries.
#[tokio::test]
async fn guard_judged_on_stored_values() {
    // The guard reads a server-only field: it is judged on the stored value whoever asks.
    let t = guarded("secret = \"open\"");
    let results = evaluated(
        &t,
        &json!({"secret": "open", "size": 1}),
        &json!({"secret": "open", "size": 1}),
    )
    .await;
    assert_eq!(results[&key()], Ok(json!(true)));
    let results = evaluated(&t, &json!({"secret": "shut"}), &json!({"secret": "shut"})).await;
    assert_eq!(results[&key()], Ok(json!(false)));

    // The prior value is the stored one; the after image carries the write's.
    let t = guarded("PRIORVALUE(size) = 9 && size = 4");
    let results = evaluated(&t, &json!({"size": 9}), &json!({"size": 4})).await;
    assert_eq!(results[&key()], Ok(json!(true)));
    let results = evaluated(&t, &json!({"size": 8}), &json!({"size": 4})).await;
    assert_eq!(results[&key()], Ok(json!(false)));

    // The verdicts: true passes, false and null are the guard message, and nothing carries a value.
    let transition = guarded("size > 5");
    judge("flow", &transition, Some(&Ok(json!(true)))).unwrap();
    for result in [Ok(json!(false)), Ok(Value::Null)] {
        let error = judge("flow", &transition, Some(&result)).unwrap_err();
        let WriteError::Rule(errors) = &error else {
            panic!("{error:?}")
        };
        assert_eq!(errors[0].code.as_deref(), Some(TRANSITION_GUARD_FAILED));
        assert_eq!(errors[0].message, "not yet");
        assert_eq!(errors[0].meta["transition"], "send");
    }
}

/// R30: a guard that cannot be evaluated refuses the firing, naming the lifecycle and the
/// transition and no value; a listing counts it false (R19).
#[tokio::test]
async fn guard_error_fails_closed() {
    let t = guarded("1 / size > 0");
    let results = evaluated(&t, &json!({"size": 0}), &json!({"size": 0})).await;
    let failed = results[&key()].clone();
    assert!(failed.is_err(), "{failed:?}");
    let error = judge("flow", &t, Some(&failed)).unwrap_err();
    assert_eq!(code(&error), TRANSITION_GUARD_ERROR);
    let WriteError::Conflict { detail, meta, .. } = &error else {
        panic!("{error:?}")
    };
    assert!(detail.contains("send") && detail.contains("flow"), "{detail}");
    assert_eq!(meta["lifecycle"], "flow");
    assert!(
        !format!("{error:?}").contains('0'),
        "no value in the refusal: {error:?}"
    );
    // A result that is missing closes too.
    assert_eq!(code(&judge("flow", &t, None).unwrap_err()), TRANSITION_GUARD_ERROR);
    // A listing counts a failing guard false.
    let collection = tools(lifecycle(vec![t.clone()]));
    let stored = record(&json!({"size": 0, "stage": "draft"}));
    let open = Stage::new(settings())
        .evaluate(&collection, None, &stored, &stored, None)
        .await
        .unwrap();
    assert!(open[&key()].is_err());
}

/// R19: the list holds the transitions of the state, with a permission held or an `approvalOnly`
/// flag, and the guards that hold; a caller who may not edit sees none.
#[test]
fn the_listing_is_per_state_permission_and_guard() {
    let mut send = transition("send", &["draft"], "sent");
    send.permission = Some("SEND_QUOTES".to_owned());
    let mut submit = transition("submit", &["draft"], "sent");
    submit.approval_only = true;
    let mut guarded = transition("guarded", &["draft"], "done");
    guarded.guard = Some("size > 5".to_owned());
    let plain = transition("plain", &["draft", "sent"], "done");
    let collection = tools(lifecycle(vec![send, submit, guarded, plain]));
    let stored = record(&json!({"stage": "draft"}));
    let guards = BTreeMap::from([(("flow".to_owned(), "guarded".to_owned()), false)]);
    let names = |listing: &[Value]| -> Vec<String> {
        listing[0]["available"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let none = |_: &str| false;
    let listing = listing(&collection, &stored, true, &none, &guards);
    assert_eq!(listing[0]["state"], "draft");
    assert_eq!(names(&listing), ["submit", "plain"]);
    assert_eq!(listing[0]["available"][0]["approvalOnly"], true);
    let holds = |permission: &str| permission == "SEND_QUOTES";
    let held = super::listing(&collection, &stored, true, &holds, &BTreeMap::new());
    assert_eq!(names(&held), ["send", "submit", "guarded", "plain"]);
    assert!(names(&super::listing(&collection, &stored, false, &holds, &BTreeMap::new())).is_empty());
    let moved = record(&json!({"stage": "sent"}));
    assert_eq!(
        names(&super::listing(&collection, &moved, true, &holds, &BTreeMap::new())),
        ["plain"]
    );
}

/// R11, R12: stage 4b refuses a change of the bound field except by the firing, drops a stored
/// value resent, and admits a create state; a blank create takes the initial state.
#[test]
fn the_bound_field_changes_only_through_a_transition() {
    let collection = tools(lifecycle(vec![transition("send", &["draft"], "sent")]));
    let actor = Actor::Platform(PlatformWriter::APPROVALS);
    let request = Request::testing(&actor, None, None);
    let same = |_: &str, value: &Value| value.clone();
    let stored = record(&json!({"stage": "draft"}));

    let mut body = record(&json!({"stage": "sent"}));
    let error = managed(&request, &collection, &mut body, Some(&stored), &same).unwrap_err();
    let WriteError::Validation(errors) = &error else {
        panic!("{error:?}")
    };
    assert_eq!(errors[0].code.as_deref(), Some(TRANSITION_MANAGED));
    assert_eq!(errors[0].field.as_deref(), Some("stage"));

    let mut body = record(&json!({"stage": "draft", "size": 2}));
    managed(&request, &collection, &mut body, Some(&stored), &same).unwrap();
    assert!(!body.contains_key("stage"), "the stored value is no change");

    // The firing's own write passes.
    let firing_request = request.transitioning(Transitioning {
        lifecycle: "flow",
        transition: "send",
    });
    let mut body = record(&json!({"stage": "sent"}));
    managed(&firing_request, &collection, &mut body, Some(&stored), &same).unwrap();
    assert_eq!(body["stage"], "sent");

    // A create: its states, nothing else, and a blank takes the initial one.
    let mut body = record(&json!({"stage": "draft"}));
    managed(&request, &collection, &mut body, None, &same).unwrap();
    let mut body = record(&json!({"stage": "done"}));
    assert!(managed(&request, &collection, &mut body, None, &same).is_err());
    let mut body = record(&json!({"stage": ""}));
    managed(&request, &collection, &mut body, None, &same).unwrap();
    initial(&collection, &mut body);
    assert_eq!(body["stage"], "draft");
}

/// R9: a state no path from the initial or a create state reaches is named.
#[test]
fn unreachable_states_are_named() {
    let states: Vec<String> = ["draft", "sent", "done", "lost"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    let edges = vec![
        (vec!["draft".to_owned()], "sent".to_owned()),
        (vec!["sent".to_owned()], "done".to_owned()),
    ];
    assert_eq!(unreachable(&states, "draft", &[], &edges), ["lost"]);
    assert!(unreachable(&states, "draft", &["lost".to_owned()], &edges).is_empty());
}

/// R14: a transition name that is ambiguous across lifecycles needs the lifecycle's name.
#[test]
fn a_transition_is_resolved_by_name() {
    let mut collection = tools(lifecycle(vec![transition("send", &["draft"], "sent")]));
    let mut other = collection.lifecycles[0].clone();
    other.name = "other".to_owned();
    other.field = "code".to_owned();
    collection.lifecycles.push(other);
    let error = resolve(&collection, &firing("send")).unwrap_err();
    assert_eq!(code(&error), "required");
    let named = Firing {
        lifecycle: Some("other".to_owned()),
        ..firing("send")
    };
    assert_eq!(resolve(&collection, &named).unwrap().0.name, "other");
    assert_eq!(code(&resolve(&collection, &firing("nope")).unwrap_err()), "reference");
}
