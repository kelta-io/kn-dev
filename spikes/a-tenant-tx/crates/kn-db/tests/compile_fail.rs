//! Compile-time half of the isolation proof (trybuild). Each `ui/fail/*.rs` must fail to
//! compile with the error recorded next to it; `ui/pass/*.rs` shows the intended usage compiles,
//! so the failures are about the types, not a broken fixture.

#[test]
fn tenant_isolation_is_enforced_by_the_type_system() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/pass/*.rs");
    t.compile_fail("tests/ui/fail/*.rs");
}
