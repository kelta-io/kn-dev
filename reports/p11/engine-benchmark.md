# The report engine over a million records (p11/01 R53)

Written by `records_it::reports::benchmark` in kn-core with `KN_UPDATE_DOCS=1`; the nightly job runs the
test and fails when a run takes `reports.max-live-seconds` (20 s) or more. 1000000 deals point at 50000
accounts; the owner-scoped caller owns a hundredth of both. PostgreSQL 15.19 (Debian 15.19-1.pgdg13+2), row-level security on, a
debug build of core on a laptop: read the numbers against each other, not as a promise.

## Seconds for one run, three runs sorted

| Report | A caller who | Fastest | Middle | Slowest |
|---|---|---:|---:|---:|
| Revenue by month, beside the year before | reads everything | 1.74 | 1.79 | 1.83 |
| Revenue by the account's region and the stage, with subtotals | reads everything | 0.65 | 0.66 | 0.67 |
| The ten accounts that bring the most, and the rest | reads everything | 1.16 | 1.19 | 1.21 |
| Median, 90th percentile and distinct accounts by region and quarter | reads everything | 1.65 | 1.88 | 1.91 |
| The latest hundred open deals of the north | reads everything | 0.48 | 0.49 | 0.51 |
| Revenue by month, beside the year before | reads what they own | 0.04 | 0.04 | 0.04 |
| Revenue by the account's region and the stage, with subtotals | reads what they own | 0.01 | 0.01 | 0.01 |
| The ten accounts that bring the most, and the rest | reads what they own | 0.03 | 0.03 | 0.03 |
| Median, 90th percentile and distinct accounts by region and quarter | reads what they own | 0.02 | 0.02 | 0.03 |
| The latest hundred open deals of the north | reads what they own | 0.01 | 0.01 | 0.02 |

## Plans

Each statement's plan without its conditions, which hold the caller's ids.

### Revenue by month, beside the year before: a caller who reads everything

```
groups
Limit  (cost=0.27..65472.11 rows=1461 width=37)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
  ->  MixedAggregate  (cost=0.00..65471.84 rows=1461 width=37)
        ->  Result  (cost=0.00..55448.12 rows=498812 width=41)
              ->  Seq Scan on deals t  (cost=0.00..55448.12 rows=498812 width=41)

groups
Limit  (cost=0.27..65537.51 rows=1461 width=37)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
  ->  MixedAggregate  (cost=0.00..65537.24 rows=1461 width=37)
        ->  Result  (cost=0.00..55469.92 rows=500992 width=41)
              ->  Seq Scan on deals t  (cost=0.00..55469.92 rows=500992 width=41)
```

### Revenue by the account's region and the stage, with subtotals: a caller who reads everything

```
groups
Limit  (cost=231228.61..231791.22 rows=15003 width=70)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
  ->  GroupAggregate  (cost=231228.07..306228.10 rows=2000001 width=70)
        ->  Sort  (cost=231228.07..233728.07 rows=1000000 width=74)
              ->  Result  (cost=2113.01..42698.23 rows=1000000 width=74)
                    ->  Hash Left Join  (cost=2113.01..42698.23 rows=1000000 width=74)
                          ->  Seq Scan on deals t  (cost=0.00..37960.00 rows=1000000 width=52)
                          ->  Hash  (cost=1488.00..1488.00 rows=50000 width=21)
                                ->  Result  (cost=0.00..1488.00 rows=50000 width=21)
                                      ->  Seq Scan on accounts t_1  (cost=0.00..1488.00 rows=50000 width=21)
```

### The ten accounts that bring the most, and the rest: a caller who reads everything

```
top
Limit  (cost=224917.80..224917.83 rows=11 width=82)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
  ->  Sort  (cost=224917.26..227417.26 rows=1000000 width=82)
        ->  HashAggregate  (cost=156135.73..202620.10 rows=1000000 width=82)
              ->  Result  (cost=2113.01..40198.23 rows=1000000 width=57)
                    ->  Hash Left Join  (cost=2113.01..40198.23 rows=1000000 width=40)
                          ->  Seq Scan on deals t  (cost=0.00..35460.00 rows=1000000 width=24)
                          ->  Hash  (cost=1488.00..1488.00 rows=50000 width=16)
                                ->  Result  (cost=0.00..1488.00 rows=50000 width=16)
                                      ->  Seq Scan on accounts t_1  (cost=0.00..1488.00 rows=50000 width=16)

groups
Limit  (cost=210718.64..218259.46 rows=10002 width=49)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
  ->  GroupAggregate  (cost=210718.10..251808.14 rows=54501 width=49)
        ->  Sort  (cost=210718.07..213218.07 rows=1000000 width=49)
              ->  Result  (cost=2113.01..42698.23 rows=1000000 width=49)
                    ->  Hash Left Join  (cost=2113.01..42698.23 rows=1000000 width=49)
                          ->  Seq Scan on deals t  (cost=0.00..37960.00 rows=1000000 width=48)
                          ->  Hash  (cost=1488.00..1488.00 rows=50000 width=16)
                                ->  Result  (cost=0.00..1488.00 rows=50000 width=16)
                                      ->  Seq Scan on accounts t_1  (cost=0.00..1488.00 rows=50000 width=16)

groups
Limit  (cost=49701.50..49701.52 rows=1 width=32)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
  ->  Aggregate  (cost=49700.96..49700.98 rows=1 width=32)
        ->  Result  (cost=2113.03..40198.45 rows=950250 width=8)
              ->  Hash Left Join  (cost=2113.03..40198.45 rows=950250 width=8)
                    ->  Seq Scan on deals t  (cost=0.00..35460.00 rows=1000000 width=24)
                    ->  Hash  (cost=1488.00..1488.00 rows=50000 width=16)
                          ->  Result  (cost=0.00..1488.00 rows=50000 width=16)
                                ->  Seq Scan on accounts t_1  (cost=0.00..1488.00 rows=50000 width=16)
```

### Median, 90th percentile and distinct accounts by region and quarter: a caller who reads everything

```
groups
Limit  (cost=168709.10..172332.90 rows=20004 width=70)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
  ->  GroupAggregate  (cost=168708.56..349696.60 rows=999085 width=70)
        ->  Sort  (cost=168708.56..169955.59 rows=498812 width=118)
              ->  Result  (cost=2113.01..60117.65 rows=498812 width=118)
                    ->  Hash Left Join  (cost=2113.01..60117.65 rows=498812 width=118)
                          ->  Seq Scan on deals t  (cost=0.00..56695.15 rows=498812 width=84)
                          ->  Hash  (cost=1488.00..1488.00 rows=50000 width=21)
                                ->  Result  (cost=0.00..1488.00 rows=50000 width=21)
                                      ->  Seq Scan on accounts t_1  (cost=0.00..1488.00 rows=50000 width=21)
```

### The latest hundred open deals of the north: a caller who reads everything

```
records
Limit  (cost=48862.54..48862.79 rows=101 width=65)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
  ->  Sort  (cost=48862.00..49218.46 rows=142585 width=65)
        ->  Result  (cost=1820.72..43402.27 rows=142585 width=65)
              ->  Hash Join  (cost=1820.72..40907.03 rows=142585 width=83)
                    ->  Seq Scan on deals t  (cost=0.00..37960.00 rows=429033 width=67)
                    ->  Hash  (cost=1613.00..1613.00 rows=16617 width=16)
                          ->  Seq Scan on accounts t_1  (cost=0.00..1613.00 rows=16617 width=16)
```

### Revenue by month, beside the year before: a caller who reads what they own

```
groups
Limit  (cost=0.70..14582.53 rows=1459 width=37)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
  ->  MixedAggregate  (cost=0.42..14582.26 rows=1459 width=37)
        ->  Result  (cost=0.42..14439.06 rows=4789 width=41)
              ->  Index Scan using ix_deals_owned_by on deals t  (cost=0.42..14439.06 rows=4789 width=41)
                    Index Cond: ((tenant_id = '01a2c868-3957-7677-b900-c6000407aff1'::uuid) AND (owned_by = '00000000-0000-4000-8000-300000000001'::uuid))

groups
Limit  (cost=0.70..14583.16 rows=1459 width=37)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
  ->  MixedAggregate  (cost=0.42..14582.89 rows=1459 width=37)
        ->  Result  (cost=0.42..14439.27 rows=4810 width=41)
              ->  Index Scan using ix_deals_owned_by on deals t  (cost=0.42..14439.27 rows=4810 width=41)
                    Index Cond: ((tenant_id = '01a2c868-3957-7677-b900-c6000407aff1'::uuid) AND (owned_by = '00000000-0000-4000-8000-300000000001'::uuid))
```

### Revenue by the account's region and the stage, with subtotals: a caller who reads what they own

```
groups
Limit  (cost=703.66..12567.90 rows=15003 width=70)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
  ->  MixedAggregate  (cost=703.12..15887.10 rows=19201 width=70)
        ->  Result  (cost=703.12..14999.07 rows=9600 width=74)
              ->  Hash Left Join  (cost=703.12..14999.07 rows=9600 width=74)
                    ->  Index Scan using ix_deals_owned_by on deals t  (cost=0.42..14271.17 rows=9600 width=52)
                          Index Cond: ((tenant_id = '01a2c868-3957-7677-b900-c6000407aff1'::uuid) AND (owned_by = '00000000-0000-4000-8000-300000000001'::uuid))
                    ->  Hash  (cost=696.48..696.48 rows=497 width=21)
                          ->  Result  (cost=0.29..696.48 rows=497 width=21)
                                ->  Index Scan using ix_accounts_owned_by on accounts t_1  (cost=0.29..696.48 rows=497 width=21)
                                      Index Cond: ((tenant_id = '01a2c868-3957-7677-b900-c6000407aff1'::uuid) AND (owned_by = '00000000-0000-4000-8000-300000000001'::uuid))
```

### The ten accounts that bring the most, and the rest: a caller who reads what they own

```
top
Limit  (cost=15525.66..15525.69 rows=11 width=82)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
  ->  Sort  (cost=15525.12..15549.12 rows=9600 width=82)
        ->  HashAggregate  (cost=15071.07..15311.07 rows=9600 width=82)
              ->  Result  (cost=703.12..14975.07 rows=9600 width=57)
                    ->  Hash Left Join  (cost=703.12..14975.07 rows=9600 width=40)
                          ->  Index Scan using ix_deals_owned_by on deals t  (cost=0.42..14247.17 rows=9600 width=24)
                                Index Cond: ((tenant_id = '01a2c868-3957-7677-b900-c6000407aff1'::uuid) AND (owned_by = '00000000-0000-4000-8000-300000000001'::uuid))
                          ->  Hash  (cost=696.48..696.48 rows=497 width=16)
                                ->  Result  (cost=0.29..696.48 rows=497 width=16)
                                      ->  Index Scan using ix_accounts_owned_by on accounts t_1  (cost=0.29..696.48 rows=497 width=16)
                                            Index Cond: ((tenant_id = '01a2c868-3957-7677-b900-c6000407aff1'::uuid) AND (owned_by = '00000000-0000-4000-8000-300000000001'::uuid))

groups
Limit  (cost=703.68..15418.17 rows=524 width=49)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
  ->  MixedAggregate  (cost=703.14..15417.63 rows=524 width=49)
        ->  Result  (cost=703.12..14999.07 rows=9600 width=49)
              ->  Hash Left Join  (cost=703.12..14999.07 rows=9600 width=49)
                    ->  Index Scan using ix_deals_owned_by on deals t  (cost=0.42..14271.17 rows=9600 width=48)
                          Index Cond: ((tenant_id = '01a2c868-3957-7677-b900-c6000407aff1'::uuid) AND (owned_by = '00000000-0000-4000-8000-300000000001'::uuid))
                    ->  Hash  (cost=696.48..696.48 rows=497 width=16)
                          ->  Result  (cost=0.29..696.48 rows=497 width=16)
                                ->  Index Scan using ix_accounts_owned_by on accounts t_1  (cost=0.29..696.48 rows=497 width=16)
                                      Index Cond: ((tenant_id = '01a2c868-3957-7677-b900-c6000407aff1'::uuid) AND (owned_by = '00000000-0000-4000-8000-300000000001'::uuid))

groups
Limit  (cost=15066.86..15066.88 rows=1 width=32)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
  ->  Aggregate  (cost=15066.32..15066.34 rows=1 width=32)
        ->  Result  (cost=703.14..14975.10 rows=9122 width=8)
              ->  Hash Left Join  (cost=703.14..14975.10 rows=9122 width=8)
                    ->  Index Scan using ix_deals_owned_by on deals t  (cost=0.42..14247.17 rows=9600 width=24)
                          Index Cond: ((tenant_id = '01a2c868-3957-7677-b900-c6000407aff1'::uuid) AND (owned_by = '00000000-0000-4000-8000-300000000001'::uuid))
                    ->  Hash  (cost=696.48..696.48 rows=497 width=16)
                          ->  Result  (cost=0.29..696.48 rows=497 width=16)
                                ->  Index Scan using ix_accounts_owned_by on accounts t_1  (cost=0.29..696.48 rows=497 width=16)
                                      Index Cond: ((tenant_id = '01a2c868-3957-7677-b900-c6000407aff1'::uuid) AND (owned_by = '00000000-0000-4000-8000-300000000001'::uuid))
```

### Median, 90th percentile and distinct accounts by region and quarter: a caller who reads what they own

```
groups
Limit  (cost=15459.58..16516.03 rows=11037 width=70)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
  ->  GroupAggregate  (cost=15459.04..16515.49 rows=11037 width=70)
        ->  Sort  (cost=15459.04..15471.02 rows=4789 width=118)
              ->  Result  (cost=703.12..15166.30 rows=4789 width=118)
                    ->  Hash Left Join  (cost=703.12..15166.30 rows=4789 width=118)
                          ->  Index Scan using ix_deals_owned_by on deals t  (cost=0.42..14451.04 rows=4789 width=84)
                                Index Cond: ((tenant_id = '01a2c868-3957-7677-b900-c6000407aff1'::uuid) AND (owned_by = '00000000-0000-4000-8000-300000000001'::uuid))
                          ->  Hash  (cost=696.48..696.48 rows=497 width=21)
                                ->  Result  (cost=0.29..696.48 rows=497 width=21)
                                      ->  Index Scan using ix_accounts_owned_by on accounts t_1  (cost=0.29..696.48 rows=497 width=21)
                                            Index Cond: ((tenant_id = '01a2c868-3957-7677-b900-c6000407aff1'::uuid) AND (owned_by = '00000000-0000-4000-8000-300000000001'::uuid))
```

### The latest hundred open deals of the north: a caller who reads what they own

```
records
Limit  (cost=7232.55..7232.59 rows=14 width=65)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
    ->  Result  (cost=0.00..0.27 rows=1 width=16)
  ->  Sort  (cost=7232.01..7232.05 rows=14 width=65)
        ->  Result  (cost=0.72..7231.75 rows=14 width=65)
              ->  Nested Loop  (cost=0.72..7231.50 rows=14 width=83)
                    ->  Index Scan using ix_accounts_owned_by on accounts t_1  (cost=0.29..697.72 rows=165 width=16)
                          Index Cond: ((tenant_id = '01a2c868-3957-7677-b900-c6000407aff1'::uuid) AND (owned_by = '00000000-0000-4000-8000-300000000001'::uuid))
                    ->  Index Scan using ix_deals_account on deals t  (cost=0.42..39.59 rows=1 width=67)
                          Index Cond: ((tenant_id = '01a2c868-3957-7677-b900-c6000407aff1'::uuid) AND (account = t_1.id))
```
