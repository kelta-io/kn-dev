# P10.03 — MONEY: an amount in a currency, exact, validated and never silently rounded

> **Status:** 🟡 Partly built (2026-12-16). Built: R1, R2 (the `money` attribute: `fields.money` column, kernel field,
> `money-field.v1` schema, `moneyBound`, `moneyKey`, the immutable mode and fixed code, a named currency must exist),
> R3 (two columns, no DB check constraint: the pipeline is the only writer), R4-R8 (the unique, range-key and
> unique-constraint refusals as `moneyKey`), R10-R11 (the `currencies` collection, migration `0260_money.sql`, the
> seeded ISO rows in `crates/core-catalogs/data/iso-4217.json`, `CURRENCY_RETAINED` on delete), R13 (`fx-rates`, the
> `fxPair` and `fxRate` checks, the exclusion constraint, `MANAGE_FX_RATES`), R14 (`RATE`), the settings
> `money.fx.default-source` and `query.aggregate.money-rounding`, C6 (a packaged definition declares `rangeKeys`:
> `CollectionSpec.range_keys`, p2/48 R2 relaxed for packages), `StorageType::Money`, `ColumnType::Char3`, `MONEY`
> and `RATE` replacing `CURRENCY`, rounding modes (pure), display and edit controls, CLI text form, document
> values, the record-form conformance fixtures, the per-tenant currency overlay (R10, R12: the tenant's
> `currencies` rows overlaid on the packaged ISO table, carried by `UserCollection`/`Field`, reloaded by the
> `currencies` `ConfigChanged`), R15 (`core_formula::resolve_rate`: direct pair, else inverse, never a third
> currency), R16-R24 in `core-formula`, `core-formula-wasm` and `@kn/formula` (`ValueType::Money`, the operators,
> `MONEY()`, `AMOUNT()`, `MINORUNITS()`, `CURRENCYOF()`, `MULTIPLY()`, `DIVIDE()`, `CONVERT()`, `FXRATE()`, 69 shared
> parity vectors), the derive freeze of rates (R20), R25 and R27 (`<f>.amount`, `<f>.currency` through
> `core_query::grammar::query_field`, the currency-closed rule with `meta.code moneyCurrencyOpen`, filters in minor
> units, a money sort by currency then amount), R30's in-memory filter (`eval.rs`), R31 (history tests), the
> `record.query` flow tool taking the member names, and the restored C12 test. **Also built (2026-12-16):** R28's answer shape (`_aggregate` returns a money object per currency group, `query.aggregate.money-rounding` rounds an average once; `core_query::aggregate::tests::a_money_measure_is_a_money_object`), R22's flow tool `money.convert` (`kn-core` `money_tools.rs`, `core_formula::convert_amount`, errors `Money.RateNotFound`, `Money.SourceRequired`, `Money.Invalid`; `authz_it::record_tools::money_convert_answers_the_evidence`), live formula-field evaluation of `CONVERT` and `FXRATE` with the tenant's rates and `money.fx.default-source` (`core-api/src/formulas.rs`, `Projection::warm`; `records_it::money::a_formula_field_converts_with_the_live_rates`), R31 (`records_it::money::history_carries_the_money_object`), R37's import side (a CSV or XLSX cell goes through `StorageType::from_text`: `12.50 USD`, a fixed field also `12.50`; a bad cell is left as text and fails its row at R6), and the metrics rule of R28 (a metric's `field` names a whole field, never `<f>.amount`, so a `MONEY` field is refused as a measure at save at `measure/field`, `core_authz::metrics::tests::a_money_measure_is_refused_at_save`; a currency-closed money total is the `_aggregate`). `blocks.check.moneyScale` is in `@kn/blocks`' `view-runtime/messages.json` (the shell's `ui-messages` seed holds no `blocks.*` keys). **Built (2026-12-16, later):** R26 (`ROLLUP_SUMMARY_MONEY`: `SUM`, `MIN`, `MAX` in exact minor units over a fixed-currency field, `moneyVariable` for a variable one, the rollup fixed to the same code, `422 ROLLUP_OVERFLOW` past `bigint`; deviation: no children is null, not zero, since a zero needs the exponent; `records_it::rollups::money_rollup_is_exact_and_overflow_is_422`). **Also built (R38, later):** an encrypted `MONEY` field (`StorageTag::Money`, tag 10: the wire object `{amount, currency}` is one envelope's plaintext, sealed in the main column, the currency column holds no plaintext; deviation from "each column sealed": one envelope under one field key, so the pair rewraps together by construction; no filter, sort or aggregate as for every sealed field; `core_protection::codec::tests::a_money_value_is_one_sealed_object`, `records_it::protection::an_encrypted_money_field_reads_back_as_its_plain_twin`). **Not built:** R29 (a quota `where` may not name a MONEY field; there is no sum meter in this codebase), R37's export side (there is no record export route yet), and the committed wasm (pending from CI: the "Formula WASM" job fails until it is rebuilt). **Also built (2026-12-29):** the MONEY control member of the render models (a form's control, a line's cell and an inline edit), and R35's read of the `currencies` rows by `kn-ui-core` itself (there is no manifest member). Deviations: `MONEY_CURRENCIES_UNAVAILABLE` is raised at evaluation, not compile
> time (the compile API has no environment); only `MONEY()` and `CONVERT` need the table (the other functions use
> the value's own exponent); a formula treats an inactive currency as known (R6's refusal stays on the write path);
> the overlay rides on the collection definition, not on a global registry (rule 3 holds: it changes only inside
> the `ConfigChanged` reload). Deviation: the attribute schema is `money-field.v1` (`money.v1` is the value schema, R4).
> Original status: ⚪ Draft (2026-12-15). Security slice by path: it changes `core-query` (`grammar.rs`,
> `sql.rs`, `eval.rs`), `core-metadata` (`store.rs`, `pipeline.rs`, `derive.rs`, `money.rs`, `currencies.rs`),
> `core-documents`, migration `0260_money.sql` and `kn-sdk-rust/crates/kn-db/src/ddl.rs`
> (`.github/security-paths.yaml`). Craig reviews the spec.
> **Repos:** kn-protocol, kn-core (`core-catalogs`, `core-model`, `core-storage`, `core-metadata`,
> `core-query`, `core-formula`, `core-formula-wasm`, `core-views`, `core-documents`,
> `documents-render`, `core-flows`), kn-sdk-rust (`kn-db`), kn-sdk-web (`@kn/formula`, `@kn/blocks`,
> generated types), kn-ui-core, kn-cli, kn-dev (acceptance, inventory) · **Extractor session:** the
> session that adds this file · **Implementer session:** a different session (CLAUDE.md → Spec
> workflow).
> **Reference:** none for the feature. Today's Kelta has `CURRENCY`, a `numeric(18,2)` amount and a
> free three-letter code. This spec reads Kelta Next's own `CURRENCY` path end to end at `origin/main`
> `2112f4cbd` (§1, "What exists"). Gap G05 of the customer plan names the need; the design below is
> its own.

"Spec pN/NN" names another slice and its terms are used as defined there: p1/03 (the closed storage
types), p2/05 (extended field types, companions), p2/16 (formulas), p2/27 (rollups), p2/03 (list and
aggregate grammar), p2/48 (range keys), p10/05 (lookups, which this spec uses for rates), p10/04
(the ledger, which uses this type).

## 1. Scope

Inventory rows: new `core.metadata.money-type`, `core.formula.money`; `field-type:CURRENCY` is
retired in the same change.

**The jobs.** A record holds an amount that is owed, paid, priced or budgeted. Users need it exact
(no float, no silent rounding), correct for every currency (the yen has no minor unit, the dinar has
three), never added across currencies by accident, converted only with a recorded rate, and shown the
way its currency is written. A formula, a rollup, an aggregate, a filter and a document must all
keep that promise, so it belongs in the platform, not in each tenant's rules.

**What exists.** `CURRENCY` is a `decimal` entry, `numeric(18,2)`, with one companion `currency_code`
(`core-catalogs/src`, `kn-core/metadata/system/records/field-types.json:22`). Consequences, each
checked in code:

- Every currency has 2 decimals: a yen amount stores `12.34`, a dinar loses its third digit. Rounding
  is silent, half away from zero (PostgreSQL's rule, p2/05 R1).
- The code is an independent attribute `<field>_currency_code`, written and queried on its own
  (p2/05 C3, C5). A `PATCH` that changes only the code changes the meaning of the stored amount.
- The code is any three capitals (`^([A-Z]{3})?$`), not a currency (`field-types.json:22`).
- A formula reads the amount as a plain exact number and the code not at all
  (`core-metadata/src/formulas.rs:59`, `logical_type`); `+` adds any two.
- A rollup `SUM` of `CURRENCY` adds across codes (p2/27 "A sum over `CURRENCY` carries no currency
  code"); `_aggregate` `sumOf` and metrics `sum` take it as a number (`core-query/src/aggregate.rs:104`,
  `core-authz/src/metrics.rs:162`).
- The display falls back to `formats.currency.default` when the record has no code
  (`kn-ui-core/.../display.rs:397-417`, `core-settings/src/seed.rs:716`) and prints two digits.

**What this slice makes work.** A `MONEY` field type that **replaces** `CURRENCY` (nothing is in
production, so there is one change and no expand/contract):

1. A value `{amount, currency}`; the amount follows the currency's ISO 4217 minor-unit exponent
   (R1–R9).
2. A seeded `currencies` reference collection (code, exponent, name, symbol, active) and an
   `fx-rates` collection (R10–R15).
3. Same-currency arithmetic and comparison in formulas, explicit rounding modes, conversion through
   a rate that is recorded (R16–R24).
4. Aggregates, rollups, filters and sorts that never mix currencies (R25–R30).
5. One JSON:API wire shape, history and events in the same shape, display and edit by exponent
   (R31–R37).

**Gate suites moved:** none. Black-box cases in `acceptance/api/tests/money.spec.ts` (new) and the
migrated `field-types.spec.ts`, `field-type-records.spec.ts`, `value-display.spec.ts`.

### What must change (every place `CURRENCY` is read today)

| Area | Where (at `2112f4cbd`) | Change |
|---|---|---|
| Catalog entry | `kn-core/metadata/system/records/field-types.json:22` | `CURRENCY` removed, `MONEY` added (R1); lower-case alias `currency` is dropped (§3 C2). |
| Storage types (closed set) | `core-catalogs/src/storage.rs` (`StorageType`, `column_type`, `coerce`, `accepts`, `normalize`) | new `StorageType::Money` (§3 C1, D1). |
| Column type | `kn-db` `ddl.rs` `ColumnType` | a `char(3)` variant (security path). |
| Column plan | `core-storage/src/plan.rs` `column_plans`, `columns_of`, reconcile, `definition.rs:269` | a money field plans two columns (R3). |
| Field attribute | `kn-protocol/schemas/config/types/fields.v1.schema.json` (beside `autoNumber`, `rollup`) | closed attribute `money` (R2). |
| Query | `core-query/src/grammar.rs` (`typed`, `query_field`), `aggregate.rs:104`, `sql.rs`, `eval.rs:169` | amount and currency sub-names, currency-closed rule (R25–R29). |
| Write checks | `core-metadata/src/validate.rs:169,222,237`, `store.rs:241,367` | exponent check, `bigint` bind (R4–R7). |
| Formulas | `core-formula/src/{types,value,builtins,coerce}.rs`, `core-metadata/src/formulas.rs:59`, `derive.rs:137`, `core-formula-wasm`, `@kn/formula` | `ValueType::Money`, `Value::Money`, functions (R16–R24). |
| Rollups | `core-metadata/src/rollups.rs:409` `fits`, `core-authz/src/field_access.rs` | new entry `ROLLUP_SUMMARY_MONEY` (R26). |
| Metrics and quotas | `core-authz/src/metrics.rs:162,185`, `core-metadata/src/quota/member.rs:276`, `core-settings/src/quota.rs:136` | metrics follow R25; a quota meter over `MONEY` is refused. |
| Display and format | `core-metadata/src/value_display.rs:52`, `core-views/src/value_format.rs`, `kn-ui-core/.../{display,fields,format}.rs`, `@kn/blocks` `FieldControl`, `FieldValue`, `decimal.ts` | renderer `money` (R33–R35). |
| Documents | `core-documents/src/{shape,templates}.rs`, `documents-render/src/{values,format,condition,template}.rs` (`Member::Currency`) | `Member::Money` (R36). |
| Import and export | `StorageType::from_text` (`storage.rs:149`), `bulk_jobs/create.rs:411`, `kn-cli/src/commands/records/coerce.ts:27` | text form `12.50 USD` (R37). |
| Search, history, protection | `core-search` (`search: none`), `core-metadata/src/history/data`, `kn-core/src/protection.rs:329` | follow the pair (R38). |
| Tests and fixtures | the 40 files listed by `git grep -w CURRENCY` (acceptance, kn-core unit and DB tests, `reference-definitions.json`) | migrated by hand to `MONEY` (§3 C2). |

## 2. Behavior

### The type and its storage

| # | Rule |
|---|---|
| R1 | The catalog has an entry `MONEY`: `storageType: money`, renderer `money`, `search: none`, no companions, no aliases, not unique. `CURRENCY` is not in the catalog (`400 Invalid field type: 'CURRENCY'` on a field write). A tenant field type may not use `storageType: money` (the entry's shape is fixed: `400 storageConfig`). |
| R2 | A `MONEY` field has a closed attribute `money` (kn-protocol `schemas/metadata/money.v1.schema.json`): `currency` is `{mode: "fixed", code}` or `{mode: "variable", allowed?}`; `min` and `max` are optional integers of **minor units**, allowed only with `mode: fixed` (`400 moneyBound` otherwise: a bound on a variable-currency field is a validation rule, because 100 means different sums in JPY and USD). `code` and every `allowed` item name a `currencies` row (`x-kn-ref`, by `code`, `onDelete: restrict`: `409 IN_USE`). `mode` is immutable after create (`400 immutable`); `code` of a fixed field is immutable; `allowed` may change, and removing a code does not touch stored values. A field with no `money` attribute is `{mode: variable}`. |
| R3 | **Two columns, one value.** A field with column `c` stores `c bigint` (minor units, signed) and `c_currency char(3)`. Both are null, or both set; the pipeline writes them as one (a write never changes one without the other). Postgres holds the invariant too if kn-db has a check-constraint op (`ck_<t>_<c>_money`; to confirm in `ddl.rs`: if none, the pipeline is the only writer and a unit test pins it). `c_currency` is a name of the collection like a companion's column: a clash with another field's column answers `409 COLUMN_NAME_CONFLICT` (p2/05 C8). It is not served as an attribute (R5). |
| R4 | **Wire value.** Served and accepted as one JSON object `{"amount": "1234.50", "currency": "USD"}`, an attribute of the resource. `amount` is always a JSON **string** of the form `^-?[0-9]+(\.[0-9]+)?$` (no exponent, no leading `+`, no number): a JSON number, a boolean or a malformed string answers `400 type` at `/data/attributes/<f>/amount`. `currency` is three capitals. Unknown members of the object are `400 type`. A fixed-currency field accepts the object without `currency` (the code is taken), and a `currency` that differs from the fixed code is `400 moneyCurrency`. A variable field without `currency` is `400 moneyCurrency` ("currency required"). The value is written or cleared as a whole: `null` clears both columns; a `PATCH` replaces the object, it never merges members. |
| R5 | **Served form.** The amount is always printed with exactly the currency's exponent in digits (`"12.50"` USD, `"1200"` JPY, `"1.234"` KWD; `-0` is `0`). A `null` field is `null`. No `_currency` attribute exists; sparse fieldsets (`fields[c]=price`) keep the object whole. |
| R6 | **Validation is exact, never rounding.** On write: the currency must be an active `currencies` row and, with `allowed`, listed (`400 moneyCurrency`, detail names no other tenant data); the amount's digits after the point must fit the exponent. Extra digits that are all zero (`12.500` USD, `5.0` JPY) are accepted as the exact value they are; any non-zero digit beyond the exponent is `400 moneyScale` (`0.5` JPY, `1.234` USD) at `/data/attributes/<f>/amount`. The minor-unit value must fit `bigint` and `min`/`max` (`400 moneyRange`; range ±9.22e18 minor units). Nothing is rounded anywhere on the write path. |
| R7 | **Where it runs.** The pure storage-type check (`StorageType::accepts`) tests the object's shape (R4). The exponent check is a pipeline validation step (stage 4, with the type rules) reading the currency table (R10), so a pure function never needs the catalog. A request's unchanged money value is not re-checked on a `PATCH` of other attributes, so a currency that was deactivated later does not block unrelated edits. |
| R8 | `required`, `default` and `defaultValue` apply to the whole object (a default is a valid value object, checked at save like a write). `unique`, a unique constraint, a range key and a sort-key use of a `MONEY` field are refused (`400 moneyKey`): no known job needs a unique amount. A `MONEY` field takes no `validation` type rules (no pattern, no length). |
| R9 | A field of this type cannot be `systemMaintained` except by a platform entry (rollup, R26) and cannot be a record's `ownerField`, display field or natural-key part (`400 moneyKey`). |

### Currencies and rates

| # | Rule |
|---|---|
| R10 | `currencies` is a system collection (kind `config`: a write is a version and a `ConfigChanged`; in the config tree and bundles; tenancy `tenant`, `treeScope: root-write`, so every binding reads and a root binding writes, p9/03 R25). Fields: `code` (STRING, `^[A-Z]{3}$`, natural key, immutable), `numericCode` (STRING `^[0-9]{3}$`, optional), `name` (required), `symbol` (≤ 10 chars), `exponent` (INTEGER 0–8, required, **immutable**), `active` (default `true`). The core package seeds ISO 4217 (the current alphabetic codes with their ISO exponents: JPY 0, USD 2, KWD 3). A tenant edits a packaged row's name, symbol and `active`, reverts it (p2/41 pattern), and adds its own three-letter code (a point scheme, a test currency) with its exponent. Every member reads it; `CUSTOMIZE_APPLICATION` writes. |
| R11 | **A currency is deactivated, never deleted.** A stored amount cannot be read without its exponent, so a `DELETE` answers `409 CURRENCY_RETAINED` (`detail`: "deactivate it instead"), for every row. `exponent` and `code` are immutable (`400 immutable`): changing the exponent would change what every stored minor-unit value means. An inactive currency is refused on new values (R6) and still served and formatted for values already stored. |
| R12 | **The exponent table.** Each pod holds a `CurrencyTable` (code to exponent, name, symbol, active) built at start and replaced **only** in the `ConfigChanged` handler for `currencies` (CLAUDE.md rule 3; a same-pod write refreshes by the same broadcast). The table is a read-only input to the pipeline, the formula host and the exporters; no code switches on a currency code. A stored code absent from the table at a read cannot happen after R11; if it does, the read is a defect (500) logged with the code, never a guess at an exponent. |
| R13 | `fx-rates` is a system collection (kind `data`: high churn, not in the config tree; `treeScope: root-write`). Fields: `base`, `quote` (STRING `^[A-Z]{3}$`, each must name a `currencies` row: a packaged validator, `400 moneyCurrency`; `base != quote`: `400 fxPair`), `rate` (type `RATE`, R14; `> 0`: `400 fxRate`), `source` (STRING ≤ 50, required: the publisher's name, free text), `validFrom` (DATE, required), `validTo` (DATE, empty means open-ended). It has one range key `{key: [base, quote, source], from: validFrom, to: validTo, scope: tenant}` (p2/48), so no two rates of a pair and source cover a day twice, enforced by Postgres. `rate` reads "one unit of `base` is `rate` units of `quote`". A publisher writes a day's rate as a one-day period (`validFrom = validTo`, closed dates, p2/48 R5) and a weekend rate as a three-day one: validity is stated, never inferred. Written with `MANAGE_FX_RATES` (new ordinary permission, `setupGrade: false`, held by no seeded profile; a module's service principal is granted it, p4/02); read by every member (to confirm how "every member" is expressed for a system collection with no `readPermission`). **p2/48 R2 ("a system collection takes none") must allow a packaged definition to declare `rangeKeys`** (§3 C6): a package-defined collection may, as it may declare unique constraints; the API still refuses them on a system collection. |
| R14 | The catalog gains `RATE`: `decimal`, `numeric(28,12)`, renderer `number`, `search: none`: a rate or a unit price with more precision than a minor unit (an hourly rate of 18.0625, a per-unit fee of 0.0125, an exchange rate). It is **not money**: it has no currency and no exponent, and it takes part in formulas as a number. It is what a tenant uses for any figure that is not "what is owed or paid". |
| R15 | **Rate resolution** (one function, used by `CONVERT`, `FXRATE` and the flow tool of R22): for `(from, to, asOf, source)`: (1) the direct pair `(from, to)`; else (2) the inverse pair `(to, from)`, used as a division (R19); else no rate (`FX_RATE_NOT_FOUND`). Never a third currency (a triangle is a pair row the publisher writes). `source` is the argument, else the setting `money.fx.default-source` (tenant scope, seeded `null`); with neither, `FX_SOURCE_REQUIRED`. The match is p10/05's range lookup on `fx-rates` keyed `(base, quote, source)`; at most one row can match. A rate older than the day asked for is never used silently: no row valid on `asOf` is not-found. |

### Formulas, arithmetic, rounding

| # | Rule |
|---|---|
| R16 | The formula language gains the logical type `MONEY` (`ValueType::Money`, JSON `MONEY`, in the Rust engine, `core-formula-wasm` and `@kn/formula` together; spec p2/47 R21's parity rule applies: shared vectors run by the three runtimes). A `MONEY` field reads as a money value (minor units and code), not as decimal text; a null reads as null. A formula field's `returnType` gains `MONEY` (immutable after create); its value is served in the wire form of R4 and never stored. |
| R17 | **Operators.** `money + money` and `money - money` need the same currency, else the evaluation error `MONEY_CURRENCY_MISMATCH` (null plus `meta.formulaErrors[field]`, p2/16; no implicit conversion, ever). Unary `-`, `ABS`, `MIN` and `MAX` of money, and the comparisons `= != < <= > >=`, follow the same rule. `money / money` of one currency is a **number** (exact quotient, the engine's division). `money + number`, `money * money` and `number - money` are type errors at compile time. |
| R18 | **`*` and `/` of money by a number are refused at compile time** (`400 FORMULA_INVALID`, diagnostic `MONEY_ROUNDING_REQUIRED`): a product has no defined minor-unit value until a rounding mode is chosen. Use `MULTIPLY(m, factor, mode)` and `DIVIDE(m, divisor, mode)`. `DIVIDE` by zero is the engine's `DIVISION_BY_ZERO`. |
| R19 | **Rounding modes** are a closed set named by a literal text argument checked at compile time: `HALF_EVEN`, `HALF_UP` (ties away from zero, the mode of the existing `ROUND`), `HALF_DOWN`, `UP` (away from zero), `DOWN` (toward zero), `CEILING`, `FLOOR`. An unknown or non-literal mode is `FORMULA_INVALID` (`MONEY_ROUNDING_MODE`). Each function rounds **once**, from the exact value (rational arithmetic as `core-formula/src/decimal.rs` does), to the result currency's exponent: no intermediate rounding. |
| R20 | **Functions.** `MONEY(amount, currency [, mode])` builds a money value from a number (or exact decimal text) and a currency text: without `mode`, an amount with a non-zero digit beyond the exponent is `MONEY_SCALE`; with it, rounded as R19; an unknown or inactive currency is `MONEY_CURRENCY`. `AMOUNT(m)` is the exact amount in major units (a number); `MINORUNITS(m)` the integer of minor units; `CURRENCYOF(m)` the code (text). `MULTIPLY`, `DIVIDE` as R18. `ISBLANK`, `IF`, `BLANKVALUE` take money as any value. Allocation of a sum into shares without losing a minor unit is not in this slice (§5 Q6). |
| R21 | **The engine takes the exponents as an input**, like the clock (`core-formula/src/env.rs`: "inputs, never ambient"): the host passes the `CurrencyTable` (R12) with `now` and `tz`. The server passes its pod's table; the shell passes the served `GET /api/currencies` rows; a host that passes none cannot compile a formula that calls `MONEY`, `MULTIPLY`, `DIVIDE`, `AMOUNT` or `CONVERT` (`MONEY_CURRENCIES_UNAVAILABLE`). |
| R22 | **Conversion.** `CONVERT(m, to, asOf, mode [, source])` returns `m` in currency `to` using R15, rounded once with `mode` (a literal, required: there is no default rounding). Direct pair: `minor' = round(minor x 10^(e_to - e_from) x rate)`. Inverse pair: `round(minor x 10^(e_to - e_from) / rate)`, exact division, never a rounded reciprocal. Same currency returns `m` unchanged. `FXRATE(from, to, asOf [, source])` returns the rate applied as a number (for an inverse pair the stored rate's reciprocal, rounded half-even to 12 digits, for display only: `CONVERT` does not use it). `asOf` is a DATE; a null `asOf` or `m` is null. `CONVERT` and `FXRATE` are server-evaluated lookups with every rule of p10/05 (limits, determinism, read as the evaluating binding). **A conversion that must be kept on a record** records `{rate, rateSource, rateDate}` beside the result, and a formula returns one value, so the flow tool `money.convert` returns the whole evidence: `{amount, base, quote, rate, inverse, rateSource, rateDate}` (`rate` is the stored rate, `rateDate` the matched row's `validFrom`, `inverse` true when R15 (2) applied). A flow writes them to the record's own fields. Tool errors: `Money.RateNotFound`, `Money.SourceRequired`, `Money.Invalid`. |
| R23 | **Derived fields** (`derive`, p8/16) and **validation rules** take money like any value: a derive whose target field is `MONEY` must have an expression of type `MONEY` (`derive.rs:137` gains the case). Because `derive` stores its value at write time, a `CONVERT` inside it **freezes** the rate used on the write; a formula field computes live. Both are legitimate and the setup help text says which is which. |
| R24 | `LOOKUP` of a `MONEY` field of another collection (p10/05) returns money. Approvals, rules and decision tables (p10/05) accept money inputs and compare them by R17. A flow `choice` state compares JSON numbers only; to branch on money, use a decision table or a formula check (to confirm how p3/02's `choice` reads a decimal string: do not rely on lexical order). |

### Query, aggregate, rollup

| # | Rule |
|---|---|
| R25 | **The currency-closed rule.** No operation of the platform adds, orders or averages amounts of different currencies. An operation over a `MONEY` field is *currency-closed* when the field is `fixed`, or the request pins one currency (a `filter[<f>.currency][eq]`), or (for `_aggregate`) groups by `<f>.currency`. Otherwise it answers `400 INVALID_QUERY` with `meta.code` `moneyCurrencyOpen` and a detail naming the three ways out. This one rule governs R26–R29. |
| R26 | **Rollups.** A new catalog entry `ROLLUP_SUMMARY_MONEY` (storage `money`, platform-derived, always `systemMaintained`) takes `SUM`, `MIN`, `MAX` (and `COUNT`, which is a plain number, so it stays on `ROLLUP_SUMMARY`) over a **fixed-currency** `MONEY` field; a variable one is `400 ROLLUP_INVALID` (`meta.reason: moneyVariable`). The rollup field is itself fixed to the same code. The sum is an exact `bigint` sum; past `bigint` the child's write is `422 ROLLUP_OVERFLOW` (p2/27). A total over a variable-currency field is an `_aggregate` grouped by currency (R28) or a flow. `ROLLUP_SUMMARY` over `MONEY` is `400 ROLLUP_INVALID`: it no longer sums money as a number. |
| R27 | **Filter and sort.** A `MONEY` field is addressed by two query names: `<f>.amount` and `<f>.currency`. `filter[<f>.currency]` takes `eq`, `ne`, `in`, `isnull`; `filter[<f>.amount]` takes `eq`, `ne`, `gt`, `gte`, `lt`, `lte`, `in`, `isnull` and needs the field to be currency-closed through a fixed field or one `filter[<f>.currency][eq]` in the same request (R25). An amount value is parsed with R6's rule for that currency and compared **as minor units** (`bigint`, exact; a value with digits beyond the exponent is `400 INVALID_QUERY`, not rounded). `filter[<f>]` alone takes `isnull` only. `sort=<f>` orders by currency code, then minor units (a stable, never mixed order); `sort=<f>.amount` needs currency-closure. The sub-names are one chokepoint: `core_query::grammar::query_field` (a security path) resolves them to the two columns, never from the request text. |
| R28 | **`_aggregate`.** `sumOf`, `minOf`, `maxOf` over a `MONEY` field return a money value per group, exact (`SUM(bigint)`), and need R25 (grouping by `<f>.currency` is the usual form). `avgOf` returns money rounded to the exponent by the setting `query.aggregate.money-rounding` (one of R19's modes, seeded `HALF_EVEN`, platform and tenant scope) once, from the exact quotient. `groupBy=<f>.currency` is allowed; `groupBy=<f>` and `groupBy=<f>.amount` are `400 INVALID_QUERY`. The `record.aggregate` flow tool and the `metrics` config type (`core-authz/src/metrics.rs`, p2/43) take the same rules: a metric `sum` of a `MONEY` field must be currency-closed at save (`400` at the measure's pointer). |
| R29 | **Quotas.** A member quota or node quota meter may not sum a `MONEY` field (`core-settings/src/quota.rs:136` and `core-metadata/src/quota/member.rs:276` stop listing `CURRENCY`; `400` at save). A quota in money is out of scope. |
| R30 | **Cursor, include and the realtime socket** carry the money object like any attribute; a `filter` subscription on `<f>.amount` follows R27 (the subscription's scope decides in memory with `eval.rs`, which compares minor units). |

### Clients and surfaces

| # | Rule |
|---|---|
| R31 | **History and events** carry the same object (`record.updated` `data`, `previousData`, `written`, a `_history` version's diff): one value, one diff entry. A change of currency alone is a change of the value. The generated TypeScript type is `Money = {amount: string; currency: string}`. |
| R32 | **Compatibility with the platform's other value paths**: `PERCENT`, `RATE` and `DOUBLE` stay numbers and keep their formats. A `kn.stat` or chart measure over a number (not `MONEY`) keeps the `currency` format with the tenant's `formats.currency.default`; that setting is renamed in its help text to say it applies to non-`MONEY` numbers only. |
| R33 | **Renderer `money`** replaces `currency`: the control is an amount input whose step and digit count come from the currency's exponent and a currency picker (a variable field shows the active currencies in `allowed`; a fixed field shows the code, not editable), bound to the one object. The control refuses digits beyond the exponent as the user types, and the form refuses on submit (client-side only: the server's R6 is authoritative). |
| R34 | **Display.** The value shows in its own currency's format (`kind: currency`, the currency from the value, digits from the amount string's own fraction). A `format.currency` member on a `MONEY` field is `400 formatMismatch` (`value_display.rs`: the field takes `["currency", "number"]` and the currency is the value's, not the format's). `format.digits` below the exponent is refused for a stored value (it would display a rounded money as exact); `notation: compact` and `accounting` stay; compact rounds as p8/14 R14 says (`€1.2M`), so the amount's own digits are no floor for it. A null shows the missing placeholder. A list with variable-currency amounts shows each in its own currency, and never a total (R25). |
| R35 | `kn-ui-core` and `@kn/blocks` take the value shape and the exponent from the value and the served `currencies`, not from a constant 2 (`display.rs`, `fields.rs:448`, `fields.rs:647` currently build `{amount, currency_code}` from a field and its companion). Web and Apple share the one core. The core reads the rows itself (`GET /api/currencies`, paged by `code`, one read per session), as it reads `field-types`; no host and no manifest supplies them, so a saved view's form, a wizard, an inline edit and a line grid work alike. It asks only when a block that edits has a money field, never in a read-only session. The block does not wait: the picker and the digits fill in when the read answers, and a failed read is asked again when a money value changes. Inactive rows are read too: they are not offered, but a stored amount keeps its digits (R11). |
| R36 | **Documents.** A document template's `kind: currency` value reads the money object (`documents-render` `Member::Currency` becomes `Member::Money {minor, currency}`), formats it with the currency's exponent in the render locale, and refuses a `format.currency` that differs from the value's code. `condition.rs` compares money by R17 (a template condition across currencies is `renderFailed` at the node). |
| R37 | **Text form.** A spreadsheet import cell, an export cell and the CLI read and write `"<amount> <CODE>"` (`12.50 USD`; a fixed field also takes the bare `12.50`). `StorageType::from_text` parses it; the cell is then checked by R6, per row (a bad cell fails its row, as every import error does, p6/09). A header `price` is the whole value; there are no `price.amount` columns. |
| R38 | **Search** does not index it (`search: none`). **Field protection** (`encrypted: true`) is kept: the two columns are `bytea`, sealed each with its value as `CURRENCY`'s were (`protection.rs:329`), the wire object unchanged, no filter, sort or aggregate on it (p2/21 R8). To confirm in the implementation: the pair is sealed under one field key and rewrapped together (`rewrap` covers both columns). **Agent tools** (`kn-protocol/generated/agent-tools.json`) and the OpenAPI components are generated from the schemas; no hand edit. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | A new closed storage type `money` (two columns), instead of an entry over `integer` plus a companion. | yes (a new type) | Companions are independent attributes written alone (p2/05 C3); a money value is one thing that must change as a whole, or the stored minor units change meaning. The storage-type set is the platform's closed mechanism, and a new type is a kn-core release (storage.rs header). Rule 1 holds: *which* currencies exist is data (R10); only the shape is code. |
| C2 | `CURRENCY` is removed and `MONEY` replaces it, in one change; the alias `currency` is dropped; every fixture, test and seed that names `CURRENCY` is migrated. | yes | Nothing is in production (no expand/contract). Keeping both types keeps the silent-rounding one reachable. |
| C3 | Amounts are strings on the wire, in an object with the currency. Today a number plus a sibling attribute. | yes | A number loses digits (p2/05 D9 already serves long values as strings); one attribute cannot lose its currency. |
| C4 | Validation refuses extra non-zero digits instead of rounding (`1234.567` read back `1234.57` before). | yes (`400 moneyScale`) | The brief of the type. |
| C5 | New settings: `money.fx.default-source`, `query.aggregate.money-rounding`. New permission `MANAGE_FX_RATES`. New catalog entries `MONEY`, `ROLLUP_SUMMARY_MONEY`, `RATE`. New error codes `moneyScale`, `moneyCurrency`, `moneyRange`, `moneyBound`, `moneyKey`, `fxPair`, `fxRate` (400), `CURRENCY_RETAINED` (409), the query meta code `moneyCurrencyOpen`, formula diagnostics `MONEY_ROUNDING_REQUIRED`, `MONEY_ROUNDING_MODE`, `MONEY_CURRENCIES_UNAVAILABLE`, runtime errors `MONEY_CURRENCY_MISMATCH`, `MONEY_SCALE`, `MONEY_CURRENCY`, `FX_RATE_NOT_FOUND`, `FX_SOURCE_REQUIRED`. | yes | One code per refusal a client can act on (`errors.yaml`). |
| C6 | p2/48 R2 is relaxed for packaged definitions (R13). | no | `fx-rates` needs a range key and is a system collection. |
| C7 | A `char(3)` column type in `kn-db`. | no | R3. |

## 4. Not ported

Nothing is ported. Out of scope, by design: sourcing exchange rates (a module with `MANAGE_FX_RATES`
fills `fx-rates`); a ledger (p10/04 uses this type); multi-currency totals by implicit conversion
(never); per-tenant custom rounding of display; cryptocurrencies and exponents above 8; a fraction
of a minor unit (a `RATE` field holds those).

## 5. Open questions

For Craig. Each has my recommendation.

1. **One object or a number plus a sibling code?** C3 and R4 serve `{amount, currency}` as one
   attribute. The alternative keeps today's `price` plus `price_currency`. *Recommend the object*:
   a `PATCH` of the code alone cannot change what the amount means, and a client reads one value.
   The cost: filter and sort need the two sub-names of R27.
2. **A rate's date: a validity period or an observation date?** R13 uses `validFrom`/`validTo` so
   `fx-rates` is a range-keyed table and p10/05's one lookup serves it, with no "latest before" rule
   and no staleness setting. The customer plan says `asOf`. *Recommend periods*: a publisher fills a
   weekend by stating its validity, and a missing day is a refusal, not a guess. `rateDate` in the
   evidence is the matched `validFrom`.
3. **Delete currencies?** R11 forbids it. *Recommend as written*: a stored amount is unreadable
   without its exponent, and a deactivated currency costs nothing.
4. **`min`/`max` only on fixed fields.** R2. *Recommend as written*; a variable-currency bound is
   a validation rule using `AMOUNT` and `CURRENCYOF`.
5. **Mixed-currency `_aggregate` without a group by currency:** R25 refuses. The alternative is to
   group by currency implicitly. *Recommend refusing*: a total the client did not ask by currency is
   the bug this type exists to remove.
6. **Allocation.** Splitting a sum into shares with no lost minor unit (largest remainder, remainder
   to the earliest share) is common for invoices and fees. *Recommend a later slice* as a formula
   function and a flow tool; the data model here does not change.
7. **`HALF_UP` naming.** R19 names ties-away-from-zero `HALF_UP` to match the existing `ROUND`.
   Some standards call it half-away; the table states the rule. *Recommend keeping the name* and
   the table text in the help.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, C2 | `money.spec.ts › MONEY is in the catalog, CURRENCY is not`; `core_catalogs::field_types::tests::money_replaces_currency` | black-box; kn-core unit |
| R2 | `money.spec.ts › the money attribute: fixed, variable, allowed, bounds, immutability`; `›  a currency a field names cannot be deleted` | black-box |
| R3 | `core_storage::plan::tests::a_money_field_plans_two_columns`; `collections::it::p10_03::money_columns_follow_their_field`; `kn_db::ddl::tests::char3_column` | kn-core unit; DB test; kn-sdk-rust unit |
| R4, R5 | `money.spec.ts › the wire value is a string amount and a code; numbers and partial objects are refused`; `› the served amount has exactly the exponent's digits` | black-box |
| R6 | `money.spec.ts › JPY refuses 0.5, USD refuses 1.234, KWD takes 1.234, trailing zeros are exact, bigint overflow is moneyRange` | black-box |
| R7 | `core_metadata::validate::tests::money_exponent_check_uses_the_table`; `money.spec.ts › an unchanged old value is not re-checked on an unrelated PATCH` | kn-core unit; black-box |
| R8, R9 | `money.spec.ts › a money field refuses unique, keys and ownership` | black-box |
| R10, R11 | `money.spec.ts › currencies are seeded with ISO exponents; a tenant adds one; delete is CURRENCY_RETAINED; exponent is immutable` | black-box |
| R12 | `kn_core::currency_table::tests::refreshes_only_on_config_changed`; `acceptance/api › a currency added on one pod is read on the other` | kn-core unit; black-box (split stack) |
| R13, R15 | `money.spec.ts › fx-rates refuses overlap (RANGE_OVERLAP), bad pairs and non-positive rates`; `› direct and inverse resolution, source default, not-found` | black-box |
| R14 | `core_catalogs::field_types::tests::rate_entry`; `money.spec.ts › RATE keeps 12 decimals and is a plain number in formulas` | kn-core unit; black-box |
| R16, R21 | `core-formula` shared vectors `money.vectors.json` (arithmetic, comparison, mismatch, rounding, constructor) run by Rust, wasm and TypeScript | unit, three runtimes |
| R17, R18, R19 | `core_formula::tests::money_operators`, `…::rounding_modes_table`, `…::multiply_divide_round_once`; `formulas.spec.ts › money * number is refused at save` | kn-core unit; black-box |
| R20 | `core_formula::tests::money_constructor_scale_and_mode` | kn-core unit |
| R22 | `core_formula::tests::convert_direct_and_inverse_exact`; `money.spec.ts › CONVERT and FXRATE`; `flows.spec.ts › money.convert returns the evidence` | kn-core unit; black-box |
| R23 | `core_metadata::derive::tests::money_derive_freezes_the_rate`; `money.spec.ts › a derive keeps the rate of the write day` | kn-core unit; black-box |
| R24 | `money.spec.ts › decision table and lookup take money` (with p10/05's cases) | black-box |
| R25–R28 | `money.spec.ts › filter and sort by amount need one currency`; `› _aggregate groups by currency, refuses open sums, avg rounds by the setting`; `core_query::grammar::tests::money_names_resolve_to_columns`; `› a rollup over a variable money field is ROLLUP_INVALID` | black-box; kn-core unit |
| R26 | `records_it::rollups::money_rollup_is_exact_and_overflow_is_422` | kn-core DB test |
| R29 | `core_settings::quota::tests::money_is_not_a_meter_field` | kn-core unit |
| R31 | `money.spec.ts › history and events carry the object`; `acceptance/realtime › a money filter subscription` | black-box |
| R33–R35 | `FieldControl.test.tsx › money edits amount and currency by exponent`; `FieldValue.test.tsx › money shows its own currency`; `kn-ui-core display::tests::money_digits_from_the_value`; `value-display.spec.ts › currency format on money`; `kn-ui-core models::money_tests`; `RecordForm.node.test.tsx › writes a money object and a geolocation with their field on a create`; `RecordPage.core.test.tsx › offers the served currencies in an inline money edit`; `KeltaKitTests MoneyControlTests`; `kn-shell blocks.test.tsx › a form with a derived field lists every currency on create`, `… on edit`; `ui-runtime money-form.spec.ts › a saved view's form enters, changes and inline edits a money value` | kn-sdk-web, kn-ui-core, kn-apple unit; black-box |
| R36 | `documents-render::format::tests::money_member`; `documents.spec.ts › a money value renders in its currency` | kn-core unit; black-box |
| R37 | `bulk-jobs.spec.ts › a money cell is "12.50 USD"; a bad cell fails its row`; `coerce.test.ts › money` | black-box; kn-cli unit |
| R38 | `core_protection::it::money_pair_is_sealed_and_rewrapped_together`; `field-protection.spec.ts › encrypted money` | kn-core DB test; black-box |
| C1, C7 | `core_catalogs::storage::tests::money_storage_type`; `kn_db::ddl::tests::golden_money_column_sql` | unit |

Every rule above and every change in §3 has a test before the slice is built.

## 7. Contracts touched

kn-protocol: `schemas/metadata/money.v1.schema.json` (new); `schemas/config/types/fields.v1` (the
`money` attribute, the `formula.returnType` enum); `schemas/metadata/field-type.v1` (the `money`
storage type); `errors.yaml` (§3 C5); `schemas/metadata/formula-diagnostic.v1` (new codes);
`openapi/core/records.yaml` (query names, the money object schema `money.v1` as a reusable
component); `schemas/config/types/metrics.v1` (R28); the `flow-tools` catalog record `money.convert`
and `kn-core/metadata/system/records/{field-types,permissions}.json`; two system collection
definitions `currencies.json`, `fx-rates.json` with the seeded `currencies` rows;
`setting-definitions.json` (two settings). Generated types and agent tools by `pnpm generate`.
kn-core: a migration for the `fx-rates` and `currencies` tables and `MANAGE_FX_RATES`; the catalog
and storage crates; the formula crates and the wasm package; `core-views` and `value_display`
(R34); `core-documents` and `documents-render`. kn-sdk-rust: `kn-db` (`ddl.rs`, `ColumnType`).
kn-sdk-web: `@kn/formula`, `@kn/blocks`, generated `core.ts`. kn-ui-core: `display.rs`, `fields.rs`,
`format.rs`. kn-cli: `coerce.ts`.

## 8. Docs to update

`kn-core/docs/field-types.md` (generated), `schema.md` (two columns, `char(3)`), `system-collections.md`
(`currencies`, `fx-rates`), `config-types.md`, `errors.md`, `query.md` (the sub-names and R25),
`flows.md` (`money.convert`); `kn-core/CLAUDE.md` package map; `kn-sdk-web` formula and blocks docs;
`kn-ui-core/CLAUDE.md`; `kn-protocol/README.md`; `inventory/features.yaml` (two rows, `field-type:CURRENCY`
removed); `specs/p2/05-extended-field-types.md` status note ("`CURRENCY` replaced by p10/03");
`specs/p2/README.md` and `specs/README.md` indexes; this status line. A **security PR** (paths in the
status line), so it waits for Craig's review.

- Live API acceptance covers fixed-currency rollup precision, overflow rollback, rejection of a
  variable-currency rollup source, and encrypted MONEY round trips and filter refusal (R26, R38).
