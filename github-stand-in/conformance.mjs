// Conformance of the GitHub stand-in (spec p3/15 C17): runs every call of spec p3/15 §7, in the
// order the git connector makes them, against a GitHub API (github.com, or the stand-in itself),
// on a scratch branch it creates and deletes, and compares the transcript with
// conformance/expected.json.
//
//   node conformance.mjs --repo <owner/name> --empty <owner/name> [--foreign <owner/name>]
//                        [--api https://api.github.com] [--out <file>]
//   node conformance.mjs --self-test [--out <file>]
//
// --repo     a repository with at least one commit and one file; the token reads and writes it.
// --empty    a repository with no commit, which the token can read (a public one, or one in the
//            token's grant): its git data API answers 409.
// --foreign  a repository the token cannot see; default a name under --repo's owner that does not
//            exist (GitHub answers both with the same 404).
// The token is KN_GITHUB_CONFORMANCE_TOKEN, never an argument: a fine-grained token with Contents
// and Pull requests read and write and Metadata read on --repo. --self-test starts the stand-in in
// this process, with its own repositories and a random token, and runs the same calls against it.
//
// The transcript holds, per call, a stable step name, the status, which of x-ratelimit-remaining,
// x-ratelimit-reset and retry-after are present, the shape of each §7 field (`sha`, `string`,
// `boolean`, `absent`, ...) and boolean checks computed here. Never a body text, an object id, a
// header value or the token. The run deletes its branch and closes its pull request at the end,
// also after a failure. Exit 0 when the transcript equals expected.json, 1 otherwise, 2 on usage.

import { randomBytes } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';
import https from 'node:https';
import { dirname, join, resolve as resolvePath } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

import { CA_FILE, blobId, createStandIn, treeId, validBranch } from './server.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
export const EXPECTED_FILE = join(HERE, 'conformance', 'expected.json');
export const TOKEN_ENV = 'KN_GITHUB_CONFORMANCE_TOKEN';
const RATE_HEADERS = ['x-ratelimit-remaining', 'x-ratelimit-reset', 'retry-after'];
const SHA = /^[0-9a-f]{40}$/;
const REPO = /^[A-Za-z0-9_.-]{1,100}\/[A-Za-z0-9_.-]{1,100}$/;
const MODES = new Map([
  ['100644', 'blob'],
  ['100755', 'blob'],
  ['120000', 'blob'],
  ['040000', 'tree'],
  ['160000', 'commit'],
]);
const CALL_TIMEOUT_MS = 30_000;
const RESPONSE_LIMIT = 16 * 1024 * 1024;
const TREE_FIELDS = ['sha', 'truncated', 'tree', 'tree[].path', 'tree[].mode', 'tree[].type', 'tree[].sha'];
const REF_FIELDS = ['ref', 'object.sha', 'object.type'];
const COMMIT_FIELDS = ['sha', 'tree.sha', 'parents', 'parents[].sha', 'message'];
const PULL_FIELDS = ['number', 'state', 'head.ref', 'base.ref', 'title'];

// ---------------------------------------------------------------------------------------------
// Shapes: what a field holds, never its value.
// ---------------------------------------------------------------------------------------------

function shape(value) {
  if (value === undefined) return 'absent';
  if (value === null) return 'null';
  if (typeof value === 'boolean') return 'boolean';
  if (typeof value === 'number') return Number.isInteger(value) && value > 0 ? 'positive-integer' : 'number';
  if (typeof value === 'string') return SHA.test(value) ? 'sha' : 'string';
  return Array.isArray(value) ? 'array' : 'object';
}

/** The values at `path` (`a.b`, `tree[].sha`, `[].number`); `[]` fans out over an array. */
function valuesAt(root, path) {
  let values = [root];
  for (const part of path.split('.')) {
    const fan = part.endsWith('[]');
    const key = fan ? part.slice(0, -2) : part;
    values = values.flatMap((value) => {
      const next = key === '' ? value : value !== null && typeof value === 'object' ? value[key] : undefined;
      if (!fan) return [next];
      return Array.isArray(next) ? next : [undefined];
    });
  }
  return values;
}

/** The shape of `path` in `body`: one shape, `none` for an empty array, `mixed` otherwise. */
function shapeAt(body, path) {
  const shapes = [...new Set(valuesAt(body, path).map(shape))];
  if (shapes.length === 0) return 'none';
  return shapes.length === 1 ? shapes[0] : 'mixed';
}

// ---------------------------------------------------------------------------------------------
// The client.
// ---------------------------------------------------------------------------------------------

/** A JSON client for `api`, with the connector's headers (spec p3/15 C13). */
function client({ api, token, ca, resolve }) {
  const base = api.replace(/\/+$/, '');
  return (method, path, body) =>
    new Promise((done, fail) => {
      const url = new URL(`${base}${path}`);
      const text = body === undefined ? undefined : JSON.stringify(body);
      const headers = {
        accept: 'application/vnd.github+json',
        authorization: `Bearer ${token}`,
        'user-agent': 'kelta-next-github-conformance',
        'x-github-api-version': '2022-11-28',
      };
      if (text !== undefined) {
        headers['content-type'] = 'application/json';
        headers['content-length'] = Buffer.byteLength(text);
      }
      const options = { method, headers, timeout: CALL_TIMEOUT_MS };
      if (ca !== undefined) options.ca = ca;
      if (resolve !== undefined && url.hostname === resolve.host) {
        options.lookup = (_host, opts, callback) =>
          opts?.all ? callback(null, [{ address: resolve.address, family: 4 }]) : callback(null, resolve.address, 4);
      }
      const req = https.request(url, options, (res) => {
        const chunks = [];
        let size = 0;
        res.on('data', (chunk) => {
          size += chunk.length;
          if (size > RESPONSE_LIMIT) req.destroy(new Error('answer over the response cap'));
          else chunks.push(chunk);
        });
        res.on('end', () => {
          let json = null;
          const raw = Buffer.concat(chunks).toString('utf8');
          if (raw.trim() !== '') {
            try {
              json = JSON.parse(raw);
            } catch {
              json = null;
            }
          }
          done({ status: res.statusCode, headers: res.headers, json });
        });
        res.on('error', fail);
      });
      req.on('timeout', () => req.destroy(new Error('call timed out')));
      req.on('error', fail);
      req.end(text);
    });
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// ---------------------------------------------------------------------------------------------
// The run.
// ---------------------------------------------------------------------------------------------

/** The scratch files, below `kn-conformance/<run>/`: names that exercise git's tree order. */
const SCRATCH = {
  'a.json': '{\n  "kn": "a"\n}\n',
  'c-d.json': '{\n  "kn": "c-d"\n}\n',
  'c.json': '{\n  "kn": "c"\n}\n',
  'c/e.json': '{\n  "kn": "e"\n}\n',
  'nested/b.json': '{\n  "kn": "b"\n}\n',
};
const DELETED = 'nested/b.json';

/** Git's id of the tree holding `files` (`{relative path: text}`), computed here. */
function localTreeId(files) {
  const node = new Map();
  for (const [path, text] of Object.entries(files)) {
    const [head, ...rest] = path.split('/');
    if (rest.length === 0) node.set(head, { mode: '100644', sha: blobId(text) });
    else {
      const sub = node.get(head)?.files ?? {};
      sub[rest.join('/')] = text;
      node.set(head, { files: sub });
    }
  }
  return treeId(
    [...node].map(([name, entry]) =>
      entry.files === undefined
        ? { name, mode: entry.mode, sha: entry.sha }
        : { name, mode: '40000', sha: localTreeId(entry.files) },
    ),
  );
}

/**
 * Runs the conformance calls; resolves the transcript `{version, steps, error?}`. Never throws:
 * a failure ends the calls, records `error` (the step and a cause of this script's own) and
 * still cleans up.
 */
export async function run({ api, repo, empty, foreign, token, ca, resolve }) {
  const call = client({ api, token, ca, resolve });
  const runId = randomBytes(6).toString('hex');
  const [owner, repoName] = repo.split('/');
  const foreignRepo = foreign ?? `${owner}/${repoName}-kn-absent-${runId}`;
  const R = `/repos/${repo}`;
  const scratchDir = `kn-conformance/${runId}`;
  const branch = `kn-conformance/${runId}`;
  const encodedBranch = encodeURIComponent(branch);
  const steps = [];
  const made = { ref: false, pull: null, pullOpen: false };
  let current = 'start';

  const record = (step, answer, { fields = [], checks = {} } = {}) => {
    const entry = { step, status: answer.status, headers: {} };
    for (const name of RATE_HEADERS) entry.headers[name] = answer.headers[name] !== undefined;
    if (fields.length > 0) {
      entry.fields = {};
      for (const field of fields) entry.fields[field] = shapeAt(answer.json, field);
    }
    if (Object.keys(checks).length > 0) entry.checks = checks;
    steps.push(entry);
    return answer.json;
  };

  /** Repeats a read until `ready` holds (an eventually consistent list), at most five times. */
  const settle = async (name, method, path, ready) => {
    current = name;
    let answer;
    for (let attempt = 0; attempt < 5; attempt += 1) {
      answer = await call(method, path);
      if (answer.status === 200 && ready(answer.json)) break;
      await sleep(2000);
    }
    return answer;
  };

  const need = (value, what) => {
    if (typeof value !== 'string' || !SHA.test(value)) throw new Error(`${what} is not an object id`);
    return value;
  };

  const listedChecks = (json) => {
    const tree = Array.isArray(json?.tree) ? json.tree : [];
    return {
      modesKnown: tree.every((entry) => MODES.has(entry?.mode)),
      typesFollowModes: tree.every((entry) => MODES.get(entry?.mode) === entry?.type),
      pathsRelative: tree.every(
        (entry) => typeof entry?.path === 'string' && !entry.path.startsWith('/') && !entry.path.startsWith('./'),
      ),
    };
  };

  const pathsOf = (json) => new Map((Array.isArray(json?.tree) ? json.tree : []).map((entry) => [entry.path, entry]));

  let error;
  try {
    // The repository (C5): default branch, visibility, the token's push permission.
    current = 'repository.read';
    let answer = await call('GET', R);
    const repository = record('repository.read', answer, {
      fields: ['default_branch', 'visibility', 'private', 'full_name', 'permissions.push'],
      checks: {
        defaultBranchIsBranch: validBranch(answer.json?.default_branch),
        visibilityKnown: ['public', 'private', 'internal'].includes(answer.json?.visibility),
        privateFollowsVisibility: answer.json?.private === (answer.json?.visibility !== 'public'),
        pushPermission: answer.json?.permissions?.push === true,
      },
    });
    const base = repository?.default_branch;
    if (!validBranch(base)) throw new Error('the repository has no default branch');

    // The base branch, its commit, the root tree and its recursive listing (C5).
    current = 'base.ref.read';
    answer = await call('GET', `${R}/git/ref/heads/${encodeURIComponent(base)}`);
    const baseRef = record('base.ref.read', answer, {
      fields: REF_FIELDS,
      checks: { refNamesBranch: answer.json?.ref === `refs/heads/${base}` },
    });
    const head = need(baseRef?.object?.sha, 'the base head');

    current = 'base.commit.read';
    answer = await call('GET', `${R}/git/commits/${head}`);
    const baseCommit = record('base.commit.read', answer, {
      fields: ['sha', 'tree.sha', 'parents', 'message'],
      checks: { shaMatches: answer.json?.sha === head },
    });
    const baseTree = need(baseCommit?.tree?.sha, 'the base tree');

    current = 'base.tree.read';
    answer = await call('GET', `${R}/git/trees/${baseTree}`);
    record('base.tree.read', answer, {
      fields: TREE_FIELDS,
      checks: {
        ...listedChecks(answer.json),
        treeModeIs040000: (answer.json?.tree ?? []).every((entry) => entry?.type !== 'tree' || entry.mode === '040000'),
        notEmpty: (answer.json?.tree ?? []).length > 0,
      },
    });

    current = 'base.tree.recursive';
    answer = await call('GET', `${R}/git/trees/${baseTree}?recursive=1`);
    const baseListing = record('base.tree.recursive', answer, { fields: TREE_FIELDS, checks: listedChecks(answer.json) });
    const baseEntries = pathsOf(baseListing);

    // A tree with content on the base tree (C6), then a delete with `sha: null`.
    current = 'tree.create';
    answer = await call('POST', `${R}/git/trees`, {
      base_tree: baseTree,
      tree: Object.entries(SCRATCH).map(([path, content]) => ({
        path: `${scratchDir}/${path}`,
        mode: '100644',
        type: 'blob',
        content,
      })),
    });
    const created = record('tree.create', answer, { fields: TREE_FIELDS, checks: listedChecks(answer.json) });
    const firstTree = need(created?.sha, 'the created tree');

    current = 'tree.created.recursive';
    answer = await call('GET', `${R}/git/trees/${firstTree}?recursive=1`);
    let listed = pathsOf(answer.json);
    record('tree.created.recursive', answer, {
      fields: ['truncated'],
      checks: {
        blobIdsAreGits: Object.entries(SCRATCH).every(
          ([path, content]) => listed.get(`${scratchDir}/${path}`)?.sha === blobId(content),
        ),
        treeIdIsGits: listed.get(scratchDir)?.sha === localTreeId(SCRATCH),
        baseEntriesKept: [...baseEntries].every(
          ([path, entry]) => path.startsWith('kn-conformance') || listed.get(path)?.sha === entry?.sha,
        ),
      },
    });

    current = 'tree.create.delete';
    answer = await call('POST', `${R}/git/trees`, {
      base_tree: firstTree,
      tree: [{ path: `${scratchDir}/${DELETED}`, mode: '100644', type: 'blob', sha: null }],
    });
    const deleted = record('tree.create.delete', answer, { fields: ['sha', 'tree', 'truncated'] });
    const tree = need(deleted?.sha, 'the tree after the delete');

    current = 'tree.deleted.recursive';
    answer = await call('GET', `${R}/git/trees/${tree}?recursive=1`);
    listed = pathsOf(answer.json);
    const kept = Object.fromEntries(Object.entries(SCRATCH).filter(([path]) => path !== DELETED));
    record('tree.deleted.recursive', answer, {
      fields: ['truncated'],
      checks: {
        deletedPathAbsent: !listed.has(`${scratchDir}/${DELETED}`),
        emptyTreeRemoved: !listed.has(`${scratchDir}/nested`),
        otherFilesKept: Object.keys(kept).every((path) => listed.has(`${scratchDir}/${path}`)),
        treeIdIsGits: listed.get(scratchDir)?.sha === localTreeId(kept),
      },
    });

    // Commits and the scratch branch (C7): create, create again, fast-forward, a refused move.
    const commit = async (name, parents, n) => {
      current = name;
      const made = await call('POST', `${R}/git/commits`, { message: `kn conformance ${runId} ${n}`, tree, parents });
      const json = record(name, made, {
        fields: COMMIT_FIELDS,
        checks: {
          treeMatches: made.json?.tree?.sha === tree,
          parentsMatch:
            Array.isArray(made.json?.parents) &&
            made.json.parents.length === parents.length &&
            made.json.parents.every((parent, i) => parent?.sha === parents[i]),
        },
      });
      return need(json?.sha, `${name}'s commit`);
    };
    const first = await commit('commit.create', [head], 1);

    current = 'ref.create';
    answer = await call('POST', `${R}/git/refs`, { ref: `refs/heads/${branch}`, sha: first });
    record('ref.create', answer, {
      fields: REF_FIELDS,
      checks: { refNamesBranch: answer.json?.ref === `refs/heads/${branch}`, objectMatches: answer.json?.object?.sha === first },
    });
    if (answer.status === 201) made.ref = true;

    current = 'ref.create.again';
    answer = await call('POST', `${R}/git/refs`, { ref: `refs/heads/${branch}`, sha: first });
    record('ref.create.again', answer);

    const second = await commit('commit.create.child', [first], 2);
    current = 'ref.move.fast-forward';
    answer = await call('PATCH', `${R}/git/refs/heads/${branch}`, { sha: second, force: false });
    record('ref.move.fast-forward', answer, {
      fields: REF_FIELDS,
      checks: { objectMatches: answer.json?.object?.sha === second },
    });

    const diverging = await commit('commit.create.diverging', [head], 3);
    current = 'ref.move.not-fast-forward';
    answer = await call('PATCH', `${R}/git/refs/heads/${branch}`, { sha: diverging, force: false });
    record('ref.move.not-fast-forward', answer);

    // The branch as one segment, its `/` as %2F (C12), for a read and a move.
    current = 'ref.read.encoded';
    answer = await call('GET', `${R}/git/ref/heads/${encodedBranch}`);
    record('ref.read.encoded', answer, {
      fields: REF_FIELDS,
      checks: { objectMatches: answer.json?.object?.sha === second },
    });

    const third = await commit('commit.create.grandchild', [second], 4);
    current = 'ref.move.encoded';
    answer = await call('PATCH', `${R}/git/refs/heads/${encodedBranch}`, { sha: third, force: false });
    record('ref.move.encoded', answer, {
      fields: REF_FIELDS,
      checks: { objectMatches: answer.json?.object?.sha === third },
    });

    current = 'ref.read.literal';
    answer = await call('GET', `${R}/git/ref/heads/${branch}`);
    record('ref.read.literal', answer, {
      fields: REF_FIELDS,
      checks: { objectMatches: answer.json?.object?.sha === third },
    });

    // The pull request (C7): lookup, create, create again, lookup, close.
    const lookup = `${R}/pulls?${new URLSearchParams({ head: `${owner}:${branch}`, base, state: 'open' })}`;
    current = 'pulls.lookup.empty';
    answer = await call('GET', lookup);
    record('pulls.lookup.empty', answer, { checks: { items: Array.isArray(answer.json) ? answer.json.length : -1 } });

    await sleep(1000);
    const pullBody = { title: `Kelta Next conformance ${runId}`, base, body: 'Opened and closed by github-stand-in/conformance.mjs.' };
    current = 'pulls.create';
    answer = await call('POST', `${R}/pulls`, { ...pullBody, head: branch });
    const pull = record('pulls.create', answer, {
      fields: ['number', 'html_url', 'state', 'head.ref', 'base.ref'],
      checks: {
        headMatches: answer.json?.head?.ref === branch,
        baseMatches: answer.json?.base?.ref === base,
        isOpen: answer.json?.state === 'open',
      },
    });
    if (answer.status === 201 && Number.isInteger(pull?.number)) {
      made.pull = pull.number;
      made.pullOpen = true;
    }

    current = 'pulls.create.again';
    answer = await call('POST', `${R}/pulls`, { ...pullBody, head: `${owner}:${branch}` });
    record('pulls.create.again', answer);

    answer = await settle('pulls.lookup.one', 'GET', lookup, (json) => Array.isArray(json) && json.length === 1);
    record('pulls.lookup.one', answer, {
      fields: PULL_FIELDS.map((field) => `[].${field}`),
      checks: {
        items: Array.isArray(answer.json) ? answer.json.length : -1,
        numberMatches: Array.isArray(answer.json) && answer.json[0]?.number === made.pull,
      },
    });

    current = 'pull.close';
    if (made.pull === null) throw new Error('no pull request to close');
    answer = await call('PATCH', `${R}/pulls/${made.pull}`, { state: 'closed' });
    record('pull.close', answer, { fields: ['number', 'state'], checks: { isClosed: answer.json?.state === 'closed' } });
    if (answer.status === 200) made.pullOpen = false;

    answer = await settle('pulls.lookup.closed', 'GET', lookup, (json) => Array.isArray(json) && json.length === 0);
    record('pulls.lookup.closed', answer, { checks: { items: Array.isArray(answer.json) ? answer.json.length : -1 } });

    // A delete of a path the base tree lacks.
    current = 'tree.delete.absent';
    answer = await call('POST', `${R}/git/trees`, {
      base_tree: baseTree,
      tree: [{ path: `${scratchDir}/absent.json`, mode: '100644', type: 'blob', sha: null }],
    });
    record('tree.delete.absent', answer);

    // The empty repository: its git data API answers 409 (C5, C11).
    current = 'empty.repository.read';
    answer = await call('GET', `/repos/${empty}`);
    const emptyRepository = record('empty.repository.read', answer, { fields: ['default_branch'] });
    const emptyBase = validBranch(emptyRepository?.default_branch) ? emptyRepository.default_branch : 'main';
    current = 'empty.ref.read';
    answer = await call('GET', `/repos/${empty}/git/ref/heads/${encodeURIComponent(emptyBase)}`);
    record('empty.ref.read', answer);

    // A repository the token cannot see.
    current = 'foreign.repository.read';
    answer = await call('GET', `/repos/${foreignRepo}`);
    record('foreign.repository.read', answer);
  } catch (cause) {
    error = `${current}: ${cause instanceof Error ? cause.message : 'failed'}`;
  }

  // Cleanup, also after a failure: close the pull request, delete the branch.
  if (made.pull !== null && made.pullOpen) {
    try {
      record('cleanup.pull.close', await call('PATCH', `${R}/pulls/${made.pull}`, { state: 'closed' }));
    } catch (cause) {
      error ??= `cleanup.pull.close: ${cause instanceof Error ? cause.message : 'failed'}`;
    }
  }
  if (made.ref) {
    try {
      record('cleanup.ref.delete', await call('DELETE', `${R}/git/refs/heads/${branch}`));
    } catch (cause) {
      error ??= `cleanup.ref.delete: ${cause instanceof Error ? cause.message : 'failed'}`;
    }
  }
  return error === undefined ? { version: 1, steps } : { version: 1, steps, error };
}

// ---------------------------------------------------------------------------------------------
// Comparison and the command line.
// ---------------------------------------------------------------------------------------------

/** The differences between two transcripts, as lines with step names and shapes, no values. */
export function differences(expected, actual) {
  const lines = [];
  if (actual.error !== undefined) lines.push(`the run stopped at ${actual.error}`);
  const names = (transcript) => transcript.steps.map((entry) => entry.step);
  const want = names(expected);
  const got = names(actual);
  if (JSON.stringify(want) !== JSON.stringify(got)) {
    lines.push(`steps differ: expected [${want.join(', ')}], got [${got.join(', ')}]`);
  }
  const byName = new Map(actual.steps.map((entry) => [entry.step, entry]));
  for (const wanted of expected.steps) {
    const found = byName.get(wanted.step);
    if (found === undefined) continue;
    if (found.status !== wanted.status) lines.push(`${wanted.step}: status expected ${wanted.status}, got ${found.status}`);
    for (const part of ['headers', 'fields', 'checks']) {
      const a = wanted[part] ?? {};
      const b = found[part] ?? {};
      for (const key of new Set([...Object.keys(a), ...Object.keys(b)])) {
        if (JSON.stringify(a[key]) !== JSON.stringify(b[key])) {
          lines.push(`${wanted.step}: ${part} ${key} expected ${JSON.stringify(a[key] ?? 'unset')}, got ${JSON.stringify(b[key] ?? 'unset')}`);
        }
      }
    }
  }
  if (lines.length === 0 && JSON.stringify(expected) !== JSON.stringify(actual)) lines.push('the transcripts differ');
  return lines;
}

/** Starts a stand-in with its own repositories and token, runs the calls against it, stops it. */
export async function selfTest() {
  const standIn = createStandIn();
  const ports = await standIn.listen({ httpsPort: 0, adminPort: 0, host: '127.0.0.1' });
  try {
    const token = `self-test-${randomBytes(12).toString('hex')}`;
    const admin = async (body) => {
      const res = await fetch(`http://127.0.0.1:${ports.adminPort}/_admin/repos`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
      });
      if (res.status !== 201) throw new Error(`the stand-in refused a repository: ${res.status}`);
    };
    const files = { 'README.md': '# Scratch\n', 'docs/guide.md': 'A guide.\n' };
    await admin({ owner: 'kn-conformance', name: 'config', files, tokens: [{ token, push: true }] });
    await admin({ owner: 'kn-conformance', name: 'empty', files: {}, tokens: [{ token, push: true }] });
    await admin({ owner: 'kn-conformance', name: 'foreign', files, tokens: [{ token: `${token}-other`, push: true }] });
    return await run({
      api: `https://github-stand-in:${ports.httpsPort}`,
      repo: 'kn-conformance/config',
      empty: 'kn-conformance/empty',
      foreign: 'kn-conformance/foreign',
      token,
      ca: readFileSync(CA_FILE),
      resolve: { host: 'github-stand-in', address: '127.0.0.1' },
    });
  } finally {
    await standIn.close();
  }
}

function usage(message) {
  console.error(`conformance: ${message}`);
  console.error(
    'usage: conformance.mjs --repo <owner/name> --empty <owner/name> [--foreign <owner/name>] [--api <base>] [--out <file>]\n' +
      '       conformance.mjs --self-test [--out <file>]\n' +
      `The token is ${TOKEN_ENV}.`,
  );
  process.exit(2);
}

function parseArgs(argv) {
  const args = { api: 'https://api.github.com', out: 'github-conformance.json', expected: EXPECTED_FILE };
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i];
    if (flag === '--self-test') {
      args.selfTest = true;
      continue;
    }
    const names = { '--api': 'api', '--repo': 'repo', '--empty': 'empty', '--foreign': 'foreign', '--out': 'out', '--expected': 'expected' };
    if (!(flag in names)) usage(`unknown argument ${flag}`);
    const value = argv[i + 1];
    if (value === undefined || value.startsWith('--')) usage(`${flag} needs a value`);
    args[names[flag]] = value;
    i += 1;
  }
  return args;
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  let transcript;
  if (args.selfTest) {
    transcript = await selfTest();
  } else {
    for (const name of ['repo', 'empty']) if (args[name] === undefined) usage(`--${name} is required`);
    for (const name of ['repo', 'empty', 'foreign']) {
      if (args[name] !== undefined && !REPO.test(args[name])) usage(`--${name} must be owner/name`);
    }
    if (new Set([args.repo, args.empty, args.foreign].filter(Boolean)).size !== [args.repo, args.empty, args.foreign].filter(Boolean).length) {
      usage('--repo, --empty and --foreign must be different repositories');
    }
    let api;
    try {
      api = new URL(args.api);
    } catch {
      usage('--api must be a URL');
    }
    if (api.protocol !== 'https:' || api.search !== '' || api.hash !== '' || api.username !== '') {
      usage('--api must be an https URL with no query, fragment or user');
    }
    const token = process.env[TOKEN_ENV];
    if (token === undefined || token.trim() === '') usage(`${TOKEN_ENV} is not set`);
    transcript = await run({ api: args.api, repo: args.repo, empty: args.empty, foreign: args.foreign, token: token.trim() });
  }
  const out = resolvePath(args.out);
  writeFileSync(out, `${JSON.stringify(transcript, null, 2)}\n`);
  const expected = JSON.parse(readFileSync(args.expected, 'utf8'));
  const lines = differences(expected, transcript);
  if (lines.length > 0) {
    console.error(`conformance: the transcript differs from ${args.expected} (written to ${out}):`);
    for (const line of lines) console.error(`  ${line}`);
    process.exit(1);
  }
  console.log(`conformance: ${transcript.steps.length} calls match ${args.expected} (transcript in ${out})`);
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((error) => {
    console.error(`conformance: ${error instanceof Error ? error.message : 'failed'}`);
    process.exit(1);
  });
}
