# Unreleased staging preview — 2026-11-03

This is a source-qualified preview rollout, **not** a passing integration milestone or the
Phase2 gate. The initial implemented-platform candidate's evidence is unchanged.

## Exact source qualification

[Dev #258](https://github.com/kelta-io/kn-dev/pull/258) merged the optional staging mirror
after clean CI. Distribution run [41754518858](https://github.com/kelta-io/kn-dev/actions/runs/41754518858)
successfully prepared exact sources and copied all six immutable images, independently
checking each destination digest. Workflow source `0ff174d95020420654672b8045ff2670433970fe`;
artifact `13288380064`; candidate manifest SHA256
`438d230e8d6f337dfed20c7ae964f8b9c859f2ab4341d3f37d129826add9bd7c`.

| Component | Source commit | Image SHA256 |
|---|---|---|
| kn | `1cd7144ca02c20a4faad5c79f4d6a439ebfb6126` | `8a9fc6ccad647b6e0be343835592b9e136dce325c8cffa078db7392b368dbccd` |
| Core | `754040634e011c1f5c370bb6d24a28b3bfe70ab5` | `6956d6946ebcae3ae3eccaa18e83e8c9f421191fad97efa7f214f21f4ee2f57a` |
| Edge | `5f821b2afdc635e71a4deda64b6bed2531bdb189` | `674cf319506c97ef8e74da04acd440e29fb2a11a8fa9ae949ef7d591fa882884` |
| Identity | `a42ca6198cc2666ab2a1ed573a2217558860d72f` | `1b69abc531b4d21e27921c1987ec5b59a063467aa6813d18147dbfac463b0ee1` |
| Notify | `9906a4daefd4a8bef4cf925935d14e2e03f96d0c` | `38b39cf37744061ea135ad6c05cd12e52d6774f9941b5106a2912c7ee2f5724b` |
| Shell | `2965938c42e8a25befa6d6c3e61102931c7f388c` | `0eb0103b1e2c000b4d542674becac6aa433013c0598198aab15a569883f4ebc0` |

Rust SDK `486678f65065e994133fbd60824094a40ee2e11b`; Web SDK
`12642b2932b981ff95636d0d23d9b6b7a556455d`. No new version tags/releases were created.

## Observed deployment and limits

[Infrastructure #537](https://github.com/RZWare/homelab-argo/pull/537) merged after all four
checks passed and pinned this graph. The first upgrade attempt applied SQL migrations but
refused historical field metadata: old API name `type` and new `fieldType` share one physical
column, while the old loader matched by API name alone. This is a real upgrade defect; a
fresh rebuild is not evidence that upgrade compatibility works.

The operator approved rebuilding only disposable staging database/messaging state after a
private backup. [#538](https://github.com/RZWare/homelab-argo/pull/538) paused automatic staging
reconciliation; app writers were stopped, the application database recreated with its
existing owner, and eight dedicated messaging streams cleared. Namespace and deployment
secret values were preserved; production was untouched.

The replacement sync completed at **2026-11-04T02:01:06Z**. Core's 19 SQL migrations and the
Identity/Notify migrations completed, then bootstrap succeeded. Observed rollout: Core2/2,
Edge/Identity/Notify/Shell1/1, all exact digest pins above. Public readiness returned UP;
public build/config endpoints reported Edge0.5.0 and Shell0.6.0. [#539](https://github.com/RZWare/homelab-argo/pull/539)
passed all four checks and restored automated prune/self-heal; application Healthy/Synced
was independently confirmed. No job remains deliberately suspended.

The browser chooser rendered, but tenant sign-in initially refused startup because fresh
platform settings had not yet registered the browser origin. Initial admin password setup
is an operator action. The operator reported its password-change step succeeded, followed
by a 404 from an older local helper's obsolete settings PUT. Current main's helper uses
the JSON:API `setting-values` POST/PATCH contract. A current helper was provided for the
operator to resume with their new password; no password was requested in chat.

**Not yet established:** completed browser sign-in/admin use, staging SMTP configuration
or a delivered message, live new-tenant convergence, either twice-fresh topology pair, or
the full Phase2 gate. Core's later metadata fix #93 and pending authorization fix #94 are
not in this deployed graph. New source changes require refreshed linked consumers and
exact-source qualification before claiming new integrated results.
