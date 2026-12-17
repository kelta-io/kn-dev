//! The evaluation core over in-memory rows (spec p10/20 R7–R14, R16).

use jiff::Timestamp;
use jiff::civil::Date;
use serde_json::{Map, Value};
use uuid::Uuid;

use super::fake::Fake;
use super::{Evaluator, Limits};
use crate::evaluate::{self, Operation};
use crate::model::{Calendar, DayKind, Exception, Roll, WorkRule};
use crate::{CalendarError, tz};

fn now() -> Timestamp {
    "2026-01-01T00:00:00Z".parse().expect("now")
}

fn d(text: &str) -> Date {
    text.parse().expect("date")
}

fn error_name(error: &CalendarError) -> &'static str {
    match error {
        CalendarError::NotDefined { .. } => "NotDefined",
        CalendarError::NoWorkingDay { .. } => "NoWorkingDay",
        CalendarError::RangeTooLarge { .. } => "RangeTooLarge",
        CalendarError::UnknownCalendar(_) => "UnknownCalendar",
        CalendarError::UnknownSchedule(_) => "UnknownSchedule",
        CalendarError::UnknownRule(_) => "UnknownRule",
        CalendarError::NotSpecified => "NotSpecified",
        CalendarError::Argument { .. } => "Argument",
        CalendarError::Store(_) => "Store",
    }
}

/// Runs every case of the shared vectors file through the evaluation request.
async fn run_vectors() -> usize {
    let (fake, vectors) = Fake::from_vectors();
    let mut evaluator = Evaluator::new(fake, Limits::default());
    let cases = vectors["cases"].as_array().expect("cases").clone();
    for case in &cases {
        let operation = Operation::parse(case["operation"].as_str().expect("operation")).expect("known operation");
        let mut attributes: Map<String, Value> = case["args"].as_object().expect("args").clone();
        attributes.insert("calendar".into(), case["calendar"].clone());
        let answer = evaluate::run(&mut evaluator, operation, &attributes, None, now()).await;
        let expect = &case["expect"];
        match (answer, expect.get("error")) {
            (Ok(answer), None) => assert_eq!(&answer.result, expect, "{case}"),
            (Err(error), Some(name)) => assert_eq!(error_name(&error), name.as_str().expect("name"), "{case}"),
            (other, _) => panic!("{case}: got {other:?}"),
        }
    }
    cases.len()
}

/// Spec p10/20 R10: the shared vectors (`kn-protocol/schemas/calendars/vectors.json`).
#[tokio::test]
async fn add_between_roll_vectors() {
    assert!(run_vectors().await >= 50);
}

/// Spec p10/20 R7 (1): a child's day row beats its parent's, either way.
#[tokio::test]
async fn child_exception_beats_parent() {
    let (fake, _) = Fake::from_vectors();
    let mut evaluator = Evaluator::new(fake, Limits::default());
    let base = evaluator.chain("base").await.expect("base");
    let child = evaluator.chain("child").await.expect("child");
    // The parent's holiday is a working day for the child; the child's holiday is the child's alone.
    assert!(!evaluator.is_working_day(&base, d("2026-04-06")).await.expect("base"));
    assert!(evaluator.is_working_day(&child, d("2026-04-06")).await.expect("child"));
    assert!(evaluator.is_working_day(&base, d("2026-04-07")).await.expect("base"));
    assert!(!evaluator.is_working_day(&child, d("2026-04-07")).await.expect("child"));
    assert_eq!(child.keys(), ["child", "base"]);
}

/// Spec p10/20 R7 (2): the work week is the first covering rule of the chain.
#[tokio::test]
async fn rule_chain_picks_first_covering() {
    let (mut fake, _) = Fake::from_vectors();
    let child = fake
        .calendars
        .iter()
        .find(|c| c.key == "child")
        .map(|c| c.id)
        .expect("child");
    // A rule of the child's own for 2027 that works Sunday to Thursday; the parent's Mon–Fri covers the rest.
    fake.rules.push(WorkRule {
        calendar: child,
        from: d("2027-01-01"),
        to: Some(d("2027-12-31")),
        work_days: WorkRule::bits([7, 1, 2, 3, 4]),
    });
    let mut evaluator = Evaluator::new(fake, Limits::default());
    let chain = evaluator.chain("child").await.expect("chain");
    // 2026-11-01 is a Sunday: the parent's week, so not worked.
    assert!(!evaluator.is_working_day(&chain, d("2026-11-01")).await.expect("2026"));
    // 2027-01-03 is a Sunday in the child's own rule, 2027-01-01 a Friday it does not work.
    assert!(
        evaluator
            .is_working_day(&chain, d("2027-01-03"))
            .await
            .expect("2027 sunday")
    );
    assert!(
        !evaluator
            .is_working_day(&chain, d("2027-01-01"))
            .await
            .expect("2027 friday")
    );
    // Rules are checked by their own coverage, not the chain's.
    assert!(
        evaluator
            .is_working_day(&chain, d("2028-01-03"))
            .await
            .expect("2028 monday")
    );
}

/// Spec p10/20 R7 (3): no rule anywhere in the chain is `NotDefined`, never a guess.
#[tokio::test]
async fn undefined_date_is_not_a_guess() {
    let (fake, _) = Fake::from_vectors();
    let mut evaluator = Evaluator::new(fake, Limits::default());
    let short = evaluator.chain("short").await.expect("short");
    let error = evaluator
        .is_working_day(&short, d("2027-02-01"))
        .await
        .expect_err("undefined");
    match error {
        CalendarError::NotDefined { calendar, date } => {
            assert_eq!((calendar.as_str(), date.to_string().as_str()), ("short", "2027-02-01"));
        }
        other => panic!("{other:?}"),
    }
    // A day row decides before the work week is asked.
    let mut fake = Fake::from_vectors().0;
    let short = fake
        .calendars
        .iter()
        .find(|c| c.key == "short")
        .map(|c| c.id)
        .expect("short");
    fake.days.push(Exception {
        calendar: short,
        date: d("2027-02-01"),
        kind: DayKind::Working,
    });
    let mut evaluator = Evaluator::new(fake, Limits::default());
    let chain = evaluator.chain("short").await.expect("short");
    assert!(
        evaluator
            .is_working_day(&chain, d("2027-02-01"))
            .await
            .expect("exception")
    );
}

/// Spec p10/20 R11: a calendar of all holidays cannot loop, and a walk has a bound.
#[tokio::test]
async fn bounds() {
    let (mut fake, _) = Fake::from_vectors();
    let closed = Uuid::now_v7();
    fake.calendars.push(Calendar {
        id: closed,
        key: "closed".into(),
        zone: tz::zone("UTC").expect("utc"),
        time_zone: "UTC".into(),
        parent: None,
        active: true,
    });
    fake.rules.push(WorkRule {
        calendar: closed,
        from: d("2020-01-01"),
        to: None,
        work_days: WorkRule::bits([1]),
    });
    // Every Monday of 2026 and 2027 is a holiday.
    let mut monday = d("2026-01-05");
    while monday < d("2028-01-01") {
        fake.days.push(Exception {
            calendar: closed,
            date: monday,
            kind: DayKind::Holiday,
        });
        monday = monday.checked_add(jiff::ToSpan::days(7)).expect("add");
    }
    let mut evaluator = Evaluator::new(
        fake,
        Limits {
            max_shift_days: 31,
            max_range_days: 100,
            ..Limits::default()
        },
    );
    let chain = evaluator.chain("closed").await.expect("chain");
    let error = evaluator
        .add_working_days(&chain, d("2026-02-01"), 1, None)
        .await
        .expect_err("no working day");
    assert!(
        matches!(error, CalendarError::NoWorkingDay { limit: 31, .. }),
        "{error:?}"
    );
    let base = evaluator.chain("base").await.expect("base");
    let error = evaluator
        .working_days_between(&base, d("2026-01-01"), d("2026-06-01"))
        .await
        .expect_err("too large");
    assert!(
        matches!(error, CalendarError::RangeTooLarge { limit: 100 }),
        "{error:?}"
    );
    let error = evaluator
        .add_working_days(&base, d("2026-01-01"), 200, None)
        .await
        .expect_err("too large");
    assert!(
        matches!(error, CalendarError::RangeTooLarge { limit: 100 }),
        "{error:?}"
    );
    // A year of working days needs no more than the range.
    assert_eq!(
        evaluator
            .roll(&base, d("2026-04-04"), Roll::Following)
            .await
            .expect("roll"),
        d("2026-04-07")
    );
}

/// Spec p10/20 R11: day rows are loaded for a window once, for the whole chain, not per date.
#[tokio::test]
async fn loads_each_window_once() {
    let (fake, _) = Fake::from_vectors();
    let mut evaluator = Evaluator::new(fake, Limits::default());
    let chain = evaluator.chain("child").await.expect("chain");
    let before = evaluator.store().day_queries.len();
    let ahead = evaluator
        .add_working_days(&chain, d("2026-04-07"), 10, None)
        .await
        .expect("add");
    assert_eq!(ahead, d("2026-04-21"));
    // Ten steps, one query; asking again for the same window asks nothing.
    assert_eq!(evaluator.store().day_queries.len() - before, 1);
    evaluator
        .add_working_days(&chain, d("2026-04-07"), 5, None)
        .await
        .expect("again");
    assert_eq!(evaluator.store().day_queries.len() - before, 1);
    // The chain's rows come once for the chain, however many operations ask.
    assert_eq!(evaluator.store().row_queries, 1);
}

/// Spec p10/20 R16: nothing outlives a request: a new evaluator reads the rows again.
#[tokio::test]
async fn no_cache_outlives_a_request() {
    let (fake, _) = Fake::from_vectors();
    let mut first = Evaluator::new(fake, Limits::default());
    let chain = first.chain("base").await.expect("chain");
    assert!(first.is_working_day(&chain, d("2026-04-08")).await.expect("working"));
    // A holiday written after: the same evaluator keeps its memo, a new one (the next request) sees it.
    let mut rows = std::mem::take(first.store());
    let base = rows
        .calendars
        .iter()
        .find(|c| c.key == "base")
        .map(|c| c.id)
        .expect("base");
    rows.days.push(Exception {
        calendar: base,
        date: d("2026-04-08"),
        kind: DayKind::Holiday,
    });
    assert!(first.is_working_day(&chain, d("2026-04-08")).await.expect("memo"));
    let mut second = Evaluator::new(rows, Limits::default());
    let chain = second.chain("base").await.expect("chain");
    assert!(!second.is_working_day(&chain, d("2026-04-08")).await.expect("fresh"));
}

/// Spec p10/20 R2, R17, R18: no calendar named and no default; an unknown or inactive one.
#[tokio::test]
async fn calendars_are_named() {
    let (mut fake, _) = Fake::from_vectors();
    fake.calendars
        .iter_mut()
        .filter(|c| c.key == "short")
        .for_each(|c| c.active = false);
    let mut evaluator = Evaluator::new(fake, Limits::default());
    let mut attributes = Map::new();
    attributes.insert("date".into(), Value::String("2026-04-02".into()));
    let none = evaluate::run(&mut evaluator, Operation::IsWorkingDay, &attributes, None, now()).await;
    assert!(matches!(none, Err(CalendarError::NotSpecified)));
    let default = evaluate::run(
        &mut evaluator,
        Operation::IsWorkingDay,
        &attributes,
        Some("base"),
        now(),
    )
    .await
    .expect("default");
    assert_eq!(default.result, Value::Bool(true));
    assert_eq!(default.chain, ["base"]);
    attributes.insert("calendar".into(), Value::String("short".into()));
    let inactive = evaluate::run(&mut evaluator, Operation::IsWorkingDay, &attributes, None, now()).await;
    assert!(matches!(inactive, Err(CalendarError::UnknownCalendar(_))));
    attributes.insert("calendar".into(), Value::String("nobody".into()));
    let unknown = evaluate::run(&mut evaluator, Operation::IsWorkingDay, &attributes, None, now()).await;
    assert!(matches!(unknown, Err(CalendarError::UnknownCalendar(_))));
}

/// Spec p10/20 R18: a missing attribute is `required`, an unused one `notApplicable`, a bad date `invalidDate`.
#[tokio::test]
async fn attributes_are_checked() {
    let (fake, _) = Fake::from_vectors();
    let mut evaluator = Evaluator::new(fake, Limits::default());
    let ask = |operation, pairs: &[(&str, Value)]| {
        let mut attributes: Map<String, Value> = pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect();
        attributes.insert("calendar".into(), Value::String("base".into()));
        (operation, attributes)
    };
    let code = |answer: Result<evaluate::Evaluation, CalendarError>| match answer {
        Err(CalendarError::Argument { field, code, .. }) => format!("{field}:{code}"),
        other => panic!("{other:?}"),
    };
    let s = |text: &str| Value::String(text.to_owned());
    let (op, attrs) = ask(Operation::IsWorkingDay, &[]);
    assert_eq!(
        code(evaluate::run(&mut evaluator, op, &attrs, None, now()).await),
        "date:required"
    );
    let (op, attrs) = ask(
        Operation::IsWorkingDay,
        &[("date", s("2026-04-02")), ("days", Value::from(2))],
    );
    assert_eq!(
        code(evaluate::run(&mut evaluator, op, &attrs, None, now()).await),
        "days:notApplicable"
    );
    let (op, attrs) = ask(Operation::IsWorkingDay, &[("date", s("2026-4-2"))]);
    assert_eq!(
        code(evaluate::run(&mut evaluator, op, &attrs, None, now()).await),
        "date:format"
    );
    let (op, attrs) = ask(
        Operation::AddWorkingDays,
        &[("date", s("2026-04-02")), ("days", s("two"))],
    );
    assert_eq!(
        code(evaluate::run(&mut evaluator, op, &attrs, None, now()).await),
        "days:type"
    );
    let (op, attrs) = ask(
        Operation::CutoffReached,
        &[
            ("rule", s("input-window")),
            ("referenceDate", s("2026-04-15")),
            ("at", s("2026-04-27T17:00:00")),
        ],
    );
    assert_eq!(
        code(evaluate::run(&mut evaluator, op, &attrs, None, now()).await),
        "at:format"
    );
    let (op, attrs) = ask(
        Operation::Cutoff,
        &[
            ("rule", s("input-window")),
            ("referenceDate", s("2026-04-15")),
            ("at", s("2026-04-27T17:00:00Z")),
        ],
    );
    assert_eq!(
        code(evaluate::run(&mut evaluator, op, &attrs, None, now()).await),
        "at:notApplicable"
    );
    // `at` defaults to the request's start.
    let (op, attrs) = ask(
        Operation::CutoffReached,
        &[("rule", s("input-window")), ("referenceDate", s("2026-04-15"))],
    );
    let early = evaluate::run(&mut evaluator, op, &attrs, None, now())
        .await
        .expect("early");
    assert_eq!(early.result, Value::Bool(false));
    let late = "2026-05-01T00:00:00Z".parse().expect("late");
    let reached = evaluate::run(&mut evaluator, op, &attrs, None, late)
        .await
        .expect("late");
    assert_eq!(reached.result, Value::Bool(true));
}

/// Spec p10/20 R14, R19: a cutoff answers the period and the rolled anchor in `meta`; the tool adds `reached`.
#[tokio::test]
async fn anchor_rules() {
    let (fake, _) = Fake::from_vectors();
    let mut evaluator = Evaluator::new(fake, Limits::default());
    let mut attributes = Map::new();
    attributes.insert("calendar".into(), Value::String("base".into()));
    attributes.insert("rule".into(), Value::String("input-window".into()));
    attributes.insert("referenceDate".into(), Value::String("2026-07-10".into()));
    let answer = evaluate::run(&mut evaluator, Operation::Cutoff, &attributes, None, now())
        .await
        .expect("cutoff");
    assert_eq!(answer.meta["anchor"], "2026-07-31");
    assert_eq!(answer.meta["rolled"], "2026-07-30");
    assert_eq!(answer.meta["period"]["start"], "2026-07-01");
    let step: Timestamp = "2026-07-27T15:00:00Z".parse().expect("step");
    let tool = evaluate::run_tool_cutoff(&mut evaluator, &attributes, None, step)
        .await
        .expect("tool");
    assert_eq!(tool.result["reached"], true);
    assert_eq!(tool.result["period"]["end"], "2026-07-31");
    assert_eq!(tool.result["utc"], "2026-07-27T15:00:00Z");
    let before: Timestamp = "2026-07-27T14:59:59Z".parse().expect("before");
    let tool = evaluate::run_tool_cutoff(&mut evaluator, &attributes, None, before)
        .await
        .expect("tool");
    assert_eq!(tool.result["reached"], false);
    // A rule without a schedule has a null period.
    attributes.insert("rule".into(), Value::String("close-of-day".into()));
    let tool = evaluate::run_tool_cutoff(&mut evaluator, &attributes, None, before)
        .await
        .expect("tool");
    assert_eq!(tool.result["period"], Value::Null);
}
