// Blob and tree ids, `base_tree`, nested paths, `sha: null` deletes and empty-tree removal, each
// compared with git on the same files (spec p3/15 C17).

import assert from 'node:assert/strict';
import { after, before, describe, test } from 'node:test';

import { blobId } from '../server.mjs';
import { git, gitTreeOf, headOf, makeRepo, parseLsTree, scratchGit, start } from './helpers.mjs';

/** Names that exercise git's order: a tree sorts as if its name ended in `/`. */
const FILES = {
  'README.md': '# Configuration\n',
  Zebra: 'upper case\n',
  'a b.txt': 'a space\n',
  'a-b': 'a dash\n',
  'a.b': 'a dot\n',
  'a/x.txt': 'in a\n',
  'a/y/z.json': '{\n  "deep": true\n}\n',
  a0: 'a zero\n',
  'b/c/d/e.txt': 'alone in b\n',
  'collections/k~notes.json': '{\n  "name": "notes"\n}\n',
  'environments/e~dev.json': '{\n  "entries": []\n}\n',
  'ü.txt': 'not ascii ✓\n',
  z: 'last\n',
};

let stand;
before(async () => {
  stand = await start();
});
after(async () => {
  await stand.close();
});

describe('blob ids', () => {
  test('are git hash-object ids', () => {
    const repo = scratchGit();
    try {
      for (const text of ['', 'hello\n', 'no newline', 'not ascii ✓\n', '{\n  "a": 1\n}\n', 'x'.repeat(100_000)]) {
        assert.equal(blobId(text), git(repo.dir, ['hash-object', '--stdin'], text).trim(), JSON.stringify(text.slice(0, 20)));
      }
      const bytes = Buffer.from([0, 1, 2, 255, 254, 10]);
      assert.equal(blobId(bytes), git(repo.dir, ['hash-object', '--stdin'], bytes).toString('utf8').trim());
    } finally {
      repo.done();
    }
  });

  test('the API lists git ids for every file', async () => {
    const repo = await makeRepo(stand.admin, { files: FILES });
    const { tree } = await headOf(stand.api, repo);
    const listing = await stand.api('GET', `/repos/${repo.full}/git/trees/${tree}?recursive=1`, { token: repo.token });
    const scratch = scratchGit();
    try {
      for (const [path, text] of Object.entries(FILES)) {
        const entry = listing.body.tree.find((candidate) => candidate.path === path);
        assert.equal(entry?.sha, git(scratch.dir, ['hash-object', '--stdin'], text).trim(), path);
        assert.equal(entry.size, Buffer.byteLength(text), path);
      }
    } finally {
      scratch.done();
    }
  });
});

describe('trees', () => {
  test("a repository's root tree is git's for the same files", async () => {
    const repo = await makeRepo(stand.admin, { files: FILES });
    const ours = await headOf(stand.api, repo);
    const theirs = gitTreeOf(FILES);
    try {
      assert.equal(ours.tree, theirs.tree);
    } finally {
      theirs.done();
    }
  });

  test('listings equal git ls-tree, plain and recursive', async () => {
    const repo = await makeRepo(stand.admin, { files: FILES });
    const { tree } = await headOf(stand.api, repo);
    const theirs = gitTreeOf(FILES);
    try {
      const pick = (entries) => entries.map(({ path, mode, type, sha }) => ({ mode, type, sha, path }));
      const plain = await stand.api('GET', `/repos/${repo.full}/git/trees/${tree}`, { token: repo.token });
      assert.equal(plain.status, 200);
      assert.equal(plain.body.sha, tree);
      assert.equal(plain.body.truncated, false);
      assert.deepEqual(pick(plain.body.tree), parseLsTree(theirs.ls(['-z'])));
      const recursive = await stand.api('GET', `/repos/${repo.full}/git/trees/${tree}?recursive=1`, { token: repo.token });
      assert.deepEqual(pick(recursive.body.tree), parseLsTree(theirs.ls(['-r', '-t', '-z'])));
      assert.ok(recursive.body.tree.some((entry) => entry.type === 'tree' && entry.mode === '040000'));
      assert.ok(recursive.body.tree.filter((entry) => entry.type === 'tree').every((entry) => entry.size === undefined));
      // GitHub: any value of `recursive` lists recursively.
      const zero = await stand.api('GET', `/repos/${repo.full}/git/trees/${tree}?recursive=0`, { token: repo.token });
      assert.deepEqual(zero.body.tree, recursive.body.tree);
    } finally {
      theirs.done();
    }
  });

  test('a subtree listing has paths relative to that tree', async () => {
    const repo = await makeRepo(stand.admin, { files: FILES });
    const { tree } = await headOf(stand.api, repo);
    const root = await stand.api('GET', `/repos/${repo.full}/git/trees/${tree}`, { token: repo.token });
    const a = root.body.tree.find((entry) => entry.path === 'a');
    const listing = await stand.api('GET', `/repos/${repo.full}/git/trees/${a.sha}?recursive=1`, { token: repo.token });
    assert.deepEqual(
      listing.body.tree.map((entry) => entry.path),
      ['x.txt', 'y', 'y/z.json'],
    );
  });

  test('base_tree with new, replaced, nested, copied and deleted entries is git', async () => {
    const repo = await makeRepo(stand.admin, { files: FILES });
    const { tree } = await headOf(stand.api, repo);
    const root = await stand.api('GET', `/repos/${repo.full}/git/trees/${tree}?recursive=1`, { token: repo.token });
    const shaOf = (path) => root.body.tree.find((entry) => entry.path === path).sha;
    const created = await stand.api('POST', `/repos/${repo.full}/git/trees`, {
      token: repo.token,
      body: {
        base_tree: tree,
        tree: [
          { path: 'a/new.json', mode: '100644', type: 'blob', content: '{\n  "new": true\n}\n' },
          { path: 'a-b', mode: '100644', type: 'blob', content: 'replaced\n' },
          { path: 'n1/n2/n3.txt', mode: '100644', type: 'blob', content: 'deep new\n' },
          { path: 'copy/of.txt', mode: '100644', type: 'blob', sha: shaOf('a/x.txt') },
          { path: 'a2', mode: '040000', type: 'tree', sha: shaOf('a') },
          // b holds only c/d/e.txt: removing it leaves c, d and b empty, so all three disappear.
          { path: 'b/c/d/e.txt', mode: '100644', type: 'blob', sha: null },
          { path: 'z', mode: '100644', type: 'blob', sha: null },
        ],
      },
    });
    assert.equal(created.status, 201, JSON.stringify(created.body));
    assert.equal(created.headers.location, `https://github-stand-in:${stand.ports.httpsPort}/repos/${repo.full}/git/trees/${created.body.sha}`);
    assert.equal(created.body.truncated, false);
    const expected = { ...FILES };
    delete expected['b/c/d/e.txt'];
    delete expected.z;
    expected['a/new.json'] = '{\n  "new": true\n}\n';
    expected['a-b'] = 'replaced\n';
    expected['n1/n2/n3.txt'] = 'deep new\n';
    expected['copy/of.txt'] = FILES['a/x.txt'];
    expected['a2/x.txt'] = FILES['a/x.txt'];
    expected['a2/y/z.json'] = FILES['a/y/z.json'];
    const theirs = gitTreeOf(expected);
    try {
      assert.equal(created.body.sha, theirs.tree);
      assert.equal(created.body.tree.find((entry) => entry.path === 'b'), undefined);
      assert.deepEqual(
        created.body.tree.map(({ path, mode, type, sha }) => ({ mode, type, sha, path })),
        parseLsTree(theirs.ls(['-z'])),
      );
    } finally {
      theirs.done();
    }
  });

  test('without base_tree the tree holds only the entries given', async () => {
    const repo = await makeRepo(stand.admin);
    const files = { 'one.txt': '1\n', 'two/three.txt': '3\n' };
    const created = await stand.api('POST', `/repos/${repo.full}/git/trees`, {
      token: repo.token,
      body: { tree: Object.entries(files).map(([path, content]) => ({ path, mode: '100644', type: 'blob', content })) },
    });
    assert.equal(created.status, 201);
    const theirs = gitTreeOf(files);
    try {
      assert.equal(created.body.sha, theirs.tree);
    } finally {
      theirs.done();
    }
  });

  test('deleting the only file of the tree leaves the empty tree', async () => {
    const repo = await makeRepo(stand.admin, { files: { 'only/one.txt': '1\n' } });
    const { tree } = await headOf(stand.api, repo);
    const created = await stand.api('POST', `/repos/${repo.full}/git/trees`, {
      token: repo.token,
      body: { base_tree: tree, tree: [{ path: 'only/one.txt', mode: '100644', type: 'blob', sha: null }] },
    });
    assert.equal(created.status, 201);
    const scratch = scratchGit();
    try {
      assert.equal(created.body.sha, git(scratch.dir, ['mktree'], '').trim());
      assert.deepEqual(created.body.tree, []);
    } finally {
      scratch.done();
    }
  });

  test('a commit sha lists its tree', async () => {
    const repo = await makeRepo(stand.admin, { files: FILES });
    const { commit, tree } = await headOf(stand.api, repo);
    const listing = await stand.api('GET', `/repos/${repo.full}/git/trees/${commit}`, { token: repo.token });
    assert.equal(listing.body.sha, tree);
  });

  test('refused tree entries answer 422', async () => {
    const repo = await makeRepo(stand.admin, { files: FILES });
    const { tree } = await headOf(stand.api, repo);
    const refused = [
      { base_tree: tree, tree: [{ path: 'absent.json', mode: '100644', type: 'blob', sha: null }] },
      { base_tree: tree, tree: [{ path: 'no/such/dir.json', mode: '100644', type: 'blob', sha: null }] },
      { base_tree: tree, tree: [{ path: 'z/inside.txt', mode: '100644', type: 'blob', content: 'z is a file\n' }] },
      { base_tree: tree, tree: [{ path: 'x', mode: '100644', type: 'blob', content: 'x', sha: blobId('x') }] },
      { base_tree: tree, tree: [{ path: 'x', mode: '100644', type: 'blob' }] },
      { base_tree: tree, tree: [{ path: 'x', mode: '100600', type: 'blob', content: 'x' }] },
      { base_tree: tree, tree: [{ path: 'x', mode: '040000', type: 'blob', content: 'x' }] },
      { base_tree: tree, tree: [{ path: '../x', mode: '100644', type: 'blob', content: 'x' }] },
      { base_tree: tree, tree: [{ path: 'a//x', mode: '100644', type: 'blob', content: 'x' }] },
      { base_tree: tree, tree: [{ path: '/x', mode: '100644', type: 'blob', content: 'x' }] },
      { base_tree: tree, tree: [{ path: '.git/config', mode: '100644', type: 'blob', content: 'x' }] },
      { base_tree: tree, tree: [{ path: 'x', mode: '100644', type: 'blob', sha: 'f'.repeat(40) }] },
      { base_tree: 'f'.repeat(40), tree: [{ path: 'x', mode: '100644', type: 'blob', content: 'x' }] },
      { base_tree: tree },
    ];
    for (const body of refused) {
      const answer = await stand.api('POST', `/repos/${repo.full}/git/trees`, { token: repo.token, body });
      assert.equal(answer.status, 422, JSON.stringify(body));
      assert.equal(typeof answer.body.message, 'string');
      assert.equal(typeof answer.body.documentation_url, 'string');
    }
  });
});

describe('commits', () => {
  test('a created commit reads back with its tree, parents and message', async () => {
    const repo = await makeRepo(stand.admin, { files: FILES });
    const { commit, tree } = await headOf(stand.api, repo);
    const created = await stand.api('POST', `/repos/${repo.full}/git/commits`, {
      token: repo.token,
      body: { message: 'Configuration from dev\n\nKelta-Push: 1', tree, parents: [commit] },
    });
    assert.equal(created.status, 201);
    assert.match(created.body.sha, /^[0-9a-f]{40}$/);
    assert.deepEqual(created.body.tree.sha, tree);
    assert.deepEqual(created.body.parents.map((parent) => parent.sha), [commit]);
    const read = await stand.api('GET', `/repos/${repo.full}/git/commits/${created.body.sha}`, { token: repo.token });
    assert.equal(read.status, 200);
    assert.equal(read.body.sha, created.body.sha);
    assert.equal(read.body.message, 'Configuration from dev\n\nKelta-Push: 1');
    assert.deepEqual(read.body.parents.map((parent) => parent.sha), [commit]);
  });

  test('an unknown tree or parent answers 422; an unknown commit 404', async () => {
    const repo = await makeRepo(stand.admin);
    const { commit, tree } = await headOf(stand.api, repo);
    const path = `/repos/${repo.full}/git/commits`;
    const badTree = await stand.api('POST', path, { token: repo.token, body: { message: 'm', tree: 'f'.repeat(40), parents: [commit] } });
    assert.equal(badTree.status, 422);
    const blobAsTree = await stand.api('POST', path, { token: repo.token, body: { message: 'm', tree: blobId('# Configuration\n'), parents: [] } });
    assert.equal(blobAsTree.status, 422);
    const badParent = await stand.api('POST', path, { token: repo.token, body: { message: 'm', tree, parents: ['e'.repeat(40)] } });
    assert.equal(badParent.status, 422);
    const treeAsParent = await stand.api('POST', path, { token: repo.token, body: { message: 'm', tree, parents: [tree] } });
    assert.equal(treeAsParent.status, 422);
    const unknown = await stand.api('GET', `${path}/${'d'.repeat(40)}`, { token: repo.token });
    assert.equal(unknown.status, 404);
  });
});
