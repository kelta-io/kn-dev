# Spike (k): ParadeDB `pg_search` as the `core-search` backend

**Verdict: fall back to `tsvector`. The prod-clone half does not change that; it makes the
case stronger.** The criterion was "relevance beats `tsvector` on a prod-clone query sample, RLS
holds, CNPG custom image builds".

- **Relevance on prod queries: FAIL.** The sample is 535 distinct real `/api/_search` queries,
  with 60 of them hand-judged. `pg_search` BM25 scores 0.854 nDCG@10. A tuned `tsvector`
  scores 0.890: split tokens, plus BM25 computed in plain SQL from the tsvector with per-tenant
  statistics. That is 0.037 better than `pg_search` (17 wins / 5 losses, p 0.003), and 0.032
  better than `pg_search` fed the same split tokens (p 0.019) (§11.5).
- **The synthetic gap is real, and SQL closes it.** Against the synthetic half's best
  `tsvector` (`en_or`, 0.745 here) BM25 wins by +0.108 (p 0.0003). Real queries hit two
  `tsvector` defects. The default parser keeps `a/b`, `x.sh` and `/path` as single tokens, and
  `ts_rank` has no term rarity. Splitting the text and scoring with IDF close the whole gap.
- **The index is today's biggest problem, not the ranking.** The prod `search_index` holds
  25.3 % of the records it should. Of the records created in October 2026, 1.6 % reached it.
  Today's ranking on today's index scores 0.043 nDCG@10, and 90.7 % of queries return
  nothing. The same ranking on a complete index scores 0.335, with 55.1 % empty (§11.3, §11.4).
- **Latency: the RLS plan costs more than the engine.** Under prod's policies `@@` cannot use
  GIN, so every search reads all the tenant's rows. For the largest tenant (164,174 rows in a
  complete index) the tuned OR query takes 119 ms p50. With `ts_match_vq` marked LEAKPROOF
  (tested in rolled-back transactions) it takes 0.48 ms, with identical results (§11.7).
- **RLS: PASS.** The test used prod's exact policy pair, a NOSUPERUSER NOBYPASSRLS role and
  `SET LOCAL app.current_tenant_id`. All 1,525 probes over 18 tenants see zero foreign rows,
  for today's query and the tuned queries; 1,023 of them re-run with the leakproof `@@` pass
  too. `pg_search` on the same data passes 680 of 680 row checks, but its index-level
  functions still leak (§11.8).
- **Not in the criterion, still blocking:** `pg_search` Community cannot run on a
  streaming-replicated cluster (synthetic half, §7). Nothing in the prod data changes that.

The synthetic half found:

1. **A standby refuses every query on a table with a `pg_search` index.** It answers with
   "Serving reads from a standby requires … ParadeDB Enterprise". This covers a plain
   `count(*)` on that table too, not only searches (§7).
2. **`CREATE INDEX … USING bm25` on the primary kills every streaming standby.** WAL redo of
   the `pg_search/INIT_INDEX` record raises FATAL ("replicas are not supported on community")
   and the standby shuts down. Every index build emits this record, and so does `REINDEX`,
   which §5.4 shows is the cure for write fragmentation (§7).
3. **WAL-safe replicas, standby reads and failover need ParadeDB Enterprise.** Enterprise is
   commercially licensed. That breaks the roadmap rule "OSS licenses compatible with AGPL"
   (§8).

On BEIR, BM25 beats a tuned `tsvector` by +0.013 to +0.082 nDCG@10, significant on all four
slices (p ≤ 0.010), and 81–88 % of BM25's gain over today's ranking comes from `tsvector`
itself (OR instead of AND, English stemming, length normalization). The prod half shows that
the rest of the gap is tokenization and IDF, both available in SQL. The `core-search` slice
should ship a tuned `tsvector` behind a backend trait (§9).

| Criterion item | Result | Evidence |
|---|---|---|
| Relevance beats `tsvector`, synthetic (BEIR SciFact + NFCorpus) | **PASS** | +0.013 to +0.082 nDCG@10 over the best synthetic `tsvector`; +0.093 to +0.666 over today's ranking (§2) |
| Relevance beats `tsvector`, prod-clone query sample | **FAIL** | BM25 0.854 vs tuned `tsvector` 0.890 nDCG@10 (−0.037, p 0.003); BM25 beats only the untuned variants (§11.5) |
| RLS holds, `tsvector` on the clone (prod policy pair) | **PASS** | 1,525/1,525 probes, 0 foreign rows; a pinned role and an unset setting fail closed; `''` is the platform bypass by design (§11.8) |
| RLS holds, `pg_search` (synthetic + local copy of clone data) | **PASS with conditions** | 14/14 synthetic and 680/680 prod-data row checks pass. Conditions: single-policy shape only; tenant filter as `tenant_id === $t`; revoke the index-level SQL functions, which bypass RLS; BM25 statistics leak across tenants through scores (§3, §11.8) |
| MVCC visibility | **PASS** | 7/7 checks: uncommitted, rolled back, update, delete, REPEATABLE READ snapshot, 5,000-row uncommitted batch (§4) |
| CNPG custom image builds | **PASS** | `FROM ghcr.io/cloudnative-pg/postgresql:18.6-standard-trixie` (prod's exact digest) + `pg_search` 0.26.4 .deb; pgvector 0.8.6 from the base; `CREATE EXTENSION` works for both (§6) |
| Not in the criterion: streaming replication / HA | **FAIL (blocker)** | standby reads refused; a BM25 `CREATE INDEX` on the primary kills the standby (§7) |
| Not in the criterion: `tsvector` latency on prod data | **PASS with a leakproof `@@`** | largest tenant, tuned query: 119 ms p50 under prod RLS today, 0.48 ms with `ts_match_vq` LEAKPROOF (§11.7) |

Stack, synthetic half: PostgreSQL 18.6 (Debian 18.6-1.pgdg13+2) in the custom image,
`pg_search` 0.26.4 (AGPL-3.0, released 2026-10-29), pgvector 0.8.6, run in Docker on one shared
host (32 cores; the container is capped at 8 CPUs and 8 GiB, `shared_buffers` 2 GB). The
harness is plain SQL, `psql` and `pgbench`; no Rust was needed. Datasets: BEIR SciFact and
NFCorpus (test splits).

Stack, prod-clone half: a one-instance CNPG clone of the prod platform database, on prod's
exact image (18.6, no `pg_search`) and prod's per-instance resources (2 CPUs requested, 4
limit, 8 GiB, `shared_buffers` 4 GB, `work_mem` 32 MB). Today's code is Kelta `f10ce99`, the
version prod runs. The `pg_search` runs used the synthetic half's local container, loaded with
a copy of the clone's search data. Query text, records and tenant identities stay on the
operator's machine, under gitignored `prod/`. This file holds only aggregates.

All synthetic latency numbers come from a shared host with other spikes running. Treat
absolute latencies as indicative. The ratios between variants are reliable, because they ran
interleaved on the same data. The clone shared its node with one other benchmark session.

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

### Production half

It needs the prod clone (§11.1), so it does not run from a fresh checkout. The clone, its
credentials and every output stay on the operator's machine. Outputs go to `prod/`
(gitignored), never to `out/`. Superuser steps run only against the scratch copy `spike_k`.

| Step | Command (role) | Output |
|---|---|---|
| `si_asis` / `si_full`, tsvectors, GIN, prod policy pair | `sql/prod-build.sql` (superuser) | — |
| Query set + replay of the `tsvector` variants | `sql/prod-variants.sql`, `sql/prod-variants-2.sql` (superuser) | `kspike.hits` |
| `pg_search` on a copy of the clone's search data | `scripts/prod-bm25.sh` (local container; runs `sql/prod-bm25.sql`) | `prod/bm25-{hits,timing}.tsv` |
| Sample, judging pool, labels | `sql/prod-sample.sql` (superuser); the judge grades the pool into `prod/labels.tsv` | `kspike.sample`, `kspike.pool`, `kspike.labels` |
| Relevance metrics | `sql/prod-metrics.sql` | `prod/metrics.txt` |
| Languages | `sql/prod-languages.sql` | `prod/languages.txt` |
| RLS, `tsvector` | `sql/prod-rls-prep.sql` (superuser), `sql/prod-rls.sql` (app role), `sql/prod-rls-extra.sh` | `prod/rls.txt`, `prod/rls-extra.txt` |
| RLS, `pg_search` | `sql/prod-bm25-rls.sql` (local container) | `prod/bm25-rls.txt` |
| Latency | `sql/prod-latency.sql -v role=prep` (superuser), then `-v role=run` (app role) | `prod/latency.txt` |
| Leakproof `@@` (plans, latency, RLS; always rolled back) | `sql/prod-leakproof.sql` (superuser, `SET LOCAL ROLE` to the app role) | `prod/explain-leakproof.txt`, `prod/latency-leakproof.txt`, `prod/rls-leakproof.txt` |

## 1. What was built

```
image/Dockerfile        prod CNPG image + pg_search .deb (pinned by sha256)
scripts/                lib.sh (container + psql helpers), pg-up/pg-down, fetch-datasets,
                        relevance, explain, bench (pgbench driver), replication
scripts/pgbench/        pgbench scripts: search (6 variants × tenant class), mixed, insert, update
sql/                    bootstrap (roles, extensions), relevance-load, relevance, mt-setup,
                        mt-build, explain, rls, mvcc
out/                    results (synthetic half)
sql/prod-*.sql          prod-clone half: build, variants, sample, metrics, languages, rls,
                        latency, leakproof, bm25, bm25-rls
sql/prod-rls-extra.sh   prod-clone half: R0, R7, R8
scripts/prod-bm25.sh    prod-clone half: `pg_search` on a copy of the clone's search data
prod/                   prod-clone outputs (gitignored; clone data never leaves the host)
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
(`out/explain-ts-leakproof.txt`). On prod data, where a search matches
few rows, LEAKPROOF cuts the largest tenant's search from 119 ms to 0.48 ms p50 (§11.7).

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

Most items were added or changed by the prod-clone half (§11). Items 3, 10, 16, 18 and 19
are unchanged from the synthetic half.

**Index completeness**
1. **Write the index row in the record's transaction, and monitor coverage.** Today's
   asynchronous indexing silently drops most records: the prod index holds 25.3 % of the
   records it should, and 1.6 % of the records created in October 2026 (§11.3). Completeness
   alone was worth +0.29 to +0.71 nDCG@10, more than any ranking change (§11.5). If indexing
   stays asynchronous, use an outbox with retries. Either way, add a per-tenant coverage check
   (records vs index rows) with an alert.
2. **Do not index lookup ids as text.** In a complete index, 51.2 % of rows hold only a UUID,
   because the display field is a lookup and today's content builder writes the raw id
   (§11.6). Index the referenced record's display value, or nothing.

**Backend**
3. **Ship `tsvector` for Phase 1** behind a `SearchBackend` trait in `core-search` (index,
   delete, query → ranked ids), so a BM25 backend can be added later without touching callers.
4. **OR semantics, ranked by score. No AND-first fallback.** On prod queries, OR beats today's
   AND by +0.410 nDCG@10 (§11.5), and AND finds nothing for 55.1 % of queries even on a complete
   index (§11.4). AND with an OR fallback scored 0.094 below plain OR (p 0.001). This is a
   visible behavior change for `/api/_search`; the acceptance tests must pin it.
5. **Tokenize for identifiers.** Split content and query on every non-alphanumeric character
   before `to_tsvector`: `regexp_replace(t, '[^[:alnum:]]+', ' ', 'g')`. The default parser
   keeps file names, paths and `a/b` pairs whole. Splitting gained +0.049 on its own (p 0.07),
   and it is what lets IDF scoring work (item 6).
6. **Score with BM25 computed in SQL, with per-tenant statistics.** Okapi BM25 from the
   tsvector (k1 1.2, b 0.75) beat `ts_rank(v, q, 1)` by +0.096 (30 wins / 0 losses), and beat
   `pg_search` by +0.037 (§11.5). Per-tenant statistics also close the cross-tenant channel of
   §3.4: a tenant's score did not move when 2,000 rows were added to another tenant (R8,
   §11.8). Counting the statistics per query costs 114 ms p50 for the largest tenant, even
   with GIN (§11.7). So keep them in a maintained table (tenant, lexeme, document frequency;
   tenant, document count, total length), updated with the index row. That table was not
   built or measured. Fallback if BM25 is too heavy: `ts_rank(v, q, 1)` on split text (0.795).
7. **Text-search configuration is a setting, default `english`.** English is 90.3 % of the
   rows that contain stopwords; one small tenant is multilingual per row (§11.6). Store the
   `regconfig` with the row so `to_tsvector(config, content)` stays per row. English stemming
   was also worth +0.44 nDCG@10 over `simple` on SciFact (§2).
8. **Keep non-ASCII in queries.** Today's query builder strips `[^a-zA-Z0-9@._-]`, so a query
   with an accent or a non-Latin word cannot match. 929 indexed rows contain non-ASCII text.
9. **Prefix on the last term only, or not at all.** A last-term prefix (type-ahead) cost
   nothing measurable (−0.016, p 0.11; −0.006 on split text, p 0.41). Prefix on every term, as
   today, cost −0.057 (p 0.008) (§11.5).
10. **Ranking tie-break.** Keep a stable tie-break (`collection_name, record_id`).
11. **Capture the selected result.** The platform logs searches and an empty-result flag but
    not which result a user opened, so relevance had to be judged by hand (§11.1). Log the
    selected result (rank, collection) next to the search event, so the next tuning round can
    use click-through.

**Performance under RLS**
12. **Make `@@` leakproof, or accept a scan of the whole tenant per search.** `ts_match_vq` is
    not leakproof, so under RLS the planner must apply the tenant quals first and cannot use
    GIN. For the largest tenant one search reads the whole table (230,767 rows removed by the
    filter to return 8), 153 ms. Marked LEAKPROOF, the same search uses GIN: 0.46 ms, the same
    rows, and RLS still holds (1,023/1,023 probes) (§11.7, §11.8). Costs: `ALTER FUNCTION …
    LEAKPROOF` needs a superuser; it is a catalog change in each database, and a major-version
    upgrade resets it, so the migration must re-apply it and a test must assert
    `proleakproof`. Postgres does not ship it leakproof, so a reviewer must accept that it
    reveals nothing about its arguments through errors. Not measured: a SECURITY DEFINER search
    function as the alternative.
13. **Latency budget.** Proposed: p95 ≤ 25 ms for a single search by a 165k-row tenant on
    prod's per-instance resources. With the leakproof `@@`, today's ranking reaches 18.4 ms p95
    and `split_or` 6.6 ms in the four largest tenants; without it, 112–125 ms (§11.7). BM25
    meets it only with the statistics table of item 6.
14. **Policy shape.** Use the single tenant policy (spike a §5.2 role split) on the search
    table. With `tsvector` the prod policy pair does not block GIN once `@@` is leakproof
    (§11.7), but its `''` bypass returns every tenant's rows (R6, §11.8). For `pg_search`, the
    pair blocks the index scan entirely (§3.1).

**If `pg_search` is revisited later**
15. Only with a WAL-safe replica story (Enterprise or upstream change) or a deliberate
    single-node search design, and only if a measured need appears that SQL BM25 cannot meet
    (for example, TopK early termination on much larger tenants). Re-run
    `scripts/replication.sh` against the new version first.
16. Single tenant policy only, and write the explicit tenant filter as `tenant_id === $t`;
    plain `=` breaks `pdb.score` (paradedb#7002).
17. `REVOKE EXECUTE` on every `paradedb`/`pdb` function that takes a `regclass`, and a test
    that fails when an upgrade adds a new one. The leak reproduced on prod data (B4–B6, §11.8).
18. Do not return the raw BM25 score (the `rank` field) to tenants, or accept the
    cross-tenant statistics channel of §3.4 in writing. Or split the index per tenant.
19. Plan REINDEX for write fragmentation (§5.4), and make sure no replica replays it.

## 10. What the prod-clone half measured

Each item of the synthetic half's open list, and what the clone showed:

- **The real query log.** Done (§11.2, §11.4, §11.5). Prod logged 752 searches in 12 weeks;
  without smoke probes, 556 searches (535 distinct) from 3 tenants, 99 % of them from one
  tenant. Today, 89.7 % of real searches return nothing on replay (94.1 % by the logged
  flag). No click data exists, so 60 queries were judged by hand: today's ranking scores 0.043
  nDCG@10 on today's index, the tuned `tsvector` 0.890 on a complete one.
- **Languages.** Done (§11.6). English is 90.3 % of rows with stopwords. 87 % of rows carry
  no prose at all: a lone UUID (51.2 %), names and codes (26.2 %) or nothing (9.5 %). Default
  `english`, as a setting.
- **Real size and skew.** Done (§11.3, §11.7). Today's index: 58,379 rows in 9 tenants, the
  largest 53.1 %. A complete index: 230,775 rows in 18 tenants, the largest 71.1 % (164,174
  rows), median 49. Today's query for the largest tenant takes 13.5 ms p50 on today's index
  and 107 ms on a complete one, both without GIN.
- **BM25 vs tuned tsvector on prod queries.** Done, in the local container on a copy of the
  clone's search data (§11.5). `pg_search` 0.854 nDCG@10, SQL BM25 on split `tsvector` 0.890
  (p 0.003). The fallback stands.
- **New: index completeness.** Not on the list; it turned out to dominate (§11.3).
- **New: latency under prod RLS with a leakproof `@@`** (§11.7). It turns 107–119 ms into
  under 0.5 ms p50 for the largest tenant.

## 11. Production half (prod clone, 2026-11-01)

### 11.1 Method

**Data.** `spike_k` is a file copy of the clone's platform database; every table the spike
made lives in its schema `kspike`. Two indexes were searched:

- `si_asis`: a copy of prod's `search_index` (58,379 rows). This is what prod searches today.
- `si_full`: rebuilt from every active user collection, mirroring the `f10ce99` content
  builder (`buildSearchContent` / `extractDisplayValue`: display field plus searchable fields
  in field order, masked fields skipped). 230,775 rows. Check: on the rows both indexes hold,
  the rebuilt `simple` tsvector equals prod's on 58,285 of 58,379 (99.84 %).

Both carry `tsv_simple` (today), `tsv_english` and `tsv_split`, a GIN index on each, a tenant
btree, and prod's exact policy pair (`tenant_isolation` with `kelta_pinned_tenant()`, plus
`admin_bypass`), ENABLE + FORCE.

**Queries.** Every `SEARCH_QUERY` event in the analytics capture, reduced to distinct
(tenant, trimmed query) pairs. Each pair ran through every variant below on both indexes, and
the top 100 were kept. The replay ran as superuser (GIN usable); §11.8 shows RLS changes no
result, only plans.

| Variant | What |
|---|---|
| `today` | `simple`, AND of prefix terms, `ts_rank(v, q)`: the `f10ce99` `SEARCH_QUERY` |
| `simple_or_pfx` | `simple`, OR of prefix terms |
| `en_or` | `english`, OR of plain terms, `ts_rank(v, q, 1)`: the synthetic half's best |
| `en_or_lastpfx` / `en_or_pfx` | `en_or` with a prefix on the last term / on every term |
| `en_and_or_pfx` | AND of prefix terms; OR of prefix terms when AND finds nothing |
| `split_or` | text and query split on `[^[:alnum:]]+`, then `english`, OR, `ts_rank(v, q, 1)` |
| `split_or_lastpfx` | `split_or` with a prefix on the last term |
| `split_idf` | `split_or` matches, ranked by the summed IDF of matched terms (per tenant) |
| `split_bm25` | `split_or` matches, Okapi BM25 from the tsvector (k1 1.2, b 0.75; N, df and average length per tenant) |
| `bm25_or_uni` | `pg_search`, `unicode_words`, OR |
| `bm25_or_en` | `pg_search`, `unicode_words` + English stemmer + stopwords, OR |
| `bm25_and_en` | the same, AND |
| `bm25_or_en_split` | `bm25_or_en` on the split text |

`pg_search` ran only on the complete index (24 runs in all).

**Judging.** The platform has no click capture, so relevance is a hand-judged sample. The
sample has 60 queries: all 5 real queries of the two small tenants, plus 55 of the main
tenant, drawn in a fixed pseudo-random order. The pool is the top 10 of all 24 runs: 1,578
distinct (query, record) pairs, every one judged. The judge saw the query and the first 160
characters of each record, but not which run returned it. Grades: 2 = the record the query is
after, 1 = related, 0 = not. 114 pairs got grade 2 and 182 grade 1. 54 queries have at least
one relevant record.

**Metrics.** nDCG@10 (graded gain, log2 discount; the ideal ranking uses every judged record,
so a stale index is penalised) and P@5, over the 54. MRR@10 on grade 2, success@10 (any
grade ≥ 1 in the top 10) and target@10 (a grade 2 in the top 10), over all 60. Paired
differences use the two-sided paired t-test of §2, on the 54.

### 11.2 Query log

| | Events | Distinct |
|---|---|---|
| all `SEARCH_QUERY` events, 2026-08-09 to 2026-11-01 | 752 | — |
| smoke probes (one tenant with no records, 2 strings), excluded | 196 | 2 |
| real searches | 556 | 535 |
| of which the main tenant | 551 | 530 |
| of which 2 other tenants | 5 | 5 |

- The main tenant's searches come from automated agents through the MCP search tool, not a
  search box. Human search is barely sampled.
- Shape: median 26 characters and 3 words (p10: 11 and 1; p90: 41 and 5).
- 81 searches contain an issue-key-like token (letters, a dash, digits), and 29 are only that
  token. 118 contain a token with `.`, `_` or `/` (file names, paths, snake_case). None
  contain non-ASCII.
- Logged empty-result flag: 523 of 556 real searches (94.1 %); 95.6 % of all 752. The flag is
  set after Cerbos filtering.
- Replaying today's query on today's index agrees with the flag for 513 of 535 queries
  (95.9 %). 20 flagged empty now return rows (index rows written since, or rows Cerbos
  dropped; the two cannot be told apart). None go the other way.

### 11.3 Index state, size and skew

| | Today's `search_index` | Complete index (`si_full`) |
|---|---|---|
| Rows | 58,379 | 230,775 |
| Tenants with rows (of 31) | 9 | 18 |
| Largest tenant | 31,002 (53.1 %) | 164,174 (71.1 %) |
| Top 3 tenants | 99.6 % | 97.6 % |
| Median tenant | 54 | 49 |
| Size | 31 MB | 257 MB (three tsvector columns, a GIN on each) |

Today's index is stale and incomplete:

- It holds 25.3 % of the 230,775 user-collection records (267 collections, 27 tenants with
  collections, 18 with records).
- 71 collections that have records have no index rows at all: 138,956 records.
- The third-largest tenant (19,079 records) has no index rows.
- Since 2026-10-01 the index got 1,222 inserts; its last write was 2026-10-28. 1.6 % of the
  records created in October 2026 are indexed.
- Loki shows no indexing error lines in the last 7 days, so the drops are silent.

Not root-caused here. One candidate: the indexing listener returns without a log line when
the collection is missing from the pod's registry. This is a prod bug in today's Kelta,
separate from the backend choice.

### 11.4 Zero-result rate

Share of the 535 distinct real queries with no hits (by events in brackets where it differs
by more than 0.5 points):

| Variant | Today's index | Complete index |
|---|---|---|
| `today` | 90.7 % (89.7 %) | 55.1 % (54.1 %) |
| `bm25_and_en` | — | 50.5 % |
| `simple_or_pfx` | 22.6 % (23.4 %) | 6.9 % |
| `en_or` | 11.2 % | 4.5 % |
| `en_or_lastpfx` | 11.0 % | 4.1 % |
| `en_or_pfx`, `en_and_or_pfx` | 10.7 % | 4.1 % |
| `bm25_or_uni` | — | 4.9 % |
| `bm25_or_en` | — | 4.7 % |
| `split_or`, `split_idf`, `split_bm25` | 8.2 % | 3.7 % |
| `split_or_lastpfx` | 8.0 % | 3.6 % |
| `bm25_or_en_split` | — | 3.7 % |

AND semantics leave half the queries empty, whatever the engine. A complete index plus OR
brings it under 5 %.

### 11.5 Judged relevance

Complete index:

| Variant | nDCG@10 | P@5 | MRR@10 | success@10 | target@10 |
|---|---|---|---|---|---|
| `split_idf` | **0.895** | 0.615 | 0.735 | 90.0 % | 85.0 % |
| `split_bm25` | 0.890 | 0.596 | **0.739** | 90.0 % | 85.0 % |
| `bm25_or_en_split` | 0.858 | 0.581 | 0.733 | 90.0 % | 85.0 % |
| `bm25_or_en` | 0.854 | 0.559 | 0.728 | 90.0 % | 85.0 % |
| `split_or` | 0.795 | 0.556 | 0.651 | 90.0 % | 81.7 % |
| `split_or_lastpfx` | 0.789 | 0.544 | 0.647 | 90.0 % | 80.0 % |
| `bm25_or_uni` | 0.771 | 0.493 | 0.654 | 88.3 % | 81.7 % |
| `en_or` | 0.745 | 0.533 | 0.603 | 86.7 % | 78.3 % |
| `en_or_lastpfx` | 0.729 | 0.519 | 0.580 | 86.7 % | 76.7 % |
| `en_or_pfx` | 0.688 | 0.470 | 0.572 | 85.0 % | 73.3 % |
| `en_and_or_pfx` | 0.652 | 0.404 | 0.602 | 85.0 % | 73.3 % |
| `simple_or_pfx` | 0.630 | 0.430 | 0.534 | 78.3 % | 75.0 % |
| `bm25_and_en` | 0.370 | 0.215 | 0.399 | 45.0 % | 45.0 % |
| `today` | 0.335 | 0.196 | 0.356 | 41.7 % | 40.0 % |

Today's index (what prod serves): `today` 0.043 nDCG@10 (success@10 8.3 %); `en_or` 0.169;
`split_or` 0.168; `split_bm25` 0.182 (success@10 45.0 %). Most relevant records are not in it.

Paired nDCG@10 differences (n = 54):

| Comparison | Mean diff | Wins / losses | p |
|---|---|---|---|
| `en_or` − `today` | +0.410 | 38 / 6 | < 0.0001 |
| `split_or` − `en_or` | +0.049 | 16 / 12 | 0.070 |
| `split_bm25` − `split_or` | +0.096 | 30 / 0 | < 0.0001 |
| `split_idf` − `split_or` | +0.100 | 24 / 7 | < 0.0001 |
| `bm25_or_en` − `en_or` | +0.108 | 28 / 4 | 0.0003 |
| `bm25_or_en` − `split_or` | +0.059 | 24 / 11 | 0.0038 |
| **`bm25_or_en` − `split_bm25`** | **−0.037** | **5 / 17** | **0.0025** |
| `bm25_or_en` − `split_idf` | −0.041 | 10 / 21 | 0.028 |
| `bm25_or_en_split` − `split_bm25` | −0.032 | 3 / 17 | 0.019 |
| `bm25_or_en_split` − `bm25_or_en` | +0.005 | 14 / 11 | 0.73 |
| `bm25_or_uni` − `en_or` | +0.025 | 20 / 18 | 0.54 |
| `bm25_and_en` − `today` | +0.035 | 9 / 3 | 0.37 |
| `en_or_lastpfx` − `en_or` | −0.016 | 1 / 7 | 0.11 |
| `split_or_lastpfx` − `split_or` | −0.006 | 2 / 3 | 0.41 |
| `en_or_pfx` − `en_or` | −0.057 | 10 / 20 | 0.0083 |
| `en_and_or_pfx` − `en_or` | −0.094 | 11 / 25 | 0.0013 |
| `simple_or_pfx` − `en_or` | −0.115 | 11 / 24 | 0.0002 |
| `today`: complete − today's index | +0.292 | 24 / 1 | < 0.0001 |
| `en_or`: complete − today's index | +0.577 | 48 / 2 | < 0.0001 |
| `split_bm25`: complete − today's index | +0.709 | 51 / 1 | < 0.0001 |
| today's index: `en_or` − `today` | +0.125 | 21 / 1 | 0.0001 |

What this says:

- **Completeness first.** The same ranking gains +0.29 to +0.71 on a complete index.
- **OR next.** +0.410 over today's AND. BM25 with AND is no better than today (p 0.37), as in
  the synthetic half.
- **Then tokenization and term rarity.** BM25 (`pg_search`) beats `en_or` by +0.108, as the
  synthetic half predicted. The gap is the default parser, which `unicode_words` does not
  share (`pg_search` gains nothing from pre-split text, p 0.73), plus IDF. Split text plus IDF
  in SQL gets all of it back and more.
- **SQL BM25 beats `pg_search` on the same tokens** (−0.032, p 0.019). The likely cause is
  statistics scope: `pg_search` computes IDF over the whole index, where the largest tenant is
  71 % of the documents; the SQL version uses each tenant's own. Not isolated.
- **Prefixes and fallbacks.** A last-term prefix costs nothing measurable; prefix on every term
  and the AND-first fallback both cost.

### 11.6 Languages

Each row of the complete index was classified by stopwords. Words with digits were dropped
(UUID fragments read as Italian or Hungarian otherwise). The rest were matched against 16
Snowball stopword lists; the most hits wins, English on ties.

| Class | Rows | Share |
|---|---|---|
| UUID only (a lookup id as the display value) | 118,102 | 51.2 % |
| No stopwords (names, codes, short labels) | 60,384 | 26.2 % |
| English | 27,408 | 11.9 % |
| Empty | 21,928 | 9.5 % |
| 13 other languages (largest: French 694, Danish 641) | 2,953 | 1.3 % |

- English is 90.3 % of the 30,361 rows with stopwords. Many "other" rows are misreads: one
  short word that is a stopword in another language. Real Spanish and French text exists.
- Per tenant, English share of rows with stopwords: largest 93.9 %, second 72.2 %, third
  73.0 %, fourth 96.0 %. The fifth (561 rows) is multilingual per row (French, Dutch,
  Spanish, German, Portuguese, English), 10.7 % English.
- All 118,102 UUID-only rows belong to the largest tenant (72 % of its rows).
- 929 rows contain non-ASCII text: 641 with Latin diacritics, 13 in non-Latin scripts. No
  logged query does, but today's query builder would strip it anyway.

### 11.7 Latency

**Method.** The four largest tenants of the complete index. Per tenant, 60 queries: 30 single
words and 30 word pairs, drawn with a fixed seed from that tenant's own records, so nearly all
match. Each query runs through PL/pgSQL `EXECUTE` as `kn_spike_k_app` (NOBYPASSRLS, prod
policy pair), with the tenant bound by `SET LOCAL` and today's explicit `tenant_id` filter, top
100 as today's `LIMIT`. A warm-up pass, then a timed pass; one client. It ran twice: with
`ts_match_vq` as shipped, and with it marked LEAKPROOF inside a transaction that was rolled
back (`proleakproof` reads `f` afterwards).

p50 / p95 in ms:

| Tenant (rows: complete / today's index) | `@@` | `today`, today's index | `today`, complete | `split_or` | `split_bm25` |
|---|---|---|---|---|---|
| largest (164,174 / 31,002) | as shipped | 13.48 / 16.36 | 107.29 / 111.77 | 118.93 / 124.83 | 400.85 / 555.50 |
| | LEAKPROOF | 1.07 / 8.45 | **0.42** / 18.44 | **0.48 / 1.08** | 114.00 / 116.57 |
| second (42,053 / 25,005) | as shipped | 11.04 / 12.07 | 21.32 / 24.82 | 26.93 / 31.28 | 135.52 / 167.33 |
| | LEAKPROOF | 1.11 / 3.62 | 0.57 / 4.57 | 1.96 / 6.55 | 30.40 / 60.76 |
| third (19,079 / 0) | as shipped | 0.22 / 0.24 (no rows) | 8.38 / 10.29 | 8.87 / 10.99 | 70.83 / 88.89 |
| | LEAKPROOF | 0.22 / 0.24 (no rows) | 0.75 / 3.90 | 1.49 / 4.47 | 13.74 / 31.11 |
| fourth (4,147 / 2,119) | as shipped | 1.18 / 1.30 | 1.93 / 2.27 | 2.09 / 2.83 | 9.27 / 13.72 |
| | LEAKPROOF | 0.81 / 0.97 | 0.38 / 1.13 | 0.55 / 1.09 | 3.64 / 7.46 |

- **Today's prod latency** for the largest tenant is 13.5 ms p50 only because its index is
  incomplete. On a complete index, today's query takes 107 ms p50 on the same hardware.
- **The plan explains it.** For the largest tenant and one word, as shipped: a sequential scan
  of the whole table, 230,767 rows removed by the filter to return 8, 152–154 ms. With
  LEAKPROOF: a bitmap index scan on the GIN, 0.46 ms. Both runs return the same hit counts in
  all 16 cells.
- **The synthetic half saw no gain from LEAKPROOF** for a common word (§3.1), because ranking
  every match dominated. Prod-shaped queries return 16–80 rows on average (capped at 100), so
  the index path wins by two orders of magnitude.
- **SQL BM25 still costs 114 ms p50** for the largest tenant with LEAKPROOF. That is the
  per-query statistics: a count and average length over 164,174 rows, plus a document count
  per term. A maintained statistics table removes that work (§9 item 6); not measured.
- AND semantics again: `today` finds nothing for 15–23 of the 60 queries per tenant on the
  complete index; `split_or` for 0–6.

For context, the superuser replay (GIN usable, no RLS) had p50 0.28 ms for `today`, 0.61 ms
for `en_or`, 0.74 ms for `split_or` and about 1.5 ms for `pg_search`.

### 11.8 RLS

**`tsvector` on the clone.** Role `kn_spike_k_app`: LOGIN, NOSUPERUSER, NOBYPASSRLS,
NOINHERIT, SELECT only. Tables carry prod's policy pair verbatim, ENABLE + FORCE. The tenant
is bound per probe with `set_config('app.current_tenant_id', T, true)` (`SET LOCAL`), as the
worker does. Probes: for each of the 18 tenants with rows, 10 terms found only in other
tenants and up to 10 terms shared with other tenants (341 pairs). Superuser counts give the
expected answer.

| Check | Probes | Pass | Rows seen | Foreign rows |
|---|---|---|---|---|
| R0 setting never set | 1 | 1 | 0 | 0 |
| R1 `split_or`, RLS only: count equals the tenant's own matches | 341 | 341 | 41,926 | 0 |
| R2 `split_or` ranked, top 100 | 341 | 341 | 4,721 | 0 |
| R3 `split_or` bound to T, explicit filter for a tenant U that has matches | 341 | 341 | 0 | 0 |
| R4 today's query on prod's `search_index` | 341 | 341 | 28,308 | 0 |
| R5 `split_bm25` (statistics counted in the query), RLS only | 161 | 161 | 4,721 | 0 |
| R6 setting `''` | 1 | by design | 230,775 (18 tenants) | — |
| R7 role pinned to tenant A (`tenant_db_role`), setting = B, `''`, unset | 3 | 3 | 19,079 each, all A's | 0 |
| R8 tenant C's `split_bm25` score before / after 2,000 tenant-B rows | 1 | 1 | 3.457356 / 3.457356 | — |
| R1, R2, R4 again with `ts_match_vq` LEAKPROOF (rolled back) | 1,023 | 1,023 | 41,926 / 4,721 / 28,308 | 0 |

- R1–R5: 1,525 of 1,525 pass.
- R6 is `admin_bypass` working as designed: an empty setting is the platform path. A
  connection that leaks `''` into a tenant request sees every tenant. The single policy of
  spike (a) §5.2 returns 0 there (synthetic R7).
- R7: a pinned role stays on its tenant whatever the setting says.
- R8: per-tenant statistics have no cross-tenant channel. `pg_search`'s global statistics do
  (§3.4).

**`pg_search` on a copy of the clone's data** (local container, single tenant policy, as §3
requires):

| Check | Result |
|---|---|
| B1 RLS only, count (180 foreign-term + 160 shared-term probes) | 340 / 340 pass, 0 foreign rows |
| B2 RLS only, ranked TopK | 340 / 340 pass, 0 foreign rows |
| B4 `paradedb.aggregate`, bound to a 2-row tenant, word that tenant lacks | **counted 7,247 documents** |
| B5 `paradedb.aggregate`, terms on `tenant_id` | **saw 18 tenant ids** |
| B6 `paradedb.index_info` | **saw 230,775 documents** (the whole index) |
| B7 after `REVOKE EXECUTE` | 42501 (permission denied) |

Same result as the synthetic half: row visibility holds, and the index-level functions leak
until revoked.

**Cleanup.** The test role `kn_spike_k_app` was dropped. The `tenant_db_role` test row and the
R8 rows were removed. The local container and its network were removed. Schema `kspike`
remains in `spike_k` (the scratch copy) for re-runs.

## 12. Limits of this spike

Synthetic half:

- One shared host; other spikes were running. Latency is indicative; the ratios are not noisy.
- Synthetic multi-tenant text is sampled words, not real records. Relevance comes from BEIR
  only.
- The tuned `tsvector` variants were picked on the test set (BM25's tokenizer too).
- `sql/mt-setup.sql` ran in two parts on this run (the benchmark query pool was rebuilt after
  a fix). A clean re-run draws a different query pool from the same seed.
- Not run: the CNPG image-volume path; cosign verification of the .deb; a CNPG operator or
  Kubernetes test (the cluster was not touched); replication at 1M rows or under load;
  failover with merges in flight; the uuid tenant-id variant at 1M rows (it plans the same
  way at 480k rows); `partition_by = 'tenant_id'` (Beta); logical replication into a search
  node.

Prod-clone half:

- One judge, the agent that ran the spike and designed the variants. The pool hid which run
  returned each record, but the grades are one reader's view of 160-character snippets.
- 54 judged queries, and 55 of the 60 sampled come from one tenant whose searches are made by
  automated agents. Human search-box behavior is sampled by 5 queries.
- Judged against the clone's data, not the data at the time of each search. Cerbos filtering
  was not replayed: hits are every matching record of the tenant.
- The variants were picked on the same queries they were judged on, as in the synthetic half.
- Latency: one client, warm cache, a query pool from each tenant's own words, one instance on
  a node shared with another benchmark. No concurrency test.
- The leakproof `@@` was tested only inside rolled-back transactions. Its safety was not
  reviewed.
- `si_full` mirrors the `f10ce99` content builder from its source, not by running it (99.84 %
  agreement where both exist).
- Not run: the maintained term-statistics table; `pg_search` latency under RLS on prod data;
  BM25 with per-tenant statistics in `pg_search` (per-tenant indexes or `partition_by`).
