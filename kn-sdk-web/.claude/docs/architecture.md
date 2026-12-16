# kn-sdk-web architecture (spec p1/11 → Catalog v0)

The contract is kn-dev `specs/p1/11-catalog-shell.md` (§Catalog v0, §Page components, §Errors,
§Sign-in → HTTP client), with the wire format of `specs/p2/40-jsonapi-conformance.md` (JSON:API
1.1 exactly). This page maps it onto the code.

## Layers

```
@kn/blocks  RecordList, RecordDetail, RecordForm, FieldValue, FieldControl, dialogs
    │  uses
@kn/sdk     hooks (TanStack Query) → JSON:API helpers → http/ client (security path)
@kn/ui      tokens, theme mode, i18n, icons, Radix primitives, layout
```

- `@kn/ui` knows nothing about the API. `@kn/sdk` knows nothing about React components except
  its provider and hooks. `@kn/blocks` combines them and holds every page-level rule of the
  record pages.
- Packages ship TypeScript source; kn-shell's Vite compiles them. Nothing is built or published:
  kn-shell depends on them as `workspace:*`, and a consumer outside kn-dev uses a git dependency
  at a tag of the `kelta-io/kn-sdk-web` mirror (spec 11 §9; spec ops/monorepo D9, D13).

## @kn/sdk

| File | Owns |
|---|---|
| `http/destination.ts` | The destination rule: only `/api/…` paths, the `/{slug}` prefix added here, the app origin only; `links` values (path-absolute `/{slug}/api/…`, spec p2/40 D8) reduced to path and query after a same-origin and prefix check (`kind: 'refused'` otherwise, never fetched; a link without the slug too) |
| `http/client.ts` | `createApiClient`: `Accept: application/vnd.api+json` on every request and `Content-Type: application/vnd.api+json` on every body (spec p2/40 rule 2), a `2xx` body accepted only as `application/vnd.api+json` (`INVALID_RESPONSE` otherwise), `GET`/`POST`/`PATCH`/`DELETE` only (no `PUT`), the timeout combined with the caller's signal, `Authorization` only with a session, the 401 refresh-once, `ETag` / `If-Match`, `Location` |
| `http/retry.ts` | Read retries: 503, timeouts and network failures, at most 3, exponential backoff, `Retry-After` capped at 10 s |
| `http/errors.ts` | `ApiError` (the error envelope parsed once; `source` is `pointer`, `parameter` or `header`), `classifyError` (the §Errors table), `fieldErrors` (`/data/attributes/<f>` and `/data/relationships/<f>/…` → field) |
| `jsonapi.ts` | Document types (`JsonApiDocument`, `JsonApiListDocument` with `meta.page` and `self`/`first`/`last`/`prev`/`next`); records keep references, `createdBy` and `updatedBy` as relationships only (spec p2/40 D6): `fieldValue` reads a field from either member, `recordWrite` splits form values by the collection's reference fields, `resourceBody` builds `{data: {type, id?, attributes, relationships?}}`; `findIncluded` |
| `resources.ts` | The non-record endpoints as resources (spec p2/40 → Non-resource endpoints): `fetchMe` (`GET /api/me?include=permissions`: the `principals` resource and its `principal-permissions`), `fetchCollectionDefinition` (`GET /api/collection-definitions/{name}`), `createSettingValue` / `updateSettingValue` / `deleteSettingValue` (`/api/admin/setting-values`), `revertRecord` (`_revert`'s `metadata-reverts`, the record from `included`) |
| `query.ts`, `pages.ts` | The `filter` / `sort` / `page` builders limited to spec 08's grammar; `fetchAllPages` over `links.next` (no snapshot: a row created or deleted between pages shifts the offsets), `fetchAllByKey` (keyset paging on a unique key, `filter[<key>][gt]`: each row once while the list changes; a whole list another client may change, e.g. collections, field types) |
| `hooks.ts`, `context.tsx` | `ApiProvider` / `useApi`; `useRecords`, `useRecord`, `useCollectionSchema`, `useFieldTypes`, `useCreateRecord` / `useUpdateRecord` (a `RecordWrite`), `useDeleteRecord` (`confirmDestructive`) and their query keys |
| `protocol.ts` | Removed: the contract types are the workspace package `@kn/protocol` (kn-dev spec ops/monorepo D6) |

The client is the only code that holds a token. A change under `http/` is a security PR (rule
10).

## @kn/blocks

- `BlocksProvider` takes the shell's ports: `navigation` (`href`, `navigate`, optional
  `recordRoute` for reference links), `permissions` (`PrincipalPermissions`: the
  `principal-permissions` attributes of `/api/me?include=permissions`), `recordActions`
  (registry keys → dialogs), `fallbacks` (`Forbidden`, `NotFound`, rendered in place) and
  `settings` (`/api/me/settings` by key, the shell's boot load; optional: the blocks read
  `ui.map.*` from it).
- Blocks never know a path: they link by route name (`routes.{list,detail,new,edit}`) and the
  shell fills the parameters.
- Field rendering is data: `FieldControl` picks the control by the field type's `renderer` key
  and `FieldValue` the display by `formatter ?? renderer` (`field-types`; spec p2/05 D12), with
  `text` as the fallback. The keys are `RENDERERS` in `fields.ts`; see
  [`packages/blocks/README.md`](../../packages/blocks/README.md). A type's `companions`
  (`<field>_<suffix>` attributes, spec p2/05) come from the entry, never from the type key.
  `money` (spec p10/03) is one `{amount, currency}` object with no companion: its control reads the
  served `currencies` rows (`useCurrencies`) for the exponent and the picker.
- Rich text is a `rich-text.v1` document, never HTML in the page (kn-dev spec
  ops/ui-portability R25–R32). `richText.ts` mirrors kn-core's `kn-rich-text`: the href rule
  (`hrefIsValid`), the canonical form, the HTML import (`importHtml`, over `html.ts`'s string
  tokenizer: no `DOMParser`, no `innerHTML`, both Trusted Types sinks the shell refuses) and the
  text; `richText.test.ts` runs the shared vectors (`rich-text-vectors.json`, a symlink to
  kn-protocol). `documentOf` reads a served value (a document; a legacy HTML string is imported).
  `FieldValue` draws a record's detail (`map`) as React elements (`RichTextView.tsx`: a link
  only for a valid href, `rel="noopener noreferrer"`) and a list cell as one line (`oneLine`).
  The `rich_text` control (`RichTextEditor.tsx`, vanilla Lexical, loaded lazily) maps the
  document to Lexical nodes and back with no HTML in the save path, and its `PASTE_COMMAND`
  handler imports `text/html` through `importHtml`, so Lexical's clipboard parser never runs. The
  control value is the document's JSON text (`toControlValue` / `fromControlValue`).
- The geolocation map is data (spec p2/05 D11, `map.ts`): `ui.map.image-url` is a URL template;
  the image shows on a record's detail only when every placeholder it names has a value, and
  falls back to the coordinates when it fails to load. No provider host is in code or tests
  (`maps.example.test`).
- What a block may show comes from the collection schema (the attributes of
  `GET /api/collection-definitions/{name}`, spec p2/40): `readOnly`, `displayField`,
  `displayName`, `unique`, `immutable`, the checks.
- Blocks read a field with `fieldValue` (a reference is a relationship) and write through
  `recordWrite(fields, values)`, so a reference always goes as `relationships.<f>.data`.

## Record pages (spec p2/34)

The standalone `kn.record-detail` (kn-shell's route pages) reads the record once and hands it
down through `RecordContext`; the standalone `kn.record-form` hands its controls down through
`RecordFormContext`, which a block outside the package reads with the exported hook
`useRecordForm()` (a hook, so K1 asks no descriptor). In a view, the record keys draw the core's
models (`RecordDetailNode`, `RecordFormNode`, …): the core gives no `RecordFormContext` and no
`RecordContext` to host blocks inside them (spec p2/46 → What PR 3 recorded). Whether a section
or rail shows is the core's decision from data (kn-dev spec ops/ui-portability R18; the section
model's `shows`). A section in code shows. The section stays mounted, `hidden`. Its collapse is
the user's setting `ui.layout.collapsed` under `<view>/<node>` (`prefKey`, R20).
`RecordPageProvider` carries the host route's names and slot items;
`RecordPageChildren` clears the items under a record block, so a slot's view cannot nest itself.
`useRecordPage()` reads the value, so a host wrapper with nothing to add passes the outer value on
under the same provider: a wrapper that changes element type remounts the view under it, and a
remounted view reopens its core session (kn-shell's `ViewRouteSlots`, `WithRecordActions`).

## The view runtime (spec p2/29, p2/46)

`@kn/blocks/view-runtime` is the web renderer of the shared core's render tree. It is a subpath of
`@kn/blocks`, so an application that shows no view loads none of it.

- **The core decides.** `@kn/ui-core` (kn-ui-core as WASM) reads the render, admits it, watches
  it, re-admits it, and runs state, sources, bindings, visibility, dialogs, actions and the
  `flow` and `module` adapters. Every read is an `http` effect the host carries out
  (`web/host.ts`'s `clientHttp`, through `@kn/sdk`'s client); `@kn/ui-core`'s `src/host/`
  re-checks each path and external URL first.
- **One core per workspace.** The host (kn-shell's `CoreRuntimeProvider`) makes one
  `CoreRuntime` and provides it through `CoreRuntimeContext`. `CoreView` opens one session per
  target; a new target is a new session, so the state, reads and dialogs of an old one never
  paint under the new one.
- **Drawing.** The session's `TreeStore` holds the tree the patches update. `NodeView` reads one
  node with `useSyncExternalStore`, so a patch redraws only the nodes it names, and draws it
  through the registry: one Node component per key, given `ViewComponentProps<Model>`. A widget's
  interaction is an event (`dispatch`); a Node reads nothing and decides nothing.
- **Faults.** A node's fault stays in the node: an error boundary per node, the core's `pending`,
  `error` and `unsupported` statuses drawn in place, an action's `failure` with Retry and Cancel.
- **What stays on the web.** Host blocks (the shell's, a setup bundle's) are ordinary nodes with
  resolved props and no model, and keep their own reads. A setup block's draft goes through the
  host's draft port (`drafts.tsx`). A search's input debounce stays in the widget.

## Descriptors and the catalog (spec p2/09)

- Every exported component of `@kn/ui` and `@kn/blocks` has one `component.v1` descriptor in
  `src/descriptors/` (key `kn.<kebab export name>`): `propsSchema` (the JSON-able props in the
  props dialect, with `x-kn-ref`, `x-kn-bindable`, `x-kn-order`), `events` (`on<Name>`),
  `slots`, `testIds` (the root a block sets without a `testId` prop, and the parts it derives),
  `a11y`, `placements` (`route` for the three record pages; everything else code only until
  slice 29) and its own `version`.
- `@kn/ui/descriptors` and `@kn/blocks/descriptors` export them; `src/index.ts` never does, and
  Biome refuses a runtime import (K7). `pnpm run catalog` writes `packages/{ui,blocks}/catalog.json`
  (sorted by key, canonical pretty), which ship with the package; kn-shell merges them into
  `kn-shell/catalog/components.json`, and core installs that file (through a symlink) as the
  `components` collection.
- The checks: K1 (one descriptor per component export), K2 (valid `component.v1`, keys from
  export names; the schema is a symlink to kn-protocol's in `packages/sdk/src/schemas/`), K3 (descriptor and
  TypeScript props agree, through the TypeScript compiler API), K4 (rendered test ids), K5 (fresh
  `catalog.json`), K6 (stories carry no a11y notes), K7 (no descriptor in a harness chunk), K8
  (versions against the latest `sdk-web/v*` tag). [`testing.md`](testing.md) says where each runs.

## @kn/ui

- Tokens are CSS custom properties (`styles/tokens.css`, equal to `tokens.ts`, checked by a
  test); `styles/theme.css` maps them to Tailwind 4 classes. `applyTokens` writes through CSSOM,
  never a style element.
- i18n is a small message function: `createTranslate`, `I18nProvider`, `useT`, plurals through
  `Intl.PluralRules`. Each package exports its English messages (`uiMessages`,
  `blocksMessages`); the shell merges them.

### Picklists (p2/15)

Collection descriptors carry resolved `picklist.values`, restriction, dependency and generated
operator/operand metadata. Controls offer active choices in server order, retain historical
inactive labels, and filter dependencies using the current form record. They never silently
clear dependent business data. Multi controls hold and submit native ordered string arrays;
unrestricted additions preserve exact strings, including commas. `FieldValue` resolves labels
through the same options and displays unknown strings verbatim. Setup-list permission is not
needed to render a record field. The server remains authoritative for membership/dependencies.

Structured SDK queries accept string arrays for `containsAny`/`containsAll` and multi `eq`/`neq`,
encoded as JSON arrays. Scalar equality remains literal, and `in` retains its separate CSV
contract. List filter controls use generated operand metadata instead of splitting picklist
machine values. Invalid JSON array input is indicated locally while retaining the previous
valid query. Type generation continues deriving multi record/write types from `type: array`
and `items: {type: string}`; picklist labels are annotations, never enum-narrowed record values.

### Formula editor (p2/16)

`@kn/blocks` exports `FormulaEditor` over generated protocol definitions and the normal
`records()` client. The host supplies immutable collection field metadata, sample values and
computed names. Checking is server-authoritative; scalar preview alone lazily imports the
`@kn/formula` peer. Computed dependencies use the checked server preview. The editor owns no
record fetch, ambient clock or field save. See the blocks README for the public contract.

The multi-page browser harness uses strict entry signatures so loading a lazy shared module
from the standalone formula proof cannot execute the catalog app's mount code. Both entries
keep the same CSP, external scripts and exact WASM artifact verification.

Computed values use generated collection `computed/readOnly/returnType` and generated resource
`meta.formulaErrors`; shared field rendering never evaluates formulas or loads WASM. Forms and
inline edit exclude computed/read-only values; list query affordances exclude unsupported
computed targets. The `useFieldTypes` facade also retains checked generated `storageType` and
`storageConfig.many` independently of renderer/formatter, so schema consumers never infer logical
storage from presentation. Missing legacy metadata remains undefined.

Schema code generation preserves anyOf branch unions (including exact computed decimal
number/string/null reads and nested nullable arrays). A `writeOnly` property (spec p2/21) is in the generated create and update types and not in the
read type. Generated readOnly computed properties
stay absent from create/update types; the actual Core87 dynamic property is a regression fixture.

For computed read attributes, required means present: an explicit null branch remains in the
read type even for required NUMBER/TEXT/BOOLEAN results. Ordinary attribute/write nullability
semantics stay unchanged.
