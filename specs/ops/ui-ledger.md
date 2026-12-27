# ops — Ledger: the built-in design system

> **Status:** ✅ Built. PR 1 (2026-12-04): foundations and components, R1–R21, C1, C2, C5; §9.
> PR 2 (2026-12-04): record and list pages, R22–R25, C4; §10. C3 finished in one step
> (2026-12-04; Craig: "there is nothing in production so it is always fine to just move forward
> in 1 step"): `ui.theme.appearance` is retired and its stored values deleted; §11. Fix (2026-12-04): R18
> reaches the record page blocks of a view (`kn.record-field`, header, related list); §12. Spec reviewed (2026-12-03). §5 answered by Craig
> (2026-12-03): "Accept all five", each as recommended. Craig approved the dark artboard (Q5,
> 2026-12-03). Design: the Ledger
> canvas (Foundations, Components, Record page, List view, Dark), private to Craig until shared.
> **Repos:** kn-dev (`kn-protocol/`, `kn-core/`, `kn-sdk-web/`, `kn-shell/`, `kn-ui-core/`,
> `kn-apple/`) · **Extractor session:** the session that adds this file · **Implementer session:**
> a separate session per §7 PR.
> **Reference:** none. Today's Kelta has no design system to keep. The starting point is Kelta
> Next's own look: `@kn/ui` tokens and scale (spec p1/11, p2/23, ops/ui-portability R35–R36),
> the slate appearance and ui-refresh (spec ops/ui-refresh). Every claim about kn-dev was checked
> at `0333b3f4`.

## 1. Scope

Inventory rows: `shell.ui-portability` (theme defaults), `core.ui-meta.saved-views-favorites`
(themes). No new row: this changes how existing components look, not what they do.

Pages look generic today: plain labels, segmented pill tabs, raw JSON braces, no status or key
fields at the top of a record. Ledger is a data-first look for people who live in records all
day. This slice makes Ledger the **built-in theme**: the values a tenant gets with no theme of its
own. Every Ledger value goes through the existing token, scale and density machinery, so a tenant
theme still overrides it without a deploy (rule 1), and the Apple renderer picks up the same
colors and sizes from the same data.

It moves no gate suite. `acceptance/ui-runtime` and `acceptance/ui` stay green. The visual
baselines of kn-sdk-web's browser tests are re-reviewed and replaced.

What already exists and is reused, not rebuilt:

| Ledger needs | Already there |
|---|---|
| Color tokens, light and dark, tenant-overridable | `@kn/ui` `COLOR_TOKENS` (16), `ui-themes`, `CONTRAST_PAIRS` checked by kn-core (p2/23) |
| Type, spacing and radius scale shared with native | `kn-protocol/ui/theme-scale-defaults.json`, `scale` in `ui-theme-tokens.v1` (ops/ui-portability R35, R36) |
| Row densities 32 / 40 / 48 | `ui.density` `compact` / `normal` / `comfortable`, `data-density` (p2/23) |
| Stage path, timeline, stat tiles, property list, badge with tone | `kn.stage-path`, `kn.timeline`, `kn.stat`, `kn.property-list`, `kn.badge` |
| Record page layout from metadata | `defaultRecordView` (p2/34), record-page slots, `kn.tabs` |

## 2. Behavior to keep (the rules this slice builds)

### A. Color

| # | Rule | Source |
|---|---|---|
| R1 | The built-in light map becomes Ledger's: `bg #f4f6f8`, `surface #ffffff`, `muted #fafbfc`, `accent #e9ecf0`, `fg #161a21`, `muted-fg #5b6472`, `border #dce0e6`, `input-border #828a98` (3.2:1 on `bg`; the canvas's `#878f9d` is 3.01, too close), `primary #3554d1`, `primary-hover #2a44b0`, `primary-fg #ffffff`, `danger #b42318`, `danger-fg #ffffff`, `success #1c6b45`, `warning #8a5300`, `ring #3554d1`. `tokens.ts`, `tokens.css` and the `ui-theme-tokens.v1` examples change together (`tokens.test.ts` holds them equal). | Ledger Foundations |
| R2 | The built-in dark map (same hues, raised lightness): `bg #0f1217`, `surface #171b22`, `muted #1c2029`, `accent #262b35`, `fg #e8ebf0`, `muted-fg #9ca5b4`, `border #2c323d`, `input-border #6f7889`, `primary #8fa2ff`, `primary-hover #aab8ff`, `primary-fg #0f1530`, `danger #ff8f87`, `danger-fg #2a0f0d`, `success #5fd39b`, `warning #f0b75a`, `info #6cb8f0`, `ring #8fa2ff`. Every `CONTRAST_PAIRS` entry passes (lowest: `input-border` on `surface` 3.88); each tone on its tint ≥ 6.36. Drawn on the canvas's Dark artboard, approved by Craig (2026-12-03). | §5 Q5 |
| R3 | One new token, `info` (light `#0b5a93`), for in-progress status. Per p2/23 a later token is optional in `ui-theme-tokens.v1` with the built-in value as its default, so every stored theme stays valid. `CONTRAST_PAIRS` gains `info` on `bg` and `surface` (4.5). | Ledger status set |
| R4 | Status tints are not tokens. A tone's background is `color-mix(in srgb, var(--kn-color-<tone>) 12%, var(--kn-color-surface))`, so a tenant's tone color tints itself. `tokens.test.ts` computes each tint and checks the tone on its tint reaches 4.5 in both modes, for the built-in maps. kn-core checks the same pairs on a theme write. | keeps the token set closed |
| R5 | The five tones are `success`, `info`, `warning`, `danger`, `neutral` (neutral = `muted-fg` on `accent`). A status always shows a dot and a label, never color alone. | `kn.badge` a11y note |
| R6 | The chart palette stays as it is (p2/43 R34). | — |

### B. Scale and type

| # | Rule | Source |
|---|---|---|
| R7 | `theme-scale-defaults.json` becomes: `size` `xs 12, sm 13, base 14, lg 16, xl 22, 2xl 28`; `radius` `none 0, sm 4, md 6, lg 8`; `lineHeight 1.45`; `spacing.unit 4`; weights unchanged. Working text stays `sm` (13), so tables keep their width. Field values on a record use `base` (14). | Ledger type scale |
| R8 | `typography.family` stays `system` for body and heading and `mono` for mono: no web font, no `font-src` (ops/ui-portability R35). Record keys, ids and JSON use the `mono` family. | §5 Q1 |
| R9 | Numbers in tables, stats and number fields use `font-variant-numeric: tabular-nums` and align right in table cells. | Ledger Foundations |
| R10 | Labels are 12 px, weight 500, `muted-fg`, above their value. No all-caps labels except the record's object-type overline (11 px, 600, 0.06em). | Ledger Foundations |

### C. Components (`@kn/ui`, visual only: no prop changes)

| # | Rule |
|---|---|
| R11 | **Button.** Variants primary, secondary (white, 1 px `#c3c9d2`-equivalent border, e1 shadow), ghost, destructive; sizes 28 / 36 / 44 from the density tokens; focus is a 2 px `ring` outside a 2 px surface gap; loading shows a spinner and keeps the width. |
| R12 | **Inputs, select, combobox, checkbox, switch.** Label above, help or error below; `input-border` (3:1); focus is `primary` border plus a 3 px `ring` at 22%; error is `danger` border plus an icon and text; read-only shows the reason as help text. A reference value inside a lookup is a chip with its object icon. |
| R13 | **Tabs** (`kn.tab-list`) are underline tabs: active = `fg`, 600, 2 px `primary` underline; inactive = `muted-fg`, 500. A tab may carry a count badge; a zero count stays visible. The segmented look moves to a separate view-switch style (`kn.list-mode-picker`). |
| R14 | **Badge.** 22 px pill, tone tint background, tone text, 6 px tone dot (R4, R5). A badge with an icon draws the icon before its label in place of the dot (kn-dev spec p8/14 R11). Count badges are neutral 20 px pills with tabular numbers. |
| R15 | **Table.** Header row on `muted`, 12 px 500 `muted-fg` labels, the sorted column in `fg` 600 with an arrow and `aria-sort`; 1 px `accent` row lines; hover `bg`; selected row `primary` at 8%. Row height comes from density (R20). Selection shows a bulk-action bar in the footer. Pagination shows `1–25 of N`. |
| R16 | **Cards and sections**: `surface`, 1 px `border`, radius `lg`, no shadow on the page background (e0); menus and popovers e2; dialogs e3 with radius `lg`. |
| R17 | **Alerts, empty states, skeletons, toasts.** Alerts are tinted per tone with an icon and a bold title. Empty states have an icon, one sentence and one action. Skeletons keep the shape of the rows they replace. Toasts are dark with one action. |

### D. Field display (`@kn/blocks` `FieldValue`, and its `kn-ui-core` formatting)

| # | Rule |
|---|---|
| R18 | Read mode: label above value; an empty value is `—` in `muted-fg`; a reference is a link with its target collection's icon; an email or URL is a link plus a copy button; a picklist value is a badge (R14); a boolean is a check and "Yes" or a dash; a date adds a relative age in `muted-fg`; JSON shows as key/value rows in mono with a "View raw" toggle (top level only, at most 8 keys, then "N more"). |
| R19 | What each type shows is decided in `kn-ui-core`'s render tree, not in the web renderer, so the Apple renderer draws the same thing (spec p2/46). Only the styling is per renderer. |

### E. Density and layout

| # | Rule |
|---|---|
| R20 | Density values stay `compact` 32 / `normal` 40 / `comfortable` 48 px rows. The built-in theme's `density` default is `normal` (today `compact`). Coarse pointers keep the 44 px floor. |
| R21 | **Replaced by [p8/36](../p8/36-workbench.md) R1–R6** (2026-12-26): the frame is a sidebar, and a 56 px bar only below 1024 px. As first built: the app bar is 56 px: brand, app switcher, nav with the current item on a `primary` 8% fill, global search (`⌘K`) on the right. Slate's frame rules (`slate.css`) become the default frame; see C3. |

### F. Record and list pages (metadata, not markup)

| # | Rule |
|---|---|
| R22 | `kn.record-header` 1.2.0 adds `statusField` (a picklist field drawn as a badge beside the title), `highlightFields` (up to 6 fields drawn as a labelled strip under the title) and `actions` (record actions; the first is primary). `metaFields` stays. Old props keep working. |
| R23 | `defaultRecordView` builds: the header with the collection's stage or status field (the first picklist marked `stage`, else none) and its first six non-audit, non-empty-by-default fields as highlights; `kn.stage-path` when a stage field exists; `kn.tabs` with Details plus one tab per related list, each with a count; a side column with related counts (`kn.stat`), record activity (`kn.timeline`) and record info. A tenant's own record view is not touched. **Superseded in part by p8/23 R1–R10:** highlights use explicitly configured `keyFields`, related tabs use opted-in `relatedLists`, and each related count appears once on its tab. |
| R24 | The side column wraps under the main column below 960 px. Nothing on the record page is sticky at phone width. |
| R25 | The default list page shows a view picker, filter chips, density and column controls, and the table (R15). Summary tiles are not in the default: they are `kn.stat` nodes an admin adds. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Built-in colors, scale and density defaults change (R1, R7, R20). | Yes: every untheme'd tenant looks different. Stored themes keep their colors; a stored `scale` keeps its sizes. | the request |
| C2 | `ui-theme-tokens.v1` gains optional `info` (R3). | Schema only; old themes valid. | a fifth status tone |
| C3 | `ui.theme.appearance` is retired: slate folds into the default frame. One step, not expand then contract (Craig, 2026-12-04: nothing is in production): the definition goes, and `kn migrate`'s `remove-theme-appearance` step deletes every tenant's stored value. | The setting is gone; a write of it is an unknown setting. | one look to maintain; §5 Q3 |
| C4 | `kn.record-header` 1.2.0 (R22): a catalog version bump, synced to kn-protocol and kn-core's installed catalog, and drawn by the Apple renderer. | Yes: new optional props. | key fields and status at the top of every record |
| C5 | Picklist values gain an optional `tone` (R5). A value's free `color` is drawn as the dot only, never as text or background, so contrast always holds. | Yes: new optional attribute. | §5 Q4 |

## 4. Not ported / out of this slice

| What | Why |
|---|---|
| A web font (Inter, JetBrains Mono) | Needs `font-src` and a hosted font, a kn-edge CSP change on a security path. System faces are close. §5 Q1. |
| Summary tiles and the stage-mix bar on the default list page | Data a tenant chooses; added as `kn.stat` nodes. |
| SwiftUI styling beyond tokens and scale | Colors and sizes reach kn-apple through the theme; per-component SwiftUI polish is spec p8/02's follow-up. |
| A Ledger setup or designer restyle | Authoring screens inherit `@kn/ui`; no separate pass. |

## 5. Open questions (answered)

Craig, 2026-12-03: "Accept all five", each as recommended: Q1 system faces, no web font (R8);
Q2 `normal` is the built-in density (R20); Q3 slate folds into the default (C3); Q4 picklist `tone`,
free `color` as a dot only (C5); Q5 a dark artboard is approved before coding (R2).

1. **Fonts.** Keep system faces (recommended: no CSP change, native matches), or self-host Inter and
   JetBrains Mono (adds `font-src 'self'` on kn-edge, a security-path PR, and a third `family`
   value)?
2. **Default density.** Ledger's default is 40 px rows (`normal`); ui-refresh chose 32 px. Change the
   built-in default to `normal` (recommended: easier to scan; power users keep `compact` per user)?
3. **Slate.** Fold slate into the default and retire the setting value (recommended, C3), or keep
   it as a second appearance?
4. **Picklist colors.** Add `tone` and draw `color` as a dot only (recommended, C5), or keep free
   colors as backgrounds and check contrast at write time?
5. **Dark mode.** Approve a derived dark map from a dark Ledger artboard before coding (recommended),
   or ship light first?

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R3 | `ui/src/tokens.test.ts › CSS variables equal tokens.ts`, `› every contrast pair passes in light and dark` | kn-sdk-web unit |
| R2 | `tokens.test.ts › the dark map passes every pair` | kn-sdk-web unit |
| R3, C2 | `acceptance/ui-runtime/tests/themes.spec.ts › a theme without info is valid and draws the built-in info`; kn-core `core_metadata::theme::tests::info_is_optional_and_checked_when_present` | black-box; kn-core unit |
| R4 | `tokens.test.ts › each tone on its tint reaches 4.5`; kn-core `theme::tests::a_tone_failing_on_its_tint_is_refused_at_its_pointer` | unit |
| R7 | `tokens.test.ts › CSS variables equal theme-scale-defaults.json`; kn-core `theme::tests::the_built_in_scale_is_a_valid_scale` (exist, values change) | unit |
| R8 | `ui-portability.py` source guard: no `@font-face` and no web font URL in `kn-sdk-web/` or `kn-shell/` | CI guard |
| R9, R15 | `Table.test.tsx › numeric cells are tabular and right-aligned`, `› sorted header carries aria-sort` | kn-sdk-web unit |
| R11–R17 | kn-sdk-web browser tests: axe in light and dark, re-reviewed visual baselines per component story | kn-sdk-web browser |
| R13 | `Tabs.test.tsx › a zero count stays visible`, `› active tab is aria-selected and underlined` | kn-sdk-web unit |
| R18 | `FieldValue.test.tsx › empty is a dash`, `› JSON draws key/value rows and toggles raw`, `› email has a copy button` | kn-sdk-web unit |
| R19 | `kn-ui-core` `render::field::tests::json_value_is_key_value_rows`, `::empty_value_is_empty_node`; kn-apple `FieldValueTests` | kn-ui-core unit; kn-apple unit |
| R20 | `density.test.ts › built-in default is normal`; `themes.spec.ts › density follows the user value over the theme` (exists) | unit; black-box |
| R21, C3 | `kn-shell` (until p8/36, whose §6 names the frame's tests) `chrome/parts.test.tsx › the app bar draws the default frame`; kn-core `settings::tests::slate_is_accepted_and_ignored` (N), `::slate_is_cleared` (N+1) | kn-shell unit; kn-core unit |
| R22, C4 | `RecordHeader.test.tsx › statusField draws a badge`, `› highlightFields draw a labelled strip`, `› old props unchanged`; `kn-shell/scripts/check-catalog.test.mjs` | kn-sdk-web unit; catalog check |
| R23, R24 | kn-ui-core `record_view::tests::default_view_has_stage_path_tabs_with_counts_and_the_side_column`; `acceptance/ui/tests/record-page.spec.ts › default record page shows status and highlights`, `› side column wraps on a phone` | unit; black-box |
| R25 | `acceptance/ui/tests/list-view.spec.ts › default list has view picker, filters and density` | black-box |
| C5 | `Picklists.test.tsx › tone draws a tinted badge`, `› color draws a dot only`; kn-core `picklists::tests::tone_is_a_closed_enum` | unit |

## 7. Contracts touched and PR order

- `kn-protocol/schemas/ui/ui-theme-tokens.v1.json`: optional `info`, the tone-on-tint pairs in
  `x-kn-contrast-pairs`.
- `kn-protocol/ui/theme-scale-defaults.json`: R7 values.
- The picklist value schema: optional `tone`.
- `kn-protocol` component catalog: `kn.record-header` 1.2.0, regenerated `components.json`.
- `ui.theme.appearance` definition: removed (C3).

Two PRs, each one change across every directory it touches:

1. **Foundations and components** (R1–R21, C1–C3, C5): protocol schemas and defaults, kn-core
   checks and settings, `@kn/ui` tokens, scale and components, `FieldValue` and its `kn-ui-core`
   formatting, kn-shell frame. kn-apple picks up colors and scale with no code change beyond its
   token snapshot.
2. **Record and list pages** (R22–R25, C4): `kn.record-header` 1.2.0, `defaultRecordView`, the
   catalog sync, the Apple renderer's header.

Not a security path unless §5 Q1 chooses a web font (kn-edge CSP).

## 8. Docs to update

`kn-sdk-web/CLAUDE.md` (tokens, tones), `kn-shell/CLAUDE.md` (frame, slate), spec p2/23 (the `info`
token, the density default, slate), spec ops/ui-refresh (superseded values), spec
ops/ui-portability R36 (the new built-in scale), this status line.

## 9. As built (PR 1, foundations and components, 2026-12-04)

What PR 1 built, and where it differs from §2–§7. The design calls below were the implementer's.

**Contracts.** `ui-theme-tokens.v1`: optional `info` (described in place), Ledger's maps as the
example, and 25 `x-kn-contrast-pairs`: the 17 before, `muted-fg` on `accent` (the neutral tone),
`info` on `bg` and `surface`, `input-border` on `surface`, and one pair per tone on its tint, written
`{fg: <tone>, bg: surface, tint: 12, min: 4.5}`. A `tint` pair is judged on the tone mixed that
share into `bg`, channel by channel in sRGB and rounded to `#rrggbb` (`@kn/ui`'s `mixColors`, kn-core
`theme::mix`); a pair whose token a map lacks is not checked, so a stored theme without `info` is
valid. `theme-scale-defaults.json` holds R7's values. `picklist-options.v1`'s option has `tone`
(the five tones) and `color` says it is the dot only (C5). `document-template.v1`'s colour enum
gains `info`. `render-models/kn.record-list.v1` `$defs/display` gains `copy`, `rows`, `more`,
`badges`, `check`, `age` and `numeric` (R18, R19; `numeric` is R9's).

**kn-core.** `core_metadata::theme` reads `tint` and checks the tone-on-tint pairs on a theme write
(R4, `meta.tint` on the error); `core_model::picklists::Tone` is the closed enum
(`picklists::tests::tone_is_a_closed_enum`). `ui-themes.density` defaults to `normal`. The
`ui.theme.appearance` definition keeps `slate` in its enum and says it is deprecated
(`core_settings::seed::tests::slate_is_accepted_and_ignored`: the spec's `settings::tests` name;
the seed's tests are where the definitions are checked). Release N+1's data step that clears it
(`::slate_is_cleared`) is not in this PR. `core-documents`' built-in light map gains `info`.

**`@kn/ui`.** `tokens.ts` and `tokens.css` hold R1–R3 (17 tokens, `OPTIONAL_TOKENS = ['info']`,
`TONES`, `TINT_PERCENT`, `mixColors`, `pairBackground`); `theme.css` maps `info`, the elevations
`shadow-e1`–`e3` and one `tone-<tone>` utility per tone (R4, R5). `DEFAULT_DENSITY` is `normal`
(R20). Components keep their props (R11–R17), with two additive contract changes: `kn.badge`
1.1.0 adds the `info` tone, `kn.tab-list` 1.1.0 adds a tab's optional `count`. A busy button is
`aria-busy` (a spinner over the label, the width kept), not a new prop. A number's table cell is
marked `data-numeric` (R9), which `RecordTable` and the core list body set. `slate.css` became
`frame.css`: its rules apply everywhere, the current nav item fill is `primary` at 8% and the even
row stripe is gone (R15's row lines replace it). The segmented look of R13 has no consumer to move
to: `kn.list-mode-picker` is already a menu.

**Field display (R18, R19).** kn-ui-core `display.rs` decides it: a picklist's `badges` (tone
else neutral, a valid `color` as the dot), a boolean's `check` (false is a dash, "No" for assistive
technology), a date's or date-time's `age` in the view's zone (today, days to 44, months, years;
the text comes from `blocks.value.age*` / `in*` messages and is left out when the catalog has
none), a non-empty JSON object's `rows` (eight at most, then `more`), `copy` on an email or URL
link, `numeric` on a formatted number. Tests: `display::tests::json_value_is_key_value_rows`,
`::empty_value_is_empty_node` (the spec's `render::field::tests` names) and the rest of
`display::tests`. `@kn/blocks`' `ValueParts.tsx` draws them for `DisplayValue` and `FieldValue`
(the standalone blocks compute the same rules); kn-apple's `DisplayParts` reads them and
`DisplayValue` draws them (`FieldValueTests`). Not built: a reference's target collection icon
(R18): neither the record answer nor the core's reference carries the target's icon; it waits for
PR 2's record header work.

**Theme resolution.** kn-ui-core's theme and kn-shell's `toTheme` fill a missing `info` with the
mode's built-in value, so kn-apple's `ColorToken.info` is always present; kn-ui-core's density
default is `normal`.

**kn-shell.** `AppChrome` no longer reads `ui.theme.appearance` and draws one 56 px app bar
(R21; `chrome/parts.test.tsx › the app bar draws the default frame`, `AppChrome.test.tsx` for every
setting value). `static.css`'s first paint uses Ledger's `bg` and `fg`.

**Guards.** `scripts/ui_portability.py` refuses `@font-face` and web font hosts in kn-sdk-web's
and kn-shell's sources (R8).

**Tests.** The black-box cases are in `acceptance/ui-runtime/tests/themes.spec.ts`'s own describe
`Ledger theme (ops/ui-ledger R3, R4)`: `a theme without info is valid and draws the built-in info`,
`info is checked when present`, `a tone failing on its tint is refused at its pointer`. The gate
entry `kn-ui-runtime` runs them, so its `cases` is 187 (was 184) in `acceptance/gate/p2.yaml` to
`p5.yaml`. The render fixtures of seven core-only files were
re-recorded (density, scale and the display members). The browser baselines were re-recorded in the
pinned Playwright image.

## 10. As built (PR 2, record and list pages, 2026-12-04)

What PR 2 built, and where it differs from §2–§7. The design calls below were the implementer's.

**`kn.record-header` 1.2.0 (R22, C4).** `statusField`, `highlightFields` (six at most) and
`actions` (three at most), each optional, so a 1.1.0 header is unchanged: kn-ui-core's
`record_page::header_model` adds `badge`, `highlights` and `actions` to the model only when the prop
is given, so every render fixture replays as before. The badge is the field's display (a picklist's
tone badge, R14) beside the `h1`, never inside it: `@kn/ui`'s `PageHeader` gains a code-only
`badge` (the accessible name stays the title). An action is a record action the nearest detail
lists (its route's, as the detail's menu); the header sends `action {key}` and the core runs it as
the detail's (`recordAction`); the web opens the host's dialog, as the detail's menu does. kn-core's
view check names `statusField` and `highlightFields` against the collection (`VIEW_FIELD_UNKNOWN`,
`core_views::tests::a_header_status_and_key_fields_are_fields_of_the_collection`). The render model
`kn.record-header.v1` gains the three members. The catalog: `pnpm run catalog` in kn-sdk-web, then in
kn-shell (`catalog/components.json`, which kn-core and kn-protocol link), then kn-core's generated
`package.v1` schema (`KN_UPDATE_DOCS=1`) and kn-protocol's `agent-surface.mjs`. kn-apple draws the
badge, the key fields (an adaptive grid, label above value) and the actions (the first prominent)
in `RecordHeaderNode` (`RecordHeaderTests`).

**The stage field (R23).** No marker existed. `picklist-options.v1` gains `stage` (boolean,
default false); kn-core's `core_model::picklists::Picklist.stage` keeps it
(`picklists::tests::stage_is_an_optional_flag`) and the collection definition serves it with the
field's `picklist`. `defaultRecordView` takes the first `PICKLIST` whose options say `stage: true`.

**Key fields (R23).** "Non-audit, non-empty-by-default" became: the first six fields that are not an
audit field, the display field (the title), the stage field, write-only, or a long type (`TEXT`,
`RICH_TEXT`, `JSON`, `ARRAY`, `ENTITLEMENTS`, `GEOLOCATION`); an empty one drops when the page draws.

**`defaultRecordView` (R23).** Header: `kn.record-header` with `statusField` and
`highlightFields`, then `kn.stage-path` (in the header slot, so it sits above the tabs). Tabs: the
detail's own `tabs` slot holds one `kn.record-section` per related list (its `kn.related-list`
inside), not a `kn.tabs` in the body: the detail's tab bar is then Details, the related lists,
History, one bar; a `kn.tabs` would nest inside the detail's Details and History tabs. Each tab's
count is `kn.record-section` 1.2.0's new `count` (bindable, zero stays), bound to an `aggregate`
source `related<n>` over the child collection filtered on the record (`data.attributes.total`), so
the caller's own access decides it; the detail's `groups` carry it as `count`, and `TabList` and
kn-apple draw it. Side column: one `kn.stat` per related list (the same source), the record's
activity as a collapsed `kn.accordion` item holding `kn.timeline` `activity` (a closed item puts
nothing in the tree, so the timeline reads only once opened, as #740 asked of the page's own
Activity panel), and record info: a `kn.card` with the audit fields as `kn.record-field`s. New
copy: `blocks.detail.activity`, `blocks.detail.recordInfo`.
`defaultRecordView(schema, {body: 'generated'})` leaves the body slot empty: the detail draws its
own field list (`field-values`, inline edit). The page builder's start keeps the default
(`fields`), each field placed for the author to arrange.

**The default page (R23).** A route's record page with no `detail.page` view (kn-shell
`RecordDetailPage`) now opens the core's `recordPage` target, which reads the definition and opens
`defaultRecordView(definition, generated)` as a local definition (`ViewPage.tsx` `DefaultRecordView`, loaded with the view runtime's lazy
chunk by `slots.tsx` `DefaultRecordPage`); the standalone `RecordDetail` is its fallback when the
definition cannot be read or the core cannot open it. A tenant's own `detail.page` view is untouched.
Two core rules make the generated body fit a view that places things elsewhere: an empty body's
`fields` and `relatedLists` leave out what the detail's slots place themselves (`record_detail::Placed`:
a `kn.record-field` or `kn.record-control` field, a `kn.related-list` pair, at any depth; so the
audit fields show only in record info and a related list only in its tab), and `activityPlaced`
(a `kn.timeline` `activity` in the slots) leaves the web's own Activity panel out. Tests:
`record_detail::tests::{the_slots_place_fields_and_related_lists_at_any_depth,
activity_is_placed_by_an_activity_timeline_at_any_depth}`,
`models::tests::{record_header_status_key_fields_and_actions, a_section_tab_carries_its_count,
a_header_action_runs_the_details_record_action}`.

The approval events and dialogs (p3/12 C2, C4) reloaded the record through React Query, which a
core-drawn page does not read. A record block now publishes its record and its reload to its page
(`RecordPageProvider`'s `current`, `publish`; both the standalone block and `RecordDetailNode`), and
`ApprovalEvents` and the approval dialog follow and reload that record, else the page's own query
as before. kn-shell's approval tests pass unchanged. (Since p8/36 R31 a pending record shows an approval strip in place of the badge.)

**R24.** The rail sits beside the main column from 960 px (`min-[960px]:`, was Tailwind's `lg`,
1024 px) and under it below, in both the standalone and the core-drawn detail; nothing on the
record page is sticky.

**R25.** The list page already had the view picker, the column chooser and the filter builder.
Added: the applied filters as chips (`list-filter-chips`, `filter-chip-<i>`, each with its remove
button) and a density control (`list-density`). Density is the user's own `ui.density`: the list
reaches it through a new optional `BlocksProvider` port `density` (`{value, choose}`, code-only),
which kn-shell's `ShellRoot` gives from its `ThemeProvider` (applied at once, written as the user
menu's choice is); without the port there is no control. `kn.record-list` 1.10.0 lists the new test
ids. No summary tiles.

**Tests.** kn-sdk-web `RecordHeader.test.tsx` (§6's three cases and the actions),
kn-ui-core `record_view::tests` (§6's case, the generated body, a picklist is the stage only when marked,
every field placed once; moved from `@kn/blocks`' `record-view.test.ts` in 2026-12; `RecordPage.test.tsx`'s old `defaultRecordView` case moved here),
`RecordList.views.test.tsx › the default list page`; kn-apple `RecordHeaderTests`; the catalog
check (`kn-shell/scripts/check-catalog.test.mjs`, `catalog.mjs --check`). Black-box:
`acceptance/ui/tests/record-page.spec.ts` (`default record page shows status and highlights`,
`side column wraps on a phone`) and `acceptance/ui/tests/list-view.spec.ts` (`default list has view
picker, filters and density`), outside any slice's describe; `kn-ui`'s gate `cases:` is 196 in
`p1.yaml`–`p5.yaml`. The page helper `RecordDetailPage.openActivity` and `approvals-ui.spec.ts`'s
activity case open Activity from the side column's item or the panel below the fields: the default
page moved it.

**Apple (2026-12-06).** The Apple renderer draws `kn.tabs`, `kn.stage-path`, `kn.timeline`,
`kn.accordion` and `kn.card` from the core's models, and a record route opens the record page as
`RecordDetailPage` does: the `detail.page` view, else the default view, else the generated detail
(spec p8/02 §7 → The record page's blocks). `defaultRecordView` moved into kn-ui-core
(`record_view.rs`, the open target `recordPage`), one copy for the web, the builder and the app.
**Not built.** The record's activity on Apple (`kn.timeline` `activity` draws a notice until p2/30's
activity model is in the core). Reference icons (R18) still
wait: the record answer carries no target icon.

**Security paths.** `kn-apple/` (whole: the header and the tab counts), kn-protocol's
`generated/agent-tools.json` (regenerated: the picklist schema's `stage` reaches the config tools'
schemas) and kn-sdk-web's `packages/mcp-view/` (its bundle rebuilt over the new catalog and WASM).
No kn-shell or kn-ui-core security path is touched. The PR is labelled `security` and waits for
Craig's review.

## 11. As built: C3 in one step

- **kn-core.** `ui.theme.appearance` left `metadata/system/platform/setting-definitions.json`, the
  seed table and the generated `kn-protocol/schemas/metadata/package.v1.schema.json`
  (`core_settings::seed::tests::theme_appearance_is_retired`). `settings::remove_theme_appearance_step`
  (`remove-theme-appearance`, after `remove-module-ui-settings` in `migrate::database_steps`)
  deletes each tenant's stored value and its provenance row in that tenant's `TenantTx`, each
  delete a `ConfigChanged` through the outbox; it writes past the pipeline, whose setting hooks
  would answer an undefined key (`migrate::tests::theme_appearance_is_removed`; a second run
  deletes nothing). The p4/16 step `remove-module-ui-settings` is the precedent.
- **kn-shell.** `AppChrome.test.tsx` went with the setting; `parts.test.tsx` keeps the frame's
  test.
- The §9 note that the definition keeps `slate` (`slate_is_accepted_and_ignored`) describes
  release N and no longer holds.

## 12. As built: R18 on a view's record page

A tenant's own record view (`kn.record-detail` with `kn.record-field` nodes) drew the core's
field model through `record-page.tsx`'s `ModelValue`, which knew only text, link, href, rich text
and code: a JSON object showed raw braces, a boolean a bare "Yes", a date no age (seen on
staging, 2026-12-04). The core already sent R18's flags; only list cells drew them.
`ModelValue` now draws every value but rich text through `list/DisplayValue.tsx`, the list
cell's renderer: one renderer of the core's `display` model on the web. `linked: false` (a
value inside the inline edit button or a row link) drops the link, href and copy and passes
`interactive: false`, so no toggle or copy button nests in another control. This reaches every
`ModelValue` caller: `kn.record-field`, `kn.record-control`'s read-only value, `kn.record-header`,
`kn.related-list` and the p2/45 value inputs. Test:
`RecordPage.core.test.tsx › draws a kn.record-field value with the Ledger field display`.
