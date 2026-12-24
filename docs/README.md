# Kelta Next documentation

Start with the [project overview](../README.md) and [contributor guide](../CONTRIBUTING.md). Kelta Next is pre-1.0. The source checkout, a pinned distribution and passing gate evidence are separate records of project state.

## Find documentation by task

| Audience | Source |
|---|---|
| Platform overview and architecture decisions | [README](../README.md), [roadmap](../ROADMAP.md), [history](history.md) |
| Platform operators | [Stacks](../.claude/docs/stacks.md), [binary](../.claude/docs/kn-binary.md), [distribution](../.claude/docs/distribution.md), [core runbooks](../kn-core/docs/runbooks/) |
| Tenant administrators and configuration authors | [Configuration repositories](config-repo.md), [core reference](../kn-core/docs/), [CLI commands](../kn-cli/docs/commands.md) |
| Application and module developers | [Protocol](../kn-protocol/README.md), [Rust SDK](../kn-sdk-rust/README.md), [Web SDK](../kn-sdk-web/README.md), [modules](../kn-core/docs/modules.md) |
| UI and native developers | [Shell](../kn-shell/README.md), [shared UI core](../kn-ui-core/CLAUDE.md), [Apple architecture](../kn-apple/.claude/docs/architecture.md) |
| Identity, authorization and isolation | [Identity](../kn-identity/README.md), [authorization](../kn-core/docs/authorization.md), [security reporting](../SECURITY.md) |
| Agent and automation developers | [MCP](../kn-mcp/CLAUDE.md), [CLI agent guide](../kn-cli/docs/agent.md), [flows](../kn-core/docs/flows.md) |
| Testing and release readiness | [Acceptance](../acceptance/README.md), [inventory](../inventory/README.md), [gate reports](../reports/), [distribution](../distribution.yaml) |
| Engineering workflow | [Agent guide](../CLAUDE.md), [CI](../.claude/docs/ci.md), [slice specifications](../specs/README.md), [documentation workflow](documentation-workflow.md) |

## Complete revision catalog

Install the pinned Python requirements from `scripts/requirements-distribution.txt` in your development environment.

The catalog enumerates every feature inventory row, pinned distribution, tracked Markdown document, slice and operations spec, service and package manifest, seeded catalog count, system collection, protocol contract, OpenAPI operation, CLI command and acceptance test file. It includes names for selected seeded metadata catalogs. It records each slice's declared status and committed gate evidence independently. It uses a Git revision so all links resolve to the same source tree.

```bash
python3 scripts/project_docs.py --ref HEAD --output /tmp/kn-project.md
python3 scripts/project_docs.py --ref origin/main --format json --output /tmp/kn-project.json
```

CI generates and uploads both formats. The website consumes the JSON, including the source commit and date. See [documentation workflow](documentation-workflow.md).
