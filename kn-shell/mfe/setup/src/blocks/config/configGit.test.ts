import { ApiError } from '@kn/sdk';
import { describe, expect, it } from 'vitest';
import { SETUP_MESSAGES } from '../../i18n.ts';
import {
  CONNECTION,
  changesOf,
  connectionOf,
  credentialTypesOf,
  driftOf,
  isPushCode,
  mayWrite,
  PUSH_CODES,
  PUSH_POLL_MS,
  type Push,
  pullRequestHref,
  pushCodeSegment,
  pushPollDelay,
  requesterOf,
  saveBody,
  saveBranchOf,
  saveFailure,
  settingFailure,
  titleValid,
} from './configGit.ts';
import type { SettingsRead } from './settings.ts';

const read = (values: Record<string, unknown>, definitions: Record<string, Record<string, unknown>> = {}) =>
  ({
    settings: Object.entries(values).map(([key, value]) => ({
      id: key,
      attributes: { key, value, definition: definitions[key] ?? {} },
    })),
    overrides: new Map(),
  }) as SettingsRead;

const STORED = {
  'config.git.credential': 'config-repo',
  'config.git.branch': '',
  'config.git.path': '.',
  'config.git.environment': 'dev',
  'config.git.branch-prefix': 'kelta/save/',
  'config.git.allow-public-repository': false,
};

const error = (status: number, code: string, pointer?: string, meta?: Record<string, unknown>) =>
  new ApiError({
    kind: 'http',
    status,
    errors: [
      {
        status: String(status),
        code,
        detail: code,
        ...(pointer === undefined ? {} : { source: { pointer } }),
        ...(meta === undefined ? {} : { meta }),
      },
    ],
  });

const push = (attributes: Partial<Push['attributes']>): Push => ({
  id: 'p1',
  attributes: { status: 'SUCCEEDED', ...attributes },
});

describe('the connection', () => {
  it('reads the six settings, an unset credential as null', () => {
    expect(connectionOf(read(STORED))).toEqual({
      credential: 'config-repo',
      branch: '',
      path: '.',
      environment: 'dev',
      branchPrefix: 'kelta/save/',
      allowPublicRepository: false,
    });
    expect(connectionOf(read({ ...STORED, 'config.git.credential': null })).credential).toBeNull();
    expect(CONNECTION.map((setting) => setting.key)).toEqual(Object.keys(STORED));
  });

  it('a save writes only the changed settings, the credential first, not connected as null', () => {
    const stored = connectionOf(read(STORED));
    const changes = changesOf(stored, {
      credential: '',
      branch: 'main',
      path: '.',
      environment: 'dev',
      branchPrefix: 'kelta/save/',
      allowPublicRepository: true,
    });
    expect(changes.map((change) => [change.setting.key, change.value])).toEqual([
      ['config.git.credential', null],
      ['config.git.branch', 'main'],
      ['config.git.allow-public-repository', true],
    ]);
    expect(changesOf(stored, { ...stored, credential: 'config-repo' })).toEqual([]);
  });

  it("the save branch is the prefix and the environment; the picker's types come from the definition", () => {
    expect(saveBranchOf(connectionOf(read(STORED)))).toBe('kelta/save/dev');
    const definitions = {
      'config.git.credential': {
        writePermission: 'MANAGE_CREDENTIALS',
        schema: { 'x-kn-ref': { type: 'credentials', credentialTypes: ['github-token'] } },
      },
    };
    expect(credentialTypesOf(read(STORED, definitions))).toEqual(['github-token']);
    expect(credentialTypesOf(read(STORED))).toEqual([]);
    expect(mayWrite(read(STORED, definitions), 'config.git.credential', { MANAGE_CREDENTIALS: true })).toBe(true);
    expect(mayWrite(read(STORED, definitions), 'config.git.credential', { CUSTOMIZE_APPLICATION: true })).toBe(false);
    expect(mayWrite(read(STORED, definitions), 'config.git.branch', {})).toBe(true);
  });

  it('a refused value shows at its control; a refused write is the form error', () => {
    const branch = CONNECTION[1];
    if (branch === undefined) throw new Error('no branch setting');
    expect(settingFailure(error(400, 'pattern', '/data/attributes/value'), branch)).toEqual({
      field: 'branch',
      key: 'core.configGit.branchRefused',
    });
    expect(settingFailure(error(403, 'DESTRUCTIVE_NEEDS_SESSION'), branch)).toEqual({
      field: null,
      key: 'core.configGit.needsSession',
    });
    expect(settingFailure(error(403, 'FORBIDDEN'), branch).key).toBe('core.configGit.connectionDenied');
    expect(settingFailure(error(500, 'INTERNAL_ERROR'), branch).key).toBe('core.configGit.connectionError');
    expect(settingFailure(new Error('x'), branch).key).toBe('core.configGit.connectionError');
  });

  it("every setting's messages exist", () => {
    for (const setting of CONNECTION) {
      for (const key of [setting.labelKey, setting.hintKey, setting.refusedKey]) {
        expect(SETUP_MESSAGES, key).toHaveProperty([key]);
      }
    }
  });
});

describe('save to git', () => {
  it('a title is at most 200 characters on one line; blank sends no attributes', () => {
    expect(titleValid('')).toBe(true);
    expect(titleValid('x'.repeat(200))).toBe(true);
    expect(titleValid('x'.repeat(201))).toBe(false);
    expect(titleValid('a\nb')).toBe(false);
    expect(titleValid('a\rb')).toBe(false);
    expect(saveBody('')).toEqual({ data: { type: 'config-git-pushes' } });
    expect(saveBody('Add flows')).toEqual({ data: { type: 'config-git-pushes', attributes: { title: 'Add flows' } } });
  });

  it('maps each refusal to its own message', () => {
    expect(saveFailure(error(409, 'CONFIG_GIT_NOT_CONFIGURED')).key).toBe('core.configGit.notConfigured');
    expect(saveFailure(error(409, 'CONFIG_GIT_PUSH_IN_PROGRESS', undefined, { pushId: 'p9' }))).toMatchObject({
      key: 'core.configGit.inProgress',
      pushId: 'p9',
    });
    expect(saveFailure(error(403, 'FORBIDDEN')).key).toBe('core.configGit.exportDenied');
    expect(saveFailure(error(400, 'maxLength', '/data/attributes/title')).key).toBe('core.configGit.titleInvalid');
    expect(saveFailure(error(503, 'UNAVAILABLE')).key).toBe('core.configGit.saveError');
  });
});

describe('a push', () => {
  it('every code has a message; GIT_BRANCH_MOVED says to merge or close and delete the branch', () => {
    for (const code of PUSH_CODES) {
      expect(SETUP_MESSAGES, code).toHaveProperty([`core.configGit.code.${pushCodeSegment(code)}`]);
    }
    expect(SETUP_MESSAGES['core.configGit.code.git-branch-moved']).toMatch(/merge or close.*delete the save branch/);
    expect(isPushCode('GIT_BRANCH_MOVED')).toBe(true);
    expect(isPushCode('SOMETHING_ELSE')).toBe(false);
  });

  it('is read again while a push is queued or running, and not after', () => {
    expect(pushPollDelay(undefined)).toBe(false);
    expect(pushPollDelay([push({ status: 'SUCCEEDED' }), push({ status: 'FAILED' })])).toBe(false);
    expect(pushPollDelay([push({ status: 'QUEUED' })])).toBe(PUSH_POLL_MS);
    expect(pushPollDelay([push({ status: 'SUCCEEDED' }), push({ status: 'RUNNING' })])).toBe(PUSH_POLL_MS);
  });

  it("links only an https pullRequestUrl ending in the row's own repository and number", () => {
    const ok = { repository: 'acme/config', pullRequestNumber: 12 };
    expect(pullRequestHref(push({ ...ok, pullRequestUrl: 'https://github.com/acme/config/pull/12' }))).toBe(
      'https://github.com/acme/config/pull/12',
    );
    expect(pullRequestHref(push({ ...ok, pullRequestUrl: 'https://git.example.com/acme/config/pull/12' }))).toBe(
      'https://git.example.com/acme/config/pull/12',
    );
    for (const url of [
      'http://github.com/acme/config/pull/12',
      'javascript:alert(1)//acme/config/pull/12',
      'https://github.com/acme/other/pull/12',
      'https://github.com/acme/config/pull/13',
      'https://github.com/acme/config/pull/12?x=1',
      'https://github.com/acme/config/pull/12#x',
      'https://user:pass@github.com/acme/config/pull/12',
      'not a url',
    ]) {
      expect(pullRequestHref(push({ ...ok, pullRequestUrl: url })), url).toBeNull();
    }
    expect(
      pullRequestHref(push({ repository: 'acme/config', pullRequestUrl: 'https://github.com/acme/config/pull/12' })),
    ).toBeNull();
    expect(pullRequestHref(push({ ...ok, pullRequestUrl: null }))).toBeNull();
  });

  it("names the requester by the included user's email, else by id", () => {
    const row: Push = {
      ...push({}),
      relationships: { requestedBy: { data: { type: 'users', id: 'u1' } } },
    };
    expect(requesterOf(row, [{ type: 'users', id: 'u1', attributes: { email: 'ada@example.com' } }])).toBe(
      'ada@example.com',
    );
    expect(requesterOf(row, [])).toBe('u1');
    expect(requesterOf(push({}), [])).toBe('');
  });
});

describe('a drift run', () => {
  const COMMIT = 'a'.repeat(40);
  it('reads its output as the schema shapes it', () => {
    expect(driftOf({ configured: false })).toEqual({ configured: false });
    const output = {
      configured: true,
      inSync: false,
      environment: 'dev',
      repository: 'acme/config',
      baseBranch: 'main',
      commit: COMMIT,
      written: 1,
      removed: 0,
      unchanged: 7,
    };
    expect(driftOf(output)).toEqual(output);
    expect(driftOf({ ...output, written: -1 })).toBeNull();
    expect(driftOf({ ...output, commit: 'x' })).toBeNull();
    expect(driftOf(null)).toBeNull();
    expect(driftOf('x')).toBeNull();
  });
});
