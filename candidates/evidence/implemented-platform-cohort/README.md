# Initial implemented-platform integration cohort

`../../implemented-platform-cohort.yaml` is the exact generated YAML from successful main
preparation [41728300433](https://github.com/kelta-io/kn-dev/actions/runs/41728300433), artifact
13275148179. Its SHA-256 is
`2752f728dc9f7492cdada2bb2082a93c8ca5a50d5fa929205f634f9dfeaadd3b`.
The preparation checked the six actual registry image chains, authoritative source CI and
checkouts, published locked metadata, private installed-Node archive, and exact Core native/WASM
producer plus all 365 vectors and six SDK Git-blob assets. The retained request, receipt and
Formula proof are unchanged artifact bytes. The origin receipt records the independent
Actions-origin/hash check; it is not a signature or a replacement for verification.

This cohort includes the merged Edge startup authorization fix and Notify initial-settings
load fix. Its all-in-one main source passed 45 native integration tests with zero skips,
including immediate first sign-in and real SMTP delivery. The named milestone's frozen
discovery selects 1,002 eligible all-in-one cases or 1,003 split cases, plus 64 probes per run,
twice fresh for each topology. The documented topology/future-stream/conditional second-group
exceptions remain explicit. No deployed milestone result is claimed by preparing this file.

The initial run can qualify the unchanged Rust SDK 486678f and Protocol b479aeb source pieces
for their first new tags after the actual milestone passes. The Protocol snapshot includes
contract-only audit definitions; it does not represent a served slice11 implementation.
Core/Web/Shell in this initial candidate have old version numbers already tagged on older
commits. Do not move those tags or release their new code under those old versions.

Unique Core0.27, Web0.5 and Shell0.6 sources are being prepared separately. The release order
preserves the existing released-mode requirement for tagged dependencies:

| Stage | Integration and publication boundary |
|---|---|
| SDK/contracts | Pass this exact initial cohort twice fresh on both topologies, then tag/release the tested Rust SDK0.18 and Protocol0.1 source pieces. |
| Core/Edge/Web | Align every SDK consumer to the existing SDK tag, use the prepared Core0.27 source and its fresh exact WASM proof, refresh Web0.5 assets and one-source Shell pins; pass that coherent cohort before publishing these upstream pieces. |
| Identity/Notify/Shell | Align Core and Web dependencies to their actual tags, qualify new native/browser/image sources, and pass the resulting coherent cohort before publishing these consumers. |
| Dev/distribution | Align the all-in-one's remaining service references to existing tags, qualify its exact source/image, then run the final released distribution on both topologies before the milestone release record. |

Each changed Cargo SourceID, source commit or runnable digest needs its own actual evidence;
earlier results certify their original graph. Candidate-mode upstream-tag support permits
testing these intermediate consumers before releasing them. Full Phase2 and the unfinished
runtime slices remain outside this milestone.
