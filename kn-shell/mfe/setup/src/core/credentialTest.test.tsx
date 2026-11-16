import type { JsonApiResource } from '@kn/sdk';
import { screen, waitFor } from '@testing-library/react';
import { StrictMode } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { type ApiRequest, apiError, jsonApi } from '../../../../src/testing/shell.tsx';
import { renderPart } from '../testing.tsx';
import { credentialTestAction } from './actions.ts';
import { CredentialTestRecordDialog } from './credentialTest.tsx';

const ID = '019a4b2c-3d4e-7f50-8a61-0000000000c1';
const CREDENTIAL: JsonApiResource = {
  type: 'credentials',
  id: ID,
  attributes: {
    name: 'config-repo',
    displayName: 'Config repository',
    credentialType: 'github-token',
    secretSet: true,
  },
  links: { self: `/acme-co/api/credentials/${ID}` },
};

const tested = (status: string, code: string, extra: Record<string, unknown> = {}) =>
  jsonApi(201, {
    data: {
      type: 'credential-tests',
      id: '019a4b2c-3d4e-7f50-8a61-0000000000d1',
      attributes: { status, code, httpStatus: null, durationMs: 12, testedAt: '2026-11-08T12:00:01Z', ...extra },
      relationships: { credential: { data: { type: 'credentials', id: ID } } },
      links: { self: '/acme-co/api/credential-tests/019a4b2c-3d4e-7f50-8a61-0000000000d1' },
    },
  });

function setup(handler: (request: ApiRequest) => Response, record: JsonApiResource = CREDENTIAL) {
  const posts: ApiRequest[] = [];
  const close = vi.fn();
  const path =
    record.type === 'platform-credentials' ? '/api/admin/platform-credential-tests' : '/api/credential-tests';
  const view = renderPart(
    <StrictMode>
      <CredentialTestRecordDialog collection={record.type} record={record} close={close} />
    </StrictMode>,
    {
      api: {
        [`POST ${path}`]: (request) => {
          posts.push(request);
          return handler(request);
        },
      },
    },
  );
  return { ...view, posts, close };
}

describe('core.credentials.test', () => {
  it('posts nothing on mount or cancel', async () => {
    const { user, posts, close } = setup(() => tested('PASSED', 'OK'));
    expect(screen.getByTestId('credential-test-dialog')).toHaveTextContent('Test Config repository');
    expect(screen.getByTestId('credential-test-dialog')).toHaveTextContent('The secret is never shown');
    await user.click(screen.getByTestId('credential-test-close'));
    expect(close).toHaveBeenCalledOnce();
    expect(posts).toEqual([]);
  });

  it('one confirm posts one credential-tests resource with the credential relationship, then shows status and code', async () => {
    const { user, posts } = setup(() => tested('PASSED', 'OK'));
    await user.dblClick(screen.getByTestId('credential-test-confirm'));
    const result = await screen.findByTestId('credential-test-result');
    expect(posts).toHaveLength(1);
    expect(posts[0]?.body).toEqual({
      data: { type: 'credential-tests', relationships: { credential: { data: { type: 'credentials', id: ID } } } },
    });
    expect(result).toHaveAttribute('role', 'status');
    expect(result).toHaveAttribute('data-status', 'PASSED');
    expect(result).toHaveTextContent('Passed');
    expect(result).toHaveTextContent('OK');
    expect(result).toHaveTextContent('The destination accepted the secret.');
    expect(screen.queryByTestId('credential-test-confirm')).not.toBeInTheDocument();
  });

  it('a failed test shows its code, and an unknown answer is no result', async () => {
    const failed = setup(() => tested('FAILED', 'SECRET_MISSING'));
    await failed.user.click(screen.getByTestId('credential-test-confirm'));
    expect(await screen.findByTestId('credential-test-result')).toHaveTextContent(
      'FailedSECRET_MISSINGNo secret is set; nothing was sent.',
    );
    failed.unmount();
    const odd = setup(() => tested('FAILED', 'echoed canary-secret'));
    await odd.user.click(screen.getByTestId('credential-test-confirm'));
    expect(await screen.findByTestId('error-message')).toHaveTextContent('The test result could not be confirmed.');
    expect(document.body).not.toHaveTextContent('canary-secret');
  });

  it('a test inside the cooldown says when to try again; no server detail is shown', async () => {
    const { user } = setup(() =>
      jsonApi(
        429,
        { errors: [{ status: '429', code: 'CREDENTIAL_TEST_TOO_SOON', detail: 'private canary-secret' }] },
        { 'Retry-After': '7' },
      ),
    );
    await user.click(screen.getByTestId('credential-test-confirm'));
    expect(await screen.findByTestId('error-message')).toHaveTextContent('Try again in 7 s.');
    expect(document.body).not.toHaveTextContent('canary-secret');
    expect(screen.queryByTestId('credential-test-confirm')).not.toBeInTheDocument();
  });

  it.each([
    [422, 'CREDENTIAL_TYPE_NOT_TESTABLE', 'This credential type has no test.'],
    [404, 'NOT_FOUND', 'This credential no longer exists.'],
    [403, 'FORBIDDEN', 'Your account cannot test this credential.'],
    [503, 'UNAVAILABLE', 'The test result could not be confirmed.'],
  ])('a %i %s refusal shows its own message', async (status, code, message) => {
    const { user } = setup(() => apiError(status, code, 'private canary-secret'));
    await user.click(screen.getByTestId('credential-test-confirm'));
    expect(await screen.findByTestId('error-message')).toHaveTextContent(message);
    expect(document.body).not.toHaveTextContent('canary-secret');
  });

  it('a platform credential is tested through the platform tests', async () => {
    const record = { ...CREDENTIAL, type: 'platform-credentials' };
    const { user, posts } = setup(() => tested('PASSED', 'OK'), record);
    await user.click(screen.getByTestId('credential-test-confirm'));
    await waitFor(() => expect(posts).toHaveLength(1));
    expect(posts[0]?.body).toEqual({
      data: {
        type: 'platform-credential-tests',
        relationships: { credential: { data: { type: 'platform-credentials', id: ID } } },
      },
    });
  });

  it('is offered to MANAGE_CREDENTIALS holders only', () => {
    for (const held of [true, false]) {
      expect(
        credentialTestAction.visible?.({
          collection: 'credentials',
          record: CREDENTIAL,
          permissions: {
            systemPermissions: { MANAGE_CREDENTIALS: held, VIEW_CREDENTIALS: true, MODIFY_ALL_DATA: true },
            objectPermissions: {},
            fieldPermissions: {},
          },
        }),
      ).toBe(held);
    }
  });
});
