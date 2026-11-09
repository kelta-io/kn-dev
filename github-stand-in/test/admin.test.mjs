// The admin API (spec p3/15 Annex A), as acceptance/automation/support/git.ts drives it.

import assert from 'node:assert/strict';
import { after, before, describe, test } from 'node:test';

import { blobId } from '../server.mjs';
import { headOf, makeRepo, start } from './helpers.mjs';

let stand;
before(async () => {
  stand = await start();
});
after(async () => {
  await stand.close();
});

const requestsOf = async (repo) => {
  const read = await stand.admin('GET', `/_admin/requests?repo=${encodeURIComponent(repo.full)}`);
  assert.equal(read.status, 200);
  assert.ok(Array.isArray(read.body), 'a bare array');
  return read.body;
};

/** Commits `file` on `branch` (created from main) through the API and opens a pull request. */
async function pullFrom(repo, branch, file) {
  const { commit, tree } = await headOf(stand.api, repo);
  const made = await stand.api('POST', `/repos/${repo.full}/git/trees`, {
    token: repo.token,
    body: { base_tree: tree, tree: [{ path: file, mode: '100644', type: 'blob', content: `${file}\n` }] },
  });
  const created = await stand.api('POST', `/repos/${repo.full}/git/commits`, {
    token: repo.token,
    body: { message: file, tree: made.body.sha, parents: [commit] },
  });
  await stand.api('POST', `/repos/${repo.full}/git/refs`, { token: repo.token, body: { ref: `refs/heads/${branch}`, sha: created.body.sha } });
  const pull = await stand.api('POST', `/repos/${repo.full}/pulls`, {
    token: repo.token,
    body: { title: `Save ${file}`, head: branch, base: 'main', body: 'Kelta push x' },
  });
  assert.equal(pull.status, 201);
  return { number: pull.body.number, commit: created.body.sha, base: commit };
}

describe('health and reset', () => {
  test('health answers ok', async () => {
    const health = await stand.admin('GET', '/_admin/health');
    assert.equal(health.status, 200);
    assert.deepEqual(health.body, { ok: true });
    assert.equal(health.headers.get('content-type'), 'application/json; charset=utf-8');
  });

  test('reset forgets every repository and request', async () => {
    const local = await start();
    try {
      const repo = await makeRepo(local.admin);
      await local.api('GET', `/repos/${repo.full}`, { token: repo.token });
      const reset = await local.admin('POST', '/_admin/reset');
      assert.equal(reset.status, 204);
      assert.equal(reset.body, null);
      assert.equal((await local.api('GET', `/repos/${repo.full}`, { token: repo.token })).status, 401);
      const logged = await local.admin('GET', `/_admin/requests?repo=${encodeURIComponent(repo.full)}`);
      assert.equal(logged.body.length, 1, 'only the call after the reset');
      assert.equal((await local.admin('GET', `/_admin/repos/${repo.full}/branches/main`)).status, 404);
    } finally {
      await local.close();
    }
  });

  test('an unknown admin route is 404 and the API port has no admin route', async () => {
    assert.equal((await stand.admin('GET', '/_admin/nothing')).status, 404);
    assert.equal((await stand.admin('GET', '/repos/acme/x')).status, 404);
    assert.equal((await stand.api('GET', '/_admin/health')).status, 404);
    assert.equal((await stand.api('POST', '/_admin/reset')).status, 404);
  });
});

describe('repositories', () => {
  test('a repository answers its head commit; with no files it is empty', async () => {
    const repo = await makeRepo(stand.admin, { files: { 'README.md': 'x\n' } });
    assert.match(repo.head, /^[0-9a-f]{40}$/);
    const empty = await makeRepo(stand.admin, { files: {} });
    assert.equal(empty.head, null);
    assert.equal((await stand.admin('GET', `/_admin/repos/${empty.full}/branches/main`)).status, 404);
  });

  test('a duplicate or malformed repository is refused', async () => {
    const repo = await makeRepo(stand.admin);
    const again = await stand.admin('POST', '/_admin/repos', { owner: repo.owner, name: repo.name, files: {}, tokens: [] });
    assert.equal(again.status, 409);
    for (const body of [
      { owner: 'a/b', name: 'x' },
      { owner: 'acme', name: '..' },
      { owner: 'acme', name: 'bad-branch', defaultBranch: 'a..b' },
      { owner: 'acme', name: 'bad-visibility', visibility: 'secret' },
      { owner: 'acme', name: 'bad-files', files: { '../x': 'x' } },
      { owner: 'acme', name: 'bad-files-2', files: { x: 1 } },
      { owner: 'acme', name: 'bad-tokens', tokens: [{ token: 'has space' }] },
    ]) {
      assert.equal((await stand.admin('POST', '/_admin/repos', body)).status, 400, JSON.stringify(body));
    }
    assert.equal((await stand.admin('POST', '/_admin/repos', 'not json')).status, 400);
  });
});

describe('branches and commits', () => {
  test('a branch answers its commit, parents and whole file map; the branch may hold /', async () => {
    const files = { 'README.md': '# Configuration\n', 'config/collections/k~notes.json': '{}\n' };
    const repo = await makeRepo(stand.admin, { files });
    const main = await stand.admin('GET', `/_admin/repos/${repo.full}/branches/main`);
    assert.equal(main.status, 200);
    assert.deepEqual(main.body, { commit: repo.head, parents: [], files });

    const commit = await stand.admin('POST', `/_admin/repos/${repo.full}/commits`, {
      branch: 'kelta/save/dev',
      files: { 'NOTES.md': 'a branch someone made\n', 'README.md': null },
      message: 'A reviewer edit',
    });
    assert.equal(commit.status, 201);
    const saved = await stand.admin('GET', `/_admin/repos/${repo.full}/branches/kelta/save/dev`);
    assert.equal(saved.status, 200);
    assert.equal(saved.body.commit, commit.body.commit);
    assert.deepEqual(saved.body.parents, [repo.head]);
    assert.deepEqual(saved.body.files, { 'NOTES.md': 'a branch someone made\n', 'config/collections/k~notes.json': '{}\n' });
    const encoded = await stand.admin('GET', `/_admin/repos/${repo.full}/branches/kelta%2Fsave%2Fdev`);
    assert.deepEqual(encoded.body, saved.body);

    // The API sees the commit; its tree has git's ids.
    const ref = await stand.api('GET', `/repos/${repo.full}/git/ref/heads/kelta%2Fsave%2Fdev`, { token: repo.token });
    assert.equal(ref.body.object.sha, commit.body.commit);
    const { tree } = await headOf(stand.api, repo, 'kelta/save/dev');
    const listing = await stand.api('GET', `/repos/${repo.full}/git/trees/${tree}?recursive=1`, { token: repo.token });
    assert.equal(listing.body.tree.find((entry) => entry.path === 'NOTES.md').sha, blobId('a branch someone made\n'));

    const next = await stand.admin('POST', `/_admin/repos/${repo.full}/commits`, { branch: 'kelta/save/dev', files: { 'more.txt': 'm\n' } });
    const after = await stand.admin('GET', `/_admin/repos/${repo.full}/branches/kelta/save/dev`);
    assert.deepEqual(after.body.parents, [commit.body.commit]);
    assert.equal(after.body.commit, next.body.commit);
    assert.equal((await stand.admin('GET', `/_admin/repos/${repo.full}/branches/no/such`)).status, 404);
    assert.equal((await stand.admin('GET', '/_admin/repos/acme/no-such-repository/branches/main')).status, 404);
  });

  test('a commit on the default branch of an empty repository makes it non-empty', async () => {
    const repo = await makeRepo(stand.admin, { files: {} });
    const made = await stand.admin('POST', `/_admin/repos/${repo.full}/commits`, { branch: 'main', files: { 'a.txt': 'a\n' } });
    assert.equal(made.status, 201);
    const ref = await stand.api('GET', `/repos/${repo.full}/git/ref/heads/main`, { token: repo.token });
    assert.equal(ref.status, 200);
    assert.equal(ref.body.object.sha, made.body.commit);
  });

  test('a malformed commit is refused', async () => {
    const repo = await makeRepo(stand.admin);
    for (const body of [{ files: {} }, { branch: 'a..b' }, { branch: 'x', files: { '/abs': 'x' } }, { branch: 'x', files: { 'y/z': 1 } }, { branch: 'x', message: 3 }]) {
      assert.equal((await stand.admin('POST', `/_admin/repos/${repo.full}/commits`, body)).status, 400, JSON.stringify(body));
    }
    const throughFile = await stand.admin('POST', `/_admin/repos/${repo.full}/commits`, { branch: 'x', files: { 'README.md/inner': 'x' } });
    assert.equal(throughFile.status, 400);
  });
});

describe('pull requests', () => {
  test('the list is a bare array of number, title, body, head, headCommit, base and state', async () => {
    const repo = await makeRepo(stand.admin);
    assert.deepEqual((await stand.admin('GET', `/_admin/repos/${repo.full}/pulls`)).body, []);
    const pull = await pullFrom(repo, 'kelta/save/dev', 'a.txt');
    const listed = await stand.admin('GET', `/_admin/repos/${repo.full}/pulls`);
    assert.deepEqual(listed.body, [
      { number: pull.number, title: 'Save a.txt', body: 'Kelta push x', head: 'kelta/save/dev', headCommit: pull.commit, base: 'main', state: 'open' },
    ]);
    // headCommit follows the branch while the pull request is open.
    const moved = await stand.admin('POST', `/_admin/repos/${repo.full}/commits`, { branch: 'kelta/save/dev', files: { 'b.txt': 'b\n' } });
    assert.equal((await stand.admin('GET', `/_admin/repos/${repo.full}/pulls`)).body[0].headCommit, moved.body.commit);
  });

  test('a merge commits the head tree onto the base, closes the pull request and can delete the branch', async () => {
    const repo = await makeRepo(stand.admin);
    const pull = await pullFrom(repo, 'kelta/save/dev', 'a.txt');
    const merged = await stand.admin('POST', `/_admin/repos/${repo.full}/pulls/${pull.number}/merge`, { deleteBranch: true });
    assert.equal(merged.status, 200);
    const main = await stand.admin('GET', `/_admin/repos/${repo.full}/branches/main`);
    assert.equal(main.body.commit, merged.body.commit);
    assert.deepEqual(main.body.parents, [pull.base, pull.commit]);
    assert.deepEqual(main.body.files, { 'README.md': '# Configuration\n', 'a.txt': 'a.txt\n' });
    const headTree = (await stand.api('GET', `/repos/${repo.full}/git/commits/${pull.commit}`, { token: repo.token })).body.tree.sha;
    const mergeTree = (await stand.api('GET', `/repos/${repo.full}/git/commits/${merged.body.commit}`, { token: repo.token })).body.tree.sha;
    assert.equal(mergeTree, headTree);
    assert.equal((await stand.admin('GET', `/_admin/repos/${repo.full}/pulls`)).body[0].state, 'closed');
    assert.equal((await stand.admin('GET', `/_admin/repos/${repo.full}/branches/kelta/save/dev`)).status, 404);
    assert.equal((await stand.admin('POST', `/_admin/repos/${repo.full}/pulls/${pull.number}/merge`, {})).status, 409);
    assert.equal((await stand.admin('POST', `/_admin/repos/${repo.full}/pulls/99/merge`, {})).status, 404);
  });

  test('a merge without deleteBranch keeps the branch', async () => {
    const repo = await makeRepo(stand.admin);
    const pull = await pullFrom(repo, 'topic', 'a.txt');
    assert.equal((await stand.admin('POST', `/_admin/repos/${repo.full}/pulls/${pull.number}/merge`)).status, 200);
    assert.equal((await stand.admin('GET', `/_admin/repos/${repo.full}/branches/topic`)).status, 200);
  });
});

describe('the request log', () => {
  test('every API call, as requested, with authorized, ref and force; never a token; no admin call', async () => {
    const repo = await makeRepo(stand.admin);
    const other = await makeRepo(stand.admin);
    assert.deepEqual(await requestsOf(repo), []);
    const { commit } = await headOf(stand.api, repo);
    await stand.api('GET', `/repos/${repo.full}`, { token: other.token });
    await stand.api('GET', `/repos/${repo.full}`);
    await stand.api('POST', `/repos/${repo.full}/git/refs`, { token: repo.token, body: { ref: 'refs/heads/kelta/save/dev', sha: commit } });
    await stand.api('PATCH', `/repos/${repo.full}/git/refs/heads/kelta%2Fsave%2Fdev`, { token: repo.token, body: { sha: commit, force: false } });
    await stand.api('PATCH', `/repos/${repo.full}/git/refs/heads/kelta/save/dev`, { token: repo.token, body: { sha: commit, force: true } });
    await stand.api('GET', `/repos/${repo.full}/pulls?head=acme:kelta/save/dev&state=open`, { token: repo.token });
    await stand.admin('GET', `/_admin/repos/${repo.full}/branches/main`);
    await stand.admin('PATCH', `/_admin/repos/${repo.full}`, { latencyMs: 0 });

    const logged = await requestsOf(repo);
    assert.deepEqual(logged, [
      { method: 'GET', path: `/repos/${repo.full}/git/ref/heads/main`, authorized: true },
      { method: 'GET', path: `/repos/${repo.full}/git/commits/${commit}`, authorized: true },
      { method: 'GET', path: `/repos/${repo.full}`, authorized: false },
      { method: 'GET', path: `/repos/${repo.full}`, authorized: false },
      { method: 'POST', path: `/repos/${repo.full}/git/refs`, authorized: true, ref: 'refs/heads/kelta/save/dev' },
      {
        method: 'PATCH',
        path: `/repos/${repo.full}/git/refs/heads/kelta%2Fsave%2Fdev`,
        authorized: true,
        ref: 'refs/heads/kelta/save/dev',
        force: false,
      },
      { method: 'PATCH', path: `/repos/${repo.full}/git/refs/heads/kelta/save/dev`, authorized: true, ref: 'refs/heads/kelta/save/dev', force: true },
      { method: 'GET', path: `/repos/${repo.full}/pulls?head=acme:kelta/save/dev&state=open`, authorized: true },
    ]);
    const text = JSON.stringify(logged);
    assert.equal(text.includes(repo.token), false);
    assert.equal(text.includes(other.token), false);
    assert.deepEqual(await requestsOf(other), []);
  });

  test('a repository the stand-in does not hold is logged under its name', async () => {
    const repo = await makeRepo(stand.admin);
    await stand.api('GET', '/repos/acme/never-made', { token: repo.token });
    const read = await stand.admin('GET', `/_admin/requests?repo=${encodeURIComponent('acme/never-made')}`);
    assert.deepEqual(read.body, [{ method: 'GET', path: '/repos/acme/never-made', authorized: false }]);
    assert.equal((await stand.admin('GET', '/_admin/requests')).status, 400);
  });
});
