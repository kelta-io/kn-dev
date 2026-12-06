import type { ComponentDescriptor } from '@kn/sdk';

/**
 * The bulk-job record actions (kn-dev spec p6/09 C14, C12, C17): the shell's own, placed by the
 * seeded page `core.bulk-jobs.detail`; each shows from the job's `status` alone.
 */
const ACTION: Pick<
  ComponentDescriptor,
  'category' | 'version' | 'placements' | 'surface' | 'renderers' | 'codeExport' | 'propsSchema' | 'events' | 'slots'
> = {
  category: 'actions',
  version: '1.0.0',
  placements: ['record-action'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: null,
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
};

export const bulkJobCancelDescriptor: ComponentDescriptor = {
  ...ACTION,
  key: 'core.bulk-jobs.cancel',
  displayName: 'Cancel bulk job',
  description:
    'A record action of a bulk job that is queued or running: after a confirm, sets its status to CANCELLED. Rows already written stay written; a job that already ended is refused.',
  icon: 'circle-stop',
  testIds: {
    root: 'bulk-job-cancel',
    parts: [
      { id: 'bulk-job-cancel-confirm', description: 'Confirms and sends the cancel.' },
      { id: 'bulk-job-error', description: "The server's refusal." },
    ],
  },
  a11y: {
    pattern: 'alertdialog',
    keyboard: [{ keys: 'Escape', action: 'Keeps the job: nothing is sent.' }],
    notes: 'A WAI-ARIA alert dialog: focus starts on Keep job and returns to the More actions menu.',
  },
};

export const bulkJobDownloadDescriptor: ComponentDescriptor = {
  ...ACTION,
  key: 'core.bulk-jobs.download',
  displayName: 'Download bulk job results',
  description:
    "A record action of a bulk job that has started: downloads its row results as a CSV file, through the caller's own session.",
  icon: 'download',
  testIds: {
    root: 'bulk-job-download',
    parts: [
      { id: 'bulk-job-error', description: 'Why the download failed.' },
      { id: 'bulk-job-download-retry', description: 'Downloads again after a failure.' },
    ],
  },
  a11y: {
    pattern: 'dialog',
    keyboard: [{ keys: 'Escape', action: 'Closes the dialog.' }],
    notes:
      'A WAI-ARIA dialog whose status line says the file is being prepared; focus returns to the More actions menu.',
  },
};
