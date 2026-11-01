# Gate 0: review of slice 9f (Rust module SDK + Rust billing module)

Phase 0 step 1 (`ROADMAP.md`): review the 9f numbers (build times, agent iterations, CI failures)
before Kelta Next commits to Rust. This is the last cheap stop.

**Read: GO, with four conditions on the Kelta Next CI and workspace (§6).** The agent-written
Rust did not fail CI once. The real compile, lint and test work takes about 40 s. The CI job takes
3–4 minutes because of Docker layer-cache transfer, not the compiler. The billing module image is
46–98× smaller than the Java images, and at idle the module uses under 1 % of their memory
(4.4 MiB peak in 24 h).

Scope: kelta-io/kelta#2104 (9f, merged 2026-10-31 09:58 UTC) and every later PR that changed the
Rust in `kelta-modules/`: #2105, #2107, #2119, #2126, #2135. Also the three closed Dependabot PRs
#2106, #2109 and #2110. Times are UTC. Data comes from the GitHub Actions API (`gh run list`,
`gh api …/jobs`, job logs), the registry API, Mimir, read-only `kubectl get/top`, and local
builds in a temp copy. Nothing in the cluster was changed.

## 1. PR iterations

| PR | What | Commits | Pushes (= CI runs) | Review-fix rounds | CI runs with a failed job | Open → merge |
|---|---|---|---|---|---|---|
| #2104 | 9f: SDK crate + billing service. +12,726 / −683 lines, 91 files; 7,438 lines of Rust | 2 | 2 | 1 | 0 | 47 min |
| #2105 | Dependabot `base64` | 1 | 1 | 0 | 0 | 5 h 25 min (queued) |
| #2107 | Dependabot `jsonwebtoken` | 1 | 1 | 0 | 0 | 5 h 25 min (queued) |
| #2106, #2109, #2110 | Dependabot `hmac`, `sha2`, `p256`, one crate each | 1 each | 4 in all | — | 4 | closed, replaced by #2126 |
| #2126 | The three RustCrypto bumps together | 1 | 1 | 0 | 0 | 11 min |
| #2119 | 9h: task tokens. Mostly Java; 185 lines of Rust in the SDK | 3 | 3 | 1, plus 1 docs fix | 1 | 1 h 18 min |
| #2135 | `act.source`. Mostly Java; 228 lines of Rust | 6 | 7 (rebases) | 2, plus 2 rebase fixes | 1 | 3 h 48 min |

- **No PR has a GitHub review.** Every review round happened inside the authoring session, and
  the fixes landed as commits named "review". Craig merged every PR himself.
- **What review found in 9f** (commit `a7c7fb1`): only domain and contract defects. A pass was
  granted without checking `payment_status`. Async payment events were not handled. A duplicate
  pass was possible (now a unique checkout-session id). Out-of-order subscription events were
  applied. A tenant mismatch was not rejected. The module's deploy check could roll back the
  platform. None of them is a Rust-language or memory-safety defect. All of them were fixed
  before merge.
- **Agent iterations.** 9f was one agent session (Opus 5.5, effort xhigh). The session started at
  07:20 and the first commit was at 09:09, so authoring took 1 h 49 min. That includes the SDK, the
  service, 111 tests, the harness scenario, the CI jobs and the docs. The PR opened at 09:11, the
  review fixes were pushed at 09:48, and it merged at 09:58. The session transcript shows local
  compile errors fixed before the push (for example E0507, a move out of a borrow). The number of
  local compile loops was not counted.

## 2. CI failures

19 CI runs over these PRs: 12 green, 6 with a failed job (one of them also superseded), and 1
cancelled only because a newer push superseded it.

| Runs | Cause | Rust? |
|---|---|---|
| 4 (#2106 ×2, #2109, #2110) | Dependabot bumped one RustCrypto crate at a time. `sha2` 0.11, `hmac` 0.13 and `p256` 0.14 share `digest` 0.11 / `rand_core` 0.10, so each bump alone fails to compile (E0277 trait bound not satisfied, E0599 `new_from_slice` / `to_encoded_point` not found). `Integration Tests` failed too: the harness builds the billing image. #2126 bumped all three together and changed 2 call sites | yes: caught at compile time |
| 1 (#2119, first push) | Marketing-site docs test: a new example in a ```` ```json ```` block was not valid JSON | no |
| 1 (#2135, 4th push) | 3 Java test-compile errors after the rebase onto #2136, which changed two constructors | no |

- **Agent-written Rust: 0 failures in 15 `Test Rust Modules` runs** (14 green, 1 cancelled with a
  superseded run).
- **Main branch:** `Build & Push kelta-billing` succeeded 4 of 4 times. `Verify kelta-billing
  module` succeeded 2 of 2. Two Build and Deploy runs (#2105 and #2107 merges) were cancelled by
  the concurrency group before they started; #2126's build shipped their changes.

## 3. Build times

### CI (self-hosted `k8s-runner`)

| Job | n | Median | Range |
|---|---|---|---|
| `Test Rust Modules` (fmt --check, clippy -D warnings, test) | 14 | **201 s** | 173–268 s |
| `Test worker` (Java) | 13 | 223 s | (7)–303 s |
| `Test gateway` (Java) | 14 | 225 s | (7)–260 s |
| `Integration Tests` | 13 | 306 s | 253–326 s |
| `E2E Tests` (per shard) | 9 | ~610 s | 546–692 s |
| Whole CI run (green) | 12 | 14.0 min | 7.6–21.7 min |

The Rust job is never on the critical path; E2E sets the wall time.

**Where the Rust job's time goes.** It runs the Dockerfile `check` stage through
`docker/build-push-action` with `cache-from/cache-to: type=gha`:

| Step | First 9f run (cold cache) | Last #2135 run (warm cache) |
|---|---|---|
| Toolchain image, apt `musl-tools`, rustup | 23 s | cached |
| Dependency build (`clippy` + `test --no-run`, ~170 crates) | **28.4 s** compiled | **144 s** to import the cached layer |
| Workspace `fmt` + `clippy -D warnings` + `test` | 11.0 s | 10.6 s |
| Export to the GHA cache (`mode=max`) | 124 s | 80 s |
| Job total | 210 s | 268 s |

Cargo's own work is ≤ 40 s. **75–85 % of the job is GHA cache transfer**, and importing the
cached dependency layer (144 s) takes 5× longer than compiling it (28 s). On main, the image
build (#2104 merge, 318 s) shows the same pattern. Its release musl build took 22.5 s for the
dependencies and 21.5 s for the workspace (thin LTO, 1 codegen unit), then 48 s of cache export.

### Local (shared 32-thread host, load average 4–7; rustc 1.99.1; dependencies pre-fetched)

Temp copy of `kelta-modules/` as of #2135 (the last Rust change on main): 6,626 lines of `src/`
Rust in 2 crates, 266 lockfile packages, 173 compiled crates.

| Build | Time |
|---|---|
| Clean `cargo build --release` | **30.5 s** |
| No-op `cargo build --release` | 0.2 s |
| Incremental release, billing file touched / edited | 15.8 s / 16.2 s |
| Incremental release, SDK edited (both crates rebuild) | 17.3 s |
| Clean debug `cargo test --no-run` | 15.9 s |
| Incremental debug `cargo test --no-run`, billing edited | **1.2 s** |

Incremental release builds sit at ~16 s because thin LTO and `codegen-units = 1` redo the final
binary on every change. Iterate in the dev profile (1.2 s); release belongs in the image build.
The stripped release binary is 6.0 MiB.

## 4. Running billing module (read-only)

| | kelta-billing (Rust) | Java services, same release |
|---|---|---|
| Image (compressed, registry artifact size) | **3.8 MB** (distroless static + one musl binary; 3.78 MB at the 9f merge) | worker 365 MB, ai 374, mcp 253, gateway 180, auth 174 |
| Memory now (cgroup working set / RSS) | **0.84 MiB / 0.60 MiB** | worker 571–612 MiB per pod (×3), ai 444, mcp 366, gateway 206, auth 129 |
| Memory, 24 h max over all billing pods (10 rollouts) | working set 4.4 MiB, RSS 3.4 MiB | — |
| CPU, 24 h average | 0.25 millicores | — |
| Requests / limits | 10m CPU, 16 Mi / 500m, 128 Mi | worker 500m, 1 Gi / 2, 2 Gi |

`kubectl top` rounds the module to `1m` CPU and `0Mi`. Caveats: billing traffic is a few webhook
and action calls a day, so these are idle numbers, not numbers under load; and cAdvisor RSS
leaves out the binary's file-backed pages.

## 5. What this does not show

- Billing is small (6.6k lines). `kn-core` is ~95k lines, ~14× more. Compile time grows with the
  crate graph, so these build times do not carry over by themselves (§6, condition 2).
- No load test of the module. The memory numbers are idle footprint.
- The count of local compile loops inside the agent session (only PR-level iterations above).

## 6. Go/no-go read

**Go.** Slice 9f is the best evidence available for the rewrite's core bet, and it holds. In one
session, an agent wrote a 7.4k-line Rust SDK and service with 111 tests in under two hours. Its
Rust passed CI on every push. The defects review caught were business logic (Stripe payment
semantics, idempotency, event order), the same class Java PRs produce, and none survived to main.
The only Rust-caused CI failures were Dependabot bumping coupled crates one at a time, and the
compiler stopped all four before anything shipped. The runtime gain is large: a 3.8 MB image and
about 1 MiB of memory, against 174–374 MB and 129–612 MiB for the Java services. Nothing here
argues for stopping. Proceed, with four conditions:

1. **No `type=gha` layer cache for Rust on the self-hosted runners.** It costs 2–5× the compile
   it saves. Use a runner-local cargo or `sccache` cache, or a persistent BuildKit builder. Budget
   for a module repo's PR job: ≤ 60 s.
2. **Design `kn-core` as a workspace of many small crates** so an edit rebuilds one crate. Run
   tests in the dev profile; use LTO only in the image build. Set a build budget in the Phase 1
   walking skeleton and measure it on every PR (for example: incremental test build < 10 s,
   clean release < 5 min).
3. **Group Dependabot updates for trait-coupled crate families** (RustCrypto `digest` /
   `rand_core`, and the like) in one update group, so they never land one at a time.
4. **Put review on GitHub for security repos.** 9f had zero GitHub reviews; its review happened
   inside the authoring session. `CLAUDE.md` rule 10 needs a visible human or reviewer-bot
   review on `kn-identity`, `kn-edge` and the `kn-core` authz paths.
