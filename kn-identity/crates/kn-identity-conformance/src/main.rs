//! `kn-identity-conformance`: the OpenID conformance harness (test only, spec p1/09a Q2). See the
//! library's documentation.

use std::process::ExitCode;

fn main() -> ExitCode {
    kn_identity_conformance::cli::main()
}
