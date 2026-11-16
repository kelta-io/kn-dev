# Runbook: search

Search (spec p2/32, `docs/query.md` → Search) keeps one `kn_data.search_document` row per
indexable, non-blank field value of a user record. The `search indexer` work consumer
(`kn-core-search-indexer` on `KELTA_RECORDS`) re-reads each changed record and replaces its rows;
the `search reindex` task in every `serve` process runs retries, reindex jobs and coverage walks.
Every table here holds ids, classes and counts only: no field value ever leaves the record table
except as the index row's `tsvector`.

Run the queries below as `kn_platform` (or a superuser) on the primary; the app role sees
nothing outside a transaction that binds it.

## Database settings

`serve`'s startup task `search database settings` logs a warning, and starts anyway, for each of:

- `log_parameter_max_length` is not `0`: a logged statement (`log_min_duration_statement`,
  `log_statement`) would print its bound values, and search binds the query text. Set it to `0`
  in the cluster's `postgresql.conf` (CNPG: `spec.postgresql.parameters`), and keep
  `log_parameter_max_length_on_error` at its default `0`; kn-dev's stacks set both.
- `pg_catalog.ts_match_vq` or `ts_match_qv` is `LEAKPROOF`: a policy-filtered row could leak
  through the operator's error. Run `ALTER FUNCTION … NOT LEAKPROOF`. PostgreSQL ships them not
  leakproof; only a manual change makes them so.

## Alerts

| Signal | Means | Go to |
|---|---|---|
| `kn.search.failed_records` > 0 for an hour | records whose indexing keeps failing | [Failed records](#failed-records) |
| a reindex job `FAILED` | a job ran out of attempts | [Failed jobs](#failed-jobs) |
| coverage `missing` or `stale` growing across walks | events are not reaching the indexer | [Coverage drift](#coverage-drift) |
| `kn.search.unparsable` rising | record events with no usable tenant | [Unparsable events](#unparsable-events) |

## Failed records

```sql
SELECT tenant_id, collection_id, record_id, error_class, attempts, next_attempt_at, first_failed_at
FROM search_retry ORDER BY first_failed_at LIMIT 50;
```

`error_class` is `database`, `timeout`, `other` or `coverage`, never a message: read the
`search reindex` task's logs for the cause (they name ids, not values). A row at
`search.retry.max-attempts` is no longer claimed. After fixing the cause, reset it:

```sql
UPDATE search_retry SET attempts = 0, next_attempt_at = now() WHERE record_id = '<id>';
```

or start a reindex of the collection (`POST /{slug}/api/admin/search-reindexes`): a pass deletes
the retry rows of the records it indexed.

## Failed jobs

```sql
SELECT id, tenant_id, collection_id, state, attempts, generation, pass_generation, cursor_record
FROM search_reindex WHERE state IN ('RUNNING', 'FAILED', 'PENDING') ORDER BY created_at;
```

A `RUNNING` job whose `leased_until` passed belongs to a pod that died: the next poll of any pod
claims it and resumes at `cursor_record`. A `FAILED` job stays for the record; enqueue a new one
from the setup screen or the admin route.

## Coverage drift

```sql
SELECT collection_id, indexable, indexed, missing, stale, orphan, checked_at
FROM search_coverage WHERE tenant_id = '<tenant>';
```

Each walk compares the record table with the index past `search.coverage.grace-seconds`, queues
missing and stale records to `search_retry` (class `coverage`) and removes orphan rows. A
fulltext row holding another text configuration than the tenant's `search.text-config` enqueues a
reindex of the collection. Counts that grow walk after walk mean the consumer is not keeping up
or not running: check the `search indexer` task's readiness and the consumer's pending count:

```bash
nats consumer info KELTA_RECORDS kn-core-search-indexer
```

## Unparsable events

A record event whose subject, `X-Tenant-Id` and envelope disagree on the tenant is acked after
its last delivery and stored nowhere. Coverage repairs any record it concerned. A steady rise
means a producer writes malformed events: find it from the stream sequence in the warning.

## Rebuilding

Nothing is emptied first: a reindex replaces rows record by record, and search answers
throughout. To rebuild a tenant, enqueue an all-collections job (no `collection` attribute).
`kn migrate`'s `enqueue-search-reindex` step enqueues one per tenant that has user collections
and has never finished one.
