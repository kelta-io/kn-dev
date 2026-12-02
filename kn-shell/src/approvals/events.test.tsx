// The record page follows approval events (kn-dev spec p3/12 C4).
import { act, screen, waitFor } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { RecordChanged } from '../realtime/client.ts';
import { RealtimeRegistryProvider, Registry } from '../realtime/provider.tsx';
import {
  APPROVAL_COPY_EN,
  APPROVAL_ROUTES,
  approvalApi,
  NOTHING_PENDING,
  PENDING,
  RECORD,
} from '../testing/approvals.ts';
import { type ApiRequest, renderShell } from '../testing/shell.tsx';
import { APPROVAL_ASSIGNMENTS, APPROVAL_REQUESTS } from './events.tsx';

const INTERVAL = 5000;

const change = (collection: string, recordId: string, changeType: RecordChanged['changeType']): RecordChanged => ({
  type: 'record.changed',
  collection,
  changeType,
  recordId,
  timestamp: '2026-11-09T10:15:30.123Z',
});

let visibility: DocumentVisibilityState = 'visible';

function setVisibility(state: DocumentVisibilityState): void {
  visibility = state;
  act(() => {
    document.dispatchEvent(new Event('visibilitychange'));
  });
}

afterEach(() => {
  vi.useRealTimers();
  visibility = 'visible';
});

async function renderRecord(approval: unknown) {
  Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => visibility });
  const registry = new Registry();
  const shell = renderShell(RECORD, {
    rows: APPROVAL_ROUTES,
    api: approvalApi(approval),
    messages: APPROVAL_COPY_EN,
    settings: { 'ui.realtime.min-refetch-ms': INTERVAL },
    wrap: (children: ReactNode) => (
      <RealtimeRegistryProvider registry={registry} watch={false}>
        {children}
      </RealtimeRegistryProvider>
    ),
  });
  await screen.findByTestId('field-values');
  const reads = (): number => shell.requests.filter((request: ApiRequest) => request.path === '/api/events/e1').length;
  const frame = (collection: string, recordId: string, changeType: RecordChanged['changeType'] = 'UPDATED') =>
    act(() => registry.dispatch(collection, { kind: 'changed', changes: [change(collection, recordId, changeType)] }));
  return { shell, registry, reads, frame };
}

/** Lets the timers and the reload they start run. */
const elapse = (ms: number) =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });

describe('approval events on the record page (kn-dev spec p3/12 C4)', () => {
  it('following adds no read: the page loads the record once', async () => {
    const { reads } = await renderRecord(PENDING);
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    expect(reads()).toBe(1);
  });

  it('a frame naming the pending request or assignment reloads the record', async () => {
    const { reads, frame } = await renderRecord(PENDING);
    const first = reads();

    frame(APPROVAL_REQUESTS, 'r1');
    await waitFor(() => expect(reads()).toBe(first + 1));

    frame(APPROVAL_ASSIGNMENTS, 'a1');
    await waitFor(() => expect(reads()).toBe(first + 2));

    // Another request, another assignment, a created request: not this record's.
    frame(APPROVAL_REQUESTS, 'r2');
    frame(APPROVAL_ASSIGNMENTS, 'a2');
    frame(APPROVAL_REQUESTS, 'r3', 'CREATED');
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    expect(reads()).toBe(first + 2);
  });

  it('with nothing pending a created request reloads at most once per interval, only while visible', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true, toFake: ['setTimeout', 'clearTimeout', 'Date'] });
    const { reads, frame } = await renderRecord(NOTHING_PENDING);
    const first = reads();

    // An update or another collection's frame says nothing about a new request.
    frame(APPROVAL_REQUESTS, 'r9', 'UPDATED');
    frame(APPROVAL_ASSIGNMENTS, 'a9', 'CREATED');
    await elapse(INTERVAL);
    expect(reads()).toBe(first);

    // The page load was the last read: frames inside the interval fold into one read at its end.
    frame(APPROVAL_REQUESTS, 'r1', 'CREATED');
    await elapse(0);
    expect(reads()).toBe(first + 1);
    frame(APPROVAL_REQUESTS, 'r2', 'CREATED');
    frame(APPROVAL_REQUESTS, 'r3', 'CREATED');
    await elapse(INTERVAL / 2);
    expect(reads()).toBe(first + 1);
    await elapse(INTERVAL / 2);
    await waitFor(() => expect(reads()).toBe(first + 2));

    // Hidden: nothing, however long; once on becoming visible.
    setVisibility('hidden');
    await elapse(INTERVAL * 2);
    frame(APPROVAL_REQUESTS, 'r4', 'CREATED');
    frame(APPROVAL_REQUESTS, 'r5', 'CREATED');
    await elapse(INTERVAL * 2);
    expect(reads()).toBe(first + 2);
    setVisibility('visible');
    await waitFor(() => expect(reads()).toBe(first + 3));
    await elapse(INTERVAL * 2);
    expect(reads()).toBe(first + 3);
  });

  it('a resync of an approval collection reloads within the bound', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true, toFake: ['setTimeout', 'clearTimeout', 'Date'] });
    const { registry, reads } = await renderRecord(PENDING);
    const first = reads();
    await elapse(INTERVAL);
    // A gap: the frame naming the request may be lost.
    act(() => registry.dispatch(APPROVAL_ASSIGNMENTS, { kind: 'stale' }));
    await elapse(0);
    await waitFor(() => expect(reads()).toBe(first + 1));
  });
});
