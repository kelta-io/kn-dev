import type { JsonApiResource } from '@kn/sdk';
import { screen } from '@testing-library/react';
import { StrictMode } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { type ApiRequest, apiError, jsonApi } from '../../../../src/testing/shell.tsx';
import { renderPart } from '../testing.tsx';
import { connectorTestAction } from './actions.ts';
import { ConnectorTestDialog, selfTest } from './connectorTest.tsx';

const ID = '019a4b2c-3d4e-7f50-8a61-0000000000c9';
const CONNECTOR: JsonApiResource = {
  type: 'connectors',
  id: ID,
  attributes: { name: 'screening', displayName: 'Screening vendor', kind: 'api', enabled: true },
  links: { self: `/acme-co/api/connectors/${ID}` },
};

const answer = (attributes: Record<string, unknown>) =>
  jsonApi(201, { data: { type: 'connector-tests', id: 'x', attributes } });

function setup(handler: (request: ApiRequest) => Response) {
  const posts: ApiRequest[] = [];
  const close = vi.fn();
  const view = renderPart(
    <StrictMode>
      <ConnectorTestDialog collection="connectors" record={CONNECTOR} close={close} />
    </StrictMode>,
    {
      api: {
        'POST /api/connector-tests': (request) => {
          posts.push(request);
          return handler(request);
        },
      },
    },
  );
  return { ...view, posts, close };
}

describe('core.connectors.test (spec p10/16 R38)', () => {
  it('posts nothing on mount or cancel', async () => {
    const { user, posts, close } = setup(() =>
      answer({ credential: 'PASSED', operation: 'PASSED', inbound: 'PASSED' }),
    );
    expect(screen.getByTestId('connector-test-dialog')).toHaveTextContent('Self-test Screening vendor');
    await user.click(screen.getByTestId('connector-test-close'));
    expect(close).toHaveBeenCalledOnce();
    expect(posts).toEqual([]);
  });

  it('one confirm posts one connector-tests resource naming the connector and shows each part', async () => {
    const { user, posts } = setup(() =>
      answer({ credential: 'PASSED', operation: 'SKIPPED', inbound: 'SIGNATURE_REJECTED' }),
    );
    await user.dblClick(screen.getByTestId('connector-test-confirm'));
    await screen.findByTestId('connector-test-result');
    expect(posts).toHaveLength(1);
    expect(posts[0]?.body).toEqual({ data: { type: 'connector-tests', attributes: { connector: 'screening' } } });
    expect(screen.getByTestId('connector-test-credential')).toHaveAttribute('data-value', 'PASSED');
    expect(screen.getByTestId('connector-test-operation')).toHaveTextContent('Skipped');
    expect(screen.getByTestId('connector-test-inbound')).toHaveTextContent('FailedSIGNATURE_REJECTED');
  });

  it('an answer that is not closed words is no result and nothing is echoed', async () => {
    expect(selfTest({ credential: 'PASSED', operation: 'PASSED', inbound: 'echoed canary secret' })).toBeNull();
    expect(selfTest({ credential: 'PASSED', operation: 'PASSED' })).toBeNull();
    const { user } = setup(() => answer({ credential: 'PASSED', operation: 'PASSED', inbound: 'canary secret' }));
    await user.click(screen.getByTestId('connector-test-confirm'));
    expect(await screen.findByTestId('error-message')).toHaveTextContent('could not be confirmed');
    expect(document.body).not.toHaveTextContent('canary secret');
  });

  it.each([
    [429, 'TOO_SOON', 'tested a moment ago'],
    [404, 'NOT_FOUND', 'no longer exists'],
    [403, 'FORBIDDEN', 'cannot test this connector'],
    [503, 'UNAVAILABLE', 'could not be confirmed'],
  ])('a %i refusal shows its own message and no server detail', async (status, code, message) => {
    const { user } = setup(() => apiError(status, code, 'private canary-secret'));
    await user.click(screen.getByTestId('connector-test-confirm'));
    expect(await screen.findByTestId('error-message')).toHaveTextContent(message);
    expect(document.body).not.toHaveTextContent('canary-secret');
  });

  it('is offered to MANAGE_CONNECTORS holders only', () => {
    for (const held of [true, false]) {
      expect(
        connectorTestAction.visible?.({
          collection: 'connectors',
          record: CONNECTOR,
          permissions: {
            systemPermissions: { MANAGE_CONNECTORS: held },
            objectPermissions: {},
            fieldPermissions: {},
          },
        }),
      ).toBe(held);
    }
  });
});
