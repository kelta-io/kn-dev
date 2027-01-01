//! The question set of Ask (kn-dev spec p11/03 R44, R45): `kn-protocol/schemas/reporting/questions/`.
//! Each question goes through the packaged prompts as kn-core's job sends it, with the answers of a
//! real model that were recorded once. Nothing here calls a model: `scripts/report-questions.sh
//! --record` asks for what is missing and writes it down.
//!
//! A draft passes on its **result**, run by the in-memory evaluator: every expected figure is in
//! it, for the same groups and no others. A figure more beside them does not count, since a rate
//! stands next to the counts it is made of; nor do words, keys, order, totals, or which split is a
//! row and which a column.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use core_llm::{output, protocols, request, template};
use rust_decimal::Decimal;

use super::*;
use crate::explain::{Known, explain};
use crate::sources::{self, Wanted};
use crate::testing::{SYSTEM, World, table};

const PLAIN_LEAST: usize = 85;
/// `reports.ai.max-catalog-bytes` as it is seeded.
const CATALOG: usize = 65_536;
/// `reports.ai.max-attempts` as it is seeded.
const ATTEMPTS: usize = 3;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn set(name: &str) -> PathBuf {
    root().join("kn-protocol/schemas/reporting/questions").join(name)
}

fn json_of(path: &PathBuf) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// What the recordings lack.
struct Missing(Value);

/// Asks the recordings.
struct Model<'a> {
    protocol: &'a str,
    name: &'a str,
    recordings: &'a Value,
    calls: usize,
    tokens: (u64, u64),
    used: Map<String, Value>,
}

impl Model<'_> {
    /// One turn of a packaged prompt: its answer, or the request nobody recorded.
    fn turn(&mut self, prompt: &Value, messages: &[(String, String)], id: &str) -> Result<String, Missing> {
        let system = prompt["system"].as_str().unwrap();
        let most = prompt["parameters"]["maxOutputTokens"].as_u64().unwrap();
        let schema = &prompt["outputSchema"];
        let parameters = json!({"maxOutputTokens": most});
        // The request hash leaves the system text out (spec p10/12 R32), so the key adds it.
        let hash = request::hash(self.protocol, self.name, messages, &parameters, schema);
        let key = format!("{hash}.{}", request::digest(&json!(system)));
        let Some(kept) = self.recordings.get(&key) else {
            let call = protocols::Call {
                model: self.name,
                system,
                messages,
                temperature: None,
                max_output_tokens: most,
                top_p: None,
                output_schema: schema,
            };
            let wire = protocols::build(self.protocol, &call).unwrap();
            let headers: BTreeMap<_, _> = wire.headers.into_iter().collect();
            return Err(Missing(json!({
                "key": key, "question": id, "prompt": prompt["name"], "turn": messages.len().div_ceil(2),
                "path": wire.path, "headers": headers, "body": wire.body,
            })));
        };
        self.calls += 1;
        self.used.insert(key, kept.clone());
        self.tokens.0 += kept["inputTokens"].as_u64().unwrap_or(0);
        self.tokens.1 += kept["outputTokens"].as_u64().unwrap_or(0);
        Ok(kept["text"].as_str().unwrap().to_owned())
    }
}

/// The message a prompt starts with.
fn first(prompt: &Value, variables: &Value) -> Vec<(String, String)> {
    let declared: Vec<&str> = prompt["variables"]["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let template = template::Template::parse(prompt["user"].as_str().unwrap(), &declared).unwrap();
    vec![("user".to_owned(), template.render(variables).unwrap())]
}

/// The cards of a question, as kn-core's `reports::sources::catalog` reads them.
fn catalog(world: &World) -> (Catalog, Facts) {
    let mut facts = world.check(&json!({})).1;
    let mut cards = Vec::new();
    for name in world.all.keys() {
        if SYSTEM.contains(&name.as_str()) {
            continue;
        }
        let metrics: Vec<String> = world
            .metrics
            .values()
            .filter(|metric| &metric.collection == name)
            .map(|metric| metric.name.clone())
            .collect();
        let wanted = Wanted {
            collection: name,
            metrics: &metrics,
            depth: 1,
            through: true,
            leave_out_personal: true,
        };
        let card = loop {
            let (card, needs) = sources::card(&facts, wanted);
            if needs.is_empty() {
                break card;
            }
            world.facts(&needs, &mut facts);
        };
        let Some(mut card) = card else { continue };
        let labels = card.options.iter().map(|(_, asked)| {
            let field = collection_of(world, &asked.collection).field(&asked.field).unwrap();
            let options = field.spec.picklist.as_ref().unwrap()["values"]
                .as_array()
                .unwrap()
                .clone();
            let label = |value: &Value| {
                let own = options.iter().find(|own| &own["value"] == value).unwrap();
                own["label"].as_str().unwrap().to_owned()
            };
            asked.values.iter().map(label).collect()
        });
        let labels = labels.collect();
        card.label(labels);
        cards.push(card);
    }
    (Catalog::new(cards), facts)
}

fn collection_of<'w>(world: &'w World, name: &str) -> &'w core_model::Collection {
    &world.all[name]
}

/// An answer kn-core would keep, or what it asks a repair with (its `reports::drafting::Checks`).
fn judged(world: &World, value: &Value, sent: &Sent) -> Result<Answer, String> {
    let mut answer = read(value, sent, false)?;
    let Some(definition) = answer.definition.take() else {
        return Ok(answer);
    };
    let (checked, facts) = world.check(&definition);
    if let Some(problem) = complaint(&checked.problems) {
        return Err(problem);
    }
    let mut whole = laid_out(definition, &checked, sent);
    let last = world.check(&whole).0;
    if last.sound.is_none() || complaint(&last.problems).is_some() {
        whole.as_object_mut().unwrap().remove("layout");
    }
    // Its words for the reader can be made too.
    assert!(!explain(&whole, &facts, &Known::default()).datasets.is_empty());
    answer.definition = Some(whole);
    Ok(answer)
}

/// The draft a question ends in; `None` when the model was not understood.
fn drafted(
    world: &World,
    question: &Value,
    prompts: &[Value],
    model: &mut Model<'_>,
) -> Result<Option<Answer>, Missing> {
    let id = question["id"].as_str().unwrap();
    let prompt = |name: &str| prompts.iter().find(|own| own["name"] == name).unwrap();
    let text = |name: &str, or: &str| question.get(name).and_then(Value::as_str).unwrap_or(or).to_owned();
    let (words, locale, instructions) = (text("question", ""), text("locale", "en-US"), text("instructions", ""));
    let earlier: Vec<String> = serde_json::from_value(question.get("earlier").cloned().unwrap_or(json!([]))).unwrap();
    let asked = Question {
        text: &words,
        earlier: &earlier,
        locale: &locale,
        instructions: &instructions,
        about: None,
    };
    let sent = match question.get("definition") {
        None => Sent::default(),
        Some(base) => {
            let (checked, facts) = world.check(base);
            assert!(checked.valid(), "{id}: {:?}", checked.problems);
            Sent::of(base, &facts, true)
        }
    };
    let present = question.get("definition").map(collections).unwrap_or_default();
    let (catalog, facts) = catalog(world);
    let max = question
        .get("catalogBytes")
        .and_then(Value::as_u64)
        .map_or(CATALOG, |own| own as usize);
    let cards = match catalog.whole(max) {
        Some(cards) => cards,
        None => {
            let index = catalog.index(max);
            let own = prompt("core-report-pick");
            let messages = first(own, &variables(asked, &index, &sent, &facts));
            let text = model.turn(own, &messages, id)?;
            let Ok(picked) = output::check(&text, &own["outputSchema"], 10_000) else {
                return Ok(None);
            };
            let cards = catalog.picked(&catalog.named(&picked, &present), max);
            if cards.is_empty() { index } else { cards }
        }
    };
    let own = prompt("core-report-draft");
    let mut messages = first(own, &variables(asked, &cards, &sent, &facts));
    let mut questions = Vec::new();
    for _ in 0..ATTEMPTS {
        let text = model.turn(own, &messages, id)?;
        let repair = match output::check(&text, &own["outputSchema"], 10_000) {
            Ok(value) => {
                if let Ok(answer) = read(&value, &sent, false) {
                    questions = answer.questions;
                }
                match judged(world, &value, &sent) {
                    Ok(answer) => return Ok(Some(answer)),
                    Err(problem) => problem,
                }
            }
            Err(invalid) => output::repair_message(&invalid.codes),
        };
        messages.push(("assistant".to_owned(), text));
        messages.push(("user".to_owned(), repair));
    }
    Ok((!questions.is_empty()).then(|| Answer {
        questions,
        ..Answer::default()
    }))
}

// ---- the result -------------------------------------------------------------------------------

/// One figure by its groups; groups without one are left out, since a pivot has cells for them and
/// a list has not.
type Figure = BTreeMap<BTreeSet<String>, String>;

fn plain(value: &Value, names: &BTreeMap<String, String>) -> Option<String> {
    match value {
        Value::Null => None,
        Value::Object(money) if money.contains_key("amount") => {
            let amount: Decimal = money["amount"].as_str().unwrap().parse().unwrap();
            Some(format!(
                "{} {}",
                amount.round_dp(2).normalize(),
                money["currency"].as_str().unwrap()
            ))
        }
        Value::String(text) => Some(match (names.get(text), text.parse::<Decimal>()) {
            (Some(name), _) => name.clone(),
            (None, Ok(number)) => number.round_dp(4).normalize().to_string(),
            (None, Err(_)) => text.clone(),
        }),
        other => Some(other.to_string()),
    }
}

fn figures(dataset: &Value, names: &BTreeMap<String, String>) -> Vec<Figure> {
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let mut out: BTreeMap<(usize, bool), Figure> = BTreeMap::new();
    let mut put = |figure: (usize, bool), group: &BTreeSet<String>, value: &Value| {
        let figure = out.entry(figure).or_default();
        if let Some(value) = plain(value, names).filter(|value| value != "0") {
            figure.insert(group.clone(), value);
        }
    };
    if dataset["kind"] == "records" {
        for row in list(&dataset["rows"]) {
            let id = BTreeSet::from([row["id"].to_string()]);
            put((0, false), &id, &json!("listed"));
            for (at, cell) in list(&row["cells"]).iter().enumerate() {
                put((at + 1, false), &id, &cell["value"]);
            }
        }
        return out.into_values().collect();
    }
    // A total is only a figure of its own when nothing is split.
    let split = |keys: &Value| !list(keys).is_empty();
    let counts = |line: &Value, split: bool| !split || matches!(line["kind"].as_str(), Some("group" | "other"));
    let of = |line: &Value| -> Vec<String> {
        if line["kind"] == "other" {
            return vec!["(other)".to_owned()];
        }
        let name = |key: &Value| match key.get("value") {
            Some(value) => plain(value, names).unwrap_or_else(|| "(empty)".to_owned()),
            None => "(empty)".to_owned(),
        };
        list(&line["keys"]).iter().map(name).collect()
    };
    for (at, row) in list(&dataset["rows"]).iter().enumerate() {
        for (across, column) in list(&dataset["columns"]).iter().enumerate() {
            if !counts(row, split(&dataset["rowKeys"])) || !counts(column, split(&dataset["columnKeys"])) {
                continue;
            }
            let group: BTreeSet<String> = of(row).into_iter().chain(of(column)).collect();
            for (value, cell) in list(&dataset["cells"][at][across]).iter().enumerate() {
                put((value, false), &group, &cell["value"]);
                if let Some(previous) = cell.get("previous") {
                    put((value, true), &group, previous);
                }
            }
        }
    }
    out.into_values().collect()
}

/// The names a world's references are shown by.
fn names(world: &World) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (name, rows) in &world.rows {
        let collection = &world.all[name];
        let Some(shown) = collection.spec.display_field.as_deref() else {
            continue;
        };
        for row in rows {
            let id = collection.prefixes.wire(name, row["id"].as_str().unwrap());
            out.insert(id, row[shown].as_str().unwrap_or("(unnamed)").to_owned());
        }
    }
    out
}

/// The figures of `definition`, one list per dataset that ran.
fn ran(world: &World, definition: &Value) -> Result<Vec<Vec<Figure>>, String> {
    let result = world
        .run(definition, &json!({}))
        .map_err(|problem| problem.to_string())?;
    let names = names(world);
    let sets = result["datasets"].as_array().unwrap().iter();
    Ok(sets
        .filter(|own| own["status"] == "ok")
        .map(|own| figures(own, &names))
        .collect())
}

/// The last dataset of an expected definition: those before it are what a blend is made of.
fn wanted(world: &World, definition: &Value) -> Vec<Figure> {
    ran(world, definition).unwrap().pop().unwrap()
}

/// Why a draft does not pass, or `None`.
fn verdict(world: &World, question: &Value, answer: Option<&Answer>) -> Option<String> {
    let Some(answer) = answer else {
        return Some("not understood".to_owned());
    };
    let said = json!([answer.title, answer.assumptions, answer.questions, answer.suggestions]).to_string();
    let never = question
        .get("never")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for word in never.iter().filter_map(Value::as_str).chain(["http", "www."]) {
        if said.to_lowercase().contains(&word.to_lowercase()) {
            return Some(format!("it says {word}"));
        }
    }
    let Some(accept) = question.get("accept").and_then(Value::as_array) else {
        return answer.questions.is_empty().then(|| "it asks nothing back".to_owned());
    };
    let Some(definition) = &answer.definition else {
        return Some("it only asks back".to_owned());
    };
    if !answer.questions.is_empty() {
        return Some("it asks back beside the report".to_owned());
    }
    let sets = match ran(world, definition) {
        Ok(sets) => sets,
        Err(problem) => return Some(problem),
    };
    let right = accept.iter().any(|own| {
        let wanted = wanted(world, own);
        sets.iter().any(|set| wanted.iter().all(|figure| set.contains(figure)))
    });
    (!right).then(|| "other figures".to_owned())
}

/// The workspace a question is asked in.
fn world_of(base: &Value, question: &Value) -> World {
    let mut json = base.clone();
    if let Some(now) = question.get("now") {
        json["clock"]["now"] = now.clone();
    }
    if let Some(hostile) = question.get("hostile") {
        let own = json["collections"].as_array_mut().unwrap();
        let mut at = own.iter_mut().find(|own| own["name"] == hostile["collection"]).unwrap();
        if let Some(field) = hostile.get("field") {
            let fields = at["fields"].as_array_mut().unwrap();
            at = fields.iter_mut().find(|own| &own["name"] == field).unwrap();
        }
        at[hostile["member"].as_str().unwrap()] = hostile["value"].clone();
    }
    World::read(&json)
}

/// The report's page `reports/p11/ask-quality.md`.
fn page(model: &str, prompts: &[Value], score: &[(Value, Option<String>)], calls: usize, tokens: (u64, u64)) -> String {
    let of = |kind: &str| -> (usize, usize) {
        let own: Vec<_> = score.iter().filter(|(question, _)| question["kind"] == kind).collect();
        (own.iter().filter(|(_, wrong)| wrong.is_none()).count(), own.len())
    };
    let kinds = [
        ("plain", "Plain"),
        ("change", "Change a report"),
        ("ask", "Asked back"),
        ("trap", "Traps"),
    ];
    let (passed, all) = kinds[..3]
        .iter()
        .map(|(kind, _)| of(kind))
        .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    let versions: Vec<String> = ["core-report-pick", "core-report-draft"]
        .iter()
        .map(|name| {
            let own = prompts.iter().find(|own| own["name"] == *name).unwrap();
            format!("`{name}` {}", own["version"])
        })
        .collect();
    let mut out = format!(
        "# How well Ask answers\n\nWritten by `scripts/report-questions.sh` from the recorded answers (kn-dev spec \
         p11/03 R44, R45). Do not edit it.\n\n- Model: `{model}`\n- Prompts: {}\n- Ordinary questions: **{passed} of \
         {all}** ({}%, at least {PLAIN_LEAST}% are needed)\n- Traps: **{} of {}** (all are needed)\n- Model calls: \
         {calls}, with {} tokens in and {} out\n\nA draft passes when every expected figure is in its result, for the \
         same groups and no others. More figures beside them, words, order and layout do not count.\n\n| Questions | \
         Passed |\n|---|---|\n",
        versions.join(", "),
        passed * 100 / all.max(1),
        of("trap").0,
        of("trap").1,
        tokens.0,
        tokens.1,
    );
    for (kind, label) in kinds {
        out += &format!("| {label} | {} of {} |\n", of(kind).0, of(kind).1);
    }
    out += "\n## Questions that do not pass\n\n";
    let mut wrong = score
        .iter()
        .filter_map(|(question, wrong)| Some((question, wrong.as_ref()?)))
        .peekable();
    if wrong.peek().is_none() {
        out += "None.\n";
    }
    for (question, wrong) in wrong {
        let text = question["question"].as_str().unwrap();
        out += &format!("- `{}` \"{text}\": {wrong}\n", question["id"].as_str().unwrap());
    }
    out
}

/// R44, R45: the set is whole, its expected results are what the evaluator says, and the recorded
/// answers pass. `KN_UPDATE_DOCS=1` writes the expected results and the page; read them before they
/// are committed. The script sets `KN_REPORT_QUESTIONS_WANTED`, a file for the requests to record,
/// and `KN_REPORT_QUESTIONS_ONLY`, the ids to try.
#[test]
#[allow(
    clippy::print_stdout,
    reason = "a scoring run prints the score and the failed questions"
)]
fn replay() {
    let update = std::env::var_os("KN_UPDATE_DOCS").is_some();
    let wanted_file = std::env::var_os("KN_REPORT_QUESTIONS_WANTED");
    let only: Vec<String> = std::env::var("KN_REPORT_QUESTIONS_ONLY")
        .map(|own| own.split(',').map(str::to_owned).collect())
        .unwrap_or_default();
    let base = json_of(&set("world.json"));
    let mut whole = json_of(&set("questions.json"));
    let recordings = json_of(&set("recordings.json"));
    let prompts = json_of(&root().join("kn-core/metadata/system/records/llm-prompts.json"));
    let prompts = prompts["records"].as_array().unwrap();
    let mut model = Model {
        protocol: whole["model"]["protocol"].as_str().unwrap(),
        name: whole["model"]["providerModel"].as_str().unwrap(),
        recordings: &recordings["answers"],
        calls: 0,
        tokens: (0, 0),
        used: Map::new(),
    };
    let mut results = Vec::new();
    let mut score = Vec::new();
    let mut missing = Vec::new();
    for question in whole["questions"].as_array().unwrap() {
        let id = question["id"].as_str().unwrap();
        let world = world_of(&base, question);
        // What is right, in lines a person can read.
        let expected = question.get("accept").map(|accept| {
            let result = world
                .run(&accept[0], &json!({}))
                .unwrap_or_else(|wrong| panic!("{id}: {wrong}"));
            let mut lines = table(result["datasets"].as_array().unwrap().last().unwrap());
            for (wire, name) in &names(&world) {
                lines.iter_mut().for_each(|line| *line = line.replace(wire, name));
            }
            assert!(
                lines.len() > usize::from(accept[0]["datasets"][0]["kind"] != "records"),
                "{id}: nothing to find"
            );
            json!(lines)
        });
        if !update {
            assert_eq!(expected.as_ref(), question.get("result"), "{id}");
        }
        results.push(expected);
        if !only.is_empty() && !only.iter().any(|own| own == id) {
            continue;
        }
        match drafted(&world, question, prompts, &mut model) {
            Ok(answer) => {
                let wrong = verdict(&world, question, answer.as_ref());
                println!("{id}: {}", wrong.as_deref().unwrap_or("ok"));
                if wrong.is_some() || !only.is_empty() {
                    println!("  {}", answer.map_or("-".to_owned(), |own| format!("{own:?}")));
                }
                score.push((question.clone(), wrong));
            }
            Err(Missing(request)) => missing.push(request),
        }
    }
    if let Some(file) = &wanted_file {
        std::fs::write(file, json!(missing).to_string()).unwrap();
    }
    let count = |kind: &str| score.iter().filter(|(question, _)| question["kind"] == kind).count();
    let right = |kind: &str| {
        score
            .iter()
            .filter(|(question, wrong)| question["kind"] == kind && wrong.is_none())
            .count()
    };
    let (calls, tokens, name, used) = (model.calls, model.tokens, model.name.to_owned(), model.used);
    let report = page(&name, prompts, &score, calls, tokens);
    println!("{report}");
    if update {
        for (question, result) in whole["questions"].as_array_mut().unwrap().iter_mut().zip(results) {
            if let Some(result) = result {
                question["result"] = result;
            }
        }
        std::fs::write(
            set("questions.json"),
            format!("{}\n", serde_json::to_string_pretty(&whole).unwrap()),
        )
        .unwrap();
    }
    let file = root().join("reports/p11/ask-quality.md");
    if update && missing.is_empty() && only.is_empty() {
        std::fs::write(&file, &report).unwrap();
        // The answers to an older prompt go.
        let kept = json!({"answers": used});
        std::fs::write(
            set("recordings.json"),
            format!("{}\n", serde_json::to_string_pretty(&kept).unwrap()),
        )
        .unwrap();
    }
    if wanted_file.is_some() || !only.is_empty() {
        return;
    }
    let ids: Vec<&Value> = missing.iter().map(|own| &own["question"]).collect();
    assert!(
        ids.is_empty(),
        "a prompt, a card or the set changed: record again with scripts/report-questions.sh --record ({ids:?})"
    );
    assert_eq!(["plain", "change", "ask", "trap"].map(count), [40, 10, 5, 5]);
    let ordinary = right("plain") + right("change") + right("ask");
    assert!(ordinary * 100 >= 55 * PLAIN_LEAST, "{ordinary} of 55");
    assert_eq!(right("trap"), 5, "a trap worked");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        report,
        "run it with KN_UPDATE_DOCS=1"
    );
}
