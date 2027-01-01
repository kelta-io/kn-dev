//! A file's name (R16): the report's title and the day, "Bookings by region 2026-12-30.pdf".

/// The most characters of a title in a name.
const LONGEST: usize = 100;
/// What some system refuses in a name.
const REFUSED: [char; 9] = ['/', '\\', ':', '*', '?', '"', '<', '>', '|'];

/// The name of the file of `title` made on `day` (the run's, in its zone). What a system refuses
/// becomes a space; a title with nothing left gives only the day.
pub fn file_name(title: &str, day: jiff::civil::Date, extension: &str) -> String {
    // Marks that turn the direction of text can make `gpj.exe` of a name.
    let turns = |c: char| matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let clean: String = title
        .chars()
        .filter(|c| !turns(*c))
        .map(|c| if c.is_control() || REFUSED.contains(&c) { ' ' } else { c })
        .collect();
    let words = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = words.trim_matches('.').chars().take(LONGEST).collect();
    let short = short.trim();
    let space = if short.is_empty() { "" } else { " " };
    format!("{short}{space}{day}.{extension}")
}

#[cfg(test)]
mod tests {
    use super::file_name;

    #[test]
    fn the_title_and_the_day() {
        let name = |title: &str| file_name(title, jiff::civil::date(2026, 12, 30), "pdf");
        assert_eq!(name("Bookings by region"), "Bookings by region 2026-12-30.pdf");
        assert_eq!(name("In/out: \"all\"\n<2026>"), "In out all 2026 2026-12-30.pdf");
        assert_eq!(name("Umsätze 北"), "Umsätze 北 2026-12-30.pdf");
        assert_eq!(name("../.."), "2026-12-30.pdf");
        assert_eq!(name("a\u{202e}fdp"), "afdp 2026-12-30.pdf");
        assert_eq!(name(&"x".repeat(300)).chars().count(), 100 + 15);
    }
}
