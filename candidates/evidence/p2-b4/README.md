# P2 source cohort with the edge refresh wait (p2-b4)

[The manifest](../../implemented-platform-cohort-p2-b4.yaml) is byte-for-byte the verified
candidate from main preparation
[41821481033](https://github.com/kelta-io/kn-dev/actions/runs/41821481033), first attempt, artifact
`verified-candidate-41821481033-1`. Downloaded and checked: the SHA-256 of `candidate.yaml`,
`request.json` and `formula-proof.json` equal the three hashes in `receipt.json`, and the
receipt names workflow source `2ab6658c9119dd9fb439ae8a9c7e89a59ee6c202` on main.

Exact sources: kn-core `629298708a5619702430f1fce7fb16bf26d7bb7f`, kn-edge
`134e3fcf5cd8083810b51125c568d6d86d6a433e`, kn-identity
`6be6cd2a54efd3c414421751d06126c28acff337`, kn-notify
`cb9fb897216eab3384c6aa3db6c2138013fdae61`, kn `d1f9bfeadccda8eda913e2795e704bb616c104d4`,
kn-shell `30bf742cc4bbf7e435693c5e65e1e2e87fada2b4`, kn-sdk-rust
`b4be2b696bc929db8c49cbd84407fce2f49393f7`, kn-sdk-web
`c5828b9e5856ea1d7e18a2ab9923e636ccb35b4e`.

What it adds over the 4970 cohort: the edge waits for a pending tenant policy refresh and answers
`503` `Retry-After` instead of `403` (spec p2/14, kn-edge PR 31), the Identity ABA fix and claim
delivery (kn-identity PR 38), Core's lifecycle facts (PR 99), the 71-component catalog with
Shell invitation actions (kn-shell PR 39), and one SDK (`b4be2b6`) across the graph.

**Deployed validation pending.** Preparation is not an integration verdict. Run the milestone
against this tracked candidate on both topologies, twice from fresh volumes each.
