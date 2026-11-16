---
name: verify
description: Run kn-shell's full local check (Biome, tsc, Vitest, entrypoint checks, build, image) until it is green.
---

Run from the repo root, in order, with Node 24 (`.node-version`) and pnpm from `packageManager`.
Fix and re-run until every step passes.

```bash
pnpm install --frozen-lockfile
pnpm exec biome ci .
pnpm run typecheck
pnpm run test              # Vitest with coverage, then docker/entrypoint.test.sh
pnpm run build
GH_TOKEN=$(gh auth token) docker build --secret id=github_token,env=GH_TOKEN -t kn-shell-verify .
```

Then a smoke run of the image: `docker run --rm -p 127.0.0.1:18089:8080 -e
KELTA_AUTH_ISSUER_URI=http://localhost:8080/auth kn-shell-verify`, and check that
`/ui/shell/config.json` answers the config, a missing `/ui/shell/assets/x.js` is 404, and `/`
answers `index.html` with `Cache-Control: no-cache`. CI (kn-dev `.github/workflows/ts-ci.yml`)
runs the same steps plus `pnpm audit` and the route-literal check. The page-level browser
checks live in kn-dev (`acceptance/ui/`).
