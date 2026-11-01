# kn-shell — agent guide

Shared rules for every `kn-*` repo: [`kn-dev/CLAUDE.md`](https://github.com/kelta-io/kn-dev/blob/main/CLAUDE.md).
Read it first. This file adds what is specific to this repo. Spec: kn-dev
`specs/p1/11-catalog-shell.md` (the shell, its serving, boot and sign-in).

**Security paths** (`.github/CODEOWNERS`, rule 10): `src/auth/**` (tokens, sign-in, sign-out,
the issuer client), `src/boot/**` (the boot state machine, the Trusted Types policy),
`index.html`, `docker/entrypoint.sh`, `nginx.conf`, `package.json`, `pnpm-lock.yaml` and
`.github/`. A PR touching one starts with `**Security path (rule 10): needs Craig's review; do
not auto-merge.**`, never gets auto-merge, and is re-checked ~10 minutes after creation.
Everything else auto-merges. Adding or bumping a dependency touches a manifest: its own small PR.

## Map

| Path | Owns |
|---|---|
| `index.html` | The page: one module script, the static stylesheet, the start-up notice. No inline script or style |
| `src/main.tsx` | The entry module: imports `boot/policy.ts` first, then mounts the app |
| `src/boot/` | `trustedTypes.ts` (the `default` policy and its list of known style strings, equal to kn-sdk-web's `harness/trustedTypes.ts`), the boot steps (config, workspace, session, signed-in loads, Ready) |
| `src/auth/` | oauth4webapi sign-in and callback, token storage, refresh (Web Lock, `refreshTokenCookie`), the loop guard, sign-out (POST form), the issuer client |
| `src/static.css` | First paint in the system theme; reveals the start-up notice after 15 s |
| `docker/entrypoint.sh` | Validates `KELTA_AUTH_ISSUER_URI` and `KN_SHELL_CLIENT_ID`, writes `/tmp/kn-shell/config.json`, starts nginx; `docker/entrypoint.test.sh` checks it |
| `nginx.conf` | `/ui/shell/assets/` immutable (missing: 404), `/ui/shell/config.json` and every page `no-cache`, nothing else under `/ui/` |
| `Dockerfile` | The image: build on Node, serve on unprivileged nginx, both pinned by digest |

The edge serves the shell on the Kelta origin (routes `shell.root`, `shell.assets`,
`shell.pages`; upstream `kn-shell` = `KN_SHELL_URL`) and sets the security headers (the
`shell` profile: CSP with Trusted Types). This image sets none of them.

## Idioms

- Nothing hardcoded (rule 1): pages, menus and setup items come from `/api/ui-routes`; pages
  link by route name, never by path (`route-literal-dirs` in CI refuses a `/…` literal passed to
  `navigate()`, `to=` or `href=` in page code).
- Strings are message keys (C15); colors come from tokens. Biome refuses a hex color or raw
  JSX text in `src/**/*.tsx` (tests excepted).
- No `eval`, no `new Function`, no `innerHTML`, no inline script or style element, no request to
  a third-party origin. A new library HTML sink goes on the Trusted Types list here and in
  kn-sdk-web in the same release.
- Tokens: the access and ID tokens in `localStorage` per workspace (spec Q11); the refresh
  token only in the issuer's HttpOnly cookie. Nothing else that is a credential is stored.

## Commands

`/verify` runs everything. Node 24 (`.node-version`), pnpm 10 (`packageManager`).

```bash
pnpm install
pnpm run test            # Vitest (jsdom) with coverage, then docker/entrypoint.test.sh
pnpm run typecheck
pnpm exec biome check --write .
pnpm dev                 # Vite on :5173; API to the dev stack's edge (KN_SHELL_DEV_EDGE)
pnpm run build           # dist/ with .gz files
GH_TOKEN=$(gh auth token) docker build --secret id=github_token,env=GH_TOKEN -t kn-shell .
```
