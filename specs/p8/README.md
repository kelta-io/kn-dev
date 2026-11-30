# Phase 8 — Enhancements

Scope: `ROADMAP.md` → Phases → Phase 8. Every slice gets its spec from
[`../_template.md`](../_template.md) (extractor ≠ implementer). Phase 8 can run in parallel with
Phase 7. Only slices with a written spec are listed here.

| # | Slice | Repos | Inventory rows | Depends on | Spec |
|---|---|---|---|---|---|
| 01 | Tenant database (security): a tenant's records in a database it names, reached with a vault credential; no database defined keeps today's schema system | kn-sdk-rust, kn-core, kn-protocol, kn-shell, kn-dev | — (a ROADMAP Product enhancement) | Phase 3's vault and `credential-types`; p2/14, p2/17, p2/19, p2/27, p2/30, p2/32 | [🟡 Spec reviewed](01-tenant-database.md) |
| 02 | Apple renderer: one native SwiftUI app for iPhone, iPad and Mac over `kn-ui-core` (uniffi), user-facing only; APNs push through kn-notify; universal links; a watch companion with the `watch` renderer id | kn-dev (`kn-apple/` new, kn-protocol, kn-sdk-web, kn-shell, kn-edge, kn-notify, scripts) | `shell.native-apple`, `shell.pwa-native` | `p2/xx-ui-core` (W3), [`p8/03-native-auth`](03-native-auth.md) (W7), ops/ui-portability, p2/42–p2/45 | [🟢 Built; black-box cases pass locally](02-renderer-apple.md) |
| 03 | Native sign-in (security): the native public client `kelta-native` (private-use app scheme from `native.apple.app-ids` / `native.android.app-ids`, PKCE S256, refresh in the body bound to a Secure Enclave key with DPoP, a safe retry of a lost rotation), the device grant (RFC 8628) for the watch, device sessions and "sign out everywhere", the app's keychain record and Auth port | kn-dev (`kn-identity/`, kn-protocol, `kn-apple/`, `kn-shell/`, acceptance, scripts) | `identity.native-auth`, `identity.device-sessions`, `shell.native-apple` | p1/09a, p1/09b, p5/09, p5/19 C11, p8/02 PR 1a | [🟢 Built; black-box cases pass locally](03-native-auth.md) |
