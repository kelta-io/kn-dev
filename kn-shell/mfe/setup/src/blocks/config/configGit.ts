// The git page's rules (kn-dev spec p3/15 C1, C3, C4, C7, C9, C11, C13, C15), kept apart from
// `kn.config-git`'s rendering: the six connection settings and their writes, the save request and
// its refusals, a push row's reading (its closed status, outcome and code, its live state and its
// pull request link) and a drift run's output.
import { ApiError } from '@kn/sdk';
import type { Setting, SettingsRead } from './settings.ts';

/** A connection setting's place in the form. */
export type ConnectionName =
  | 'credential'
  | 'branch'
  | 'path'
  | 'environment'
  | 'branchPrefix'
  | 'allowPublicRepository';

export interface ConnectionSetting {
  readonly name: ConnectionName;
  /** The tenant setting (C1). */
  readonly key: string;
  readonly control: 'credential' | 'text' | 'boolean';
  readonly testId: string;
  readonly labelKey: string;
  readonly hintKey: string;
  /** Shown at the control when the server refuses its value (`400` at `/data/attributes/value`). */
  readonly refusedKey: string;
}

/** The six local settings of the connection (C1), in the order a save writes them. */
export const CONNECTION: readonly ConnectionSetting[] = [
  {
    name: 'credential',
    key: 'config.git.credential',
    control: 'credential',
    testId: 'config-git-credential',
    labelKey: 'core.configGit.credential',
    hintKey: 'core.configGit.credentialHint',
    refusedKey: 'core.configGit.credentialRefused',
  },
  {
    name: 'branch',
    key: 'config.git.branch',
    control: 'text',
    testId: 'config-git-branch',
    labelKey: 'core.configGit.branch',
    hintKey: 'core.configGit.branchHint',
    refusedKey: 'core.configGit.branchRefused',
  },
  {
    name: 'path',
    key: 'config.git.path',
    control: 'text',
    testId: 'config-git-path',
    labelKey: 'core.configGit.path',
    hintKey: 'core.configGit.pathHint',
    refusedKey: 'core.configGit.pathRefused',
  },
  {
    name: 'environment',
    key: 'config.git.environment',
    control: 'text',
    testId: 'config-git-environment',
    labelKey: 'core.configGit.environment',
    hintKey: 'core.configGit.environmentHint',
    refusedKey: 'core.configGit.environmentRefused',
  },
  {
    name: 'branchPrefix',
    key: 'config.git.branch-prefix',
    control: 'text',
    testId: 'config-git-branch-prefix',
    labelKey: 'core.configGit.branchPrefix',
    hintKey: 'core.configGit.branchPrefixHint',
    refusedKey: 'core.configGit.branchPrefixRefused',
  },
  {
    name: 'allowPublicRepository',
    key: 'config.git.allow-public-repository',
    control: 'boolean',
    testId: 'config-git-allow-public-repository',
    labelKey: 'core.configGit.allowPublic',
    hintKey: 'core.configGit.allowPublicHint',
    refusedKey: 'core.configGit.allowPublicRefused',
  },
];

export const CONNECTION_KEYS: readonly string[] = CONNECTION.map((setting) => setting.key);

/** The connection as this environment holds it: each setting's effective value. */
export interface Connection {
  readonly credential: string | null;
  readonly branch: string;
  readonly path: string;
  readonly environment: string;
  readonly branchPrefix: string;
  readonly allowPublicRepository: boolean;
}

/** The form's draft: every text as typed, the credential's name (`''`: not connected). */
export type ConnectionDraft = Readonly<Record<Exclude<ConnectionName, 'allowPublicRepository'>, string>> & {
  readonly allowPublicRepository: boolean;
};

const settingOf = (read: SettingsRead, key: string): Setting | undefined =>
  read.settings.find((setting) => setting.attributes.key === key);

const stringOf = (value: unknown): string => (typeof value === 'string' ? value : '');

/** The connection from the settings read; a value of another type reads as unset. */
export function connectionOf(read: SettingsRead): Connection {
  const value = (name: ConnectionName): unknown => {
    const key = CONNECTION.find((setting) => setting.name === name)?.key ?? '';
    return settingOf(read, key)?.attributes.value;
  };
  const credential = value('credential');
  return {
    credential: typeof credential === 'string' && credential !== '' ? credential : null,
    branch: stringOf(value('branch')),
    path: stringOf(value('path')),
    environment: stringOf(value('environment')),
    branchPrefix: stringOf(value('branchPrefix')),
    allowPublicRepository: value('allowPublicRepository') === true,
  };
}

export function draftOf(connection: Connection): ConnectionDraft {
  return { ...connection, credential: connection.credential ?? '' };
}

/** The value a draft stores for a setting: the credential's name, or null for not connected. */
function draftValue(draft: ConnectionDraft, name: ConnectionName): unknown {
  if (name === 'credential') {
    return draft.credential === '' ? null : draft.credential;
  }
  return draft[name];
}

export interface Change {
  readonly setting: ConnectionSetting;
  readonly value: unknown;
}

/** The settings the draft changes, in the order a save writes them (the credential first). */
export function changesOf(stored: Connection, draft: ConnectionDraft): Change[] {
  const before = draftOf(stored);
  return CONNECTION.filter((setting) => draftValue(draft, setting.name) !== draftValue(before, setting.name)).map(
    (setting) => ({ setting, value: draftValue(draft, setting.name) }),
  );
}

/**
 * The credential types `config.git.credential` may name: its definition's `x-kn-ref`
 * `credentialTypes` (C1), so the picker offers what the server accepts. Empty: any type.
 */
export function credentialTypesOf(read: SettingsRead): string[] {
  const schema = settingOf(read, 'config.git.credential')?.attributes.definition?.schema;
  const ref = schema?.['x-kn-ref'];
  const types =
    typeof ref === 'object' && ref !== null ? (ref as { readonly credentialTypes?: unknown }).credentialTypes : null;
  return Array.isArray(types) ? types.filter((type): type is string => typeof type === 'string') : [];
}

/**
 * Whether the caller may write the setting: its definition's `writePermission` (C1: the credential
 * and the public flag need `MANAGE_CREDENTIALS`), held. The server decides; this only presents.
 */
export function mayWrite(read: SettingsRead, key: string, held: Readonly<Record<string, boolean>>): boolean {
  const permission = settingOf(read, key)?.attributes.definition?.writePermission;
  return typeof permission !== 'string' || held[permission] === true;
}

/** The save branch (C7): the prefix followed by the environment. */
export const saveBranchOf = (connection: Connection): string => `${connection.branchPrefix}${connection.environment}`;

/** A refused connection write: the control it belongs to, or the form's error. */
export interface SettingFailure {
  readonly field: ConnectionName | null;
  readonly key: string;
}

/**
 * A setting write's refusal (C1): a value its schema refuses, or a credential that is not a
 * `github-token`, is `400` at `/data/attributes/value` and shows at its control; a write the
 * caller may not make is `403` (`DESTRUCTIVE_NEEDS_SESSION` for a PAT: the settings are guards).
 */
export function settingFailure(error: unknown, setting: ConnectionSetting): SettingFailure {
  if (!(error instanceof ApiError)) {
    return { field: null, key: 'core.configGit.connectionError' };
  }
  const pointer = error.errors[0]?.source?.pointer ?? '';
  if (error.status === 400 && (pointer === '/data/attributes/value' || pointer.startsWith('/data/attributes/value/'))) {
    return { field: setting.name, key: setting.refusedKey };
  }
  if (error.status === 403 && error.code === 'DESTRUCTIVE_NEEDS_SESSION') {
    return { field: null, key: 'core.configGit.needsSession' };
  }
  if (error.status === 403) {
    return { field: null, key: 'core.configGit.connectionDenied' };
  }
  return { field: null, key: 'core.configGit.connectionError' };
}

/** A save's optional title (C4): at most 200 characters, no line break; blank sends none. */
export function titleValid(title: string): boolean {
  return [...title].length <= 200 && !/[\r\n]/.test(title);
}

/** The `POST /api/config-git-pushes` body: the title only when there is one. */
export function saveBody(title: string): { readonly data: Readonly<Record<string, unknown>> } {
  return {
    data: { type: 'config-git-pushes', ...(title === '' ? {} : { attributes: { title } }) },
  };
}

/** A refused save (C4): its message, and the live push's id on `CONFIG_GIT_PUSH_IN_PROGRESS`. */
export interface SaveFailure {
  readonly key: string;
  readonly pushId: string | null;
  readonly requestId: string | null;
}

export function saveFailure(error: unknown): SaveFailure {
  if (!(error instanceof ApiError)) {
    return { key: 'core.configGit.saveError', pushId: null, requestId: null };
  }
  const { requestId } = error;
  if (error.status === 409 && error.code === 'CONFIG_GIT_NOT_CONFIGURED') {
    return { key: 'core.configGit.notConfigured', pushId: null, requestId };
  }
  if (error.status === 409 && error.code === 'CONFIG_GIT_PUSH_IN_PROGRESS') {
    const pushId = error.errors[0]?.meta?.pushId;
    return { key: 'core.configGit.inProgress', pushId: typeof pushId === 'string' ? pushId : null, requestId };
  }
  if (error.status === 400 && (error.errors[0]?.source?.pointer ?? '') === '/data/attributes/title') {
    return { key: 'core.configGit.titleInvalid', pushId: null, requestId };
  }
  if (error.status === 403) {
    return { key: 'core.configGit.exportDenied', pushId: null, requestId };
  }
  return { key: 'core.configGit.saveError', pushId: null, requestId };
}

/** A push's `errorCode` (C11; kn-protocol `config-git-push.v1` `$defs/errorCode`). */
export const PUSH_CODES = [
  'CREDENTIAL_UNAVAILABLE',
  'DESTINATION_BLOCKED',
  'UNREACHABLE',
  'TIMEOUT',
  'TLS_FAILED',
  'GIT_RATE_LIMITED',
  'REJECTED',
  'INSUFFICIENT_ACCESS',
  'GIT_REPOSITORY_NOT_FOUND',
  'GIT_REPOSITORY_EMPTY',
  'GIT_REPOSITORY_PUBLIC',
  'GIT_BRANCH_NOT_FOUND',
  'GIT_BRANCH_CONFLICT',
  'GIT_BRANCH_MOVED',
  'GIT_TREE_UNSUPPORTED',
  'GIT_TREE_TOO_LARGE',
  'GIT_SERVER_ERROR',
  'UNEXPECTED_ANSWER',
  'NOT_PERMITTED',
  'CONFIG_GIT_CONNECTION_CHANGED',
  'EXPORT_LIMIT_EXCEEDED',
  'EXPORT_REFERENCE_UNRESOLVED',
  'EXPORT_PATH_UNREPRESENTABLE',
  'EXPORT_INCOMPLETE_VISIBILITY',
  'DEADLINE_EXCEEDED',
  'ABANDONED',
  'INTERNAL_ERROR',
] as const;

export type PushCode = (typeof PUSH_CODES)[number];

export const isPushCode = (value: unknown): value is PushCode => (PUSH_CODES as readonly unknown[]).includes(value);

/** A code as a message key segment: `ui-messages` keys take no `_` (`GIT_BRANCH_MOVED` → `git-branch-moved`). */
export const pushCodeSegment = (code: PushCode): string => code.toLowerCase().replaceAll('_', '-');

export type PushStatus = 'QUEUED' | 'RUNNING' | 'SUCCEEDED' | 'FAILED';

/** One `config-git-pushes` row as the page reads it (C3). */
export interface Push {
  readonly id: string;
  readonly attributes: {
    readonly title?: string | null;
    readonly status: PushStatus;
    readonly outcome?: 'COMMITTED' | 'NO_CHANGES' | null;
    readonly errorCode?: string | null;
    readonly repository?: string | null;
    readonly pullRequestNumber?: number | null;
    readonly pullRequestUrl?: string | null;
    readonly written?: number | null;
    readonly removed?: number | null;
    readonly unchanged?: number | null;
    readonly queuedAt?: string | null;
    readonly finishedAt?: string | null;
  };
  readonly relationships?: {
    readonly requestedBy?: { readonly data?: { readonly type: string; readonly id: string } | null };
  };
}

/** A push not yet final: the list reads again until none is. */
export const isLive = (push: Push): boolean =>
  push.attributes.status === 'QUEUED' || push.attributes.status === 'RUNNING';

/** How often the push list is read while a push is live. */
export const PUSH_POLL_MS = 3_000;

/** The list's next read: while a row is live, after `PUSH_POLL_MS`; else none. */
export const pushPollDelay = (pushes: readonly Push[] | undefined): number | false =>
  pushes?.some(isLive) === true ? PUSH_POLL_MS : false;

/**
 * The pull request link (C13): `pullRequestUrl` as the server derived it, never a GitHub answer's
 * `html_url`. It is shown as a link only when it is an `https` URL without credentials, query or
 * fragment whose path ends in this row's own `<owner>/<name>/pull/<number>`; anything else is no link.
 */
export function pullRequestHref(push: Push): string | null {
  const { pullRequestUrl, pullRequestNumber, repository } = push.attributes;
  if (
    typeof pullRequestUrl !== 'string' ||
    typeof repository !== 'string' ||
    typeof pullRequestNumber !== 'number' ||
    !Number.isInteger(pullRequestNumber) ||
    pullRequestNumber < 1
  ) {
    return null;
  }
  let url: URL;
  try {
    url = new URL(pullRequestUrl);
  } catch {
    return null;
  }
  const tail = `/${repository}/pull/${pullRequestNumber}`;
  if (
    url.protocol !== 'https:' ||
    url.username !== '' ||
    url.password !== '' ||
    url.search !== '' ||
    url.hash !== '' ||
    !/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(repository) ||
    !url.pathname.endsWith(tail)
  ) {
    return null;
  }
  return url.href;
}

/** The requester's display: the included user's email (`users`' display field), else its id. */
export function requesterOf(push: Push, included: readonly unknown[]): string {
  const ref = push.relationships?.requestedBy?.data;
  if (ref === undefined || ref === null) {
    return '';
  }
  const user = included.find(
    (
      entry,
    ): entry is { readonly type: string; readonly id: string; readonly attributes?: { readonly email?: unknown } } =>
      typeof entry === 'object' &&
      entry !== null &&
      (entry as { type?: unknown }).type === ref.type &&
      (entry as { id?: unknown }).id === ref.id,
  );
  const email = user?.attributes?.email;
  return typeof email === 'string' && email !== '' ? email : ref.id;
}

/** A `job-runs` row of the drift job (p3/01 C8, C10). */
export interface DriftRun {
  readonly id: string;
  readonly attributes: {
    readonly status: string;
    readonly errorCode?: string | null;
    readonly errorDetail?: string | null;
    readonly finishedAt?: string | null;
    readonly output?: unknown;
  };
}

export const RUN_STATUS_KEYS: Readonly<Record<string, string>> = {
  QUEUED: 'core.configGit.runQueued',
  RUNNING: 'core.configGit.runRunning',
  SUCCEEDED: 'core.configGit.runSucceeded',
  FAILED: 'core.configGit.runFailed',
  SKIPPED: 'core.configGit.runSkipped',
  CANCELLED: 'core.configGit.runCancelled',
};

/** A drift run's output (C9; kn-protocol `config-git-drift-output.v1`). */
export type DriftOutput =
  | { readonly configured: false }
  | {
      readonly configured: true;
      readonly inSync: boolean;
      readonly environment: string;
      readonly repository: string;
      readonly baseBranch: string;
      readonly commit: string;
      readonly written: number;
      readonly removed: number;
      readonly unchanged: number;
    };

const count = (value: unknown): value is number => Number.isInteger(value) && (value as number) >= 0;

/** The output as its schema shapes it, or null for anything else. */
export function driftOf(output: unknown): DriftOutput | null {
  if (typeof output !== 'object' || output === null) {
    return null;
  }
  const o = output as Readonly<Record<string, unknown>>;
  if (o.configured === false) {
    return { configured: false };
  }
  if (
    o.configured !== true ||
    typeof o.inSync !== 'boolean' ||
    typeof o.environment !== 'string' ||
    typeof o.repository !== 'string' ||
    typeof o.baseBranch !== 'string' ||
    typeof o.commit !== 'string' ||
    !/^[0-9a-f]{40}$/.test(o.commit) ||
    !count(o.written) ||
    !count(o.removed) ||
    !count(o.unchanged)
  ) {
    return null;
  }
  return {
    configured: true,
    inSync: o.inSync,
    environment: o.environment,
    repository: o.repository,
    baseBranch: o.baseBranch,
    commit: o.commit,
    written: o.written,
    removed: o.removed,
    unchanged: o.unchanged,
  };
}
