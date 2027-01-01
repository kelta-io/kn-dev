import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.report`: a workspace report on another page (kn-dev spec p11/07 R1–R5). */
export const reportDescriptor: ComponentDescriptor = {
  key: 'kn.report',
  displayName: 'Report',
  description:
    'A workspace report drawn on this page: its name, its blocks and when it was built, filtered by values the page gives it. Each reader sees only the records they may open. A reader who may not open the report, or a page without the value a parameter asks for, shows nothing.',
  category: 'data',
  icon: 'file-chart-column',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'Report' },
  propsSchema: {
    type: 'object',
    required: ['report'],
    additionalProperties: false,
    properties: {
      report: {
        type: 'string',
        title: 'Report',
        description: 'The name of a workspace report.',
        minLength: 1,
        maxLength: 100,
        'x-kn-ref': { type: 'reports', by: 'key', scope: 'tenant', onDelete: 'restrict' },
        'x-kn-order': 0,
      },
      parameters: {
        type: 'object',
        title: 'Parameters',
        description:
          'The values of its parameters, by key, in the form a run takes them: a literal, or `{"$route": name}` for a parameter of one value. One left out keeps its default.',
        additionalProperties: {
          description: 'A value.',
          'x-kn-bindable': true,
        },
        'x-kn-order': 1,
      },
      blocks: {
        type: 'array',
        title: 'Blocks',
        description: "The ids of the nodes of the report's layout to show. Default: all of them.",
        items: { type: 'string', minLength: 1, maxLength: 64 },
        minItems: 1,
        maxItems: 30,
        uniqueItems: true,
        'x-kn-order': 2,
      },
      compact: {
        type: 'boolean',
        title: 'Compact',
        description: 'Only its first figures and its first chart, or the first rows of its first table.',
        default: false,
        'x-kn-order': 3,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-report',
    parts: [
      { id: 'kn-report-embed-line', description: 'When it was built, what was hidden, and Open.' },
      { id: 'kn-report-embed-loading', description: 'The placeholder before the report is read.' },
      { id: 'kn-report-embed-open', description: "The link to the report's own page." },
      { id: 'kn-report-notice', description: 'A run that failed, with Try again.' },
    ],
  },
  a11y: {
    pattern: 'region',
    keyboard: [{ keys: 'Tab', action: 'Moves through its blocks, then to Open.' }],
    notes: 'A region named by the report, with the name as an h2 heading. A failed run is an alert.',
  },
};

/** `kn.record-reports`: the reports about the page's record (kn-dev spec p11/07 R6–R8). */
export const recordReportsDescriptor: ComponentDescriptor = {
  key: 'kn.record-reports',
  displayName: 'Record reports',
  description:
    'The reports that take a record of this collection: one of them already filtered to this record, with its inputs, and the others as links. Where asking is switched on, a question about this kind of record. Shows nothing, and its tab is not there, while the reader has no such report. Must be inside a record detail.',
  category: 'data',
  icon: 'file-chart-column',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'RecordReports' },
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-record-reports',
    parts: [
      { id: 'kn-record-reports-link', description: 'One of them.' },
      { id: 'kn-record-reports-more', description: 'The other reports.' },
      { id: 'kn-report-ask', description: 'The question input and its note.' },
      { id: 'kn-report-ask-input', description: 'The question.' },
      { id: 'kn-report-ask-submit', description: 'Sends the question.' },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [
      { keys: 'Tab', action: "Moves through the report's inputs and blocks, the other reports and the question." },
    ],
    notes:
      'The report is a region named by it; the others are a labelled list of links. The tab arrives without an announcement.',
  },
};

/** `kn.home-reports`: a person's own reports on Home (kn-dev spec p11/07 R9, R10). */
export const homeReportsDescriptor: ComponentDescriptor = {
  key: 'kn.home-reports',
  displayName: 'Your reports',
  description:
    "The reports a person put on their Home, each a card with its first figures and chart: the person's own `ui.home.reports` setting, so they follow the person to every device. A card can be opened, refreshed, moved and removed, and reports can be added from a searchable list.",
  category: 'data',
  icon: 'layout-dashboard',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'HomeReports' },
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-home-reports',
    parts: [
      { id: 'kn-home-reports-add', description: 'Opens the list of reports to add.' },
      { id: 'kn-home-reports-announce', description: 'Says what a move, an add or a removal did.' },
      { id: 'kn-home-reports-card', description: 'One report: data-key its key.' },
      { id: 'kn-home-reports-gone', description: 'A card whose report the person can no longer open.' },
      { id: 'kn-home-reports-item', description: 'One report of the list.' },
      { id: 'kn-home-reports-menu', description: "Opens a card's menu." },
      { id: 'kn-home-reports-menu-{key}', description: 'One entry of that menu.' },
      { id: 'kn-home-reports-picker', description: 'The list of reports to add.' },
      { id: 'kn-home-reports-search', description: 'Its search field.' },
    ],
  },
  a11y: {
    pattern: 'list',
    keyboard: [
      { keys: 'Tab', action: 'Moves through the cards, their menus and Add a report.' },
      { keys: 'Escape', action: 'Closes the open menu or list.' },
    ],
    notes:
      'A labelled section; each card is a region named by its report. After a move the focus stays on the card, and its new place is said politely.',
  },
};
