//! `kn.date-range-input`'s model (kn-dev spec p2/43 R27–R31): the preset catalog, `resolve_range`
//! (a pure function of the preset, `now`, the zone and the week start) and the `date-range` state
//! initializer. Wall times are epoch milliseconds read as UTC, as in the web model, so the two
//! agree on every vector in kn-protocol `ui/conformance/date-range/resolve.json`.

use std::sync::LazyLock;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::{Map, Value};

const SECOND: i64 = 1000;
const DAY: i64 = 86_400_000;

/// The seeded catalog, kn-protocol `ui/date-range-presets.json` (R29).
static PRESETS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    serde_json::from_str::<Value>(include_str!(
        "../../../../kn-protocol/ui/date-range-presets.json"
    ))
    .ok()
    .and_then(|catalog| catalog.get("presets").and_then(Value::as_array).cloned())
    .unwrap_or_default()
});

/// The default preset key (R29).
const DEFAULT_PRESET: &str = "24h";

fn preset_by_key(key: &str) -> Option<&'static Value> {
    PRESETS
        .iter()
        .find(|preset| preset.get("key").and_then(Value::as_str) == Some(key))
}

/// The zone of `name`: an IANA zone from the bundled database, `UTC`, or none.
pub(crate) fn time_zone(name: &str) -> Option<TimeZone> {
    if name == "UTC" {
        return Some(TimeZone::UTC);
    }
    let (canonical, bytes) = jiff_tzdb::get(name)?;
    TimeZone::tzif(canonical, bytes).ok()
}

/// The zone a view computes in: the first known zone, else UTC (kn-dev spec p2/43 Q1).
pub(crate) fn view_time_zone(candidates: &[Option<&str>]) -> String {
    candidates
        .iter()
        .flatten()
        .find(|zone| time_zone(zone).is_some())
        .map_or_else(|| "UTC".to_owned(), |zone| (*zone).to_owned())
}

/// A local wall time.
#[derive(Debug, Clone, Copy)]
struct Wall {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    /// ISO weekday, 1 (Monday) to 7.
    weekday: i64,
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if month <= 2 {
            yoe + era * 400 + 1
        } else {
            yoe + era * 400
        },
        month,
        day,
    )
}

/// Epoch milliseconds of a wall time read as UTC; out-of-range fields carry over.
fn wall_ms(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64) -> i64 {
    let months = year * 12 + (month - 1);
    let (year, month) = (months.div_euclid(12), months.rem_euclid(12) + 1);
    let days = days_from_civil(year, month, 1) + (day - 1);
    days * DAY + ((hour * 60 + minute) * 60 + second) * SECOND
}

fn wall_of(ms: i64) -> Wall {
    let days = ms.div_euclid(DAY);
    let rest = ms.rem_euclid(DAY) / SECOND;
    let (year, month, day) = civil_from_days(days);
    let weekday = (days + 3).rem_euclid(7) + 1;
    Wall {
        year,
        month,
        day,
        hour: rest / 3600,
        minute: rest / 60 % 60,
        second: rest % 60,
        weekday,
    }
}

fn days_in_month(year: i64, month: i64) -> i64 {
    (wall_ms(year, month + 1, 1, 0, 0, 0) - wall_ms(year, month, 1, 0, 0, 0)) / DAY
}

/// The local wall time of `instant` in `zone`, as epoch ms read as UTC.
fn local_wall_ms(instant: i64, zone: &TimeZone) -> Result<i64, ()> {
    let seconds = instant.div_euclid(SECOND) * SECOND;
    let stamp = Timestamp::from_millisecond(seconds).map_err(|_| ())?;
    let local = zone.to_datetime(stamp);
    Ok(wall_ms(
        i64::from(local.year()),
        i64::from(local.month()),
        i64::from(local.day()),
        i64::from(local.hour()),
        i64::from(local.minute()),
        i64::from(local.second()),
    ))
}

fn local_time(instant: i64, zone: &TimeZone) -> Result<Wall, ()> {
    local_wall_ms(instant, zone).map(wall_of)
}

fn offset_at(instant: i64, zone: &TimeZone) -> Result<i64, ()> {
    let seconds = instant.div_euclid(SECOND) * SECOND;
    Ok(local_wall_ms(seconds, zone)? - seconds)
}

/// The instant of a local wall time: its first occurrence when it repeats, the first instant
/// after it when it does not exist.
fn instant_of_wall(wall: i64, zone: &TimeZone) -> Result<i64, ()> {
    let mut offsets = vec![
        offset_at(wall - DAY, zone)?,
        offset_at(wall, zone)?,
        offset_at(wall + DAY, zone)?,
    ];
    offsets.dedup();
    let mut best: Option<i64> = None;
    for offset in &offsets {
        let candidate = wall - offset;
        if local_wall_ms(candidate, zone)? == wall && best.is_none_or(|best| candidate < best) {
            best = Some(candidate);
        }
    }
    if let Some(best) = best {
        return Ok(best);
    }
    let candidates: Vec<i64> = offsets.iter().map(|offset| wall - offset).collect();
    let mut low = candidates.iter().copied().min().unwrap_or(wall);
    let mut high = candidates.iter().copied().max().unwrap_or(wall);
    if local_wall_ms(high, zone)? < wall {
        return Ok(high);
    }
    while high - low > SECOND {
        let middle = ((low + high) / 2).div_euclid(SECOND) * SECOND;
        if local_wall_ms(middle, zone)? >= wall {
            high = middle;
        } else {
            low = middle;
        }
    }
    Ok(high)
}

fn instant_of(zone: &TimeZone, year: i64, month: i64, day: i64) -> Result<i64, ()> {
    instant_of_wall(wall_ms(year, month, day, 0, 0, 0), zone)
}

fn date_text(year: i64, month: i64, day: i64) -> String {
    let year = if year < 0 {
        format!("-{:06}", -year)
    } else {
        format!("{year:04}")
    };
    format!("{year}-{month:02}-{day:02}")
}

fn instant_text(instant: i64) -> String {
    let wall = wall_of(instant.div_euclid(SECOND) * SECOND);
    format!(
        "{}T{:02}:{:02}:{:02}Z",
        date_text(wall.year, wall.month, wall.day),
        wall.hour,
        wall.minute,
        wall.second
    )
}

/// An ISO 8601 duration of weeks, days, hours, minutes and seconds, in ms (days are 24 h).
fn duration_ms(text: &str) -> Option<i64> {
    let rest = text.strip_prefix('P')?;
    if rest.is_empty() || text.ends_with('T') {
        return None;
    }
    let (date, time) = rest.split_once('T').unwrap_or((rest, ""));
    let mut total = 0_i64;
    let mut read = |part: &str, units: &[(char, i64)]| -> Option<()> {
        let mut number = String::new();
        let mut at = 0;
        for c in part.chars() {
            if c.is_ascii_digit() {
                number.push(c);
                continue;
            }
            let position = units.iter().skip(at).position(|(unit, _)| *unit == c)? + at;
            total += number.parse::<i64>().ok()? * units[position].1;
            number.clear();
            at = position + 1;
        }
        number.is_empty().then_some(())
    };
    read(date, &[('W', 7 * DAY), ('D', DAY)])?;
    read(time, &[('H', 3_600_000), ('M', 60_000), ('S', SECOND)])?;
    Some(total)
}

fn parse_instant(text: &str) -> Option<i64> {
    let stamp: Timestamp = text.parse().ok()?;
    Some(stamp.as_millisecond().div_euclid(SECOND) * SECOND)
}

fn parse_date(text: &str) -> Option<(i64, i64, i64)> {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year: i64 = text.get(0..4)?.parse().ok()?;
    let month: i64 = text.get(5..7)?.parse().ok()?;
    let day: i64 = text.get(8..10)?.parse().ok()?;
    ((1..=12).contains(&month) && day >= 1 && day <= days_in_month(year, month))
        .then_some((year, month, day))
}

fn bound_ms(text: &str, zone: &TimeZone) -> Option<i64> {
    match parse_date(text) {
        Some((year, month, day)) => instant_of(zone, year, month, day).ok(),
        None => parse_instant(text),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Unit {
    Minute,
    Hour,
    Day,
    Week,
    Month,
    Quarter,
    /// A preset's unit only (kn-dev spec p11/01 R18).
    Half,
    Year,
}

impl Unit {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "minute" => Self::Minute,
            "hour" => Self::Hour,
            "day" => Self::Day,
            "week" => Self::Week,
            "month" => Self::Month,
            "quarter" => Self::Quarter,
            "half" => Self::Half,
            "year" => Self::Year,
            _ => return None,
        })
    }

    fn fixed_ms(self) -> Option<i64> {
        match self {
            Self::Minute => Some(60_000),
            Self::Hour => Some(3_600_000),
            _ => None,
        }
    }
}

fn shift_wall(wall: Wall, unit: Unit, count: i64) -> i64 {
    match unit {
        Unit::Minute | Unit::Hour | Unit::Day => wall_ms(
            wall.year,
            wall.month,
            wall.day + count,
            wall.hour,
            wall.minute,
            wall.second,
        ),
        Unit::Week => wall_ms(
            wall.year,
            wall.month,
            wall.day + 7 * count,
            wall.hour,
            wall.minute,
            wall.second,
        ),
        Unit::Month | Unit::Quarter | Unit::Half | Unit::Year => {
            let months = match unit {
                Unit::Month => count,
                Unit::Quarter => 3 * count,
                Unit::Half => 6 * count,
                _ => 12 * count,
            };
            let index = wall.year * 12 + (wall.month - 1) + months;
            let year = index.div_euclid(12);
            let month = index - year * 12 + 1;
            let day = wall.day.min(days_in_month(year, month));
            wall_ms(year, month, day, wall.hour, wall.minute, wall.second)
        }
    }
}

fn unit_start(local: Wall, unit: Unit, week_start: i64) -> Wall {
    wall_of(match unit {
        Unit::Minute => wall_ms(
            local.year,
            local.month,
            local.day,
            local.hour,
            local.minute,
            0,
        ),
        Unit::Hour => wall_ms(local.year, local.month, local.day, local.hour, 0, 0),
        Unit::Day => wall_ms(local.year, local.month, local.day, 0, 0, 0),
        Unit::Week => wall_ms(
            local.year,
            local.month,
            local.day - (local.weekday - week_start + 7) % 7,
            0,
            0,
            0,
        ),
        Unit::Month => wall_ms(local.year, local.month, 1, 0, 0, 0),
        Unit::Quarter => wall_ms(local.year, (local.month - 1) / 3 * 3 + 1, 1, 0, 0, 0),
        Unit::Half => wall_ms(local.year, (local.month - 1) / 6 * 6 + 1, 1, 0, 0, 0),
        Unit::Year => wall_ms(local.year, 1, 1, 0, 0, 0),
    })
}

fn unit_boundary(start: Wall, unit: Unit, count: i64, zone: &TimeZone) -> Result<i64, ()> {
    if let Some(fixed) = unit.fixed_ms() {
        let wall = wall_ms(
            start.year,
            start.month,
            start.day,
            start.hour,
            start.minute,
            0,
        );
        return Ok(instant_of_wall(wall, zone)? + count * fixed);
    }
    instant_of_wall(shift_wall(start, unit, count), zone)
}

fn one_unit_before(instant: i64, unit: Unit, zone: &TimeZone) -> Result<i64, ()> {
    if let Some(fixed) = unit.fixed_ms() {
        return Ok(instant - fixed);
    }
    instant_of_wall(shift_wall(local_time(instant, zone)?, unit, -1), zone)
}

fn local_date(instant: i64, zone: &TimeZone, round_up: bool) -> Result<String, ()> {
    let local = local_time(instant, zone)?;
    if round_up && instant_of(zone, local.year, local.month, local.day)? != instant {
        let next = wall_of(wall_ms(local.year, local.month, local.day + 1, 0, 0, 0));
        return Ok(date_text(next.year, next.month, next.day));
    }
    Ok(date_text(local.year, local.month, local.day))
}

/// A resolved range with its previous one; every `to` is exclusive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Range {
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) previous_from: String,
    pub(crate) previous_to: String,
}

/// What a range stands for: a preset of the catalog, or a hand-set range.
pub(crate) enum Choice<'a> {
    Preset(&'a Value),
    /// A hand-set range (R32): the date-range block's own choice.
    Custom {
        from: &'a str,
        to: &'a str,
    },
}

/// The range `choice` stands for at `now` in `zone_name`, with its previous range (R28, R30).
pub(crate) fn resolve_range(
    choice: &Choice<'_>,
    now: &str,
    zone_name: &str,
    week_start: i64,
    date: bool,
) -> Option<Range> {
    if !(1..=7).contains(&week_start) {
        return None;
    }
    let zone = time_zone(zone_name)?;
    let now = now
        .parse::<Timestamp>()
        .ok()?
        .as_millisecond()
        .div_euclid(SECOND)
        * SECOND;
    let (from, to, previous_from, previous_to) = match choice {
        Choice::Custom { from, to } => {
            let start = bound_ms(from, &zone)?;
            let end = bound_ms(to, &zone)?;
            if start >= end {
                return None;
            }
            match (parse_date(from), parse_date(to)) {
                (Some(first), Some(last)) => {
                    let days = (wall_ms(last.0, last.1, last.2, 0, 0, 0)
                        - wall_ms(first.0, first.1, first.2, 0, 0, 0))
                    .div_euclid(DAY);
                    let previous = instant_of(&zone, first.0, first.1, first.2 - days).ok()?;
                    (start, end, previous, start)
                }
                _ => (start, end, start - (end - start), start),
            }
        }
        Choice::Preset(preset) => {
            if let Some(unit) = preset.get("calendar").and_then(Value::as_str) {
                let unit = Unit::parse(unit)?;
                let offset = preset.get("offset").and_then(Value::as_i64)?;
                if offset > 0 {
                    return None;
                }
                let to_date = preset.get("toDate") == Some(&Value::Bool(true));
                let start = unit_start(local_time(now, &zone).ok()?, unit, week_start);
                let boundary = |count: i64| unit_boundary(start, unit, count, &zone).ok();
                (
                    boundary(offset)?,
                    if to_date { now } else { boundary(offset + 1)? },
                    boundary(offset - 1)?,
                    if to_date {
                        one_unit_before(now, unit, &zone).ok()?
                    } else {
                        boundary(offset)?
                    },
                )
            } else {
                let length = duration_ms(preset.get("rolling").and_then(Value::as_str)?)?;
                (now - length, now, now - 2 * length, now - length)
            }
        }
    };
    if date {
        return Some(Range {
            from: local_date(from, &zone, false).ok()?,
            to: local_date(to, &zone, true).ok()?,
            previous_from: local_date(previous_from, &zone, false).ok()?,
            previous_to: local_date(previous_to, &zone, true).ok()?,
        });
    }
    Some(Range {
        from: instant_text(from),
        to: instant_text(to),
        previous_from: instant_text(previous_from),
        previous_to: instant_text(previous_to),
    })
}

/// The clock every initializer reads (kn-dev spec p2/43 R10, R30).
pub(crate) struct Clock<'a> {
    pub(crate) now: &'a str,
    pub(crate) time_zone: &'a str,
    pub(crate) week_start: i64,
}

/// A preset of the bundled catalog by key.
pub(crate) fn preset(key: &str) -> Option<&'static Value> {
    preset_by_key(key)
}

/// Every preset's key, in the catalog's order.
pub(crate) fn preset_keys() -> impl Iterator<Item = &'static str> {
    PRESETS
        .iter()
        .filter_map(|preset| preset.get("key").and_then(Value::as_str))
}

fn prop_text<'a>(props: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    props
        .get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

/// Every state entry a date-range node writes (`fromState`, `toState`, then the optional ones).
pub(crate) fn range_entry_names(props: &Map<String, Value>) -> Vec<String> {
    [
        "fromState",
        "toState",
        "previousFromState",
        "previousToState",
        "presetState",
    ]
    .iter()
    .filter_map(|name| prop_text(props, name).map(str::to_owned))
    .collect()
}

/// The preset a node starts on: `defaultPreset` when it names a known one, else `24h` (R29).
pub(crate) fn start_preset(props: &Map<String, Value>) -> Option<&'static Value> {
    preset_by_key(prop_text(props, "defaultPreset").unwrap_or(DEFAULT_PRESET))
        .or_else(|| preset_by_key(DEFAULT_PRESET))
}

/// The entries for `choice`, all at once (R32): `from`, `to`, and the previous range and the
/// preset key (null for a hand-set range) when the node names their entries; `None` when the
/// props are not usable or the range does not resolve.
pub(crate) fn range_entries(
    props: &Map<String, Value>,
    choice: &Choice<'_>,
    clock: &Clock<'_>,
) -> Option<Vec<(String, Value)>> {
    let from_state = prop_text(props, "fromState")?;
    let to_state = prop_text(props, "toState")?;
    let date = props.get("granularity").and_then(Value::as_str) == Some("date");
    let range = resolve_range(choice, clock.now, clock.time_zone, clock.week_start, date)?;
    let mut entries = vec![
        (from_state.to_owned(), Value::String(range.from)),
        (to_state.to_owned(), Value::String(range.to)),
    ];
    if let Some(name) = prop_text(props, "previousFromState") {
        entries.push((name.to_owned(), Value::String(range.previous_from)));
    }
    if let Some(name) = prop_text(props, "previousToState") {
        entries.push((name.to_owned(), Value::String(range.previous_to)));
    }
    if let Some(name) = prop_text(props, "presetState") {
        let key = match choice {
            Choice::Preset(preset) => preset.get("key").cloned().unwrap_or(Value::Null),
            Choice::Custom { .. } => Value::Null,
        };
        entries.push((name.to_owned(), key));
    }
    Some(entries)
}

/// `stateInit: date-range` (R31): the start preset's entries, or none when the props are not usable.
pub(crate) fn init_date_range(
    props: &Map<String, Value>,
    clock: &Clock<'_>,
) -> Option<Vec<(String, Value)>> {
    range_entries(props, &Choice::Preset(start_preset(props)?), clock)
}

/// A bound as the custom editor shows it: `YYYY-MM-DD`, or the local `YYYY-MM-DDTHH:mm` in the
/// zone; `''` when there is none.
pub(crate) fn input_text(bound: Option<&str>, date: bool, zone_name: &str) -> String {
    let Some(bound) = bound.filter(|bound| !bound.is_empty()) else {
        return String::new();
    };
    if date {
        return bound.chars().take(10).collect();
    }
    let (Some(instant), Some(zone)) = (parse_instant(bound), time_zone(zone_name)) else {
        return String::new();
    };
    match local_time(instant, &zone) {
        Ok(wall) => format!(
            "{}T{:02}:{:02}",
            date_text(wall.year, wall.month, wall.day),
            wall.hour,
            wall.minute
        ),
        Err(()) => String::new(),
    }
}

/// The editor's text as a bound: the date itself, or the instant of the local time in the zone.
pub(crate) fn bound_of(text: &str, date: bool, zone_name: &str) -> Option<String> {
    let digits = |range: std::ops::Range<usize>| {
        text.get(range)
            .filter(|part| part.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|part| part.parse::<i64>().ok())
    };
    let bytes = text.as_bytes();
    let shaped = bytes.len() >= 10 && bytes[4] == b'-' && bytes[7] == b'-';
    if date {
        return (shaped
            && bytes.len() == 10
            && digits(0..4).is_some()
            && digits(5..7).is_some()
            && digits(8..10).is_some())
        .then(|| text.to_owned());
    }
    if !(shaped && bytes.len() >= 16 && bytes[10] == b'T' && bytes[13] == b':') {
        return None;
    }
    let (year, month, day) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
    let (hour, minute) = (digits(11..13)?, digits(14..16)?);
    let zone = time_zone(zone_name)?;
    let instant = instant_of_wall(wall_ms(year, month, day, hour, minute, 0), &zone).ok()?;
    Some(instant_text(instant))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{Choice, resolve_range, view_time_zone};

    fn file(name: &str) -> Value {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/date-range/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
        serde_json::from_str(&text).unwrap_or_else(|error| panic!("{path}: {error}"))
    }

    #[test]
    fn editor_texts_round_trip_in_the_zone() {
        use super::{bound_of, input_text};
        let zone = "Europe/Berlin";
        assert_eq!(
            input_text(Some("2026-03-31T12:00:00Z"), false, zone),
            "2026-03-31T14:00"
        );
        assert_eq!(
            bound_of("2026-03-31T14:00", false, zone).as_deref(),
            Some("2026-03-31T12:00:00Z")
        );
        // The hour that does not exist (spring forward) starts at the first instant after it.
        assert_eq!(
            bound_of("2026-03-29T02:30", false, zone).as_deref(),
            Some("2026-03-29T01:00:00Z")
        );
        assert_eq!(input_text(Some("2026-03-01"), true, zone), "2026-03-01");
        assert_eq!(
            bound_of("2026-03-01", true, zone).as_deref(),
            Some("2026-03-01")
        );
        assert_eq!(bound_of("2026-3-01", true, zone), None);
        assert_eq!(bound_of("yesterday", false, zone), None);
        assert_eq!(input_text(None, false, zone), "");
        assert_eq!(input_text(Some("nope"), false, zone), "");
    }

    #[test]
    fn every_resolve_vector() {
        let vectors = file("resolve.json");
        let cases = vectors["cases"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        assert!(!cases.is_empty());
        for case in cases {
            let name = case["name"].as_str().unwrap_or_default();
            let choice = match case.get("custom") {
                Some(custom) => Choice::Custom {
                    from: custom["from"].as_str().unwrap_or_default(),
                    to: custom["to"].as_str().unwrap_or_default(),
                },
                None => Choice::Preset(&case["preset"]),
            };
            let range = resolve_range(
                &choice,
                case["now"].as_str().unwrap_or_default(),
                case["timeZone"].as_str().unwrap_or_default(),
                case["weekStart"].as_i64().unwrap_or(1),
                case["granularity"] == "date",
            )
            .unwrap_or_else(|| panic!("{name}: no range"));
            let expected = &case["expected"];
            assert_eq!(range.from, expected["from"], "{name}");
            assert_eq!(range.to, expected["to"], "{name}");
            assert_eq!(range.previous_from, expected["previousFrom"], "{name}");
            assert_eq!(range.previous_to, expected["previousTo"], "{name}");
        }
    }

    #[test]
    fn every_view_time_zone_vector() {
        let vectors = file("view-time-zone.json");
        for case in vectors["cases"].as_array().into_iter().flatten() {
            let zone = view_time_zone(&[case["profile"].as_str(), case["device"].as_str()]);
            assert_eq!(
                zone,
                case["zone"].as_str().unwrap_or_default(),
                "{}",
                case["name"]
            );
        }
    }
}
