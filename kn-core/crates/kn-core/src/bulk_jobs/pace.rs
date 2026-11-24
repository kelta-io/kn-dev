//! A job's pace (spec p6/09 C10): after a batch of `n` rows that took `t`, the next batch runs
//! `max(0, n / bulk.rows-per-second − t)` later, so a job writes at most that rate on average.

use std::time::Duration;

/// The delay before the next batch.
pub(crate) fn next_delay(rows: u64, took: Duration, rows_per_second: u64) -> Duration {
    let budget = Duration::from_secs_f64(rows as f64 / rows_per_second.max(1) as f64);
    budget.saturating_sub(took)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_run_at_holds_the_rate() {
        assert_eq!(
            next_delay(200, Duration::from_millis(500), 100),
            Duration::from_millis(1_500)
        );
        assert_eq!(next_delay(200, Duration::from_secs(3), 100), Duration::ZERO);
        assert_eq!(next_delay(5, Duration::ZERO, 1), Duration::from_secs(5));
        assert_eq!(next_delay(0, Duration::ZERO, 100), Duration::ZERO);
        // The rate a job holds over many batches: total delay plus work is n / rate.
        let (rows, took) = (50, Duration::from_millis(100));
        assert_eq!(next_delay(rows, took, 100) + took, Duration::from_millis(500));
    }
}
