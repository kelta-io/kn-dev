// The five approval record actions (kn-dev spec p3/12 C2): what each may do, which write it sends
// and its copy. All copy is `ui-messages` rows of area `app` that kn-core seeds (spec p2/41 → Copy),
// so a tenant rewords it as data; the shell carries no English for them.
import { approvalState, type RecordAction } from '@kn/blocks';

export type ApprovalKind = 'submit' | 'approve' | 'reject' | 'recall' | 'cancel';

export const APPROVAL_KINDS: readonly ApprovalKind[] = ['submit', 'approve', 'reject', 'recall', 'cancel'];

export interface ApprovalCopy {
  /** The menu item, the dialog's title and its confirm button. */
  readonly label: string;
  /** The toast after the write. */
  readonly done: string;
  /** Recall and cancel ask first (C2): the dialog's question. */
  readonly question: string | null;
}

export const APPROVAL_COPY: Readonly<Record<ApprovalKind, ApprovalCopy>> = {
  submit: { label: 'core.approvals.submit', done: 'core.approvals.done.submit', question: null },
  approve: { label: 'core.approvals.approve', done: 'core.approvals.done.approve', question: null },
  reject: { label: 'core.approvals.reject', done: 'core.approvals.done.reject', question: null },
  recall: {
    label: 'core.approvals.recall',
    done: 'core.approvals.done.recall',
    question: 'core.approvals.recallQuestion',
  },
  cancel: {
    label: 'core.approvals.cancel',
    done: 'core.approvals.done.cancel',
    question: 'core.approvals.cancelQuestion',
  },
};

/** The comment's label and the refusals' messages (C2). */
export const APPROVAL_DIALOG_COPY = {
  comment: 'core.approvals.comment',
  notApplicable: 'core.approvals.error.notApplicable',
  approverUnavailable: 'core.approvals.error.approverUnavailable',
  changed: 'core.approvals.error.changed',
  outcomeRefused: 'core.approvals.error.outcomeRefused',
} as const;

/** Every `ui-messages` key the shell's approval code reads: kn-core seeds each (area `app`). */
export const APPROVAL_COPY_KEYS: readonly string[] = [
  ...APPROVAL_KINDS.flatMap((kind) => {
    const copy = APPROVAL_COPY[kind];
    return [copy.label, copy.done, ...(copy.question === null ? [] : [copy.question])];
  }),
  ...Object.values(APPROVAL_DIALOG_COPY),
];

/**
 * Whether the action shows, from the record's `meta.approval` alone (C1, D2): the server already
 * applied its rules (recall allowed, the approver's availability, the caller's rights).
 */
export function approvalVisible(kind: ApprovalKind): NonNullable<RecordAction['visible']> {
  return ({ record }) => {
    const state = approvalState(record);
    switch (kind) {
      case 'submit':
        return state?.submittable === true;
      case 'approve':
      case 'reject':
        return state?.pending?.assignment !== undefined;
      case 'recall':
        return state?.pending?.recallable === true;
      case 'cancel':
        return state?.pending?.cancellable === true;
    }
  };
}
