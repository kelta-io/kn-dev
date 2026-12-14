import type { ComponentDescriptor } from '@kn/sdk';

/**
 * "Work here" (kn-dev spec p9/13 R19): the shell's own record action on `org-nodes`. It shows only
 * when the caller holds a live assignment at the node that is not the active one, and switches
 * this sign-in to it (kn-dev spec p9/02 C16); with several it asks which profile.
 */
export const workHereDescriptor: ComponentDescriptor = {
  key: 'shell.org.work-here',
  displayName: 'Work here',
  description:
    "A record action of an org node: switches this sign-in to the caller's own assignment at that node. Shown only when the caller holds one there that is not the active one; with several, a dialog asks which profile.",
  category: 'actions',
  icon: 'log-in',
  version: '1.0.0',
  placements: ['record-action'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: null,
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: {
    root: 'assignment-dialog',
    parts: [
      { id: 'assignment-filter', description: 'Keeps the assignments whose label holds the typed text.' },
      { id: 'assignment-none', description: 'No assignment matches the text.' },
    ],
  },
  a11y: {
    pattern: 'dialog',
    keyboard: [{ keys: 'Escape', action: 'Closes the dialog: nothing is switched.' }],
    notes:
      'With one assignment at the node it switches at once, with no dialog. With several, a WAI-ARIA dialog lists them as buttons; focus returns to the More actions menu.',
  },
};
