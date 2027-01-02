# Documentation ownership and publication

## One source for each fact

| Fact | Canonical source | Update scope |
|---|---|---|
| Behavior, security rules, decisions and test map | Individual `specs/<phase>/<slice>.md` | The slice's PR |
| Implementation and operator instructions | Component `docs/`, README or relevant runbook | The owning component |
| Public API and schema | `kn-protocol` plus its existing generators | The contract owner |
| Built catalog entries | Seeded metadata in `kn-core/metadata/system` | The metadata owner |
| Feature parity decisions and row status | `inventory/rows/<id>.yaml` (legacy rows in `inventory/features.yaml`) | The affected feature rows |
| Phase exit and release evidence | `reports/`, `distribution.yaml` | The gate/release owner |
| Project-wide navigation and status | `scripts/project_docs.py` output | Automatically derived from a committed revision |

Root guides and phase READMEs retain stable navigation, architecture, dependencies and historical decisions. Update an individual spec's status when implementing it. Avoid copying that status into a phase index, root roadmap, website text or another component guide. The catalog enumerates new files automatically. A spec status is a declaration and only a committed gate report provides gate evidence. A grouped gate records formal closure in its phase-owned `specs/p<n>/closeout.json` after full parity passes. The catalog requires every group listed in the checked gate to have a committed passing report and the committed parity report.

## Parallel worktrees

1. Branch from a current main and edit the smallest owning document. Add a separate topic file within the component when necessary.
2. Promote a legacy inventory row with `python3 inventory/gen/feature_rows.py <id>` and edit only its own YAML file. Add new rows directly under `inventory/rows/`. Coordinate when two changes depend on the same row or behavioral rule.
3. Run the component's existing doc/contract generator and checks when modifying its source. Commit required generated contracts atomically with their inputs.
4. Preview the project catalog into a worktree-local file or temporary directory. Never add generated project-wide indexes or site snapshots to a feature PR.
5. Merge the individual code and doc changes. Generate the consolidated project catalog from the resulting main commit. This avoids every feature worktree rewriting the same status tables or public site JSON.

CI compares a checked synthetic PR merge commit to its actual first parent when the second parent matches the event PR head. This keeps unrelated main changes out of a documentation PR's affected set, even when the event base lags main. An unverified checkout retains the conservative event comparison.

Markdown embedded by the MCP binary (`kn-mcp/instructions.md`, `kn-mcp/instructions-admin.md`, and the agent resource files under `kn-mcp/docs/agents/`) is a runtime build input. CI selects the MCP and all-in-one Rust images when these files change. The affected-set guard checks that every embedded Markdown resource is admitted by each Rust service Docker context. Include new embedded files with the same change that adds their compile-time reference.

Existing phase README status summaries are historical planning records. Preserve recorded design choices and dependencies. Current status comes from the individual specs and evidence in the generated catalog.

## Website handoff

The website at `kelta.io/kn/` is built by `kelta-io/kelta`, under `kelta-marketing`. Its revision snapshot is `src/data/kn-project.json`. A designated documentation sync takes the JSON from the successful KN main catalog workflow (or runs the exact command below against the selected committed revision), replaces that single generated file in the website repository, then runs the marketing tests and build. The normal marketing delivery workflow deploys the reviewed revision.

Install the repository’s existing pinned Python requirements (`python3 -m pip install --require-hashes -r scripts/requirements-distribution.txt`) in your development environment.

```bash
python3 scripts/project_docs.py --ref origin/main --format json --output /tmp/kn-project.json
```

To use the workflow output, download the `project-docs` artifact for the selected successful main run (`gh run download <run-id> --repo kelta-io/kn-dev --name project-docs --dir /tmp/kn-project-docs`), then copy `kn-project.json` into `kelta-marketing/src/data/kn-project.json` in the website checkout. The sync should be performed from one up-to-date website worktree after the KN changes merge. Do not manually change generated JSON. Keep links pinned to the recorded source commit, retain the pre-1.0 status and preserve distinctions between implemented, planned, and gate-tested work. Avoid publishing raw spec content, fixture values, internal operational notes or credentials. The public catalog uses titles, status labels, counts, public identifiers and paths from the committed source revision.

The KN repository is currently private, so its revision links require repository access. The website snapshot displays the inventory, slice statuses, catalog identifiers, and API and CLI indexes directly. The catalog build does not deploy the website or claim tests passed. Use the marketing repository's normal review and deployment process for a new snapshot.
