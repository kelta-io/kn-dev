//! Pagination (spec p1/08 R8–R10, C18): the page a list asks for, clamped by the settings
//! `query.page-size.default`, `query.page-size.max-http` and `query.page-size.max-internal`.

/// The page-size limits of one caller, from settings (C18).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageLimits {
    /// `query.page-size.default`, before it is clamped to `max`.
    pub default_size: u64,
    /// `query.page-size.max-http` for an HTTP caller, `query.page-size.max-internal` for an
    /// internal one.
    pub max_size: u64,
}

impl PageLimits {
    /// The page size when the request names none: the default, clamped to the maximum without
    /// saying so (R10).
    pub fn default_size(&self) -> u64 {
        self.default_size.clamp(1, self.max_size.max(1))
    }
}

/// One page of a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    /// `page[number]`, at least 1.
    pub number: u64,
    /// `page[size]`, within 1 and the maximum.
    pub size: u64,
    /// The size asked for, when it was above the maximum (`meta.requestedPageSize`, R10).
    pub requested: Option<u64>,
}

/// An integer parameter: `None` when it does not parse (the default applies, R9); a value past
/// the `u64` range saturates.
fn integer(raw: Option<&str>) -> Option<i128> {
    let raw = raw?.trim();
    raw.parse::<i128>().ok().or_else(|| {
        // Digits past i128: saturate rather than fall back to the default.
        (!raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit())).then_some(i128::MAX)
    })
}

fn to_u64(n: i128) -> u64 {
    u64::try_from(n.max(0)).unwrap_or(u64::MAX)
}

impl Page {
    /// The page `page[number]` and `page[size]` ask for (R9, R10). Unparsable is the default;
    /// `page[number]` is at least 1; `page[size]` is clamped to 1 and the maximum, and only a
    /// size above the maximum is reported as clamped.
    pub fn parse(number: Option<&str>, size: Option<&str>, limits: &PageLimits) -> Self {
        let number = integer(number).map_or(1, |n| to_u64(n).max(1));
        let max = limits.max_size.max(1);
        let (size, requested) = match integer(size) {
            None => (limits.default_size(), None),
            Some(n) if n < 1 => (1, None),
            Some(n) if to_u64(n) > max => (max, Some(to_u64(n))),
            Some(n) => (to_u64(n), None),
        };
        Self {
            number,
            size,
            requested,
        }
    }

    /// The rows before this page, saturating (finding 19).
    pub fn offset(&self) -> u64 {
        (self.number - 1).saturating_mul(self.size)
    }

    /// Whether the page query can be skipped: the offset is at or past the count (R9).
    pub fn is_past(&self, total: u64) -> bool {
        self.offset() >= total
    }

    /// `ceil(total / size)`, `0` when empty (R8).
    pub fn total_pages(&self, total: u64) -> u64 {
        total.div_ceil(self.size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HTTP: PageLimits = PageLimits {
        default_size: 20,
        max_size: 200,
    };

    /// R9: defaults, the floor, unparsable values.
    #[test]
    fn defaults_and_floors() {
        assert_eq!(
            Page::parse(None, None, &HTTP),
            Page {
                number: 1,
                size: 20,
                requested: None
            }
        );
        let page = Page::parse(Some("0"), Some("abc"), &HTTP);
        assert_eq!((page.number, page.size), (1, 20));
        let page = Page::parse(Some("-3"), Some("-5"), &HTTP);
        assert_eq!((page.number, page.size, page.requested), (1, 1, None));
        let page = Page::parse(Some(" 3 "), Some("7"), &HTTP);
        assert_eq!((page.number, page.size), (3, 7));
        assert_eq!(page.offset(), 14);
    }

    /// R10 (finding 19): only a size above the maximum says clamped; clamping up and a default
    /// clamped to the maximum add nothing.
    #[test]
    fn only_a_size_above_the_maximum_says_clamped() {
        assert_eq!(Page::parse(None, Some("500"), &HTTP).requested, Some(500));
        assert_eq!(Page::parse(None, Some("500"), &HTTP).size, 200);
        assert_eq!(Page::parse(None, Some("0"), &HTTP).requested, None);
        assert_eq!(Page::parse(None, Some("200"), &HTTP).requested, None);
        let big_default = PageLimits {
            default_size: 500,
            max_size: 200,
        };
        let page = Page::parse(None, None, &big_default);
        assert_eq!((page.size, page.requested), (200, None));
    }

    /// R9 (finding 19): a huge page number saturates the offset.
    #[test]
    fn offset_saturates() {
        let max = u64::MAX.to_string();
        let page = Page::parse(Some(&max), Some("200"), &HTTP);
        assert_eq!(page.number, u64::MAX);
        assert_eq!(page.offset(), u64::MAX);
        let page = Page::parse(Some("99999999999999999999999999999999999999999999"), None, &HTTP);
        assert_eq!(page.number, u64::MAX);
        assert!(page.is_past(1_000_000));
    }

    /// R9: the offset at or past the count skips the page query.
    #[test]
    fn past_the_end_skips_the_page_query() {
        let page = Page::parse(Some("3"), Some("5"), &HTTP);
        assert!(page.is_past(10));
        assert!(!page.is_past(11));
        assert!(Page::parse(None, None, &HTTP).is_past(0));
        assert_eq!(page.total_pages(0), 0);
        assert_eq!(page.total_pages(11), 3);
    }

    /// C18: the limits come from settings; the internal maximum applies to internal callers.
    #[test]
    fn clamps_from_settings() {
        let internal = PageLimits {
            default_size: 20,
            max_size: 1000,
        };
        assert_eq!(Page::parse(None, Some("1000"), &internal).size, 1000);
        assert_eq!(Page::parse(None, Some("1000"), &HTTP).size, 200);
        let small = PageLimits {
            default_size: 5,
            max_size: 10,
        };
        assert_eq!(Page::parse(None, None, &small).size, 5);
    }
}
