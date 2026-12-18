# P10.20 — Calendars and cutoffs: working days, holidays, periods and cutoff times as effective-dated data

> **Status:** 🟡 Part 1 built (2026-12-16; R1–R24, R28–R30), on the branch `feature/p10-all`. Part 2 (R25–R27, the
> formula functions) is built (2026-12-16; 5 functions in the Rust engine, the shared vectors, the validation rule and seal condition hosts; the wasm and `@kn/formula` copies come from CI's rebuild; the client rules evaluator defers these functions to the server; the seeded views' create and edit forms remain pending). A security slice: it touches `core-jobs`
> (already a security path) and adds `core-calendars`, `core-api/src/calendars.rs` and `kn-core/src/calendar_tools.rs`
> to `.github/security-paths.yaml`, so Craig reviews it. A calendar write is admin-grade (R4).
>
> **Built differently from the draft:** `treeScope: tenant` is realized as `root-write` (a node reads, only the root
> writes, R4/R30); a packaged system collection may declare `rangeKeys` (an amendment to p2/48 R2: `SystemRangeKey`,
> and the `User`-origin guard in `core_query::constraint::range_key` is gone); the quota `quota.period-schedules-per-calendar`
> is `quota.schedules-per-calendar` (the duration-key check refuses the word `period`); a bad `workDays` answers
> `maxValue`/`uniqueItems`; a cutoff rule's unknown `schedule` is `400 reference`; the `calendar` setting has no `x-kn-ref`
> (calendars are not a config type); the flow tools default `at` to the instant the attempt started (the ToolCall has no
> step start time), and read through the step's transaction at the run's node, without a separate `flowAccess` gate;
> the test map names the tests as built (`core_calendars::eval::tests`, `records_it::calendars`).
>
> **Repos:** kn-protocol, kn-core (`core-jobs`, `core-flow-runs`, `core-formula`, `core-metadata`, `core-settings`,
> a new crate `core-calendars`), kn-sdk-web (`@kn/formula`, part 2), kn-shell (seeded views), kn-dev
> (acceptance, inventory) · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature. Today's Kelta has a cron scheduler with an IANA time zone and no business
> calendar. Read at `origin/main` `2112f4cbd`: `kn-core/crates/core-jobs/src/cron.rs` and `scheduler.rs` (slot
> arithmetic, DST rules), `core-formula/src/builtins.rs` (the builtin list: `TODAY`, `NOW`, `DATEDIFF`, no calendar),
> spec p3/01 (scheduled jobs), p3/08 (waits: `timestampPath`), p2/43 R8 (`calendar.week-start`), p9/03 R13
> (`treeScope: tenant`), p9/08 (node settings), p2/48 (range keys), p2/47 (seal rules).

"Spec pN/NN" names another slice and its terms are used as defined there: p3/01 (scheduled job, slot,
run, `SKIPPED` reasons, `cronInvalid`, `timeZoneUnknown`), p3/08 (wait, `timestamp`, `timestampPath`,
`States.WaitInvalid`), p2/48 (a range key: no two rows of one key may cover overlapping dates), p9/03 (`treeScope`),
p9/08 (a setting value at an org node, resolved nearest-first), p6/09 (bulk jobs, used to load holidays). p10/06
(calculation runs) and p10/05 (rate tables) pin a calendar's data as input; they do not define it.

## 1. Scope

Inventory rows: new `core.calendars.data`, `core.calendars.evaluate`, `core.calendars.schedules`,
`core.formula.calendar` (part 2).

**The jobs.** Work that runs on a business rhythm needs a shared notion of "a working day": pay, billing and
reporting periods end on a date; an input window closes at a cutoff time some working days before; a payment
moves to the next working day when the due date is a holiday; a daily job should not run on a bank holiday; a
record should stop accepting changes once its cutoff has passed. What counts as a working day differs by
country and region, by the week (some countries work Sunday to Thursday), and **changes over time** (a
holiday is added, a weekend moves). Today a tenant models this in each flow or rule by hand, and the platform
knows only cron expressions and `calendar.week-start`.

**What this slice makes work.** Calendars are **data**: records in a few small collections, effective-dated,
shared across the org tree. One service evaluates them and every surface that has a clock uses it.

1. **Calendar data**: `calendars` (a named calendar with a time zone and an optional parent),
   `calendar-rules` (the work week, effective-dated), `calendar-days` (a holiday or an extra working day, one
   per date), `period-schedules` (how periods repeat) and `cutoff-rules` (a cutoff as an offset in working days
   from a period boundary, at a local time).
2. **One evaluation core**, `core-calendars`: is a day a working day, add working days, roll a date to a working
   day, count working days between dates, the period that holds a date, the cutoff of a period and whether it
   has been reached.
3. **Surfaces**: a JSON:API creation resource `POST /api/calendar-evaluations`; flow tools (`calendar.*`) whose
   instants feed a `wait` state; **scheduled jobs** that run, skip or move on non-working days; and, as a
   separable part 2, formula functions valid in validation rules and seal rules (R25–R27).

It ships **no calendar content**: no country, no holiday list. A tenant, or a module package it installs,
loads its own (§5 Q2).

**Gate suites moved:** none. Black-box cases in `acceptance/automation/tests/calendars.spec.ts`
(`forSlice('p10/20')`) and `acceptance/api/tests/calendar-formulas.spec.ts` (part 2).

### Terms

| Term | Meaning |
|---|---|
| calendar | A `calendars` row: a key, a time zone, an optional parent. |
| working day | A date on which the calendar's chain says work happens (R6). Also "business day" in API names. |
| day | A civil date (`YYYY-MM-DD`), a label with no zone. An **instant** is an RFC 3339 timestamp with an offset. |
| chain | A calendar, its parent, its parent's parent, … (R3). |
| period | A span of dates produced by a period schedule: `{start, end}`, both inclusive dates. |
| reference date | The date a period or cutoff is asked about: any date inside the period. |
| cutoff | An instant: a local time on a working day computed from a period boundary (R14). |
| roll | Moving a non-working date to a working one by a named convention (R9). |

## 2. Behavior

There is nothing to keep from the reference. The rules are new.

### The data

| # | Rule |
|---|---|
| R1 | **`calendars` is a system collection** with `treeScope: tenant` (shared reference data: written at the root, read by every node, p9/03 R13), records, with history and events. Attributes: `key` (unique per tenant, `^[a-z][a-z0-9-]{0,62}$`, the reference every other surface uses), `displayName`, `description`, `timeZone` (an IANA name, `400 timeZoneUnknown` as p3/01 C5, required), `countryCode` (ISO 3166-1 alpha-2, optional, informational), `subdivision` (ISO 3166-2, optional, informational), `active` (default `true`), relationship `parent` (to `calendars`, optional). Nothing in code names a country or a region (rule 0). |
| R2 | **Variation by country, region and customer is separate calendars plus a setting.** A node of the org tree does not own calendar rows (they are `tenant`-scoped); it **names the calendar it uses** with the setting `calendar.default` (a string: a calendar key, scopes platform, tier, tenant and `org-node`, default `null`, p9/08 R1: the nearest node's value wins). Every surface that takes a `calendar` and gets none uses `calendar.default` resolved at the caller's bound node, else answers `400 calendarNotSpecified`. A customer with its own closure days gets a calendar whose `parent` is the national one (R3). |
| R3 | **Inheritance by `parent`.** A calendar's chain is itself then its ancestors, at most `calendar.max-depth` long (default 5). A `parent` that makes a cycle is `409 CALENDAR_CYCLE` (checked in the write's transaction under the tenant's calendar lock, so two concurrent writes cannot close a loop); a parent that is inactive or in another tenant is `400 reference`; deleting a calendar with children, rules, days, schedules or cutoff rules or that a scheduled job or a setting value names is `409 IN_USE`. The **time zone is the calendar's own** and is not inherited. |
| R4 | **Who writes.** Reading the five collections needs `read` on them through the profile (core's package grants it to the seeded profiles, so a flow's actor and a rule's caller can evaluate); writing needs the new system permission **`MANAGE_CALENDARS`** ("Edit working calendars, holidays and cutoffs. Admin-grade: they decide when scheduled work runs and when records stop changing"; `setupGrade: true`, granted by core's package to `System Administrator` only) and a **root** binding (p9/03 R13: a `tenant`-scoped collection is written by a root binding). Bulk loading uses bulk jobs (p6/09) as the owner, so the permission is checked per row. |
| R5 | **`calendar-rules` holds the work week, effective-dated.** Attributes: `calendar`, `effectiveFrom` (date, required), `effectiveTo` (date, optional: open-ended), `workDays` (a non-empty set of ISO weekdays 1–7: `[1,2,3,4,5]`, or `[7,1,2,3,4]` where the week is Sunday to Thursday; `400 minItems` when empty, `400 uniqueItems`), `note`. The collection has the **range key** (p2/48) `[calendar] [effectiveFrom, effectiveTo]`, so two rules of one calendar never overlap and the database enforces it (`409 RANGE_OVERLAP`). |
| R6 | **`calendar-days` holds exceptions, one per date.** Attributes: `calendar`, `date`, `kind` (`HOLIDAY`: not a working day; `WORKING`: a working day even if the work week says no), `name`, `note`. Unique key `[calendar, date]` (p2/05; `409` unique violation at `date`). A holiday is effective-dated by its date; a correction is an edit or a delete of the row, which has history (p2/30). At most `quota.calendar-days-per-calendar` rows per calendar (a `count` quota with `per: calendar`, default 5000, p2/06). |
| R7 | **Working-day resolution** for a date `D` and a calendar `C`: let `chain` be C's chain. (1) The **day exception** is the row for `D` of the **first calendar in the chain that has one** (a child can make a parent's holiday a working day, and the reverse); a `HOLIDAY` is not a working day, a `WORKING` is. (2) With none, the **work week** is the `workDays` of the first calendar in the chain that has a `calendar-rules` row covering `D`; `D` is a working day when its ISO weekday is in the set. (3) With no rule covering `D` anywhere in the chain, the date is **not defined**: the evaluation answers `422 CALENDAR_NOT_DEFINED` (`meta.date`, `meta.calendar`), never a guess. |
| R8 | **`period-schedules` says how periods repeat, effective-dated.** Attributes: `calendar`, `key` (`^[a-z][a-z0-9-]{0,62}$`, unique per calendar), `effectiveFrom`, `effectiveTo`, `unit` (`day`, `week`, `month`, `year`), `every` (integer ≥ 1), `anchorDate` (the first day of one period), `daysOfMonth` (optional, 1–31 integers ascending, only with `unit: month`: periods start on those days, `[1, 16]` for two per month; `31` and `30` mean "the last day" when the month is shorter). A weekly period is `week`/1, a fortnight `week`/2, a month `month`/1, a quarter `month`/3. Range key `[calendar, key] [effectiveFrom, effectiveTo]`. An `anchorDate` that is not on a start the pattern generates is `400 anchorInvalid`. |
| R9 | **`cutoff-rules` says when a period's cutoff is.** Attributes: `calendar`, `key` (unique per calendar and effective range), `effectiveFrom`, `effectiveTo`, `schedule` (a period schedule `key` of the **same calendar or its chain**, optional), `anchor` (`period-start`, `period-end`, `reference-date`), `offsetWorkingDays` (an integer −370 to 370: negative is before the anchor), `roll` (`following`, `preceding`, `modified-following`; default `following`), `localTime` (`HH:MM[:SS]`, default `23:59:59`), `description`. `anchor` is `reference-date` only without `schedule`, and `period-*` only with one (`400 anchorInvalid`). Range key `[calendar, key] [effectiveFrom, effectiveTo]`. |

### The evaluation core

| # | Rule |
|---|---|
| R10 | **Operations** (one function each in `core-calendars`; every answer is a value and a `meta.chain`, the calendars consulted). With a calendar `C` (a key; R2 when omitted): **`is-working-day(date)`** → boolean. **`roll(date, convention)`** → the date if it is a working day, else by convention: `following` the next working day, `preceding` the previous, `modified-following` the next unless it falls in the next month, then the previous. **`add-working-days(date, n, roll?)`** → for `n > 0` the n-th working day strictly after `date`; for `n < 0` the n-th working day strictly before; for `n = 0` `roll(date, roll ?? following)`. `date` itself need not be a working day. **`working-days-between(from, to)`** → the count of working days `d` with `from < d ≤ to` (negative when `to < from`, by the same definition mirrored). **`period(schedule, date)`** → `{start, end}`, the period of that schedule that contains `date` (`422 CALENDAR_NOT_DEFINED` if no schedule row covers `date`). **`periods(schedule, from, to, limit)`** → periods overlapping `[from, to]`, at most `limit` (≤ `calendar.max-list`, default 366). **`cutoff(rule, referenceDate)`** → the instant of R14. **`cutoff-reached(rule, referenceDate, at)`** → boolean: `at >= cutoff`. |
| R11 | **Bounds.** Any operation that walks dates looks at most `calendar.max-range-days` days (default 3660) from its start; beyond it `400 calendarRangeTooLarge` (`Calendar.RangeTooLarge`). `add-working-days` that finds no working day inside `calendar.max-shift-days` (default 31) of a step answers `422 CALENDAR_NO_WORKING_DAY` (a calendar of all holidays can't loop). Day rows are loaded once per evaluation for the needed window, for the whole chain, in one query each (no row per date). |
| R12 | **Dates and instants.** A `date` argument is a civil date. An **instant** argument (`at`) is RFC 3339 **with an offset** (`400` otherwise, as p3/08 C3's `timestampPath`); it is converted to a date **in the calendar's time zone** when an operation needs the day. A result instant is returned as `{instant, utc}` (RFC 3339 in the calendar's offset at that moment, and in UTC). No evaluation reads the server's clock except `at`'s default (R15). |
| R13 | **Time zone and DST are fixed by the data type, not settings.** A cutoff's local time is a wall-clock time in the calendar's zone on the cutoff date. A local time **skipped** by a DST change (a gap) resolves to the first instant after the gap; a local time **repeated** (an overlap) resolves to its first occurrence. (p3/01 C5 skips a gap slot because a job may miss a run; a cutoff must still exist.) The vectors include `America/New_York` and `Europe/Amsterdam` spring and autumn days. |
| R14 | **The cutoff of a period.** For `cutoff(rule, referenceDate)`: (1) take the schedule's `period(referenceDate)`, or with no schedule the reference date itself; (2) the anchor date is its `start`, its `end` or the reference date; (3) **roll** the anchor by the rule's `roll` to a working day; (4) `add-working-days` by `offsetWorkingDays` (no further roll: the result is a working day for a nonzero offset, and the rolled anchor for zero); (5) combine with `localTime` in the calendar's zone (R13). The answer includes the `period` and the rolled anchor in `meta`. |
| R15 | **"Now" is passed, not read.** The default of `at` is the **request's start time** (API), the **step's start time** (a flow tool: the step's `startedAt`, so a retried step has a new one and a resumed one the same), the **write's instant** (a rule, p4/11 C18's single request instant). A caller may pass `at` explicitly to test or replay, which is how a run reproduces a decision (p10/06). |
| R16 | **Everything is read as data, nothing is cached across requests.** The evaluation reads the five collections inside the request's `TenantTx` at the caller's node binding (all `treeScope: tenant`, so every binding reads them). It keeps a per-request memo only. A calendar edit is therefore visible to the very next request on every pod, and no registry of calendars exists that a pod could hold stale (CLAUDE.md rule 3). |
| R17 | **Failures are explicit.** Unknown calendar (a `calendar` key that names none, or an inactive one): `400 reference`; schedule or cutoff rule that names none: `400 reference`; a date outside every rule: `422 CALENDAR_NOT_DEFINED`. A chain longer than `calendar.max-depth` cannot exist (R3), so is not an evaluation error. |

### Surfaces

| # | Rule |
|---|---|
| R18 | **`POST /api/calendar-evaluations`** (JSON:API, a creation resource that is not stored: `201`, no `Location`, `Cache-Control: no-store`, the precedent of spec p5/16 C4's `module-action-calls`). Attributes: `operation` (`is-working-day`, `roll`, `add-working-days`, `working-days-between`, `period`, `periods`, `cutoff`, `cutoff-reached`), `calendar?`, `date?`, `days?` (an integer), `from?`, `to?`, `limit?`, `convention?`, `schedule?`, `rule?`, `referenceDate?`, `at?`. The answer has `result` (boolean, date, count, period, list or `{instant, utc}`) and `chain`. An attribute not used by the operation is `400 notApplicable`; a missing one is `400 required`. Field errors at `/data/attributes/<name>`. It needs `read` on `calendars`. A route-table snapshot test covers it (rule 7). |
| R19 | **Flow tools** (`flow-tools`, `kind: core`, `category: calendars`, usable from every trigger, `idempotent: true`, `timeoutSeconds` 10): `calendar.is-working-day`, `calendar.roll`, `calendar.add-working-days`, `calendar.working-days-between`, `calendar.period`, `calendar.cutoff`. Each is the matching R10 operation with the same parameters (`.$` queries over the run state) and returns the same value; `calendar.cutoff` returns `{instant, utc, reached, period}` with `at` defaulting to the step's start (R15). Errors (catchable): `Calendar.NotDefined`, `Calendar.NoWorkingDay`, `Calendar.RangeTooLarge`, `Calendar.Unknown`. The tools read as the run's actor at the run's node (p9/06 R18) and write nothing. |
| R20 | **Waiting for a cutoff needs nothing new.** `calendar.cutoff` returns an RFC 3339 instant with an offset, which is exactly what a `wait` state's `timestampPath` takes (p3/08 C3): `{type: "task", tool: "calendar.cutoff", parameters: {rule: "input-window", referenceDate.$: "$.input.periodDate"}, resultPath: "$.cutoff", next: "WaitForCutoff"}` then `{type: "wait", timestampPath: "$.cutoff.utc", next: …}`. A cutoff already past continues at once (p3/08 C2); one further than `flows.wait.max-seconds` is `States.WaitInvalid` (p3/08 C3). **A calendar edit after the wait began does not move that wait** (its due time is stored when the wait starts, p3/08 C4); a flow that must follow edits re-evaluates in a loop with a short wait. The spec documents this and adds no state type. |
| R21 | **Scheduled jobs and calendars.** `scheduled-jobs` gains `calendar` (optional, `x-kn-ref` to `calendars` by `key`, `onDelete: restrict`) and `onNonWorkingDay` (`run` default, `skip`, `next`, `previous`; a value other than `run` without `calendar` is `400 calendarRequired` at `onNonWorkingDay`). It is an ordinary column of the config type and in the tree and bundles (p2/20); a change is an ordinary plan step. |
| R22 | **Slot arithmetic with a calendar.** For each cron slot the scheduler takes its **civil date in the job's own time zone** (p3/01 C5), asks the calendar for that date (R7; the date is a label, so the calendar's zone does not matter here). A working day runs as today. A non-working day: `skip` records one `SKIPPED` run with the new reason `NON_WORKING_DAY` (p3/01 C10's reasons gain it) and moves `nextRunAt` to the next slot; `next` runs the slot's **same local time** on the next working day; `previous` on the previous working day (never before the previous slot's own date). A date outside every rule is `FAILED` `CALENDAR_NOT_DEFINED` for that slot, visible on the run, never silent. |
| R23 | **One run per local date.** When shifting makes two slots of one job land on one local date (a daily job whose Saturday slot moves to Monday, and Monday's own slot), they are **one run**: the job's `nextRunAt` is the earliest effective time, and the other slot is not enqueued (p3/01 R3 still holds: each effective slot runs at most once across replicas). `overlap` and `missedRuns` policies (p3/01 C6, C7) apply to the effective slots. |
| R24 | **Calendar edits move schedules.** A write to `calendars`, `calendar-rules` or `calendar-days` enqueues, in the same transaction (rule 8), one queue job `core.calendar.rescan` (payload: the calendar id; at most one pending per calendar) that recomputes `nextRunAt` for active scheduled jobs whose `calendar` is that calendar or any descendant, from now, in batches, each its own `TenantTx`. A holiday added today moves tomorrow's run before the tick that would have started it; a rescan that loses a race leaves a stale `nextRunAt` for at most one tick, because R22 is **checked again at the slot's due time**, which is the authority. `nextRunAt` stays a system-maintained column (p3/01 D3). |

### Part 2: formula functions (separable)

| # | Rule |
|---|---|
| R25 | **Functions** in the formula language (`core-formula` builtins, the shared vectors, the wasm wrapper and `@kn/formula`, as p2/47 R21): `ISWORKINGDAY(date [, calendar])`, `ADDWORKINGDAYS(date, n [, calendar])`, `ROLLDATE(date, convention [, calendar])` , `WORKINGDAYSBETWEEN(from, to [, calendar])`, `CUTOFFREACHED(rule, referenceDate [, calendar])` (true when the write's instant is at or past the cutoff). A `calendar` that is a literal is checked on save (`400 reference`); an expression (a field naming the record's country calendar) is checked at run time. Omitted: `calendar.default` at the write's node (R2). |
| R26 | **Valid only where a calendar can be read**: validation rules (p2/26) and the conditions of seal rules (p2/47 R3). Every other formula surface (derived fields, rollups, `applicableWhen`, view conditions, approvals conditions, `POST /api/formula-checks` without a rule context, the client rules evaluator) refuses them with `400 FORMULA_INVALID`, `meta.diagnostics[].code` `CALENDAR_UNAVAILABLE`, because a derived field is stored and would go stale, and the client has no calendar data. The client rules evaluator skips a rule that uses one (as p2/47 R20); the server evaluates every rule. |
| R27 | **A time-based seal** is the composition, with nothing new in the seal rule: `condition: CUTOFFREACHED("input-window", periodStart)` with `periodStart` a field of the record, so a record stops changing at its cutoff. The write is judged at the **write's instant** (p4/11 C18), and a calendar edit changes the verdict from the next write. An evaluation error (`CALENDAR_NOT_DEFINED`) refuses the write with p2/47 R14's `409 SEAL_RULE_ERROR` (fail closed), and a validation rule's evaluation error follows p2/26's rule for a formula error (to confirm in `core_metadata::rules`). |

### Limits and settings

| # | Rule |
|---|---|
| R28 | **Settings and quotas** (core's package, rule 1; namespace `calendar`, joining spec p2/43's `calendar.week-start`, which stays and is untouched): `calendar.default` (R2), `calendar.max-depth` (1–10, default 5, platform), `calendar.max-range-days` (31–36 600, default 3660, platform and tenant, at-most-inherited), `calendar.max-shift-days` (7–366, default 31), `calendar.max-list` (1–10 000, default 366), `calendar.max-batch` (1–1000, default 200: dates per `POST` that lists), the count quotas `quota.calendars` (default 200), `quota.calendar-rules-per-calendar` (500), `quota.calendar-days-per-calendar` (5000), `quota.schedules-per-calendar` (50) and `quota.cutoff-rules-per-calendar` (100). |
| R29 | **Audit.** A change to the five collections is a record change with history and an event as any (p2/30). A change to `scheduled-jobs.calendar` or `onNonWorkingDay` is a config change as any; no new audit category. |
| R30 | **Tenant isolation.** Calendar data is the tenant's: another tenant's calendars are invisible and unreferenceable (`400 reference`), and evaluation never reads across tenants. Node scope: `tenant`-scoped data is readable at every node and written at the root only (R4). |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Calendars are records, not config items and not code (R1).** A country has dozens of holidays a year, edited often, loaded in bulk (p6/09), with history; a config tree and a git review are the wrong tool. | yes | Data volume and edit rhythm; rule 1. |
| C2 | **No built-in calendars (§5 Q2).** The platform knows no country, region or holiday. | yes | Rule 0 and 1. |
| C3 | **A calendar is named, not found by node.** Nodes pick a calendar with the `calendar.default` setting (R2) rather than owning rows. | yes | Reuses p9/08's resolver; one place per customer to look. |
| C4 | **An undefined date is refused (R7).** A calendar with no rule for a year does not silently count Mon–Fri. | yes | A period close must not run on a guessed calendar. |
| C5 | **Cutoffs are working-day offsets from a period boundary, at a local time (R14).** No fixed "28th of the month". | yes | The common shape of an input window; fixed dates are the `offset 0` case. |
| C6 | **A scheduled job may follow a calendar (R21–R24)**; p3/01 C10's skip reasons gain `NON_WORKING_DAY`, `errorCode` gains `CALENDAR_NOT_DEFINED`. | yes | Cron expresses neither "last working day" nor "skip holidays". |
| C7 | **The seed definitions**: permission `MANAGE_CALENDARS`, the settings and quotas of R28, `core.calendar.rescan` as a queue kind (not a `job-types` entry: not schedulable). | yes | Rule 1. |
| C8 | **New refusal codes**: `CALENDAR_CYCLE`, `CALENDAR_NOT_DEFINED`, `CALENDAR_NO_WORKING_DAY` (`errors.yaml`); constraints `calendarNotSpecified`, `calendarRangeTooLarge`, `calendarRequired`, `anchorInvalid`; `FORMULA_INVALID` diagnostic `CALENDAR_UNAVAILABLE`; flow error names of R19. | yes | One code per refusal a client acts on. |

## 4. Not ported

Nothing. **Out of scope** (and where it goes):

| What | Where |
|---|---|
| Public-holiday content for any country | Not shipped (C2). A module package or a tenant import supplies it. |
| Recurring holiday rules ("the last Monday of May") | §5 Q1: `later`; the year's dates are rows. |
| Half days and early closes | `later`: a `calendar-days` kind `HALF_DAY` with a `closeLocalTime`, once a cutoff needs it. |
| Time-of-day business hours (open 09:00–17:00) and service-level clocks | p6/07 (support SLA) keeps its own clock; a later slice may reuse `calendar-rules`. |
| Lunar and religious calendars that need astronomical computation | Dates are data, entered for each year. |
| Personal calendars, scheduling a meeting | Not a platform feature. |

## 5. Open questions

For Craig. Each has my recommendation.

1. **Recurring holiday rules.** Holidays as dated rows means a yearly import (bulk, p6/09). A generator
   (`calendar-day-rules`: fixed day, nth weekday, offset from a named date) would expand rows for a year range.
   *Recommend `later`*: the import path works, an expansion is data-plus-engine work that can be added without
   changing R7 (the expanded rows are ordinary rows).
2. **Who owns the content?** The platform ships no calendars (C2). *Recommend that holiday packs be a
   package or a module* (`records/calendars.json`, `calendar-days.json`), installed like any package,
   updated by its owner; the platform's duty is the model, the checks and the evaluation. A calendar content
   service as a separate module is a business decision outside this repository.
3. **Default roll convention.** `following` (R9) is the common default; `modified-following` is the market
   convention for month-end payments. *Recommend `following`*, per cutoff rule in data, so each rule says
   what it means.
4. **Are formula functions in v1?** Part 2 (R25–R27) is the only part that touches the formula engine's four
   parity surfaces. *Recommend building R1–R24 first and part 2 as its own PR*; the API and the flow tools
   already cover flows, and part 2 only adds rules and time-based seals.
5. **Is the calendar's time zone enough for "the end of the day"?** A cutoff's `localTime` is in the
   calendar's zone (R13); a company with several zones sets one calendar per zone. *Recommend yes*: one zone
   per calendar keeps every answer unambiguous.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R30 | `calendars.spec.ts › a calendar needs a key and a known time zone; another tenant's calendars are invisible` | black-box (`TENANT_B_*`) |
| R2 | `calendars.spec.ts › a node's calendar.default is used when none is given; none is 400 calendarNotSpecified` | black-box (p9 stack) |
| R3 | `calendars.spec.ts › a parent cycle is 409 CALENDAR_CYCLE; deleting a calendar in use is 409`; `records_it::calendars::concurrent_parent_writes_cannot_close_a_loop` | black-box; kn-core DB |
| R4 | `calendars.spec.ts › a member cannot write a calendar; a non-root binding cannot; bulk rows are checked per row` | black-box |
| R5 | `calendars.spec.ts › overlapping rules of one calendar are 409 RANGE_OVERLAP; workDays must not be empty` | black-box |
| R6 | `calendars.spec.ts › one day per date; holiday and working exceptions` | black-box |
| R7 | `core_calendars::eval::tests::child_exception_beats_parent`, `…::rule_chain_picks_first_covering`, `…::undefined_date_is_not_a_guess`; `calendars.spec.ts › a date outside every rule is 422 CALENDAR_NOT_DEFINED` | kn-core unit; black-box |
| R8 | `core_calendars::periods::tests::vectors` and `core_calendars::eval::tests::run_vectors` (weekly, fortnight, monthly, quarterly, `[1,16]`, a month-end anchor, a leap year); `calendars.spec.ts › an anchor the pattern cannot generate is refused` | kn-core unit; black-box |
| R9, R14 | `core_calendars::eval::tests::add_between_roll_vectors`, `…::anchor_rules`; `calendars.spec.ts › a cutoff three working days before the period end` | kn-core unit; black-box |
| R10 | `core_calendars::eval::tests::add_between_roll_vectors` (shared file `kn-protocol/schemas/calendars/vectors.json`) | kn-core unit |
| R11 | `calendars.spec.ts › a range past calendar.max-range-days is 400; an all-holiday calendar is CALENDAR_NO_WORKING_DAY`; `core_calendars::eval::tests::loads_each_window_once` | black-box; kn-core unit |
| R12, R13 | `core_calendars::tz::tests::gap_and_overlap` (America/New_York, Europe/Amsterdam), `…::instant_to_date_in_the_calendars_zone`; `calendars.spec.ts › an instant without an offset is 400` | kn-core unit; black-box |
| R15 | `calendars.spec.ts › a flow's cutoff uses the step's start; an explicit at is honoured` | black-box |
| R16 | `calendars.spec.ts › a holiday written now is seen by the next evaluation`; `core_calendars::eval::tests::no_cache_outlives_a_request` | black-box; kn-core unit |
| R17 | `calendars.spec.ts › unknown calendar, schedule and rule are 400 reference` | black-box |
| R18 | `calendars.spec.ts › the evaluation resource answers each operation and is not stored`; route-table snapshot | black-box; kn-core unit |
| R19, R20 | `calendars.spec.ts › a flow waits for a cutoff: calendar.cutoff feeds a wait's timestampPath; a past cutoff continues at once; an edit after the wait started does not move it` | black-box |
| R21–R23 | `calendars.spec.ts › a daily job skips, moves forward or back on a holiday and records NON_WORKING_DAY; two slots on one date make one run`; `records_it::calendars::shifted_slots_run_once_across_replicas` | black-box; kn-core DB |
| R24 | `calendars.spec.ts › adding a holiday moves the next run`; `records_it::calendars::rescan_is_enqueued_in_the_write_and_deduped`, `…::stale_next_run_at_is_corrected_at_due_time` | black-box; kn-core DB |
| R25, R26 | `calendar-formulas.spec.ts › a validation rule uses the tenant calendar to admit working days; calendar calls are refused in formula checks and derived fields`; `core_formula::tests::calendar_functions_only_in_rules`; shared vectors run by Rust, wasm and TypeScript | black-box; kn-core unit; three runtimes |
| R27 | `calendar-formulas.spec.ts › a cutoff seals a past record and an undefined date fails closed` | black-box |
| R28 | `core_settings::seed::tests::calendar_settings_and_quotas` | kn-core unit |
| R29 | `calendars.spec.ts › calendar writes have history and events` | black-box |
| C1–C8 | `errors.yaml` check; `acceptance/metadata-contract` picks the five collections and the seeded views up by rule | kn-protocol; black-box |

Every rule in §2 and every change in §3 has a test above before the slice is built.

## 7. Contracts touched

kn-protocol: system collection definitions `calendars`, `calendar-rules`, `calendar-days`, `period-schedules`,
`cutoff-rules` (with `treeScope: tenant` and the range keys and unique key of R5, R6, R8, R9, which depend on
spec p2/48 for `rangeKeys`); `schemas/config/types/scheduled-jobs.v1.schema.json` (`calendar`,
`onNonWorkingDay`); `schemas/jobs` (the `SKIPPED` reason `NON_WORKING_DAY`, the run `errorCode`
`CALENDAR_NOT_DEFINED`); OpenAPI `openapi/core/calendars.yaml` (`GET|POST|PATCH|DELETE` of the five resources
through the generic record routes, and `POST /api/calendar-evaluations`, `x-kn-caller`, `x-kn-agent` per spec p8/04);
`flow-tools` package entries (`calendar.*` with `schemas/flows/calendar-tool-io.v1.schema.json`);
`schemas/calendars/vectors.json`; `errors.yaml` (C8); settings (`calendar.*`), quotas, the permission
`MANAGE_CALENDARS`; for part 2 the formula builtin list, `shared-parity.vectors.json`, the wasm wrapper and
`@kn/formula`. kn-core: a migration for the five tables (tenant-scoped, `org_node_reach` for `treeScope: tenant`,
p9/03 R11), `core.calendar.rescan` as a queue kind, `core-calendars`. Seeded views `core.calendars` (a
`kn.setup-tabs` view: calendars with their rules, days and schedules (`kn.setup-tabs` holds at most 4), the route `core.calendar-cutoffs` for the cutoffs; a day list takes a bulk upload)
under setup category `automation` (README design call 8: no kn-shell code).

## 8. Docs to update

`kn-core/CLAUDE.md` (the `core-calendars` crate row, the queue kind, the settings), `kn-core/docs/system-collections.md`,
`errors.md`, `docs/runbooks/calendars.md` (a job that did not run on a holiday; loading a year of holidays with a
bulk job; reading `meta.chain`), `kn-sdk-web` formula docs (part 2), `specs/p3/01-jobs-schedules.md` (the new
reason and the `calendar` columns, as an "Amended by spec p10/20" note), `inventory/features.yaml` (four rows),
`specs/p10/README.md` index, this status line. Not a security PR: it changes no path in
`.github/security-paths.yaml`; part 2's change to `core-formula` is not listed there either.

- The standalone `formula-checks` endpoint returns its normal `201` diagnostic resource with
  `valid: false` and `CALENDAR_UNAVAILABLE`. Saving a derived field using the same formula returns
  `400 FORMULA_INVALID`. The API acceptance cases exercise these responses and cutoff-based seals.
- Authorization uses the validation-rule compiler to track the record fields a hosted rule reads.
  The same field-visibility checks apply whether or not the rule calls a calendar function.
