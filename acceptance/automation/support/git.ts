/**
 * Helpers for the git connector spec (spec p3/15). Not a test file.
 *
 * The connector saves a tenant's configuration to a GitHub repository. In a test stack that
 * repository lives in the GitHub stand-in (kn-dev `github-stand-in/`, spec p3/15 C17), never on
 * github.com: kn-core reaches its API over HTTPS at `GITHUB_STAND_IN_API`, and these helpers drive
 * its test-only admin API (spec p3/15 Annex A) at `GITHUB_STAND_IN_URL`.
 *
 * Environment (besides support/api.ts):
 *   GIT_TENANT_BASE_URL  required once slice p3/15 lands. Base URL up to "/api" of a tenant that
 *   GIT_TENANT_TOKEN     no other case writes, and the session token of its System Administrator
 *                        (a session, not a PAT: the connection settings are guard settings). The
 *                        Phase 3 fixtures bootstrap it.
 *   GIT_TENANT_PAT       optional. A personal access token of that administrator; the PAT case
 *                        skips without it.
 *   GITHUB_STAND_IN_URL  required once slice p3/15 lands. The stand-in's admin API, plain HTTP:
 *                        `http://localhost:8027` on a test stack, `http://github-stand-in:8080` in
 *                        the gate.
 *   GITHUB_STAND_IN_API  optional. The stand-in's API base as kn-core reaches it (default
 *                        `https://github-stand-in`): the credential's `apiBaseUrl`.
 */
import { expect, type APIRequestContext } from '@playwright/test';

import {
  RUN_WAIT_MS,
  call,
  create,
  isRecord,
  resourceOf,
  show,
  uniqueName,
  until,
  type ApiResult,
  type Client,
  type Resource,
} from './api';
import { removeTenantSetting, writeTenantSetting } from './retention';
import { registerSecret } from './run-secrets';
import { createCredential } from './vault';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

function trimBase(base: string): string {
  return base.replace(/\/+$/, '');
}

const gitBase = trimBase(optional('GIT_TENANT_BASE_URL') ?? '');

/** The git tenant's administrator, or null when the environment does not name one. */
export const gitAdmin: Client | null =
  gitBase === '' || optional('GIT_TENANT_TOKEN') === null
    ? null
    : { label: 'git tenant admin', base: gitBase, token: optional('GIT_TENANT_TOKEN') };

/** The same administrator on a PAT, or null. */
export const gitPat: Client | null =
  gitBase === '' || optional('GIT_TENANT_PAT') === null
    ? null
    : { label: 'git tenant admin PAT', base: gitBase, token: optional('GIT_TENANT_PAT') };

const standInUrl = trimBase(optional('GITHUB_STAND_IN_URL') ?? '');
const standInApi = trimBase(optional('GITHUB_STAND_IN_API') ?? 'https://github-stand-in');

/** The connection settings (spec p3/15 C1). */
export const CREDENTIAL_SETTING = 'config.git.credential';
export const BRANCH_SETTING = 'config.git.branch';
export const PATH_SETTING = 'config.git.path';
export const ENVIRONMENT_SETTING = 'config.git.environment';
export const PREFIX_SETTING = 'config.git.branch-prefix';
export const ALLOW_PUBLIC_SETTING = 'config.git.allow-public-repository';
export const CONNECTION_SETTINGS = [
  CREDENTIAL_SETTING,
  BRANCH_SETTING,
  PATH_SETTING,
  ENVIRONMENT_SETTING,
  PREFIX_SETTING,
  ALLOW_PUBLIC_SETTING,
];

/** The drift job type and its seeded row (spec p3/15 C9). */
export const DRIFT_TYPE = 'core.config-git.drift';
export const DRIFT_JOB = 'config-git-drift';

/** The final push statuses (spec p3/15 C3). */
export const FINAL_PUSH_STATUSES = ['SUCCEEDED', 'FAILED'] as const;

/** The export's manifest, which a save never commits (spec p2/37 R1). */
export const MANIFEST = 'config-tree.json';

// ---------------------------------------------------------------------------------------------
// The stand-in's admin API (spec p3/15 Annex A).
// ---------------------------------------------------------------------------------------------

export interface StandInResult {
  readonly status: number;
  readonly body: Record<string, unknown>;
}

/** One admin call; asserts nothing. */
export async function standIn(
  request: APIRequestContext,
  method: 'GET' | 'POST' | 'PATCH',
  path: string,
  body?: unknown,
): Promise<StandInResult> {
  if (standInUrl === '') throw new Error('GITHUB_STAND_IN_URL is required (see support/git.ts)');
  const response = await request.fetch(`${standInUrl}${path}`, {
    method,
    headers: body === undefined ? {} : { 'Content-Type': 'application/json' },
    data: body === undefined ? undefined : JSON.stringify(body),
    failOnStatusCode: false,
  });
  const text = await response.text();
  let parsed: unknown = {};
  if (text.trim() !== '') parsed = JSON.parse(text);
  return { status: response.status(), body: isRecord(parsed) ? parsed : { value: parsed } };
}

export interface Repo {
  readonly owner: string;
  readonly name: string;
  readonly token: string;
  /** `owner/name`. */
  readonly fullName: string;
}

/**
 * Creates a repository whose `main` holds `files` (none: an empty repository). Its token pushes
 * unless `push` is false; `visibility` defaults to private. The token is registered with the run's
 * secret inventory (./run-secrets.ts), as is every token `addToken` adds.
 */
export async function createRepo(
  request: APIRequestContext,
  files: Record<string, string> = { 'README.md': '# Configuration\n' },
  options: { push?: boolean; visibility?: 'public' | 'private' | 'internal' } = {},
): Promise<Repo> {
  const owner = 'acme';
  const name = uniqueName('config').replace(/_/g, '-');
  const token = registerSecret(`github_pat_${uniqueName('token').replace(/_/g, '')}`);
  const made = await standIn(request, 'POST', '/_admin/repos', {
    owner,
    name,
    defaultBranch: 'main',
    visibility: options.visibility ?? 'private',
    files,
    tokens: [{ token, push: options.push ?? true }],
  });
  expect(made.status, JSON.stringify(made.body)).toBe(201);
  return { owner, name, token, fullName: `${owner}/${name}` };
}

/** Adds a token to `repo` (`push` as given); returns it. */
export async function addToken(request: APIRequestContext, repo: Repo, push: boolean): Promise<string> {
  const token = registerSecret(`github_pat_${uniqueName('token').replace(/_/g, '')}`);
  const added = await standIn(request, 'PATCH', `/_admin/repos/${repo.fullName}`, { addTokens: [{ token, push }] });
  expect(added.status, JSON.stringify(added.body)).toBe(200);
  return token;
}

export interface Branch {
  readonly commit: string;
  readonly parents: readonly string[];
  readonly files: Record<string, string>;
}

/** The head of `branch`, or null when it does not exist. */
export async function branchOf(request: APIRequestContext, repo: Repo, branch: string): Promise<Branch | null> {
  const read = await standIn(request, 'GET', `/_admin/repos/${repo.fullName}/branches/${branch}`);
  if (read.status === 404) return null;
  expect(read.status, JSON.stringify(read.body)).toBe(200);
  return {
    commit: String(read.body.commit),
    parents: (read.body.parents as string[] | undefined) ?? [],
    files: read.body.files as Record<string, string>,
  };
}

/** A commit by someone else on `branch` (created from `main` when absent); returns its id. */
export async function foreignCommit(
  request: APIRequestContext,
  repo: Repo,
  branch: string,
  files: Record<string, string | null>,
): Promise<string> {
  const made = await standIn(request, 'POST', `/_admin/repos/${repo.fullName}/commits`, {
    branch,
    files,
    message: 'A reviewer edit',
  });
  expect(made.status, JSON.stringify(made.body)).toBe(201);
  return String(made.body.commit);
}

export interface PullRequest {
  readonly number: number;
  readonly head: string;
  readonly headCommit: string;
  readonly base: string;
  readonly state: string;
  readonly title: string;
  readonly body: string;
}

export async function pullsOf(request: APIRequestContext, repo: Repo): Promise<PullRequest[]> {
  const read = await standIn(request, 'GET', `/_admin/repos/${repo.fullName}/pulls`);
  expect(read.status, JSON.stringify(read.body)).toBe(200);
  return (read.body.value as PullRequest[] | undefined) ?? [];
}

export async function mergePull(request: APIRequestContext, repo: Repo, pull: number): Promise<void> {
  const merged = await standIn(request, 'POST', `/_admin/repos/${repo.fullName}/pulls/${pull}/merge`, { deleteBranch: true });
  expect(merged.status, JSON.stringify(merged.body)).toBe(200);
}

export interface Knobs {
  readonly latencyMs?: number;
  readonly truncateTrees?: boolean;
  readonly redirect?: boolean;
  readonly rateLimited?: 'primary' | 'secondary' | null;
}

/** Sets the stand-in's knobs for `repo`. */
export async function knobs(request: APIRequestContext, repo: Repo, settings: Knobs): Promise<void> {
  const set = await standIn(request, 'PATCH', `/_admin/repos/${repo.fullName}`, settings);
  expect(set.status, JSON.stringify(set.body)).toBe(200);
}

export interface Logged {
  readonly method: string;
  readonly path: string;
  readonly authorized: boolean;
  /** The ref a ref write targets (`refs/heads/…`). */
  readonly ref?: string;
  /** A ref update's `force` flag. */
  readonly force?: boolean;
}

/** Every API call the stand-in served for `repo`. */
export async function requestsOf(request: APIRequestContext, repo: Repo): Promise<Logged[]> {
  const read = await standIn(request, 'GET', `/_admin/requests?repo=${encodeURIComponent(repo.fullName)}`);
  expect(read.status, JSON.stringify(read.body)).toBe(200);
  return (read.body.value as Logged[] | undefined) ?? [];
}

/** True for a call that writes: anything but a GET. */
export function isWrite(logged: Logged): boolean {
  return logged.method !== 'GET';
}

/** The pull request link kn-core derives (spec p3/15 C13); the stand-in's API base has no `/api/v3`. */
export function pullUrlOf(repo: Repo, number: number): string {
  const origin = standInApi === 'https://api.github.com' ? 'https://github.com' : standInApi.replace(/\/api\/v3$/, '');
  return `${origin}/${repo.fullName}/pull/${number}`;
}

// ---------------------------------------------------------------------------------------------
// The connection and the pushes.
// ---------------------------------------------------------------------------------------------

export interface Connection {
  readonly repo: Repo;
  readonly credential: Resource;
  readonly path: string;
  readonly environment: string;
  /** The save branch: `kelta/save/<environment>` with the default prefix. */
  readonly branch: string;
}

/** Every credential `credentialFor` made, so `disconnect` removes it even when a case fails early. */
const madeCredentials: { client: Client; id: string }[] = [];

/** A `github-token` credential of `client`'s tenant for `repo` with `token`. */
export async function credentialFor(
  request: APIRequestContext,
  client: Client,
  repo: Repo,
  token: string,
): Promise<Resource> {
  const credential = await createCredential(request, client, {
    properties: { apiBaseUrl: standInApi, repository: repo.fullName },
    secret: { token },
  });
  madeCredentials.push({ client, id: credential.id });
  return credential;
}

/** Stores the connection settings; asserts each write. */
export async function connect(
  request: APIRequestContext,
  client: Client,
  repo: Repo,
  options: { path?: string; environment?: string; token?: string; branch?: string; allowPublic?: boolean } = {},
): Promise<Connection> {
  const path = options.path ?? 'config';
  const environment = options.environment ?? 'dev';
  const credential = await credentialFor(request, client, repo, options.token ?? repo.token);
  const values: [string, unknown][] = [
    [CREDENTIAL_SETTING, credential.attributes.name],
    [PATH_SETTING, path],
    [ENVIRONMENT_SETTING, environment],
  ];
  if (options.branch !== undefined) values.push([BRANCH_SETTING, options.branch]);
  if (options.allowPublic !== undefined) values.push([ALLOW_PUBLIC_SETTING, options.allowPublic]);
  for (const [key, value] of values) {
    const written = await writeTenantSetting(request, client, key, value);
    expect([200, 201], `${key}: ${show(written)}`).toContain(written.status);
  }
  return { repo, credential, path, environment, branch: `kelta/save/${environment}` };
}

/** Removes every connection setting, then every credential `credentialFor` made. */
export async function disconnect(request: APIRequestContext, client: Client): Promise<void> {
  for (const key of CONNECTION_SETTINGS) await removeTenantSetting(request, client, key);
  for (const made of madeCredentials.splice(0)) {
    await call(request, made.client, 'DELETE', `/api/credentials/${made.id}`);
  }
}

/** POST /api/config-git-pushes; asserts nothing. */
export function postPush(request: APIRequestContext, client: Client, title?: string): Promise<ApiResult> {
  return create(request, client, '/api/config-git-pushes', 'config-git-pushes', title === undefined ? {} : { title });
}

/** Reads a push until it is final (or RUN_WAIT_MS passes); returns the last read. */
export async function finishedPush(request: APIRequestContext, client: Client, id: string): Promise<Resource> {
  const last = await until(
    () => call(request, client, 'GET', `/api/config-git-pushes/${id}`),
    (result) =>
      result.status === 200 && (FINAL_PUSH_STATUSES as readonly unknown[]).includes(resourceOf(result).attributes.status),
    RUN_WAIT_MS,
  );
  expect(last.status, show(last)).toBe(200);
  return resourceOf(last);
}

/** Saves to git and waits for the push to finish; asserts the POST is 201. */
export async function save(request: APIRequestContext, client: Client, title?: string): Promise<Resource> {
  const posted = await postPush(request, client, title);
  expect(posted.status, show(posted)).toBe(201);
  return finishedPush(request, client, resourceOf(posted).id);
}

/** The tenant's export for `environment` as a save commits it: no manifest, only that overlay. */
export async function exportedFiles(
  request: APIRequestContext,
  client: Client,
  environment: string,
): Promise<Record<string, string>> {
  const exported = await create(request, client, '/api/admin/config/exports', 'config-exports', { environment });
  expect(exported.status, show(exported)).toBe(200);
  const files = resourceOf(exported).attributes.files as { path: string; content: string }[];
  const overlay = `environments/e~${environment}.json`;
  return Object.fromEntries(
    files
      .filter((file) => file.path !== MANIFEST && (!file.path.startsWith('environments/') || file.path === overlay))
      .map((file) => [file.path, file.content]),
  );
}

/** The files of `files` under `path`, keyed relative to it. */
export function under(files: Record<string, string>, path: string): Record<string, string> {
  const prefix = path === '.' ? '' : `${path}/`;
  return Object.fromEntries(
    Object.entries(files)
      .filter(([name]) => name.startsWith(prefix))
      .map(([name, text]) => [name.slice(prefix.length), text]),
  );
}

/** `files` moved under `path`. */
export function at(files: Record<string, string>, path: string): Record<string, string> {
  const prefix = path === '.' ? '' : `${path}/`;
  return Object.fromEntries(Object.entries(files).map(([name, text]) => [`${prefix}${name}`, text]));
}
