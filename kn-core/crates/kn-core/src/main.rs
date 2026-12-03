//! `kn-core`: the core service alone (split topology).

use std::process::ExitCode;

// Spec p1/10 Q13, ops/request-latency Part I: the static musl image's own malloc takes one lock per
// allocation, so concurrent requests queue on it; mimalloc was the fastest of the three benched.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    kn_core::cli::main()
}
