# Playbooks

## Add a primitive to @kn/ui
1. Wrap the Radix part the shadcn way in `packages/ui/src/<Name>.tsx`; take `testId`; strings
   through `useT()`, colors through tokens (Biome refuses raw JSX text and hex colors).
2. Export it from `packages/ui/src/index.ts`.
3. Add `<Name>.stories.tsx` (one story per state; keyboard and ARIA notes in the doc comment)
   and `<Name>.test.tsx`.
4. `scripts/browser.sh`: if a CSP or Trusted Types violation appears, the primitive uses an HTML
   sink. Add its static string to `harness/trustedTypes.ts` **and** kn-shell's
   `src/boot/trustedTypes.ts` in the same PR (a security PR: kn-shell `src/boot/`), or pick
   another implementation.

## Add or change a component (spec p2/09)
1. Export it from `src/index.ts`, then add `src/descriptors/<kebab name>.ts` (`kn.<kebab name>`,
   `version` `1.0.0`) and list it in `src/descriptors/index.ts`. Props: only JSON-able ones, in
   the props dialect; callbacks are `events`, nodes `slots`; derived test ids are `testIds.parts`.
2. Name it in its story file's `meta.components`; keyboard and ARIA notes go in `a11y`, never in
   the story.
3. A contract change (`propsSchema`, `events`, `slots`, `placements`, `testIds`) raises
   `version`; a removal, a newly required prop or a narrowed type or enum raises the major
   (`pnpm run catalog:versions`).
4. `pnpm run catalog`; commit the descriptor and both `catalog.json` files.
5. In the same PR, regenerate kn-shell's `catalog/components.json` (`pnpm --filter kn-shell run
   catalog`). It is the one copy: kn-core's `metadata/system/records/components.json` and
   kn-protocol's `packages/core/records/components.json` are symlinks to it (spec ops/monorepo D6).
   kn-shell's build fails on a stale file (`catalog.mjs --check`).

## Add a field renderer
1. The renderer key is data (kn-core `field-types` records). Add the key to `RENDERERS`
   (`packages/blocks/src/fields.ts`), its control in `FieldControl.tsx` and its display in
   `FieldValue.tsx`, and its `toControlValue` / `fromControlValue` cases when its control value
   is not text (`ControlParts` for several inputs; companions are written as
   `Converted.companions`).
2. List it in `packages/blocks/README.md`.
3. Add the type to the stories (`EveryType` for Phase 1's keys, `ExtendedTypes` for Phase 2's)
   and, for `EveryType`, refresh the two baselines.

## Refresh the protocol types
Nothing to copy: `@kn/protocol` and the symlinks in `packages/sdk/src/schemas/` and
`packages/mfe-vite/src/` read kn-protocol in place (kn-dev spec ops/monorepo D6). In the same PR as
the kn-protocol change, run `node scripts/sdk-core-types.ts` and `node scripts/mfe-vite-node.ts
--write`, then `pnpm run typecheck` and `pnpm run test`.

## Release
Only for consumers outside kn-dev: kn-shell builds against this source (spec ops/monorepo D9).
1. On main, run kn-dev's `sdk-release.yml` with `sdk: web` and the `version`. It opens the version
   PR (every package's `version` and first-party peer ranges; a security PR: manifests).
2. After it merges, run it again. It exports the mirror (`scripts/monorepo/export.sh kn-sdk-web`),
   tags kn-dev `sdk-web/v<version>`, and pushes the mirror commit and tag `v<version>` to
   `kelta-io/kn-sdk-web`. Never move a tag.
