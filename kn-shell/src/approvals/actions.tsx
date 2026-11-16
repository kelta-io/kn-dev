// The approval record actions as `kn.record-detail` takes them (kn-dev spec p3/12 C2): `visible` is
// synchronous over the record's `meta.approval`, in the main chunk; the dialog is a lazy chunk,
// loaded when the user picks the action.
import type { RecordAction, RecordActionProps } from '@kn/blocks';
import { type ComponentType, lazy, type ReactNode, Suspense } from 'react';
import { lazyWithReload } from '../boot/chunk.ts';
import { APPROVAL_COPY, type ApprovalKind, approvalVisible } from './kinds.ts';

const LazyApprovalDialog = lazy(
  lazyWithReload(async () => ({ default: (await import('./ApprovalDialog.tsx')).ApprovalDialog })),
);

function ApprovalActionDialog({ kind, ...props }: RecordActionProps & { readonly kind: ApprovalKind }): ReactNode {
  return (
    <Suspense fallback={null}>
      <LazyApprovalDialog kind={kind} {...props} />
    </Suspense>
  );
}

function SubmitDialog(props: RecordActionProps): ReactNode {
  return <ApprovalActionDialog kind="submit" {...props} />;
}

function ApproveDialog(props: RecordActionProps): ReactNode {
  return <ApprovalActionDialog kind="approve" {...props} />;
}

function RejectDialog(props: RecordActionProps): ReactNode {
  return <ApprovalActionDialog kind="reject" {...props} />;
}

function RecallDialog(props: RecordActionProps): ReactNode {
  return <ApprovalActionDialog kind="recall" {...props} />;
}

function CancelDialog(props: RecordActionProps): ReactNode {
  return <ApprovalActionDialog kind="cancel" {...props} />;
}

const DIALOGS: Readonly<Record<ApprovalKind, ComponentType<RecordActionProps>>> = {
  submit: SubmitDialog,
  approve: ApproveDialog,
  reject: RejectDialog,
  recall: RecallDialog,
  cancel: CancelDialog,
};

/** The record action `core.approvals.<kind>`. */
export function approvalAction(kind: ApprovalKind): RecordAction {
  return {
    key: `core.approvals.${kind}`,
    labelKey: APPROVAL_COPY[kind].label,
    visible: approvalVisible(kind),
    Dialog: DIALOGS[kind],
  };
}
