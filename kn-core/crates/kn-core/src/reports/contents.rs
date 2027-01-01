//! What is in a report's file (kn-dev spec p11/05 R1 to R13, R17, R18, R28): the report run as one
//! person, its page without what they may not take away, and the words around it; then the page for
//! the renderer, the workbook or the CSV. **Security path.** Reading is async and in the person's
//! snapshot; making is pure, slow for a long report, and runs apart from the requests.

use std::sync::Arc;

use axum::http::StatusCode;
use core_api::Gate as _;
use core_api::error::ApiError;
use core_authz::RecordGate;
use core_metadata::message_templates::TENANT_LOCALE;
use core_metadata::store::{self, Tx};
use core_metadata::ui_messages::{self, Row};
use core_report_files::{About, Figure, Given, Glyphs, NotWritten, Page, ReportWords, Sheet, say};
use core_reporting::facts::{Gathered, Rules};
use core_reporting::model::Paper;
use jiff::tz::TimeZone;
use kn_jsonapi::Source;
use kn_settings::View;
use serde_json::{Map, Value, json};
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::facts::{Cost, Counted};
use super::rules::REPORTS;
use super::{Ready, bound, broken, facts, internal, no_report, refused};
use crate::metric_definitions::{Asks, Decides};

/// "Download reports as files".
pub(crate) const EXPORT_REPORTS: &str = "EXPORT_REPORTS";
/// The permission rows of records need beside it, as an export of a list does.
pub(crate) const EXPORT_RECORDS: &str = core_api::export::EXPORT_RECORDS;
/// `403`: nothing but records, which the person may not export.
const NOT_EXPORTABLE: &str = "REPORT_RECORDS_NOT_EXPORTABLE";

const PAPER_SIZE: &str = "reports.paper.size";
const MAX_PAGES: &str = "reports.files.max-pages";
const MAX_RECORDS: &str = "reports.files.max-records";
/// A list's export has no more rows than this, so neither has a report's.
const EXPORT_MAX_ROWS: &str = "data-export.max-rows";
const BRAND: &str = "ui.brand.name";
const UI_BASE: &str = "platform.ui-base-url";
const PUBLIC_BASE: &str = "platform.public-base-url";
/// The report's page.
const ROUTE: &str = "core.app.report";
/// No page holds more lines: a list with more rows than all its pages hold is refused before it is
/// laid out.
const LINES: u64 = 80;
/// The pages and workbooks this process makes at once. Each holds a whole report in memory, and
/// more would only take turns on the same cores.
static MAKING: Semaphore = Semaphore::const_new(2);

/// What a file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Format {
    Pdf,
    Workbook,
    Csv,
}

impl Format {
    /// The name on the wire and in the row, which is the file's extension too.
    pub(super) fn name(self) -> &'static str {
        match self {
            Format::Pdf => "pdf",
            Format::Workbook => "xlsx",
            Format::Csv => "csv",
        }
    }

    pub(super) fn named(name: &str) -> Option<Format> {
        [Format::Pdf, Format::Workbook, Format::Csv]
            .into_iter()
            .find(|format| format.name() == name)
    }

    pub(super) fn media_type(self) -> &'static str {
        match self {
            Format::Pdf => "application/pdf",
            Format::Workbook => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            Format::Csv => "text/csv; charset=utf-8",
        }
    }
}

/// Why there is no file, as its person reads it (`report-file.v1` → `problem`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Problem {
    /// Too much of `of` for a file of this kind: never a shorter file (R8, R13).
    TooLarge { of: &'static str, limit: Option<u64> },
    /// They may not export it any more.
    NotAllowed,
    /// The report no longer works.
    Invalid,
    /// It took too long.
    TimedOut,
    /// Anything else.
    Failed,
}

impl Problem {
    pub(super) fn code(self) -> &'static str {
        match self {
            Problem::TooLarge { .. } => "REPORT_FILE_TOO_LARGE",
            Problem::NotAllowed => "REPORT_FILE_NOT_ALLOWED",
            Problem::Invalid => "REPORT_INVALID",
            Problem::TimedOut => "QUERY_TIMEOUT",
            Problem::Failed => "REPORT_FILE_FAILED",
        }
    }

    pub(super) fn json(self) -> Value {
        let mut out = json!({"code": self.code()});
        if let Problem::TooLarge { of, limit } = self {
            out["of"] = json!(of);
            if let Some(limit) = limit {
                out["limit"] = json!(limit);
            }
        }
        out
    }
}

/// Why a step has no answer.
pub(super) enum Stopped {
    /// There is no file, and trying again would not change that.
    Problem(Problem),
    /// Something failed; its status says whether to try again.
    Error(ApiError),
}

impl From<ApiError> for Stopped {
    fn from(error: ApiError) -> Self {
        Stopped::Error(error)
    }
}

impl From<Problem> for Stopped {
    fn from(problem: Problem) -> Self {
        Stopped::Problem(problem)
    }
}

/// Which datasets a file has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Choice {
    /// What runs.
    pub(super) datasets: Vec<String>,
    /// The lists of records the person may not take away.
    left_out: Vec<String>,
    /// Whether rows of records are in it.
    pub(super) records: bool,
}

/// What `dataset` is not.
fn no_dataset(detail: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "reportDataset", detail)
        .with_source(Source::Pointer("/data/attributes/dataset".to_owned()))
}

/// Chooses the datasets of a file of the report that is `ready` (R17, R18). A CSV holds one.
pub(super) fn choose(ready: &Ready<'_, RecordGate>, format: Format, dataset: Option<&str>) -> Result<Choice, ApiError> {
    let sound = ready.checked.sound.as_ref().ok_or_else(broken)?;
    let gate = ready.session.gate;
    let may = gate.permission_result(&ready.session.caller, EXPORT_RECORDS)?;
    let all = sound.keys();
    let wanted = match (format, dataset) {
        (Format::Csv, Some(key)) if all.iter().any(|known| known == key) => vec![key.to_owned()],
        (Format::Csv, None) if all.len() == 1 => all,
        (Format::Csv, None) => return Err(no_dataset("This report has several datasets: name the one to take.")),
        (_, None) => all,
        (Format::Csv, Some(_)) => return Err(no_dataset("The report has no dataset with this key.")),
        (_, Some(_)) => return Err(no_dataset("Only a CSV is of one dataset.")),
    };
    let records = sound.records();
    let (lists, others): (Vec<String>, Vec<String>) = wanted.into_iter().partition(|key| records.contains(key));
    if may {
        let records = !lists.is_empty();
        // The report's own order.
        let datasets = sound
            .keys()
            .into_iter()
            .filter(|key| lists.contains(key) || others.contains(key))
            .collect();
        return Ok(Choice {
            datasets,
            left_out: Vec::new(),
            records,
        });
    }
    if others.is_empty() {
        let meta = Map::from_iter([("permission".to_owned(), json!(EXPORT_RECORDS))]);
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            NOT_EXPORTABLE,
            "This report only lists records. You need permission to export records.",
        )
        .with_meta(meta));
    }
    Ok(Choice {
        datasets: others,
        left_out: lists,
        records: false,
    })
}

/// The most a file holds.
#[derive(Clone, Copy, Debug)]
pub(super) struct Most {
    pub(super) pages: u64,
    records: u64,
}

impl Most {
    pub(super) fn of(view: &View) -> Most {
        Most {
            pages: view.u64_or(MAX_PAGES, 100),
            records: view
                .u64_or(MAX_RECORDS, 50_000)
                .min(view.u64_or(EXPORT_MAX_ROWS, 50_000)),
        }
    }

    /// The most rows of one list, and what there is too much of past them.
    fn rows(self, format: Format) -> (u64, Problem) {
        let pages = self.pages.saturating_mul(LINES);
        if format == Format::Pdf && pages < self.records {
            let problem = Problem::TooLarge {
                of: "pages",
                limit: Some(self.pages),
            };
            return (pages, problem);
        }
        let problem = Problem::TooLarge {
            of: "records",
            limit: Some(self.records),
        };
        (self.records, problem)
    }
}

/// What a file is made from.
#[derive(Clone)]
pub(super) struct Contents {
    pub(super) title: String,
    page: Arc<Value>,
    result: Arc<Value>,
    /// The chosen values as they were given.
    given: Value,
    /// The names of the records among them.
    names: Map<String, Value>,
    messages: Arc<Value>,
    locale: String,
    person: String,
    brand: Option<String>,
    address: Option<String>,
    paper: Paper,
    size: (f64, f64),
    left_out: bool,
    at: jiff::Timestamp,
    zone: (String, TimeZone),
    /// How many rows are in it.
    pub(super) rows: u64,
}

/// What came of a run for a file.
pub(super) struct Read {
    pub(super) contents: Contents,
    pub(super) hash: String,
    /// What a summary is made from, for the rules given.
    pub(super) gathered: Option<Gathered>,
    /// What its statements cost.
    pub(super) cost: Cost,
}

/// What a file says about its report beside the figures.
pub(super) struct Named {
    pub(super) title: String,
    /// Where it opens; `None` for one that is not saved.
    pub(super) address: Option<String>,
}

/// The name of the saved report `id`, and where it opens in the workspace `slug`.
pub(super) async fn named(ready: &mut Ready<'_, RecordGate>, id: Uuid, slug: &str) -> Result<Named, ApiError> {
    let registry = ready.session.engine.pipeline().registry();
    let tx = &mut ready.session.tx;
    let title: Option<String> = sqlx::query_scalar("SELECT display_name FROM report WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    let routes = match registry.get("ui-routes") {
        Some(routes) => store::find_by(&mut Tx::Tenant(&mut *tx), routes, "name", &json!(ROUTE)).await?,
        None => Vec::new(),
    };
    let wire = registry.get(REPORTS).map_or_else(
        || id.to_string(),
        |reports| reports.prefixes.wire(REPORTS, &id.to_string()),
    );
    let view = &ready.session.view;
    let base = [UI_BASE, PUBLIC_BASE]
        .iter()
        .map(|key| view.get_or(key, String::new()))
        .find(|base| !base.trim().is_empty());
    let path = routes
        .first()
        .and_then(|route| route.get("path")?.as_str().map(str::to_owned));
    let address = base.zip(path).map(|(base, path)| {
        format!(
            "{}/{slug}{}",
            base.trim().trim_end_matches('/'),
            path.replace(":id", &wire)
        )
    });
    Ok(Named {
        title: title.ok_or_else(no_report)?,
        address,
    })
}

/// One thing to be made of a run.
pub(super) struct Part {
    /// The file; `None` for the text of a message, which never holds a row of records (p11/06 R17).
    pub(super) format: Option<Format>,
    pub(super) choice: Choice,
}

impl Choice {
    /// Nothing at all: a title and where it opens.
    pub(super) fn nothing() -> Choice {
        Choice {
            datasets: Vec::new(),
            left_out: Vec::new(),
            records: false,
        }
    }

    /// What the text of a message about the report that is `ready` shows: no list of records.
    pub(super) fn shown(ready: &Ready<'_, RecordGate>) -> Result<Choice, ApiError> {
        let sound = ready.checked.sound.as_ref().ok_or_else(broken)?;
        let records = sound.records();
        let (left_out, datasets) = sound.keys().into_iter().partition(|key| records.contains(key));
        Ok(Choice {
            datasets,
            left_out,
            records: false,
        })
    }
}

/// A run to make several things of.
pub(super) struct Run<'a> {
    pub(super) parts: &'a [Part],
    /// One more dataset that runs, which no part needs.
    pub(super) beside: Option<&'a str>,
    /// The chosen values.
    pub(super) given: &'a Map<String, Value>,
    pub(super) ends: tokio::time::Instant,
    pub(super) rules: Option<&'a Rules>,
}

/// What came of a [`Run`].
pub(super) struct Ran {
    /// One for each part, in their order.
    pub(super) parts: Vec<Result<Contents, Problem>>,
    /// `report-result.v1` of every dataset that ran.
    pub(super) result: Arc<Value>,
    pub(super) hash: String,
    pub(super) gathered: Option<Gathered>,
    pub(super) cost: Cost,
}

/// Runs the datasets of `choice` of what is `ready`, and reads what stands around them. The
/// snapshot closes with it.
pub(super) async fn read(
    ready: Ready<'_, RecordGate>,
    named: Named,
    choice: &Choice,
    given: &Map<String, Value>,
    format: Format,
    ends: tokio::time::Instant,
    rules: Option<&Rules>,
) -> Result<Read, Stopped> {
    let parts = [Part {
        format: Some(format),
        choice: choice.clone(),
    }];
    let run = Run {
        parts: &parts,
        beside: None,
        given,
        ends,
        rules,
    };
    let ran = read_all(ready, named, run).await?;
    let contents = ran.parts.into_iter().next().ok_or(Problem::Failed)??;
    Ok(Read {
        contents,
        hash: ran.hash,
        gathered: ran.gathered,
        cost: ran.cost,
    })
}

/// The dataset `key` of a result.
fn dataset<'a>(result: &'a Value, key: &str) -> Option<&'a Value> {
    result["datasets"]
        .as_array()?
        .iter()
        .find(|dataset| dataset["key"] == *key)
}

/// Runs what the parts of `run` need, once, and reads what stands around them (p11/06 R9): a message
/// and its files show the same figures.
pub(super) async fn read_all(mut ready: Ready<'_, RecordGate>, named: Named, run: Run<'_>) -> Result<Ran, Stopped> {
    let most = Most::of(&ready.session.view);
    let limit = |part: &Part| part.format.map(|format| most.rows(format).0);
    ready.facts.limits.max_records = run.parts.iter().filter_map(limit).max().unwrap_or(1);
    let Ready {
        mut session,
        checked,
        mut facts,
        definition,
        hash,
    } = ready;
    let sound = checked.sound.as_ref().ok_or_else(broken)?;
    let mut pages: Vec<(&[String], core_reporting::Paged)> = Vec::new();
    for part in run.parts {
        let left_out = part.choice.left_out.as_slice();
        if pages.iter().all(|(known, _)| *known != left_out) {
            let (page, _) = facts::page_without(&mut session.asks(), &definition, &mut facts, left_out).await?;
            pages.push((left_out, page));
        }
    }
    let around = around(&mut session.asks()).await?;
    bound(&mut session, run.ends).await?;
    let wanted = |key: &String| {
        run.beside == Some(key.as_str()) || run.parts.iter().any(|part| part.choice.datasets.contains(key))
    };
    let asked: Vec<String> = sound.keys().into_iter().filter(wanted).collect();
    let mut reads = Counted::new(&mut session);
    let ran = core_reporting::noting(sound, run.given, Some(&asked), &facts, &mut reads, run.rules);
    let (ran, gathered) = ran.await.map_err(refused)?;
    let cost = reads.cost;
    if ran.timed_out {
        return Err(Problem::TimedOut.into());
    }
    let used = ran.result["parameters"].clone();
    let unknown = around.messages["blocks.reference.unavailable"].clone();
    let parameters = pages
        .first()
        .map(|(_, page)| page.parameters.clone())
        .unwrap_or_default();
    let names = names(&mut session.asks(), &parameters, &used, &unknown).await?;
    let view = &session.view;
    let locale = around
        .locale
        .unwrap_or_else(|| view.get_or(TENANT_LOCALE, "en-US".to_owned()));
    let (read, _) = core_reporting::model::read(&definition);
    let paper = read.paper.unwrap_or_default();
    let size = paper
        .size
        .clone()
        .unwrap_or_else(|| view.get_or(PAPER_SIZE, String::new()));
    let node = session.tx.node();
    let path = core_settings::nodes::path_in(&mut session.tx, node)
        .await
        .map_err(|error| internal(&error))?;
    let brand = session
        .view
        .with_nodes(path.unwrap_or_default())
        .get_or::<Option<String>>(BRAND, None);
    let result = Arc::new(ran.result);
    let all = Contents {
        page: Arc::new(Value::Null),
        title: named.title,
        result: Arc::clone(&result),
        given: Value::Object(run.given.clone()),
        names,
        messages: Arc::new(around.messages),
        locale,
        person: around.person,
        brand: brand.filter(|brand| !brand.trim().is_empty()),
        address: named.address,
        size: points(&size, paper.landscape),
        paper,
        left_out: false,
        at: facts.clock.now,
        zone: (facts.clock.time_zone.clone(), facts.clock.zone.clone()),
        rows: 0,
    };
    let of = |part: &Part| -> Result<Contents, Problem> {
        let chosen: Vec<&Value> = part
            .choice
            .datasets
            .iter()
            .filter_map(|key| dataset(&result, key))
            .collect();
        let count = |dataset: &Value| dataset["rows"].as_array().map_or(0, Vec::len) as u64;
        if let Some(format) = part.format {
            let (rows, problem) = most.rows(format);
            // A list that ends where the limit is, and not where its author ended it, is not all of it.
            let is_cut = |dataset: &&Value| {
                let own = dataset["key"].as_str().and_then(|key| sound.own_limit(key));
                count(dataset) > rows || (dataset["more"] == json!(true) && own.is_none_or(|own| own > rows))
            };
            if chosen.iter().any(is_cut) {
                return Err(problem);
            }
        }
        let page = pages
            .iter()
            .find(|(left_out, _)| *left_out == part.choice.left_out.as_slice());
        let (_, page) = page.ok_or(Problem::Failed)?;
        let own = if chosen.len() == asked.len() {
            Arc::clone(&result)
        } else {
            let mut own = json!({"datasets": chosen});
            for name in ["ranAt", "timeZone", "parameters"] {
                own[name] = result[name].clone();
            }
            Arc::new(own)
        };
        Ok(Contents {
            page: Arc::new(page.json(&all.title, None, &[])),
            rows: chosen.iter().map(|dataset| count(dataset)).sum(),
            result: own,
            left_out: !part.choice.left_out.is_empty(),
            ..all.clone()
        })
    };
    let parts = run.parts.iter().map(of).collect();
    Ok(Ran {
        cost,
        parts,
        result,
        hash,
        gathered,
    })
}

/// The width and height of `size` in points; A4 for one that is not known.
fn points(size: &str, landscape: bool) -> (f64, f64) {
    let (width, height) = match size {
        "LETTER" => (612.0, 792.0),
        "LEGAL" => (612.0, 1008.0),
        "A3" => (841.89, 1190.55),
        _ => (595.28, 841.89),
    };
    if landscape { (height, width) } else { (width, height) }
}

/// The person and their words.
struct Around {
    locale: Option<String>,
    person: String,
    messages: Value,
}

async fn around<R: Decides>(asks: &mut Asks<'_, '_, R>) -> Result<Around, ApiError> {
    let locale = asks.own("locale").await?;
    let mut names = Vec::new();
    for field in ["firstName", "lastName"] {
        names.extend(asks.own(field).await?.filter(|name| !name.trim().is_empty()));
    }
    if names.is_empty() {
        names.extend(asks.own("email").await?);
    }
    let chain = ui_messages::locale_chain(locale.as_deref());
    let rows: Vec<(String, String, String, Value)> = sqlx::query_as(
        "SELECT key, locale, area, text FROM ui_message_live WHERE tenant_id = $1 AND area = 'app' \
         AND message_set IS NULL AND replace(lower(locale), '_', '-') = ANY($2)",
    )
    .bind(asks.tx.tenant().as_uuid())
    .bind(&chain)
    .fetch_all(asks.tx.conn())
    .await
    .map_err(|error| internal(&error))?;
    let rows = rows
        .into_iter()
        .map(|(key, locale, area, text)| Row {
            key,
            locale,
            area,
            text,
            set: false,
        })
        .collect();
    let own = ui_messages::catalog(rows, &chain, false).messages;
    Ok(Around {
        locale,
        person: names.join(" "),
        messages: core_report_files::messages(own.into_iter().collect()),
    })
}

/// The names of the records chosen as values, as this person reads them. One they cannot read says
/// so and no more.
async fn names<R: Decides>(
    asks: &mut Asks<'_, '_, R>,
    parameters: &[Value],
    used: &Value,
    unknown: &Value,
) -> Result<Map<String, Value>, ApiError> {
    let mut out = Map::new();
    for parameter in parameters {
        let (Some(key), Some(collection)) = (parameter["key"].as_str(), parameter["collection"].as_str()) else {
            continue;
        };
        let ids: Vec<&str> = match &used[key] {
            Value::String(id) => vec![id],
            Value::Array(ids) => ids.iter().filter_map(Value::as_str).collect(),
            _ => continue,
        };
        let registry = asks.engine.pipeline().registry();
        let stored = |id: &str| registry.prefixes().stored_or_bare(collection, id).ok();
        let stored: Vec<Option<Uuid>> = ids.into_iter().map(stored).collect();
        let known: Vec<Uuid> = stored.iter().flatten().copied().collect();
        let read = asks.display_values(collection, &known).await?;
        let words: Vec<&str> = stored
            .iter()
            .map(|id| {
                id.and_then(|id| read.get(&id))
                    .map_or(unknown.as_str().unwrap_or_default(), String::as_str)
            })
            .collect();
        out.insert(key.to_owned(), json!(words.join(", ")));
    }
    Ok(out)
}

impl Contents {
    /// How each dataset ended, as a run's row has it.
    pub(super) fn ended(&self) -> Value {
        super::runs::ended(&self.result)
    }

    fn words(&self) -> Glyphs {
        Glyphs::new(&self.locale)
    }

    fn time(&self) -> String {
        core_report_files::moment(&self.words(), self.at, &self.zone.0)
    }

    fn open(&self, result: &Value, summary: Option<&Value>) -> Result<Page, Problem> {
        let now = self.at.to_string();
        let given = Given {
            catalog: core_report_files::catalog(),
            messages: &self.messages,
            page: &self.page,
            result,
            parameters: &self.given,
            summary,
            chosen: &self.names,
            locale: &self.locale,
            time_zone: &self.zone.0,
            now: &now,
        };
        Page::open(&given).ok_or(Problem::Failed)
    }

    fn left_out(&self) -> Vec<String> {
        let said = || say(&self.messages, &self.words(), "core.reportFile.leftOut.lists", &[]);
        self.left_out.then(said).into_iter().collect()
    }

    /// The name to save it under (R16).
    pub(super) fn file_name(&self, format: Format) -> String {
        let day = self.at.to_zoned(self.zone.1.clone()).date();
        core_report_files::file_name(&self.title, day, format.name())
    }

    /// The time of the page as the renderer takes it.
    pub(super) fn now(&self) -> String {
        crate::documents::generate::now_in(&self.zone.1)
    }

    /// The page as `report-render.v1` has it.
    fn document(&self, summary: Option<&Value>) -> Result<Vec<u8>, Problem> {
        let words = self.words();
        let page = self.open(&self.result, summary)?;
        let say = |key: &str, values: &[(&str, Value)]| say(&self.messages, &words, key, values);
        let foot = say(
            "core.reportFile.foot",
            &[("time", json!(self.time())), ("name", json!(self.person))],
        );
        // Its two numbers are the renderer's to fill in.
        let pages = say(
            "core.reportFile.pages",
            &[("page", json!("{page}")), ("pages", json!("{pages}"))],
        );
        let sheet = Sheet {
            size: self.size,
            brand: self.brand.as_deref(),
            foot: &foot,
            pages: &pages,
            left_out: &self.left_out(),
            break_before: &self.paper.break_before,
        };
        Ok(page.document(&sheet).to_string().into_bytes())
    }

    /// The workbook.
    fn workbook(&self, summary: Option<&Value>) -> Result<Vec<u8>, Problem> {
        let words = self.words();
        // Only the title, the chosen values and the summary of the page: its blocks stay empty.
        let mut bare = (*self.result).clone();
        bare["datasets"] = json!([]);
        let page = self.open(&bare, summary)?;
        let summary = page.summary();
        let about = About {
            title: page.title(),
            person: &self.person,
            time: &self.time(),
            chosen: &page.chosen(),
            summary: summary.as_ref(),
            left_out: &self.left_out(),
            address: self.address.as_deref(),
        };
        core_report_files::workbook(&self.result, &self.report_words(&words), &words, &about).map_err(|error| {
            match error {
                NotWritten::TooWide { limit, .. } => Problem::TooLarge {
                    of: "columns",
                    limit: u64::try_from(limit).ok(),
                },
                NotWritten::Fault(error) => {
                    tracing::warn!(%error, "a workbook could not be written");
                    Problem::Failed
                }
            }
        })
    }

    /// The one dataset as CSV.
    fn csv(&self) -> Result<Vec<u8>, Problem> {
        let words = self.words();
        let dataset = &self.result["datasets"][0];
        core_report_files::csv(dataset, &self.report_words(&words)).ok_or(match dataset["status"].as_str() {
            Some("tooLarge") => Problem::TooLarge {
                of: "records",
                limit: None,
            },
            Some("timedOut") => Problem::TimedOut,
            _ => Problem::NotAllowed,
        })
    }

    fn report_words<'a>(&'a self, words: &'a Glyphs) -> ReportWords<'a> {
        ReportWords {
            messages: &self.messages,
            time_zone: &self.zone.0,
            locale: words,
        }
    }

    /// What `format` starts from: the page document for a PDF, the bytes themselves for the others.
    /// Off the request threads, a few at a time.
    pub(super) async fn made(self: Arc<Self>, format: Format, summary: Option<Value>) -> Result<Vec<u8>, Stopped> {
        let place = MAKING.acquire().await.map_err(|error| ApiError::internal(&error))?;
        let made = tokio::task::spawn_blocking(move || {
            let _place = place;
            match format {
                Format::Pdf => self.document(summary.as_ref()),
                Format::Workbook => self.workbook(summary.as_ref()),
                Format::Csv => self.csv(),
            }
        });
        let made = made.await.map_err(|error| ApiError::internal(&error))?;
        made.map_err(Stopped::Problem)
    }
    /// The first figures of the page, the page of its first chart for the renderer, and the words of
    /// `summary` (p11/06 R17).
    pub(super) async fn brief(self: Arc<Self>, summary: Option<Value>) -> Result<Brief, Stopped> {
        let place = MAKING.acquire().await.map_err(|error| ApiError::internal(&error))?;
        let read = tokio::task::spawn_blocking(move || {
            let _place = place;
            let page = self.open(&self.result, summary.as_ref())?;
            let summary = page.summary().map(|summary| {
                let lines: Vec<&str> = std::iter::once(summary.text).chain(summary.notes).collect();
                lines.join("\n\n")
            });
            Ok::<_, Problem>(Brief {
                figures: page.figures(),
                chart: page.chart().map(|chart| chart.to_string().into_bytes()),
                summary,
            })
        });
        let read = read.await.map_err(|error| ApiError::internal(&error))?;
        read.map_err(Stopped::Problem)
    }

    /// From whose records it is.
    pub(super) fn person(&self) -> &str {
        &self.person
    }

    /// Words of the report's own catalog, in the person's language.
    pub(super) fn said(&self, key: &str, values: &[(&str, Value)]) -> String {
        say(&self.messages, &self.words(), key, values)
    }

    /// Where the report opens with the values this was made with.
    pub(super) fn address(&self) -> Option<String> {
        self.address.as_deref().map(|address| with_values(address, &self.given))
    }
}

/// What of a page stands in a message.
pub(super) struct Brief {
    pub(super) figures: Vec<Figure>,
    /// `report-render.v1` of the first chart alone.
    pub(super) chart: Option<Vec<u8>>,
    pub(super) summary: Option<String>,
}

/// `address` with the chosen values `given`, as the report's page reads them.
pub(super) fn with_values(address: &str, given: &Value) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in given.as_object().into_iter().flatten() {
        let text = core_report_files::address_text(value);
        if !text.is_empty() {
            query.append_pair(&format!("p.{key}"), &text);
        }
    }
    let query = query.finish();
    if query.is_empty() {
        address.to_owned()
    } else {
        format!("{address}?{query}")
    }
}
