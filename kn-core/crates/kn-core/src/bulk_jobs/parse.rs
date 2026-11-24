//! The file parsers of a bulk record job (spec p6/09 C8): CSV, JSON and `.xlsx` into columns and
//! rows of cells, checked whole before a job exists.
//!
//! Pure: no database, no settings service. The caller passes the decoded bytes and the limits it
//! read live (`bulk.max-rows`, `bulk.max-columns`, `bulk.xlsx.*`). Nothing here quotes a cell in
//! an error: an error names a data row, a reason or the header text (the caller's own input).

use std::collections::HashSet;
use std::io::{Cursor, Read};

use serde::de::{self, DeserializeSeed, Deserializer as _, MapAccess, SeqAccess, Visitor};
use serde_json::{Number, Value};

/// The most characters a column name may have.
pub(crate) const MAX_COLUMN_CHARS: usize = 255;

/// The file's format, from `file.mediaType` (C5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    /// `text/csv`.
    Csv,
    /// `application/json`.
    Json,
    /// `application/vnd.openxmlformats-officedocument.spreadsheetml.sheet`.
    Xlsx,
}

impl Format {
    /// The format of a media type, or `None` for one a job does not read.
    pub(crate) fn of_media_type(media_type: &str) -> Option<Self> {
        match media_type {
            "text/csv" => Some(Self::Csv),
            "application/json" => Some(Self::Json),
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => Some(Self::Xlsx),
            _ => None,
        }
    }

    /// The `format` attribute's value.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
            Self::Xlsx => "xlsx",
        }
    }
}

/// The limits a parse holds to, read from the `bulk.*` settings by the caller.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    /// `bulk.max-rows`.
    pub(crate) max_rows: u64,
    /// `bulk.max-columns`.
    pub(crate) max_columns: u64,
    /// `bulk.xlsx.max-uncompressed-bytes`.
    pub(crate) xlsx_max_uncompressed_bytes: u64,
    /// `bulk.xlsx.max-entries`.
    pub(crate) xlsx_max_entries: u64,
}

/// A parsed file: its columns in file order and its data rows, each cell aligned with `columns`.
/// `None` is an absent cell (an empty CSV or `.xlsx` cell, a JSON member that is absent): the
/// field is left out of the row's write. `Some(Value::Null)` is a JSON `null`: it clears.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Parsed {
    pub(crate) columns: Vec<String>,
    pub(crate) rows: Vec<Vec<Option<Value>>>,
}

/// Why a file was refused. Each maps to one answer of C8 (`create.rs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ParseError {
    /// `400 bulkFileInvalid`, with `meta.row` (a data row, 1-based) when one is to blame and
    /// `meta.reason`.
    Invalid { row: Option<u64>, reason: &'static str },
    /// `400 bulkFileEmpty`: no data row.
    Empty,
    /// `422 BULK_TOO_MANY_ROWS`: more data rows than `bulk.max-rows`.
    TooManyRows { limit: u64 },
    /// `400 bulkColumnDuplicate`, with `meta.column`.
    ColumnDuplicate { column: String },
}

impl ParseError {
    fn invalid(reason: &'static str) -> Self {
        Self::Invalid { row: None, reason }
    }

    fn at(row: u64, reason: &'static str) -> Self {
        Self::Invalid { row: Some(row), reason }
    }
}

/// Parses `bytes` as `format`. `delimiter` is CSV's (C5: `,` when absent).
pub(crate) fn parse(format: Format, bytes: &[u8], delimiter: u8, limits: Limits) -> Result<Parsed, ParseError> {
    match format {
        Format::Csv => csv(bytes, delimiter, limits),
        Format::Json => json(bytes, limits),
        Format::Xlsx => xlsx(bytes, limits),
    }
}

/// The header's checks shared by every format: not empty, at most `bulk.max-columns`, each
/// unique and at most 255 characters.
fn check_columns(columns: &[String], limits: Limits) -> Result<(), ParseError> {
    if columns.len() as u64 > limits.max_columns {
        return Err(ParseError::invalid("too-many-columns"));
    }
    let mut seen = HashSet::with_capacity(columns.len());
    for column in columns {
        if column.is_empty() {
            return Err(ParseError::invalid("empty-column"));
        }
        if column.chars().count() > MAX_COLUMN_CHARS {
            return Err(ParseError::invalid("column-too-long"));
        }
        if !seen.insert(column.as_str()) {
            return Err(ParseError::ColumnDuplicate { column: column.clone() });
        }
    }
    Ok(())
}

fn finish(columns: Vec<String>, rows: Vec<Vec<Option<Value>>>) -> Result<Parsed, ParseError> {
    if rows.is_empty() {
        return Err(ParseError::Empty);
    }
    Ok(Parsed { columns, rows })
}

fn strip_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)
}

// ---------------------------------------------------------------------------------------------
// CSV: RFC 4180, UTF-8, the first record the header, every record the header's cell count.

fn csv(bytes: &[u8], delimiter: u8, limits: Limits) -> Result<Parsed, ParseError> {
    let bytes = strip_bom(bytes);
    if std::str::from_utf8(bytes).is_err() {
        return Err(ParseError::invalid("utf-8"));
    }
    let mut reader = ::csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(false)
        .double_quote(true)
        .quoting(true)
        .comment(None)
        .from_reader(bytes);
    let mut records = reader.records();
    let header = match records.next() {
        None => return Err(ParseError::Empty),
        Some(Err(_)) => return Err(ParseError::invalid("header")),
        Some(Ok(header)) => header,
    };
    let columns: Vec<String> = header.iter().map(str::to_owned).collect();
    check_columns(&columns, limits)?;
    let mut rows = Vec::new();
    for (index, record) in records.enumerate() {
        let row = index as u64 + 1;
        if row > limits.max_rows {
            return Err(ParseError::TooManyRows { limit: limits.max_rows });
        }
        let record = record.map_err(|_| ParseError::at(row, "cell-count"))?;
        if record.len() != columns.len() {
            return Err(ParseError::at(row, "cell-count"));
        }
        rows.push(
            record
                .iter()
                .map(|cell| (!cell.is_empty()).then(|| Value::String(cell.to_owned())))
                .collect(),
        );
    }
    finish(columns, rows)
}

// ---------------------------------------------------------------------------------------------
// JSON: a top-level array of objects, read element by element; never one `Value` tree.

/// One element of the array as its members in file order.
type Members = Vec<(String, Value)>;

struct Rows<'l> {
    limits: Limits,
    columns: &'l mut Vec<String>,
    index: &'l mut std::collections::HashMap<String, usize>,
    rows: &'l mut Vec<Vec<(usize, Value)>>,
    error: &'l mut Option<ParseError>,
}

impl<'de> Visitor<'de> for Rows<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("an array of objects")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let mut row = 0u64;
        loop {
            row += 1;
            if row > self.limits.max_rows {
                // One more element present is the refusal; none is the end.
                let more: Option<de::IgnoredAny> = seq.next_element()?;
                if more.is_some() {
                    *self.error = Some(ParseError::TooManyRows {
                        limit: self.limits.max_rows,
                    });
                    return Err(de::Error::custom("too many rows"));
                }
                return Ok(());
            }
            let element = match seq.next_element_seed(Element) {
                Ok(Some(element)) => element,
                Ok(None) => return Ok(()),
                Err(error) => {
                    *self.error = Some(ParseError::at(row, "element"));
                    return Err(error);
                }
            };
            let mut cells = Vec::with_capacity(element.len());
            for (name, value) in element {
                let at = match self.index.get(&name) {
                    Some(at) => *at,
                    None => {
                        if self.columns.len() as u64 >= self.limits.max_columns {
                            *self.error = Some(ParseError::invalid("too-many-columns"));
                            return Err(de::Error::custom("too many columns"));
                        }
                        self.index.insert(name.clone(), self.columns.len());
                        self.columns.push(name);
                        self.columns.len() - 1
                    }
                };
                cells.push((at, value));
            }
            self.rows.push(cells);
        }
    }
}

/// An element: an object whose members are scalars or arrays of strings (C8).
struct Element;

impl<'de> DeserializeSeed<'de> for Element {
    type Value = Members;

    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Members, D::Error> {
        deserializer.deserialize_map(ElementVisitor)
    }
}

struct ElementVisitor;

impl<'de> Visitor<'de> for ElementVisitor {
    type Value = Members;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("an object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Members, A::Error> {
        let mut members: Members = Vec::new();
        let mut names = HashSet::new();
        while let Some(name) = map.next_key::<String>()? {
            if !names.insert(name.clone()) {
                // I-JSON (RFC 7493 §2.3): member names are unique.
                return Err(de::Error::custom("duplicate member"));
            }
            let value: Value = map.next_value()?;
            let admitted = match &value {
                Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => true,
                Value::Array(items) => items.iter().all(Value::is_string),
                Value::Object(_) => false,
            };
            if !admitted {
                return Err(de::Error::custom("member value"));
            }
            members.push((name, value));
        }
        Ok(members)
    }
}

fn json(bytes: &[u8], limits: Limits) -> Result<Parsed, ParseError> {
    let bytes = strip_bom(bytes);
    let mut columns = Vec::new();
    let mut index = std::collections::HashMap::new();
    let mut sparse = Vec::new();
    let mut error = None;
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let read = deserializer.deserialize_seq(Rows {
        limits,
        columns: &mut columns,
        index: &mut index,
        rows: &mut sparse,
        error: &mut error,
    });
    if let Some(error) = error {
        return Err(error);
    }
    if read.is_err() || deserializer.end().is_err() {
        return Err(ParseError::invalid("json"));
    }
    check_columns(&columns, limits)?;
    let rows = sparse
        .into_iter()
        .map(|cells| {
            let mut row = vec![None; columns.len()];
            for (at, value) in cells {
                row[at] = Some(value);
            }
            row
        })
        .collect();
    finish(columns, rows)
}

// ---------------------------------------------------------------------------------------------
// .xlsx: the first worksheet through calamine's streaming cell reader, after every zip entry was
// inflated through a counting reader (C8, review B3).

/// Inflates every entry through a counting reader and refuses the archive past the caps. The
/// sizes the archive declares are never trusted: only bytes actually inflated count.
fn check_archive(bytes: &[u8], limits: Limits) -> Result<(), ParseError> {
    let too_large = ParseError::Invalid {
        row: None,
        reason: "too-large",
    };
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| ParseError::invalid("xlsx"))?;
    if archive.len() as u64 > limits.xlsx_max_entries {
        return Err(too_large);
    }
    let cap = limits.xlsx_max_uncompressed_bytes;
    let mut total = 0u64;
    let mut buffer = vec![0u8; 64 * 1024];
    for at in 0..archive.len() {
        let mut entry = archive.by_index(at).map_err(|_| ParseError::invalid("xlsx"))?;
        let shared_strings = entry
            .name()
            .map_err(|_| ParseError::invalid("xlsx"))?
            .to_ascii_lowercase()
            .ends_with("sharedstrings.xml");
        let mut head: Vec<u8> = Vec::new();
        let mut inflated = 0u64;
        loop {
            let read = entry.read(&mut buffer).map_err(|_| ParseError::invalid("xlsx"))?;
            if read == 0 {
                break;
            }
            inflated += read as u64;
            total += read as u64;
            if inflated > cap || total > cap {
                return Err(too_large);
            }
            if shared_strings && head.len() < SHARED_STRINGS_HEAD {
                let take = read.min(SHARED_STRINGS_HEAD - head.len());
                head.extend_from_slice(&buffer[..take]);
            }
        }
        // calamine reserves the shared-strings table from its declared `uniqueCount`: a count the
        // entry's inflated bytes cannot hold is a lie, refused before calamine allocates for it.
        if shared_strings
            && declared_unique_count(&head).is_some_and(|count| count > inflated / MIN_SHARED_STRING_BYTES + 1)
        {
            return Err(too_large);
        }
    }
    Ok(())
}

/// How much of the shared-strings entry is kept to read its `uniqueCount`.
const SHARED_STRINGS_HEAD: usize = 4096;

/// The fewest bytes one shared string takes in the XML (`<si><t/></si>`).
const MIN_SHARED_STRING_BYTES: u64 = 12;

/// The `uniqueCount` attribute of the `<sst>` element, if the head of the entry declares one.
fn declared_unique_count(head: &[u8]) -> Option<u64> {
    let text = String::from_utf8_lossy(head);
    let start = text.find("uniqueCount=")? + "uniqueCount=".len();
    let rest = text[start..].strip_prefix(['"', '\''])?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    // An unparseable count is calamine's to ignore; more digits than a u64 holds is a lie.
    if digits.len() > 19 {
        return Some(u64::MAX);
    }
    digits.parse().ok()
}

fn xlsx(bytes: &[u8], limits: Limits) -> Result<Parsed, ParseError> {
    use calamine::{DataRef, Reader, Xlsx};

    check_archive(bytes, limits)?;
    let mut workbook: Xlsx<_> = Xlsx::new(Cursor::new(bytes)).map_err(|_| ParseError::invalid("xlsx"))?;
    let Some(first) = workbook.sheet_names().into_iter().next() else {
        return Err(ParseError::invalid("xlsx"));
    };
    let mut cells = workbook
        .worksheet_cells_reader(&first)
        .map_err(|_| ParseError::invalid("xlsx"))?;
    let max_row = limits.max_rows; // the header is sheet row 0, data row n is sheet row n
    let mut header: Vec<Option<String>> = Vec::new();
    let mut rows: Vec<Vec<Option<Value>>> = Vec::new();
    loop {
        let cell = match cells.next_cell() {
            Ok(Some(cell)) => cell,
            Ok(None) => break,
            Err(_) => return Err(ParseError::invalid("xlsx")),
        };
        let (row, column) = cell.get_position();
        let (row, column) = (u64::from(row), u64::from(column));
        // Refused before anything is allocated for the cell's position.
        if row > max_row + 1 || column >= limits.max_columns {
            return Err(ParseError::Invalid {
                row: None,
                reason: "too-large",
            });
        }
        let value = match cell.get_value() {
            DataRef::Empty => None,
            DataRef::Int(v) => Some(Value::from(*v)),
            DataRef::Float(v) => Some(number(*v).ok_or_else(|| ParseError::at(row.max(1), "number"))?),
            DataRef::String(v) => Some(Value::String(v.clone())),
            DataRef::SharedString(v) => Some(Value::String((*v).to_owned())),
            DataRef::Bool(v) => Some(Value::Bool(*v)),
            DataRef::DateTime(v) => Some(Value::String(
                excel_date(v).ok_or_else(|| ParseError::at(row.max(1), "date"))?,
            )),
            DataRef::DateTimeIso(v) | DataRef::DurationIso(v) => Some(Value::String(v.clone())),
            DataRef::Error(_) => return Err(ParseError::at(row.max(1), "error-cell")),
        };
        let column = column as usize;
        if row == 0 {
            if header.len() <= column {
                header.resize(column + 1, None);
            }
            header[column] = match value {
                None => None,
                Some(Value::String(text)) => Some(text),
                Some(other) => Some(other.to_string()),
            };
            continue;
        }
        if row > max_row {
            // A non-empty cell past the last data row the limit admits.
            if value.is_some() {
                return Err(ParseError::TooManyRows { limit: limits.max_rows });
            }
            continue;
        }
        let Some(value) = value else { continue };
        if column >= header.len() || header[column].is_none() {
            return Err(ParseError::at(row, "empty-column"));
        }
        let at = row as usize - 1;
        if rows.len() <= at {
            rows.resize_with(at + 1, Vec::new);
        }
        let cells = &mut rows[at];
        if cells.len() < header.len() {
            cells.resize(header.len(), None);
        }
        cells[column] = Some(value);
    }
    let columns: Vec<String> = match header.iter().cloned().collect::<Option<Vec<String>>>() {
        Some(columns) => columns,
        None => return Err(ParseError::invalid("empty-column")),
    };
    check_columns(&columns, limits)?;
    // Rows after the last non-empty row are ignored: `rows` ends at it by construction.
    for row in &mut rows {
        row.resize(columns.len(), None);
    }
    finish(columns, rows)
}

/// A float as its JSON number; an integral float such as `1.0` becomes the integer `1`.
fn number(value: f64) -> Option<Value> {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        return Some(Value::from(value as i64));
    }
    Number::from_f64(value).map(Value::Number)
}

/// A date or time cell as an RFC 3339 date (`2026-11-23`) or date-time (`2026-11-23T12:00:00Z`).
/// Excel stores no zone; the date-time is written in UTC.
fn excel_date(value: &calamine::ExcelDateTime) -> Option<String> {
    if !value.is_datetime() {
        return None;
    }
    let serial = value.as_f64();
    if !(0.0..2_958_466.0).contains(&serial) {
        return None;
    }
    let (year, month, day, hour, minute, second, milli) = value.to_ymd_hms_milli();
    let date = jiff::civil::Date::new(
        i16::try_from(year).ok()?,
        i8::try_from(month).ok()?,
        i8::try_from(day).ok()?,
    )
    .ok()?;
    if serial.fract() == 0.0 {
        return Some(date.to_string());
    }
    let time = jiff::civil::Time::new(
        i8::try_from(hour).ok()?,
        i8::try_from(minute).ok()?,
        i8::try_from(second).ok()?,
        i32::from(milli) * 1_000_000,
    )
    .ok()?;
    let stamp = date
        .to_datetime(time)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .ok()?
        .timestamp();
    Some(stamp.to_string())
}

#[cfg(test)]
mod tests;

/// The counting allocator of `xlsx_far_corner_is_refused_before_allocating` (C8): kn-core's unit
/// test binary allocates through it. nextest runs each test in its own process, so the count a
/// test reads is its own.
#[cfg(test)]
pub(crate) mod alloc_probe {
    use std::alloc::System;

    use stats_alloc::{INSTRUMENTED_SYSTEM, StatsAlloc};

    #[global_allocator]
    static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

    /// Bytes allocated by the process so far.
    pub(crate) fn allocated() -> usize {
        GLOBAL.stats().bytes_allocated
    }
}
