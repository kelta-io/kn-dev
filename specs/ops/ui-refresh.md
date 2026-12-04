# Shared enterprise UI refresh

Status: implemented on `feature/ui-refresh`; ready for review. Requested 2026-11-02.
Superseded in part by kn-dev spec [ops/ui-ledger](ui-ledger.md) (PR 1, 2026-12-04): the built-in
colors are Ledger's (cool neutral canvas, blue actions, five tones), the scale's `base` is 14 and
radii 4 / 6 / 8, and the built-in density is `normal` (40 px rows). Working text stays 13 px and
`compact` stays a user choice.

## Purpose

Provide shared defaults for line-of-business admin interfaces used throughout the working day. Appearance belongs in `@kn/ui` and record presentation in `@kn/blocks`, so modules inherit the same behavior. Existing API contracts, metadata-driven navigation and tenant color overrides remain in place.

## Requirements

- Compact defaults: 13px working text, 32px standard controls and single-line desktop data rows, 28px secondary/icon actions, full-width work areas and restrained corners. Coarse-pointer devices receive larger controls and 44px table rows through CSS dimension tokens.
- Native table semantics, keyboard sorting, a keyboard-scrollable region, sticky headers, subtle grid lines, and visible hover/focus/selection states.
- Single-line list previews for long text and JSON, with complete DOM text and hover titles. Record details retain full values.
- Compact page headers, filters, forms, record details, tabs, cards and overlays. Light/dark contrast, visible focus and reduced-motion support remain.
- Setup navigation comes from enabled, permitted route rows and category metadata. The hub retains search, pins, recents and metadata-driven statistics.
- Opt-in local sibling SDK preview resolves runtime modules and explicitly scans their Tailwind sources.

## Validation results

- kn-sdk-web: 340 unit tests passed; typecheck, Biome, catalog checks and production build passed.
- kn-shell: 335 unit tests passed, plus 17 bundle/catalog tests and entrypoint checks; typecheck, Biome and production build passed.
- 18 SDK browser checks passed in the pinned Playwright image: CSP/Trusted Types, axe, reviewed light/dark visual baselines, keyboard scrolling with sticky headers, 32px desktop rows and 44px touch rows.
- Reviewed the running field-types list and record detail view at desktop and narrow widths. List rows containing JSON remained 32px; the document stayed within the viewport.
- The combined local preview image passed non-root readability/nginx checks. Runtime config, missing-asset 404 and no-cache header smoke checks passed during the UI implementation.
- Visual baselines were updated for the intentional changes to density, typography, surfaces and controls. These are local validation results; PR CI is separate.

## Release and rollout order

1. Merge this specification before or alongside the implementation PRs.
2. Merge kn-sdk-web and release its three packages together under a new immutable tag, following the existing package-version/release process. No release tag or package version is changed by this work.
3. Update kn-shell's three SDK git dependency pins and lockfile to that tag, then regenerate `catalog/components.json`. The shell PR currently retains the existing release pins; this follow-up is required before production receives the shared styling.
4. Sync the regenerated component catalog into kn-protocol, release it, and vendor that catalog into kn-core using the existing release process. Release a matching core and align any dependent service pins. Publish the shell image from its updated release.
5. Align kn-dev's all-in-one service dependencies/lockfile and publish its image. Pin the new core, shell and all-in-one image digests in a coherent `distribution.yaml`; keep linked service/library tags consistent.
6. Run `distribution.py check`, UI acceptance and applicable gate/smoke checks against both all-in-one and split topologies before deploying the pinned distribution.

kn-shell's pinned catalog must match kn-core's installed catalog byte for byte. The local Compose override is machine-specific and excluded from Git; local preview evidence is not a release-gate pass.
