//! Spec p6/09 C8: a far-corner cell is refused with a bounded allocation. A binary of its own: its
//! counting allocator would slow every other kn-core test, which allocate most of what they do.
//! It includes the parser's source, which names nothing else in the crate, so the parser stays
//! private (its own unit tests come along and run here too).

#![allow(clippy::unwrap_used, clippy::expect_used, dead_code, missing_docs)]

use std::alloc::System;

use stats_alloc::{INSTRUMENTED_SYSTEM, StatsAlloc};

#[path = "../src/bulk_jobs/parse.rs"]
mod parse;

/// nextest runs each test in its own process, so the count a test reads is its own.
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

#[test]
fn xlsx_far_corner_is_refused_before_allocating() {
    let (far, limits) = parse::tests::far_corner();
    let before = GLOBAL.stats().bytes_allocated;
    let parsed = parse::parse(parse::Format::Xlsx, &far, b',', limits);
    let used = GLOBAL.stats().bytes_allocated.saturating_sub(before);
    // Refused by its position, before any row or column storage up to it exists (`rows` and
    // `header` grow only for admitted positions).
    assert_eq!(
        parsed,
        Err(parse::ParseError::Invalid {
            row: None,
            reason: "too-large"
        })
    );
    // The archive check's buffer and calamine's reader buffers are a few hundred KiB; a dense
    // rectangle to XFD1048576 would be gigabytes.
    assert!(used > 0, "the counting allocator is not installed");
    assert!(used < 8 * 1024 * 1024, "{used} bytes allocated");
}
