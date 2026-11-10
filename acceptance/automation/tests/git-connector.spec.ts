/**
 * P3.15 — the git connector: the connection, save to git, drift
 * (spec: kn-dev/specs/p3/15-git-connector.md, §6).
 *
 * Kelta Next only. Black-box through `/api/config-git-pushes`, the settings routes, the export and
 * `/api/job-runs`, against the GitHub stand-in (support/git.ts): no case reaches github.com.
 * Status (2026-11-09): slice p3/15 is built (kn-core#176, first in kn-core v0.44.0); all 32 cases
 * passed twice on a local all-in-one test stack with the Phase 3 test overlay (`KN_PHASE=3
 * KN_SLICES=p3/15`). `forSlice('p3/15')` stays: it tags the cases for the Phase 3 gate.
 * Environment: support/api.ts and support/git.ts.
 *
 * The cases run in order: they share the git tenant's connection, which each case sets for its own
 * fresh repository and removes afterwards. The git tenant is one no other case writes, so its
 * export holds still between a save and its check.
 */
import { expect, test } from '@playwright/test';

import {
  admin,
  call,
  errorsOf,
  expectError,
  member,
  need,
  resourceOf,
  resourcesOf,
  show,
  uniqueName,
  type Client,
} from '../support/api';
import { createScheduledJob, deleteScheduledJob, finishedJobRun, runNow } from '../support/flows';
import {
  ALLOW_PUBLIC_SETTING,
  BRANCH_SETTING,
  CREDENTIAL_SETTING,
  DRIFT_JOB,
  DRIFT_TYPE,
  MANIFEST,
  PREFIX_SETTING,
  addToken,
  at,
  branchOf,
  connect,
  createRepo,
  credentialFor,
  disconnect,
  exportedFiles,
  finishedPush,
  foreignCommit,
  gitAdmin,
  gitPat,
  isWrite,
  knobs,
  mergePull,
  postPush,
  pullUrlOf,
  pullsOf,
  requestsOf,
  save,
  under,
  type Connection,
} from '../support/git';
import { writeTenantSetting } from '../support/retention';
import { registerSecret } from '../support/run-secrets';
import { forSlice } from '../support/slices';
import { expectNoLeak, rawOf } from '../support/vault';

const GIT_ENV = 'GIT_TENANT_BASE_URL and GIT_TENANT_TOKEN';

test.describe('P3.15 git connector', forSlice('p3/15'), () => {
  test.describe.configure({ mode: 'serial' });

  let connection: Connection | null = null;
  const scheduled: string[] = [];

  test.afterEach(async ({ request }) => {
    const git = gitAdmin;
    if (git === null) return;
    for (const id of scheduled.splice(0)) await deleteScheduledJob(request, git, id);
    await disconnect(request, git);
    connection = null;
  });

  // -------------------------------------------------------------------------------------------
  // The connection (C1, C2).
  // -------------------------------------------------------------------------------------------

  test('the connection must name a github-token credential', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const missing = await writeTenantSetting(request, git, CREDENTIAL_SETTING, uniqueName('no-such').replace(/_/g, '-'));
    expectError(missing, 400, 'reference', '/data/attributes/value');
  });

  test('branch names git refuses are refused', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const refused: [string, string][] = [
      [BRANCH_SETTING, 'release..1'],
      [BRANCH_SETTING, 'release.'],
      [BRANCH_SETTING, '.hidden'],
      [BRANCH_SETTING, 'main.lock'],
      [BRANCH_SETTING, 'team/x.lock/main'],
      [PREFIX_SETTING, 'ma'],
      [PREFIX_SETTING, '/kelta/'],
    ];
    for (const [key, value] of refused) {
      const result = await writeTenantSetting(request, git, key, value);
      expect(result.status, `${key}=${value}: ${show(result)}`).toBe(400);
      const pointers = errorsOf(result).map((error) => error.source?.pointer);
      expect(pointers, `${key}=${value}: ${show(result)}`).toContain('/data/attributes/value');
    }
  });

  test('the credential the connection names cannot be deleted', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    connection = await connect(request, git, await createRepo(request));
    const removed = await call(request, git, 'DELETE', `/api/credentials/${connection.credential.id}`);
    expectError(removed, 409, 'IN_USE');
  });

  test('the connection is not in the export', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    connection = await connect(request, git, await createRepo(request));
    const files = await exportedFiles(request, git, connection.environment);
    const carrying = Object.entries(files).filter(([, text]) => text.includes('"config.git.'));
    expect(carrying.map(([path]) => path)).toEqual([]);
  });

  test('a PAT can save but cannot change the connection', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const pat = need(gitPat, 'GIT_TENANT_PAT');
    const repo = await createRepo(request);
    connection = await connect(request, git, repo);
    const push = await save(request, pat);
    expect(push.attributes, JSON.stringify(push.attributes)).toMatchObject({ status: 'SUCCEEDED', outcome: 'COMMITTED' });
    const other = await credentialFor(request, git, repo, repo.token);
    const refused = await writeTenantSetting(request, pat, CREDENTIAL_SETTING, other.attributes.name);
    expectError(refused, 403, 'DESTRUCTIVE_NEEDS_SESSION');
  });

  // -------------------------------------------------------------------------------------------
  // Saving (C3–C8).
  // -------------------------------------------------------------------------------------------

  test('saving without a connection is 409 CONFIG_GIT_NOT_CONFIGURED', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    expectError(await postPush(request, git), 409, 'CONFIG_GIT_NOT_CONFIGURED');
  });

  test('a member cannot save to git', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN');
    const refused = await postPush(request, asMember);
    expect(refused.status, show(refused)).toBe(403);
  });

  test('a save commits the export on the save branch and opens a pull request', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const repo = await createRepo(request);
    connection = await connect(request, git, repo);
    const before = await branchOf(request, repo, 'main');

    const push = await save(request, git, 'Acceptance save');
    expect(push.attributes, JSON.stringify(push.attributes)).toMatchObject({
      status: 'SUCCEEDED',
      outcome: 'COMMITTED',
      environment: connection.environment,
      repository: repo.fullName,
      baseBranch: 'main',
      baseCommit: before?.commit,
      branch: connection.branch,
    });
    expect(Number(push.attributes.written)).toBeGreaterThan(0);
    expect(typeof push.attributes.contentSentAt).toBe('string');

    const branch = await branchOf(request, repo, connection.branch);
    expect(branch?.commit).toBe(push.attributes.commit);
    expect(branch?.parents).toEqual([before?.commit]);
    const expected = await exportedFiles(request, git, connection.environment);
    expect(under(branch?.files ?? {}, connection.path)).toEqual(expected);
    expect(Object.keys(branch?.files ?? {}).some((path) => path.endsWith(MANIFEST))).toBe(false);

    const pulls = await pullsOf(request, repo);
    expect(pulls).toHaveLength(1);
    expect(pulls[0]).toMatchObject({ head: connection.branch, base: 'main', state: 'open', title: 'Acceptance save' });
    expect(push.attributes.pullRequestNumber).toBe(pulls[0].number);
    expect(push.attributes.pullRequestUrl).toBe(pullUrlOf(repo, pulls[0].number));
  });

  test('a save keeps other overlays and files outside the managed paths', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const kept = {
      'README.md': '# Configuration\n',
      'ci/notes.txt': 'outside the tree\n',
      'config/environments/e~prod.json': '{\n  "entries": []\n}\n',
      'config/collections/notes.txt': 'not an item file\n',
    };
    const repo = await createRepo(request, kept);
    connection = await connect(request, git, repo);
    const push = await save(request, git);
    expect(push.attributes.status, JSON.stringify(push.attributes)).toBe('SUCCEEDED');
    const branch = await branchOf(request, repo, connection.branch);
    for (const [path, text] of Object.entries(kept)) expect(branch?.files[path], path).toBe(text);
  });

  test('a save removes item files the export lacks', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const ghost = 'config/collections/k~acceptance-ghost.json';
    const repo = await createRepo(request, { 'README.md': '# Configuration\n', [ghost]: '{\n  "name": "acceptance-ghost"\n}\n' });
    connection = await connect(request, git, repo);
    const push = await save(request, git);
    expect(push.attributes.status, JSON.stringify(push.attributes)).toBe('SUCCEEDED');
    expect(Number(push.attributes.removed)).toBeGreaterThanOrEqual(1);
    const branch = await branchOf(request, repo, connection.branch);
    expect(branch?.files[ghost]).toBeUndefined();
  });

  test('a save with nothing to change is NO_CHANGES and calls no write', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const repo = await createRepo(request);
    connection = await connect(request, git, repo);
    // The base branch already holds the export, the connection's credential included.
    await foreignCommit(request, repo, 'main', at(await exportedFiles(request, git, connection.environment), connection.path));

    const push = await save(request, git);
    expect(push.attributes, JSON.stringify(push.attributes)).toMatchObject({
      status: 'SUCCEEDED',
      outcome: 'NO_CHANGES',
      written: 0,
      removed: 0,
    });
    expect(push.attributes.commit ?? null).toBeNull();
    expect(await branchOf(request, repo, connection.branch)).toBeNull();
    expect(await pullsOf(request, repo)).toEqual([]);
    expect((await requestsOf(request, repo)).filter(isWrite)).toEqual([]);
  });

  test('a save with nothing to change closes the open pull request', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const repo = await createRepo(request);
    connection = await connect(request, git, repo);
    const first = await save(request, git);
    expect(first.attributes.outcome, JSON.stringify(first.attributes)).toBe('COMMITTED');
    // Someone else brings the base branch to the environment's configuration.
    await foreignCommit(request, repo, 'main', at(await exportedFiles(request, git, connection.environment), connection.path));

    const second = await save(request, git);
    expect(second.attributes, JSON.stringify(second.attributes)).toMatchObject({
      status: 'SUCCEEDED',
      outcome: 'NO_CHANGES',
      pullRequestNumber: first.attributes.pullRequestNumber,
    });
    const pull = (await pullsOf(request, repo)).find((p) => p.number === first.attributes.pullRequestNumber);
    expect(pull?.state).toBe('closed');
  });

  test('a second save fast-forwards the save branch and keeps the open pull request', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const repo = await createRepo(request);
    connection = await connect(request, git, repo);
    const first = await save(request, git);
    expect(first.attributes.outcome, JSON.stringify(first.attributes)).toBe('COMMITTED');

    const job = await createScheduledJob(request, git);
    scheduled.push(job.id);
    const second = await save(request, git);
    expect(second.attributes, JSON.stringify(second.attributes)).toMatchObject({ status: 'SUCCEEDED', outcome: 'COMMITTED' });
    expect(second.attributes.commit).not.toBe(first.attributes.commit);
    expect(second.attributes.pullRequestNumber).toBe(first.attributes.pullRequestNumber);

    const branch = await branchOf(request, repo, connection.branch);
    expect(branch?.commit).toBe(second.attributes.commit);
    expect(branch?.parents).toEqual([first.attributes.commit, second.attributes.baseCommit]);
    expect(under(branch?.files ?? {}, connection.path)).toEqual(await exportedFiles(request, git, connection.environment));
    expect((await pullsOf(request, repo)).filter((pull) => pull.state === 'open')).toHaveLength(1);
    expect((await requestsOf(request, repo)).filter((logged) => logged.force === true)).toEqual([]);
  });

  test('a save branch someone else moved is refused GIT_BRANCH_MOVED', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const repo = await createRepo(request);
    connection = await connect(request, git, repo);
    const first = await save(request, git);
    expect(first.attributes.outcome, JSON.stringify(first.attributes)).toBe('COMMITTED');
    const theirs = await foreignCommit(request, repo, connection.branch, { 'config/REVIEW.md': 'a reviewer note\n' });

    const job = await createScheduledJob(request, git);
    scheduled.push(job.id);
    const refused = await save(request, git);
    expect(refused.attributes, JSON.stringify(refused.attributes)).toMatchObject({ status: 'FAILED', errorCode: 'GIT_BRANCH_MOVED' });
    expect((await branchOf(request, repo, connection.branch))?.commit).toBe(theirs);
  });

  test('a base branch equal to the save branch is refused GIT_BRANCH_CONFLICT', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const repo = await createRepo(request);
    await foreignCommit(request, repo, 'kelta/save/dev', { 'NOTES.md': 'a branch someone made\n' });
    connection = await connect(request, git, repo, { branch: 'kelta/save/dev' });
    const refused = await save(request, git);
    expect(refused.attributes, JSON.stringify(refused.attributes)).toMatchObject({ status: 'FAILED', errorCode: 'GIT_BRANCH_CONFLICT' });
    expect((await requestsOf(request, repo)).filter(isWrite)).toEqual([]);
  });

  test('a save never writes the base branch', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const repo = await createRepo(request);
    const base = await branchOf(request, repo, 'main');
    connection = await connect(request, git, repo);
    const push = await save(request, git);
    expect(push.attributes.outcome, JSON.stringify(push.attributes)).toBe('COMMITTED');
    expect(await branchOf(request, repo, 'main')).toEqual(base);
    const writes = (await requestsOf(request, repo)).filter(isWrite);
    expect(writes.filter((logged) => logged.ref === 'refs/heads/main')).toEqual([]);
    expect(writes.filter((logged) => logged.path.endsWith('/merge'))).toEqual([]);
  });

  test('a connection changed under a queued save fails CONFIG_GIT_CONNECTION_CHANGED', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const first = await createRepo(request);
    const second = await createRepo(request);
    // Every read of the first repository waits, so the change lands before the push's first write.
    await knobs(request, first, { latencyMs: 1500 });
    connection = await connect(request, git, first);
    const other = await credentialFor(request, git, second, second.token);

    const posted = await postPush(request, git);
    expect(posted.status, show(posted)).toBe(201);
    const moved = await writeTenantSetting(request, git, CREDENTIAL_SETTING, other.attributes.name);
    expect([200, 201], show(moved)).toContain(moved.status);

    const push = await finishedPush(request, git, resourceOf(posted).id);
    expect(push.attributes, JSON.stringify(push.attributes)).toMatchObject({
      status: 'FAILED',
      errorCode: 'CONFIG_GIT_CONNECTION_CHANGED',
      repository: first.fullName,
    });
    expect((await requestsOf(request, first)).filter(isWrite)).toEqual([]);
    expect(await requestsOf(request, second)).toEqual([]);
  });

  test('a public repository needs allow-public-repository', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const repo = await createRepo(request, undefined, { visibility: 'public' });
    connection = await connect(request, git, repo);
    const refused = await save(request, git);
    expect(refused.attributes, JSON.stringify(refused.attributes)).toMatchObject({ status: 'FAILED', errorCode: 'GIT_REPOSITORY_PUBLIC' });
    expect((await requestsOf(request, repo)).filter(isWrite)).toEqual([]);

    const allowed = await writeTenantSetting(request, git, ALLOW_PUBLIC_SETTING, true);
    expect([200, 201], show(allowed)).toContain(allowed.status);
    const saved = await save(request, git);
    expect(saved.attributes, JSON.stringify(saved.attributes)).toMatchObject({ status: 'SUCCEEDED', outcome: 'COMMITTED' });
  });

  // -------------------------------------------------------------------------------------------
  // Failures (C11, C13).
  // -------------------------------------------------------------------------------------------

  test('an empty repository fails GIT_REPOSITORY_EMPTY', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const repo = await createRepo(request, {});
    connection = await connect(request, git, repo);
    const refused = await save(request, git);
    expect(refused.attributes, JSON.stringify(refused.attributes)).toMatchObject({ status: 'FAILED', errorCode: 'GIT_REPOSITORY_EMPTY' });
    expect((await requestsOf(request, repo)).filter(isWrite)).toEqual([]);
  });

  test('a token without push access fails INSUFFICIENT_ACCESS', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const repo = await createRepo(request);
    const readOnly = await addToken(request, repo, false);
    connection = await connect(request, git, repo, { token: readOnly });
    const refused = await save(request, git);
    expect(refused.attributes, JSON.stringify(refused.attributes)).toMatchObject({ status: 'FAILED', errorCode: 'INSUFFICIENT_ACCESS' });
    expect(await branchOf(request, repo, connection.branch)).toBeNull();
  });

  test('a rejected token fails REJECTED and appears in no answer', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const repo = await createRepo(request);
    const wrong = registerSecret(`github_pat_${uniqueName('wrong').replace(/_/g, '')}`);
    connection = await connect(request, git, repo, { token: wrong });
    const posted = await postPush(request, git);
    expect(posted.status, show(posted)).toBe(201);
    expectNoLeak(posted, wrong);
    const refused = await finishedPush(request, git, resourceOf(posted).id);
    expect(refused.attributes, JSON.stringify(refused.attributes)).toMatchObject({ status: 'FAILED', errorCode: 'REJECTED' });
    expect(JSON.stringify(refused).includes(wrong)).toBe(false);
    const listed = await call(request, git, 'GET', '/api/config-git-pushes?sort=-queuedAt');
    expect(listed.status, show(listed)).toBe(200);
    expect(rawOf(listed).includes(wrong)).toBe(false);
  });

  test('a rate limit fails GIT_RATE_LIMITED without waiting past the deadline', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    // Both shapes ask for an hour, longer than any push deadline (spec p3/15 C16).
    for (const shape of ['primary', 'secondary'] as const) {
      const repo = await createRepo(request);
      await knobs(request, repo, { rateLimited: shape });
      connection = await connect(request, git, repo);
      const started = Date.now();
      const refused = await save(request, git);
      expect(refused.attributes, `${shape}: ${JSON.stringify(refused.attributes)}`).toMatchObject({
        status: 'FAILED',
        errorCode: 'GIT_RATE_LIMITED',
        attempts: 1,
      });
      expect(Date.now() - started, shape).toBeLessThan(30_000);
    }
  });

  test('a redirect is not followed', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const repo = await createRepo(request);
    await knobs(request, repo, { redirect: true });
    connection = await connect(request, git, repo);
    const refused = await save(request, git);
    expect(refused.attributes, JSON.stringify(refused.attributes)).toMatchObject({ status: 'FAILED', errorCode: 'UNEXPECTED_ANSWER' });
    // The redirect points under the repository's own prefix, so a followed one would be logged.
    const served = await requestsOf(request, repo);
    expect(served.length).toBeGreaterThan(0);
    expect(served.filter((logged) => logged.path.includes('/_moved'))).toEqual([]);
  });

  test('a truncated tree fails GIT_TREE_TOO_LARGE', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const repo = await createRepo(request, { 'README.md': '# Configuration\n', 'config/README.md': 'the tree lives here\n' });
    await knobs(request, repo, { truncateTrees: true });
    connection = await connect(request, git, repo);
    const refused = await save(request, git);
    expect(refused.attributes, JSON.stringify(refused.attributes)).toMatchObject({ status: 'FAILED', errorCode: 'GIT_TREE_TOO_LARGE' });
    expect((await requestsOf(request, repo)).filter(isWrite)).toEqual([]);
  });

  test('one save at a time', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const repo = await createRepo(request);
    await knobs(request, repo, { latencyMs: 1500 });
    connection = await connect(request, git, repo);
    const first = await postPush(request, git);
    expect(first.status, show(first)).toBe(201);
    const second = await postPush(request, git);
    const conflict = expectError(second, 409, 'CONFIG_GIT_PUSH_IN_PROGRESS');
    expect(conflict.meta?.pushId).toBe(resourceOf(first).id);
    await finishedPush(request, git, resourceOf(first).id);
  });

  test('the saved credential file has its name and no secret', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const repo = await createRepo(request);
    connection = await connect(request, git, repo);
    const push = await save(request, git);
    expect(push.attributes.outcome, JSON.stringify(push.attributes)).toBe('COMMITTED');
    const files = (await branchOf(request, repo, connection.branch))?.files ?? {};
    const name = String(connection.credential.attributes.name);
    const credentialFiles = Object.entries(files).filter(([path]) => path.startsWith(`${connection?.path}/credentials/`));
    expect(credentialFiles.some(([, text]) => text.includes(`"${name}"`)), Object.keys(files).join(', ')).toBe(true);
    for (const [path, text] of Object.entries(files)) expect(text.includes(repo.token), path).toBe(false);
  });

  // -------------------------------------------------------------------------------------------
  // The push log (C3).
  // -------------------------------------------------------------------------------------------

  test('pushes refuse edits and deletes', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const repo = await createRepo(request);
    connection = await connect(request, git, repo);
    const push = await save(request, git);
    const edit = await call(request, git, 'PATCH', `/api/config-git-pushes/${push.id}`, {
      data: { type: 'config-git-pushes', id: push.id, attributes: { title: 'changed' } },
    });
    expectError(edit, 403, 'READ_ONLY_COLLECTION');
    const removed = await call(request, git, 'DELETE', `/api/config-git-pushes/${push.id}`);
    expectError(removed, 403, 'READ_ONLY_COLLECTION');
  });

  test('another tenant cannot read a push', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const repo = await createRepo(request);
    connection = await connect(request, git, repo);
    const push = await save(request, git);
    const foreign = await call(request, admin, 'GET', `/api/config-git-pushes/${push.id}`);
    expect(foreign.status, show(foreign)).toBe(404);
  });

  // -------------------------------------------------------------------------------------------
  // Drift (C9, C10).
  // -------------------------------------------------------------------------------------------

  test('the drift job type runs as the system and is seeded in every tenant', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const types = await call(request, admin, 'GET', `/api/job-types?filter[key]=${DRIFT_TYPE}`);
    expect(types.status, show(types)).toBe(200);
    const [type] = resourcesOf(types);
    expect(type?.attributes, show(types)).toMatchObject({ key: DRIFT_TYPE, owner: 'core', runsAs: 'system' });
    for (const client of [admin, git] as Client[]) {
      const rows = await call(request, client, 'GET', `/api/scheduled-jobs?filter[jobType]=${DRIFT_TYPE}`);
      expect(rows.status, `${client.label}: ${show(rows)}`).toBe(200);
      const seeded = resourcesOf(rows).find((row) => row.attributes.name === DRIFT_JOB);
      expect(seeded?.attributes, `${client.label}: ${show(rows)}`).toMatchObject({ active: true, parameters: {} });
    }
  });

  test('drift without a connection does nothing', async ({ request }) => {
    const rows = await call(request, admin, 'GET', `/api/scheduled-jobs?filter[name]=${DRIFT_JOB}`);
    const [job] = resourcesOf(rows);
    expect(job, show(rows)).toBeDefined();
    const queued = await runNow(request, admin, job.id);
    expect(queued.status, show(queued)).toBe(201);
    const run = await finishedJobRun(request, admin, resourceOf(queued).id);
    expect(run.attributes, JSON.stringify(run.attributes)).toMatchObject({ status: 'SUCCEEDED', output: { configured: false } });
  });

  test('drift is in sync after a merged save and counts a later change', async ({ request }) => {
    const git = need(gitAdmin, GIT_ENV);
    const repo = await createRepo(request);
    connection = await connect(request, git, repo);
    const push = await save(request, git);
    expect(push.attributes.outcome, JSON.stringify(push.attributes)).toBe('COMMITTED');
    await mergePull(request, repo, Number(push.attributes.pullRequestNumber));
    const writesBefore = (await requestsOf(request, repo)).filter(isWrite).length;

    const rows = await call(request, git, 'GET', `/api/scheduled-jobs?filter[name]=${DRIFT_JOB}`);
    const [job] = resourcesOf(rows);
    expect(job, show(rows)).toBeDefined();
    const drift = async () => {
      const queued = await runNow(request, git, job.id);
      expect(queued.status, show(queued)).toBe(201);
      return finishedJobRun(request, git, resourceOf(queued).id);
    };

    const inSync = await drift();
    expect(inSync.attributes, JSON.stringify(inSync.attributes)).toMatchObject({
      status: 'SUCCEEDED',
      output: { configured: true, inSync: true, written: 0, removed: 0, repository: repo.fullName, baseBranch: 'main' },
    });

    const added = await createScheduledJob(request, git);
    scheduled.push(added.id);
    const drifted = await drift();
    expect(drifted.attributes, JSON.stringify(drifted.attributes)).toMatchObject({
      status: 'SUCCEEDED',
      output: { configured: true, inSync: false },
    });
    expect(Number((drifted.attributes.output as Record<string, unknown>).written)).toBeGreaterThanOrEqual(1);
    // Drift commits nothing: the stand-in served it reads only.
    expect((await requestsOf(request, repo)).filter(isWrite)).toHaveLength(writesBefore);
  });

  // -------------------------------------------------------------------------------------------
  // The page (C15).
  // -------------------------------------------------------------------------------------------

  test('the git setup page is a seeded view', async ({ request }) => {
    const routes = await call(request, admin, 'GET', '/api/ui-routes?filter[name]=core.config-git');
    expect(routes.status, show(routes)).toBe(200);
    const [route] = resourcesOf(routes);
    expect(route?.attributes, show(routes)).toMatchObject({
      path: '/config-git',
      area: 'setup',
      target: { kind: 'view', ref: 'core.config-git' },
      permissions: ['CUSTOMIZE_APPLICATION'],
    });
    const views = await call(request, admin, 'GET', '/api/ui-views?filter[name]=core.config-git');
    expect(views.status, show(views)).toBe(200);
    expect(resourcesOf(views), show(views)).toHaveLength(1);
  });
});
