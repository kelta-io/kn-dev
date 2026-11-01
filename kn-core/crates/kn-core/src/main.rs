//! `kn-core`: the core service alone (split topology).

use std::process::ExitCode;

fn main() -> ExitCode {
    kn_core::cli::main()
}
