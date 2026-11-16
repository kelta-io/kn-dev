// Approval fixtures for the shell's tests (kn-dev spec p3/12): a record of `events` whose
// `meta.approval` is given, core's record route listing the five actions, and the app copy.
import type { UiRouteRow } from '../boot/loads.ts';
import { SHELL_RECORD_ACTIONS } from '../router/shellActions.ts';
import { SLUG } from './fakes.ts';
import { type ApiHandler, jsonApi, list, SEED_ROUTES } from './shell.tsx';

export const RECORD = '/app/o/events/e1';

/** The app copy kn-core seeds (area `app`), as the boot read hands it to the catalog. */
export const APPROVAL_COPY_EN: Readonly<Record<string, string>> = {
  'core.approvals.submit': 'Submit for approval',
  'core.approvals.approve': 'Approve',
  'core.approvals.reject': 'Reject',
  'core.approvals.recall': 'Recall',
  'core.approvals.cancel': 'Cancel approval',
  'core.approvals.comment': 'Comment',
  'core.approvals.recallQuestion': 'Withdraw this record from approval?',
  'core.approvals.cancelQuestion': 'Cancel this approval request?',
  'core.approvals.done.submit': 'Submitted for approval',
  'core.approvals.done.approve': 'Approved',
  'core.approvals.done.reject': 'Rejected',
  'core.approvals.done.recall': 'Recalled',
  'core.approvals.done.cancel': 'Approval cancelled',
  'core.approvals.error.notApplicable': 'No approval process applies to this record.',
  'core.approvals.error.approverUnavailable': 'No approver is available for step {step}.',
  'core.approvals.error.changed': 'This approval changed. Reload to see it.',
  'core.approvals.error.outcomeRefused': "The record's rules refused this outcome.",
};

/** core's record route, listing the five actions as kn-core's seed does. */
export const APPROVAL_ROUTES: readonly UiRouteRow[] = SEED_ROUTES.map((row) => {
  const target = row.target as { readonly kind: string; readonly params: Readonly<Record<string, unknown>> };
  return row.name === 'core.app.record'
    ? { ...row, target: { ...target, params: { ...target.params, actions: Object.keys(SHELL_RECORD_ACTIONS) } } }
    : row;
});

export const NOTHING_PENDING = { submittable: true, pending: null };
export const PENDING = {
  submittable: false,
  pending: {
    request: 'r1',
    submittedBy: 'u2',
    currentStep: 'Review',
    assignment: 'a1',
    recallable: true,
    cancellable: true,
    locked: { update: true, delete: true },
  },
};

const recordOf = (approval: unknown) =>
  jsonApi(200, {
    data: {
      type: 'events',
      id: 'e1',
      attributes: { kind: 'one' },
      ...(approval === undefined ? {} : { meta: { approval } }),
      links: { self: `/${SLUG}/api/events/e1` },
    },
  });

export function approvalApi(
  approval: unknown,
  writes: Readonly<Record<string, ApiHandler>> = {},
): Readonly<Record<string, ApiHandler>> {
  return {
    'GET /api/field-types': () => list([], '/api/field-types'),
    'GET /api/collection-definitions/events': () =>
      jsonApi(200, {
        data: {
          type: 'collection-definitions',
          id: 'events',
          attributes: {
            name: 'events',
            displayName: 'Events',
            displayField: 'kind',
            fields: [{ name: 'kind', type: 'STRING', displayName: 'Kind' }],
          },
          links: { self: `/${SLUG}/api/collection-definitions/events` },
        },
      }),
    'GET /api/events/e1': () => recordOf(approval),
    ...writes,
  };
}
