// The one write each approval action sends (kn-dev spec p3/12 C2; spec p3/11's resources), and what
// a refusal shows. Plain JSON:API documents: no RPC.
import { approvalState } from '@kn/blocks';
import { type ApiPath, classifyError, isApiError, type JsonApiResource } from '@kn/sdk';
import { APPROVAL_DIALOG_COPY, type ApprovalKind } from './kinds.ts';

export interface ApprovalWrite {
  readonly method: 'post' | 'patch';
  readonly path: ApiPath;
  readonly body: { readonly data: Readonly<Record<string, unknown>> };
}

const STATUS: Readonly<Record<Exclude<ApprovalKind, 'submit'>, string>> = {
  approve: 'APPROVED',
  reject: 'REJECTED',
  recall: 'RECALLED',
  cancel: 'CANCELLED',
};

/** A comment the user typed, or nothing: a blank comment is not sent. */
function commentOf(name: string, comment: string): Readonly<Record<string, string>> {
  return comment.trim() === '' ? {} : { [name]: comment };
}

/**
 * The document `kind` sends for `record` of `collection`; null when the record no longer offers it
 * (its `meta.approval` lost the request or the assignment the write names).
 *
 * - submit: `POST /api/approval-requests`, relationship `record`, attribute `comment`, no
 *   `process` (spec p3/11 C3 takes the first that applies);
 * - approve, reject: `PATCH /api/approval-assignments/{assignment}`, `status` and `comment`;
 * - recall, cancel: `PATCH /api/approval-requests/{request}`, `status` and `completionComment`.
 */
export function approvalWrite(
  kind: ApprovalKind,
  collection: string,
  record: JsonApiResource,
  comment: string,
): ApprovalWrite | null {
  if (kind === 'submit') {
    return {
      method: 'post',
      path: '/api/approval-requests',
      body: {
        data: {
          type: 'approval-requests',
          attributes: commentOf('comment', comment),
          relationships: { record: { data: { type: collection, id: record.id } } },
        },
      },
    };
  }
  const pending = approvalState(record)?.pending ?? null;
  if (kind === 'approve' || kind === 'reject') {
    const assignment = pending?.assignment;
    if (assignment === undefined) {
      return null;
    }
    return {
      method: 'patch',
      path: `/api/approval-assignments/${encodeURIComponent(assignment)}`,
      body: {
        data: {
          type: 'approval-assignments',
          id: assignment,
          attributes: { status: STATUS[kind], ...commentOf('comment', comment) },
        },
      },
    };
  }
  if (pending === null) {
    return null;
  }
  return {
    method: 'patch',
    path: `/api/approval-requests/${encodeURIComponent(pending.request)}`,
    body: {
      data: {
        type: 'approval-requests',
        id: pending.request,
        attributes: { status: STATUS[kind], ...commentOf('completionComment', comment) },
      },
    },
  };
}

/** What the dialog shows for a refusal: its own message for C2's codes, else the generic error. */
export type ApprovalRefusal =
  | {
      readonly kind: 'known';
      readonly key: string;
      readonly values: Readonly<Record<string, string>>;
      /** The approval moved on: the record reloads (C2). */
      readonly reload: boolean;
      readonly requestId: string | null;
    }
  | {
      readonly kind: 'generic';
      readonly busy: boolean;
      readonly detail: string | null;
      readonly requestId: string | null;
    };

export function approvalRefusal(error: unknown): ApprovalRefusal {
  const requestId = isApiError(error) ? error.requestId : null;
  const known = (key: string, values: Readonly<Record<string, string>> = {}, reload = false): ApprovalRefusal => ({
    kind: 'known',
    key,
    values,
    reload,
    requestId,
  });
  switch (isApiError(error) ? error.code : null) {
    case 'APPROVAL_NOT_APPLICABLE':
      return known(APPROVAL_DIALOG_COPY.notApplicable);
    case 'APPROVER_UNAVAILABLE': {
      const step = isApiError(error) ? error.errors[0]?.meta?.step : undefined;
      return known(APPROVAL_DIALOG_COPY.approverUnavailable, { step: typeof step === 'string' ? step : '' });
    }
    case 'APPROVAL_PENDING':
    case 'APPROVAL_NOT_PENDING':
      return known(APPROVAL_DIALOG_COPY.changed, {}, true);
    case 'APPROVAL_OUTCOME_REFUSED':
      return known(APPROVAL_DIALOG_COPY.outcomeRefused);
    default:
      return {
        kind: 'generic',
        busy: classifyError(error) === 'busy',
        detail: isApiError(error) ? error.detail : null,
        requestId,
      };
  }
}
