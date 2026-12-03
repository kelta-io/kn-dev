// The record page follows approval events (kn-dev spec p3/12 C4). A frame names a row, never its
// data (spec p2/02 C2), so it is matched by id or bounded. While the record carries `meta.approval`,
// the page holds `approval-requests` and `approval-assignments`:
// - with a pending request, a frame naming `pending.request` (requests) or `pending.assignment`
//   (assignments) reloads the record, and its timeline with it (spec p2/30 C12 keys the timeline
//   under the record); every decision changes the request, so another approver's matches too;
// - with nothing pending, an `approval-requests` `CREATED` frame, which may be any record's, reloads
//   at most once per `ui.realtime.min-refetch-ms`, only while the document is visible (once on
//   becoming visible if a frame came meanwhile).
// A `resync` of either collection may hide a matching frame: it reloads through the same bound.
// The record's own events reload it as on any record page (spec p2/02 S2).
import { type ApprovalState, approvalState, useDetailRecord } from '@kn/blocks';
import { recordKeys, useApi } from '@kn/sdk/react';
import { useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useEffect, useLayoutEffect, useRef } from 'react';
import { type CollectionFrames, useCollectionFrames } from '../realtime/provider.tsx';
import { useShell } from '../shell/context.tsx';
import { minRefetchMs, RefetchThrottle } from '../shell/refetch.ts';

export const APPROVAL_REQUESTS = 'approval-requests';
export const APPROVAL_ASSIGNMENTS = 'approval-assignments';

/** What a window of frames asks of the page: nothing, a reload now, or a bounded reload. */
export function approvalFrameAction(
  state: ApprovalState,
  collection: typeof APPROVAL_REQUESTS | typeof APPROVAL_ASSIGNMENTS,
  frames: CollectionFrames,
): 'none' | 'reload' | 'bounded' {
  if (frames.kind === 'stale') {
    return 'bounded';
  }
  const { pending } = state;
  if (pending !== null) {
    const id = collection === APPROVAL_REQUESTS ? pending.request : pending.assignment;
    return id !== undefined && frames.changes.some((change) => change.recordId === id) ? 'reload' : 'none';
  }
  return collection === APPROVAL_REQUESTS && frames.changes.some((change) => change.changeType === 'CREATED')
    ? 'bounded'
    : 'none';
}

function Following({
  collection,
  id,
  state,
}: {
  readonly collection: string;
  readonly id: string;
  readonly state: ApprovalState;
}): null {
  const client = useApi();
  const queries = useQueryClient();
  const { settings } = useShell();
  const interval = useRef(minRefetchMs(settings));
  useLayoutEffect(() => {
    interval.current = minRefetchMs(settings);
  }, [settings]);
  const latest = useRef(state);
  useLayoutEffect(() => {
    latest.current = state;
  }, [state]);
  const throttle = useRef<RefetchThrottle | null>(null);

  useEffect(() => {
    const reload = (): void => {
      void queries.invalidateQueries({ queryKey: recordKeys.one(client.slug, collection, id) });
    };
    const gate = new RefetchThrottle(reload, () => interval.current);
    // The page's own load is the last read.
    gate.noteRead();
    throttle.current = gate;
    const visibility = (): void => gate.visibilityChanged();
    document.addEventListener('visibilitychange', visibility);
    return () => {
      document.removeEventListener('visibilitychange', visibility);
      gate.stop();
      if (throttle.current === gate) {
        throttle.current = null;
      }
    };
  }, [client, queries, collection, id]);

  const hear =
    (source: typeof APPROVAL_REQUESTS | typeof APPROVAL_ASSIGNMENTS) =>
    (frames: CollectionFrames): void => {
      const gate = throttle.current;
      switch (approvalFrameAction(latest.current, source, frames)) {
        case 'reload':
          void queries.invalidateQueries({ queryKey: recordKeys.one(client.slug, collection, id) });
          gate?.noteRead();
          return;
        case 'bounded':
          gate?.request();
          return;
        case 'none':
          return;
      }
    };
  useCollectionFrames(APPROVAL_REQUESTS, hear(APPROVAL_REQUESTS));
  useCollectionFrames(APPROVAL_ASSIGNMENTS, hear(APPROVAL_ASSIGNMENTS));
  return null;
}

/**
 * Follows the approval events of the record `id` of `collection` while its record page is mounted.
 * It only observes the page's own record query, so it adds no request; a record without
 * `meta.approval`, or a page whose assigned view reads the record through the core, holds nothing.
 */
export function ApprovalEvents({ collection, id }: { readonly collection: string; readonly id: string }): ReactNode {
  const { record } = useDetailRecord(collection, id, { observe: true });
  const state = record.data === undefined ? null : approvalState(record.data.record);
  return state === null ? null : <Following collection={collection} id={id} state={state} />;
}
