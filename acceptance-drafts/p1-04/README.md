# Acceptance drafts — P1.04 (moved)

The p1-04 drafts are now part of kn-acceptance's Kelta Next suite
[`kn/platform/`](https://github.com/kelta-io/kn-acceptance/tree/main/kn/platform) (kelta-io/kn-acceptance#11,
2026-11-01): `tests/settings-api.spec.ts`, `tests/tenant-settings.spec.ts`,
`tests/tier-precedence.spec.ts`, `settings-propagation.sh` and `support/settings.ts`, with the
README's Settings section (cases, callers, running, limits). Change them there. None has run:
slice 04 is built, but every case waits for slices 06 (it mounts the settings routes and resolves
the caller), 08, 09a and 10, and skips with "runs when 04 / 06 / 08 / 09a / 10 land" until
`KN_SLICES` lists them. Spec: [`../../specs/p1/04-settings.md`](../../specs/p1/04-settings.md) §6.
