# Spike (k): ParadeDB `pg_search` as the `core-search` backend (synthetic half)

**Verdict: fall back to `tsvector`.** The three synthetic criterion items pass, two of them
with conditions. But `pg_search` Community cannot run on a streaming-replicated cluster, and
prod is a 3-instance CNPG cluster:

1. **A standby refuses every query on a table with a `pg_search` index.** It answers with
   "Serving reads from a standby requires … ParadeDB Enterprise". This covers a plain
   `count(*)` on that table too, not only searches (§7).
2. **`CREATE INDEX … USING bm25` on the primary kills every streaming standby.** WAL redo of
   the `pg_search/INIT_INDEX` record raises FATAL ("replicas are not supported on community")
   and the standby shuts down. Every index build emits this record, and so does `REINDEX`,
   which §5.5 shows is the cure for write fragmentation (§7).
3. **WAL-safe replicas, standby reads and failover need ParadeDB Enterprise.** Enterprise is
   commercially licensed. That breaks the roadmap rule "OSS licenses compatible with AGPL"
   (§8).

Relevance is a real but modest win. BM25 beats a tuned `tsvector` by +0.013 to +0.082
nDCG@10. That is significant on all four slices (p ≤ 0.010). But 81–88 % of BM25's gain over
today's ranking is available from `tsvector` itself, by changing the query semantics (OR
instead of AND, English stemming, length normalization). The `core-search` slice should ship
a tuned `tsvector` behind a backend trait and revisit `pg_search` only if the prod-clone
sample shows a large gap *and* the HA story changes (§9, §10).

| Criterion item | Result | Evidence |
|---|---|---|
| Relevance beats `tsvector` (synthetic half: BEIR SciFact + NFCorpus) | **PASS** | +0.013 to +0.082 nDCG@10 over the best tuned `tsvector`; +0.093 to +0.666 over today's ranking (§2) |
| RLS holds | **PASS with conditions** | 14/14 row-visibility checks pass (20 checks in all: 16 pass, 4 fail). Conditions: single-policy RLS shape only; tenant filter as `tenant_id === $t`; revoke the index-level SQL functions, which bypass RLS; BM25 statistics leak across tenants through scores (§3) |
| MVCC visibility | **PASS** | 7/7 checks: uncommitted, rolled back, update, delete, REPEATABLE READ snapshot, 5,000-row uncommitted batch (§4) |
| CNPG custom image builds | **PASS** | `FROM ghcr.io/cloudnative-pg/postgresql:18.6-standard-trixie` (prod's exact digest) + `pg_search` 0.26.4 .deb; pgvector 0.8.6 from the base; `CREATE EXTENSION` works for both (§6) |
| Not in the criterion: streaming replication / HA | **FAIL (blocker)** | standby reads refused; a BM25 `CREATE INDEX` on the primary kills the standby (§7) |

Stack: PostgreSQL 18.6 (Debian 18.6-1.pgdg13+2) in the custom image, `pg_search` 0.26.4
(AGPL-3.0, released 2026-10-29), pgvector 0.8.6, run in Docker on one shared host (32 cores;
the container is capped at 8 CPUs and 8 GiB, `shared_buffers` 2 GB). The harness is plain SQL,
`psql` and `pgbench`; no Rust was needed. Datasets: BEIR SciFact and NFCorpus (test splits).

All latency numbers come from a shared host with other spikes running. Treat absolute
latencies as indicative. The ratios between variants are reliable, because they ran
interleaved on the same data.

## Re-run

```bash
cd ~/GitHub/kn-dev/spikes/k-pg-search
./run-all.sh            # ~25 min; builds the image, runs every step, writes out/, then
                        # removes kn-spike-k-pg, kn-spike-k-standby and kn-spike-k-net
KN_KEEP=1 ./run-all.sh  # keeps the primary container for poking around
```

Steps, each runnable alone once `scripts/pg-up.sh` has started the primary:

| Step | Command | Output |
|---|---|---|
| Datasets (downloaded into `data/`, gitignored) | `scripts/fetch-datasets.sh` | sha256 of both zips |
| Relevance | `scripts/relevance.sh` | `out/relevance.{txt,csv}`, `out/relevance-paired.txt` |
| 1M-row multi-tenant tables | `sql/mt-setup.sql`, then `sql/mt-build.sql` (as `kn_app`) | `out/cost-build.txt` |
| Plans under RLS | `scripts/explain.sh` | `out/explain.txt`, `out/explain-summary.txt` |
| RLS checks | `sql/rls.sql` (as superuser) | `out/rls.txt` |
| MVCC checks | `sql/mvcc.sql` (as superuser) | `out/mvcc.txt` |
| Latency + writes | `scripts/bench.sh` (`after-vacuum` runs only the last block) | `out/bench-{search,write,after-vacuum}.txt` |
| Replication | `scripts/replication.sh` | `out/replication.txt` |
| Cleanup | `scripts/pg-down.sh` | — |

Ports bind 127.0.0.1 only. The datasets are treated as untrusted data: they are unpacked
into their own directory and only read by SQL `COPY`.

## 1. What was built

```
image/Dockerfile        prod CNPG image + pg_search .deb (pinned by sha256)
scripts/                lib.sh (container + psql helpers), pg-up/pg-down, fetch-datasets,
                        relevance, explain, bench (pgbench driver), replication
scripts/pgbench/        pgbench scripts: search (6 variants × tenant class), mixed, insert, update
sql/                    bootstrap (roles, extensions), relevance-load, relevance, mt-setup,
                        mt-build, explain, rls, mvcc
out/                    results
```

**Roles** follow spike (a): `kn_app` owns the tables and has neither SUPERUSER nor BYPASSRLS,
so `FORCE ROW LEVEL SECURITY` is what applies the policies to it. `kn_platform` is a NOLOGIN
BYPASSRLS role.

**Today's search, mirrored exactly** (reference `SearchIndexService` + V88 migration):
- `search_content` = display field + searchable fields, joined by spaces.
- `search_vector = to_tsvector('simple', search_content)`, kept by a BEFORE trigger, GIN index.
- Query: split on whitespace, strip `[^a-zA-Z0-9@._-]`, suffix `:*`, join with ` & `,
  then `to_tsquery('simple', …)`. So: AND of prefix terms, no stemming, no stopwords.
- Rank: `ts_rank(search_vector, q)` (normalization 0), `ORDER BY rank DESC, collection_name,
  record_id`, `LIMIT`/`OFFSET`, explicit `WHERE tenant_id = ?`.
- RLS: `tenant_isolation` + `admin_bypass` (`current_setting(…) = ''`), ENABLE + FORCE.

**Multi-tenant table** (`mt.si_*`): the `search_index` shape (varchar(36) ids, the
`(tenant_id, collection_name, record_id)` unique key, a `tenant_id` btree). 999,997 rows across
1,000 tenants with Zipf skew (s = 1): the largest tenant has 133,592 rows, tenant 100 has
1,336, tenant 1000 has 134. Documents average 32.5 words (219 characters), drawn from the
BEIR corpora's word distribution. Three copies of the same rows: `si_none` (no full-text
index), `si_ts` (today), `si_bm25` (`USING bm25 (id, search_content, (tenant_id::pdb.literal),
(collection_name::pdb.literal), (record_id::pdb.literal))`).

## 2. Relevance

Datasets: SciFact (5,183 docs, 300 test queries, 12.5 words per query, binary qrels) and
NFCorpus (3,633 docs, 323 test queries, 3.3 words per query, graded qrels). A global search
box gets 1–3 words, not a sentence, so each set is also run as **short queries**: each test
query cut to its two rarest non-stopword terms (296 NFCorpus queries keep at least one term).

Metrics: nDCG@10 (gain = graded relevance, log2 discount, as BEIR/pytrec_eval) and
recall@100. Every test query counts; a query with no hits scores 0. One BM25 table per
dataset and tokenizer, because BM25 statistics are per index.

Variants (all in `sql/relevance.sql`):

| Variant | Family | What |
|---|---|---|
| `ts_ref` | **today** | simple config, AND of prefix terms, `ts_rank` |
| `ts_or_prefix` | tuned tsvector | simple, OR of prefix terms, `ts_rank` |
| `ts_en_web` | tuned tsvector | english, `websearch_to_tsquery` (AND, stemmed), `ts_rank(…, 1)` |
| `ts_en_or` | tuned tsvector | english, OR of stemmed terms, `ts_rank(…, 1)` (**best tuned**) |
| `ts_en_or_cd` | tuned tsvector | english, OR, `ts_rank_cd(…, 1)` |
| `bm25_and:unicode` | pg_search | default `unicode_words` tokenizer, `&&&` (AND, like today) |
| `bm25_or:unicode` | pg_search | `unicode_words`, `|||` (OR) |
| `bm25_and:english` | pg_search | `unicode_words` + English stemmer + stopwords, `&&&` |
| `bm25_or:english` | pg_search | `unicode_words` + English stemmer + stopwords, `|||` (**best BM25**) |

The best of each family was picked on the test set. That flatters both families equally.

**nDCG@10 / recall@100 / share of queries with zero results:**

| Slice | today `ts_ref` | best tsvector `ts_en_or` | best BM25 `bm25_or:english` | BM25, today's AND `bm25_and:unicode` |
|---|---|---|---|---|
| SciFact, full | 0.020 / 0.020 / 97 % | 0.604 / 0.857 / 0 % | **0.686 / 0.922** / 0 % | 0.018 / 0.018 / 98 % |
| SciFact, short | 0.353 / 0.384 / 43 % | 0.496 / 0.745 / 0 % | **0.530 / 0.762** / 0 % | 0.343 / 0.368 / 46 % |
| NFCorpus, full | 0.178 / 0.091 / 52 % | 0.304 / 0.236 / 5 % | **0.322 / 0.246** / 5 % | 0.193 / 0.095 / 51 % |
| NFCorpus, short | 0.240 / 0.128 / 28 % | 0.320 / 0.231 / 0 % | **0.333 / 0.233** / 0 % | 0.237 / 0.121 / 31 % |

Sanity check: BEIR's published BM25 baseline is 0.665 (SciFact) and 0.325 (NFCorpus). The
`pg_search` numbers (0.686, 0.322) match it, so the harness is sound.

**Paired per-query differences in nDCG@10** (two-sided paired t-test, normal approximation):

| Slice | BM25 − best tsvector | BM25 − today | best tsvector − today | BM25 AND − today |
|---|---|---|---|---|
| SciFact, full | +0.082 (83 wins / 25 losses, p < 0.0001) | +0.666 | +0.584 | −0.002 (p 0.73) |
| SciFact, short | +0.034 (51 / 32, p 0.0008) | +0.177 | +0.143 | −0.011 (p 0.22) |
| NFCorpus, full | +0.018 (93 / 61, p 0.0017) | +0.144 | +0.126 | +0.015 (p 0.005) |
| NFCorpus, short | +0.013 (71 / 59, p 0.010) | +0.093 | +0.080 | −0.003 (p 0.58) |

What this says:

- **Today's ranking is weak because of its query semantics, not its scoring function.** AND of
  every term returns nothing for 97 % of SciFact claims and half of the NFCorpus queries.
  BM25 with the same AND semantics is no better than today (3 of 4 slices not significant).
- **Most of the gain is free.** OR + English stemming + `ts_rank` normalization 1 in plain
  `tsvector` captures 88 %, 81 %, 88 % and 86 % of BM25's gain over today.
- **BM25 still wins on top of that**, by +0.013 to +0.082, significant everywhere. The gap is
  largest on long queries (SciFact claims) and small on short ones.
- **Stemming matters more than the backend.** `ts_or_prefix` (OR, simple config) scores 0.164
  on SciFact full against 0.604 for the English OR. So the text-search language must be a
  setting.

## 3. RLS

### 3.1 Which policy shapes let `pg_search` use its index

`pg_search` is RLS-aware. Its planner refuses to run its scan when a non-leakproof search
qual would run before an RLS qual, unless every RLS qual can be pushed into the index as an
indexed conjunct (`qual_inspect.rs`, `runs_after_lower_security_quals`). Results for tenant 1
(133,592 rows), word `cells` (`out/explain-summary.txt`):

| Policy shape | Query form | Plan | Time |
|---|---|---|---|
| none (superuser) | any | ParadeDB TopK scan | 2.9–8.9 ms |
| reference pair (`tenant_isolation OR admin_bypass`) | any | **no ParadeDB scan**; `ORDER BY pdb.score` errors (0A000) whenever rows match, for all three query forms; with no match, a parallel seq scan | 113 ms (tenant 700, no match) |
| single policy (role split, spike a §5.2) | RLS only | ParadeDB TopK scan; the policy is pushed down as a term query on `current_setting(…)` | 4.9 ms |
| single policy | `AND tenant_id === $t` (ParadeDB term) | ParadeDB TopK scan | 3.4 ms |
| single policy | `AND tenant_id = $t` (plain SQL) | **btree index scan**; `pdb.score` errors when rows match | — |

The plain `=` failure matches upstream issue paradedb#7002 (open, filed 2026-10-23). It is a
latent production bug: the query succeeds when nothing matches and fails as soon as something
does.

Today's `tsvector` search has a related problem. `@@` (`ts_match_vq`) is not leakproof, so
under RLS the GIN index is never used. Today's query runs as a `tenant_id` btree scan plus a
filter (85–101 ms for tenant 1 and `cells`, against 74 ms without RLS). Marking `ts_match_vq`
LEAKPROOF brings GIN back (bitmap AND) but was not faster for a common word (104.6 ms with
GIN, 55.8 ms without, one noisy run), because ranking every match dominates
(`out/explain-ts-leakproof.txt`).

### 3.2 Row visibility: 14 of 14 pass

`out/rls.txt` has 20 checks: 16 pass and 4 fail. The 14 row-visibility checks (R1–R10a) all
pass. The 4 failures are the leaks in §3.3 and §3.4. Single-policy shape, tenants A (n = 1),
B (n = 2), C (n = 700):

- R1/R2: bound to A (or B), RLS-only TopK search returns exactly that tenant's 16,446 (8,228)
  matches, with zero foreign rows.
- R3/R4: bound to A, `tenant_id === B` returns 0; `tenant_id === A` returns all 16,446.
- R5: the query parser (`@@@ pdb.parse(...)`, including `tenant_id:B`), `pdb.all()`, and
  `pdb.agg(...)` inside a query all return A's rows only.
- R6/R7: unbound (NULL) and the recycled-session `''` both return 0 (the single policy fails
  closed).
- R8: INSERT of a B row while bound to A is refused (42501).
- R9: under the reference pair, the seq-scan fallback still returns exactly A's rows, and
  `ORDER BY pdb.score` errors rather than leaking.
- R10a: bound to C, a normal search for a word only tenant A has returns 0.

### 3.3 Leaks: index-level SQL functions bypass RLS

These functions read the index directly. Postgres RLS never sees them. Bound to tenant C:

| Check | Result |
|---|---|
| R10b `paradedb.aggregate(index, paradedb.term('search_content', '<A's secret word>'), value_count)` | **counted 1**: a yes/no oracle for any word in any tenant |
| R10c `paradedb.aggregate(index, paradedb.all(), terms on tenant_id)` | **saw all 1,000 tenant ids** with their row counts |
| R10d `paradedb.index_info(index)` | **saw 1,020,000 docs** (the whole index) |

The fix works: `REVOKE EXECUTE … FROM PUBLIC` on the 29 functions in `paradedb`/`pdb` that take
a `regclass` (30 in 0.26.4, all but `with_index`) makes `paradedb.aggregate` fail with 42501 (R11a). Normal
searches keep working (R11b). The spec must do this in the migration that creates the
extension, and re-check it on every extension upgrade, because a new version can add
functions.

### 3.4 Side channel: BM25 statistics are global to the index

IDF and average document length are computed over the whole index, all tenants. In R12,
platform code inserted 20,000 tenant-B rows containing a word. Tenant C's score for its own
document with that word dropped from 11.6665 to 11.1464. The reference API returns `rank` in
every hit, so with BM25 a tenant could measure how common a word is in other tenants' data.
`ts_rank` looks only at the document itself, so today's `tsvector` has no such channel.

## 4. MVCC: 7 of 7 pass

`out/mvcc.txt`. The main session reads as `kn_app` with the tenant bound; a second session
(dblink) holds writes open. All reads use the TopK path.

- M1: an uncommitted insert is invisible to others; after commit it shows.
- M2: a transaction sees its own uncommitted insert; after rollback it is gone.
- M3: a rolled-back insert never shows, before or after VACUUM.
- M4: under an uncommitted update, others see the old text only; after commit, the new text only.
- M5: an uncommitted delete is still visible to others; after commit it is gone.
- M6: a REPEATABLE READ snapshot ignores a concurrent commit; a new snapshot sees it.
- M7: 5,000 uncommitted rows (past `mutable_segment_rows` = 1,000) are invisible to others,
  and nothing remains after rollback.

## 5. Cost (1M rows, 1,000 tenants)

### 5.1 Build and size

| Step | Time |
|---|---|
| Load `si_none`, 1M rows, no full-text work | 29.3 s |
| Load `si_ts` (the trigger computes the tsvector) | 52.6 s (+23.2 s) |
| `CREATE INDEX … USING gin (search_vector)` | 3.6 s |
| `CREATE INDEX … USING bm25 (…)` | 13.5 s |

Full-text build cost: 26.8 s for today's tsvector + GIN, 13.5 s for BM25.

| MiB | heap + toast | full-text index | all indexes | total |
|---|---|---|---|---|
| `si_none` | 434.6 | — | 225.1 | 659.7 |
| `si_ts` (today) | 869.4 (the tsvector column doubles the heap) | 100.9 | 327.8 | 1,197.2 |
| `si_bm25` | 434.6 | 200.0 (includes the three literal fields) | 425.1 | 859.7 |

BM25 needs no tsvector column, so its table is 28 % smaller overall than today's.

### 5.2 Search latency

`pgbench` inside the container, one transaction = look up a random query and tenant, bind
the tenant, run the search, commit. The query pool is 2,000 queries: half one word, half two,
drawn from the corpus word distribution. A no-op transaction costs 0.23 ms p50; that is
included below. `ts_today` and `ts_or` run on `si_ts` with the reference policy pair, the
`bm25_*` variants on `si_bm25` with the single policy. The BM25 variants use `|||` (OR) unless
named `and`.

Single client, p50 / p99 in ms:

| Tenant class | `ts_today` | `ts_or` | `bm25_and` | `bm25_or` (RLS only) | `bm25_or` + `tenant_id ===` |
|---|---|---|---|---|---|
| large (tenants 1–3: 134k / 67k / 45k rows) | 42.09 / 87.08 | 45.38 / 93.21 | 1.79 / 3.82 | **3.27 / 4.16** | 3.50 / 4.83 |
| medium (tenants 20–60: 6.7k–2.2k rows) | 2.50 / 6.88 | 2.58 / 4.95 | 1.40 / 3.14 | **1.76 / 3.40** | 1.92 / 3.56 |
| small (tenants 300–1000: 445–134 rows) | **0.53 / 0.70** | 0.54 / 0.72 | 1.34 / 1.67 | 1.32 / 1.76 | 1.49 / 1.93 |

8 clients, tenant picked per row (so big tenants dominate, as in a real mix):

| | tps | p50 ms | p99 ms |
|---|---|---|---|
| `ts_today` | 322 | 5.64 | 102.31 |
| `bm25_or` | 3,216 | 2.11 | 4.57 |
| `bm25_or` + `tenant_id ===` | 3,018 | 2.25 | 4.83 |

BM25 is 13× faster at p50 for big tenants, because its TopK scan stops early while `ts_rank`
must score every match. It is about 0.8 ms slower for small tenants: a fixed cost per query.

### 5.3 Write throughput

8 clients for 20 s, one upsert per transaction (the reference `ON CONFLICT … DO UPDATE`),
tenant bound per transaction:

| | insert tps (p50 / p99 ms) | vs none | update tps (p50 / p99 ms) | vs none |
|---|---|---|---|---|
| `si_none` | 3,959 (1.87 / 5.55) | — | 2,421 (3.08 / 6.04) | — |
| `si_ts` (trigger + GIN) | 3,526 (1.89 / 5.67) | −10.9 % | 2,040 (3.57 / 7.31) | −15.8 % |
| `si_bm25` | 3,719 (1.86 / 5.69) | −6.1 % | 2,300 (3.24 / 6.59) | −5.0 % |

### 5.4 Search after the writes

The write runs made 74,382 insert and 46,005 update transactions on `si_bm25`. The index
then had 17 segments and 1,120,384 docs; VACUUM marked 46,005 of them deleted. Mixed
8-client search:

| State | `bm25_or` tps, p50 / p99 ms | `ts_today` tps, p50 / p99 ms |
|---|---|---|
| fresh index | 3,216, 2.11 / 4.57 | 322, 5.64 / 102.31 |
| after the writes, before VACUUM | 489, 14.53 / 34.65 | 193, 10.38 / 215.26 |
| after VACUUM (17 segments, 46,005 deleted docs) | 1,488, 4.97 / 11.72 | 187, 8.78 / 273.34 |
| after `REINDEX INDEX CONCURRENTLY` (16.9 s, 4 segments) | 2,416, 2.79 / 7.79 | 199, 8.63 / 224.00 |

Single-row writes fragment the BM25 index. VACUUM recovers part of the loss; only a REINDEX
recovers most of it. `paradedb.force_merge` is deprecated in 0.26 ("run VACUUM instead"). On
a replicated cluster that REINDEX is exactly the operation that kills the standbys (§7).

## 6. CNPG custom image

Prod (read from `homelab-argo/postgres/cluster.yaml`, read-only): a 3-instance CNPG `Cluster`,
`imageName: ghcr.io/cloudnative-pg/postgresql:18.6-standard-trixie@sha256:71eef623…`,
operator 1.30.0 (`applications/cnpg-operator.yaml`). The "standard" flavour already ships
pgvector.

`image/Dockerfile` builds `FROM` that exact digest and adds
`postgresql-18-pg-search_0.26.4-1PARADEDB-trixie_amd64.deb`, pinned by sha256
(`039c7e13…`, equal to GitHub's asset digest). The .deb pulls `libopenblas0` and
`libgfortran5` from Debian.

- The build takes 22 s once the base is pulled.
- The image grows from 659 MB to 1,047 MB (+388 MB; `pg_search.so` alone is 123 MB).
- In a plain `docker run` (initdb by hand, since CNPG images have no entrypoint):
  `CREATE EXTENSION vector` (0.8.6) and `CREATE EXTENSION pg_search` (0.26.4) both work, and
  `paradedb.version_info()` reports 0.26.4 release.
- `pg_search` must be in `shared_preload_libraries`: a restart, and in CNPG
  `.spec.postgresql.shared_preload_libraries`.
- The cosign bundle published next to the .deb was not verified: cosign is not installed here.

Alternative, not tested: CNPG image-volume extensions. ParadeDB publishes
`paradedb/paradedb-extension:0.26.4-18-trixie` for `.spec.postgresql.extensions`, which avoids
a custom image. It needs CNPG ≥ 1.27 (prod runs 1.30.0) and the Kubernetes ImageVolume
feature on the MicroK8s nodes; that was not checked.

## 7. Streaming replication (the blocker)

ParadeDB's own docs say the Community index "does not get physically replicated and won't be
available on other nodes in a high availability setup". The test (`scripts/replication.sh`,
`out/replication.txt`) shows what that means on a hot standby made by `pg_basebackup`, with
`hot_standby_feedback = on`:

1. **Standby reads.** Every statement on a table that has a BM25 index fails on the standby:
   "Serving reads from a standby requires write-ahead log (WAL) integration, which is
   supported on ParadeDB Enterprise, not ParadeDB Community". All five statements failed,
   including a plain `count(*) … WHERE body LIKE …` on the same table. On CNPG, the `-ro` and
   `-r` services could not serve the search table at all.
2. **Promotion.** After `pg_promote()`, BM25 results on the promoted node were correct with
   no REINDEX: 1,000 + 500 matches, the 90 deleted rows gone, and a new write found. So index
   pages do reach the standby in this small test (10,500 rows). ParadeDB makes no safety
   promise for this in Community, though.
3. **Index build on the primary.** With a fresh standby replaying, a `CREATE INDEX … USING
   bm25` on the primary killed the standby. Its startup process stopped at the record, and
   the server shut down ("shutting down due to startup process failure"):
   `FATAL: replicas are not supported on community and require paradedb enterprise, which
   guarantees physical replication safety on standbys`, in `WAL redo … for
   pg_search/INIT_INDEX`. This is deliberate (`custom_rmgr.rs`). `build.rs` emits that
   record on every index build of a logged table, so a `REINDEX` does the same. On CNPG the
   replicas would crash-loop on that record until they are re-cloned.

Conclusion: on the prod topology, `pg_search` Community means no search on replicas, standbys
killed by every index build or REINDEX, and an unsupported failover path. The supported fixes
are ParadeDB Enterprise (commercial) or running search on a separate node fed by logical
replication (a new stateful service, outside the roadmap's footprint, and the index no longer
commits in the same transaction as the record). The roadmap's case for `pg_search` was
"still transactional and RLS-covered" with no new service, so neither fix keeps the case.

## 8. License and upgrades

- **License.** `pg_search` is AGPL-3.0 (repo SPDX and source headers), the same license as
  Kelta. Compatible. **ParadeDB Enterprise**, needed for WAL-safe replicas, standby reads and
  failover, is commercially licensed: it fails the roadmap's open-source rule.
- **Cadence.** 0.26.0 shipped 2026-10-03 and 0.26.4 on 2026-10-29: five releases in four
  weeks. Recent releases also changed the API: 0.25 renamed the access method to `paradedb`
  (`bm25` kept as an alias) and made pgvector a hard dependency. 0.26 made `key_field` a no-op
  (it now warns) and deprecated `force_merge` and `bgmerger_state`.
- **Upgrade steps.** Ship a new image (Postgres restart), then `ALTER EXTENSION pg_search
  UPDATE` in every database. Check that `paradedb.version_info()` equals `extversion`. Every
  Postgres minor bump also needs an image rebuild. Each upgrade must also re-run the
  REVOKE of §3.3.

## 9. Decisions for the `core-search` spec

**Backend**
1. **Ship `tsvector` for Phase 1** behind a `SearchBackend` trait in `core-search` (index,
   delete, query → ranked ids), so a BM25 backend can be added later without touching callers.
2. **Change the query semantics, not just the engine.** Today's AND-of-all-terms returns
   nothing for 28–97 % of the test queries. Decide: OR of terms ranked by score (+0.08 to +0.58
   nDCG@10 here), or AND with an automatic OR fallback when AND returns nothing. This is a
   visible behavior change for `/api/_search`; the acceptance tests must pin the chosen one.
3. **Text-search configuration is a setting, not code.** Per tenant (or per collection), with a
   seeded default. English stemming was worth +0.44 nDCG@10 over `simple` on SciFact. Store the
   `regconfig` with the row so `to_tsvector(config, content)` stays per row.
4. **Ranking:** `ts_rank(v, q, 1)` (length normalization) beat `ts_rank_cd` and normalization
   0 here. Keep a stable tie-break (`collection_name, record_id`).
5. **Prefix matching.** Today every term is a prefix (`:*`), which gives type-ahead. The tuned
   variant that won here has no prefix. Decide: prefix on the last term only, or not at all.
   That combination was not measured.

**Performance under RLS**
6. **Big tenants are the cost.** `tsvector` must score every match: 42 ms p50 and 87 ms p99
   for a 134k-row tenant, and p99 102 ms in the 8-client mix. Set a latency budget, and
   consider a cap on matches ranked (for example rank only the first N by recency) or a
   leakproof `ts_match_vq` so GIN can narrow first. Neither was measured beyond §3.1.
7. **Policy shape.** Use the single tenant policy (spike a §5.2 role split) on the search table
   whichever backend is chosen. The reference OR'ed bypass also blocks the GIN path.

**If `pg_search` is revisited later**
8. Only with a WAL-safe replica story (Enterprise or upstream change) or a deliberate
   single-node search design. Re-run `scripts/replication.sh` against the new version first.
9. Single tenant policy only, and write the explicit tenant filter as `tenant_id === $t`;
   plain `=` breaks `pdb.score` (paradedb#7002).
10. `REVOKE EXECUTE` on every `paradedb`/`pdb` function that takes a `regclass`, and a test
    that fails when an upgrade adds a new one.
11. Do not return the raw BM25 score (the `rank` field) to tenants, or accept the
    cross-tenant statistics channel of §3.4 in writing. Or split the index per tenant.
12. Plan REINDEX for write fragmentation (§5.4), and make sure no replica replays it.

## 10. What the prod-clone half must still measure

- **The real query log.** Run today's ranking and the tuned `tsvector` on a sample of real
  `/api/_search` queries (the analytics capture already records them, with an empty-result
  flag) against a prod-clone `search_index`. Measure the zero-result rate and judged relevance
  (click-through or a small hand-labeled set). BEIR queries are scientific and medical
  English; tenant records are names, ids, emails and short text.
- **Languages.** Which languages tenants' records are in, to pick the default text-search
  config.
- **Real size and skew.** Row counts per tenant in `search_index`, and the latency of today's
  query for the largest tenants on prod hardware.
- **BM25 vs tuned tsvector on prod queries**, only if Phase 1 wants to reopen `pg_search`. On
  short queries the gap here was +0.013 to +0.034.

## 11. Limits of this spike

- One shared host; other spikes were running. Latency is indicative; the ratios are not noisy.
- Synthetic multi-tenant text is sampled words, not real records. Relevance comes from BEIR
  only.
- The tuned `tsvector` variants were picked on the test set (BM25's tokenizer too).
- `sql/mt-setup.sql` ran in two parts on this run (the benchmark query pool was rebuilt after
  a fix). A clean re-run draws a different query pool from the same seed.
- Not run: the CNPG image-volume path; cosign verification of the .deb; a CNPG operator or
  Kubernetes test (the cluster was not touched); replication at 1M rows or under load;
  failover with merges in flight; the uuid tenant-id variant at 1M rows (it plans the same
  way at 480k rows); `partition_by = 'tenant_id'` (Beta); prefix matching on the last term;
  the English + OR + prefix combination; logical replication into a search node.
