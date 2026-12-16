//! The failure policy of a run (kn-dev spec p10/06 R24): the first failed subject ends a default
//! run; `tolerate N` lets `N` fail and a larger run fails `TOO_MANY_FAILURES`.

/// What a run does about failed subjects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The first failed subject fails the run.
    Stop,
    /// At most this many subjects may fail.
    Tolerate(u64),
}

/// What the run does after a subject failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Carry on.
    Continue,
    /// The run is `FAILED` with this code.
    Fail(&'static str),
}

impl Failure {
    /// The policy a run's `failurePolicy` attribute names: `{"mode":"stop"}` or
    /// `{"mode":"tolerate","count":N}`.
    #[must_use]
    pub fn parse(value: &serde_json::Value) -> Option<Self> {
        match value.get("mode")?.as_str()? {
            "stop" => Some(Self::Stop),
            "tolerate" => Some(Self::Tolerate(value.get("count")?.as_u64()?)),
            _ => None,
        }
    }

    /// The verdict once `failed` subjects have failed.
    #[must_use]
    pub fn after(self, failed: u64) -> Verdict {
        match self {
            Self::Stop if failed >= 1 => Verdict::Fail("SUBJECT_FAILED"),
            Self::Tolerate(n) if failed > n => Verdict::Fail("TOO_MANY_FAILURES"),
            _ => Verdict::Continue,
        }
    }

    /// Whether a run with `failed` failed subjects may be closed (R25).
    #[must_use]
    pub fn closable(self, failed: u64) -> bool {
        self.after(failed) == Verdict::Continue
    }
}

/// The chunks a run of `subjects` makes at `chunk_size` per chunk (R16).
#[must_use]
pub fn chunks(subjects: u64, chunk_size: u64) -> u64 {
    subjects.div_ceil(chunk_size.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_first_failure_ends_a_default_run_and_tolerate_counts() {
        assert_eq!(Failure::Stop.after(0), Verdict::Continue);
        assert_eq!(Failure::Stop.after(1), Verdict::Fail("SUBJECT_FAILED"));
        assert_eq!(Failure::Tolerate(2).after(2), Verdict::Continue);
        assert_eq!(Failure::Tolerate(2).after(3), Verdict::Fail("TOO_MANY_FAILURES"));
        assert!(Failure::Tolerate(2).closable(2) && !Failure::Stop.closable(1));
    }

    #[test]
    fn the_policy_is_read_from_its_attribute() {
        assert_eq!(Failure::parse(&json!({"mode":"stop"})), Some(Failure::Stop));
        assert_eq!(
            Failure::parse(&json!({"mode":"tolerate","count":5})),
            Some(Failure::Tolerate(5))
        );
        assert_eq!(Failure::parse(&json!({"mode":"tolerate"})), None);
        assert_eq!(Failure::parse(&json!({"mode":"x"})), None);
    }

    #[test]
    fn chunks_round_up() {
        assert_eq!(chunks(0, 200), 0);
        assert_eq!(chunks(201, 200), 2);
        assert_eq!(chunks(5, 0), 5);
    }
}
