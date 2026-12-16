# Calculation runs runbook (kn-dev spec p10/06)

## A run is stuck `QUEUED` or `PLANNING`

1. `GET /{slug}/api/calculation-runs/{id}`: `status`, `chunksDone`, `subjectsTotal`, `errorCode`.
2. The plan job is the queue kind `core.calculation.plan`; chunks are `core.calculation.chunk`. Look for a dead job (`docs/runbooks/jobs.md` → Dead queue jobs) and replay it: planning resumes where it stopped and a repeated chunk is a no-op.
3. `ENGINE_UNAVAILABLE` on the run: no engine is wired for the kind (the module that supplies the calculator is not installed or is disabled).

## A subject failed

`GET …/{id}/subjects?filter[status]=FAILED` lists them with the error code. Fix the cause, then `POST …/{id}/subject-retries` resets the failed subjects to `PENDING` and the run continues. `calc.subject-timeout` and `calc.max-output-bytes` bound one subject.

## A VERIFY run says `NON_DETERMINISTIC`

A VERIFY run (`mode: VERIFY`, `verifies` the run) recomputes every succeeded subject from its stored inputs and compares the result hash. It writes nothing. The first `calc.verify.max-differences` differing subjects fail `HASH_DIFFERS`; counters `subjectsMatched`, `subjectsDiffer`, `subjectsMissing`. A difference means the engine, a pinned input or the function changed since the run: compare the engine digests recorded per subject.

## Deleting runs

A `CANCELLED` or `FAILED` run is purged with `DELETE …/{id}`: the job `core.calculation.purge` deletes its result rows as the run's owner (the owner needs delete permission on the output collections), then the run. A closed run is never deleted. `core.calculations.retention` (scheduled `calculations-retention`) deletes final runs older than `calc.retention.max-age-days` that wrote no rows, and the stored inputs of closed runs older than `calc.inputs.keep-days-after-close`. Both settings default to 0 (keep everything).

## Quota

`quota.calculation-subjects-per-month` is consumed when planning ends; over it the run fails `QUOTA_EXCEEDED` and nothing is computed.
