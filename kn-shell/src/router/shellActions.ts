// The shell's own record actions (kn-dev spec p3/12 C2; spec p2/33 R20): in the blocks provider on
// every page, so any route's `actions` may name them, an app route's included. A bundle's actions
// come with the route that names them (`recordActions.tsx`). `scripts/catalog.mjs` reads the keys
// of this table: each needs a descriptor with the placement `record-action` (S1). The bulk-job
// actions (kn-dev spec p6/09 C17) are the seeded page `core.bulk-jobs.detail`'s.
import type { RecordAction } from '@kn/blocks';
import { approvalAction } from '../approvals/actions.tsx';
import { bulkJobCancelAction, bulkJobDownloadAction } from '../bulkJobs/actions.ts';

export const SHELL_RECORD_ACTIONS: Readonly<Record<string, RecordAction>> = {
  'core.approvals.submit': approvalAction('submit'),
  'core.approvals.approve': approvalAction('approve'),
  'core.approvals.reject': approvalAction('reject'),
  'core.approvals.recall': approvalAction('recall'),
  'core.approvals.cancel': approvalAction('cancel'),
  'core.bulk-jobs.cancel': bulkJobCancelAction,
  'core.bulk-jobs.download': bulkJobDownloadAction,
};
