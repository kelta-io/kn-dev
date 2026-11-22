// The GitHub stand-in (spec p3/15 C17, Annex A): the subset of GitHub's REST API the git connector
// calls (spec p3/15 §7), over HTTPS for the host `github-stand-in`, plus a test-only admin API over
// plain HTTP. One file, no runtime dependency (only `node:` built-ins), everything in memory.
// The same HTTPS listener also serves the echo API (spec p6/10 C20) for the hosts `api.stand-in.test`
// and `api-private.stand-in.test`, chosen by the request's Host (or, without one, its TLS server name).
//
//   HTTPS_PORT  the API listener (default 443), TLS with certs/github-stand-in*.test-only.pem
//   ADMIN_PORT  the admin listener (default 8080), plain HTTP; never routed by the edge
//
// Git objects are real: a blob's id is git's (SHA-1 over `blob <length>\0<bytes>`) and a tree's id
// is git's for the same entries, so the connector's blob-id comparison (spec p3/15 C5) is real.
// Nothing that holds a token is ever logged, and the GitHub API never answers one. The echo API
// answers and records the request's headers as sent, by design: its callers check what a test
// credential put on the wire.

import { createHash, randomBytes } from 'node:crypto';
import { readFileSync } from 'node:fs';
import http from 'node:http';
import https from 'node:https';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const HERE = dirname(fileURLToPath(import.meta.url));
export const CERT_FILE = join(HERE, 'certs', 'github-stand-in.test-only.pem');
export const KEY_FILE = join(HERE, 'certs', 'github-stand-in-key.test-only.pem');
export const CA_FILE = join(HERE, 'certs', 'ca.test-only.pem');

/** Request bodies above this answer 413. */
export const BODY_LIMIT = 64 * 1024 * 1024;
/** A recursive tree listing longer than this is cut and answers `truncated: true`, as GitHub's. */
const LISTING_LIMIT = 100_000;
const RATE_LIMIT = 5000;
const DOCS = 'https://docs.github.com/rest';
const RATE_DOCS = 'https://docs.github.com/rest/using-the-rest-api/rate-limits-for-the-rest-api';
const SHA = /^[0-9a-f]{40}$/;
const SEGMENT = /^[A-Za-z0-9_.-]{1,100}$/;
const MODE_TREE = '40000';
const MODES = new Map([
  ['100644', 'blob'],
  ['100755', 'blob'],
  ['120000', 'blob'],
  ['040000', 'tree'],
  ['40000', 'tree'],
  ['160000', 'commit'],
]);
/** The echo API's host names (spec p6/10 C20); every other name is the GitHub API. */
export const ECHO_HOSTS = new Set(['api.stand-in.test', 'api-private.stand-in.test']);
/** Echo request bodies above this answer 413. */
const ECHO_BODY_LIMIT = 4 * 1024 * 1024;
/** The most `size` and `delayMs` may ask for. */
const ECHO_SIZE_LIMIT = 16 * 1024 * 1024;
const ECHO_DELAY_LIMIT = 60_000;
/** The recorded echo requests, oldest dropped first: at most this many, and this many body bytes. */
const ECHO_RECORD_LIMIT = 10_000;
const ECHO_RECORD_BYTES = 64 * 1024 * 1024;
/** The tags whose `failTimes` count is kept, oldest dropped first. */
const ECHO_COUNTER_LIMIT = 10_000;
const API_AUTHOR = { name: 'Stand-in token owner', email: 'token-owner@example.com' };
const OTHER_AUTHOR = { name: 'Someone Else', email: 'someone-else@example.com' };

// ---------------------------------------------------------------------------------------------
// Git objects.
// ---------------------------------------------------------------------------------------------

function hashObject(type, body) {
  return createHash('sha1').update(`${type} ${body.length}\0`).update(body).digest('hex');
}

/** Git's id of a blob holding `bytes` (a Buffer or a string, as UTF-8). */
export function blobId(bytes) {
  return hashObject('blob', Buffer.isBuffer(bytes) ? bytes : Buffer.from(bytes, 'utf8'));
}

/** Git's raw mode: `40000` for a tree, the mode as given otherwise. */
function rawMode(mode) {
  return mode === '040000' ? MODE_TREE : mode;
}

/**
 * Git's tree encoding: `<mode> <name>\0<20-byte id>` per entry, sorted the way git sorts (a
 * tree's name compared as if it ended in `/`).
 */
export function treeBody(entries) {
  const key = (entry) => Buffer.from(entry.mode === MODE_TREE ? `${entry.name}/` : entry.name, 'utf8');
  const sorted = [...entries].sort((a, b) => Buffer.compare(key(a), key(b)));
  return {
    sorted,
    body: Buffer.concat(
      sorted.flatMap((entry) => [Buffer.from(`${entry.mode} ${entry.name}\0`, 'utf8'), Buffer.from(entry.sha, 'hex')]),
    ),
  };
}

/** Git's id of a tree with `entries` (`{name, mode, sha}`, raw modes). */
export function treeId(entries) {
  return hashObject('tree', treeBody(entries).body);
}

class Unprocessable extends Error {}

class TooLarge extends Error {}

function iso(seconds) {
  return new Date(seconds * 1000).toISOString().replace(/\.\d{3}Z$/, 'Z');
}

/** Git's rules for a branch name (`git check-ref-format --branch`), stricter where cheap. */
export function validBranch(name) {
  if (typeof name !== 'string' || name === '' || name.length > 255) return false;
  if (name.endsWith('/') || name.endsWith('.') || name.includes('..') || name.includes('@{') || name === '@') {
    return false;
  }
  // Control characters, space, DEL and the characters git refuses in a ref.
  if (/[\x00-\x20\x7f~^:?*[\\]/.test(name)) return false;
  return name.split('/').every((part) => part !== '' && !part.startsWith('.') && !part.endsWith('.lock'));
}

/** A tree path: relative, `/`-separated, no empty, `.`, `..` or `.git` part. */
function validPath(path) {
  if (typeof path !== 'string' || path === '' || path.includes('\0')) return false;
  return path
    .split('/')
    .every((part) => part !== '' && part !== '.' && part !== '..' && part.toLowerCase() !== '.git');
}

class Repository {
  constructor({ owner, name, defaultBranch, visibility }) {
    this.owner = owner;
    this.name = name;
    this.defaultBranch = defaultBranch;
    this.visibility = visibility;
    this.objects = new Map();
    this.refs = new Map();
    this.pulls = [];
    this.tokens = new Map();
    this.knobs = { latencyMs: 0, truncateTrees: false, redirect: false, rateLimited: null };
    this.id = 1000 + Math.floor(Math.random() * 1_000_000);
    this.created = Math.floor(Date.now() / 1000);
  }

  get fullName() {
    return `${this.owner}/${this.name}`;
  }

  /** No commit and no ref: GitHub's git data API answers 409. */
  get empty() {
    return this.refs.size === 0;
  }

  putBlob(bytes) {
    const sha = blobId(bytes);
    if (!this.objects.has(sha)) this.objects.set(sha, { type: 'blob', data: bytes });
    return sha;
  }

  putTree(entries) {
    const { sorted, body } = treeBody(entries);
    const sha = hashObject('tree', body);
    if (!this.objects.has(sha)) this.objects.set(sha, { type: 'tree', entries: sorted });
    return sha;
  }

  putCommit({ tree, parents, message, who }) {
    const when = Math.floor(Date.now() / 1000);
    const person = `${who.name} <${who.email}> ${when} +0000`;
    const text = [
      `tree ${tree}`,
      ...parents.map((parent) => `parent ${parent}`),
      `author ${person}`,
      `committer ${person}`,
      '',
      message,
    ].join('\n');
    const sha = hashObject('commit', Buffer.from(text, 'utf8'));
    if (!this.objects.has(sha)) {
      this.objects.set(sha, { type: 'commit', tree, parents: [...parents], message, who, when });
    }
    return sha;
  }

  object(sha, type) {
    const found = typeof sha === 'string' ? this.objects.get(sha) : undefined;
    return found !== undefined && (type === undefined || found.type === type) ? found : undefined;
  }

  /** Every entry below `treeSha`, pre-order, with paths relative to it. */
  *walk(treeSha, prefix = '') {
    const tree = this.object(treeSha, 'tree');
    if (tree === undefined) return;
    for (const entry of tree.entries) {
      const path = `${prefix}${entry.name}`;
      yield { path, entry };
      if (entry.mode === MODE_TREE) yield* this.walk(entry.sha, `${path}/`);
    }
  }

  /** The text of every blob below `treeSha`. */
  filesOf(treeSha) {
    const files = {};
    for (const { path, entry } of this.walk(treeSha)) {
      const blob = this.object(entry.sha, 'blob');
      if (entry.mode !== MODE_TREE && blob !== undefined) files[path] = blob.data.toString('utf8');
    }
    return files;
  }

  /** True when `ancestor` is `descendant` or one of its ancestors. */
  isAncestor(ancestor, descendant) {
    const seen = new Set();
    const queue = [descendant];
    while (queue.length > 0) {
      const sha = queue.shift();
      if (sha === ancestor) return true;
      if (seen.has(sha)) continue;
      seen.add(sha);
      const commit = this.object(sha, 'commit');
      if (commit !== undefined) queue.push(...commit.parents);
    }
    return false;
  }

  /**
   * A new tree: `baseSha`'s (or an empty one) with `changes` applied in order. A change is
   * `{path, mode, sha}` (set an entry), `{path, mode, content}` (set a blob) or `{path, remove}`.
   * Intermediate trees are created or rewritten; a tree that becomes empty disappears.
   */
  editTree(baseSha, changes) {
    const load = (sha) => {
      const entries = new Map();
      for (const entry of this.object(sha, 'tree')?.entries ?? []) {
        entries.set(entry.name, { mode: entry.mode, sha: entry.sha });
      }
      return { entries };
    };
    const root = load(baseSha);
    for (const change of changes) {
      const parts = change.path.split('/');
      let dir = root;
      for (const part of parts.slice(0, -1)) {
        let entry = dir.entries.get(part);
        if (entry === undefined) {
          if (change.remove) throw new Unprocessable(`tree.path ${change.path} does not exist`);
          entry = { mode: MODE_TREE, sha: null, dir: { entries: new Map() } };
          dir.entries.set(part, entry);
        } else if (entry.mode !== MODE_TREE) {
          throw new Unprocessable(`tree.path ${change.path} goes through a file`);
        }
        entry.dir ??= load(entry.sha);
        dir = entry.dir;
      }
      const leaf = parts[parts.length - 1];
      if (change.remove) {
        if (!dir.entries.has(leaf)) throw new Unprocessable(`tree.path ${change.path} does not exist`);
        dir.entries.delete(leaf);
      } else if (change.content !== undefined) {
        dir.entries.set(leaf, { mode: change.mode, sha: this.putBlob(Buffer.from(change.content, 'utf8')) });
      } else {
        dir.entries.set(leaf, { mode: change.mode, sha: change.sha });
      }
    }
    const write = (dir, isRoot) => {
      const entries = [];
      for (const [name, entry] of dir.entries) {
        if (entry.dir !== undefined) {
          const sha = write(entry.dir, false);
          if (sha !== null) entries.push({ name, mode: MODE_TREE, sha });
        } else {
          entries.push({ name, mode: entry.mode, sha: entry.sha });
        }
      }
      return entries.length === 0 && !isRoot ? null : this.putTree(entries);
    };
    return write(root, true);
  }

  /** The head the pull request shows: the branch's while open, the last one once closed. */
  headOf(pull) {
    return pull.state === 'open' && this.refs.has(pull.head) ? this.refs.get(pull.head) : pull.headCommit;
  }

  closePull(pull) {
    pull.headCommit = this.headOf(pull);
    pull.state = 'closed';
    pull.closedAt = Math.floor(Date.now() / 1000);
  }
}

// ---------------------------------------------------------------------------------------------
// HTTP plumbing.
// ---------------------------------------------------------------------------------------------

function readBody(req, limit) {
  const declared = Number(req.headers['content-length'] ?? 0);
  if (declared > limit) return Promise.reject(new TooLarge());
  return new Promise((resolve, reject) => {
    const chunks = [];
    let size = 0;
    req.on('data', (chunk) => {
      size += chunk.length;
      if (size > limit) chunks.length = 0;
      else chunks.push(chunk);
    });
    req.on('end', () => (size > limit ? reject(new TooLarge()) : resolve(Buffer.concat(chunks))));
    req.on('error', reject);
  });
}

function parseJson(bytes) {
  if (bytes.length === 0) return {};
  const value = JSON.parse(bytes.toString('utf8'));
  if (value === null || typeof value !== 'object' || Array.isArray(value)) throw new SyntaxError('not an object');
  return value;
}

function send(res, status, body, headers = {}) {
  const text = body === undefined ? '' : `${JSON.stringify(body)}\n`;
  const all = { ...headers };
  if (body !== undefined) {
    all['content-type'] = 'application/json; charset=utf-8';
    all['content-length'] = Buffer.byteLength(text);
  }
  res.writeHead(status, all);
  res.end(text);
}

function splitUrl(raw) {
  const at = raw.indexOf('?');
  return {
    pathname: at < 0 ? raw : raw.slice(0, at),
    query: new URLSearchParams(at < 0 ? '' : raw.slice(at + 1)),
  };
}

function decodeSegment(raw) {
  try {
    return decodeURIComponent(raw);
  } catch {
    return null;
  }
}

/** The branch a ref path names: the rest of the path, `/` literal or as `%2F`. */
function branchFrom(segments) {
  if (segments.length === 0) return null;
  const name = decodeSegment(segments.join('/'));
  return name !== null && validBranch(name) ? name : null;
}

function validName(value) {
  return typeof value === 'string' && SEGMENT.test(value) && value !== '.' && value !== '..';
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// ---------------------------------------------------------------------------------------------
// The stand-in.
// ---------------------------------------------------------------------------------------------

/**
 * A stand-in with its two servers, not yet listening. `cert` and `key` are the leaf's PEM texts
 * (default: the committed ones); `bodyLimit` bounds request bodies.
 */
export function createStandIn({ cert, key, bodyLimit = BODY_LIMIT } = {}) {
  const repos = new Map();
  const requests = new Map();
  const usage = new Map();
  let windowStart = Math.floor(Date.now() / 1000);

  const tokenRepos = (token) => {
    const found = [];
    for (const repo of repos.values()) if (repo.tokens.has(token)) found.push(repo);
    return found;
  };

  const rateHeaders = (token) => {
    const now = Math.floor(Date.now() / 1000);
    if (now >= windowStart + 3600) {
      windowStart = now;
      usage.clear();
    }
    const id = token ?? '';
    const used = (usage.get(id) ?? 0) + 1;
    usage.set(id, used);
    const limit = token === null ? 60 : RATE_LIMIT;
    return {
      'x-ratelimit-limit': String(limit),
      'x-ratelimit-remaining': String(Math.max(1, limit - used)),
      'x-ratelimit-reset': String(windowStart + 3600),
      'x-ratelimit-used': String(used),
      'x-ratelimit-resource': 'core',
      'x-github-api-version-selected': '2022-11-28',
      'x-github-request-id': randomBytes(8).toString('hex').toUpperCase(),
    };
  };

  const log = (fullName, entry) => {
    if (!requests.has(fullName)) requests.set(fullName, []);
    requests.get(fullName).push(entry);
  };

  // -------------------------------------------------------------------------------------------
  // The API (spec p3/15 §7), relative to /repos/<owner>/<name>.
  // -------------------------------------------------------------------------------------------

  /** The route a request names, before any state is read: `{name, branch?, sha?, number?}`. */
  const routeOf = (method, rest) => {
    if (rest.length === 0) return method === 'GET' ? { name: 'repository' } : null;
    const [first, second, third, ...more] = rest;
    if (first === 'git') {
      if (second === 'ref' && third === 'heads' && method === 'GET') return { name: 'ref.read', branch: branchFrom(more), git: true };
      if (second === 'refs' && third === undefined && method === 'POST') return { name: 'ref.create', git: true };
      if (second === 'refs' && third === 'heads' && method === 'PATCH') return { name: 'ref.update', branch: branchFrom(more), git: true };
      if (second === 'refs' && third === 'heads' && method === 'DELETE') return { name: 'ref.delete', branch: branchFrom(more), git: true };
      if (second === 'commits' && third === undefined && method === 'POST') return { name: 'commit.create', git: true };
      if (second === 'commits' && third !== undefined && more.length === 0 && method === 'GET') return { name: 'commit.read', sha: third, git: true };
      if (second === 'trees' && third === undefined && method === 'POST') return { name: 'tree.create', git: true };
      if (second === 'trees' && third !== undefined && more.length === 0 && method === 'GET') return { name: 'tree.read', sha: third, git: true };
      return null;
    }
    if (first === 'pulls' && second === undefined && (method === 'GET' || method === 'POST')) {
      return { name: method === 'GET' ? 'pulls.list' : 'pulls.create' };
    }
    if (first === 'pulls' && /^[1-9][0-9]{0,8}$/.test(second ?? '') && third === undefined && (method === 'GET' || method === 'PATCH')) {
      return { name: method === 'GET' ? 'pull.read' : 'pull.update', number: Number(second) };
    }
    return null;
  };

  const urls = (req, repo) => {
    const origin = `https://${req.headers.host ?? 'github-stand-in'}`;
    const api = `${origin}/repos/${repo.fullName}`;
    return { origin, api, web: `${origin}/${repo.fullName}` };
  };

  const refJson = (u, branch, sha) => ({
    ref: `refs/heads/${branch}`,
    node_id: `REF_${Buffer.from(branch).toString('base64url')}`,
    url: `${u.api}/git/refs/heads/${branch}`,
    object: { sha, type: 'commit', url: `${u.api}/git/commits/${sha}` },
  });

  const commitJson = (u, repo, sha) => {
    const commit = repo.object(sha, 'commit');
    const person = { ...commit.who, date: iso(commit.when) };
    return {
      sha,
      node_id: `C_${sha.slice(0, 12)}`,
      url: `${u.api}/git/commits/${sha}`,
      html_url: `${u.web}/commit/${sha}`,
      author: person,
      committer: person,
      tree: { sha: commit.tree, url: `${u.api}/git/trees/${commit.tree}` },
      message: commit.message,
      parents: commit.parents.map((parent) => ({
        sha: parent,
        url: `${u.api}/git/commits/${parent}`,
        html_url: `${u.web}/commit/${parent}`,
      })),
      verification: { verified: false, reason: 'unsigned', signature: null, payload: null, verified_at: null },
    };
  };

  const entryJson = (u, repo, path, entry) => {
    const type = MODES.get(entry.mode) ?? 'blob';
    const listed = { path, mode: entry.mode === MODE_TREE ? '040000' : entry.mode, type, sha: entry.sha };
    if (type === 'blob') listed.size = repo.object(entry.sha, 'blob')?.data.length ?? 0;
    if (type !== 'commit') listed.url = `${u.api}/git/${type}s/${entry.sha}`;
    return listed;
  };

  const treeJson = (u, repo, sha, recursive) => {
    const entries = [];
    let truncated = false;
    if (recursive) {
      for (const { path, entry } of repo.walk(sha)) {
        if (entries.length >= LISTING_LIMIT) {
          truncated = true;
          break;
        }
        entries.push(entryJson(u, repo, path, entry));
      }
    } else {
      for (const entry of repo.object(sha, 'tree').entries) entries.push(entryJson(u, repo, entry.name, entry));
    }
    return { sha, url: `${u.api}/git/trees/${sha}`, tree: entries, truncated };
  };

  const pullJson = (u, repo, pull) => {
    const head = repo.headOf(pull);
    return {
      url: `${u.api}/pulls/${pull.number}`,
      id: pull.id,
      node_id: `PR_${pull.id}`,
      html_url: `${u.web}/pull/${pull.number}`,
      number: pull.number,
      state: pull.state,
      locked: false,
      title: pull.title,
      body: pull.body,
      user: { login: 'token-owner', type: 'User' },
      created_at: iso(pull.createdAt),
      updated_at: iso(pull.closedAt ?? pull.createdAt),
      closed_at: pull.closedAt === null ? null : iso(pull.closedAt),
      merged_at: pull.merged ? iso(pull.closedAt) : null,
      draft: false,
      head: { label: `${repo.owner}:${pull.head}`, ref: pull.head, sha: head, repo: { full_name: repo.fullName } },
      base: {
        label: `${repo.owner}:${pull.base}`,
        ref: pull.base,
        sha: repo.refs.get(pull.base) ?? null,
        repo: { full_name: repo.fullName },
      },
    };
  };

  const validation = (message, errors) => ({
    status: 422,
    body: { message, ...(errors === undefined ? {} : { errors }), documentation_url: DOCS },
  });

  const openPull = (repo, head, base) =>
    repo.pulls.find((pull) => pull.state === 'open' && pull.head === head && pull.base === base);

  /** One route against the state. Returns `{status, body?, headers?}`. */
  const execute = (req, repo, route, body, token) => {
    const u = urls(req, repo);
    switch (route.name) {
      case 'repository': {
        if (repo.knobs.redirect) {
          return {
            status: 301,
            headers: { location: `/repos/${repo.fullName}/_moved` },
            body: { message: 'Moved Permanently', url: `${u.api}/_moved`, documentation_url: DOCS },
          };
        }
        const push = repo.tokens.get(token).push;
        return {
          status: 200,
          body: {
            id: repo.id,
            node_id: `R_${repo.id}`,
            name: repo.name,
            full_name: repo.fullName,
            owner: { login: repo.owner, type: 'Organization' },
            private: repo.visibility !== 'public',
            visibility: repo.visibility,
            html_url: u.web,
            url: u.api,
            default_branch: repo.defaultBranch,
            created_at: iso(repo.created),
            permissions: { admin: false, maintain: false, push, triage: push, pull: true },
          },
        };
      }
      case 'ref.read': {
        const sha = route.branch === null ? undefined : repo.refs.get(route.branch);
        if (sha === undefined) return { status: 404, body: { message: 'Not Found', documentation_url: DOCS } };
        return { status: 200, body: refJson(u, route.branch, sha) };
      }
      case 'commit.read': {
        if (repo.object(route.sha, 'commit') === undefined) {
          return { status: 404, body: { message: 'Not Found', documentation_url: DOCS } };
        }
        return { status: 200, body: commitJson(u, repo, route.sha) };
      }
      case 'tree.read': {
        let sha = route.sha;
        const commit = repo.object(sha, 'commit');
        if (commit !== undefined) sha = commit.tree;
        if (repo.object(sha, 'tree') === undefined) return { status: 404, body: { message: 'Not Found', documentation_url: DOCS } };
        const listing = treeJson(u, repo, sha, route.recursive);
        if (repo.knobs.truncateTrees) listing.truncated = true;
        return { status: 200, body: listing };
      }
      case 'tree.create': {
        if (!Array.isArray(body.tree)) return validation('Invalid request.\n\n"tree" wasn\'t supplied.');
        if (body.base_tree !== undefined && body.base_tree !== null && repo.object(body.base_tree, 'tree') === undefined) {
          return validation('base_tree is not a valid tree');
        }
        const changes = [];
        for (const item of body.tree) {
          if (item === null || typeof item !== 'object') return validation('Invalid tree info');
          const { path, mode, type } = item;
          if (!validPath(path)) return validation(`tree.path ${JSON.stringify(path)} is not a valid path`);
          const kind = MODES.get(mode);
          if (kind === undefined) return validation(`tree.mode ${JSON.stringify(mode)} is not a valid mode`);
          if (type !== kind) return validation(`tree.type ${JSON.stringify(type)} does not match its mode`);
          const hasContent = Object.hasOwn(item, 'content');
          const hasSha = Object.hasOwn(item, 'sha');
          if (hasContent === hasSha) return validation('Use either tree.sha or content to specify the contents of the entry');
          if (hasSha && item.sha === null) {
            changes.push({ path, remove: true });
          } else if (hasContent) {
            if (kind !== 'blob' || typeof item.content !== 'string') return validation('tree.content must be the text of a blob');
            changes.push({ path, mode: rawMode(mode), content: item.content });
          } else {
            if (typeof item.sha !== 'string' || !SHA.test(item.sha)) return validation('tree.sha is not a valid object id');
            if (kind !== 'commit' && repo.object(item.sha, kind) === undefined) {
              return validation(`tree.sha ${item.sha} is not a valid ${kind}`);
            }
            changes.push({ path, mode: rawMode(mode), sha: item.sha });
          }
        }
        let sha;
        try {
          sha = repo.editTree(body.base_tree ?? null, changes);
        } catch (error) {
          if (error instanceof Unprocessable) return validation(error.message);
          throw error;
        }
        const created = treeJson(u, repo, sha, false);
        return { status: 201, headers: { location: created.url }, body: created };
      }
      case 'commit.create': {
        if (typeof body.message !== 'string') return validation('Invalid request.\n\n"message" wasn\'t supplied.');
        if (repo.object(body.tree, 'tree') === undefined) return validation('Tree SHA does not exist');
        const parents = body.parents ?? [];
        if (!Array.isArray(parents) || parents.some((parent) => repo.object(parent, 'commit') === undefined)) {
          return validation('Parent SHA does not exist or is not a commit object');
        }
        const sha = repo.putCommit({ tree: body.tree, parents, message: body.message, who: API_AUTHOR });
        const created = commitJson(u, repo, sha);
        return { status: 201, headers: { location: created.url }, body: created };
      }
      case 'ref.create': {
        const ref = typeof body.ref === 'string' ? body.ref : '';
        const branch = ref.startsWith('refs/heads/') ? ref.slice('refs/heads/'.length) : null;
        if (branch === null || !validBranch(branch)) {
          return validation(`${JSON.stringify(ref)} is not a valid branch ref (refs/heads/<branch>)`);
        }
        if (repo.object(body.sha, 'commit') === undefined) return validation('Object does not exist');
        if (repo.refs.has(branch)) return validation('Reference already exists');
        repo.refs.set(branch, body.sha);
        const created = refJson(u, branch, body.sha);
        return { status: 201, headers: { location: created.url }, body: created };
      }
      case 'ref.update': {
        const current = route.branch === null ? undefined : repo.refs.get(route.branch);
        if (current === undefined) return validation('Reference does not exist');
        if (repo.object(body.sha, 'commit') === undefined) return validation('Object does not exist');
        if (body.force !== true && !repo.isAncestor(current, body.sha)) return validation('Update is not a fast forward');
        repo.refs.set(route.branch, body.sha);
        return { status: 200, body: refJson(u, route.branch, body.sha) };
      }
      case 'ref.delete': {
        if (route.branch === null || !repo.refs.has(route.branch)) return validation('Reference does not exist');
        if (route.branch === repo.defaultBranch) return validation('Reference cannot be deleted: it is the default branch');
        repo.refs.delete(route.branch);
        for (const pull of repo.pulls) if (pull.state === 'open' && pull.head === route.branch) repo.closePull(pull);
        return { status: 204 };
      }
      case 'pulls.list': {
        const state = route.query.get('state') ?? 'open';
        const head = route.query.get('head');
        const base = route.query.get('base');
        let headOwner = null;
        let headBranch = null;
        if (head !== null) {
          const colon = head.indexOf(':');
          headOwner = colon < 0 ? repo.owner : head.slice(0, colon);
          headBranch = colon < 0 ? head : head.slice(colon + 1);
        }
        const listed = repo.pulls
          .filter((pull) => state === 'all' || pull.state === state)
          .filter((pull) => head === null || (headOwner === repo.owner && pull.head === headBranch))
          .filter((pull) => base === null || pull.base === base)
          .sort((a, b) => b.number - a.number)
          .map((pull) => pullJson(u, repo, pull));
        return { status: 200, body: listed };
      }
      case 'pulls.create': {
        if (typeof body.title !== 'string' || body.title === '') {
          return validation('Validation Failed', [{ resource: 'PullRequest', field: 'title', code: 'missing_field' }]);
        }
        let head = typeof body.head === 'string' ? body.head : '';
        const colon = head.indexOf(':');
        if (colon >= 0) {
          if (head.slice(0, colon) !== repo.owner) {
            return validation('Validation Failed', [{ resource: 'PullRequest', field: 'head', code: 'invalid' }]);
          }
          head = head.slice(colon + 1);
        }
        const base = typeof body.base === 'string' ? body.base : '';
        if (!repo.refs.has(head)) return validation('Validation Failed', [{ resource: 'PullRequest', field: 'head', code: 'invalid' }]);
        if (!repo.refs.has(base)) return validation('Validation Failed', [{ resource: 'PullRequest', field: 'base', code: 'invalid' }]);
        if (openPull(repo, head, base) !== undefined) {
          return validation('Validation Failed', [
            { resource: 'PullRequest', code: 'custom', message: `A pull request already exists for ${repo.owner}:${head}.` },
          ]);
        }
        if (repo.isAncestor(repo.refs.get(head), repo.refs.get(base))) {
          return validation('Validation Failed', [
            { resource: 'PullRequest', code: 'custom', message: `No commits between ${base} and ${head}` },
          ]);
        }
        const pull = {
          number: repo.pulls.length + 1,
          id: 5000 + repo.pulls.length + 1,
          title: body.title,
          body: typeof body.body === 'string' ? body.body : null,
          head,
          base,
          headCommit: repo.refs.get(head),
          state: 'open',
          merged: false,
          createdAt: Math.floor(Date.now() / 1000),
          closedAt: null,
        };
        repo.pulls.push(pull);
        const created = pullJson(u, repo, pull);
        return { status: 201, headers: { location: created.url }, body: created };
      }
      case 'pull.read':
      case 'pull.update': {
        const pull = repo.pulls.find((candidate) => candidate.number === route.number);
        if (pull === undefined) return { status: 404, body: { message: 'Not Found', documentation_url: DOCS } };
        if (route.name === 'pull.update') {
          if (body.state !== undefined && body.state !== 'open' && body.state !== 'closed') {
            return validation('Validation Failed', [{ resource: 'PullRequest', field: 'state', code: 'invalid' }]);
          }
          if (body.title !== undefined && typeof body.title !== 'string') {
            return validation('Validation Failed', [{ resource: 'PullRequest', field: 'title', code: 'invalid' }]);
          }
          if (body.body !== undefined && body.body !== null && typeof body.body !== 'string') {
            return validation('Validation Failed', [{ resource: 'PullRequest', field: 'body', code: 'invalid' }]);
          }
          if (body.state === 'open' && pull.state === 'closed') {
            if (pull.merged || !repo.refs.has(pull.head) || openPull(repo, pull.head, pull.base) !== undefined) {
              return validation('Validation Failed', [{ resource: 'PullRequest', field: 'state', code: 'invalid' }]);
            }
            pull.state = 'open';
            pull.closedAt = null;
          }
          if (typeof body.title === 'string') pull.title = body.title;
          if (body.body !== undefined) pull.body = body.body;
          if (body.state === 'closed' && pull.state === 'open') repo.closePull(pull);
        }
        return { status: 200, body: pullJson(u, repo, pull) };
      }
      default:
        return { status: 404, body: { message: 'Not Found', documentation_url: DOCS } };
    }
  };

  const api = async (req, res) => {
    const raw = req.url ?? '/';
    const { pathname, query } = splitUrl(raw);
    const segments = pathname.split('/');
    const owner = decodeSegment(segments[2] ?? '');
    const name = decodeSegment(segments[3] ?? '');
    if (segments[0] !== '' || segments[1] !== 'repos' || !validName(owner) || !validName(name)) {
      send(res, 404, { message: 'Not Found', documentation_url: DOCS }, rateHeaders(null));
      return;
    }
    const fullName = `${owner}/${name}`;
    const header = req.headers.authorization;
    const match = typeof header === 'string' ? /^(?:bearer|token)\s+(\S+)\s*$/i.exec(header) : null;
    const token = match === null ? null : match[1];
    const repo = repos.get(fullName);
    const known = token !== null && tokenRepos(token).length > 0;
    const authorized = repo !== undefined && token !== null && repo.tokens.has(token);
    const route = routeOf(req.method, segments.slice(4));
    if (route !== null && route.name === 'tree.read') route.recursive = query.has('recursive');
    if (route !== null && route.name === 'pulls.list') route.query = query;

    let bytes;
    let tooLarge = false;
    try {
      bytes = await readBody(req, bodyLimit);
    } catch (error) {
      if (!(error instanceof TooLarge)) throw error;
      tooLarge = true;
    }
    let body = {};
    let malformed = false;
    if (!tooLarge && req.method !== 'GET' && req.method !== 'DELETE') {
      try {
        body = parseJson(bytes);
      } catch {
        malformed = true;
      }
    }

    const entry = { method: req.method, path: raw, authorized };
    if (route?.name === 'ref.create' && typeof body.ref === 'string') entry.ref = body.ref;
    if ((route?.name === 'ref.update' || route?.name === 'ref.delete') && route.branch !== null) {
      entry.ref = `refs/heads/${route.branch}`;
    }
    if (route?.name === 'ref.update') entry.force = body.force === true;
    log(fullName, entry);

    if (repo !== undefined && repo.knobs.latencyMs > 0) await sleep(repo.knobs.latencyMs);
    const headers = rateHeaders(token);
    if (tooLarge) {
      send(res, 413, { message: 'Payload Too Large', documentation_url: DOCS }, { ...headers, connection: 'close' });
      return;
    }
    if (!known) {
      send(res, 401, { message: 'Bad credentials', documentation_url: DOCS }, headers);
      return;
    }
    if (!authorized) {
      send(res, 404, { message: 'Not Found', documentation_url: DOCS }, headers);
      return;
    }
    if (repo.knobs.rateLimited === 'primary') {
      const reset = Math.floor(Date.now() / 1000) + 3600;
      send(res, 403, { message: 'API rate limit exceeded for this token.', documentation_url: RATE_DOCS }, {
        ...headers,
        'x-ratelimit-remaining': '0',
        'x-ratelimit-used': headers['x-ratelimit-limit'],
        'x-ratelimit-reset': String(reset),
      });
      return;
    }
    if (repo.knobs.rateLimited === 'secondary') {
      send(res, 403, { message: 'You have exceeded a secondary rate limit.', documentation_url: RATE_DOCS }, {
        ...headers,
        'retry-after': '3600',
      });
      return;
    }
    if (route === null) {
      send(res, 404, { message: 'Not Found', documentation_url: DOCS }, headers);
      return;
    }
    if (malformed) {
      send(res, 400, { message: 'Problems parsing JSON', documentation_url: DOCS }, headers);
      return;
    }
    if (req.method !== 'GET' && !repo.tokens.get(token).push) {
      send(res, 403, { message: 'Resource not accessible by personal access token', documentation_url: DOCS }, headers);
      return;
    }
    if (route.git && repo.empty) {
      send(res, 409, { message: 'Git Repository is empty.', documentation_url: DOCS }, headers);
      return;
    }
    const answer = execute(req, repo, route, body, token);
    send(res, answer.status, answer.body, { ...headers, ...(answer.headers ?? {}) });
  };

  // -------------------------------------------------------------------------------------------
  // The echo API (spec p6/10 C20): `/echo/**` on the hosts ECHO_HOSTS.
  // -------------------------------------------------------------------------------------------

  /** `{tag, size, entry}` per recorded request, oldest first; `echoBytes` is their total size. */
  const echoes = [];
  let echoBytes = 0;
  /** Requests seen per tag, for `failTimes`. */
  const echoCounts = new Map();

  const record = (tag, entry) => {
    const size = Buffer.byteLength(JSON.stringify(entry));
    echoes.push({ tag, size, entry });
    echoBytes += size;
    while (echoes.length > ECHO_RECORD_LIMIT || (echoBytes > ECHO_RECORD_BYTES && echoes.length > 1)) {
      echoBytes -= echoes.shift().size;
    }
  };

  /** The `n`th request of `tag` (1-based). */
  const countOf = (tag) => {
    const seen = (echoCounts.get(tag) ?? 0) + 1;
    echoCounts.delete(tag);
    echoCounts.set(tag, seen);
    if (echoCounts.size > ECHO_COUNTER_LIMIT) echoCounts.delete(echoCounts.keys().next().value);
    return seen;
  };

  /** The query as `{name: value}`, a repeated name as an array of its values in order. */
  const queryObject = (query) => {
    const out = {};
    for (const [name, value] of query) {
      if (!Object.hasOwn(out, name)) out[name] = value;
      else if (Array.isArray(out[name])) out[name].push(value);
      else out[name] = [out[name], value];
    }
    return out;
  };

  /** A control's single value (the first, when repeated), or undefined. */
  const control = (query, name) => (query.has(name) ? query.get(name) : undefined);

  /** A whole number from `min` to `max`, `fallback` when absent, null when invalid. */
  const wholeNumber = (value, min, max, fallback) => {
    if (value === undefined) return fallback;
    if (!/^[0-9]{1,9}$/.test(value)) return null;
    const parsed = Number(value);
    return parsed >= min && parsed <= max ? parsed : null;
  };

  const echo = async (req, res) => {
    const raw = req.url ?? '/';
    const at = raw.indexOf('?');
    const path = at < 0 ? raw : raw.slice(0, at);
    const rawQuery = at < 0 ? '' : raw.slice(at + 1);
    const query = new URLSearchParams(rawQuery);

    let bytes;
    try {
      bytes = await readBody(req, Math.min(bodyLimit, ECHO_BODY_LIMIT));
    } catch (error) {
      if (!(error instanceof TooLarge)) throw error;
      send(res, 413, { message: 'Payload Too Large' }, { connection: 'close' });
      return;
    }
    if (path !== '/echo' && !path.startsWith('/echo/')) {
      send(res, 404, { message: 'Not Found' });
      return;
    }

    const headers = {};
    for (const [name, value] of Object.entries(req.headers)) {
      headers[name] = Array.isArray(value) ? value.join(', ') : value;
    }
    let body = null;
    if (bytes.length > 0) {
      const text = bytes.toString('utf8');
      try {
        body = JSON.parse(text);
      } catch {
        body = text;
      }
    }
    const entry = { method: req.method, path, query: queryObject(query), headers, body };
    const tag = typeof req.headers['x-acc-tag'] === 'string' ? req.headers['x-acc-tag'] : null;
    if (tag !== null) record(tag, entry);

    const status = wholeNumber(control(query, 'status'), 200, 599, 200);
    const failTimes = wholeNumber(control(query, 'failTimes'), 0, 1_000_000, null);
    const delayMs = wholeNumber(control(query, 'delayMs'), 0, ECHO_DELAY_LIMIT, 0);
    const size = wholeNumber(control(query, 'size'), 0, ECHO_SIZE_LIMIT, 0);
    const type = control(query, 'type') ?? 'json';
    const redirect = control(query, 'redirect');
    const echoQuery = query.has('echoQuery') && !['false', '0'].includes(query.get('echoQuery'));
    const invalid = [
      status === null && 'status must be an integer from 200 to 599',
      query.has('failTimes') && failTimes === null && 'failTimes must be a whole number',
      delayMs === null && `delayMs must be an integer from 0 to ${ECHO_DELAY_LIMIT}`,
      size === null && `size must be an integer from 0 to ${ECHO_SIZE_LIMIT}`,
      !['json', 'text', 'binary'].includes(type) && 'type must be json, text or binary',
      redirect === '' && 'redirect must name a location',
    ].filter(Boolean);
    if (invalid.length > 0) {
      send(res, 400, { message: invalid.join('; ') });
      return;
    }

    // `failTimes`: the tag's first n requests answer `status`, later ones 200.
    let answered = status;
    if (failTimes !== null) answered = countOf(tag ?? '') <= failTimes ? status : 200;
    if (redirect !== undefined) answered = 302;
    if (delayMs > 0) await sleep(delayMs);

    const answer = echoQuery ? { ...entry, rawQuery } : { ...entry };
    let payload;
    let contentType;
    if (type === 'json') {
      if (size > 0) answer.padding = 'x'.repeat(size);
      payload = Buffer.from(`${JSON.stringify(answer)}\n`, 'utf8');
      contentType = 'application/json; charset=utf-8';
    } else if (type === 'text') {
      const lines = [`${req.method} ${path}`, ...(echoQuery ? [rawQuery] : [])];
      payload = Buffer.from(`${lines.join('\n')}\n${'x'.repeat(size)}`, 'utf8');
      contentType = 'text/plain; charset=utf-8';
    } else {
      payload = Buffer.concat([Buffer.from(JSON.stringify(answer), 'utf8'), Buffer.alloc(size)]);
      contentType = 'application/octet-stream';
    }
    const out = {};
    if (redirect !== undefined) out.location = redirect;
    if (answered === 204 || answered === 304) {
      res.writeHead(answered, out);
      res.end();
      return;
    }
    out['content-type'] = contentType;
    out['content-length'] = payload.length;
    res.writeHead(answered, out);
    res.end(req.method === 'HEAD' ? undefined : payload);
  };

  /** The host a request names: its Host header without the port, else its TLS server name. */
  const hostOf = (req) => {
    const header = typeof req.headers.host === 'string' ? req.headers.host.trim().toLowerCase() : '';
    const name = header.startsWith('[') ? header : header.replace(/:[0-9]*$/, '');
    if (name !== '') return name;
    return typeof req.socket.servername === 'string' ? req.socket.servername.toLowerCase() : '';
  };

  /** The HTTPS listener: the echo API for its hosts, the GitHub API for every other. */
  const https443 = (req, res) => (ECHO_HOSTS.has(hostOf(req)) ? echo(req, res) : api(req, res));

  // -------------------------------------------------------------------------------------------
  // The admin API (spec p3/15 Annex A): plain HTTP, never logged.
  // -------------------------------------------------------------------------------------------

  const adminError = (status, message) => ({ status, body: { message } });

  const addTokens = (repo, tokens) => {
    for (const item of tokens) repo.tokens.set(item.token, { push: item.push !== false });
  };

  const validTokens = (tokens) =>
    Array.isArray(tokens) &&
    tokens.every(
      (item) =>
        item !== null &&
        typeof item === 'object' &&
        typeof item.token === 'string' &&
        /^[\x21-\x7e]{1,255}$/.test(item.token) &&
        (item.push === undefined || typeof item.push === 'boolean'),
    );

  const validFiles = (files, allowNull) =>
    files !== null &&
    typeof files === 'object' &&
    !Array.isArray(files) &&
    Object.entries(files).every(
      ([path, text]) => validPath(path) && (typeof text === 'string' || (allowNull && text === null)),
    );

  /** A commit by someone else on `branch` (from the default branch when absent). */
  const commitFiles = (repo, branch, files, message) => {
    const parent = repo.refs.get(branch) ?? repo.refs.get(repo.defaultBranch) ?? null;
    const base = parent === null ? null : repo.object(parent, 'commit').tree;
    const existing = base === null ? {} : repo.filesOf(base);
    const changes = Object.entries(files)
      .filter(([path, text]) => text !== null || Object.hasOwn(existing, path))
      .map(([path, text]) => (text === null ? { path, remove: true } : { path, mode: '100644', content: text }));
    const tree = repo.editTree(base, changes);
    const commit = repo.putCommit({ tree, parents: parent === null ? [] : [parent], message, who: OTHER_AUTHOR });
    repo.refs.set(branch, commit);
    return commit;
  };

  const adminRoute = (method, pathname, query, body) => {
    const segments = pathname.split('/').slice(1);
    if (segments[0] !== '_admin') return adminError(404, 'Not Found');
    const [, area, owner, name, what, ...rest] = segments;
    if (area === 'health' && segments.length === 2 && method === 'GET') return { status: 200, body: { ok: true } };
    if (area === 'reset' && segments.length === 2 && method === 'POST') {
      repos.clear();
      requests.clear();
      usage.clear();
      echoes.length = 0;
      echoBytes = 0;
      echoCounts.clear();
      return { status: 204 };
    }
    if (area === 'requests' && segments.length === 2 && method === 'GET') {
      const repo = query.get('repo');
      if (repo === null) return adminError(400, 'repo=<owner>/<name> is required');
      return { status: 200, body: requests.get(repo) ?? [] };
    }
    if (area === 'echo' && segments[2] === 'requests' && segments.length === 3 && method === 'GET') {
      // Spec p6/10 C20: what the echo API received with `X-Acc-Tag: <tag>`, oldest first.
      const tag = query.get('tag');
      if (tag === null || tag === '') return adminError(400, 'tag=<X-Acc-Tag value> is required');
      return { status: 200, body: { requests: echoes.filter((item) => item.tag === tag).map((item) => item.entry) } };
    }
    if (area !== 'repos') return adminError(404, 'Not Found');
    if (segments.length === 2 && method === 'POST') {
      const { owner: o, name: n, defaultBranch = 'main', visibility = 'private', files = {}, tokens = [] } = body;
      if (!validName(o) || !validName(n)) return adminError(400, 'owner and name must be repository name segments');
      if (!validBranch(defaultBranch)) return adminError(400, 'defaultBranch is not a valid branch name');
      if (!['public', 'private', 'internal'].includes(visibility)) return adminError(400, 'visibility must be public, private or internal');
      if (!validFiles(files, false)) return adminError(400, 'files must map tree paths to texts');
      if (!validTokens(tokens)) return adminError(400, 'tokens must be [{token, push}]');
      if (repos.has(`${o}/${n}`)) return adminError(409, 'The repository exists');
      const repo = new Repository({ owner: o, name: n, defaultBranch, visibility });
      addTokens(repo, tokens);
      repos.set(repo.fullName, repo);
      let headCommit = null;
      if (Object.keys(files).length > 0) headCommit = commitFiles(repo, defaultBranch, files, 'Initial commit');
      return { status: 201, body: { headCommit } };
    }
    if (!validName(decodeSegment(owner ?? '')) || !validName(decodeSegment(name ?? ''))) {
      return adminError(404, 'Not Found');
    }
    const repo = repos.get(`${decodeSegment(owner)}/${decodeSegment(name)}`);
    if (repo === undefined) return adminError(404, 'No such repository');
    if (what === undefined && method === 'PATCH') {
      const allowed = ['latencyMs', 'truncateTrees', 'redirect', 'rateLimited', 'addTokens'];
      const unknown = Object.keys(body).filter((field) => !allowed.includes(field));
      if (unknown.length > 0) return adminError(400, `unknown knobs: ${unknown.join(', ')}`);
      const { latencyMs, truncateTrees, redirect, rateLimited } = body;
      if (latencyMs !== undefined && !(Number.isInteger(latencyMs) && latencyMs >= 0 && latencyMs <= 600_000)) {
        return adminError(400, 'latencyMs must be an integer from 0 to 600000');
      }
      if (truncateTrees !== undefined && typeof truncateTrees !== 'boolean') return adminError(400, 'truncateTrees must be a boolean');
      if (redirect !== undefined && typeof redirect !== 'boolean') return adminError(400, 'redirect must be a boolean');
      if (rateLimited !== undefined && ![null, 'primary', 'secondary'].includes(rateLimited)) {
        return adminError(400, 'rateLimited must be primary, secondary or null');
      }
      if (body.addTokens !== undefined && !validTokens(body.addTokens)) return adminError(400, 'addTokens must be [{token, push}]');
      if (latencyMs !== undefined) repo.knobs.latencyMs = latencyMs;
      if (truncateTrees !== undefined) repo.knobs.truncateTrees = truncateTrees;
      if (redirect !== undefined) repo.knobs.redirect = redirect;
      if (rateLimited !== undefined) repo.knobs.rateLimited = rateLimited;
      if (body.addTokens !== undefined) addTokens(repo, body.addTokens);
      return { status: 200, body: { ...repo.knobs } };
    }
    if (what === 'branches' && method === 'GET') {
      const branch = branchFrom(rest);
      const sha = branch === null ? undefined : repo.refs.get(branch);
      if (sha === undefined) return adminError(404, 'No such branch');
      const commit = repo.object(sha, 'commit');
      return { status: 200, body: { commit: sha, parents: [...commit.parents], files: repo.filesOf(commit.tree) } };
    }
    if (what === 'commits' && rest.length === 0 && method === 'POST') {
      const { branch, files = {}, message = 'A commit by someone else' } = body;
      if (!validBranch(branch)) return adminError(400, 'branch is not a valid branch name');
      if (!validFiles(files, true)) return adminError(400, 'files must map tree paths to texts or null');
      if (typeof message !== 'string') return adminError(400, 'message must be a string');
      try {
        return { status: 201, body: { commit: commitFiles(repo, branch, files, message) } };
      } catch (error) {
        if (error instanceof Unprocessable) return adminError(400, error.message);
        throw error;
      }
    }
    if (what === 'pulls' && rest.length === 0 && method === 'GET') {
      return {
        status: 200,
        body: repo.pulls.map((pull) => ({
          number: pull.number,
          title: pull.title,
          body: pull.body,
          head: pull.head,
          headCommit: repo.headOf(pull),
          base: pull.base,
          state: pull.state,
        })),
      };
    }
    if (what === 'pulls' && rest.length === 2 && rest[1] === 'merge' && method === 'POST') {
      const pull = repo.pulls.find((candidate) => String(candidate.number) === rest[0]);
      if (pull === undefined) return adminError(404, 'No such pull request');
      if (pull.state !== 'open') return adminError(409, 'The pull request is not open');
      const baseHead = repo.refs.get(pull.base);
      const headCommit = repo.headOf(pull);
      if (baseHead === undefined || headCommit === undefined) return adminError(409, 'The pull request has no base or head');
      const commit = repo.putCommit({
        tree: repo.object(headCommit, 'commit').tree,
        parents: [baseHead, headCommit],
        message: `Merge pull request #${pull.number} from ${repo.owner}/${pull.head}\n\n${pull.title}`,
        who: OTHER_AUTHOR,
      });
      repo.refs.set(pull.base, commit);
      repo.closePull(pull);
      pull.merged = true;
      if (body.deleteBranch === true && pull.head !== repo.defaultBranch) repo.refs.delete(pull.head);
      return { status: 200, body: { commit } };
    }
    return adminError(404, 'Not Found');
  };

  const admin = async (req, res) => {
    const { pathname, query } = splitUrl(req.url ?? '/');
    let body = {};
    try {
      body = parseJson(await readBody(req, bodyLimit));
    } catch (error) {
      if (error instanceof TooLarge) {
        send(res, 413, { message: 'Payload Too Large' }, { connection: 'close' });
        return;
      }
      send(res, 400, { message: 'The body must be a JSON object' });
      return;
    }
    const answer = adminRoute(req.method, pathname, query, body);
    send(res, answer.status, answer.body);
  };

  const guard = (handler) => (req, res) => {
    handler(req, res).catch((error) => {
      // The message only: a request's headers and body are never logged.
      console.error(`github-stand-in: ${error instanceof Error ? error.message : 'unexpected error'}`);
      if (!res.headersSent) send(res, 500, { message: 'Server Error', documentation_url: DOCS });
      else res.destroy();
    });
  };

  const apiServer = https.createServer(
    { cert: cert ?? readFileSync(CERT_FILE), key: key ?? readFileSync(KEY_FILE), minVersion: 'TLSv1.2' },
    guard(https443),
  );
  const adminServer = http.createServer(guard(admin));
  for (const server of [apiServer, adminServer]) server.on('clientError', (_error, socket) => socket.destroy());

  const listenOn = (server, port, host) =>
    new Promise((resolve, reject) => {
      server.once('error', reject);
      server.listen(port, host, () => {
        server.off('error', reject);
        resolve(server.address().port);
      });
    });

  return {
    apiServer,
    adminServer,
    /** Listens on both ports (0 picks one); resolves `{httpsPort, adminPort}`. */
    async listen({ httpsPort = 443, adminPort = 8080, host } = {}) {
      return {
        httpsPort: await listenOn(apiServer, httpsPort, host),
        adminPort: await listenOn(adminServer, adminPort, host),
      };
    },
    async close() {
      for (const server of [apiServer, adminServer]) {
        server.closeAllConnections?.();
        await new Promise((resolve) => server.close(() => resolve()));
      }
    },
  };
}

function port(name, fallback) {
  const value = process.env[name] ?? String(fallback);
  const parsed = Number(value);
  if (!/^[0-9]{1,5}$/.test(value) || parsed > 65535) {
    console.error(`github-stand-in: ${name} must be a port number`);
    process.exit(78);
  }
  return parsed;
}

async function main() {
  const standIn = createStandIn();
  const ports = await standIn.listen({ httpsPort: port('HTTPS_PORT', 443), adminPort: port('ADMIN_PORT', 8080) });
  console.log(`github-stand-in: API on https port ${ports.httpsPort}, admin on http port ${ports.adminPort}`);
  const stop = () => {
    standIn.close().then(() => process.exit(0));
  };
  process.on('SIGTERM', stop);
  process.on('SIGINT', stop);
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((error) => {
    console.error(`github-stand-in: ${error instanceof Error ? error.message : 'cannot start'}`);
    process.exit(1);
  });
}
