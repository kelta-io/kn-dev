import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.report-builder`: what a report measures, and its page (kn-dev spec p11/04). */
export const reportBuilderDescriptor: ComponentDescriptor = {
  key: 'kn.report-builder',
  displayName: 'Report builder',
  description:
    'Makes a report or changes one: its data, by dragging fields or from menus, and its page, edited in place. Every change is checked and shown with the figures its author may see. Needs a window of 1024 pixels or more.',
  category: 'data',
  icon: 'chart-column',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: { module: '@kn/blocks', name: 'ReportBuilder' },
  propsSchema: {
    type: 'object',
    additionalProperties: false,
    properties: {
      report: {
        type: 'string',
        title: 'Report',
        description: 'The id of the report to change. Without one, it starts a new report.',
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-report-builder',
    parts: [
      {
        id: 'builder-{part}',
        description: 'What lies over the page: the selected block, its drag and its places.',
      },
      { id: 'kn-edit-{part}', description: 'The offer of a kept draft, or the answer to a conflict.' },
      { id: 'kn-report-builder-ask', description: 'Opens the questions that change the report.' },
      { id: 'kn-report-builder-block', description: 'A block to add to the page.' },
      { id: 'kn-report-builder-block-settings', description: 'The settings of the selected block.' },
      { id: 'kn-report-builder-chip', description: 'A value, row, column or field the report uses.' },
      { id: 'kn-report-builder-chip-menu', description: 'The actions of a chip.' },
      { id: 'kn-report-builder-dataset', description: 'The data set that is open, and the others.' },
      { id: 'kn-report-builder-edit-filters', description: 'The filters, and what opens them.' },
      { id: 'kn-report-builder-field', description: 'A field or metric that can be added.' },
      { id: 'kn-report-builder-field-menu', description: 'Where a field can be added.' },
      { id: 'kn-report-builder-inspector', description: 'The settings of what is selected.' },
      { id: 'kn-report-builder-outline', description: "The page's blocks as a list." },
      { id: 'kn-report-builder-outline-item', description: 'One block in the outline.' },
      { id: 'kn-report-builder-page', description: 'The page, live.' },
      { id: 'kn-report-builder-problems', description: 'What is wrong, with the changes that fix it.' },
      { id: 'kn-report-builder-redo', description: 'Does the last undone step again.' },
      { id: 'kn-report-builder-result', description: 'The figures of the open data set.' },
      { id: 'kn-report-builder-save', description: 'Saves the report.' },
      { id: 'kn-report-builder-start', description: 'What a new report is about.' },
      { id: 'kn-report-builder-status', description: 'Whether the report is saved.' },
      { id: 'kn-report-builder-title', description: "The report's title." },
      { id: 'kn-report-builder-undo', description: 'Undoes the last step.' },
      { id: 'kn-report-builder-versions', description: 'Opens the earlier versions.' },
      { id: 'kn-report-builder-{part}', description: 'A smaller part: a control of a setting, a dialog or a panel.' },
    ],
  },
  a11y: {
    pattern: 'region',
    keyboard: [
      { keys: 'Tab', action: 'Moves through the fields, the shelves, the settings and the page.' },
      { keys: 'Enter', action: 'On a field: adds it where it usually goes. On a chip or block: selects it.' },
      { keys: 'Alt+Arrow keys', action: 'Move a chip along or between shelves, or a block up, down, in and out.' },
      { keys: 'Delete', action: 'Removes the chip or block.' },
      { keys: 'Ctrl+S or Cmd+S', action: 'Saves the report.' },
      { keys: 'Ctrl+Z or Cmd+Z', action: 'Undoes; with Shift, does it again.' },
    ],
    notes:
      'Everything a drag does, a menu does too. Each change is said aloud, and a refusal says why in the same words.',
  },
};
