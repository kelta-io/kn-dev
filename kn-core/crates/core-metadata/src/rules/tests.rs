//! Unit tests of the rule stage (spec p2/26).

#![allow(clippy::unwrap_used)]

use std::sync::Mutex;

use core_model::RuleEvent;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use super::*;
use crate::hooks::Hooks;
use crate::pipeline::Request;
use crate::testing::{Fixture, begin, body};
use crate::{Actor, Written};

fn rule(name: &str, expression: &str, severity: RuleSeverity) -> ValidationRule {
    ValidationRule {
        name: name.to_owned(),
        expression: expression.to_owned(),
        message: format!("{name} failed"),
        field: None,
        evaluate_on: RuleEvent::CreateAndUpdate,
        severity,
        enforce_on_client: false,
    }
}

fn tools(f: &Fixture) -> Collection {
    let mut tools = f.collection("tools").clone();
    tools.rules = vec![rule("always", "true", RuleSeverity::Error)];
    tools
}

/// Records whether each write it sees is a create, and the stored record it was given.
#[derive(Default)]
struct Counting {
    seen: Mutex<Vec<bool>>,
    befores: Mutex<Vec<Option<Record>>>,
}

impl RuleHook for Counting {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tenant: Option<TenantId>,
        create: bool,
        before: Option<&'a Record>,
        _after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<RuleWarning>, WriteError>> {
        self.seen.lock().unwrap().push(create);
        self.befores.lock().unwrap().push(before.cloned());
        Box::pin(async { Ok(Vec::new()) })
    }
}

async fn counted(pool: PgPoolOptions, connect: PgConnectOptions) -> (Fixture, Arc<Counting>) {
    let hook = Arc::new(Counting::default());
    let hooks = crate::guards::SystemDefinitionGuard::bind(Hooks::builder()).rules_every("count", hook.clone());
    (Fixture::with_hooks(pool, connect, hooks).await, hook)
}

async fn create(f: &Fixture, actor: &Actor, collection: &Collection, value: Value) -> Written {
    let db = f.tdb.db();
    let mut tx = begin(&db, f.tenant).await;
    let request = Request::testing(actor, None, None);
    let written = f
        .pipeline
        .create(&mut Tx::Tenant(&mut tx), &request, collection, body(value))
        .await;
    f.finish(tx, written).await.unwrap()
}

async fn update(f: &Fixture, actor: &Actor, collection: &Collection, id: Uuid, value: Value) -> Written {
    let db = f.tdb.db();
    let mut tx = begin(&db, f.tenant).await;
    let request = Request::testing(actor, None, None);
    let written = f
        .pipeline
        .update(&mut Tx::Tenant(&mut tx), &request, collection, id, body(value))
        .await;
    f.finish(tx, written).await.unwrap()
}

fn id_of(written: &Written) -> Uuid {
    Uuid::parse_str(written.record["id"].as_str().unwrap()).unwrap()
}

/// R12: every writer reaches the pipeline, and its create, update and revert run the stage; a
/// platform admin is a caller like any other.
#[sqlx::test(migrations = false)]
async fn every_pipeline_path_runs_rules(pool: PgPoolOptions, connect: PgConnectOptions) {
    struct Anyone;
    impl crate::history::RecordAccess for Anyone {
        fn can_read(&self, _: &Collection, _: Uuid) -> bool {
            true
        }
    }
    let (f, hook) = counted(pool, connect).await;
    let tools = tools(&f);
    let user = f.user();
    let written = create(&f, &user, &tools, json!({"name": "a", "size": 1})).await;
    update(&f, &user, &tools, id_of(&written), json!({"size": 2})).await;
    let db = f.tdb.db();
    let mut tx = begin(&db, f.tenant).await;
    let request = Request::testing(&user, None, None);
    let reverted = f
        .pipeline
        .revert(&mut Tx::Tenant(&mut tx), &request, &tools, id_of(&written), 1, &Anyone)
        .await;
    f.finish(tx, reverted).await.unwrap();
    let admin = Actor::PlatformAdmin {
        user_id: Uuid::now_v7(),
        home_tenant_id: f.tenant,
    };
    create(&f, &admin, &tools, json!({"name": "b"})).await;
    assert_eq!(*hook.seen.lock().unwrap(), [true, false, false, true]);
}

/// C6: a platform writer's records load whatever the rules say, and an integrity write skips them.
#[sqlx::test(migrations = false)]
async fn platform_actor_skips_rules(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, hook) = counted(pool, connect).await;
    let tools = tools(&f);
    let written = create(&f, &Actor::MIGRATE, &tools, json!({"name": "a"})).await;
    update(&f, &Actor::MIGRATE, &tools, id_of(&written), json!({"size": 2})).await;
    let user = f.user();
    let db = f.tdb.db();
    let mut tx = begin(&db, f.tenant).await;
    let request = Request::testing(&user, None, None).keeping_integrity();
    let cleared = f
        .pipeline
        .update(
            &mut Tx::Tenant(&mut tx),
            &request,
            &tools,
            id_of(&written),
            body(json!({"size": 3})),
        )
        .await;
    f.finish(tx, cleared).await.unwrap();
    assert!(hook.seen.lock().unwrap().is_empty());
}

fn run(rule: ValidationRule, record: &Value) -> Result<Vec<RuleWarning>, WriteError> {
    let mut collection = crate::testing::registry_with(crate::testing::TEST_FILES, Vec::new())
        .get("tools")
        .unwrap()
        .clone();
    collection.rules = vec![rule];
    let plan = Plan::compile(&collection).unwrap();
    let environment = Environment::new("2026-11-06T00:00:00Z", "UTC").unwrap();
    let results = plan.formulas.evaluate(
        record.as_object().unwrap(),
        Some(&plan.rules.iter().map(|(root, _)| root.clone()).collect()),
        |_| true,
        &environment,
        Limits::default(),
    );
    let null = Value::Null;
    decide(plan.rules.iter().map(|(root, rule)| {
        let result = match results.errors.get(root) {
            Some(error) => Err(error),
            None => Ok(results.values.get(root).unwrap_or(&null)),
        };
        (rule, result)
    }))
}

/// C9: a rule over a blank field has no error condition, whichever severity it has.
#[test]
fn null_result_passes() {
    let null = Value::Null;
    let rule = rule("blank", "size > 5", RuleSeverity::Error);
    assert!(decide(std::iter::once((&rule, Ok(&null)))).unwrap().is_empty());
    assert!(run(rule, &json!({"name": "a"})).unwrap().is_empty());
}

/// R2, R8, Q1: a true `ERROR` rule refuses, a true `WARNING` rule reports, and a rule that cannot
/// run refuses as an `ERROR` and reports as a `WARNING`.
#[test]
fn the_answer_follows_the_severity() {
    let refused = run(rule("big", "size > 5", RuleSeverity::Error), &json!({"size": 9})).unwrap_err();
    let WriteError::Rule(errors) = refused else {
        panic!("not a rule error");
    };
    assert_eq!(errors[0].code(), VALIDATION_RULE_FAILED);
    assert_eq!(errors[0].meta["rule"], "big");

    let warned = run(rule("big", "size > 5", RuleSeverity::Warning), &json!({"size": 9})).unwrap();
    assert_eq!(warned[0].message, "big failed");

    let failing = "1 / (size - size) > 0";
    let refused = run(rule("div", failing, RuleSeverity::Error), &json!({"size": 9})).unwrap_err();
    let WriteError::Rule(errors) = refused else {
        panic!("not a rule error");
    };
    assert_eq!(errors[0].code(), VALIDATION_RULE_ERROR);
    assert_eq!(errors[0].meta["diagnostics"][0]["code"], "DIVISION_BY_ZERO");

    let warned = run(rule("div", failing, RuleSeverity::Warning), &json!({"size": 9})).unwrap();
    assert!(warned[0].message.starts_with("The rule could not run"), "{warned:?}");
}

/// A compile refuses what is not a boolean, and keeps a rule that is always blank.
#[test]
fn a_rule_must_be_boolean() {
    let collection = crate::testing::registry_with(crate::testing::TEST_FILES, Vec::new())
        .get("tools")
        .unwrap()
        .clone();
    let formulas = CollectionFormulas::compile(&collection, stored_limits()).unwrap();
    assert_eq!(
        compile(&formulas, "size + 1", stored_limits()).unwrap_err().code,
        "RETURN_TYPE"
    );
    assert!(compile(&formulas, "size > 1", stored_limits()).is_ok());
}

/// Kn-dev spec p2/47 R18: the rule hook gets the stored record of an update, and none on a create.
#[sqlx::test(migrations = false)]
async fn rule_sees_the_before_image(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, hook) = counted(pool, connect).await;
    let tools = tools(&f);
    let user = f.user();
    let written = create(&f, &user, &tools, json!({"name": "a", "size": 1})).await;
    update(&f, &user, &tools, id_of(&written), json!({"size": 2})).await;
    let befores = hook.befores.lock().unwrap();
    assert_eq!(befores.len(), 2);
    assert!(befores[0].is_none());
    assert_eq!(befores[1].as_ref().unwrap()["size"], json!(1));
}

/// Kn-dev spec p2/47 R19: a rule that reads a prior value follows the same skip as every rule: a
/// platform writer's create and update run none.
#[sqlx::test(migrations = false)]
async fn platform_actor_skips_prior_value_rules(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, hook) = counted(pool, connect).await;
    let mut tools = f.collection("tools").clone();
    tools.rules = vec![rule("never_shrinks", "size < PRIORVALUE(size)", RuleSeverity::Error)];
    let written = create(&f, &Actor::MIGRATE, &tools, json!({"name": "a", "size": 5})).await;
    update(&f, &Actor::MIGRATE, &tools, id_of(&written), json!({"size": 1})).await;
    assert!(hook.seen.lock().unwrap().is_empty());
}

/// Evaluates `rule` the way [`Stage`] does, with the stored record's prior values.
fn run_prior(rule: ValidationRule, after: &Value, before: Option<&Value>) -> Result<Vec<RuleWarning>, WriteError> {
    let mut collection = crate::testing::registry_with(crate::testing::TEST_FILES, Vec::new())
        .get("tools")
        .unwrap()
        .clone();
    collection.rules = vec![rule];
    let plan = Plan::compile(&collection).unwrap();
    let mut record = after.as_object().unwrap().clone();
    for field in &plan.priors {
        let stored = before.and_then(|b| b.get(field)).cloned().unwrap_or(Value::Null);
        record.insert(format!("{}{field}", core_formula::PRIOR_PREFIX), stored);
    }
    let environment = Environment::new("2026-11-06T00:00:00Z", "UTC").unwrap();
    let results = plan.formulas.evaluate(
        &record,
        Some(&plan.rules.iter().map(|(root, _)| root.clone()).collect()),
        |_| true,
        &environment,
        Limits::default(),
    );
    let null = Value::Null;
    decide(plan.rules.iter().map(|(root, rule)| {
        let result = match results.errors.get(root) {
            Some(error) => Err(error),
            None => Ok(results.values.get(root).unwrap_or(&null)),
        };
        (rule, result)
    }))
}

/// Kn-dev spec p2/47 R16: `PRIORVALUE` and `ISCHANGED` compare the write with the stored record.
#[test]
fn prior_value_functions_compare_with_the_stored_record() {
    let never_shrinks = || rule("never_shrinks", "size < PRIORVALUE(size)", RuleSeverity::Error);
    assert!(
        run_prior(never_shrinks(), &json!({"size": 7}), Some(&json!({"size": 5})))
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        run_prior(never_shrinks(), &json!({"size": 3}), Some(&json!({"size": 5}))),
        Err(WriteError::Rule(_))
    ));
    // On a create the stored value is null: the comparison is blank, which passes.
    assert!(
        run_prior(never_shrinks(), &json!({"size": 3}), None)
            .unwrap()
            .is_empty()
    );
    let frozen_name = || rule("frozen_name", "ISCHANGED(name)", RuleSeverity::Error);
    assert!(
        run_prior(frozen_name(), &json!({"name": "a"}), Some(&json!({"name": "a"})))
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        run_prior(frozen_name(), &json!({"name": "b"}), Some(&json!({"name": "a"}))),
        Err(WriteError::Rule(_))
    ));
    // On a create, ISCHANGED is true for a field that has a value.
    assert!(matches!(
        run_prior(frozen_name(), &json!({"name": "a"}), None),
        Err(WriteError::Rule(_))
    ));
}

/// Kn-dev spec p2/47 R16: every other boolean condition refuses the prior-value functions.
#[test]
fn prior_value_is_refused_outside_a_rule() {
    let collection = crate::testing::registry_with(crate::testing::TEST_FILES, Vec::new())
        .get("tools")
        .unwrap()
        .clone();
    let error = check_condition(&collection, "ISCHANGED(size)", Limits::default()).unwrap_err();
    assert_eq!(error.code, "PRIOR_VALUE_UNAVAILABLE");
    let formulas = CollectionFormulas::compile(&collection, stored_limits()).unwrap();
    assert!(compile(&formulas, "size < PRIORVALUE(size)", Limits::default()).is_err());
    assert!(compile_rule(&formulas, "size < PRIORVALUE(size)", Limits::default()).is_ok());
}
