// Shared test helpers: a stand-in on ephemeral loopback ports, its two clients, and git.

import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import https from 'node:https';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

import { CA_FILE, createStandIn } from '../server.mjs';

export const CA = readFileSync(CA_FILE);
export const HOST = 'github-stand-in';

const loopback = (_host, options, callback) =>
  options?.all ? callback(null, [{ address: '127.0.0.1', family: 4 }]) : callback(null, '127.0.0.1', 4);

/**
 * Starts a stand-in; returns `{api, admin, close, ports}`. `api(method, path, {token, body,
 * headers, servername})` calls the HTTPS listener with the raw `path` (no URL normalization) and
 * resolves `{status, headers, body, text}`; `admin(method, path, body)` calls the admin listener.
 */
export async function start(options = {}) {
  const standIn = createStandIn(options);
  const ports = await standIn.listen({ httpsPort: 0, adminPort: 0, host: '127.0.0.1' });

  const api = (method, path, { token, body, headers = {}, scheme = 'Bearer' } = {}) =>
    new Promise((resolve, reject) => {
      const text = body === undefined ? undefined : typeof body === 'string' ? body : JSON.stringify(body);
      const all = { accept: 'application/vnd.github+json', ...headers };
      if (token !== undefined) all.authorization = `${scheme} ${token}`;
      if (text !== undefined) {
        all['content-type'] = 'application/json';
        all['content-length'] = Buffer.byteLength(text);
      }
      const req = https.request(
        { hostname: HOST, port: ports.httpsPort, path, method, headers: all, ca: CA, lookup: loopback, agent: false },
        (res) => {
          const chunks = [];
          res.on('data', (chunk) => chunks.push(chunk));
          res.on('end', () => {
            const raw = Buffer.concat(chunks).toString('utf8');
            let parsed = null;
            if (raw.trim() !== '') parsed = JSON.parse(raw);
            resolve({ status: res.statusCode, headers: res.headers, body: parsed, text: raw });
          });
        },
      );
      req.on('error', reject);
      req.end(text);
    });

  const admin = async (method, path, body) => {
    const res = await fetch(`http://127.0.0.1:${ports.adminPort}${path}`, {
      method,
      headers: body === undefined ? {} : { 'content-type': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const text = await res.text();
    return { status: res.status, headers: res.headers, body: text.trim() === '' ? null : JSON.parse(text) };
  };

  return { api, admin, ports, close: () => standIn.close() };
}

let counter = 0;

/** Creates a repository through the admin API; returns `{owner, name, full, token, head}`. */
export async function makeRepo(admin, { files = { 'README.md': '# Configuration\n' }, push = true, ...rest } = {}) {
  counter += 1;
  const owner = 'acme';
  const name = `repo-${process.pid}-${counter}`;
  const token = `github_pat_test${process.pid}x${counter}`;
  const made = await admin('POST', '/_admin/repos', { owner, name, files, tokens: [{ token, push }], ...rest });
  if (made.status !== 201) throw new Error(`repository not created: ${made.status} ${JSON.stringify(made.body)}`);
  return { owner, name, full: `${owner}/${name}`, token, head: made.body.headCommit };
}

/** Runs git in `cwd` without the user's or the system's configuration. */
export function git(cwd, args, input) {
  return execFileSync('git', ['-c', 'core.autocrlf=false', ...args], {
    cwd,
    input,
    encoding: input === undefined || typeof input === 'string' ? 'utf8' : undefined,
    env: { ...process.env, GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: '/dev/null', HOME: cwd },
  });
}

/** A fresh git repository in a temporary directory; `done()` removes it. */
export function scratchGit() {
  const dir = mkdtempSync(join(tmpdir(), 'stand-in-git-'));
  git(dir, ['init', '-q']);
  return { dir, done: () => rmSync(dir, { recursive: true, force: true }) };
}

/** Git's own tree id for `files` (`{path: text}`), by `git add` and `git write-tree`. */
export function gitTreeOf(files) {
  const repo = scratchGit();
  try {
    for (const [path, text] of Object.entries(files)) {
      const file = join(repo.dir, path);
      mkdirSync(dirname(file), { recursive: true });
      writeFileSync(file, text);
    }
    git(repo.dir, ['add', '-A']);
    const tree = git(repo.dir, ['write-tree']).trim();
    return { tree, ls: (args) => git(repo.dir, ['ls-tree', ...args, tree]), rev: (spec) => git(repo.dir, ['rev-parse', spec]).trim(), done: repo.done };
  } catch (error) {
    repo.done();
    throw error;
  }
}

/** `git ls-tree -z` output as `{mode, type, sha, path}` rows. */
export function parseLsTree(output) {
  return output
    .split('\0')
    .filter((line) => line !== '')
    .map((line) => {
      const [meta, path] = line.split('\t');
      const [mode, type, sha] = meta.split(' ');
      return { mode, type, sha, path };
    });
}

/** The head commit and root tree of a branch, through the API. */
export async function headOf(api, repo, branch = 'main') {
  const ref = await api('GET', `/repos/${repo.full}/git/ref/heads/${encodeURIComponent(branch)}`, { token: repo.token });
  const commit = await api('GET', `/repos/${repo.full}/git/commits/${ref.body.object.sha}`, { token: repo.token });
  return { commit: ref.body.object.sha, tree: commit.body.tree.sha };
}
