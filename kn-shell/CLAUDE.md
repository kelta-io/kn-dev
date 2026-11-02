# kn-shell — agent guide

Shared rules for every `kn-*` repo: [`kn-dev/CLAUDE.md`](https://github.com/kelta-io/kn-dev/blob/main/CLAUDE.md).
Read it first. This file adds what is specific to this repo. Spec: kn-dev
`specs/p1/11-catalog-shell.md` (the shell, its serving, boot and sign-in).

**Security paths** (`.github/CODEOWNERS`, rule 10): `src/auth/**` (tokens, sign-in, sign-out,
the issuer client), `src/boot/**` (the boot state machine, the Trusted Types policy),
`src/realtime/**` (the realtime socket, which carries the access token: spec p2/02), `index.html`, `docker/entrypoint.sh`, `nginx.conf`, `package.json`, `pnpm-lock.yaml` and
`.github/`. A PR touching one starts with `**Security path (rule 10): needs Craig's review; do
not auto-merge.**`, never gets auto-merge, and is re-checked ~10 minutes after creation.
Everything else auto-merges. Adding or bumping a dependency touches a manifest: its own small PR.

## Map

| Path | Owns |
|---|---|
| `index.html` | The page: one module script, the static stylesheet, the start-up notice. No inline script or style |
| `src/main.tsx` | The entry module: imports `boot/policy.ts` first, applies the stored theme mode as its first statement, then mounts `App` with `browserDeps()` |
| `src/app/` | `App.tsx` (the `I18nProvider` with every message, `Toaster`, the boot announcer, one view per `BootState`, removes `#kn-start-notice`); `Workspace.tsx` (Ready: `useSignedInSession`, the `@kn/sdk` client on the `ApiSession`, one `QueryClient` per workspace, the `ShellValue`, the data router with basename `/{slug}`); `deps.ts` (the browser's ports); `queryClient.ts` (no retry: the client retries) |
| `src/boot/` | `trustedTypes.ts` (the `default` policy and its list of known style strings, equal to kn-sdk-web's `harness/trustedTypes.ts`); `machine.ts` (`runBoot`, the `BootState` of steps 1–7) and `useBoot.ts`; `config.ts` (`/ui/shell/config.json`, the secure-context check); `tenant.ts` (`parseLocation`, `isSlug`, `shellPaths`: the only fixed shell paths); `workspace.ts` (the anonymous tenant view); `loads.ts` (the signed-in loads, `links.next` followed); `ports.ts` (the API client port boot takes instead of `@kn/sdk`); `chunk.ts` (`lazyWithReload`); `messages.ts` |
| `src/auth/` | oauth4webapi sign-in (`login.ts`, `useLoginPage.ts`) and callback (`callback.ts`), token storage (`storage.ts`, `kelta_auth_tokens:<slug>`), refresh (`refresh.ts`, Web Lock `kelta-auth-token-refresh:<slug>`, `refreshTokenCookie`), the `ApiSession` port (`session.ts`), the loop guard (`loopGuard.ts`), the return-path rule (`returnPath.ts`), sign-out (`logout.ts`, POST form), cross-tab sign-out (`watch.ts`), both started at Ready by `useSignedInSession.ts`, the issuer client (`issuerClient.ts`); every storage key in `keys.ts`; `messages.ts` |
| `src/workspaces/` | Remembered workspaces (`recent.ts`, `kelta_recent_tenants`, no token), the slug check (`slugCheck.ts`, `useWorkspaceGo.ts`: only a found workspace loads) and the parts the chooser and the switcher share (`parts.tsx`). Not a security path: it stores no credential |
| `src/router/` | The route tree from `/api/ui-routes` (`build.tsx`: a route per enabled row under its chrome's layout, permission gate, shell paths first, `*` not-found); `table.ts` (name and params to path: pages never spell one); `targets.ts` and `params.ts` (a row's `target`, `$route` bindings); `registry.ts` (`PAGE_REGISTRY`: component key to lazy chunk); `navigation.ts` (`href`/`navigate` by name); `effects.ts` (title, focus to `h1`, announcement); `ShellRoot.tsx` (blocks provider, record actions, `RouteError`) |
| `src/chrome/` | `AppChrome.tsx` (`chrome: app`: mark, workspace, object navigation, user menu), `SetupChrome.tsx` (`chrome: setup`: Back to app, breadcrumb), `UserMenu.tsx`, `WorkspaceSwitcher.tsx`, `parts.tsx` (skip links, brand, `main`) |
| `src/pages/` | The shell's pages: `Chooser.tsx`, `LoginPage.tsx`, `AppHome.tsx`, `SetupHub.tsx`, `AccessDenied.tsx`, `blocks.tsx` (`kn.record-*` route pages), `status.tsx` (loading, errors, not-found, unknown component) |
| `src/core/` | Core's screens: `ResourceBrowser.tsx`, `CollectionDetail.tsx` (fields table, field add/edit/delete), `FieldDialog.tsx` and `fields.ts` (field types read from `field-types` data: no type key in code), `wizard/` (`_define` in one call), `signInLink.tsx` and `actions.ts` (the users' record action) |
| `src/account/` | `ChangePassword.tsx` (`shell.change-password`, through the issuer client) |
| `src/home/` | `recent.ts`: recent records per workspace, `{collection, id}` only, 404/403 entries dropped |
| `src/setup/` | `shortcuts.ts`: the setup hub's pinned and recent entries, by route name |
| `src/shell/` | `context.tsx` (`ShellValue`, `useShell`, `hasSystemPermission`), `collections.ts` (the shell's collection lists, read by their unique `name` with `@kn/sdk`'s `fetchAllByKey`: each collection once while others are defined or deleted), `permissions.ts` (boot's permissions in `@kn/sdk`'s shape) |
| `src/theme/` | `mode.ts` (`kelta_theme_mode`, `data-theme` on `<html>`), `apply.ts` (a token map through CSSOM; Phase 2's `ui-themes`) |
| `src/i18n/` | `messages.ts`: the shell's English messages and `MESSAGES` (ui, blocks, auth, boot, shell); `messages.test.ts` checks every key the code uses has one |
| `src/testing/` | Test fakes (storage, fetch, ID tokens, navigation) and `shell.tsx` (`renderShell` on the seed routes with a fake API, `renderWithShell`); excluded from coverage |
| `test/fixtures/` | Copies of kn-core's seed `ui-routes` and `ui-setup-categories` rows; `README.md` says how to refresh them |
| `src/static.css` | First paint in the system theme; reveals the start-up notice after 15 s |
| `src/styles.css` | Tailwind, `@kn/ui`'s theme tokens and `@kn/blocks`' sources |
| `docker/entrypoint.sh` | Validates `KELTA_AUTH_ISSUER_URI` and `KN_SHELL_CLIENT_ID`, writes `/tmp/kn-shell/config.json`, starts nginx; `docker/entrypoint.test.sh` checks it |
| `nginx.conf` | `/ui/shell/assets/` immutable (missing: 404), `/ui/shell/config.json` and every page `no-cache`, nothing else under `/ui/` |
| `Dockerfile` | The image: build on Node, serve on unprivileged nginx, both pinned by digest. The build stage lays out `/etc/kn-shell` with its modes (no `COPY --chmod` into a directory the base image lacks); the last step checks, as the runtime user, that every added path is readable, so a bad image fails its build, not its start |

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
