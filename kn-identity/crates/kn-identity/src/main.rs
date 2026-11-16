//! `kn-identity`: the split binary (spec p1/01).

use std::process::ExitCode;

fn main() -> ExitCode {
    kn_identity::cli::main()
}
