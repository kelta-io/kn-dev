// `kn.email-test-send` (kn-dev spec p5/12 C14, test map).
import { act, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { type ApiHandler, type ApiRequest, jsonApi } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { EmailTestSend, POLL_LIMIT_MS, POLL_MS } from './EmailTestSend.tsx';

const ADMIN = { VIEW_SETUP: true, SEND_EMAIL: true, VIEW_EMAIL_LOG: true };
const ID = '0190a000-0000-7000-8000-000000000a01';
const PATH = `/api/notify/email-messages/${ID}`;
const BODY_CANARY = 'Rendered body canary 7f3e';

const message = (attributes: Record<string, unknown>) =>
  jsonApi(200, {
    data: {
      type: 'email-messages',
      id: ID,
      attributes: { subject: BODY_CANARY, ...attributes },
      links: { self: `/acme-co${PATH}` },
    },
  });

function setup(
  options: { readonly system?: Record<string, boolean>; readonly routes?: Record<string, ApiHandler> } = {},
) {
  return renderBlock(
    EmailTestSend,
    {},
    {
      system: options.system ?? ADMIN,
      api: {
        'GET /api/me': () =>
          jsonApi(200, { data: { type: 'users', id: 'u1', attributes: { email: 'admin@example.com' } } }),
        'POST /api/notify/email-messages': () =>
          jsonApi(201, { data: { type: 'email-messages', id: ID, attributes: { status: 'QUEUED', relay: null } } }),
        [`GET ${PATH}`]: () => message({ status: 'QUEUED', relay: null, lastError: null }),
        ...options.routes,
      },
    },
  );
}

const reads = (requests: readonly ApiRequest[]) =>
  requests.filter((request) => request.method === 'GET' && request.path === PATH);

async function send(user: { click(element: Element): Promise<void> }): Promise<void> {
  await waitFor(() => expect(screen.getByTestId('email-test-send-recipient')).toHaveValue('admin@example.com'));
  await user.click(screen.getByTestId('email-test-send-button'));
}

afterEach(() => {
  vi.useRealTimers();
});

describe('kn.email-test-send', () => {
  it('polls_until_final', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let status = 'SENDING';
    const { requests, user } = setup({
      routes: {
        [`GET ${PATH}`]: () => message({ status, relay: status === 'SENT' ? 'tenant' : null, lastError: null }),
      },
    });
    await send(user);
    const post = requests.find((request) => request.method === 'POST');
    expect(post?.body).toEqual({
      data: { type: 'email-messages', attributes: { to: 'admin@example.com', templateKey: 'notify.relay_test' } },
    });
    await act(() => vi.advanceTimersByTimeAsync(POLL_MS + 10));
    await waitFor(() => expect(reads(requests).length).toBe(1));
    expect(reads(requests)[0]?.query.get('fields[email-messages]')).toBe('status,relay,lastError');
    status = 'SENT';
    await act(() => vi.advanceTimersByTimeAsync(POLL_MS + 10));
    await waitFor(() => expect(screen.getByRole('status')).toHaveTextContent('SENT'));
    expect(screen.getByRole('status')).toHaveTextContent('tenant');
    const final = reads(requests).length;
    await act(() => vi.advanceTimersByTimeAsync(POLL_MS * 3));
    expect(reads(requests).length).toBe(final);
  });

  it('stops_after_30s', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { requests, user } = setup();
    await send(user);
    await act(() => vi.advanceTimersByTimeAsync(POLL_LIMIT_MS + POLL_MS * 2));
    await waitFor(() => expect(screen.getByRole('status')).toHaveTextContent('Still not delivered'));
    const count = reads(requests).length;
    expect(count).toBeLessThanOrEqual(POLL_LIMIT_MS / POLL_MS + 1);
    await act(() => vi.advanceTimersByTimeAsync(POLL_MS * 5));
    expect(reads(requests).length).toBe(count);
  });

  it('hides_send_without_send_email', async () => {
    setup({ system: { VIEW_SETUP: true, VIEW_EMAIL_LOG: true } });
    await waitFor(() => expect(screen.getByTestId('email-test-send-recipient')).toHaveValue('admin@example.com'));
    expect(screen.queryByTestId('email-test-send-button')).toBeNull();
  });

  it('shows_queued_without_view_email_log', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { requests, user } = setup({ system: { VIEW_SETUP: true, SEND_EMAIL: true } });
    await send(user);
    await waitFor(() => expect(screen.getByRole('status')).toHaveTextContent('Queued'));
    await act(() => vi.advanceTimersByTimeAsync(POLL_MS * 3));
    expect(reads(requests)).toHaveLength(0);
  });

  it('shows_only_the_code_of_last_error', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { user } = setup({
      routes: {
        [`GET ${PATH}`]: () =>
          message({ status: 'FAILED', relay: 'tenant', lastError: 'RELAY_AUTH_REJECTED: the relay refused the login' }),
      },
    });
    await send(user);
    await act(() => vi.advanceTimersByTimeAsync(POLL_MS + 10));
    await waitFor(() => expect(screen.getByTestId('email-test-send-code')).toHaveTextContent('RELAY_AUTH_REJECTED'));
    expect(screen.getByRole('status')).toHaveTextContent('FAILED');
    expect(document.body.textContent).not.toContain('refused the login');
    expect(document.body.textContent).not.toContain(BODY_CANARY);
  });
});
