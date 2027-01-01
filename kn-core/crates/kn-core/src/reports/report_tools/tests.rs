#![allow(clippy::unwrap_used)]

use axum::http::StatusCode;
use serde_json::json;

use super::*;

/// R15: the members of a call, and the ones that do not fit.
#[test]
fn a_call_is_read_and_checked() {
    let asked = Asked::read(&json!({"report": "sales", "datasets": ["main"]})).unwrap();
    assert_eq!((asked.report.as_str(), asked.parameters.len()), ("sales", 0));
    assert_eq!(datasets(&asked.rest).unwrap(), Some(vec!["main".to_owned()]));
    let asked = Asked::read(&json!({"report": "sales", "parameters": {"stage": "won"}})).unwrap();
    assert_eq!(asked.parameters["stage"], "won");
    assert_eq!(datasets(&asked.rest).unwrap(), None);
    for given in [
        json!({}),
        json!({"report": 1}),
        json!({"report": "sales", "parameters": [1]}),
    ] {
        assert_eq!(Asked::read(&given).err().unwrap().name, PARAMETERS_INVALID, "{given}");
    }
    for keys in [json!("main"), json!([1])] {
        let rest = Map::from_iter([("datasets".to_owned(), keys)]);
        assert_eq!(datasets(&rest).err().unwrap().name, PARAMETERS_INVALID);
    }
}

/// R16: each refusal has the name a flow catches, and only what may pass soon is `Report.Busy`.
#[test]
fn refusals_map_to_their_names() {
    let status = |code: u16| StatusCode::from_u16(code).unwrap();
    for (code, told, name) in [
        (422, "REPORT_INVALID", INVALID),
        (503, "QUERY_TIMEOUT", TIMED_OUT),
        (403, "FORBIDDEN", FORBIDDEN),
        (404, "NOT_FOUND", NOT_FOUND),
        (429, "TOO_MANY_REPORTS", BUSY),
        (503, "SERVICE_UNAVAILABLE", BUSY),
        (400, "REPORT_PARAMETERS_INVALID", PARAMETERS_INVALID),
        (401, "UNAUTHORIZED", record_tools::ACTOR_UNAVAILABLE),
        (500, "INTERNAL", errors::TASK_FAILED),
    ] {
        assert_eq!(
            refusal(&ApiError::new(status(code), told, "x")).name,
            name,
            "{code} {told}"
        );
    }
}

/// R16: a figure that is missing is an error, never a zero.
#[test]
fn a_missing_figure_is_an_error() {
    assert_eq!(halted_by(&Halt::Refused("main".into())).name, FORBIDDEN);
    assert_eq!(halted_by(&Halt::TooLarge("main".into(), 200)).name, TOO_LARGE);
    assert_eq!(halted_by(&Halt::TimedOut).name, TIMED_OUT);
}

/// R16: a collection whose fields are read needs flow access, one that is only named does not.
#[test]
fn flow_access_covers_what_is_read() {
    let registry = crate::wiring::registry().unwrap();
    let model = Model::new(&registry, Vec::new());
    let report = |path: &str| {
        json!({"datasets": [{
            "key": "main",
            "collection": "flow-runs",
            "groups": {"rows": [{"field": path}]},
            "values": [{"key": "n", "metric": "people"}],
        }]})
    };
    let definition = report("status");
    assert_eq!(metrics_of(&definition), ["people"]);
    let none = BTreeMap::new();
    assert!(!reads(&model, "flow-runs") && !reads(&model, "profiles"));
    assert_eq!(closed_in(&model, &definition, &none).as_deref(), Some("flow-runs"));
    // A metric's own collection counts, and one that is gone is the report's to tell.
    let gone = json!({"datasets": [{"collection": "gone", "values": [{"key": "n", "metric": "people"}]}]});
    assert_eq!(closed_in(&model, &gone, &none), None);
    let metrics = BTreeMap::from([("people".to_owned(), "profiles".to_owned())]);
    assert_eq!(closed_in(&model, &gone, &metrics).as_deref(), Some("profiles"));
}
