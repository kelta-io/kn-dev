# Quick start: one command, with or without the source code

Spec [`ops/dev-quickstart`](../../specs/ops/dev-quickstart.md). The suite clones a repository, runs
`./dev`, and signs in with exactly the address, username and password the command printed. It then
runs it again, stops and starts it, moves its port and resets it. A last case pipes the website's
`scripts/start.sh` to `sh` in an empty folder and signs in the same way. The fast checks of the command
against a fake Docker are [`scripts/test_dev.py`](../../scripts/test_dev.py).

It starts a real stack, so it is no gate suite and needs no fixtures, and every case skips unless
`KN_QUICKSTART=1`. The stack is its own: its own compose project and free ports. The suite deletes it,
data included, at the end, and touches no other stack.

It runs every night as `Quick start` in `nightly.yml`, on `main`'s images. The website's case needs a
version pinned in `distribution.yaml` that has a `dev`, so the job leaves it out until the first pin
after the slice.

```bash
npm ci
npx playwright install chromium
KN_QUICKSTART=1 npm test
```

| Variable | |
|---|---|
| `KN_QUICKSTART` | `1` runs the suite |
| `KN_QUICKSTART_SOURCE` | what to clone (default: this checkout's committed `HEAD`). A commit needs its images published, or an ancestor's with the same compose files |
| `KN_DEV_COMMAND` | a file to use as `./dev`, while the clone has none |
| `KN_START_COMMAND` | a file to use as `scripts/start.sh`. It reads the version pinned on GitHub's `main` |

It needs Docker with Compose v2 on the machine that runs it: the browser opens
`http://localhost:<port>`. CI's own runners use a remote Docker daemon, so the nightly job runs on a
GitHub-hosted runner.

## Inventory rows

None: today's Kelta has no such command.
