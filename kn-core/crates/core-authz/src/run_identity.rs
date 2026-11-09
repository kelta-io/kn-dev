//! Source scans of kn-dev spec p3/06 C2: who builds a run identity. The identity carries the
//! authority an assertion's `sub` carries, so a new caller is a review prompt: add it to the
//! spec first, then here.

use crate::field_access::scans::{set, users_of};

#[test]
fn only_the_record_tools_build_it() {
    assert_eq!(
        users_of(&[concat!("Identity::", "run(")]),
        set(&["core-authz/src/records.rs"])
    );
    // The record tools land with the flow engine (spec p3/03); until then nothing builds one.
    assert_eq!(users_of(&[concat!(".run_", "identity(")]), set(&[]));
}
