//! A run's stages (kn-dev spec p10/06 R8). The engine owns every transition into `PLANNING`,
//! `CALCULATING`, `CALCULATED` and `FAILED`; the owner's are `CLOSED` and `CANCELLED`. A tenant's
//! own stages sit between `CALCULATED` and `CLOSED` and none may be removed or renamed of the
//! engine's; no transition leaves a terminal stage.

/// The stages the engine fixes, in order, with the two that end a run apart.
pub const ENGINE: [&str; 5] = ["QUEUED", "PLANNING", "CALCULATING", "CALCULATED", "CLOSED"];
/// Terminal stages that are not `CLOSED`.
pub const ENDING: [&str; 2] = ["FAILED", "CANCELLED"];

/// The engine transitions, `(from, to)`: the ones a lifecycle for `calculation-runs` must keep.
pub const TRANSITIONS: [(&str, &str); 9] = [
    ("QUEUED", "PLANNING"),
    ("PLANNING", "CALCULATING"),
    ("CALCULATING", "CALCULATED"),
    ("CALCULATED", "CLOSED"),
    ("QUEUED", "FAILED"),
    ("PLANNING", "FAILED"),
    ("CALCULATING", "FAILED"),
    ("QUEUED", "CANCELLED"),
    ("CALCULATING", "CANCELLED"),
];

/// Whether `stage` is a terminal stage.
#[must_use]
pub fn terminal(stage: &str) -> bool {
    matches!(stage, "CLOSED" | "FAILED" | "CANCELLED")
}

/// Whether `stage` is one the engine owns and a tenant may not remove or rename.
#[must_use]
pub fn engine_owned(stage: &str) -> bool {
    ENGINE.contains(&stage) || ENDING.contains(&stage)
}

/// Why a lifecycle for `calculation-runs` breaks R8: `stages` (names) and `transitions` (pairs).
/// Empty when it holds.
#[must_use]
pub fn problems(stages: &[&str], transitions: &[(&str, &str)]) -> Vec<String> {
    let mut found = Vec::new();
    for stage in ENGINE.iter().chain(&ENDING) {
        if !stages.contains(stage) {
            found.push(format!("the engine stage {stage} is missing"));
        }
    }
    for (from, to) in transitions {
        if terminal(from) && *from != "CLOSED" {
            found.push(format!("no transition leaves the terminal stage {from} (to {to})"));
        }
        if *from == "CLOSED" {
            found.push(format!("no transition leaves the terminal stage CLOSED (to {to})"));
        }
    }
    found
}

/// Validate the configured calculation lifecycle, including the review path between calculated and closed.
#[must_use]
pub fn review_problems(stages: &[&str], transitions: &[(&str, &str)]) -> Vec<String> {
    let mut found = problems(stages, transitions);
    for (from, to) in TRANSITIONS.into_iter().filter(|pair| *pair != ("CALCULATED", "CLOSED")) {
        if !transitions.contains(&(from, to)) {
            found.push(format!("the engine transition {from} to {to} is missing"));
        }
    }
    for (from, to) in transitions {
        let review = (*from == "CALCULATED" || !engine_owned(from)) && (*to == "CLOSED" || !engine_owned(to));
        if !review && !TRANSITIONS.contains(&(*from, *to)) {
            found.push(format!(
                "a tenant transition cannot replace the engine transition {from} to {to}"
            ));
        }
    }
    if !reaches(stages, transitions, "CALCULATED", "CLOSED") {
        found.push("CLOSED must be reachable from CALCULATED".to_owned());
    }
    for stage in stages.iter().copied().filter(|stage| !engine_owned(stage)) {
        if !reaches(stages, transitions, "CALCULATED", stage) || !reaches(stages, transitions, stage, "CLOSED") {
            found.push(format!(
                "the review stage {stage} must be between CALCULATED and CLOSED"
            ));
        }
    }
    found
}

/// Whether a tenant's stages and transitions leave the engine's path intact: the engine's
/// transitions are present, or each is replaced by a path through the tenant's own stages
/// between `CALCULATED` and `CLOSED`.
#[must_use]
pub fn reaches(stages: &[&str], transitions: &[(&str, &str)], from: &str, to: &str) -> bool {
    let mut seen = vec![from];
    let mut i = 0;
    while i < seen.len() {
        let at = seen[i];
        i += 1;
        for (a, b) in transitions {
            if *a == at && stages.contains(b) && !seen.contains(b) {
                if *b == to {
                    return true;
                }
                seen.push(b);
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [&str; 7] = [
        "QUEUED",
        "PLANNING",
        "CALCULATING",
        "CALCULATED",
        "CLOSED",
        "FAILED",
        "CANCELLED",
    ];

    #[test]
    fn engine_stages_are_fixed() {
        assert!(problems(&ALL, &TRANSITIONS).is_empty());
        assert!(engine_owned("CALCULATING") && engine_owned("FAILED") && !engine_owned("REVIEW"));
        let without = ["QUEUED", "PLANNING", "CALCULATED", "CLOSED", "FAILED", "CANCELLED"];
        assert_eq!(
            problems(&without, &TRANSITIONS),
            ["the engine stage CALCULATING is missing"]
        );
        let out_of_terminal = [("FAILED", "QUEUED")];
        assert_eq!(problems(&ALL, &out_of_terminal).len(), 1);
        assert_eq!(problems(&ALL, &[("CLOSED", "CALCULATED")]).len(), 1);
    }

    #[test]
    fn a_tenant_stage_between_calculated_and_closed_still_reaches_closed() {
        let mut stages = ALL.to_vec();
        stages.push("REVIEW");
        let transitions = [("CALCULATED", "REVIEW"), ("REVIEW", "CLOSED")];
        assert!(problems(&stages, &transitions).is_empty());
        assert!(reaches(&stages, &transitions, "CALCULATED", "CLOSED"));
        assert!(!reaches(&stages, &[("CALCULATED", "REVIEW")], "CALCULATED", "CLOSED"));
    }

    #[test]
    fn terminal_stages() {
        assert!(terminal("CLOSED") && terminal("FAILED") && terminal("CANCELLED"));
        assert!(!terminal("CALCULATED"));
    }
}
