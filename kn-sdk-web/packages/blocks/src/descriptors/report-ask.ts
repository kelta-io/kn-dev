import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.report-ask`: a question that becomes a draft report (kn-dev spec p11/03 R40, R42). */
export const reportAskDescriptor: ComponentDescriptor = {
  key: 'kn.report-ask',
  displayName: 'Ask for a report',
  description:
    "An input for a question in plain words; sending it opens a draft report the workspace's model writes. Shows only for a person who may create reports where asking is switched on. A person who may set that up sees what is still to set; everyone else sees nothing.",
  category: 'data',
  icon: 'message-circle-question-mark',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'ReportAsk' },
  propsSchema: {
    type: 'object',
    additionalProperties: false,
    properties: {
      hintState: {
        type: 'string',
        title: 'Hint state',
        description:
          "A state entry of type string that takes `hint` or `hintOff` once it is known whether asking works: a list's empty state can bind it.",
        'x-kn-state': 'string',
        'x-kn-order': 0,
      },
      hint: {
        type: 'string',
        title: 'Hint when asking works',
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
      hintOff: {
        type: 'string',
        title: 'Hint when it does not',
        'x-kn-bindable': true,
        'x-kn-order': 2,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-report-ask-block',
    parts: [
      { id: 'kn-report-ask', description: 'The question input and its note.' },
      { id: 'kn-report-ask-input', description: 'The question.' },
      { id: 'kn-report-ask-setup', description: 'What is still to set, for a person who may set it.' },
      { id: 'kn-report-ask-submit', description: 'Sends the question.' },
      { id: 'kn-report-create', description: 'Starts a report in the builder.' },
    ],
  },
  a11y: {
    pattern: 'form',
    keyboard: [
      { keys: 'Enter', action: 'Sends the question.' },
      { keys: 'Shift+Enter', action: 'Starts a new line.' },
    ],
    notes: 'The note under the input describes it. A refusal is an alert and the question stays.',
  },
};
