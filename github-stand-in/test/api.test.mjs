// The API (spec p3/15 §7, C17): refs, pull requests, token scope, visibility, the empty
// repository, the knobs, headers and limits.

import assert from 'node:assert/strict';
import { after, before, describe, test } from 'node:test';

import { headOf, makeRepo, start } from './helpers.mjs';

let stand;
before(async () => {
  stand = await start({ bodyLimit: 64 * 1024 });
});
after(async () => {
  await stand.close();
});

/** A commit on top of `parents` with the head's tree and one more file. */
async function commitOn(repo, parents, file) {
  const { tree } = await headOf(stand.api, repo);
  const made = await stand.api('POST', `/repos/${repo.full}/git/trees`, {
    token: repo.token,
    body: { base_tree: tree, tree: [{ path: file, mode: '100644', type: 'blob', content: `${file}\n` }] },
  });
  const commit = await stand.api('POST', `/repos/${repo.full}/git/commits`, {
    token: repo.token,
    body: { message: file, tree: made.body.sha, parents },
  });
  assert.equal(commit.status, 201);
  return commit.body.sha;
}

describe('the repository', () => {
  test('answers its default branch, visibility and the token permissions', async () => {
    const repo = await makeRepo(stand.admin, { defaultBranch: 'trunk' });
    const answer = await stand.api('GET', `/repos/${repo.full}`, { token: repo.token });
    assert.equal(answer.status, 200);
    assert.equal(answer.headers['content-type'], 'application/json; charset=utf-8');
    assert.equal(answer.body.default_branch, 'trunk');
    assert.equal(answer.body.full_name, repo.full);
    assert.equal(answer.body.visibility, 'private');
    assert.equal(answer.body.private, true);
    assert.deepEqual(answer.body.permissions, { admin: false, maintain: false, push: true, triage: true, pull: true });
  });

  test('visibility is public, private or internal; private follows it', async () => {
    for (const [visibility, isPrivate] of [['public', false], ['private', true], ['internal', true]]) {
      const repo = await makeRepo(stand.admin, { visibility });
      const answer = await stand.api('GET', `/repos/${repo.full}`, { token: repo.token });
      assert.equal(answer.body.visibility, visibility);
      assert.equal(answer.body.private, isPrivate);
    }
  });

  test('normal answers carry GitHub-like rate limit headers', async () => {
    const repo = await makeRepo(stand.admin);
    const answer = await stand.api('GET', `/repos/${repo.full}`, { token: repo.token });
    assert.equal(answer.headers['x-ratelimit-limit'], '5000');
    assert.ok(Number(answer.headers['x-ratelimit-remaining']) > 0);
    const reset = Number(answer.headers['x-ratelimit-reset']);
    assert.ok(reset > Date.now() / 1000 && reset <= Date.now() / 1000 + 3601);
    assert.equal(answer.headers['retry-after'], undefined);
  });
});

describe('tokens', () => {
  test('no token or an unknown one is 401; Bearer and token schemes both work', async () => {
    const repo = await makeRepo(stand.admin);
    const none = await stand.api('GET', `/repos/${repo.full}`);
    assert.equal(none.status, 401);
    assert.deepEqual(Object.keys(none.body).sort(), ['documentation_url', 'message']);
    assert.equal((await stand.api('GET', `/repos/${repo.full}`, { token: 'github_pat_unknown' })).status, 401);
    assert.equal((await stand.api('GET', `/repos/${repo.full}`, { token: repo.token, scheme: 'token' })).status, 200);
    assert.equal((await stand.api('GET', `/repos/${repo.full}`, { token: repo.token, scheme: 'bearer' })).status, 200);
  });

  test("another repository's token is 404, as an absent repository", async () => {
    const mine = await makeRepo(stand.admin);
    const theirs = await makeRepo(stand.admin);
    assert.equal((await stand.api('GET', `/repos/${theirs.full}`, { token: mine.token })).status, 404);
    assert.equal((await stand.api('GET', `/repos/${theirs.full}/git/ref/heads/main`, { token: mine.token })).status, 404);
    assert.equal((await stand.api('GET', '/repos/acme/no-such-repository', { token: mine.token })).status, 404);
  });

  test('a token without push reads, shows push false and every write is 403', async () => {
    const repo = await makeRepo(stand.admin, { push: false });
    const read = await stand.api('GET', `/repos/${repo.full}`, { token: repo.token });
    assert.equal(read.status, 200);
    assert.equal(read.body.permissions.push, false);
    const { commit, tree } = await headOf(stand.api, repo);
    assert.equal((await stand.api('GET', `/repos/${repo.full}/git/trees/${tree}?recursive=1`, { token: repo.token })).status, 200);
    assert.equal((await stand.api('GET', `/repos/${repo.full}/pulls?state=open`, { token: repo.token })).status, 200);
    const writes = [
      ['POST', '/git/trees', { base_tree: tree, tree: [{ path: 'x', mode: '100644', type: 'blob', content: 'x' }] }],
      ['POST', '/git/commits', { message: 'm', tree, parents: [commit] }],
      ['POST', '/git/refs', { ref: 'refs/heads/x', sha: commit }],
      ['PATCH', '/git/refs/heads/main', { sha: commit, force: false }],
      ['DELETE', '/git/refs/heads/main', undefined],
      ['POST', '/pulls', { title: 't', head: 'main', base: 'main' }],
      ['PATCH', '/pulls/1', { state: 'closed' }],
    ];
    for (const [method, path, body] of writes) {
      const answer = await stand.api(method, `/repos/${repo.full}${path}`, { token: repo.token, body });
      assert.equal(answer.status, 403, `${method} ${path}`);
    }
  });

  test('addTokens gives a repository another token', async () => {
    const repo = await makeRepo(stand.admin);
    const added = await stand.admin('PATCH', `/_admin/repos/${repo.full}`, { addTokens: [{ token: 'github_pat_added', push: false }] });
    assert.equal(added.status, 200);
    const read = await stand.api('GET', `/repos/${repo.full}`, { token: 'github_pat_added' });
    assert.equal(read.status, 200);
    assert.equal(read.body.permissions.push, false);
  });
});

describe('the empty repository', () => {
  test('answers itself but 409 on every git data call', async () => {
    const repo = await makeRepo(stand.admin, { files: {} });
    assert.equal(repo.head, null);
    const read = await stand.api('GET', `/repos/${repo.full}`, { token: repo.token });
    assert.equal(read.status, 200);
    assert.equal(read.body.default_branch, 'main');
    const calls = [
      ['GET', '/git/ref/heads/main'],
      ['GET', `/git/commits/${'a'.repeat(40)}`],
      ['GET', `/git/trees/${'a'.repeat(40)}?recursive=1`],
      ['POST', '/git/trees', { tree: [{ path: 'x', mode: '100644', type: 'blob', content: 'x' }] }],
      ['POST', '/git/commits', { message: 'm', tree: 'a'.repeat(40), parents: [] }],
      ['POST', '/git/refs', { ref: 'refs/heads/main', sha: 'a'.repeat(40) }],
      ['PATCH', '/git/refs/heads/main', { sha: 'a'.repeat(40) }],
    ];
    for (const [method, path, body] of calls) {
      const answer = await stand.api(method, `/repos/${repo.full}${path}`, { token: repo.token, body });
      assert.equal(answer.status, 409, `${method} ${path}`);
      assert.equal(answer.body.message, 'Git Repository is empty.');
    }
  });
});

describe('refs', () => {
  test('create, create again, fast-forward, refused and forced moves, a missing ref', async () => {
    const repo = await makeRepo(stand.admin);
    const base = repo.head;
    const refs = `/repos/${repo.full}/git/refs`;
    const first = await commitOn(repo, [base], 'first.txt');
    const created = await stand.api('POST', refs, { token: repo.token, body: { ref: 'refs/heads/kelta/save/dev', sha: first } });
    assert.equal(created.status, 201);
    assert.deepEqual([created.body.ref, created.body.object.sha, created.body.object.type], ['refs/heads/kelta/save/dev', first, 'commit']);

    const again = await stand.api('POST', refs, { token: repo.token, body: { ref: 'refs/heads/kelta/save/dev', sha: first } });
    assert.equal(again.status, 422);
    assert.equal(again.body.message, 'Reference already exists');

    const second = await commitOn(repo, [first, base], 'second.txt');
    const moved = await stand.api('PATCH', `${refs}/heads/kelta/save/dev`, { token: repo.token, body: { sha: second, force: false } });
    assert.equal(moved.status, 200);
    assert.equal(moved.body.object.sha, second);

    const diverging = await commitOn(repo, [base], 'diverging.txt');
    const refused = await stand.api('PATCH', `${refs}/heads/kelta/save/dev`, { token: repo.token, body: { sha: diverging, force: false } });
    assert.equal(refused.status, 422);
    assert.equal(refused.body.message, 'Update is not a fast forward');
    const omitted = await stand.api('PATCH', `${refs}/heads/kelta/save/dev`, { token: repo.token, body: { sha: diverging } });
    assert.equal(omitted.status, 422);
    const kept = await stand.api('GET', `/repos/${repo.full}/git/ref/heads/kelta/save/dev`, { token: repo.token });
    assert.equal(kept.body.object.sha, second);

    const forced = await stand.api('PATCH', `${refs}/heads/kelta/save/dev`, { token: repo.token, body: { sha: diverging, force: true } });
    assert.equal(forced.status, 200);

    const missing = await stand.api('PATCH', `${refs}/heads/no/such/branch`, { token: repo.token, body: { sha: base, force: false } });
    assert.equal(missing.status, 422);
    const unknownSha = await stand.api('POST', refs, { token: repo.token, body: { ref: 'refs/heads/other', sha: 'c'.repeat(40) } });
    assert.equal(unknownSha.status, 422);
    const notHeads = await stand.api('POST', refs, { token: repo.token, body: { ref: 'heads/other', sha: base } });
    assert.equal(notHeads.status, 422);
  });

  test('a branch with / literal or as %2F is the same branch', async () => {
    const repo = await makeRepo(stand.admin);
    const first = await commitOn(repo, [repo.head], 'a.txt');
    await stand.api('POST', `/repos/${repo.full}/git/refs`, { token: repo.token, body: { ref: 'refs/heads/kelta/save/dev', sha: first } });
    const literal = await stand.api('GET', `/repos/${repo.full}/git/ref/heads/kelta/save/dev`, { token: repo.token });
    const encoded = await stand.api('GET', `/repos/${repo.full}/git/ref/heads/kelta%2Fsave%2Fdev`, { token: repo.token });
    const lower = await stand.api('GET', `/repos/${repo.full}/git/ref/heads/kelta%2fsave%2fdev`, { token: repo.token });
    assert.equal(literal.status, 200);
    assert.deepEqual(encoded.body, literal.body);
    assert.deepEqual(lower.body, literal.body);
    const second = await commitOn(repo, [first], 'b.txt');
    const moved = await stand.api('PATCH', `/repos/${repo.full}/git/refs/heads/kelta%2Fsave%2Fdev`, {
      token: repo.token,
      body: { sha: second, force: false },
    });
    assert.equal(moved.status, 200);
    assert.equal(moved.body.ref, 'refs/heads/kelta/save/dev');
    const after = await stand.api('GET', `/repos/${repo.full}/git/ref/heads/kelta/save/dev`, { token: repo.token });
    assert.equal(after.body.object.sha, second);
  });

  test('a ref path never leaves the repository', async () => {
    const repo = await makeRepo(stand.admin);
    const other = await makeRepo(stand.admin);
    await stand.admin('PATCH', `/_admin/repos/${other.full}`, { addTokens: [{ token: repo.token, push: true }] });
    for (const path of [
      '/git/ref/heads/..%2F..%2F..%2F..%2F' + other.name,
      '/git/ref/heads/../main',
      '/git/ref/heads/a%2F%2Fb',
      '/git/ref/heads/',
      '/git/ref/heads/%E0%A4%A',
      '/git/ref/heads/main.lock',
      '/git/ref/heads/.hidden',
    ]) {
      const answer = await stand.api('GET', `/repos/${repo.full}${path}`, { token: repo.token });
      assert.equal(answer.status, 404, path);
    }
    const write = await stand.api('PATCH', `/repos/${repo.full}/git/refs/heads/..%2Fmain`, {
      token: repo.token,
      body: { sha: repo.head, force: true },
    });
    assert.equal(write.status, 422);
    assert.equal((await stand.api('GET', `/repos/acme/..%2F${other.name}`, { token: repo.token })).status, 404);
    assert.equal((await stand.api('GET', `/repos/${repo.owner}/%2E%2E`, { token: repo.token })).status, 404);
  });

  test('a ref delete answers 204 and closes its open pull request', async () => {
    const repo = await makeRepo(stand.admin);
    const first = await commitOn(repo, [repo.head], 'a.txt');
    await stand.api('POST', `/repos/${repo.full}/git/refs`, { token: repo.token, body: { ref: 'refs/heads/topic', sha: first } });
    await stand.api('POST', `/repos/${repo.full}/pulls`, { token: repo.token, body: { title: 't', head: 'topic', base: 'main' } });
    const deleted = await stand.api('DELETE', `/repos/${repo.full}/git/refs/heads/topic`, { token: repo.token });
    assert.equal(deleted.status, 204);
    assert.equal(deleted.text, '');
    const pulls = await stand.admin('GET', `/_admin/repos/${repo.full}/pulls`);
    assert.equal(pulls.body[0].state, 'closed');
    assert.equal((await stand.api('DELETE', `/repos/${repo.full}/git/refs/heads/topic`, { token: repo.token })).status, 422);
    assert.equal((await stand.api('DELETE', `/repos/${repo.full}/git/refs/heads/main`, { token: repo.token })).status, 422);
  });
});

describe('pull requests', () => {
  test('lookup, create, duplicate, lookup, close', async () => {
    const repo = await makeRepo(stand.admin);
    const first = await commitOn(repo, [repo.head], 'a.txt');
    await stand.api('POST', `/repos/${repo.full}/git/refs`, { token: repo.token, body: { ref: 'refs/heads/kelta/save/dev', sha: first } });
    const lookup = `/repos/${repo.full}/pulls?head=${encodeURIComponent(`${repo.owner}:kelta/save/dev`)}&base=main&state=open`;
    const none = await stand.api('GET', lookup, { token: repo.token });
    assert.equal(none.status, 200);
    assert.deepEqual(none.body, []);

    const created = await stand.api('POST', `/repos/${repo.full}/pulls`, {
      token: repo.token,
      body: { title: 'Configuration from dev', head: 'kelta/save/dev', base: 'main', body: 'Kelta push 1' },
    });
    assert.equal(created.status, 201);
    assert.equal(created.body.number, 1);
    assert.equal(created.body.state, 'open');
    assert.equal(created.body.head.ref, 'kelta/save/dev');
    assert.equal(created.body.base.ref, 'main');
    assert.equal(typeof created.body.html_url, 'string');

    const duplicate = await stand.api('POST', `/repos/${repo.full}/pulls`, {
      token: repo.token,
      body: { title: 'Again', head: `${repo.owner}:kelta/save/dev`, base: 'main' },
    });
    assert.equal(duplicate.status, 422);
    assert.match(duplicate.body.errors[0].message, /already exists/);

    const one = await stand.api('GET', lookup, { token: repo.token });
    assert.equal(one.body.length, 1);
    assert.deepEqual(
      [one.body[0].number, one.body[0].state, one.body[0].head.ref, one.body[0].base.ref, one.body[0].title],
      [1, 'open', 'kelta/save/dev', 'main', 'Configuration from dev'],
    );
    const unencoded = await stand.api('GET', `/repos/${repo.full}/pulls?head=${repo.owner}:kelta/save/dev&base=main&state=open`, { token: repo.token });
    assert.equal(unencoded.body.length, 1);
    const otherOwner = await stand.api('GET', `/repos/${repo.full}/pulls?head=someone:kelta/save/dev&state=open`, { token: repo.token });
    assert.deepEqual(otherOwner.body, []);

    const edited = await stand.api('PATCH', `/repos/${repo.full}/pulls/1`, { token: repo.token, body: { title: 'Renamed', body: 'b' } });
    assert.equal(edited.status, 200);
    assert.equal(edited.body.title, 'Renamed');
    const closed = await stand.api('PATCH', `/repos/${repo.full}/pulls/1`, { token: repo.token, body: { state: 'closed' } });
    assert.equal(closed.status, 200);
    assert.equal(closed.body.state, 'closed');
    assert.deepEqual((await stand.api('GET', lookup, { token: repo.token })).body, []);
    const listedClosed = await stand.api('GET', `/repos/${repo.full}/pulls?state=closed`, { token: repo.token });
    assert.equal(listedClosed.body.length, 1);

    // A closed pull request no longer blocks a new one.
    const reopened = await stand.api('POST', `/repos/${repo.full}/pulls`, {
      token: repo.token,
      body: { title: 'Next', head: 'kelta/save/dev', base: 'main' },
    });
    assert.equal(reopened.status, 201);
    assert.equal(reopened.body.number, 2);
    assert.equal((await stand.api('PATCH', `/repos/${repo.full}/pulls/99`, { token: repo.token, body: { state: 'closed' } })).status, 404);
  });

  test('an unknown head or base, or nothing to merge, is 422', async () => {
    const repo = await makeRepo(stand.admin);
    const pulls = `/repos/${repo.full}/pulls`;
    assert.equal((await stand.api('POST', pulls, { token: repo.token, body: { title: 't', head: 'nope', base: 'main' } })).status, 422);
    const first = await commitOn(repo, [repo.head], 'a.txt');
    await stand.api('POST', `/repos/${repo.full}/git/refs`, { token: repo.token, body: { ref: 'refs/heads/topic', sha: first } });
    assert.equal((await stand.api('POST', pulls, { token: repo.token, body: { title: 't', head: 'topic', base: 'nope' } })).status, 422);
    assert.equal((await stand.api('POST', pulls, { token: repo.token, body: { title: 't', head: 'other:topic', base: 'main' } })).status, 422);
    assert.equal((await stand.api('POST', pulls, { token: repo.token, body: { head: 'topic', base: 'main' } })).status, 422);
    await stand.api('POST', `/repos/${repo.full}/git/refs`, { token: repo.token, body: { ref: 'refs/heads/same', sha: repo.head } });
    assert.equal((await stand.api('POST', pulls, { token: repo.token, body: { title: 't', head: 'same', base: 'main' } })).status, 422);
  });
});

describe('knobs', () => {
  test('latencyMs delays every answer', async () => {
    const repo = await makeRepo(stand.admin);
    assert.equal((await stand.admin('PATCH', `/_admin/repos/${repo.full}`, { latencyMs: 300 })).status, 200);
    let started = Date.now();
    await stand.api('GET', `/repos/${repo.full}`, { token: repo.token });
    assert.ok(Date.now() - started >= 290);
    started = Date.now();
    await stand.api('GET', `/repos/${repo.full}`, { token: 'unknown' });
    assert.ok(Date.now() - started >= 290);
    await stand.admin('PATCH', `/_admin/repos/${repo.full}`, { latencyMs: 0 });
    started = Date.now();
    await stand.api('GET', `/repos/${repo.full}`, { token: repo.token });
    assert.ok(Date.now() - started < 250);
  });

  test('truncateTrees marks every tree listing truncated', async () => {
    const repo = await makeRepo(stand.admin, { files: { 'a/b.txt': 'b\n' } });
    const { tree } = await headOf(stand.api, repo);
    await stand.admin('PATCH', `/_admin/repos/${repo.full}`, { truncateTrees: true });
    for (const query of ['', '?recursive=1']) {
      const listing = await stand.api('GET', `/repos/${repo.full}/git/trees/${tree}${query}`, { token: repo.token });
      assert.equal(listing.status, 200);
      assert.equal(listing.body.truncated, true, query);
    }
    await stand.admin('PATCH', `/_admin/repos/${repo.full}`, { truncateTrees: false });
    const listing = await stand.api('GET', `/repos/${repo.full}/git/trees/${tree}`, { token: repo.token });
    assert.equal(listing.body.truncated, false);
  });

  test('redirect answers the repository with 301 under its own prefix', async () => {
    const repo = await makeRepo(stand.admin);
    await stand.admin('PATCH', `/_admin/repos/${repo.full}`, { redirect: true });
    const answer = await stand.api('GET', `/repos/${repo.full}`, { token: repo.token });
    assert.equal(answer.status, 301);
    assert.equal(answer.headers.location, `/repos/${repo.full}/_moved`);
    assert.equal((await stand.api('GET', `/repos/${repo.full}/git/ref/heads/main`, { token: repo.token })).status, 200);
    const followed = await stand.api('GET', `/repos/${repo.full}/_moved`, { token: repo.token });
    assert.equal(followed.status, 404);
    const logged = await stand.admin('GET', `/_admin/requests?repo=${encodeURIComponent(repo.full)}`);
    assert.ok(logged.body.some((entry) => entry.path.includes('/_moved')));
  });

  test('rateLimited primary and secondary answer 403 with their headers', async () => {
    const repo = await makeRepo(stand.admin);
    await stand.admin('PATCH', `/_admin/repos/${repo.full}`, { rateLimited: 'primary' });
    for (const path of ['', '/git/ref/heads/main', '/pulls']) {
      const answer = await stand.api('GET', `/repos/${repo.full}${path}`, { token: repo.token });
      assert.equal(answer.status, 403, path);
      assert.equal(answer.headers['x-ratelimit-remaining'], '0');
      const reset = Number(answer.headers['x-ratelimit-reset']);
      assert.ok(Math.abs(reset - (Date.now() / 1000 + 3600)) < 5);
      assert.equal(answer.headers['retry-after'], undefined);
    }
    await stand.admin('PATCH', `/_admin/repos/${repo.full}`, { rateLimited: 'secondary' });
    const secondary = await stand.api('POST', `/repos/${repo.full}/git/trees`, { token: repo.token, body: { tree: [] } });
    assert.equal(secondary.status, 403);
    assert.equal(secondary.headers['retry-after'], '3600');
    assert.ok(Number(secondary.headers['x-ratelimit-remaining']) > 0);
    await stand.admin('PATCH', `/_admin/repos/${repo.full}`, { rateLimited: null });
    assert.equal((await stand.api('GET', `/repos/${repo.full}`, { token: repo.token })).status, 200);
  });

  test('a bad knob or an unknown repository is refused', async () => {
    const repo = await makeRepo(stand.admin);
    for (const body of [{ latencyMs: -1 }, { latencyMs: 'slow' }, { truncateTrees: 1 }, { redirect: 'yes' }, { rateLimited: 'tertiary' }, { other: true }, { addTokens: [{}] }]) {
      assert.equal((await stand.admin('PATCH', `/_admin/repos/${repo.full}`, body)).status, 400, JSON.stringify(body));
    }
    assert.equal((await stand.admin('PATCH', '/_admin/repos/acme/no-such-repository', { latencyMs: 1 })).status, 404);
  });
});

describe('bodies and routes', () => {
  test('a body over the limit is 413; malformed JSON is 400; an unknown route is 404', async () => {
    const repo = await makeRepo(stand.admin);
    const big = JSON.stringify({ tree: [{ path: 'big', mode: '100644', type: 'blob', content: 'x'.repeat(70 * 1024) }] });
    assert.equal((await stand.api('POST', `/repos/${repo.full}/git/trees`, { token: repo.token, body: big })).status, 413);
    assert.equal((await stand.api('POST', `/repos/${repo.full}/git/trees`, { token: repo.token, body: '{"tree": [' })).status, 400);
    assert.equal((await stand.api('POST', `/repos/${repo.full}/git/trees`, { token: repo.token, body: '[]' })).status, 400);
    assert.equal((await stand.api('GET', `/repos/${repo.full}/contents/README.md`, { token: repo.token })).status, 404);
    assert.equal((await stand.api('GET', '/user', { token: repo.token })).status, 404);
    assert.equal((await stand.api('PUT', `/repos/${repo.full}`, { token: repo.token, body: {} })).status, 404);
  });
});
