# P1.11 — Catalog v0 + shell: runtime router fed by seeded `ui-routes` (read-only), login pages, setup hub, collection + record pages, resource browser, end-user shell

> **Status:** ✅ Built (2026-11-02): the Phase 1 gate passed (spec p1/12: `gate.yml` workflow run 41391314036, both topologies twice in a row; report `reports/p1-parity.md`, tag `phase-1`) with the shell behind the edge: kn-shell `v0.1.3` on kn-sdk-web `v0.1.1`; the `acceptance/ui/` suite passed (108 cases on all-in-one, 109 on split, setup steps included), and the seven slice-11 rows are green on both topologies. Merged after Craig's review: kelta-io/kn-shell#1 and #2 (scaffold; sign-in, session and boot), kelta-io/kn-sdk-web#1 and #2 (scaffold; the HTTP client). Merged: kelta-io/kn-sdk-web#3 and #4 (catalog v0; tagged `v0.1.0`), kelta-io/kn-protocol#16 and #18, kelta-io/kn-core#22 and #24 (`v0.15.0`, `v0.16.0`), kelta-io/kn-dev#66 and #68 (the TypeScript CI template), kelta-io/kn-acceptance#19, #23 and #24 (the `acceptance/ui/` suite). Merged: kelta-io/kn-shell#3 (the `@kn/*` dependencies) and #4 (the pages), tagged `v0.1.0`; #5 and #6 (`v0.1.1`). Fixes from the gate attempts (spec p1/12 §9 → Gate attempts): kelta-io/kn-shell#7 (`v0.1.2`, the image's version directory), kelta-io/kn-sdk-web#5 (`v0.1.1`, keyset paging), kelta-io/kn-shell#8 and #9 (`v0.1.3`, each collection once in the lists). §9 "As built" lists every deviation and design call. kn-shell auth/boot/entry paths, its manifests and kn-sdk-web's HTTP client are security paths (rule 10): those PRs need Craig's review and never auto-merge (rule 10's Phase 1 exception, under which they auto-merged once green, ended with the gate pass, kn-dev#112). (Spec reviewed 2026-11-01 by an independent reviewer and the main Claude session under Craig's delegation: Q1–Q20 and all 23 findings accepted as amended.)
> **Repos:** kn-shell (new; security paths, Q6); kn-sdk-web (new; its HTTP client is a security
> path, Q6); kn-core (the `ui-routes` and `ui-setup-categories`
> collections and their seed rows, the `field-types` renderer keys); kn-protocol (UI schemas,
> `kn-shell.routes.json`, the generated `@kn/protocol` package); kn-edge (the `kn-shell` upstream,
> the `shell` header profile and its `{issuerOrigin}` placeholder, X1, X15); kn-dev (the
> TypeScript CI template, the dev stack); kn-acceptance (the `acceptance/ui/` suite) · **Extractor
> session:** subagent of kn-dev orchestrator session, 2026-11-01 · **Implementer session:** subagent of
> kn-dev orchestrator session, 2026-11-01 (with its own subagents for kn-core, kn-protocol, kn-sdk-web and kn-shell)
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at that SHA over any doc.

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA. Abbreviations:
`UI/` = `kelta-ui/app/src/`, `UIR/` = `kelta-ui/` (the image and its docs),
`WEB/` = `kelta-web/packages/`, `KAUI/` = the `kn-acceptance` repository's `ui/` reference suite
(read at its `main`), `INV` = `inventory/features.yaml`. "Spec 01" to "spec 10" are the other
Phase 1 specs in this folder; their terms (`TenantTx`, route registry, response-header profile,
issuer base, tenant issuer, `client` exposure, package, provenance, readOnly) are used as defined
there. "Spec 09b" (refresh rotation, end-session) is used as its handoff to slice 11 says, plus
the refresh cookie this review adds to it (X16). (review 2026-11-01) "Finding N" next to
"review 2026-11-01" is item N of this spec's independent review; every item it changed carries
that mark. "Q1"–"Q20" next to it are this spec's open questions as decided.

## 1. Scope

Inventory rows: `shell.routing`, `shell.login-pages`, `shell.setup-hub`, `shell.record-pages`,
`shell.resource-browser`, `shell.end-user-shell`, `sdk.components`. This slice also builds the
UI half of `core.metadata.collections`, `core.metadata.collection-wizard` and
`core.metadata.fields` (spec 07: "the wizard page is slice 11"), and the `/users` pages of
`core.identity-data.users` (X8).

It makes Kelta Next usable in a browser. A user opens `/{slug}`, signs in through kn-identity
(spec 09a), lands on the end-user app, lists, creates, edits and deletes records of any
collection, and an admin defines collections and fields from the setup area. Every route, the
setup hub and the navigation come from tenant metadata (`ui-routes`), read-only in Phase 1.
The pages are compositions of one component catalog (catalog v0, kn-sdk-web) over the generic
JSON:API of spec 08. Gate suites moved: all 35 Phase 1 gate cases (auth login, logout,
unauthorized, real-sign-in, workspaces; collections-crud, collection-wizard, collection-fields;
record-crud, record-list), ported to a Kelta Next suite (§6, Q5), plus the inventory rows' own
suites (setup-home, resource-browser, home, navigation).

### What this slice builds

| Repo | What |
|---|---|
| kn-shell (new, private) | The app: boot, sign-in, tokens, workspaces, the runtime router, chromes (setup, app), the shell pages, the core screens of Phase 1 (Q9), the container image that serves the built assets. |
| kn-sdk-web (new, private, MIT) | Catalog v0: `@kn/ui` (tokens, primitives, layout), `@kn/blocks` (`RecordList`, `RecordDetail`, `RecordForm`, `FieldValue`, `FieldControl`), `@kn/sdk` v0 (the JSON:API client the blocks use). Ladle docs, component tests, visual and axe checks per component. |
| kn-core | The core-package collections `ui-routes` and `ui-setup-categories` (`readOnly: true`, spec 03 Q2), their records files (the seeded routes and categories), their migration; the `renderer` values of the Phase 1 `field-types` records (X6). |
| kn-protocol | `schemas/ui/*.v1.json` (§7), `packages/system-modules/kn-shell.routes.json`, and `packages/protocol`, the generated `@kn/protocol` TypeScript types (the README lists it as "next"). |
| kn-edge | The upstream name `kn-shell` (`KN_SHELL_URL`, optional) and the `shell` profile in the seeded `edge.response-headers` (X1); the `{issuerOrigin}` placeholder (X15); `GET /` moves to the shell (X2, Q2). |
| kn-dev | `.github/workflows/ts-ci.yml` (org TypeScript CI template) and its self-test; `kn-shell` in `compose.yaml`; the `kn-shell` upstream address in the all-in-one wiring; (review 2026-11-01, finding 8) the dev stack's setup step that writes its origins to the SPA client (X4). |
| kn-acceptance | `acceptance/ui/`: the 35 gate cases ported, the rows' suites, the shell's own cases (§6). Drafts in `acceptance-drafts/p1-11/`. |

### Not in this slice

The view runtime, component descriptors and the page builder (catalog v1, Phase 2); route
editing, the Routes & Navigation page and live route updates (Phase 2); menus
(`ui-menus`/`ui-menu-items`, Phase 2); tenant themes (`ui-themes`, Phase 2); translations beyond
English; runtime loading of module UI (import map, `@kn/mfe-vite`, Phase 3/4); realtime; PWA,
service worker and offline; record history, page layouts, list views, favorites (Phase 2).
§4 lists each with its evidence.

### Assumptions

- **A1.** Slice 09b lands before the gate run. Refresh, the refresh cookie (X16) and
  end-session are 09b's; the logout gate case and refresh run only then (§6). Until then a
  session ends when its access token expires (1 h, spec 09a R18) and the user signs in again.
- **A2.** The edge serves the shell exactly as §Serving says, which needs X1, X2 and X15 in
  spec 10.
- **A3.** (review 2026-11-01, findings 1 and 2) A production install runs the issuer on its own
  origin, same-site with the app (spec 09a Topology 2, X17): for example the app on
  `https://app.example.com` and the issuer base `https://auth.example.com`. Dev and all-in-one
  installs may put the issuer base on the app origin (`https://example.com/auth`).

## Terms

| Term | Meaning |
|---|---|
| shell | kn-shell: the single-page app, and the image that serves it. |
| workspace | The UI word for a tenant. `/{slug}` is a workspace URL. |
| route row | A record of the system collection `ui-routes`. |
| route name | A route row's natural key (`core.collections`): what pages and redirects refer to, so a path can change without breaking a link (ROADMAP UI §3). |
| page component | What a route row renders: a key in the shell's component registry (`kn.record-list`, `core.collection-wizard`). |
| chrome | The frame around a page: `app` (end-user header and navigation), `setup` (setup header and breadcrumb), `none`. |
| area | Who a route is for: `setup` or `app` in Phase 1 (`portal`, `public` later). |
| block | A data component of `@kn/blocks`: a catalog component that reads and writes records. |
| catalog v0 | `@kn/ui` and `@kn/blocks` as typed React components with docs and tests, without JSON-Schema descriptors (those are catalog v1, Q16). |
| pre-sign-in | The shell's state before it holds a session for the URL's workspace. |
| session | (review 2026-11-01, finding 2) A workspace's stored access token and ID token, with their expiry and, once 09b issues one, the refresh token's expiry. The refresh token itself is an `HttpOnly` cookie that kn-identity sets and reads; script never sees it (Q11). |
| issuer origin | (review 2026-11-01, finding 1) The origin of the issuer base: its own origin in production, the app origin in dev and all-in-one installs (A3). |
| trip | A top-level navigation to the tenant issuer's authorization endpoint. An automatic trip is one the shell starts by itself (the login page, an expired session); a manual trip is a click on Sign in (Loop guard). |

## Architecture

### Serving: one origin through the edge

The shell is served from the Kelta origin, through the edge, next to the API (ROADMAP UI §5:
module UI is served "from the Kelta origin" under strict CSP `script-src 'self'`).

- **Image.** kn-shell builds one image: the hashed assets plus a small static server (Q7:
  unprivileged nginx, pinned by digest). It holds no secret and calls nothing. (review
  2026-11-01, finding 4) `index.html`, the entrypoint that writes `config.json` and
  `nginx.conf` decide what the browser loads and where it sends credentials, so they are
  security paths (Q6).
- **Layout and caching.**

  | Path | Answer | `Cache-Control` |
  |---|---|---|
  | `/ui/shell/assets/<name>-<hash>.<ext>` | the file; `404` when missing (never `index.html`) | `public, max-age=31536000, immutable` |
  | `/ui/shell/config.json` | the runtime config (below) | `no-cache` |
  | `/` and `/{slug}/…` (`GET`, `HEAD`) | `index.html` | `no-cache` |

  `index.html` loads only `/ui/shell/assets/…` module scripts and stylesheets: no inline script,
  no inline style element, no third-party origin. (review 2026-11-01, finding 18) Precompressed
  `.gz` files are served when the client accepts them (`gzip_static`); no `.br`, because the
  stock `nginxinc/nginx-unprivileged` image loads no Brotli module.
- **Start-up notice.** (review 2026-11-01, finding 12) If the entry module fails to load or run
  (a `503`, a blocked script), nothing else could report it. So `index.html` carries a static
  notice, "Kelta could not start. Reload the page.", hidden by the static stylesheet and revealed
  by a CSS-only animation delay of 15 s; the app removes it on mount. The same stylesheet sets
  the `body` background and text color from `prefers-color-scheme`, so the first paint already
  matches the system theme (Theming → Mode).
- **Edge routes** (data, `kn-protocol/packages/system-modules/kn-shell.routes.json`, spec 10
  Route registry):

  | id | base | tenant | path | methods | target | auth | responseHeaders |
  |---|---|---|---|---|---|---|---|
  | `shell.root` | root | false | `/` | GET, HEAD | `kn-shell` | public | `shell` |
  | `shell.assets` | root | false | `/ui/shell/**` | GET, HEAD | `kn-shell` | public | `shell` |
  | `shell.pages` | root | true | `/**` | GET, HEAD | `kn-shell` | public | `shell` |

  Core's `/{slug}/api/**` has more literal segments than `shell.pages`, so it wins (spec 10
  Matching 5); the issuer base is its own base, so kn-identity's routes never reach the shell.
  `ui` is a tenantless literal (and too short to be a slug, spec 06 R2), so `/ui/shell/…` never
  resolves a tenant. An unknown or suspended slug answers the edge's `404` `TENANT_NOT_FOUND`
  before any route matches (spec 10 Tenant resolution; Q20 covers what a browser sees, and
  the chooser checks a slug before it navigates, Workspaces).
- **Upstream.** The edge maps the name `kn-shell` to `KN_SHELL_URL` in both topologies: the shell
  never runs inside the `kn` process (X1, X13). The dev stack and the gate run the same image
  in both topologies, so the shell behaves the same on both. (review 2026-11-01, finding 18)
  `KN_SHELL_URL` is optional: without it the routes that target `kn-shell` answer the edge's
  `503` `SERVICE_UNAVAILABLE`, so an API-only stack (09a's test stack, the `kn/api` suites)
  runs without the shell.
- **Rollout.** A browser holding an older `index.html` can ask for an asset the new image lacks.
  A failed dynamic import makes the shell reload the page once (a `sessionStorage` guard); a
  second failure shows "A new version is available" with a Reload button (C16).

### Runtime config (`/ui/shell/config.json`)

Deploy-time facts the shell needs before it can call anything (ROADMAP: "runtime config from
`/config.json`"; the path moves under the shell's prefix, C2):

```json
{ "issuerBase": "https://example.com/auth", "clientId": "kelta-platform", "version": "1.4.0" }
```

- Written at container start from `KELTA_AUTH_ISSUER_URI` (the same variable and the same rules as
  kn-identity's and kn-edge's, spec 09a: absolute; `https`, or `http` on a loopback host; no
  userinfo, query, fragment or trailing slash) and `KN_SHELL_CLIENT_ID` (default
  `kelta-platform`, the seeded SPA client, spec 09a Clients). `version` is the image's.
- A missing or invalid value stops the container before the server listens (agent guide rule 6:
  refuse to start), so a listening shell always has a valid config, and the container healthcheck
  (`GET /ui/shell/config.json` on loopback) never reports ready early.
- JSON Schema `kn-protocol/schemas/ui/shell-config.v1.json` (§7). Nothing else goes here: every
  other knob is a tenant or platform setting the shell reads after sign-in.
- (review 2026-11-01, finding 1) kn-shell's and kn-edge's `KELTA_AUTH_ISSUER_URI` are the same
  value: the edge fills the CSP's `{issuerOrigin}` from its own copy (Security headers), and a
  mismatch shows as the CSP-blocked message below, never as a silent failure.

### Security headers and CSP (`shell` profile)

The edge sets the `shell` profile of `edge.response-headers` (spec 10 Security headers) on every
shell response. It has no `Cache-Control` or `Pragma`, so the shell's own caching passes through.

| Header | `shell` |
|---|---|
| `Content-Security-Policy` | (review 2026-11-01, findings 1 and 7) `default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self' {issuerOrigin}; form-action 'self' {issuerOrigin}; frame-ancestors 'none'; base-uri 'none'; object-src 'none'; require-trusted-types-for 'script'; trusted-types default` |
| `X-Content-Type-Options` | `nosniff` |
| `X-Frame-Options` | `DENY` |
| `Strict-Transport-Security` | `max-age=31536000; includeSubDomains` |
| `Referrer-Policy` | (review 2026-11-01, finding 7) `no-referrer` |
| `Cross-Origin-Opener-Policy` | (review 2026-11-01, finding 7) `same-origin` |
| `Permissions-Policy` | `camera=(), microphone=(), geolocation=()` |

- `script-src 'self'` with no `'unsafe-inline'` and no `'unsafe-eval'`. No component generates
  code at run time: no `eval`, no `new Function`, zod in `jitless` mode, JSON Schema validators
  precompiled (Q14).
- `style-src 'unsafe-inline'` because Radix primitives and the toast library insert style
  elements at run time, and a static `index.html` cannot carry a per-response nonce. Style
  injection is a far smaller risk than script injection (Q14).
- (review 2026-11-01, finding 7) **Trusted Types are enforced in Phase 1**
  (`require-trusted-types-for 'script'`). The shell registers one policy, `default`, at the top
  of the entry module. Its `createHTML` passes exactly the static style strings the chosen
  libraries assign through an HTML sink (Radix Select's and ScrollArea's `<style>` through
  `dangerouslySetInnerHTML`), listed as constants in `src/boot/trustedTypes.ts`, and throws on
  any other value; `createScript` and `createScriptURL` always throw. `trusted-types default`
  lets no other policy be created. Style elements that libraries create with
  `document.createElement` (react-remove-scroll, sonner) need no policy. A library upgrade that
  adds an HTML sink fails before it ships: Ladle serves every story under the `shell` CSP
  (`{issuerOrigin}` as `'self'`) and a violation fails the story's check (Catalog v0), and the
  CSP case of `shell/security.spec.ts` opens the overlays the core pages use.
- (review 2026-11-01, finding 1) **`connect-src 'self' {issuerOrigin}`.** Production runs the
  issuer on its own origin (spec 09a Topology 2, A3). The edge replaces `{issuerOrigin}` with
  the origin of its `KELTA_AUTH_ISSUER_URI` (spec 10 Security headers, X15), which is the app
  origin in a same-origin install. The shell's boot reports a blocked discovery call as "the
  sign-in service is blocked by the content security policy", never as a generic failure.
- (spec 09b alignment, 2026-11-01) **`form-action 'self' {issuerOrigin}`.** Sign-out is a
  `POST` form to the issuer's end-session endpoint (spec 09b finding 17), and the shell's only
  form that leaves its origin. End-session's redirect goes back to the app origin (`'self'`),
  which Chromium also checks against `form-action`.
- (review 2026-11-01, finding 7) `Referrer-Policy: no-referrer`: the callback URL carries
  `code` and `state`, and a request made from the callback page must not send it as `Referer`.
  The callback also exchanges the code and replaces the URL before any boot load (Sign-in).
- (review 2026-11-01, finding 7) `Cross-Origin-Opener-Policy: same-origin`: the shell opens no
  popups, and a page it opens cannot reach back into it.
- Phase 4 adds the import map's hash to `script-src` when module UI loads (ROADMAP UI §5).
- (Amended 2026-11-13 by spec [p4/14](../p4/14-isolated-module-ui.md) C8.) The CSP gains `frame-src {isolatedUiOrigin}`: the
  origin of `edge.isolated-ui.origin`, or `'none'` when it is unset. Only an isolated module's
  frame loads from there; `script-src` and `connect-src` never name it.

(review 2026-11-01, finding 1; replaces "Same origin means no CORS")
**CORS.** A same-origin install needs no CORS entry. An install with a separate issuer origin
needs the app origin in `identity.cors.allowed-origins`: discovery, token, revocation,
userinfo, password change and the claim-link mint answer CORS for it (X3, X20). The token and
revocation endpoints answer CORS with credentials for those origins only, because the refresh
cookie rides on them (X16). `edge.cors.allowed-origin-patterns` stays `[]`: API calls are
same-origin. API calls carry the bearer token in a header and no cookie, so they need no CSRF
token. The refresh cookie is `SameSite=Strict`, scoped to the tenant issuer's `/oauth2/` path,
and the token endpoint checks `Origin` (X16), so a cross-site page cannot spend it.

### Boot: two phases, and no 401 loop

Boot is a small state machine in `src/boot/`. The agent guide's pitfall ("an authenticated API
call during UI bootstrap → a 401 there loops login on every tenant") is impossible by
construction: before a session exists the shell's HTTP client has no token to send, and the
only calls it may make are listed here. (review 2026-11-01, finding 9) Before a session exists
the HTTP client also has no `401` handler: a `401` there shows `bootstrap-error`, never
sign-in.

1. **Config.** Load `/ui/shell/config.json`. Failure: the bootstrap error page (Retry).
2. **Secure context.** PKCE needs `crypto.subtle`. Without it (plain `http` on a non-loopback
   host): "This page needs HTTPS" (`bootstrap-error`), never a silent failure.
3. **Where.** No slug in the path (`/`): the workspace chooser, no API call. Slug paths `login`
   and `auth/callback` are the shell's own pages (Shell-owned paths).
4. **Workspace.** `GET /{slug}/api/tenants`, without `Authorization` (the anonymous tenant view,
   an `optional` route, spec 06 R8, spec 10 X11): the workspace name for the header and the
   title. (review 2026-11-01, finding 10) `404` `TENANT_NOT_FOUND`: "Workspace not available"
   (`workspace-unavailable`) with a link to `/`; no retry, no sign-in, and a stored session is
   kept. `503` or a network failure: the bootstrap error page with Retry, never sign-in.
5. **Session.** Read `kelta_auth_tokens:<slug>`. A stored session whose `iss` is not
   `{issuerBase}/{slug}` is discarded (C21). No session: remember the requested path and go to
   `/{slug}/login`. An expired access token with a `refreshExpiresAt` in the future: refresh
   (Sign-in, R11). (review 2026-11-01, finding 10) `401` or `400` `invalid_grant` ends the
   session and goes to the login page (an automatic trip, through the loop guard). Any other
   failure during boot shows `bootstrap-error` with Retry, and the session is kept.
6. **Signed-in loads**, in parallel, each with the request timeout:
   `GET /api/me/identity`, `GET /api/me/permissions`, `GET /api/me/settings` (spec 06, spec 04),
   `GET /api/ui-routes` and `GET /api/ui-setup-categories` (every page, `links.next` followed
   under the HTTP client's link rule).
   - `401`: try one refresh (when `refreshExpiresAt` is in the future); else clear this
     workspace's session and go to the login page, an automatic trip through the loop guard.
   - (review 2026-11-01, finding 10) `403` on any boot load (no `API_ACCESS`, for example): the
     access-denied page with "Logged in as" from the ID token's `email` claim, and Sign out. It
     never starts sign-in.
   - (review 2026-11-01, finding 10) `404` `TENANT_NOT_FOUND` (the tenant was suspended after
     step 4): "Workspace not available", as in step 4.
   - `503`, a timeout or a network failure: the bootstrap error page with Retry, after the
     HTTP client's automatic retries; the session is kept.
7. **Ready** only when every load of step 6 succeeded: no partial shell, no "ready" while a load
   is pending (agent guide pitfall "ready signals that lie"). Then the router is built (Router).

(review 2026-11-01, finding 10) **Retries.** Boot loads, like every read, retry `503`, timeouts
and network failures at most 3 times with exponential backoff, waiting `Retry-After` when sent,
capped at 10 s (HTTP client). After that the page shows Retry only.

(review 2026-11-01, finding 9; replaces the draft's guard, which Ready cleared, so a `401` after
Ready looped) **Loop guard.**
- Each automatic trip appends a timestamp to `sessionStorage`
  `kelta_auth_login_attempts:<slug>` (a JSON array).
- An automatic trip is refused when this tab already made two automatic trips for the workspace
  in the last 5 minutes. Ready never clears the list; entries older than 5 minutes age out.
- A refused trip stops on the login page with "Your session could not be started"
  (`error-message`) and the Sign in button. A click on Sign in is a manual trip: it is always
  allowed and records nothing.
- A tab whose session another tab removed (sign-out elsewhere, Sign-out) never starts an
  automatic trip: it shows the signed-out login page.
- So a person may always retry, and a loop cannot run: whatever answers `401` (a boot load, a
  record list after Ready, the app navigation's `GET /api/collections`), the tab makes at most
  two automatic trips in 5 minutes. A session that expires after a normal working period still
  gets its trip. The reference's loop (KAUI `real-sign-in.spec.ts` header, #1388, a `/login` ⇄
  `/api/modules` loop on every tenant) had exactly this shape: every sign-in succeeded and a
  later call answered `401`.

### Sign-in, tokens, refresh, sign-out

(review 2026-11-01, finding 5) The OIDC protocol work is `oauth4webapi` (Q13, dependency-free):
discovery, the authorization URL, callback validation (`state`, the `iss` parameter, the ID
token's claims, `nonce`), the code exchange, refresh and the end-session URL. `src/auth/` keeps
only what is the shell's own: storage, the transaction, the Web Lock, the loop guard and the
issuer client. On a loopback `http` issuer (dev, the gate) the shell passes the library's
insecure-request option; on any other host it never does.

- **Sign-in** (R6–R9). `/{slug}/login` reads discovery from `{issuerBase}/{slug}` and sends the
  browser to its `authorization_endpoint` with `response_type=code`, `client_id`, `redirect_uri`
  `{origin}/{slug}/auth/callback`, `scope=openid profile email`, `state` and `nonce` (32 random
  bytes each, base64url), `code_challenge` (S256 of a 64-character verifier) and, after a
  sign-out in this tab, `prompt=login`. (review 2026-11-01, finding 5) The transaction
  `{slug, issuer, state, nonce, verifier, returnTo}` lives in `sessionStorage`
  `kelta_auth_transaction:<slug>` (per tab). (review 2026-11-01, finding 10) A discovery failure
  (or a CSP block) shows `bootstrap-error` with Retry and records no trip.
- **Return path.** (review 2026-11-01, finding 5) The path to return to is resolved with
  `new URL(path, origin)`. It is kept only when it is same-origin, its path starts with
  `/{slug}/`, and it is not `/{slug}/login` or `/{slug}/auth/callback`; anything else becomes the
  app home. The login page reads no return path from its own URL: only the boot step that sent
  the browser there sets it.
- **Callback** (`/{slug}/auth/callback`).
  - (review 2026-11-01, finding 5) A callback whose slug differs from the transaction's `slug`
    is refused, and so is a missing transaction.
  - Checks `state`, and (review 2026-11-01, finding 5) the `iss` response parameter (RFC 9207;
    spec 09a advertises `authorization_response_iss_parameter_supported: true`): it must equal
    `{issuerBase}/{slug}`.
  - Exchanges the code once (`kelta_auth_callback_processed` holds the `state` it used, so a
    reload or a double render never exchanges twice).
  - Checks the ID token's `iss` (`{issuerBase}/{slug}`), `aud` (contains `clientId`), `nonce`
    and `exp`. The ID token comes straight from the token endpoint over TLS, so its signature is
    not re-checked (OIDC Core §3.1.3.7, item 6).
  - Stores the session, clears the transaction and `kelta_auth_just_logged_out:<slug>`, and
    (review 2026-11-01, finding 7) replaces the URL with the return path before any boot load,
    so no request is ever made from a URL holding `code`.
  - Any failure, an `error` parameter from the provider included, goes to
    `/{slug}/login?error=<code>` and never back to the provider by itself. (review 2026-11-01,
    finding 5) The login page maps `error` to a fixed message per OAuth error code
    (`access_denied`, `login_required`, `invalid_request`, `server_error`,
    `temporarily_unavailable`, and the shell's own `state_mismatch`, `iss_mismatch`,
    `exchange_failed`); an unknown code shows the generic message. `error_description` is never
    shown.
- **Session storage** (R10). `localStorage` `kelta_auth_tokens:<slug>`: (review 2026-11-01,
  finding 2) `{accessToken, idToken, expiresAt, refreshExpiresAt?, issuer}` (`expiresAt` and
  `refreshExpiresAt` in epoch ms). No refresh token: it is an `HttpOnly` cookie (Refresh). One
  key per workspace, so workspaces never share tokens and a new tab of the same workspace is
  signed in. Another tab's write reaches this tab through the `storage` event. The format is
  internal to the shell. Tests write it in exactly three places: to plant a remembered
  workspace (KAUI workspaces), to plant a stale or foreign session
  (`acceptance/ui/auth/bootstrap.spec.ts`), and (review 2026-11-01, finding 14) to move their own
  session's `expiresAt` close (`acceptance/ui/auth/refresh.spec.ts`).
  An access token in script reach lives at most 1 h; Q11 says why the refresh token does not.
- **Refresh** (09b; R11). (review 2026-11-01, finding 2) The SPA client is a
  `refreshTokenCookie` client (spec 09b, X16): kn-identity sets the refresh token as the cookie
  `__Secure-kn_rt` (`HttpOnly`, `Secure`, `SameSite=Strict`,
  `Path=<tenant issuer path>/oauth2/`; `kn_rt` without `Secure` on an `http` loopback issuer,
  as in dev and the gate) on code redemption and on every refresh, leaves `refresh_token` out
  of the body, and sends `refresh_expires_in`, which the shell stores as `refreshExpiresAt`. The code exchange and the refresh call the token endpoint with
  `credentials: 'include'` (the library's custom fetch) and no `refresh_token` parameter.
  - When `refreshExpiresAt` is in the future, the shell refreshes 30 s before `expiresAt` under
    the Web Lock `kelta-auth-token-refresh:<slug>`. Inside the lock it re-reads the stored
    session: if another tab already stored a later `expiresAt`, it adopts that session and
    sends nothing. Only then does it call the token endpoint.
  - `401` and `400` `invalid_grant` end the session; any other failure keeps it and retries
    with backoff (spec 09b R4).
  - (review 2026-11-01, finding 16) A request that answers `401` is retried once after a
    successful refresh: a `401` is decided before any effect, at the edge or at core's step 4
    (spec 08 request contract), so the retry cannot repeat a write.
  - Every refresh stores the new `id_token` too, so sign-out always sends a current
    `id_token_hint` (spec 09b handoff).
  - Without refresh (09a only), an expired session goes to sign-in through the loop guard.
- **Sign-out** (R12). (review 2026-11-01, finding 6) Removes `kelta_auth_tokens:<slug>`,
  `kelta:recent-records:<slug>` and this tab's `sessionStorage` keys for the workspace (the
  transaction, the loop guard's list), then sets `sessionStorage`
  `kelta_auth_just_logged_out:<slug>`; a successful sign-in clears it. As of p8/27 R6–R9, recents
  live in the member's `ui.recent` setting and neither their browser key nor its sign-out removal
  exists. The member's setting survives sign-out. It then submits a `POST`
  form to discovery's `end_session_endpoint` with `id_token_hint`, `client_id`,
  `post_logout_redirect_uri` `{origin}/{slug}/login?logged_out=true` and `state`. (spec 09b
  alignment, 2026-11-01) A `POST`, never a `GET`, so the ID token never sits in a URL, a history
  entry or an access log (spec 09b finding 17); the form is built with DOM methods, never an HTML
  string. End-session ends the provider session, revokes its grants and clears the refresh
  cookie (spec 09b, X16). Discovery without an end-session endpoint (before 09b): straight to
  that URI. The login page then shows the button instead of starting sign-in.
- **Sign-out in another tab.** (review 2026-11-01, finding 6) A tab of the same workspace sees
  `kelta_auth_tokens:<slug>` removed (the `storage` event). It drops its in-memory session and
  its query cache and shows the signed-out login page, with no automatic trip.
- **HTTP client** (`@kn/sdk` v0, used by the shell and every block). Base `/{slug}`; `Accept:
  application/vnd.api+json`; `Authorization: Bearer` only when a session exists; an
  `AbortSignal` timeout on every call (`ui.http.timeout-ms`, default 30 000 before settings are
  loaded, X18); `ETag` read, `If-Match` sent on writes; the error envelope parsed into one typed
  error (§Errors).
  - (review 2026-11-01, finding 3) **Where the token goes.** The client accepts only paths that
    start with `/api/`, adds the `/{slug}` prefix itself, and sends `Authorization` only to
    `{origin}/{slug}/api/…`. A `links` value (`links.next`, `links.self`) is reduced to its path
    and query after a check that it is same-origin and starts with `/{slug}/api/` or `/api/`;
    any other value is a defect error and is never fetched. An absolute URL, another slug or a
    path outside `/api/` is refused before `fetch`.
    (Amended 2026-11-13 by spec [p4/14](../p4/14-isolated-module-ui.md) C15.) One more call, `moduleRoute`, accepts only
    `/{slug}/modules/<moduleId>` and `/{slug}/modules/<moduleId>/…` paths and sends
    `Authorization` only there: the isolated module bridge's route calls. It has no `401`
    handling: it never refreshes after an answer, resends or ends the session (a module's `401`
    must not sign the person out); it refreshes before sending only a token already past `exp`.
  - (review 2026-11-01, finding 3) **Issuer calls** (discovery, token, revocation, end-session
    URL, password change, the claim-link mint) use a separate client in `src/auth/`, with the
    same timeout. It sends `Authorization` only to two issuer paths, `{issuerBase}/{slug}/auth/
    password/change` and `{issuerBase}/{slug}/claim-links`, and `credentials: 'include'` only to
    the token and revocation endpoints.
  - (review 2026-11-01, finding 10) **Retries.** Reads (boot loads and TanStack Query queries)
    retry `503`, timeouts and network failures at most 3 times with exponential backoff,
    waiting `Retry-After` when sent, capped at 10 s; after that the page shows Retry. A `4xx` is
    never retried. Writes are never retried, except the `401`-refresh case.

### Workspaces

- **Remembered workspaces** (R14). `localStorage` `kelta_recent_tenants`: at most 8 workspaces
  `{slug, name, users: [{email, name}], lastUsedAt}` with at most 5 users each, never a token.
  Updated after each sign-in. No slug is special (C11). (review 2026-11-01, finding 6) It keeps
  emails after sign-out by design (R14: the chooser shows who used the workspace), and Forget
  removes the workspace with its users.
- **User menu** (R14, R15). `user-menu-button` opens it. `switch-workspace-trigger` lists the
  other remembered workspaces as `switch-workspace-<slug>` with the workspace name and, when that
  workspace has a live session ((review 2026-11-01, finding 2) a `refreshExpiresAt` in the
  future or an unexpired access token), an element labelled "Signed in"; never the current
  workspace. Choosing one loads `/{slug}/app` (a full page load: another tenant's shell), after
  the slug check below. `all-workspaces-menu-item` loads `/`. The menu also holds
  "Change password" (`change-password-menu-item`, when `core.account.password` is seeded, X14),
  the theme choice, "Setup" (`switch-to-setup`, with `VIEW_SETUP`) or "Back to app"
  (`back-to-app-menu`) and Sign out (`logout-button`).
- **Workspace chooser** (`/`, R16, Q2). The remembered workspaces (`recent-tenant-<slug>`, a
  "Signed in" mark, Forget) and a slug field ("Go to workspace"). It makes no API call until the
  user picks a workspace.
- **Slug check.** (review 2026-11-01, finding 11) Before it navigates to another workspace, the
  chooser and the switcher check the slug against spec 06's pattern, then call
  `GET /{slug}/api/tenants` anonymously. A `404` shows "Workspace not found" inline
  (`workspace-not-found`) with Forget, and the page stays; a `503` or a network failure shows
  "Try again" inline. Only a `200` navigates.

### Router

- **Source.** The enabled route rows of the tenant (`GET /api/ui-routes`, read in boot step 6),
  ordered by `sortOrder`, then `name`. Generic CRUD in Phase 1; `GET /api/ui/manifest` replaces
  it in Phase 2 (Q8).
- **Build.** A React Router 7 data router with `basename` `/{slug}`. Each row becomes a route
  `{id: name, path, lazy}` under the layout route of its `chrome`. Static segments rank above
  `:param` segments (React Router's ranking), so `collections/new` wins over `collections/:id`.
  The shell's own paths (`login`, `auth/callback`) come first; a final `*` renders the
  not-found page (`not-found-page`, R3). The bootstrap error page is `bootstrap-error`.
- **Targets** (`target`, JSON Schema `ui-route-target.v1`):

  | `kind` | `ref` | Renders |
  |---|---|---|
  | `component` | a page-component key | the component with `params` as props; an unknown key renders a visible placeholder (`unknown-component`, the key and the route name), never a blank page (ROADMAP UI §2) |
  | `redirect` | a route name | `Navigate replace` to that route's path, carrying path parameters of the same name; an unknown name renders the placeholder |

  Phase 2 adds `view` and `external`. A `params` value `{"$route": "<name>"}` binds a path
  parameter of the matched route, at any depth of `params`; every other value is passed as is.
- **Permission** (C6). (review 2026-11-01, finding 17) A row's `permissions` is an any-of list:
  a row with a non-empty list renders the access-denied page in place unless
  `systemPermissions[p]` is `true` for at least one `p` of it (spec 06 R27). Boot loaded the
  permissions before the router existed, so there is no "loading" state to fail open on. The
  server still enforces every call.
- **Links.** Pages navigate by route name (`useRoute(name, params)`), never by a path literal. A
  CI check refuses a string starting with `/` passed to `navigate`, `Link` or `href` in page
  code.
- **Titles and focus.** On every navigation the shell sets `document.title` to
  `<route title> · <workspace name>`, moves focus to the page's `h1`, and announces the title in
  a polite live region.
- **Phase 1 is static per boot.** The rows are read-only (spec 03 Q2), so there is no live update.
  Phase 2 rebuilds the tree in place on `kn.config.ui-routes.changed.<tenantId>`
  (`patchRoutesOnNavigation`, ROADMAP UI §3).

### `ui-routes` and `ui-setup-categories`

Two collections of core's package, `readOnly: true` in Phase 1 (spec 03 Q2), `kind` `config`,
tenant tables `ui_route` and `ui_setup_category`, `readPermission` absent (every signed-in page
reads them), `writePermission` `CUSTOMIZE_APPLICATION`, `MODIFY_ALL_DATA` (spec 08 Q9). Their
records files seed every tenant with `core` provenance (spec 03 package install). Generic CRUD,
history and the `ConfigChanged` broadcast come from spec 03; a write answers `403`
`READ_ONLY_COLLECTION` until Phase 2's Routes & Navigation slice lifts `readOnly`.

`ui-routes` fields:

| Field | Type | Rule |
|---|---|---|
| `name` | STRING ≤ 100, required, unique; natural key | `^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$`; the first segment names the package (`core.`, `<module id>.`) |
| `path` | STRING ≤ 200, required | relative to `/{slug}`: `/`, or `/` + segments, each a literal `[a-z0-9][a-z0-9._-]*` or a parameter `:[a-z][a-zA-Z0-9]*`; no trailing slash, no `*`. The first segment is not `api`, `auth`, `login`, `ui` or `ws` (reserved: the edge and the shell use them under the slug) |
| `area` | STRING, enum `setup`, `app` | Phase 2 adds `portal`, `public` |
| `chrome` | STRING, enum `setup`, `app`, `none` | |
| `target` | JSON, required | `ui-route-target.v1` |
| `title` | STRING ≤ 100 | plain text in Phase 1; translatable with spec 03 contract item 9 (Phase 2) |
| `description` | STRING ≤ 500 | shown on the setup hub |
| `icon` | STRING ≤ 50 | a name of the catalog's icon set; unknown names render the default icon |
| `permissions` | JSON | (review 2026-11-01, finding 17; was `permission`) an array of at most 10 system permission names (spec 06), any of which opens the route; `[]` or absent means none |
| `setupCategory` | STRING ≤ 100 | a `ui-setup-categories` name: the route is a setup hub entry |
| `enabled` | BOOLEAN, default `true` | a disabled row is not routed |
| `sortOrder` | INTEGER, default `0` | order on the hub and in collisions |

`ui-setup-categories` fields: `name` (STRING ≤ 100, natural key, `^[a-zA-Z][a-zA-Z0-9]*$`),
`displayName` (STRING ≤ 100, required), `description` (STRING ≤ 500), `icon` (STRING ≤ 50),
`group` (STRING ≤ 50, required: the hub's filter tabs), `sortOrder` (INTEGER).

Provenance is spec 03's `package_resource`, so ROADMAP's `source` field is not a column; Phase 2
adds `profiles` and `overrides` with route editing. Package checks (kn-core, §6; (review
2026-11-01, finding 23) one named test each):
- every row passes the schema;
- names are unique;
- paths follow the grammar, and no two enabled rows share a pattern;
- redirect targets and `setupCategory` values exist;
- every name in `permissions` is a known system permission;
- (review 2026-11-01, finding 17) every `area: setup` row has a non-empty `permissions`;
- every `setup` route without a parameter is a hub entry except the listed ones (`core.setup`,
  `core.collections.new`, `core.users.new`), so the reference's "8 setup routes have no hub
  entry" finding (`INV` `shell.setup-hub`) cannot recur unnoticed.

Seeded routes (`core` package, Phase 1):

| name | path | area / chrome | target | permissions (any of) | hub |
|---|---|---|---|---|---|
| `core.root` | `/` | app / none | redirect `core.app.home` (p8/35 R2: the shell opens the manifest's `home` first) | — | — |
| `core.app` | `/app` | app / none | redirect `core.app.home` | — | — |
| `core.app.home` | `/app/home` | app / app | `shell.app-home` | — | — |
| `core.app.records` | `/app/o/:collection` | app / app | `kn.record-list` | — | — |
| `core.app.record-new` | `/app/o/:collection/new` | app / app | `kn.record-form` | — | — |
| `core.app.record` | `/app/o/:collection/:id` | app / app | `kn.record-detail` | — | — |
| `core.app.record-edit` | `/app/o/:collection/:id/edit` | app / app | `kn.record-form` | — | — |
| `core.unauthorized` | `/unauthorized` | app / none | `shell.access-denied` | — | — |
| `core.account.password` | `/account/password` | app / app | `shell.change-password` | — | — |
| `core.setup` | `/setup` | setup / setup | `shell.setup-hub` (stats: collections, users) | `VIEW_SETUP` | — |
| `core.collections` | `/collections` | setup / setup | `kn.record-list` over `collections` (Collections list) | `CUSTOMIZE_APPLICATION` | `dataModel` |
| `core.collections.new` | `/collections/new` | setup / setup | `core.collection-wizard` | `CUSTOMIZE_APPLICATION` | — |
| `core.collections.detail` | `/collections/:id` | setup / setup | `core.collection-detail` | `CUSTOMIZE_APPLICATION` | — |
| `core.collections.edit` | `/collections/:id/edit` | setup / setup | `kn.record-form` over `collections`, (review 2026-11-01, finding 20) `fieldControls.displayFieldId` = `{"filter": {"collectionId": {"$route": "id"}}}` | `CUSTOMIZE_APPLICATION` | — |
| `core.resources` | `/resources` | setup / setup | `core.resource-browser` | (review 2026-11-01, finding 17) `VIEW_SETUP` | `dataModel` |
| `core.resources.records` | `/resources/:collection` | setup / setup | `kn.record-list` | `VIEW_SETUP` | — |
| `core.resources.record-new` | `/resources/:collection/new` | setup / setup | `kn.record-form` | `VIEW_SETUP` | — |
| `core.resources.record` | `/resources/:collection/:id` | setup / setup | `kn.record-detail` | `VIEW_SETUP` | — |
| `core.resources.record-edit` | `/resources/:collection/:id/edit` | setup / setup | `kn.record-form` | `VIEW_SETUP` | — |
| `core.users` | `/users` | setup / setup | `kn.record-list` over `users` | (review 2026-11-01, finding 17) `MANAGE_USERS`, `VIEW_ALL_DATA`, `MODIFY_ALL_DATA` | `administration` |
| `core.users.new` | `/users/new` | setup / setup | (review 2026-11-01, finding 19) `kn.record-form` over `users` | `MANAGE_USERS`, `MODIFY_ALL_DATA` | — |
| `core.users.detail` | `/users/:id` | setup / setup | `kn.record-detail` over `users`, actions `["core.users.sign-in-link"]` (finding 19) | `MANAGE_USERS`, `VIEW_ALL_DATA`, `MODIFY_ALL_DATA` | — |

`core.account.password` is seeded only if Craig accepts spec 09b P2 (X14). The other paths and
permissions are today's (`UI/App.tsx:724-738`, `:757-787`, `:870-902`, `:1473`,
`:1489-1533`), with two changes (review 2026-11-01, finding 17): the `resources` routes need
`VIEW_SETUP` like the rest of the setup area (today they need none; the data API still decides
each call), and the `users` pages open for whoever may read users under spec 06 C19
(`MANAGE_USERS`, `VIEW_ALL_DATA` or `MODIFY_ALL_DATA`), where today's `/users` needs no
permission. `core.users.new` opens for the two permissions spec 06 lets create users
(`MANAGE_USERS`, `MODIFY_ALL_DATA`).
Seeded categories: `dataModel` ("Data model", group `core`) and `administration`
("Administration", group `core`), today's grouping (`UI/pages/SetupHomePage/SetupHomePage.tsx:471-483`);
later slices add theirs with their routes. With one group in Phase 1 the hub shows no filter
tabs (tabs appear from two groups on), and the ported "filter tab" case skips until a later
slice seeds a second group.

### Shell-owned paths

| Path | Page | Why it is not a route row |
|---|---|---|
| `/` | workspace chooser | no tenant, so no tenant metadata (Q2) |
| `/{slug}/login` | login page | pre-sign-in: route rows need a session |
| `/{slug}/auth/callback` | callback | fixed by the SPA client's redirect rule (spec 09a `origin-tenant-callback`) |

Everything else under `/{slug}` is a route row.

### Page components (Phase 1 registry)

| Key | Package | Job |
|---|---|---|
| `kn.record-list` | `@kn/blocks` `RecordList` | List a collection: columns, search, filters, sort, pagination, row actions |
| `kn.record-detail` | `@kn/blocks` `RecordDetail` | One record: every visible field, inline edit, Edit, More actions (Delete) |
| `kn.record-form` | `@kn/blocks` `RecordForm` | Create or edit a record |
| `shell.setup-hub` | kn-shell | The setup hub, generated from route rows |
| `shell.app-home` | kn-shell | End-user home |
| `shell.access-denied` | kn-shell | The access-denied page |
| `shell.change-password` | kn-shell | Change one's own password (X14): current, new and confirm fields; `POST {issuer}/auth/password/change` with the bearer token (spec 09b C15); `204` shows "Password changed" and keeps the session; JSON:API errors map to the fields as in §Errors |
| `core.collection-wizard` | kn-shell `src/core/` (Q9) | Define a collection in one `_define` call |
| `core.collection-detail` | kn-shell `src/core/` | A collection, its fields, the field editor |
| `core.resource-browser` | kn-shell `src/core/` | Every collection as cards, with search |
| `core.users.sign-in-link` | kn-shell `src/core/` | (review 2026-11-01, finding 19) A record action, not a page: "Create sign-in link" on a user (below) |

The record blocks take `collection` (a name or `{"$route": "collection"}`) and `routes` (the
names of the sibling list, detail, new and edit routes, filled with the `collection` and `id`
parameters). (review 2026-11-01, findings 19 and 20) `RecordDetail` also takes `actions`
(registry keys of record actions, shown in its "More actions" menu), and `RecordForm` takes
`fieldControls` (per field, options for its control; Phase 1: `filter` for a reference control,
whose values may bind route parameters). The collections list, the `users` pages and the
end-user and resource-browser record pages are the same three blocks with different `params`:
core's own setup pages dogfood the catalog (ROADMAP UI §5).

**Record list** (`RecordList`; R20, R17).
- Columns: `params.columns` (field names), else the display field, then up to seven other
  fields in definition order, without the audit fields. Headers are buttons that sort on the
  server (`sort=<f>` / `sort=-<f>`), with `aria-sort` on the `th` (`header-<field>`).
- Search (`search-input`): `filter[<display field>][icontains]` when the display field is a
  text type (spec 08 R14a). Debounced 300 ms. (review 2026-11-01, finding 20) Without a display
  field, search matches `filter[id][eq]` (a pasted id); with a display field of another type it
  is hidden.
- Filters: `params.filters`, each `{field, control: text|select|toggle, op, options?}`; only
  operators the field type accepts (spec 08 R14a). Filters AND (spec 08 R13). (review
  2026-11-01, finding 15) A filter's test id is `filter-<field>`. A `select` filter is a native
  `<select>` element: a short fixed list needs no custom listbox, and it is accessible and
  testable as is.
- Pagination (`pagination`): `page[number]`, `page[size]` from `query.page-size.default`, read
  from `meta.totalCount`, `currentPage`, `pageSize`, `totalPages`; a `pageSizeClamped` answer
  shows the clamped size.
- `record-list` (the block), `data-table` with one `tbody tr` per record (`row-<i>`);
  `empty-state` when there are none. Row click opens the detail route. "New" (`new-button`)
  opens the new route, hidden when the collection is `readOnly` or
  `objectPermissions[c].canCreate` is `false`.
- Reference columns (`LOOKUP`, `MASTER_DETAIL`) show the target's display value: one
  `GET /api/<target>?filter[id][in]=<ids on the page>` per reference field and page, never
  `include` (spec 08: `400` in Phase 1).
- Row actions (`params.rowActions`): `edit` (`edit-button-<i>`, to the edit route) and `delete`
  (`delete-button-<i>`; confirm with `confirm-dialog-confirm`, then `DELETE`, then the
  confirmation flow of §Errors on `409` `CONFIRMATION_REQUIRED`); a successful delete shows
  the toast "Record deleted".
- (review 2026-11-01, finding 15) No per-instance test-id overrides: route data carries no test
  ids, so every list has the block's default ids.

**Record detail** (`RecordDetail`; R22, R23, C10).
- Header: the display value ((review 2026-11-01, finding 20) the record `id` when the
  collection has no display field); `edit-button`; a "More actions" menu button with
  `delete-button` and the route's `actions`.
- `field-values`: every field the caller may see, as `FieldValue` (an em dash for an empty value,
  R25), in definition order, audit fields last. No page layout in Phase 1 (layouts are Phase 2).
- Inline edit: a field that is not `systemMaintained`, not `immutable` and not on a `readOnly`
  collection shows `inline-field-<name>`. Click opens its `FieldControl` with the field's label;
  Enter or blur commits a one-field `PATCH` with `If-Match`; Escape cancels; the page stays.
- Delete: confirm (`alertdialog`, button "Delete"), `DELETE` with `If-Match`, then the list
  route and (review 2026-11-01, finding 7) a toast "Record deleted" (`role="status"`).

**Record form** (`RecordForm`; R21, R24).
- `form-fields`; one `FieldControl` per editable field with test id `field-<name>`, a visible
  label, the description and the error tied by `aria-describedby`; `save-button`,
  `cancel-button`.
- Client checks mirror the field definition (required, `maxLength`, pattern, min and max); the
  server stays the judge: a `400` maps each `source.pointer` `/data/attributes/<f>` to its field
  and the rest to an error summary at the top (`role="alert"`, links to the fields).
- Create: `POST`, then the new record's detail route. Edit: `PATCH` with the loaded `ETag` as
  `If-Match`, then the detail route. `409` `STALE_WRITE` keeps the edits and opens the conflict
  prompt (`record-conflict-dialog`: "Reload latest" discards the edits and reloads; "Keep
  editing" closes it).

**Field controls and values.** `FieldControl` and `FieldValue` pick their implementation by the
field type's `renderer` key (`field-types`, spec 03); the keys are catalog data (X6):

| Phase 1 type | `renderer` | Control | Value |
|---|---|---|---|
| STRING | `text` | text input | text |
| TEXT | `textarea` | textarea | text, line breaks kept |
| INTEGER, LONG | `integer` | number input, step 1 | `Intl.NumberFormat` |
| DOUBLE | `number` | number input | `Intl.NumberFormat` |
| BOOLEAN | `checkbox` | checkbox | "Yes" / "No" |
| DATE | `date` | date input | `Intl.DateTimeFormat`, date |
| DATETIME | `datetime` | date-time input (local time, sent as UTC) | `Intl.DateTimeFormat`, date and time |
| JSON | `json` | code textarea, parsed before submit | formatted JSON |
| LOOKUP, MASTER_DETAIL | `reference` | combobox searching the target's display field ((review 2026-11-01, finding 20) `id` by `eq` when the target has none), narrowed by `fieldControls.<field>.filter` | the target's display value (or its `id`), linked |

An unknown renderer key falls back to `text` with a console warning. Formatting uses the
browser's locale in Phase 1. (review 2026-11-01, finding 20) Without a display field, the
display value of a record is its `id`, everywhere a display value appears.

**Collections list** (`core.collections`; R17). `kn.record-list` over `collections` with params:
columns `name`, `displayName`, `active`, `createdAt`, `updatedAt`; filters `name` (`icontains`),
`active` (select all/active/inactive), `systemCollection` (toggle, off means `eq false`); row
actions edit and delete; New opens `core.collections.new`. Everything runs on the server (C8).
(review 2026-11-01, finding 15) The page has the block's default test ids (`record-list`,
`data-table`, `row-<i>`, `filter-name`, `filter-active`, `filter-systemCollection`,
`header-name`, `header-createdAt`, `header-updatedAt`, `new-button`, `edit-button-<i>`,
`delete-button-<i>`, `confirm-dialog-confirm`); the ported gate cases use them (drafts' README,
Differences).

**Collection wizard** (`core.collection-wizard`; R18, C9). Steps Basics → Fields → Review
(`wizard-step-indicator`, `wizard-step-circle-<n>` with `aria-current="step"` on the current
one).
- Basics: `wizard-display-name-input`, `wizard-name-input` (derived from the display name until
  edited: lower case, spaces to `_`, pattern `^[a-z][a-z0-9_-]*$`, ≤ 63, spec 07),
  `wizard-description-input`, `wizard-active-checkbox`.
- Fields: templates are data; Phase 1 offers Custom only (`wizard-template-custom`, spec 07 Q3).
  `wizard-add-field-button` opens the field dialog; `wizard-fields-table` with
  `wizard-field-row-<n>`, or `wizard-no-fields`.
- **The field dialog** (shared with the collection detail): controls labelled "Name", "Display
  name", "Type" (a native `<select>` over the active `field-types` records: (review 2026-11-01,
  finding 13) option values are their `key`s and labels their `displayName`s, spec 03),
  "Required" and, for reference types, "Target collection"; the submit button reads "Add field"
  (create) or "Save" (edit).
- Review: `wizard-review-display-name`, `wizard-review-name`, `wizard-review-description`,
  `wizard-review-status`, the field list, and (review 2026-11-01, finding 20) a "Display field"
  select (`wizard-display-field-select`) over the text fields (STRING, TEXT) added on the
  Fields step. It defaults to the first required text field, else the first text field; with no
  text field it shows "None" and the record `id` is the display value.
- `wizard-create-button` sends one `POST /api/collections/_define` (spec 07 C20), with the
  chosen field as `displayField` (finding 20). A `400` maps `/data/attributes/<key>` to the
  basics step and `/data/attributes/fields/<i>/<key>` to field row `i`, and returns to the first
  step with an error. `201` opens the new collection's detail.
- `wizard-back-button`, `wizard-next-button` (disabled until the step's client checks pass;
  (review 2026-11-01, finding 16) a server error never disables it), `wizard-cancel-button`
  (back to the list).

**Collection detail** (`core.collection-detail`; R19, C13). `collection-detail-page`,
`collection-title`, the API name, status and description; `edit-button`
(`core.collections.edit`), `delete-button` (confirmation flow). `fields-table`: one
`field-row-<i>` per field (name, display name, type display name, required), audit fields shown
and marked "System". `add-field-button` and `edit-field-button-<i>` open the field dialog over
`POST`/`PATCH /api/fields` with `collectionId` (spec 07); on edit, name, type and reference
target are read-only with the hint "Cannot change after creation" (spec 07 `immutable`); field
delete uses the confirmation flow (`?force=true` after `409` `CONFIRMATION_REQUIRED`). No version
history panel in Phase 1 (record history UI is Phase 2).

**Resource browser** (`core.resource-browser`; R27). `resource-browser-page`: a card per
collection the caller may read, system ones included (`GET /api/collections`, all pages), in
`collections-grid` as `collection-card-<i>`, with search on name and display name
(`collection-search`, `clear-search`; client-side over the loaded list: the list is small and
the page needs both names) and a result count (`results-count`). A card opens
`core.resources.records`, whose "New" button opens `core.resources.record-new`.

**Setup hub** (`shell.setup-hub`; R26, C7). `setup-home-page`. Generated from enabled route rows
with a `setupCategory` that the user may open (any of its `permissions`, Router), grouped by
category
(`setup-category-<name>`, ordered by `sortOrder`), each entry `setup-item-<route name>` with its
title, description and icon. Search (`setup-search-input`, `setup-search-clear`) over titles and
descriptions; group tabs `setup-filter-all` and `setup-filter-<group>` for the groups present;
`setup-group-<group>`. Pinned and recent entries are browser-local (`localStorage`
`kelta:setup:pinned`, `kelta:setup:recent`, route names, at most 8 each; `setup-pin-<route
name>`, `setup-pinned-<route name>`, `setup-recent-<route name>`). Stats (`setup-stats`) come from
`params.stats` (`[{label, collection, filter?}]`): one `GET /api/<collection>?page[size]=1` each,
showing `meta.totalCount`; a stat the caller may not read is left out.

**End-user shell** (`chrome` `app`; R28). Header: product mark, workspace name, the navigation
landmark (`nav` `id="main-navigation"`, `aria-label="Object navigation"`), the user menu. Phase 1
navigation lists the collections the user may read that are active and not system
(`GET /api/collections?filter[systemCollection][eq]=false&filter[active][eq]=true&sort=displayName`),
as links to `core.app.records`; Phase 2 replaces it with menus by route id and keeps this list as
the default when a tenant has no menu. **Home** (`shell.app-home`): nothing below the chrome but
one visually hidden `h1` "Home" (Craig, 2026-12-03: the default UI is the top menu; everything else
a user sees, the tenant defines). A tenant gives its users a home by retargeting `core.app.home`
(or `core.app`, spec p2/33 R2) to a view and placing blocks in it. The shell's view blocks for
this job are `kn.favorites` (spec p2/22 → Favorites) and `kn.recent-items`: "Recent Items", the
last 10 records this browser opened (`localStorage` `kelta:recent-records:<slug>`, written on every
record page whether or not a view shows them). (review 2026-11-01, finding 6) An entry stores
`{collection, id}` only: titles are read through the API after sign-in, and an entry that answers
`404` or `403` is dropped. Sign-out removes the key. The Phase 1 "Quick Actions" section (a "New
<collection>" link per collection) is removed: a "New" link is a `kn.action-button` or a menu item
on `core.app.record-new`, placed where a tenant wants one.

**Setup chrome** (`chrome` `setup`): header with the product mark, the workspace name, "Back to
app", breadcrumb (`nav aria-label="Breadcrumb"`: Setup › page title) and the user menu.

**Access denied** (`shell.access-denied`; R4). `unauthorized-page`, `h1` "Access Denied", "Logged
in as: <email>" (from `/api/me/identity`; (review 2026-11-01, finding 10) from the ID token's
`email` claim when a boot load answered `403`), "Go to Dashboard" (the `core.root` route), "Go
Back" (history back), Sign out. The boot `403` page has no app chrome, since boot did not reach
Ready.

**Users** (`core.users*`; X8, C19, (review 2026-11-01, finding 19)). `core.users` lists users,
New opens `core.users.new` (a `RecordForm` over `users`: email, first and last name, username,
profile, user type; spec 06 checks every rule). Deactivation is the inline edit of `status` on
the detail. (Superseded by spec p2/17 C6: the seeded page now offers invite and reset, and
`POST I/claim-links` stays as the API.) The detail's "Create sign-in link" action (`core.users.sign-in-link`, shown with
`MANAGE_USERS`) gives a user without a credential a way to sign in:
- It calls `POST {issuerBase}/{slug}/claim-links` with `{userId}` through the issuer client
  (spec 09a Claim links; the edge authenticates the bearer token there).
- `201`: a dialog (`sign-in-link-dialog`) shows the one-time link and its expiry, with Copy.
  The link is never stored, logged or sent anywhere else; closing the dialog discards it.
- `409` `CREDENTIAL_EXISTS`: "This user already has a password." Other errors use §Errors.

### Errors

One mapping, in `@kn/sdk` and the blocks:

| Answer | What the user sees |
|---|---|
| `400` with `source.pointer` `/data/attributes/<f>` | the message under field `<f>`; others in the form's error summary |
| `400` `INVALID_QUERY` | `error-message` with the detail (a defect in the page's query) |
| `401` | refresh once, else sign-in through the loop guard |
| `403` `FORBIDDEN` | the access-denied page in place |
| `403` `READ_ONLY_COLLECTION` | write controls are hidden up front from the collection's `readOnly`; if it still happens, a toast with the detail |
| `404` `TENANT_NOT_FOUND` (any call: API, discovery, token) | (review 2026-11-01, finding 10) "Workspace not available" (`workspace-unavailable`) with a link to `/`; no retry, no sign-in, and the session is kept |
| `404` | the not-found page in place ("Record not found", "Collection not found") |
| `409` `STALE_WRITE` | the conflict prompt |
| `409` `CONFIRMATION_REQUIRED` | a second dialog: "This will permanently delete <n> records." (`meta.records`; (review 2026-11-01, finding 16) a plural message, "1 record" / "<n> records"), then the same request with `?force=true` |
| `409` `UNIQUE_VIOLATION` | the message at its field |
| `409` `COLLECTION_REFERENCED`, `REFERENCED_RECORD`, `CASCADE_TOO_LARGE` | `error-message` with the detail (and `meta.counts` for the cascade) |
| `503` `QUERY_TIMEOUT`, `DATABASE_BUSY`, other `503`, a timeout, a network failure | "The service is busy. Try again." with Retry; reads retry by themselves first, at most 3 times (HTTP client) |
| any other | `error-message` with the detail and the request id |

Every error panel shows the response's `X-Request-Id` (copyable), so a report reaches the
server's logs (C18). Toasts (`[data-sonner-toast]`) use `role="status"`; error panels
`role="alert"`. A page never shows a spinner without an end: loading states carry
`aria-busy="true"` and end in content or `error-message` (R29).

### Catalog v0 (kn-sdk-web)

Packages (pnpm workspace; each with its own semver; MIT):

| Package | Contents (Phase 1) |
|---|---|
| `@kn/ui` | Tokens (CSS custom properties, light and dark), Tailwind 4 preset, i18n (`t(key, vars)`, English messages; (review 2026-11-01, finding 16) plural forms chosen with `Intl.PluralRules`), the icon set; primitives Button, Input, Textarea, Select, Combobox, Checkbox, Switch, Dialog, AlertDialog, Popover, Menu, Tabs, Card, Badge, Avatar, Tooltip, Toast, Table, Skeleton, EmptyState, ErrorMessage, Icon, VisuallyHidden, LiveRegion; layout Page, PageHeader, Section, Stack, Grid, Toolbar, Stepper, Breadcrumb. (review 2026-11-01, finding 22) No DatePicker in Phase 1: the controls are native date inputs |
| `@kn/blocks` | `RecordList`, `RecordDetail`, `RecordForm`, `FieldValue`, `FieldControl`, `ConfirmDialog` (with the confirmation flow), `RecordConflictDialog`, `SearchBox` |
| `@kn/sdk` | v0 of `sdk.client`: the HTTP client (HTTP client above), typed JSON:API reads and writes, the error type, pagination, the `filter`/`sort` builders limited to spec 08's grammar; React Query hooks `useRecords`, `useRecord`, `useCollectionSchema`, `useCreateRecord`, `useUpdateRecord`, `useDeleteRecord` |

Rules for every component (ROADMAP UI §1, `UIR/DESIGN.md`):
- Primitives wrap Radix (`radix-ui`) the way today's `UI/components/ui` (shadcn) does; today's
  set seeds the list (`UI/components/ui/`).
- Strings are message keys; colors, spacing, radii and type come from tokens. Biome refuses a
  hex color or a raw string literal in JSX text in `@kn/ui` and `@kn/blocks`.
- Each component takes `testId`; data blocks derive their parts' ids from documented defaults
  (`record-list`, `data-table`, `row-<i>`, `header-<field>`, `filter-<field>`, `search-input`,
  `pagination`, `empty-state`, `new-button`, `edit-button-<i>`, `delete-button-<i>`,
  `confirm-dialog-confirm`, `form-fields`, `field-<name>`, `save-button`, `cancel-button`,
  `field-values`, `edit-button`, `delete-button`, `inline-field-<name>`). (review 2026-11-01,
  finding 15) There are no per-instance overrides.
- No component inserts a `<script>` element, evaluates code, or loads anything from another
  origin.
- (review 2026-11-01, finding 22) Each component has a Ladle story per state the component has
  (of default, empty, loading, error, disabled), a Vitest + Testing Library test of its
  behavior, and an axe check of every story (no serious or critical violation). Visual
  snapshots cover the token sheet and the five blocks, light and dark (Q18). (review
  2026-11-01, finding 7) Ladle serves the stories with the `shell` profile's CSP, Trusted Types
  included, and a story that reports a violation fails, so every primitive (Select, which no
  Phase 1 page uses, included) is checked against the CSP.
- Each component documents its keyboard behavior and ARIA pattern in its story (the "a11y
  notes" of the Phase 2 descriptor).

Not in catalog v0: `@kn/view-runtime`, `@kn/shell-api` as a public package, `@kn/formula`,
`@kn/mfe-vite` (Phase 2 to 4); kanban, calendar and gallery list modes (`shell.list-view-modes`,
Phase 2); the deprecated `DataTable` and `FilterBuilder` (`INV` `sdk.components`).

### Theming and branding

- **Tokens.** `@kn/ui` defines every color, radius, spacing step and font as a CSS custom
  property (`--kn-color-primary`, …) with a light and a dark set; Tailwind classes map to them.
  The defaults start from `UIR/DESIGN.md` (slate base, the blue primary, the type scale, the
  uppercase field-label rule, WCAG 2.1 AA contrast in both themes).
- **Mode.** Light, dark or system (`prefers-color-scheme`), chosen in the user menu, kept in
  `localStorage` `kelta_theme_mode` (today's key, `UI/context/ThemeContext.tsx:102`), applied as
  `data-theme` on `<html>` by the entry module as its first statement. (review 2026-11-01,
  finding 12) A deferred module cannot run before the first paint, so the static stylesheet
  paints the `body` from `prefers-color-scheme` first; a user who chose the opposite of the
  system theme may see one frame of the system colors.
- **Tenant data later.** The shell applies a theme as a token map through
  `document.documentElement.style.setProperty` (CSSOM, allowed by the CSP), never by inserting a
  style element. Phase 1's only source is the built-in default map; Phase 2's `ui-themes`
  (tokens, logo, density) feeds the same function, so a tenant theme is data, not code (Q3).
- **Brand.** The workspace name (the anonymous tenant view) in the header, the login page and
  the page title; the product mark (`/ui/shell/assets/mark-<hash>.svg`); the product name is the
  message `app.name`. No customer branding in any repo (agent guide rule 0).

### Accessibility (WCAG 2.2 AA)

- Landmarks: `header`, `nav` (labelled), `main` (`id="main"`); one `h1` per page; a skip link
  "Skip to content" as the first focusable element, and "Skip to navigation" in the app chrome
  (`UI/components/SkipLinks/SkipLinks.tsx:43`).
- Keyboard: everything works without a mouse; visible `:focus-visible` rings from tokens
  (`UIR/DESIGN.md:147`); dialogs trap focus and return it (Radix); menus follow the WAI-ARIA
  menu pattern; Escape closes overlays.
- Route changes move focus to the `h1` and announce the title (Router).
- Forms: every control has a visible label; errors are text, tied by `aria-describedby`, listed
  in a summary with links; required fields say so in text, not color alone.
- Tables: `<table>` semantics, `scope="col"` headers, sort buttons with `aria-sort`.
- Status: toasts `role="status"`; errors `role="alert"`; loading `aria-busy`.
- Motion: `prefers-reduced-motion` turns off transitions. Targets are at least 24 × 24 px.
- Checks: Biome's a11y rules in CI; axe on every Ladle story (kn-sdk-web) and on every core page
  in the e2e suite (`acceptance/ui/shell/a11y.spec.ts`), no serious or critical violation; a unit test
  computes the contrast of every text/background token pair in both themes (≥ 4.5:1, ≥ 3:1 for
  large text and focus rings).

### Build, CI and release

- **Toolchain** (Q13): Node 24 LTS, pnpm 10; TypeScript 5.9 `strict` (`tsc -b --noEmit`; tsgo
  when stable, ROADMAP Library picks); Vite 8 (Rolldown); Biome 2 (lint and format, a11y and
  React hooks rules; no ESLint or Prettier); Vitest + Testing Library + msw; Playwright and
  `@axe-core/playwright`; Ladle; Tailwind 4 (Lightning CSS). Runtime: React 19.2, React Router 7
  (data router), TanStack Query 5, react-hook-form 7 + zod 4 (`jitless`), `radix-ui`, sonner,
  lucide-react, clsx, tailwind-merge, class-variance-authority, (review 2026-11-01, finding 5)
  `oauth4webapi` (kn-shell only). No axios (fetch), no i18next (a small message function in
  `@kn/ui`). Every version exact and Renovate-managed.
- **Supply chain** (review 2026-11-01, finding 4; Q6). Every runtime dependency runs with the
  tokens in reach, so:
  - Renovate never automerges a runtime `dependencies` update of kn-shell or kn-sdk-web; dev
    dependencies may automerge. Every npm update waits `minimumReleaseAge: "7 days"`. kn-shell's
    `@kn/sdk` (and `@kn/ui`, `@kn/blocks`) bumps need review.
  - pnpm `onlyBuiltDependencies` lists every package allowed to run install scripts; the list is
    empty unless a PR adds a package with its reason.
  - The runtime `dependencies` of `package.json` and `pnpm-lock.yaml` are CODEOWNERS paths in
    both repos (Q6).
- **Packages** (Q10): kn-sdk-web publishes to GitHub Packages on a `v*` tag. GitHub Packages
  requires the owner's scope, so the published names are `@kelta-io/kn-ui`,
  `@kelta-io/kn-blocks`, `@kelta-io/kn-sdk`, and consumers install them under the import names
  `@kn/ui`, `@kn/blocks`, `@kn/sdk` (npm aliases, `"@kn/ui": "npm:@kelta-io/kn-ui@0.1.0"`).
  kn-protocol publishes `@kn/protocol` the same way. Each package grants Actions read access to
  its consumer repos, so CI needs no token beyond `GITHUB_TOKEN` with `packages: read`.
- **CI**: every repo calls `kelta-io/kn-dev/.github/workflows/ts-ci.yml@main` (Q15, §8), one
  required check `ci / Quality Gate`.
- **Image** (kn-shell): a `node:24` stage runs `pnpm install --frozen-lockfile` and
  `vite build`; the runtime stage is the static server with the config writer. On a `v*` tag CI
  builds and pushes it; `distribution.yaml` pins it with the other `kn-*` versions.
- **Dev**: `pnpm dev` runs Vite on `http://localhost:5173` with a proxy of `/{slug}/api` and the
  issuer path to the dev stack's edge; that is why the SPA client's seeded redirect origins keep
  `http://localhost:5173`. (review 2026-11-01, finding 8) The dev stack's and the gate's setup
  step adds their own origins (X4); the shipped seed is unchanged.

### Settings this slice reads or adds

| Key | Use | Origin |
|---|---|---|
| `query.page-size.default`, `query.page-size.max-http` | list page size | spec 04 (`client`) |
| `ui.http.timeout-ms` | the shell's request timeout; integer 1 000–120 000, default 30 000, scopes P T, `client` | new (this slice; spec 04's appendix adds the row, X18) |
| `edge.response-headers` | the `shell` profile, with `{issuerOrigin}` | spec 10 (X1, X15) |
| `identity.cors.allowed-origins` | the app origin, when the issuer has its own origin | spec 09a (X3) |

### What other slices get from this one

- **Slice 09b (kn-identity):** (review 2026-11-01, finding 2) the `refreshTokenCookie` client
  flag and the refresh cookie (X16).
- **Slice 12 (gate):** the `acceptance/ui/` suite and its setup (§6, the drafts' README). (review
  2026-11-01, finding 1) The split topology runs the issuer on its own loopback host name,
  same-site with the app (`UI_BASE_URL` `http://app.localhost:<port>`, issuer base
  `http://auth.app.localhost:<port>`), so the gate exercises the production shape; the
  all-in-one topology keeps the issuer on the app origin.
- **Phase 2:** the `ui-routes` collection and the router ready for route editing (lift
  `readOnly`, add a validator hook with the package checks, subscribe the shell to
  `kn.config.ui-routes.changed.<tenantId>`); the theme function for `ui-themes`. (review
  2026-11-01, finding 2) DPoP-bound access tokens (RFC 9449) are the candidate for taking the
  access token out of script reach too.
- **Phase 3/4:** the component registry the shell uses is the one `registerComponent` exposes;
  `src/core/` moves to kn-core `ui/` as a pinned bundle (Q9). (review 2026-11-01, finding 2)
  Module UI that a tenant installs must not run on an origin that holds other workspaces'
  access tokens: isolate it (a sandboxed origin) or move tokens to per-workspace isolation
  first. DPoP-bound tokens (RFC 9449) are the Phase 2 candidate for the access token.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | The workspace is the first path segment: every page of a tenant is under `/{slug}/`, and the shell selects no tenant any other way. | `UI/App.tsx:1682`; spec 10 Tenant resolution |
| R2 | `/{slug}` and `/{slug}/app` send a signed-in user to the app home (`/{slug}/app/home`). | `UI/App.tsx:738`, `:1489-1495`; KAUI `auth/unauthorized.spec.ts` "Go to Dashboard" |
| R3 | An unknown path under a workspace shows a not-found page in the shell. | `UI/App.tsx:1641` |
| R4 | A signed-in user who lacks a page's permission sees the access-denied page: `unauthorized-page`, heading "Access Denied", "Logged in as: <email>", "Go to Dashboard" (to the app) and "Go Back" (history back). `/{slug}/unauthorized` opens it directly. | `UI/pages/UnauthorizedPage/UnauthorizedPage.tsx:44-79`; `UI/components/ProtectedRoute/ProtectedRoute.tsx:102-109`; KAUI `auth/unauthorized.spec.ts` |
| R5 | A protected page without a session sends the browser to `/{slug}/login`, and after sign-in back to the page it asked for (default: the app). | `UI/components/ProtectedRoute/ProtectedRoute.tsx:89`; `UI/context/AuthContext.tsx:814-838` |
| R6 | `/{slug}/login` starts sign-in at once when one way to sign in exists, unless the tab just signed out or the URL has `?logged_out=true`; then it shows `login-page` with a `type="button"` sign-in button. | `UI/pages/LoginPage/LoginPage.tsx:52-109`, `:136`, `:151`; KAUI `auth/login.spec.ts` |
| R7 | `/{slug}/login?error=<code>` shows `error-message` and does not start sign-in. | KAUI `auth/login.spec.ts` "displays error message on failed login"; `UI/context/AuthContext.tsx:66`, `:676` |
| R8 | Sign-in is authorization code + PKCE S256 against the tenant issuer from discovery, `redirect_uri` `{origin}/{slug}/auth/callback`, scope `openid profile email`, `state` and `nonce` checked, `prompt=login` after a sign-out. | `UI/context/AuthContext.tsx:328`, `:639-735`, `:707`, `:727-729`; `UI/App.tsx:682`; spec 09a R5 |
| R9 | The callback exchanges a code once and replaces the URL with the remembered page; a failure ends on the login page with an error. | `UI/context/AuthContext.tsx:65`, `:814-838`; `UI/App.tsx:402-447` |
| R10 | Sessions are kept per workspace in `localStorage` (`kelta_auth_tokens:<slug>`), so a new tab of the workspace is signed in; PKCE state is per tab in `sessionStorage`. (review 2026-11-01, finding 2) The refresh token is no longer among them (C23). | `UI/lib/authStorage.ts:15-32`; `UI/context/AuthContext.tsx:57-67`; KAUI `auth/workspaces.spec.ts` "a new tab reuses the signed-in session" |
| R11 | Refresh runs ~30 s before expiry under a cross-tab Web Lock and adopts a session another tab rotated; only `401` and `400 invalid_grant` end the session, other failures keep it and retry. | `UI/context/AuthContext.tsx:73`, `:93`, `:99-142`, `:281`, `:562`; spec 09b handoff and R4 |
| R12 | Sign-out clears the workspace's session, marks the tab as signed out and ends the provider session through `end_session_endpoint` (`id_token_hint`, `post_logout_redirect_uri` with `logged_out=true`); a fresh tab then gets the provider's sign-in form and the same tab stays on the login page. | `UI/context/AuthContext.tsx:755-793`; KAUI `auth/logout.spec.ts` |
| R13 | The shell makes no authenticated call before it holds a session, and a `401` never drives the browser back and forth between the login page and the provider. | KAUI `auth/real-sign-in.spec.ts` (#1388); agent guide pitfall; `UI/utils/bootstrapCache.ts:210-235` (today's pre-sign-in calls) |
| R14 | The browser remembers up to 8 workspaces (5 users each, no token) in `kelta_recent_tenants`. The user menu lists the others under `switch-workspace-trigger` as `switch-workspace-<slug>`, with the name and a "Signed in" label when a session is stored, never the current one; choosing one loads `/{slug}/app`; `all-workspaces-menu-item` loads `/`. | `UI/lib/recentTenants.ts:30-32`, `:103-108`; `UI/components/UserMenu/UserMenu.tsx:407-431`; `UI/lib/authStorage.ts:23-32`; KAUI `auth/workspaces.spec.ts` |
| R15 | The user menu opens from `user-menu-button` and signs out with `logout-button`. | `UI/components/UserMenu/UserMenu.tsx:224`, `:443` |
| R16 | The bare origin shows the remembered workspaces with a "Signed in" mark and a way to enter a workspace. | `UI/App.tsx:1689-1690`; `UI/pages/NoTenantPage/NoTenantPage.tsx:44-95` (Q2) |
| R17 | The collections list: `collections-page`, `collections-table`, rows `collection-row-<i>` (cell 0 the API name, cell 1 the display name), `name-filter`, `status-filter` (all, active, inactive), system collections hidden until `show-system-toggle`, sort headers `header-name`, `header-created`, `header-updated` toggling direction, `pagination`, `empty-state`; a row opens its detail; `create-collection-button` opens the wizard; `delete-button-<i>` deletes after `confirm-dialog-confirm`. (review 2026-11-01, finding 15) Kelta Next keeps every one of these jobs under the blocks' default test ids (Collections list); the ids are not contract (Q5). | `UI/pages/CollectionsPage/CollectionsPage.tsx:79-185`, `:292-361`; KAUI `admin/collections/collections-crud.spec.ts`, `pages/collections-list.page.ts` |
| R18 | The wizard at `/collections/new` (`collection-wizard-page`) walks Basics, Fields, Review with the test ids of §Page components, offers the Custom template on the fields step, adds fields in a dialog, shows a review, and Create lands under `/collections`. | `UI/pages/CollectionWizardPage/CollectionWizardPage.tsx:5`, `:71-74`, `:486-507`; KAUI `admin/collections/collection-wizard.spec.ts`; spec 07 Q3 |
| R19 | The collection detail (`collection-detail-page`, `collection-title`) lists fields in `fields-table` as `field-row-<i>` and offers `add-field-button`, `edit-field-button-<i>`, `edit-button` and `delete-button`. | KAUI `admin/collections/collection-fields.spec.ts`, `pages/collection-detail.page.ts:20-31` |
| R20 | The record list at `/app/o/<collection>` shows `data-table` (rows as `tbody tr`) or `empty-state`, `search-input`, column headers that sort, and `pagination`. | `UI/components/ObjectDataTable/ObjectDataTable.tsx:800-825`; KAUI `end-user/record-list.spec.ts` |
| R21 | The record form (`/new`, `/<id>/edit`) shows `form-fields`, `field-<name>` per field, `save-button`, `cancel-button`; saving lands on a page under `/app/o/<collection>`. | `UI/components/record/form/RecordForm.tsx:295-333`; KAUI `end-user/record-crud.spec.ts`, `pages/end-user/object-form.page.ts` |
| R22 | The record detail shows `field-values` and `edit-button`; delete is `delete-button` inside a "More actions" menu, confirmed in a dialog, and returns to the list. | `UI/pages/app/ObjectDetailPage/ObjectDetailPage.tsx:844`, `:893`; KAUI `end-user/record-crud.spec.ts` |
| R23 | Inline edit: `inline-field-<name>` opens a control labelled with the field's display name; Enter commits one field with `If-Match` and the page stays on the record. | `UI/components/record/useInlineFieldCommit.ts:5-6`; KAUI `end-user/record-crud.spec.ts` "inline field edit commits and stays on the detail page" |
| R24 | Record writes send the ETag as `If-Match`; `409 STALE_WRITE` keeps the user's edits and opens one prompt with "Reload latest" and "Keep editing". | `UI/components/record/RecordConflictDialog.tsx:1-64`; `UI/components/record/form/RecordForm.tsx:197`; spec 08 |
| R25 | An empty value is shown as an em dash `—`. | `UIR/DESIGN.md:16` |
| R26 | The setup hub (`setup-home-page`) shows category cards (`setup-category-<key>`), entries that open setup pages, search with clear, quick stats (`setup-stats`), group filter tabs, and pinned and recent entries kept in the browser. | `UI/pages/SetupHomePage/SetupHomePage.tsx:104-392`, `:588-613`, `:792`, `:867`; KAUI `admin/setup/setup-home.spec.ts` |
| R27 | The resource browser lists every collection, system ones included, with search and a count, and gives list, detail, create and edit pages for any collection under `/resources/<collection>`. | `UI/App.tsx:870-902`; KAUI `admin/building/resource-browser.spec.ts`, `resource-browser-crud.spec.ts` |
| R28 | The end-user shell has a header, a navigation landmark "Object navigation" (`#main-navigation`) and the user menu; the default home at `/app/home` is the seeded view `core.home` (p8/27 C1; it drew nothing until 2026-12-22); "Recent Items" is the view block `kn.recent-items`. | `UI/App.tsx:1485-1533`; KAUI `end-user/home.spec.ts`, `end-user/navigation.spec.ts` |
| R29 | A page that fails shows `error-message` with a way to retry, never an endless spinner; loading states carry `aria-busy="true"` or a `*loading*` test id. | KAUI `pages/base.page.ts` (`waitForContentReady`); `UI/App.tsx:454-529` |
| R30 | Dialogs use the `dialog` or `alertdialog` role; toasts are sonner toasts. | KAUI `pages/base.page.ts` (`confirmDialog`, `getToastMessage`) |
| R31 | Light, dark and system themes; the choice is kept in the browser (`kelta_theme_mode`). | `UI/context/ThemeContext.tsx:102-105`, `:217-237` |
| R32 | Skip links, visible focus rings and WCAG AA contrast. | `UI/components/SkipLinks/SkipLinks.tsx:43`; `UIR/DESIGN.md:146-147` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Routes are data.** The router is built from `ui-routes` rows; pages link by route name. Today 110 routes are JSX in `UI/App.tsx` (`:724-1641`). | no: Phase 1 seeds today's paths | Agent guide rule 1; ROADMAP UI §3 |
| C2 | **One origin, runtime config.** The shell is served by the edge from the Kelta origin and calls the API with relative URLs; its config comes from `/ui/shell/config.json` at run time. Today the UI is a separate origin and the API URL is baked in at build time (`UI/App.tsx:674`, `UIR/Dockerfile` `VITE_API_BASE_URL`). | yes: the app's URL is the API's origin | ROADMAP UI §5 (`script-src 'self'`, modules served from the Kelta origin); no CORS on API calls ((review 2026-11-01, finding 1) the issuer may still have its own origin, A3); one image for every install |
| C3 | **Strict CSP and security headers** from the edge's `shell` profile. Today no CSP and a different header set from nginx (`UIR/nginx.conf:50-54`). | yes: headers | ROADMAP UI §5; spec 10 C13 |
| C4 | **Nothing but the tenant view and discovery before sign-in.** Today the shell reads five collections anonymously before sign-in (`ui-pages`, `ui-menus`, `oidc-providers`, `tenants`, `ui-translations`; `UI/utils/bootstrapCache.ts:210-235`), which needs public gateway paths and once failed silently on every tenant (`:233`). | yes: fewer calls | The agent guide's 401 pitfall; R13 |
| C5 | **Loop guard**: (review 2026-11-01, finding 9) at most two automatic trips to the provider per tab and workspace in 5 minutes; Ready never resets the budget, and a click on Sign in is always allowed. Today a module-level flag (`UI/context/AuthContext.tsx:289`) and a stored error stop some loops, not all (KAUI #1388). | only when something is broken | R13 by construction |
| C6 | **Permission checks fail closed in the UI.** The shell knows the permissions before it renders a route. Today `RequirePermission` renders the page while permissions load or after they fail (`UI/components/RequirePermission/RequirePermission.tsx:12-26`). | rarely (a failed permissions call now stops boot) | A UI that shows admin pages on error invites confusing `403`s; the server enforces either way |
| C7 | **Setup hub from data.** Entries are the route rows with a `setupCategory` the user may open; pins and recents keyed by route name. Today a hardcoded `CATEGORIES` list (`UI/pages/SetupHomePage/SetupHomePage.tsx:104-392`) with 8 routes missing (`INV` `shell.setup-hub`), keyed by path (`setup-item-<sanitized path>`). | yes: Phase 1 lists only built pages; test ids by route name | Rule 1; ROADMAP UI §3 |
| C8 | **Collections list on the server.** Filter, sort and pagination go to `GET /api/collections`; the name filter matches the API name only (filters AND, spec 08 R13). Today the page loads every collection and filters name OR display name, sorts and pages in the browser (`UI/pages/CollectionsPage/CollectionsPage.tsx:95-185`). | yes: a display-name-only match is no longer found by the name filter | One list block for every collection; scales; Phase 2 search (`/api/_search`) can match both |
| C9 | **Wizard: three steps, Custom only, one call.** No Authorization step (spec 07 §4), Custom template only (spec 07 Q3), one `_define` request (spec 07 C20). Today four steps (`UI/pages/CollectionWizardPage/CollectionWizardPage.tsx:71-74`) and several calls. | yes | Spec 07 |
| C10 | **Inline edit without a layout.** Every editable field of the detail page is inline-editable. Today only fields placed by a page layout are (KAUI `end-user/record-crud.spec.ts` comment on `createDetailLayout`). | yes | Page layouts are Phase 2; the job (edit one field in place) does not need one |
| C11 | **No special slug.** The remembered-workspace list records every slug. Today `'default'` is never recorded (`UI/lib/recentTenants.ts:84`). | for one slug | Agent guide rule 0 (reference bug) |
| C12 | **One sign-in button.** The login page starts the tenant issuer's sign-in; choosing among providers is kn-identity's page (federation later, `auth-methods`). Today the SPA lists `oidc-providers` read anonymously. | yes | C4; the identity provider owns sign-in options (ROADMAP kn-identity) |
| C13 | **Deleting data asks twice.** A collection or field delete that would destroy stored values shows the count from `409 CONFIRMATION_REQUIRED` and confirms again before `?force=true`. Today a collection full of records was dropped after one confirmation (spec 07 C12). | yes | Spec 07 C11, C12 |
| C14 | **Theme through tokens and CSSOM.** No per-tenant theme in Phase 1; the shell applies a token map, so `ui-themes` is a data change later. Today defaults plus the tenant name (`UI/utils/bootstrapCache.ts:26-37`, `:265-267`) and per-variable `setProperty` (`UI/context/ThemeContext.tsx:329-334`). | no | Rule 1 path to Phase 2 |
| C15 | **English only.** All strings are message keys with English messages; the language menu is hidden. Today `ui-translations` and a language submenu. | yes | `shell.i18n-bundles` is later; tenant overlays come with spec 03 contract item 9 |
| C16 | **Cache by content hash; reload on a missing chunk.** Hashed assets under `/ui/shell/assets/` are immutable and a missing one is `404`; `index.html` and `config.json` are `no-cache`; a failed lazy import reloads once. Today nginx marks every `.js` file immutable by extension and falls back to `index.html` for any missing file (`UIR/nginx.conf:15-47`). | yes: headers | A missing asset must not answer HTML; rollouts must not strand open tabs |
| C17 | **Timeouts and retry states.** Every API call has a timeout (`ui.http.timeout-ms`); `503`, timeouts and network failures are retry states, never sign-in. | yes | Agent guide rule 8 spirit; spec 10 handoff ("`503` means retry") |
| C18 | **Errors show the request id.** | yes | Support can find the request (spec 10 `X-Request-Id`) |
| C19 | **Users pages are generic blocks.** `/users`, (review 2026-11-01, finding 19) `/users/new` and `/users/:id` are `kn.record-list`, `kn.record-form` and `kn.record-detail` over `users`; deactivation is the inline edit of `status`; a new user signs in through a one-time sign-in link the admin creates on the detail page (spec 09a claim links). Today a dedicated page (`UI/pages/UsersPage`) creates users with a profile and invites portal users by email. | yes | Dogfooding; spec 06 enforces the rules server-side; no password ever passes through an admin |
| C20 | **Workspace chooser at `/`** served by the shell (Q2, X2). Today on the UI host only; the gateway host answered JSON. | yes on one origin | R16 on one origin |
| C21 | **Sessions from another issuer are dropped.** A stored session whose `iss` is not `{issuerBase}/{slug}` is discarded at boot. Today a legacy `sessionStorage` session is adopted unless its tenant differs (`UI/context/AuthContext.tsx:255`). | one extra sign-in after cutover | Cutover from today's tokens and issuer changes never reach the API |
| C22 | **A change-password page** (only with spec 09b P2): `core.account.password`, from the user menu. Today the API exists and no page calls it. | yes | Spec 09b handoff and C15; ASVS 5.0 V6.2.2 |
| C23 | (review 2026-11-01, finding 2) **The refresh token is an `HttpOnly` cookie.** kn-identity sets `__Secure-kn_rt` for the SPA client and reads it on refresh and revoke; the shell stores only the access token, the ID token and their expiries. Today the refresh token sits in `localStorage` next to the access token (`UI/lib/authStorage.ts:15-32`). | yes: the SPA's token responses carry no `refresh_token` | A script on the origin (an XSS, a compromised dependency, later module UI) can no longer take a 30-day credential, only a 1-hour one (Q11) |
| C24 | (review 2026-11-01, finding 17) **Every setup page needs a permission.** The resource browser and its record pages need `VIEW_SETUP`; the users pages open with `MANAGE_USERS`, `VIEW_ALL_DATA` or `MODIFY_ALL_DATA` (spec 06 C19). Today `/resources/*` and `/users` need none (`UI/App.tsx:870-902`). | yes: a member without `VIEW_SETUP` no longer browses resources | The setup area is one area; spec 06 decides who reads users |
| C25 | (review 2026-11-01, findings 1 and 7) **Trusted Types, `no-referrer` and COOP** in the `shell` profile, and `connect-src` names the issuer origin. Today no CSP at all (C3). | yes: headers | A same-origin script sink needs a policy; the callback URL never leaks as `Referer` |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The other ~90 admin routes (flows, layouts, menus, reports, …) | Each comes with its owning slice, mostly as Phase 2 generated editors | `UI/App.tsx:757-1473`; `INV` rows by phase |
| `/tenants` page | Phase 2 (platform admin UI); Phase 1 platform admins use the API (spec 06) | `INV` `core.tenancy.tenants`; X8 |
| `/map-settings` | Phase 2 generic settings editor (spec 04 Q18) | `INV` `core.settings.tenant-settings` |
| Favorites on the home page | Server-backed per-user favorites need a per-user collection: Phase 2 | KAUI `end-user/home.spec.ts` "shows favorites section", `favorites-server-backed.spec.ts` |
| AI chat FAB, approval and chat counts, telehealth and mailbox overlays | Module UI, Phase 3+ (`ui-shell-items`) | ROADMAP UI "Today" |
| Module bundles through `__keltaComponentRegistry`; `@kelta/plugin-sdk` | Import maps and `@kn/mfe-vite` (Phase 3/4); `sdk.plugin-sdk` is P4 | ROADMAP UI §5; `INV` `sdk.plugin-sdk` |
| PWA, service worker, web manifest, offline sync | Rows `shell.pwa-native`, `shell.offline-sync` are later | `UIR/nginx.conf:20-41`; `INV` |
| Realtime provider | Phase 2 (edge realtime) | `UI/realtime/RealtimeProvider.tsx` |
| Browser OpenTelemetry | Phase 2 with the shell's telemetry | `UI` dependencies `@opentelemetry/*` |
| Custom-domain mode | Phase 2 (edge custom domains) | `UI/App.tsx:1663-1664` |
| SAML logout initiation | SAML is a later identity slice | `UI/context/AuthContext.tsx:783` |
| The deprecated `DataTable` and `FilterBuilder` of `@kelta/components`; `Chat*`, `Conversation*` | Deprecated (`INV` `sdk.components`); chat ships with kn-telehealth (ROADMAP UI §1) | `WEB/components/src` |
| List view modes, activity timeline, record history UI, page layouts, menus | Phase 2 rows (`shell.list-view-modes`, `shell.activity-timeline`, …) | `INV`; KAUI `end-user/navigation.spec.ts` "a parentId item renders inside a dropdown group and navigates" (menus) waits for Phase 2 |
| System health and tenant dashboard pages | Rows decided `drop` | `INV` `shell.system-health-page`, `shell.tenant-dashboard-page` |
| The dashboards stat on the setup hub | Dashboards are a later slice; stats are route params | `UI/pages/SetupHomePage/SetupHomePage.tsx:594`, `:612` |
| axios | `fetch` with `AbortSignal` does the job | `UI` dependencies |
| `VITE_API_BASE_URL` | C2 | `UI/App.tsx:674` |
| The legacy `sessionStorage` token adoption | C21 | `UI/context/AuthContext.tsx:255` |
| (review 2026-11-01, finding 21) The command palette (`SearchModal`, Cmd/Ctrl+K) | Phase 2: record search needs `/api/_search`, and the inventory's `shell.setup-hub` "why" asks for a palette generated from `ui-routes`; a palette over route rows alone is a small addition once Phase 2 search exists | `UI/components/SearchModal/SearchModal.tsx`; `INV` `shell.setup-hub` |
| (review 2026-11-01, finding 21) Field reordering on the collection detail (today's drag handle) | Phase 2, with layouts: Phase 1 shows fields in definition order everywhere | `UI/pages/CollectionDetailPage/CollectionDetailPage.tsx:828-836`; KAUI `pages/collection-detail.page.ts` (the handle in cell 0) |
| (review 2026-11-01, finding 19) Invitation emails for new users (today's portal-user invite) | Phase 2: `kn-notify` minimal ships "for invites" (ROADMAP Phase 2); Phase 1 gives the admin a one-time sign-in link to pass on (C19) | `UI/pages/UsersPage` |

Reference bugs fixed here instead of kept: the `'default'` slug exception (C11), fail-open
permission checks (C6), anonymous collection reads before sign-in (C4), immutable caching by
file extension with an HTML fallback for missing assets (C16). Also not carried over:
KAUI `end-user/navigation.spec.ts` hardcodes `/default/app/o/` (a test bug; the port uses the
configured slug).

## 5. Open questions

### Product decisions for Craig

- **Q1. How much of today's UI in Phase 1?** *Recommendation:* exactly §Page components: the
  sign-in pages, the workspace chooser and switcher, the access-denied page, the setup hub,
  the collections list, wizard and detail with the field editor, the resource browser, `/users`
  as generic pages, and the end-user home, navigation and record pages. Every other page waits
  for its slice (most become Phase 2 generated editors). English only (C15); no favorites; no
  `/tenants` page. **Decided (review 2026-11-01): accepted, amended by findings 19 and 20.**
  `/users` also creates users (`core.users.new`) and gives a new user a one-time sign-in link
  (C19); the wizard and the collection edit form set a collection's display field.
- **Q2. What does the bare origin show?** On one origin, `/` is either spec 10's JSON
  (`{"service", "docs"}`, R15 there) or the workspace chooser people saw on today's UI host.
  *Recommendation:* the chooser: the edge's `root` handler route is replaced by the shell's
  `shell.root` route (X2). The JSON is not in the external contract (agent guide rule 2) and has
  no known reader; health checks use `/actuator/health`. **Decided (review 2026-11-01):
  accepted.** Applied to spec 10 (X2).
- **Q3. Tenant branding in Phase 1.** *Recommendation:* none beyond the workspace name: default
  tokens, light/dark/system per user, the product mark. Per-tenant colors and logo wait for
  `ui-themes` (Phase 2); today's UI has no tenant theme data either. **Decided (review
  2026-11-01): accepted.**
- **Q4. Public npm scope.** kn-sdk-web is MIT so third-party modules can use it (ROADMAP Repos).
  GitHub Packages forces the `@kelta-io` scope (Q10). *Recommendation:* reserve an npmjs scope
  before Phase 3 and publish there when modules need it; until then the private registry and the
  `@kn/*` aliases. **Decided (review 2026-11-01): accepted.**
- **Q5. The gate's UI cases run as a ported Kelta Next suite.** UI routes, markup and test ids are
  not external contract (agent guide rule 2), so no UI case is `@contract`. *Recommendation:*
  the gate is `acceptance/ui/` with the same 35 titles and flows; the differences are listed in the
  drafts' README (three wizard steps, inline edit without a layout, sign-in through the form
  instead of direct-login token injection, the slug from the environment). **Decided (review
  2026-11-01): accepted.** (finding 15) The collections list now uses the blocks' default test
  ids, another listed difference.
- **Q6. kn-shell's auth code as a security path.** Token storage, PKCE and the callback decide
  who is signed in. *Recommendation:* CODEOWNERS on kn-shell `src/auth/**` and `src/boot/**`
  with required human review and no auto-merge on PRs touching them (agent guide rule 10 gains
  this path); the rest of kn-shell and all of kn-sdk-web auto-merge. **Decided (review
  2026-11-01): accepted, amended by finding 4.** Tokens also pass through the `@kn/sdk` HTTP
  client, every runtime dependency, `index.html` and the config entrypoint, and a kn-sdk-web
  release reaches kn-shell through a Renovate bump that would skip kn-shell's CODEOWNERS. So:
  - CODEOWNERS with required human review and no auto-merge on: kn-shell `src/auth/**`,
    `src/boot/**`, `index.html`, the entrypoint (`docker/entrypoint.sh`) and `nginx.conf`;
    kn-sdk-web `packages/sdk/src/http/**`; in both repos, `package.json` (its runtime
    `dependencies`) and `pnpm-lock.yaml`.
  - Renovate never automerges runtime dependencies of kn-shell or kn-sdk-web; dev dependencies
    may automerge. npm updates wait `minimumReleaseAge: "7 days"`. kn-shell's `@kn/*` bumps
    need review.
  - pnpm `onlyBuiltDependencies` lists every package allowed to run install scripts; the list
    is empty unless a package is added.
  - The agent guide's rule 10 names these paths (applied in this review's PR). The rest of
    kn-shell and kn-sdk-web auto-merges.

### Design calls (recommended; the reviewer may overturn)

- **Q7. The static server.** Options: unprivileged nginx (today's choice), static-web-server (a
  Rust binary), or an edge handler. *Recommendation:* `nginxinc/nginx-unprivileged` pinned by
  digest, with three explicit `location` blocks (§Serving) and an entrypoint script that
  validates the two variables and writes `config.json` before nginx starts. An edge handler
  would tie shell releases to the edge (a security repo) and add file serving to Pingora.
  **Decided (review 2026-11-01): accepted, amended by finding 18:** `.gz` only, because the
  stock image has no Brotli module.
- **Q8. Where the shell reads its routes.** *Recommendation:* the generic `GET /api/ui-routes`
  and `GET /api/ui-setup-categories` in Phase 1: no new endpoint. Phase 2's
  `GET /api/ui/manifest` (routes, menus, theme, catalog, permission-filtered, with a version
  stamp) replaces both reads. **Decided (review 2026-11-01): accepted.**
- **Q9. Where Phase 1's core screens live.** ROADMAP puts core screens in kn-core `ui/`, loaded
  like a module. Phase 1 has no runtime loading, so kn-core's screens would have to be a
  build-time package of kn-shell, and every fix would need a kn-core release and a shell bump.
  *Recommendation:* the three core screens (`core.collection-wizard`,
  `core.collection-detail`, `core.resource-browser`) live in kn-shell `src/core/`, registered
  through the same component registry a module will use, and move to kn-core `ui/` when the
  import map lands (Phase 3/4). The record pages, the collections list and the users pages need
  no core code at all: they are catalog blocks with route params. **Decided (review
  2026-11-01): accepted.** The users sign-in-link action (finding 19) joins `src/core/` the
  same way.
- **Q10. Package distribution.** *Recommendation:* GitHub Packages with npm aliases (§Build).
  Git dependencies would need the deploy-key mechanism and a build on install; a monorepo
  would contradict ROADMAP's repo list. **Decided (review 2026-11-01): accepted.**
- **Q11. Token storage.** **Decided (review 2026-11-01): replaced by finding 2.** The draft
  recommended per-tenant `localStorage` for every token, with the strict CSP as the mitigation.
  The review showed that any script on the origin reads every workspace's tokens there: an XSS,
  a compromised npm dependency, or Phase 3/4 module UI served from the Kelta origin. The tokens
  include 09b's refresh token (30-day idle, 90-day absolute), and 09b's reuse detection ends a
  stolen family only when the victim refreshes again. The CSP does not cover supply-chain or
  same-origin script. Alternatives weighed:
  - *In-memory tokens, re-authorizing through the identity cookie:* the 09b browser session
    idles out after 30 minutes (09b Q8), so a reload or a new tab shows the password form where
    today the user stays signed in for 30 days; `frame-ancestors 'none'` rules out a silent
    iframe. It contradicts 09b Q1 ("the SPA is unaffected").
  - *A backend-for-frontend:* a new stateful server (or an edge feature in a security repo)
    holding the tokens, a cookie-authenticated API with CSRF defenses on every write, and a
    change to browser authentication on the external contract. Too large for Phase 1.

  *Decision:* the access and ID tokens stay in per-workspace `localStorage` (1 h exposure);
  the refresh token moves into an `HttpOnly` cookie that kn-identity sets and reads ("token
  mediating" without a new server). The cost:
  - kn-identity (spec 09b, X16): for a client flagged `refreshTokenCookie` (the platform SPA),
    code redemption and refresh set `__Secure-kn_rt` (`HttpOnly`, `Secure`, `SameSite=Strict`,
    `Path=<tenant issuer path>/oauth2/`) and leave `refresh_token` out of the body; refresh and
    revoke read the cookie; end-session and reuse detection clear it; the token endpoint checks
    `Origin` against `identity.cors.allowed-origins` and answers CORS with credentials for
    those origins only.
  - A deployment rule (spec 09a, X17): the issuer must be same-site with the app (sibling
    subdomains). A cross-site issuer cannot refresh, so its users sign in every hour.
  - The shell: refresh is `fetch(token, {credentials: 'include'})` under the same Web Lock;
    "adopt another tab's rotation" becomes "re-read the access token after taking the lock";
    "Signed in" marks read the non-secret `refreshExpiresAt`.
  - Tests keep the shared-session strategy: contexts reuse the stored 1 h access token.
  - Phase 3/4: module UI that a tenant installs never runs on an origin that holds other
    workspaces' tokens (What other slices get). DPoP (RFC 9449) is the Phase 2 candidate for
    the access token.
- **Q12. Fail-closed permission checks** (C6). *Recommendation:* yes; boot already waits for
  permissions, so failing closed costs nothing. **Decided (review 2026-11-01): accepted.**
  (finding 17) A route's permissions are an any-of list.
- **Q13. Tool and library picks** (§Build). *Recommendation:* as listed: ROADMAP's frontend
  picks (Vite on Rolldown, Biome, tsc then tsgo, Tailwind 4, Vitest, Playwright) plus today's
  runtime libraries without axios and with pnpm. **Decided (review 2026-11-01): accepted, and
  `oauth4webapi` joins (finding 5):** a hand-rolled OIDC client (today's `AuthContext`) is where
  the loop incidents came from, and the library does discovery, the authorization URL, callback
  validation (RFC 9207 `iss` included), the code exchange, refresh and the end-session URL with
  no dependencies of its own.
- **Q14. CSP details.** *Recommendation:* `style-src 'self' 'unsafe-inline'` (style elements that
  Radix and sonner insert), no `'unsafe-eval'` anywhere (zod `jitless`, precompiled validators),
  and Trusted Types (`require-trusted-types-for 'script'`) in Phase 2 once the libraries are
  checked against it. **Decided (review 2026-11-01): accepted, amended by finding 7.**
  - Enforce `require-trusted-types-for 'script'` in Phase 1: the libraries are picked now and
    the code base is new, so this is the cheap moment. A `default` policy passes exactly the
    known static style strings and throws on anything else (Security headers).
  - Add `Cross-Origin-Opener-Policy: same-origin` and set `Referrer-Policy: no-referrer`; the
    callback exchanges the code and replaces the URL before any boot load.
  - `shell/security.spec.ts` opens a dialog, a delete confirmation, the reference combobox and
    a toast under the CSP: the components that insert styles on the core pages. No Phase 1
    page uses the Select primitive (its controls are native selects), so Select is checked by
    the Ladle run under the same CSP (Catalog v0).
  - The reviewer's optional `script-src` restricted to `{origin}/ui/shell/assets/` is not
    taken: it needs a second placeholder, and spec 10 allows only `{issuerOrigin}` (X15).
    Revisit when kn-files serves user files on the Kelta origin (Phase 2).
- **Q15. A TypeScript CI template.** The org template is Rust-only. *Recommendation:*
  `kn-dev/.github/workflows/ts-ci.yml`, the same shape as `rust-ci.yml` (§8). **Decided (review
  2026-11-01): accepted.**
- **Q16. Descriptors in Phase 1?** *Recommendation:* no. Catalog v0 is typed props, stories and
  tests; JSON-Schema descriptors arrive with the view runtime (catalog v1, Phase 2), when
  something reads them. **Decided (review 2026-11-01): accepted.**
- **Q17. Signing in the UI suite.** *Recommendation:* a setup project signs in once through
  kn-identity's form (`#username`, `#password`, `#submit`) and saves Playwright's storage state;
  no direct-login token injection and no test writing the shell's token format. The real sign-in
  path is then exercised on every run. **Decided (review 2026-11-01): accepted.** The saved
  state now also holds the refresh cookie, so no shared context may refresh (the drafts'
  README, "One run, one access-token lifetime").
- **Q18. Visual tests.** *Recommendation:* Playwright screenshots of every Ladle story in the
  pinned Playwright image on `kn-runner`, light and dark, a 0.1 % pixel tolerance, baselines in
  the repo, updated only in a PR that says why. **Decided (review 2026-11-01): accepted,
  amended by finding 22:** six states × two themes for every component is hundreds of
  baselines that Phase 2's `ui-themes` would churn. A story per state the component has; visual
  snapshots for the token sheet and the five blocks, light and dark; axe on every story. The
  tolerance, the image and the baseline rule stay.
- **Q19. Who builds `ui-routes` in kn-core.** *Recommendation:* this slice, as package data plus
  its migration (spec 03 Q2 allows a read-only collection "the shell needs earlier"); Phase 2's
  routes slice adds the validator hook and lifts `readOnly`. **Decided (review 2026-11-01):
  accepted.**
- **Q20. A mistyped workspace URL.** The edge answers `404 TENANT_NOT_FOUND` as JSON before any
  route matches, so a browser shows JSON. *Recommendation:* accept in Phase 1; in Phase 2 the
  edge renders its own errors as a minimal HTML page when the request is a navigation
  (`Sec-Fetch-Mode: navigate`), one generic edge feature that also covers a suspended tenant
  and `503`. **Decided (review 2026-11-01): accepted.** (finding 11) The chooser and the
  switcher check a slug before they navigate, so their own flow never lands on the JSON.

### Contradictions with other specs

- **X1. Spec 10: upstreams and profiles.** Spec 10 maps only `kn-core` and `kn-identity` and
  refuses any other upstream name; its seeded `edge.response-headers` has `api` and `identity`.
  *Recommendation:* spec 10 adds the upstream `kn-shell` with the bootstrap value
  `KN_SHELL_URL` and the `shell` profile of §Security headers to the seed. (review 2026-11-01,
  finding 18; replaces "required in both topologies") `KN_SHELL_URL` is optional in both
  topologies: when it is unset, the routes that target `kn-shell` answer the edge's `503`
  `SERVICE_UNAVAILABLE`, and the edge is ready without it. Applied to spec 10 in this review's
  PR.
- **X2. Spec 10 R15: `GET /`.** Spec 10 serves `/` as JSON from an edge handler. With Q2,
  `kn-edge.routes.json` drops `/` and `kn-shell.routes.json` declares it; `/robots.txt` stays the
  edge's. (review 2026-11-01) Applied to spec 10 in this review's PR. Without `KN_SHELL_URL`,
  `GET /` answers `503` like every shell route (X1).
- **X3. Spec 10's handoff "the shell's own origin goes into `edge.cors.allowed-origin-patterns`".**
  (review 2026-11-01, finding 1; replaces "Not needed: one origin") A same-origin install needs
  no CORS entry. An install with a separate issuer origin needs the app origin in
  `identity.cors.allowed-origins` (discovery, token, revocation, userinfo, password change, the
  claim-link mint). `edge.cors.allowed-origin-patterns` stays `[]`: the shell's API calls are
  same-origin. Spec 10's handoff line is corrected in this review's PR.
- **X4. Spec 09a's SPA client seed.** Its redirect origin and `identity.cors.allowed-origins` are
  only `http://localhost:5173`. (review 2026-11-01, finding 8; replaces "the seed lists the dev
  stack's edge origin too", which would ship dev origins to every production install)
  *Recommendation:* the shipped seed is unchanged. The dev stack's and the gate's setup step
  writes their origins to the SPA client's `redirectUris` and to
  `identity.cors.allowed-origins` (the dev stack: `http://localhost:8080/auth/callback` and
  `http://localhost:8080`; the gate's split topology: `http://app.localhost:<port>`, the
  issuer on `http://auth.app.localhost:<port>`). The dev stack sets `KELTA_AUTH_ISSUER_URI`
  to `http://localhost:8080/auth` for kn, kn-identity and kn-shell, so sign-in there is
  same-origin. Applied to spec 09a in this review's PR.
- **X5. Spec 09a has no end-session.** The logout gate case needs 09b's `end_session_endpoint`
  and its post-logout rule (`redirect-origin`, accepting `/{slug}/login?logged_out=true`). Not a
  conflict with the 09b draft; a dependency (A1).
- **X6. Spec 03's `field-types` records.** The `renderer` field is "UI control key (slice 11
  catalog)" but has no values. *Recommendation:* core's package sets the keys of §Field
  controls; a kn-core test checks every Phase 1 type has one.
- **X7. Spec 03 Q2 lists what ships in the Phase 1 package.** It gains `ui-routes` and
  `ui-setup-categories` (read-only) and their records files (Q19).
- **X8. Inventory: UI routes owned by other Phase 1 rows.** `core.identity-data.users` owns
  `/users` and `/users/:id`; `core.tenancy.tenants` owns `/tenants`;
  `core.settings.tenant-settings` owns `/map-settings`. *Recommendation:* `/users` is served in
  Phase 1 by generic blocks (C19); `/tenants` and `/map-settings` move to Phase 2 (§4); the
  rows' `ui-route:` entries say so.
- **X9. Spec 06 R27** (missing collection allowed, missing field visible, a permission held only
  when `true`): kept as is; no conflict.
- **X10. `specs/p1/README.md` row 11** depends on "08, 10". It also needs 03 (the package), 04
  (`/api/me/settings`), 06 (`/api/me/*`, the tenant view), 07 (the collections API) and 09a
  (sign-in); the logout case needs 09b. *Recommendation:* the row lists them. (review
  2026-11-01) Applied: "03, 04, 06, 07, 08, 09a, 09b, 10".
- **X11. ROADMAP "runtime config from `/config.json`"** becomes `/ui/shell/config.json`, under
  the shell's reserved prefix (C2).
- **X12. ROADMAP "Edge pushes [route changes] to connected shells"** is Phase 2; nothing in
  Phase 1 changes routes (read-only).
- **X13. Spec 01 and the agent guide: "every service in one process".** The all-in-one `kn` does
  not contain the shell; both topologies run the `kn-shell` image beside it. *Recommendation:*
  spec 01 and the agent guide's `kn/` section say "every service in one process, plus the
  shell's static image".
- **X14. Spec 09b's handoff gives slice 11 a password-change page** (09b P2, a product decision
  there). *Recommendation:* if Craig accepts P2, this slice seeds `core.account.password` and
  builds `shell.change-password` (C22); if not, neither ships and the user menu has no entry.
  Its Kelta Next case is drafted with 09b's answer, not here.
- **X15. Spec 10: a placeholder in profile values.** (review 2026-11-01, finding 1) The `shell`
  CSP names the issuer origin, which differs per install. *Recommendation:* a value of
  `edge.response-headers` may contain the single placeholder `{issuerOrigin}` (the `shell` CSP
  uses it twice: `connect-src` and `form-action`), which the edge replaces, every occurrence,
  with the origin of its `KELTA_AUTH_ISSUER_URI` when it loads the setting. The
  setting's validation refuses any other `{…}` placeholder. Applied to spec 10 in this review's
  PR.
- **X16. Spec 09b: the refresh cookie.** (review 2026-11-01, finding 2; Q11) *Recommendation:* a
  client flag `refreshTokenCookie` (default `false`; the seeded SPA client `true`). For such a
  client kn-identity:
  - on code redemption and on refresh, sets `__Secure-kn_rt` (`HttpOnly`, `Secure`,
    `SameSite=Strict`, `Path=<tenant issuer path>/oauth2/`, `Max-Age` up to the token's
    refresh expiry; on an `http` loopback issuer `kn_rt` without `Secure`, as 09a's session
    cookie drops its prefix there), leaves `refresh_token` out of the body and sends
    `refresh_expires_in`;
  - on refresh, reads the refresh token from the cookie only; on revoke, from the cookie when
    no `token` is sent (an access token in `token` still works). A refresh token in the body
    is refused (`400` `invalid_request`), so it never travels where script can see it;
  - clears the cookie when reuse detection revokes the family, on any refresh that answers
    `invalid_grant`, on a revoke that read it, and on end-session under the condition that
    clears the session cookie (spec 09b finding 12). A cookie left behind is dead: end-session
    revoked its grant (09b C6);
  - requires an `Origin` on every token and revocation request of the client that is the
    issuer's own origin or listed in `identity.cors.allowed-origins`, and answers CORS with
    `Access-Control-Allow-Credentials: true` for the listed origins only.
  Applied to spec 09b in this review's PR, after spec 09b's own review merged (09b "Refresh
  cookie", C19).
- **X17. Spec 09a: same-site issuer and the SPA client.** (review 2026-11-01, findings 1, 2 and
  8) *Recommendation:* Topology 2 adds the deployment rule "the issuer base's origin is
  same-site with the app origin (sibling subdomains of one registrable domain)": the refresh
  cookie is `SameSite=Strict`, so a cross-site issuer cannot refresh and its users sign in
  every hour. The seeded SPA client gets `refreshTokenCookie: true`. Applied to spec 09a in this
  review's PR.
- **X18. Spec 04 appendix: `ui.http.timeout-ms`.** (review 2026-11-01, finding 16) The setting
  is new in this slice (Settings). *Recommendation:* spec 04's appendix gains its row (integer
  1 000–120 000, default 30 000, scopes P T, exposure `client`, owner `core`), the way spec 10
  listed its own rows (spec 10 X5). Spec 04 is not edited here; the row lands with this
  slice's build.
- **X19. Spec 10: RFC 8414's path-inserted metadata URL.** (review 2026-11-01) Spec 09a C29 and
  its handoff ask the edge to route
  `{origin}/.well-known/oauth-authorization-server{issuer base path}/{slug}` to kn-identity's
  `/{slug}/.well-known/oauth-authorization-server`, after resolving the slug; spec 10's review
  left it out. *Recommendation:* spec 10's base matching recognises that prefix and forwards
  the appended form. Applied to spec 10 in this review's PR.
- **X20. Specs 09a and 10: CORS on the claim-link mint.** (review 2026-11-01, finding 19) The
  users page mints a sign-in link with `POST {issuerBase}/{slug}/claim-links` and a bearer
  token. With the issuer on its own origin that is a cross-origin call with `Authorization`.
  Spec 10's route has the default `cors` `edge` (whose seeded origins are `[]`), and spec 09a
  answers CORS only on discovery, JWKS, token and userinfo. *Recommendation:* the mint route
  gets `cors` `upstream`, and kn-identity answers CORS on it like userinfo (no credentials).
  Applied to specs 09a and 10 in this review's PR.
- **X21. ROADMAP Phase 1 gate: PAT.** Spec 10 Q1 (decided 2026-11-01) moved PATs and their
  `@contract` rows to Phase 2, and left the ROADMAP's gate line to Craig. (review 2026-11-01)
  Applied under Craig's delegation: the Phase 1 gate line drops PAT, and the Phase 2 gate lists
  the PAT `@contract` rows.
- **X22. Agent guide rule 10.** (review 2026-11-01, finding 4; Q6) Rule 10's security paths gain
  kn-shell `src/auth/**`, `src/boot/**`, `index.html`, the entrypoint and `nginx.conf`, the
  runtime dependency manifests of kn-shell and kn-sdk-web, and kn-sdk-web
  `packages/sdk/src/http/**`. Applied in this review's PR.

## 6. Test map

Kelta Next suites are in `acceptance/ui/` (drafts in `acceptance-drafts/p1-11/kn/ui/`).
No UI case is `@contract` (Q5). Unit and component tests live in kn-shell (Vitest, `src/**`),
kn-sdk-web (Vitest + Testing Library + msw; Ladle stories with axe, and screenshots of the token
sheet and the blocks) and kn-core (Rust, the package checks). (review 2026-11-01, finding 23)
The riskiest rules (the loop guard after Ready, boot failures, sign-out across tabs, where the
token goes, the issuer on its own origin, the callback checks) each have a named test below.

### Gate cases (the 35) and what makes each pass

Every case needs the shell's boot path: slices 03 (package, generic CRUD of `ui-routes`), 04
(`/api/me/settings`), 06 (`/api/me/*`, the tenant view), 08 (the JSON:API), 09a (sign-in), 10
(edge) and 11. The last column lists what each case needs beyond that.

| # | Case (`acceptance/ui/…`) | Beyond the boot path |
|---|---|---|
| 1 | `auth/login.spec.ts › Login Page › displays error message on failed login` | — |
| 2 | `auth/login.spec.ts › Login Page › shows provider buttons on login page` | — |
| 3 | `auth/logout.spec.ts › Logout › Sign out ends the session; protected pages then require login` | 09b (end-session) |
| 4 | `auth/unauthorized.spec.ts › Unauthorized Page › renders the access-denied page for a signed-in user` | — |
| 5 | `auth/unauthorized.spec.ts › Unauthorized Page › Go to Dashboard leaves the page for the tenant's app` | — |
| 6 | `auth/unauthorized.spec.ts › Unauthorized Page › Go Back returns to the previous page` | — |
| 7 | `auth/real-sign-in.spec.ts › Real sign-in › signs in through kelta-auth's form and stays signed in` | — |
| 8 | `auth/workspaces.spec.ts › Workspace sessions › a new tab reuses the signed-in session` | — |
| 9 | `auth/workspaces.spec.ts › Workspace sessions › the user menu offers other remembered workspaces and marks live sessions` | — |
| 10–16 | `admin/collections-crud.spec.ts › Collections CRUD › displays collections list page`, `› shows collections table with data`, `› filters collections by name`, `› filters collections by status`, `› sorts collections by name`, `› navigates to collection detail on row click`, `› deletes a collection with confirmation dialog` | 07 |
| 17–22 | `admin/collection-wizard.spec.ts › Collection Wizard › opens collection creation wizard`, `› progresses through wizard steps`, `› can select a template on fields step`, `› fills in basic collection info`, `› can add fields in wizard`, `› completes wizard and creates collection` | 07 (`_define`) |
| 23–25 | `admin/collection-fields.spec.ts › Collection Fields › displays fields on collection detail page`, `› shows field types correctly`, `› navigates to collection detail from collections list` | 07 |
| 26–30 | `end-user/record-crud.spec.ts › Record CRUD › creates a new record via form`, `› views record detail page`, `› edits an existing record`, `› inline field edit commits and stays on the detail page`, `› deletes a record with confirmation` | 07 |
| 31–35 | `end-user/record-list.spec.ts › Record List › displays record list for a collection`, `› shows data table with records`, `› can search records`, `› can sort by column`, `› shows pagination for large datasets` | 07 |

### Rules and changes

| Rule | Test | Where |
|---|---|---|
| R1 | `shell/routes.spec.ts › every seeded route renders under the workspace slug`; `boot/tenant.test.ts › the slug is the first path segment` | Kelta Next; kn-shell unit |
| R2 | `shell/routes.spec.ts › the workspace root and /app open the app home`; gate 5 | Kelta Next |
| R3 | `shell/routes.spec.ts › an unknown path shows the not-found page` | Kelta Next |
| R4 | gate 4–6; `auth/unauthorized.spec.ts › a page the user may not open shows access denied in place` (`MEMBER_*`); (review 2026-11-01, finding 10) `auth/bootstrap.spec.ts › a user without API_ACCESS sees access denied, not sign-in` (`UI_NO_API_*`, spec 06's Minimum Access profile) | Kelta Next |
| R5 | `auth/real-sign-in.spec.ts › sign-in returns to the page that asked for it` | Kelta Next |
| R6 | gate 2; `auth/login.spec.ts › the login page starts sign-in at once when not signed out` | Kelta Next |
| R7 | gate 1; (review 2026-11-01, finding 5) `auth/login.test.ts › an error code shows its fixed message, never error_description`, `› an unknown code shows the generic message` | Kelta Next; kn-shell unit |
| R8 | `auth/pkce.test.ts › S256 challenge of a 64-character verifier`, `› state and nonce are 32 random bytes`; `auth/login.test.ts › authorize URL carries the expected parameters`, `› prompt=login after sign-out`, (finding 5) `› the transaction names its slug and issuer`; `auth/bootstrap.spec.ts › the authorize request uses the tenant issuer and the tenant callback` | kn-shell unit; Kelta Next |
| R9 | `auth/callback.test.ts › a code is exchanged once`, `› a state mismatch ends on the login page`, `› an ID token with another iss, aud or nonce is refused`, `› the return path stays inside the workspace`; (review 2026-11-01, finding 5) `› an iss parameter other than the tenant issuer is refused`, `› a missing iss parameter is refused`, `› a callback for another workspace's transaction is refused`, `› the return path never points at the login page or the callback`, `› an absolute or protocol-relative return path becomes the app home`; (finding 7) `› the URL is replaced before any boot load` | kn-shell unit |
| R10 | gate 8; `auth/storage.test.ts › one key per workspace`, (review 2026-11-01, finding 2) `› the stored session holds no refresh token` | Kelta Next; kn-shell unit |
| R11 | `auth/refresh.test.ts › refreshes 30 s before expiry under the lock`, (review 2026-11-01, finding 2) `› re-reads the access token after taking the lock`, `› sends no refresh token and includes credentials`, `› stores refreshExpiresAt from refresh_expires_in`, `› only 401 and invalid_grant end the session`, (finding 16) `› a 401 request is retried once after a refresh`; (finding 14) `auth/refresh.spec.ts › a session survives its access token's expiry` (`runsWhen('09b')`; the case moves its own `expiresAt`, no short-lived stack) | kn-shell unit; Kelta Next |
| R12 | gate 3; (review 2026-11-01, finding 6) `auth/logout.spec.ts › sign-out removes the workspace's session and keeps server recents` ((spec 09b alignment) end-session is reached by one `POST` with the hint in the body), `› another tab of the workspace shows the login page`; `auth/logout.test.ts › sign-out clears the workspace's keys, then sets the flag`, `› a successful sign-in clears the flag`, (spec 09b alignment) `› sign-out posts a form built with DOM methods` | Kelta Next; kn-shell unit |
| R13 | `auth/bootstrap.spec.ts › no authenticated request before sign-in`, `› a stale session leads to one sign-in, not a loop`, `› a 401 on every signed-in call stops after one trip to the provider`, (review 2026-11-01, finding 9) `› a 401 on a page call after Ready stops after a bounded number of trips`; `boot/machine.test.ts › pre-sign-in requests never carry Authorization`, (finding 9) `› a 401 before a session shows bootstrap-error`; (finding 9) `auth/loopGuard.test.ts › Ready does not reset the budget`, `› a third trip in 5 minutes is refused`, `› trips older than 5 minutes age out`, `› a manual trip is always allowed`, `› a session removed by another tab does not trip` | Kelta Next; kn-shell unit |
| R14 | gate 9; `workspaces/recent.test.ts › at most 8 workspaces and 5 users, no tokens`, (review 2026-11-01, finding 2) `› Signed in reads refreshExpiresAt or an unexpired access token`, (finding 6) `› Forget removes the workspace and its users` | Kelta Next; kn-shell unit |
| R15 | gate 3, 9 | Kelta Next |
| R16 | `auth/workspaces.spec.ts › the bare origin lists remembered workspaces`, (review 2026-11-01, finding 11) `› a mistyped workspace shows not found in the chooser`; `workspaces/slugCheck.test.ts › a bad pattern is refused without a call`, `› 404 shows not found and stays` | Kelta Next (Q2); kn-shell unit |
| R17 | gate 10–16 (with the blocks' default ids, finding 15) | Kelta Next |
| R18 | gate 17–22; `admin/collection-wizard.spec.ts › a refused definition shows each error at its field`, (review 2026-11-01, finding 20) `› the display field is sent in _define`; (finding 16) `wizard/steps.test.tsx › a server error never disables Next` | Kelta Next; kn-shell unit |
| R19 | gate 23–25; `admin/collection-fields.spec.ts › adds a field from the detail page`, `› name and type are locked when editing a field` | Kelta Next |
| R20 | gate 31–35; `RecordList.test.tsx › sorts on the server`, `› searches the display field`, `› pages with the setting's size`, (review 2026-11-01, finding 20) `› without a display field, search matches id by eq` | Kelta Next; kn-sdk-web component |
| R21 | gate 26, 28; `RecordForm.test.tsx › maps source.pointer to its field`, `› mirrors required, maxLength and pattern`, (review 2026-11-01, finding 20) `› fieldControls filter narrows a reference control` | Kelta Next; kn-sdk-web component |
| R22 | gate 27, 30; (review 2026-11-01, finding 20) `RecordDetail.test.tsx › falls back to id without a display field` | Kelta Next; kn-sdk-web component |
| R23 | gate 29; `RecordDetail.test.tsx › inline edit sends one field with If-Match`, `› Escape cancels` | Kelta Next; kn-sdk-web component |
| R24 | `end-user/record-crud.spec.ts › a concurrent edit opens the conflict prompt`; `RecordForm.test.tsx › STALE_WRITE keeps the edits and opens the prompt` | Kelta Next; kn-sdk-web component |
| R25 | `FieldValue.test.tsx › empty values render an em dash` | kn-sdk-web component |
| R26 | `shell/setup-hub.spec.ts` (the 9 cases of KAUI `admin/setup/setup-home.spec.ts`, ported) | Kelta Next |
| R27 | `shell/resource-browser.spec.ts` (the 9 cases of KAUI `admin/building/resource-browser*.spec.ts`, ported) | Kelta Next |
| R28 | `end-user/home-nav.spec.ts › displays end-user home page`, `› shows quick create section`, `› shows recent records section`, `› shows top navigation bar`, `› shows user menu or avatar button`, `› navigates between collections`, `› shows collection tabs in nav`; (review 2026-11-01, finding 6) `home/recent.test.ts › stores collection and id only`, `› drops an entry that answers 404 or 403` | Kelta Next; kn-shell unit |
| R29 | `shell/errors.spec.ts › a failing list shows error-message with the request id and Retry`; every page object's `waitForContentReady`; (review 2026-11-01, finding 10) `auth/bootstrap.spec.ts › TENANT_NOT_FOUND during boot shows workspace not available, no trip`, `› an invalid refresh token at boot leads to one sign-in`, `› a refresh 503 at boot shows retry`, `› discovery 503 on the login page shows retry, no trip`; `boot/machine.test.ts › at most 3 automatic retries, Retry-After capped at 10 s` | Kelta Next; kn-shell unit |
| R30 | `ConfirmDialog.test.tsx › uses role alertdialog`; gate 16, 30 | kn-sdk-web component; Kelta Next |
| R31 | `theme/mode.test.ts › system, light and dark; choice kept` | kn-shell unit |
| R32 | `shell/a11y.spec.ts › core pages have no serious or critical axe violations`, `› the skip link moves focus to main`, `› a route change moves focus to the heading`; `tokens.test.ts › every token pair meets AA contrast`; axe on every Ladle story | Kelta Next; kn-sdk-web |
| C1 | `shell/routes.spec.ts › every enabled seeded route renders without the unknown-component placeholder`, `› route rows are read-only`; `router/build.test.ts › static segments rank above parameters`, `› an unknown component renders the placeholder`, `› a redirect resolves by name`, `› a missing permission renders access denied`, (review 2026-11-01, finding 17) `› any listed permission opens the route`; (finding 23) `ui_routes::tests::names_unique`, `::paths_follow_grammar`, `::no_two_enabled_rows_share_a_pattern`, `::redirect_and_category_targets_exist`, `::permissions_are_known`, (finding 17) `::setup_routes_carry_a_permission`, `::setup_routes_are_hub_entries_or_listed` | Kelta Next; kn-shell unit; kn-core unit |
| C2 | `shell/security.spec.ts › config.json is served and matches its schema`, `› the shell calls the API on its own origin`; `config/entrypoint.test.sh › an invalid issuer base stops the container`; (review 2026-11-01, finding 12) `shell/security.spec.ts › a failed entry script shows the static notice` | Kelta Next; kn-shell image test |
| C3, C25 | `shell/security.spec.ts › the shell carries the shell profile` ((review 2026-11-01, findings 1 and 7) `connect-src` and (spec 09b alignment) `form-action` name the issuer origin, Trusted Types, `no-referrer`, COOP), `› pages run with no CSP violation` ((finding 7) it opens the field dialog, a delete confirmation, the reference combobox and a toast; Select through the Ladle run below), (finding 1) `› sign-in works with the issuer on its own origin` (the gate's split topology); (finding 7) `boot/trustedTypes.test.ts › the default policy passes the listed styles and throws on anything else`; every Ladle story under the `shell` CSP (`stories.csp.spec.ts › no story violates the shell CSP`) | Kelta Next; kn-shell unit; kn-sdk-web |
| C4 | `auth/bootstrap.spec.ts › no authenticated request before sign-in` (also lists every pre-sign-in request) | Kelta Next |
| C5 | see R13 | — |
| C6 | `router/build.test.ts › a missing permission renders access denied`; `boot/machine.test.ts › a failed permissions load stops boot` | kn-shell unit |
| C7 | `shell/setup-hub.spec.ts › every hub entry is a route row the user may open` | Kelta Next |
| C8 | gate 12–14; `admin/collections-crud.spec.ts › filters run on the server` | Kelta Next |
| C9 | gate 18, 22 | Kelta Next |
| C10 | gate 29 | Kelta Next |
| C11 | `workspaces/recent.test.ts › no slug is special` | kn-shell unit |
| C12 | gate 2 (one button) | Kelta Next |
| C13 | `admin/collections-crud.spec.ts › deleting a collection with records asks again with the count`; `ConfirmDialog.test.tsx › CONFIRMATION_REQUIRED asks again and retries with force` | Kelta Next; kn-sdk-web component |
| C14 | `theme/apply.test.ts › a token map is applied through CSSOM`, `› no style element is inserted` | kn-shell unit |
| C15 | `i18n/messages.test.ts › every key used has an English message`, (review 2026-11-01, finding 16) `› plural forms use Intl.PluralRules` | kn-shell and kn-sdk-web unit |
| C16 | `shell/security.spec.ts › assets are immutable, index.html is not cached`, `› a missing asset is 404`; `boot/chunk.test.ts › a failed lazy import reloads once` | Kelta Next; kn-shell unit |
| C17 | `auth/bootstrap.spec.ts › a 503 during boot shows retry, not sign-in`; `client.test.ts › every call has a timeout`, `› 503 is retried at most 3 times for reads, never for writes` | Kelta Next; kn-sdk-web unit |
| C18 | `shell/errors.spec.ts › a failing list shows error-message with the request id and Retry` | Kelta Next |
| C19 | `shell/routes.spec.ts › the users pages list and open users`; (review 2026-11-01, finding 19) `shell/users.spec.ts › an admin creates a user and gets a sign-in link`; `account/signInLink.test.tsx › the link is shown once and never stored` | Kelta Next; kn-shell unit |
| C20 | see R16 | — |
| C21 | `auth/bootstrap.spec.ts › a stored session of another issuer is discarded`; `auth/storage.test.ts › discards a session whose iss differs` | Kelta Next; kn-shell unit |
| C22 | `account/changePassword.test.tsx › maps a wrong current password to its field`, `› 204 keeps the session`; `acceptance/ui/auth/password.spec.ts › changing the password keeps this session` (with 09b P2, drafted then) | kn-shell unit; Kelta Next |
| C23 | (review 2026-11-01, finding 2) `auth/refresh.spec.ts › the refresh token is an HttpOnly cookie, never in storage` (`runsWhen('09b')`); see R10, R11; spec 09b's own tests of the cookie (X16) | Kelta Next |
| C24 | (review 2026-11-01, finding 17) `auth/unauthorized.spec.ts › a page the user may not open shows access denied in place` (it also opens `/resources`); `ui_routes::tests::setup_routes_carry_a_permission` | Kelta Next; kn-core unit |
| HTTP client | (review 2026-11-01, finding 3) `client.test.ts › an absolute or foreign-slug URL is refused before fetch`, `› a links.next on another origin is refused`, `› a path outside /api/ is refused`; `auth/issuerClient.test.ts › Authorization goes only to the password-change and claim-link paths`, `› credentials are included only on the token and revocation endpoints` | kn-sdk-web unit; kn-shell unit |
| X6 | `package::tests::every_phase1_field_type_has_a_catalog_renderer` | kn-core unit |

(review 2026-11-01, finding 16; was "The UI router goldens", a name the Phase 1 gate uses for
spec 08's API goldens) The **route-tree table test** is `router/build.test.ts`: it builds the
tree from a fixture copy of core's seed (`test/fixtures/ui-routes.json`) and compares the
matched route name for a table of paths (`/collections/new` → `core.collections.new`,
`/collections/<uuid>` → `core.collections.detail`, `/users/new` → `core.users.new`,
`/app/o/x/new` → `core.app.record-new`, …). `shell/routes.spec.ts` covers the real seed end to
end.

## 7. Contracts touched

kn-protocol:
- `schemas/ui/ui-route.v1.json` (new): the attributes of a `ui-routes` record (the field table
  above; (review 2026-11-01, finding 17) `permissions` an array of at most 10 names), with
  examples (every seeded row).
- `schemas/ui/ui-route-target.v1.json` (new): `{kind: "component", ref, params?}` or
  `{kind: "redirect", ref, params?}`; `ref` ≤ 100; `params` an object whose values are JSON or
  `{"$route": "<parameter>"}` at any depth (the record blocks' `actions` and `fieldControls`
  are params, review 2026-11-01).
- `schemas/ui/ui-setup-category.v1.json` (new).
- `schemas/ui/shell-config.v1.json` (new): `{issuerBase, clientId, version}`, all required.
- `packages/system-modules/kn-shell.routes.json` (new): the three routes of §Serving, against
  spec 10's `edge-route.v1.json`.
- `packages/system-modules/kn-edge.routes.json` (spec 10): without `/` (X2).
- (review 2026-11-01) Spec 10's contracts: `edge-route.v1.json`'s `target.service` enum gains
  `kn-shell` (X1); the `edge.response-headers` schema allows the one placeholder
  `{issuerOrigin}` in a value (X15); `kn-identity.routes.json`'s mint route gets `cors`
  `upstream` (X20), and its RFC 8414 metadata route is declared (X19).
- (review 2026-11-01) Spec 09b's contracts: the client field `refreshTokenCookie`, and the
  token response's `refresh_expires_in` for such a client (X16).
- `packages/protocol` (new, `@kn/protocol`): TypeScript types generated from the schemas above,
  spec 08's record document and error envelope, spec 06's `/api/me/*` answers, spec 04's
  `/api/me/settings` answer and (review 2026-11-01, finding 19) spec 09a's claim-link answer.
  Published to GitHub Packages (Q10). The schema `examples` are validated by
  `npm run validate`.

No new HTTP endpoint: `ui-routes` and `ui-setup-categories` use spec 03's generic CRUD. No new
NATS subject; the generic config broadcast covers both collections.

kn-core's package (spec 03 format): `collections/ui-routes.json`,
`collections/ui-setup-categories.json`, `records/ui-routes.json`,
`records/ui-setup-categories.json`; `records/field-types.json` gains `renderer` values (X6).

## 8. Docs to update

**New repos.** Create both private, the same way as the existing `kn-*` repos (kn-core's settings
and ruleset, read 2026-11-01):

```bash
# For each of kn-sdk-web and kn-shell (on this machine; gh is authenticated as cklinker):
gh repo create kelta-io/<repo> --private --description "<one line>"
gh api -X PATCH repos/kelta-io/<repo> -F allow_auto_merge=true -F delete_branch_on_merge=true
gh api -X POST repos/kelta-io/<repo>/rulesets --input protect-main.json
```

`protect-main.json` mirrors kn-core's `protect-main`: target the default branch; rules
`deletion`, `non_fast_forward`, `pull_request` (0 approvals), `required_status_checks` with
`ci / Quality Gate` (GitHub Actions). kn-sdk-web gets the MIT `LICENSE` (ROADMAP Repos); kn-shell's
license follows the open question for core. (review 2026-11-01, finding 4; Q6 as decided) Both
repos add `CODEOWNERS` with Craig on the security paths, and their PRs follow agent guide
rule 10 like the other security repos' (Craig's review, never auto-merged):
- kn-shell: `src/auth/**`, `src/boot/**`, `index.html`, `docker/entrypoint.sh`, `nginx.conf`,
  `package.json`, `pnpm-lock.yaml`;
- kn-sdk-web: `packages/sdk/src/http/**`, every `package.json`, `pnpm-lock.yaml`.

Each repo gets `CLAUDE.md` (linking `kn-dev/CLAUDE.md`, its package map, commands, test layout
and the security paths above), `.claude/docs/` (architecture, testing, playbooks) and a
`/verify` skill (Biome, tsc, Vitest, build, and for kn-sdk-web the Ladle checks), and
`renovate.json` from kn-dev's config with (finding 4) runtime `dependencies` never automerged,
`minimumReleaseAge: "7 days"` on npm updates, and kn-shell's `@kn/*` bumps unmerged until
reviewed. `pnpm-workspace.yaml` (or `package.json`) sets `onlyBuiltDependencies: []`.

**kn-dev:**
- `.github/workflows/ts-ci.yml` (new), called as
  `uses: kelta-io/kn-dev/.github/workflows/ts-ci.yml@main` with `secrets: inherit`:
  - Inputs: `working-directory` (default `.`), `paths` (regex of changed paths that run the
    jobs), `browser` (run Playwright: Ladle stories and axe), `publish` (on a `v*` tag publish
    the workspace's packages to GitHub Packages), `image` (on a `v*` tag build and push the
    image).
  - Jobs on `kn-runner`, each with a timeout: `Changes`; `TypeScript` (`pnpm install
    --frozen-lockfile`, `biome ci`, `tsc -b --noEmit`, `vitest run --coverage`, `pnpm -r build`,
    the path-literal check of §Router, `pnpm audit --prod --audit-level high`); `Browser`
    (Playwright in its pinned image); `Release` (tags only); `Quality Gate` (the same rule as
    `rust-ci.yml`: a skipped job passes, a failed or cancelled job fails).
  - `ci-template-selftest.yml` covers it (actionlint, the timeout rule, the gate logic).
- `CLAUDE.md` CI section: the TypeScript template next to the Rust one; the `kn/` section (X13).
  (review 2026-11-01, finding 4) Rule 10's security paths (X22): applied in this review's PR.
- `compose.yaml`: a `kn-shell` service (the pinned image, or a build of a local `../kn-shell`
  checkout), `KELTA_AUTH_ISSUER_URI=http://localhost:${KN_DEV_HTTP_PORT:-8080}/auth` and
  `KN_SHELL_URL=http://kn-shell:8080` for `kn`; the `kn` wiring maps `kn-shell` (X1). (review
  2026-11-01, finding 8) The dev stack's setup step writes `http://localhost:8080` to the SPA
  client's redirect URIs and `identity.cors.allowed-origins` (X4).
- (review 2026-11-01, finding 1) The gate's split topology (slice 12): the app on
  `http://app.localhost:<port>`, `KELTA_AUTH_ISSUER_URI=http://auth.app.localhost:<port>` for
  kn-core, kn-identity, kn-edge and kn-shell, and its setup step writes the app origin to the
  SPA client and `identity.cors.allowed-origins`.
- `distribution.yaml`: the kn-shell image and the `@kn/*` package versions.
- `specs/p1/README.md` row 11: this spec's status; the dependency list (X10). (review
  2026-11-01) Done in this review's PR.
- `ROADMAP.md`: the Phase 1 gate drops PAT, and the Phase 2 gate lists the PAT `@contract`
  rows (X21). (review 2026-11-01) Done in this review's PR.
- (review 2026-11-01) Specs 09a, 09b and 10, each change marked "(spec 11 review 2026-11-01)"
  there, and the p1-09b and p1-10 drafts they touch: done in this review's PR (X1–X4, X15–X17,
  X19, X20). It also lets 09a's redirect-URI validator take `http` on `*.localhost`, which the
  gate's split topology needs. Specs 01, 03, 04 and 06 change with the builds their X items
  name (X6, X7, X9, X13, X18).
- `inventory/features.yaml`: the seven rows of §1 turn green when built; X8's `ui-route:`
  notes.

**kn-core:** `docs/` gains the `ui-routes` and `ui-setup-categories` collections (fields, seed,
package checks) and the renderer keys.

**kn-edge:** `CLAUDE.md` / docs: the `kn-shell` upstream, optional (X1), the `shell` profile
and its `{issuerOrigin}` placeholder (X2, X15).

**kn-identity:** (review 2026-11-01) `docs/`: the refresh cookie and the same-site rule (X16,
X17), with slice 09b's build.

**kn-acceptance:** `acceptance/ui/README.md` (the suite, its environment, the sign-in setup, the
differences from `ui/`), `@axe-core/playwright` as a dev dependency, the `kn/ui` Playwright
project. (review 2026-11-01) The drafts in `acceptance-drafts/p1-11/` follow this review.

**This spec:** the status line when reviewed, built and verified.

## 9. As built (build 2026-11-01)

What was built (security PRs merged after Craig's review, the rest auto-merged):

1. kelta-io/kn-protocol#16 (merged): the UI schemas (`schemas/ui/ui-route.v1.schema.json`,
   `ui-route-target.v1.schema.json`, `ui-setup-category.v1.schema.json`,
   `shell-config.v1.schema.json`), `packages/system-modules/kn-shell.routes.json`, the `shell`
   header profile, and `packages/protocol` (`@kn/protocol`, generated types). #18 (merged): the
   collection schema's new members (item 7).
2. kelta-io/kn-core#22 (merged, `v0.15.0`): `ui-routes` and `ui-setup-categories` as core package
   data (22 routes, 2 categories, as §ui-routes lists), the package checks, the renderer keys and
   `ui.http.timeout-ms`. #24 (merged, `v0.16.0`): the collection schema read (item 7).
3. kelta-io/kn-dev#66 (merged): the org TypeScript CI template `ts-ci.yml` (Q15), covered by the
   self-test and the agent guide's CI section; #68 (merged): its Browser job installs pnpm with
   npm (item 10).
4. kelta-io/kn-sdk-web (new, private; `delete_branch_on_merge`, `allow_auto_merge`, ruleset
   `protect-main` requiring `ci / Quality Gate`): #1 scaffold and #2 the HTTP client (security,
   merged after Craig's review), #3 catalog v0 and #4 optional `new`/`edit` routes plus
   `.claude/docs` (auto-merged). Tagged `v0.1.0`.
5. kelta-io/kn-shell (new, private; same settings): #1 scaffold and #2 sign-in, session and boot
   (security, merged after Craig's review). Open: #3 the `@kn/*` git dependencies at kn-sdk-web
   `v0.1.0` (security, Craig's review); #4 the router, the chromes, the shell pages and the core
   screens (stacked on #3; no security path; rebased onto `main` and auto-merged after #3).
6. kelta-io/kn-acceptance#19 (merged): `acceptance-drafts/p1-11/` ported as the `acceptance/ui/` suite
   (its own npm package like the other `kn/` suites); #23 (merged) the first-access note (the
   admin's password comes from 09b's claim link); #24 (merged) the `## Inventory rows` table.
7. This PR: `compose.yaml` gains the `kn-shell` service (profile `shell`, item 13) and
   `KN_SHELL_URL` on `kn`; this section, the status line, the inventory rows and README row 11.

What differs from the text above:

1. **Q10: no GitHub Packages.** The token that runs the build has no packages scopes, so
   kn-sdk-web publishes nothing. Its packages ship TypeScript source (`exports` →
   `src/index.ts`) and kn-shell installs them as pnpm git dependencies at a pinned tag
   (`git+ssh://git@github.com/kelta-io/kn-sdk-web.git#v0.1.0&path:/packages/<pkg>`); the lockfile
   pins the commit. CI reads them with a read-only deploy key of kn-sdk-web held in kn-shell's
   `KN_DEPLOY_KEYS`; the image build reads them with the BuildKit secret `github_token` (dev) or
   a forwarded SSH agent (CI). `@kn/blocks` declares `@kn/ui` and `@kn/sdk` as peers.
2. **`@kn/protocol` is vendored, not published:** kn-sdk-web `scripts/vendor-protocol.sh` copies
   the generated types into `packages/sdk/src/protocol.ts` and records the kn-protocol SHA.
3. **Renovate never automerges**, dev dependencies included (§Build said they may): every bump
   changes `package.json` and `pnpm-lock.yaml`, which are CODEOWNERS paths, and the rulesets do
   not require a code-owner review, so an automerge would skip rule 10.
4. **CODEOWNERS lists exactly the rule-10 paths** (§8); `onlyBuiltDependencies: []` lives in
   `package.json`'s `pnpm` field, so `pnpm-workspace.yaml` is not a security path.
5. **The CSP, Trusted Types, axe and visual checks run on a story harness**, not on Ladle's own
   UI (which is not CSP-clean): `harness/` renders every `*.stories.tsx` under the `shell` CSP
   (`{issuerOrigin}` as `'self'`) with the same Trusted Types list, served by `vite preview`;
   Playwright checks each story. Ladle stays the docs tool.
6. **The image** (kn-shell): nginx listens on IPv4 only (an IPv6 `listen` stops nginx where the
   runtime has no IPv6, Docker's default); a missing asset's `404` carries no `Cache-Control`;
   the access log writes the path without its query; methods other than `GET` and `HEAD` answer
   `403`; `/ui/shell/index.html` itself is `404`. The entrypoint's issuer check is stricter on
   spelling than `Url::parse` (an ASCII host, a plain path without `.`, `..` or empty segments):
   a value it refuses stops the container.
7. **The collection schema read grew** (kn-protocol#18, kn-core#24): `readOnly` and
   `displayField` per collection; `displayName`, `unique`, `immutable` and the optional checks
   `minLength`, `maxLength`, `pattern`, `minimum`, `maximum` per field. The blocks needed them and
   this spec assumed them. A system collection's `readOnly` and `displayField` come from its
   registry definition.
8. **kn-core seed** (kn-core#22): schema files are named `*.v1.schema.json`; `ui.http.timeout-ms`
   has scopes platform and tier; the package checks also run in `SystemCollectionRegistry::build`
   and add `bindings_name_path_parameters` and `core_package_passes_every_check`; "passes the
   schema" is checked through a typed serde mirror; `params.routes` names are not checked and
   `setupCategory` has no foreign key; `ui` is a reserved tenant slug.
9. **Sign-in and boot** (kn-shell#2):
   - A new `sessionStorage` key `kelta_auth_return_to:<slug>`: boot and `unauthorized()` store
     the return path and load `/{slug}/login`; the login page makes the automatic trip and counts
     it only after discovery succeeds, so a discovery failure costs no trip.
   - Sign-in, sign-out, a callback failure and a cross-tab sign-out are full page loads.
   - The PKCE challenge uses `crypto.subtle` directly; the verifier is 48 random bytes (64
     characters).
   - A missing or foreign transaction is `state_mismatch`; a reload after the exchange is
     `exchange_failed`.
   - Remembered workspaces and the slug check live in `src/workspaces/`, outside the security
     paths: they store no credential and read the session only through `peekSession`.
   - The only fixed shell paths come from `src/boot/tenant.ts` `shellPaths`, so CI's
     route-literal check runs over all of `src`.
10. **CI template:** the Browser job installs pnpm with npm (the Playwright image's Node has no
    corepack); Biome leaves Markdown out (it rewrites tables).
11. **Blocks** (kn-sdk-web#3, #4):
    - `BlocksNavigation.recordRoute?(collection, id)`: a reference value links to its record
      when the shell names one.
    - `RouteNames.new` and `.edit` are optional: the seeded `users` pages have no edit page
      (status is an inline edit) and `core.collections.edit` names neither; without one the
      block shows no New or Edit control.
    - Blocks render their own `h1`.
    - The list sends no `page[size]` (the server's `query.page-size.default` applies), and a
      delete from the list sends no `If-Match` (list rows carry no `ETag`).
    - Filter labels are plain text from route params, not message keys.
    - The cascade confirmation reuses `confirm-dialog-confirm`.
    - Inline edit of a TEXT field commits with Ctrl+Enter (Enter is a new line); the edit form
      leaves out immutable fields; the reference combobox has no portal.
    - `ApiSession.refresh()` may reject (a transient failure): the client rethrows the `401`
      without `unauthorized()`.
12. **Shell pages** (kn-shell#4):
    - The workspace switcher is a dialog opened from the user menu (the menu has no submenu).
    - The skip links are plain `#main` and `#main-navigation` anchors.
    - The sign-in link is minted once when its dialog opens.
    - The field dialog marks required controls with `aria-required` and text, not a "(required)"
      suffix in the label (the ported cases match `getByLabel('Name', { exact: true })`).
    - At Ready the shell builds the full `@kn/sdk` client on the session (boot only holds its
      port).
    - The entry chunk is about 500 kB minified (React, React Router, TanStack Query, Radix and
      the blocks); each route page is its own lazy chunk.
13. **Dev stack:** `kn-shell` builds from its pinned tag through a private git build context
    (`https://github.com/kelta-io/kn-shell.git#${KN_DEV_SHELL_REF:-v0.1.0}`, BuildKit's
    `GIT_AUTH_TOKEN` from the same `GH_TOKEN`) and takes the stack's issuer base. It sits in the
    profile `shell` until kn-shell tags `v0.1.0` and `kn` runs the edge: before both, the
    default stack would fail to build it or could not reach it.

Open after this slice:

- **kn-shell#3 and #4**: Craig reviews #3; #4 is then rebased onto `main` and auto-merges;
  kn-shell is tagged `v0.1.0`, and the `profiles: [shell]` line leaves `compose.yaml`. (slice
  p1/10 wiring, 2026-11-01) Done: kn-shell `v0.1.0` is tagged, and the wiring PR drops the line.
- (done 2026-11-02: the suite passed at the Phase 1 gate on both topologies) **The `acceptance/ui/` suite has not run.** `kn` pins kn-core `v0.14.1` on `main` (no `ui-routes`;
  kelta-io/kn-dev#78 moves it to `v0.17.0`) and does not run the edge yet (slice 10's `kn`
  wiring). Then the dev stack's setup step must write the stack's origin to the SPA client's
  redirect URIs and `identity.cors.allowed-origins` (X4). (slice p1/10 wiring, 2026-11-01) The
  wiring PR moves nothing in `kn`'s pins (kelta-io/kn-dev#78 did), runs the edge in `kn serve`
  with `KN_SHELL_URL`, and adds the setup step: `scripts/stack-origin.sh` (spec 10 §9). The
  `kn/ui` suite still needs a machine with Playwright's Chromium.
- (done: spec p1/12) `distribution.yaml` does not exist yet; it will list the kn-shell image and kn-sdk-web's tag.
- (first kn/ui run, 2026-11-01) **The user menu's name** failed axe's
  `label-content-name-mismatch` (WCAG 2.5.3, serious) on every page: its `aria-label` left out
  the avatar's visible initials. kelta-io/kn-shell#5 names the button by its text and hides the
  avatar from assistive technology; the dev stack takes it with the next kn-shell tag
  (`KN_DEV_SHELL_REF`). The run's test fixes are kelta-io/kn-acceptance#35: `_define` takes a
  reference as `reference.collection`, a planted session names its `issuer` (Session storage),
  and wizard steps are polled.
- The gate's split topology (slice 12).
