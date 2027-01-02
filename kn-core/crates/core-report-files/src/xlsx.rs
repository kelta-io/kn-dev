//! A report as a workbook (R10, R11): a sheet for each dataset in the page's shape, its numbers
//! numbers and its dates dates, and last a sheet that says what it is. No formulas, no merged
//! cells.

use std::collections::{BTreeMap, BTreeSet};

use kn_ui_core::ReportWords;
use kn_value_format::symbol;
use rust_xlsxwriter::{DocProperties, ExcelDateTime, Format, FormatAlign, Workbook, Worksheet, XlsxError};
use serde_json::{Value, json};

use crate::csv::{compared, places};
use crate::data::{self, Kind, list, text};
use crate::{Glyphs, Summary, say};

/// Excel keeps this many digits of a number.
const DIGITS: usize = 15;
/// Excel's most for one cell, in UTF-16 units.
const LONGEST: usize = 32_767;
/// Excel's most for a sheet's name, in UTF-16 units.
const NAME: usize = 31;
/// Excel's most columns.
const COLUMNS: usize = 16_384;
/// A column grows with its texts to this width, in pixels.
const WIDEST: u32 = 360;
/// The room of one character of a number or a time, and the cell's own, in pixels.
const CHARACTER: usize = 8;
const PADDING: usize = 7;

/// What the last sheet says.
#[derive(Clone, Copy, Debug)]
pub struct About<'a> {
    /// The report's name.
    pub title: &'a str,
    /// Whose data it is.
    pub person: &'a str,
    /// The time of the run with its zone, in words.
    pub time: &'a str,
    /// The chosen values, each its name and its words.
    pub chosen: &'a [[&'a str; 2]],
    /// Its summary, when it has one.
    pub summary: Option<&'a Summary<'a>>,
    /// What the file leaves out, in words.
    pub left_out: &'a [String],
    /// Where the report opens, when it is known.
    pub address: Option<&'a str>,
}

/// Why there is no workbook.
#[derive(Debug)]
pub enum NotWritten {
    /// A dataset has more columns than a sheet.
    TooWide {
        /// How many it has.
        columns: usize,
        /// How many a sheet has.
        limit: usize,
    },
    /// The writer's own error.
    Fault(XlsxError),
}

impl From<XlsxError> for NotWritten {
    fn from(error: XlsxError) -> Self {
        Self::Fault(error)
    }
}

/// The workbook of `result` (`report-result.v1`).
pub fn workbook(
    result: &Value,
    words: &ReportWords<'_>,
    locale: &Glyphs,
    about: &About<'_>,
) -> Result<Vec<u8>, NotWritten> {
    let mut made = Made {
        words,
        locale,
        names: BTreeSet::new(),
        long: false,
        cut: false,
        widths: BTreeMap::new(),
    };
    made.write(result, about)
}

struct Made<'a> {
    words: &'a ReportWords<'a>,
    locale: &'a Glyphs,
    /// The names taken, in lower case: Excel tells them apart by more than their case.
    names: BTreeSet<String>,
    /// A number was written as text.
    long: bool,
    /// A text was cut.
    cut: bool,
    /// The most characters a number or a time of each column of the sheet is shown with. Excel shows
    /// `####` for one that does not fit, and the writer's autofit does not look at its format.
    widths: BTreeMap<u16, usize>,
}

/// A figure's format: where its values stand in the dataset, and how their numbers are written.
struct Figures<'a> {
    column: &'a Value,
    /// The most digits after the separator any of them has.
    scale: usize,
}

impl<'a> Figures<'a> {
    fn new<'v>(column: &'a Value, values: impl Iterator<Item = &'v Value>) -> Self {
        let scale = values
            .filter_map(|value| value["amount"].as_str().or_else(|| value.as_str()))
            .filter_map(|text| text.split_once('.'))
            .map(|(_, after)| after.trim_end_matches('0').len())
            .max();
        Self {
            column,
            scale: scale.unwrap_or(0),
        }
    }
}

/// A number as Excel takes it.
struct Number {
    value: f64,
    code: String,
    /// How many characters it is shown with.
    shown: usize,
}

/// Whether `text`, a decimal, has more than Excel keeps when `shown` digits after the separator
/// are looked at. What the page rounds away is no loss.
fn is_long(text: &str, shown: usize) -> bool {
    let text = text.trim_start_matches(['-', '+']);
    let (whole, after) = text.split_once('.').unwrap_or((text, ""));
    let after: String = after.chars().take(shown).collect();
    let all = format!("{whole}{after}");
    all.trim_matches('0').len() > DIGITS
}

impl Made<'_> {
    fn say(&self, key: &str, values: &[(&str, Value)]) -> String {
        say(self.words.messages, self.locale, key, values)
    }

    fn write(&mut self, result: &Value, about: &About<'_>) -> Result<Vec<u8>, NotWritten> {
        let mut book = Workbook::new();
        let ran = text(result, "ranAt").parse::<jiff::Timestamp>().unwrap_or_default();
        let ran = ran.to_zoned(jiff::tz::TimeZone::UTC).datetime();
        let mut properties = DocProperties::new().set_title(about.title);
        // The same report gives the same bytes.
        if let Ok(time) = excel_time(ran) {
            properties = properties.set_creation_datetime(&time);
        }
        book.set_properties(&properties);
        let about_name = self.say("core.reportFile.about", &[]);
        let about_name = self.name(&about_name, 0);
        for (index, dataset) in list(result, "datasets").iter().enumerate() {
            let name = self.name(text(dataset, "title"), index + 1);
            let sheet = book.add_worksheet();
            sheet.set_name(name)?;
            if let Some(stopped) = self.words.stopped(dataset) {
                sheet.write_string(0, 0, stopped)?;
            } else if dataset["kind"] == "records" {
                self.records(sheet, dataset)?;
            } else {
                self.groups(sheet, dataset)?;
            }
            for (column, shown) in std::mem::take(&mut self.widths) {
                let width = u32::try_from(shown * CHARACTER + PADDING).unwrap_or(WIDEST);
                sheet.set_column_width_pixels(column, width)?;
            }
            // A width set before is kept where the texts need less.
            sheet.set_autofit_max_width(WIDEST).autofit();
        }
        let sheet = book.add_worksheet();
        sheet.set_name(about_name)?;
        self.about(sheet, result, about)?;
        Ok(book.save_to_buffer()?)
    }

    /// A name Excel takes and no other sheet has.
    fn name(&mut self, title: &str, number: usize) -> String {
        let clean: String = title
            .chars()
            .map(|c| {
                if c.is_control() || "[]:*?/\\".contains(c) {
                    ' '
                } else {
                    c
                }
            })
            .collect();
        let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut clean = clean.trim_matches(['\'', ' ']).to_owned();
        // "History" is Excel's own.
        if clean.is_empty() || clean.eq_ignore_ascii_case("history") {
            clean = self.say("core.reportFile.table", &[("number", Value::from(number))]);
        }
        let mut again = 1;
        loop {
            let end = if again == 1 {
                String::new()
            } else {
                format!(" ({again})")
            };
            let room = NAME - end.len();
            let name = format!("{}{end}", shortened(&clean, room).trim_end_matches(['\'', ' ']));
            if self.names.insert(name.to_lowercase()) {
                return name;
            }
            again += 1;
        }
    }

    /// Writes `text` as text, whatever it begins with.
    fn text(&mut self, sheet: &mut Worksheet, at: (u32, u16), text: &str, format: &Format) -> Result<(), NotWritten> {
        if text.is_empty() {
            return Ok(());
        }
        let short = shortened(text, LONGEST);
        self.cut |= short.len() < text.len();
        sheet.write_string_with_format(at.0, at.1, short, format)?;
        Ok(())
    }

    /// A cell of `column` is shown with `characters`.
    fn wide(&mut self, column: u16, characters: usize) {
        let most = self.widths.entry(column).or_default();
        *most = (*most).max(characters);
    }

    /// How `figures`' numbers are written, `currency` theirs; `None` for one that is no number.
    fn number(&self, text: &str, currency: Option<&str>, figures: &Figures<'_>) -> Option<Number> {
        let format = &figures.column["format"];
        let digits = format["digits"]
            .as_u64()
            .and_then(|digits| usize::try_from(digits).ok());
        let least = format["minDigits"]
            .as_u64()
            .and_then(|digits| usize::try_from(digits).ok());
        let kind = match (currency, format["kind"].as_str()) {
            (Some(_), None) => "currency",
            (None, None) => "number",
            (_, Some(kind)) => kind,
        };
        let fraction = kind == "percent" && format["scale"] != "points";
        let scale = match kind {
            // The points' digits: two less than the fraction's.
            "percent" => {
                let own = if fraction {
                    figures.scale.saturating_sub(2)
                } else {
                    figures.scale
                };
                own.min(digits.unwrap_or(3))
            }
            "integer" => 0,
            "currency" => digits
                .or_else(|| {
                    let code = currency.or_else(|| format["currency"].as_str())?;
                    let own = self.locale.own_digits(&json!({"currency": code}))?;
                    usize::try_from(own).ok()
                })
                .unwrap_or_else(|| figures.scale.min(3)),
            _ => figures.scale.min(digits.unwrap_or(3)),
        }
        .max(least.unwrap_or(0));
        let kept = if fraction { scale + 2 } else { scale };
        if is_long(text, kept) {
            return None;
        }
        // Moving the point in the text keeps it exact.
        let value = if kind == "percent" && !fraction {
            format!("{text}e-2").parse().ok()?
        } else {
            text.parse().ok()?
        };
        let grouped = format["grouping"] != false;
        let mut code = if grouped { "#,##0" } else { "0" }.to_owned();
        if scale > 0 {
            code.push('.');
            code.push_str(&"0".repeat(scale));
        }
        let digits = text.trim_start_matches(['-', '+']).split('.').next().unwrap_or("");
        let digits = digits.trim_start_matches('0').len().max(1) + if fraction { 2 } else { 0 };
        // A sign, the digits with their separators, and those after the point.
        let mut shown = 1 + digits + if scale > 0 { scale + 1 } else { 0 };
        if grouped {
            shown += (digits - 1) / 3;
        }
        let mut after = |before: &str, word: &str, end: &str| {
            code = format!("{code} {before}{word}{end}");
            shown += 1 + word.chars().count();
        };
        match kind {
            "percent" => {
                code.push('%');
                shown += 1;
            }
            "currency" => {
                if let Some(currency) = currency.or_else(|| format["currency"].as_str()) {
                    after("[$", &currency.replace([']', '['], ""), "]");
                }
            }
            "duration" => after("\"", format["unit"].as_str().unwrap_or("ms"), "\""),
            "bytes" => after("\"", "B", "\""),
            "unit" => {
                if let Some(unit) = format["unit"].as_str() {
                    after("\"", &symbol(unit).replace('"', ""), "\"");
                }
            }
            _ => {}
        }
        let code = match format["signDisplay"].as_str() {
            Some("always") => format!("+{code};-{code};+{code}"),
            Some("exceptZero") => format!("+{code};-{code};{code}"),
            _ => code,
        };
        Some(Number { value, code, shown })
    }

    /// Writes what `kind` is; `said` are the words of one that has only those.
    fn cell(
        &mut self,
        sheet: &mut Worksheet,
        at: (u32, u16),
        kind: &Kind,
        said: impl FnOnce(&Self) -> String,
        figures: &Figures<'_>,
        base: &Format,
    ) -> Result<(), NotWritten> {
        let (number, currency) = match kind {
            Kind::Number(number) => (number, None),
            Kind::Money(amount, currency) => (amount, Some(currency.as_str())),
            Kind::Nothing => return Ok(()),
            Kind::Day(day) | Kind::Month(day) => {
                let code = if matches!(kind, Kind::Month(_)) {
                    "mmm yyyy"
                } else {
                    "yyyy-mm-dd"
                };
                return self.time(
                    sheet,
                    at,
                    day.to_datetime(jiff::civil::Time::midnight()),
                    code,
                    said,
                    base,
                );
            }
            Kind::Time(time) => {
                let zone = jiff::tz::TimeZone::get(self.words.time_zone).unwrap_or(jiff::tz::TimeZone::UTC);
                let local = time.to_zoned(zone).datetime();
                return self.time(sheet, at, local, "yyyy-mm-dd hh:mm:ss", said, base);
            }
            Kind::Words => {
                let said = said(self);
                return self.text(sheet, at, &said, base);
            }
        };
        match self.number(number, currency, figures) {
            Some(number) => {
                self.wide(at.1, number.shown);
                let format = base.clone().set_num_format(number.code);
                sheet.write_number_with_format(at.0, at.1, number.value, &format)?;
                Ok(())
            }
            None => {
                self.long = true;
                let whole = currency.map_or_else(|| number.clone(), |currency| format!("{number} {currency}"));
                self.text(sheet, at, &whole, &base.clone().set_align(FormatAlign::Right))
            }
        }
    }

    /// A day or a time; one Excel has no number for, before 1900, in its words.
    fn time(
        &mut self,
        sheet: &mut Worksheet,
        at: (u32, u16),
        time: jiff::civil::DateTime,
        code: &str,
        said: impl FnOnce(&Self) -> String,
        base: &Format,
    ) -> Result<(), NotWritten> {
        let Ok(date) = excel_time(time) else {
            let said = said(self);
            return self.text(sheet, at, &said, base);
        };
        self.wide(at.1, code.len());
        let format = base.clone().set_num_format(code).set_align(FormatAlign::Left);
        sheet.write_datetime_with_format(at.0, at.1, &date, &format)?;
        Ok(())
    }

    fn records(&mut self, sheet: &mut Worksheet, dataset: &Value) -> Result<(), NotWritten> {
        let (fields, rows) = (list(dataset, "fields"), list(dataset, "rows"));
        fits(fields.len())?;
        for (index, field) in fields.iter().enumerate() {
            let values = rows.iter().map(|row| &row["cells"][index]["value"]);
            let figures = Figures::new(field, values);
            self.text(sheet, (0, column(index)), text(field, "label"), &head(is_figure(field)))?;
            for (row, line) in (1_u32..).zip(rows) {
                let value = &line["cells"][index];
                let words = |made: &Self| made.words.key(field, value);
                let kind = match data::key(field, value) {
                    // A field without a value is an empty cell, one of a group its words.
                    Kind::Nothing => continue,
                    kind => kind,
                };
                self.cell(sheet, (row, column(index)), &kind, words, &figures, &Format::new())?;
            }
        }
        sheet.set_freeze_panes(1, 0)?;
        sheet.set_repeat_rows(0, 0)?;
        Ok(())
    }

    /// The words of a member that is no group.
    fn special(&self, member: &Value) -> String {
        let other = member["kind"] == "other";
        let key = if other {
            "blocks.report.key.other"
        } else {
            "blocks.report.key.total"
        };
        self.say(key, &[])
    }

    fn groups(&mut self, sheet: &mut Worksheet, dataset: &Value) -> Result<(), NotWritten> {
        let (row_keys, column_keys) = (list(dataset, "rowKeys"), list(dataset, "columnKeys"));
        let (rows, columns) = (list(dataset, "rows"), list(dataset, "columns"));
        let (values, cells) = (list(dataset, "values"), &dataset["cells"]);
        let places = places(&compared(dataset));
        fits(row_keys.len() + columns.len() * places.len())?;
        // The heading: a row for each column key, and one for the names of the values.
        let depth = column_keys.len();
        for (c, member) in columns.iter().enumerate() {
            for (p, (index, part)) in places.iter().enumerate() {
                let at = column(row_keys.len() + c * places.len() + p);
                for (level, key) in column_keys.iter().enumerate() {
                    let own = list(member, "keys");
                    let words = match own.get(level) {
                        Some(value) => self.words.key(key, value),
                        None if level == own.len() => self.special(member),
                        None => continue,
                    };
                    self.text(sheet, (row(level), at), &words, &head(true))?;
                }
                let label = text(&values[*index], "label");
                let label = if *part == "previous" {
                    self.say("core.reportFile.before", &[("name", Value::from(label))])
                } else {
                    label.to_owned()
                };
                self.text(sheet, (row(depth), at), &label, &head(true))?;
            }
        }
        let first = row(depth) + 1;
        for (index, key) in row_keys.iter().enumerate() {
            let at = column(index);
            self.text(sheet, (row(depth), at), text(key, "label"), &head(false))?;
            let own = rows.iter().filter_map(|member| list(member, "keys").get(index));
            let figures = Figures::new(key, own.map(|own| &own["value"]));
            for (line, member) in (first..).zip(rows) {
                let base = weight(member);
                let own = list(member, "keys");
                match own.get(index) {
                    Some(value) => {
                        let kind = match data::key(key, value) {
                            Kind::Nothing => Kind::Words,
                            kind => kind,
                        };
                        let words = |made: &Self| made.words.key(key, value);
                        self.cell(sheet, (line, at), &kind, words, &figures, &base)?;
                    }
                    None if index == own.len() => {
                        let special = self.special(member);
                        self.text(sheet, (line, at), &special, &base)?;
                    }
                    None => {}
                }
            }
        }
        for (p, (index, part)) in places.iter().enumerate() {
            let value = &values[*index];
            let all = list(dataset, "cells")
                .iter()
                .filter_map(Value::as_array)
                .flatten()
                .flat_map(|cell| ["value", "previous"].map(|part| &cell[*index][part]));
            let figures = Figures::new(value, all);
            for (c, member) in columns.iter().enumerate() {
                let at = column(row_keys.len() + c * places.len() + p);
                for (r, line) in rows.iter().enumerate() {
                    let datum = &cells[r][c][*index][*part];
                    let base = if depth > 0 && member["kind"] != "group" {
                        weight(member)
                    } else {
                        weight(line)
                    };
                    let words = |made: &Self| made.words.key(value, &json!({"value": datum}));
                    self.cell(
                        sheet,
                        (first + row(r), at),
                        &data::datum(value, datum),
                        words,
                        &figures,
                        &base,
                    )?;
                }
            }
        }
        sheet.set_freeze_panes(first, column(row_keys.len()))?;
        sheet.set_repeat_rows(0, first - 1)?;
        Ok(())
    }

    fn about(&mut self, sheet: &mut Worksheet, result: &Value, about: &About<'_>) -> Result<(), NotWritten> {
        let mut lines: Vec<[String; 2]> = Vec::new();
        for (key, text) in [("report", about.title), ("person", about.person), ("time", about.time)] {
            let name = self.say(&format!("core.reportFile.about.{key}"), &[]);
            lines.push([name, text.to_owned()]);
        }
        lines.extend(about.chosen.iter().map(|pair| pair.map(str::to_owned)));
        if let Some(summary) = about.summary {
            lines.push([summary.title.to_owned(), summary.text.to_owned()]);
            lines.extend(summary.notes.iter().map(|note| [String::new(), (*note).to_owned()]));
        }
        for dataset in list(result, "datasets") {
            let notes = match self.words.stopped(dataset) {
                Some(stopped) => vec![stopped],
                None => self.words.notes(dataset),
            };
            lines.extend(notes.into_iter().map(|note| [text(dataset, "title").to_owned(), note]));
        }
        lines.extend(about.left_out.iter().map(|text| [String::new(), text.clone()]));
        if self.long {
            lines.push([String::new(), self.say("core.reportFile.about.long", &[])]);
        }
        if self.cut {
            let count = self.say("core.reportFile.about.cut", &[("count", Value::from(LONGEST))]);
            lines.push([String::new(), count]);
        }
        let wrapped = Format::new().set_text_wrap().set_align(FormatAlign::Top);
        for (line, [name, text]) in (0..).zip(&lines) {
            self.text(sheet, (line, 0), name, &wrapped.clone().set_bold())?;
            self.text(sheet, (line, 1), text, &wrapped)?;
        }
        if let Some(address) = about.address {
            let last = row(lines.len());
            let name = self.say("core.reportFile.about.address", &[]);
            self.text(sheet, (last, 0), &name, &wrapped.clone().set_bold())?;
            sheet.write_url(last, 1, address)?;
        }
        sheet.set_column_width_pixels(0, 180)?;
        sheet.set_column_width_pixels(1, 560)?;
        Ok(())
    }
}

/// Whether `column`'s values stand on the right.
fn is_figure(column: &Value) -> bool {
    matches!(column["type"].as_str(), Some("number" | "money"))
}

fn head(right: bool) -> Format {
    let format = Format::new().set_bold().set_background_color(0x00F1_F3F7_u32);
    if right {
        format.set_align(FormatAlign::Right)
    } else {
        format
    }
}

/// A total and a subtotal are set in bold.
fn weight(member: &Value) -> Format {
    let is_sum = matches!(member["kind"].as_str(), Some("total" | "subtotal"));
    if is_sum {
        Format::new().set_bold()
    } else {
        Format::new()
    }
}

fn fits(columns: usize) -> Result<(), NotWritten> {
    if columns > COLUMNS {
        return Err(NotWritten::TooWide {
            columns,
            limit: COLUMNS,
        });
    }
    Ok(())
}

/// A column that [`fits`].
fn column(index: usize) -> u16 {
    u16::try_from(index).unwrap_or(u16::MAX)
}

fn row(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}

fn excel_time(time: jiff::civil::DateTime) -> Result<ExcelDateTime, XlsxError> {
    let part = |part: i8| u8::try_from(part).unwrap_or(0);
    // The writer takes the last day of 1899 as Excel's day 0, which Excel shows as January 1900.
    let year = u16::try_from(time.year()).ok().filter(|year| *year >= 1900);
    let year = year.ok_or_else(|| XlsxError::DateTimeRangeError(time.to_string()))?;
    ExcelDateTime::from_ymd(year, part(time.month()), part(time.day()))?.and_hms(
        u16::from(part(time.hour())),
        part(time.minute()),
        f64::from(part(time.second())),
    )
}

/// As much of `text` as fits in `most` UTF-16 units, with "…" when it is not all.
fn shortened(text: &str, most: usize) -> String {
    if text.encode_utf16().count() <= most {
        return text.to_owned();
    }
    let mut room = most - 1;
    let kept = text.chars().take_while(|c| {
        let fits = c.len_utf16() <= room;
        room = room.saturating_sub(c.len_utf16());
        fits
    });
    kept.collect::<String>() + "…"
}

#[cfg(test)]
mod tests;
