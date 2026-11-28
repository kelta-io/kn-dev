import type { ComponentDescriptor } from '@kn/sdk';

/**
 * The approval record actions (kn-dev spec p3/12 C2): the shell's own, so an app route may hold them
 * (spec p2/33 R20); each shows from the record's `meta.approval` alone.
 */
function approvalDescriptor(
  key: string,
  displayName: string,
  description: string,
  icon: string,
  confirmation: boolean,
): ComponentDescriptor {
  return {
    key,
    displayName,
    description,
    category: 'actions',
    icon,
    version: '1.0.0',
    placements: ['record-action'],
    surface: 'runtime',
    renderers: ['web'],
    codeExport: null,
    propsSchema: {
      type: 'object',
      properties: {},
      additionalProperties: false,
    },
    events: [],
    slots: [],
    testIds: {
      root: 'approval-dialog',
      parts: [
        {
          id: 'approval-comment',
          description: 'The optional comment.',
        },
        {
          id: 'approval-confirm',
          description: confirmation ? 'Confirms and sends the write.' : 'Sends the write.',
        },
        {
          id: 'approval-error',
          description: "The server's refusal, with the comment kept.",
        },
      ],
    },
    a11y: confirmation
      ? {
          pattern: 'alertdialog',
          keyboard: [
            {
              keys: 'Escape',
              action: 'Cancels: nothing is sent.',
            },
          ],
          notes: 'A WAI-ARIA alert dialog: focus starts on Cancel and returns to the More actions menu.',
        }
      : {
          pattern: 'dialog',
          keyboard: [
            {
              keys: 'Escape',
              action: 'Closes the dialog: nothing is sent.',
            },
          ],
          notes: 'A WAI-ARIA dialog with a labelled comment; focus returns to the More actions menu.',
        },
  };
}

export const approvalSubmitDescriptor = approvalDescriptor(
  'core.approvals.submit',
  'Submit for approval',
  'A record action: submits the record to the first approval process that applies, with an optional comment.',
  'arrow-up',
  false,
);

export const approvalApproveDescriptor = approvalDescriptor(
  'core.approvals.approve',
  'Approve',
  "A record action: the caller approves their pending step of the record's approval, with an optional comment.",
  'check',
  false,
);

export const approvalRejectDescriptor = approvalDescriptor(
  'core.approvals.reject',
  'Reject',
  "A record action: the caller rejects their pending step of the record's approval, with an optional comment.",
  'x',
  false,
);

export const approvalRecallDescriptor = approvalDescriptor(
  'core.approvals.recall',
  'Recall',
  "A record action: the submitter, or an approvals admin, withdraws the record's pending approval after confirming.",
  'arrow-left',
  true,
);

export const approvalCancelDescriptor = approvalDescriptor(
  'core.approvals.cancel',
  'Cancel approval',
  "A record action: an approvals admin cancels the record's pending approval after confirming.",
  'circle-alert',
  true,
);
