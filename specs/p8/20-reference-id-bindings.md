# P8.20 — Reference ids in source bindings

> **Status:** ✅ Built (2026-12-29; spec by the extractor, 2026-12-09). It changes the two view
> checkers (kn-core `core-views`, `@kn/blocks`' `view-runtime/check.ts`) and no runtime reader. Q1
> needed no call: the runtime already does what it recommends (§5). Differences from the draft: §10.
> **Repos (directories of the kn-dev monorepo):** `kn-core/` (`core-views`), `kn-sdk-web/`
> (`@kn/blocks` `view-runtime/check.ts`), `kn-protocol/` (`schemas/ui/view-corpus.v1.json`, a
> render fixture), `kn-mcp/` (`docs/agents/views.md`), `acceptance/` · **Extractor session:** the
> session that adds this file · **Implementer session:** a different session
> **Reference:** none. Found while loading a tenant's staging configuration (a CPQ sample) into a
> local tenant on kn built from `main`: two of its views bind a record source's reference id, and
> `main` refuses both. Every claim about kn-dev was checked at `8797a9fdf` (`main`).

## 0. Why

A view cannot read a reference's id from a source. Two real "new record" forms need it:

| View | Binding | Job |
|---|---|---|
| a "new quote for this opportunity" form | `fieldControls.account.value = {"$source": "opp", "path": ["data", "relationships", "account", "data", "id"]}` | the new quote's account starts as its opportunity's |
| a "new quote line" form | `fieldControls.price_book_entry.filter.price_book = {"$source": "q", "path": ["data", "relationships", "price_book", "data", "id"]}` | the entry picker offers only the quote's price book's entries |

Both fail on `main` with `VIEW_BINDING_UNKNOWN` at `…/path/1`, "This path segment is not
allowed". Older kn accepted them only because it did not walk `fieldControls`' bindings; p8/18 B
made core-views walk map-typed props, so a tenant upgrade breaks both views.

**There is no sanctioned form today.** kn-core serves every reference field under
`relationships` only (`kn-protocol/openapi/core/records.yaml` → resource: "`attributes` holds every
served non-reference field … `relationships` holds every reference field"); there is no attribute
copy of the id and no `references` member. Both checkers refuse the segment `relationships`
everywhere in a `$source` path: core-views' `forbidden()` (`core-views/src/lib.rs:162`) and
`check.ts`'s `RESERVED` (`view-runtime/check.ts:52`). p8/11 R1 lists `relationships` as a
resource member but notes it is never reached (p8/11 §10 → R1's paths), and p8/15 R32 admits
`relationships.<f>` only on `kn.data-table` column paths. A `$formula` input is a `$source`
binding, so it cannot reach the id either.

**The refusal guards the wrong thing.** p2/29 §3 says "No property named `links`/`relationships`
is accepted inside an attribute subtree (JSON:API 1.1)": a rule about names inside a definition's
own maps. The prototype-pollution rule is a separate sentence (`__proto__`, `prototype` and
`constructor` are forbidden in every binding-accessible name and path). `forbidden()` merged the
two, so a path into a served document cannot name a member JSON:API puts there. The runtime
readers never refused it: kn-ui-core's `json::path_value` and `@kn/blocks`' `ownValue` refuse only
the three prototype names, and read own data members only. So only the checks change.

**p8/16's `derive` covers one of the two, not both.** The quote's account can be a derived field
(`{"expression": "oppAccount", "lookups": {"oppAccount": {"reference": "opportunity", "field":
"account"}}}`, p8/16 §1's own example), and a form that binds only `opportunity` then fills the
account live (R19) and the server stores it. That is the better design when every quote's account
must follow its opportunity. It is a data-model decision, though, not a view's: a form that only
*starts* from the parent's value, and every filter, still needs the id in a binding.

## 1. Scope

Inventory rows: `core.ui-meta.page-render` (the view language's checks).

A `$source` binding may read a to-one reference's id, `["data", "relationships", <field>, "data",
"id"]` (a `query` source: `["data", <index>, "relationships", …]`), in every binding position.
Both checkers admit exactly that shape and keep refusing every other use of `relationships` and
`links`, and every prototype name anywhere. The runtime does not change. Not here: a reference's
label in a `$source` binding (§4).

## 2. Behavior to keep

| # | Rule | Source |
|---|---|---|
| R1 | **The admitted shape.** In a `$source` path of a `record` or `query` source, `relationships` is admitted at the resource-member position only: segment 1 after `data` for `record`, segment 2 after `data, <index>` for `query` (p8/11 R1's positions). The segments after it must be a prefix of `<field>, "data", "id"` or `<field>, "data", "type"`. A path that stops early (`["data", "relationships", "account"]`) is valid, as p8/11 R1 allows for every path. | p8/11 R1; records.yaml `to-one-relationship` |
| R2 | **The field.** When the catalog knows the source's collection, `<field>` must be a field whose catalog entry has `references` (core-views `CollectionField.references`), else `VIEW_SOURCE_UNRESOLVED` at `…/path/<index of field>` (a reference, so p8/11 K1 applies: a draft saves, publishing refuses). When the source's `select` names fields, `<field>` is one of them, else `VIEW_SOURCE_PATH_INVALID` there: the read would not answer the reference and the binding would never find an id. A to-many relationship has no `data` to bind. | catalog.rs:95 |
| R3 | **Everything else stays refused.** `relationships` at any other position, in a path of an `aggregate`, `metric` or `module-route` source, or followed by anything R1 does not list (`meta`, `links`, a second field) is `VIEW_SOURCE_PATH_INVALID` at that segment, detail `A reference id is ["data", "relationships", <field>, "data", "id"]` (`query`: `["data", 0, "relationships", …]`). `links` stays refused everywhere (`VIEW_BINDING_UNKNOWN`, as today). `__proto__`, `prototype` and `constructor` stay refused in every segment, the field's included. | p2/29 §3 |
| R4 | **One rule in both checkers.** `forbidden()` keeps its three prototype names and `links` for every name and path; `relationships` leaves it and is decided by R1–R3 in `binding::result_shape` (core-views) and the `$source` branch of `check.ts`. `is_name` (state, source, action and input names) still refuses `relationships` and `links`, so p2/29's names rule is unchanged. kn-mcp's `show_view` and `plan_config` get the change through core-views, with no kn-mcp code. | p8/11 R1, p8/17 |
| R5 | **Typing.** A bound reference id is text (`binding::input_type` already types a path ending in `id` as `TEXT`, nullable), so a `$formula` input over it compiles. | binding.rs `input_type` |
| R6 | **At runtime** the binding resolves to the id string, or finds nothing when the reference is unset (`data: null` has no `id`), as any path into missing data does. In `fieldControls.<field>.value` the field then starts at its default (p8/18 R7), or empty. In `fieldControls.<field>.filter.<f>` that entry is left out of the search, so the picker offers every record the other entries admit (Q1). | p2/46 R24, p8/18 R7 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | `relationships` is admitted in a `$source` path, at one position and one shape. | yes: a definition `main` refuses now saves | The id is the only way to prefill or narrow from a parent record. The shape is fixed by JSON:API, so it can be checked exactly, as R1 checks `attributes`. |
| C2 | The checker splits p2/29's two rules: prototype names are refused everywhere; JSON:API's reserved names are refused as definition names, and allowed in a path only where the served document has them. | no | `forbidden()` merged them. The security protection (no prototype access) is unchanged, and the runtime readers already refuse only the prototype names. |
| C3 | No attribute copy of a reference id, no `references` member, no `$reference` binding tag. | no | Each adds a second way to say one thing. JSON:API already fixes where the id is; R1 checks that place exactly. |

## 4. Not here

| What | Why |
|---|---|
| A reference's label (`relationships.<f>.meta.label`) in a `$source` binding | The runtime sets it only for a `query` source's `include` (p8/15 R30), and a `record` source has no `include`. A text needing a parent's name reads the parent as its own `record` source. Add it with a `record` source `include` if a tenant needs it. |
| Two hops (the opportunity's account's owner) | A second `record` source keyed by the first one's id (`{"$source": "opp", "path": [… "id"]}` as its `id`) does it with R1 alone. |
| Keeping the form's value in step with the parent after the start | p8/16 R26: a starting value is read once. A value that must follow the parent is a `derive` (§0). |

## 5. Open questions

- **Q1. A filter bound to an unset reference.** When the quote has no price book, `filter.price_book`
  finds nothing. Options: (a) drop that filter entry, so the picker offers every
  entry; (b) match records whose field is empty; (c) keep the node-local error. **Recommended: (a)**
  — the picker stays usable, a narrowing that has nothing to narrow by is no narrowing, and the
  server's validation rules still decide what a save accepts. **Settled 2026-12-29: (a) is what the
  runtime does already.** `project::resolve_value` leaves a member whose binding finds nothing out of
  its map, so the schema, kn-ui-core and `RecordForm` do not change. The draft's claim that the node
  would draw an error was wrong; R6's fixture holds the behavior.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | Corpus cases `source-path-reference-id` (early stops and `type` too), `source-path-reference-id-query` | `view-corpus.v1.json` (core-views, `check.ts` and kn-ui-core admission run it) |
| R2 | `core_views::tests::a_reference_id_needs_a_selected_reference_field`; corpus cases `source-path-reference-not-a-reference`, `source-path-reference-not-selected` | kn-core unit; corpus |
| R3 | Corpus cases `source-path-relationships-misplaced` (wrong position, `meta`, an aggregate source, a module-route source) and `source-path-links-stays-refused`; `core_views::tests::label_path_needs_include` (a `meta.label` path stays refused); `__proto__` as the field in R2's test | corpus; kn-core unit |
| R4 | The corpus cases above, which both checkers run (`corpus.test.ts`); `core_views::tests::names_still_refuse_reserved_words` | corpus; kn-core unit |
| R5 | `… a_formula_input_over_a_reference_id_is_text` | kn-core unit |
| R6 | `kn-protocol/ui/conformance/render/models/kn.record-form.bound-reference.json` (a create starting from a parent's reference; an unset reference; a bound filter narrowing the search request, and Q1's unset entry left out) | conformance (kn-ui-core) |

## 7. Contracts touched

- `kn-protocol/schemas/ui/view-corpus.v1.json`: the cases above.
- `kn-protocol/schemas/ui/view.v1.schema.json`: a `$source` path segment may be `relationships`;
  the generated `packages/protocol/src/index.ts` follows.
- `kn-protocol/ui/conformance/render/models/kn.record-form.bound-reference.json` (new).

## 8. Docs to update

- p2/29 §3: the `links`/`relationships` sentence names definition names, and points to this slice
  for paths. p8/11 §10 → R1's paths, and p8/15 R32's "refuses every `relationships` segment":
  amended to point here.
- `kn-mcp/docs/agents/views.md` §2 (`$source` paths): the reference-id path, with the "new
  record from its parent" example.
- `kn-core/CLAUDE.md` (core-views).
- `inventory/features.yaml` `core.ui-meta.page-render`: a `built: slice p8/20` line.

## 9. PRs

One PR: both checkers, the corpus, the schema, the fixture and the docs, with the metric plan check
of p8/17 R10 (p8/09 R5).

## 10. Built, and what differs from the draft

- **Q1 needed no code** (§5), so `kn.record-form` keeps its schema and version.
- **R2 also checks `select`.** A source that names its fields and leaves the reference out would save
  and never prefill, with nothing to say why.
- **No new black-box case.** The checks are pure functions over the corpus, which both checkers run,
  and the fixture replays the form's reads and search.
