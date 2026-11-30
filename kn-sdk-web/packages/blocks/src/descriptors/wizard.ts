import type { ComponentDescriptor } from '@kn/sdk';

/**
 * `kn.wizard` 2.0.0: the runtime wizard (kn-dev spec p2/45 R32–R36). 1.x was the setup collection
 * wizard, now `kn.collection-wizard` (C5).
 */
export const wizardDescriptor: ComponentDescriptor = {
  key: 'kn.wizard',
  displayName: 'Wizard',
  description:
    "Steps one at a time. Next waits for the step's checks (its required inputs, its form fields' rules, its valid binding); Back keeps every value; the last step runs the submit event's actions, then done. Placed in a record form's section, it is over that form.",
  category: 'layout',
  icon: 'list-ordered',
  version: '2.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: { module: '@kn/blocks', name: 'Wizard' },
  propsSchema: {
    type: 'object',
    required: ['label'],
    additionalProperties: false,
    properties: {
      label: {
        type: 'string',
        title: 'Label',
        description: "The wizard's accessible name.",
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      submitLabel: {
        type: 'string',
        title: 'Submit label',
        description: "The last step's button; default Submit.",
        maxLength: 100,
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
    },
  },
  events: [
    {
      name: 'done',
      description: 'Every submit action succeeded (such as navigate to the new record).',
      payloadSchema: null,
    },
    {
      name: 'submit',
      description:
        'Submit on the last step, once its checks pass: submitForm naming the enclosing form, invoke, setState, navigate.',
      payloadSchema: null,
    },
  ],
  slots: [
    {
      name: 'steps',
      description: 'The kn.wizard-step nodes, 2 to 12, in order.',
      multiple: true,
      accepts: ['kn.wizard-step'],
    },
  ],
  testIds: {
    root: 'kn-wizard',
    parts: [
      { id: 'kn-wizard-back', description: 'The previous step; it never checks.' },
      { id: 'kn-wizard-indicator', description: 'The steps, the current one with aria-current="step".' },
      { id: 'kn-wizard-next', description: 'Checks the step, then moves on.' },
      { id: 'kn-wizard-problem', description: "The step's checks failed." },
      { id: 'kn-wizard-progress', description: 'Compact: Step n of m with a progress bar.' },
      { id: 'kn-wizard-step', description: 'The current step, with data-key.' },
      { id: 'kn-wizard-submit', description: "The last step's submit; busy while its actions run." },
    ],
  },
  a11y: {
    pattern: 'region',
    keyboard: [{ keys: 'Enter', action: 'In a text input it does not submit the wizard.' }],
    notes:
      'The indicator is a nav with an ordered list and aria-current="step". A step change moves focus to the step\'s heading and a polite live region says Step 2 of 4: title. A failed check focuses the first invalid input.',
  },
};

/** `kn.wizard-step` 2.0.0: one step of `kn.wizard` (kn-dev spec p2/45 R32). */
export const wizardStepDescriptor: ComponentDescriptor = {
  key: 'kn.wizard-step',
  displayName: 'Wizard step',
  description: 'One titled step of a wizard. A step whose visible rule is false is skipped and not counted.',
  category: 'layout',
  icon: 'circle',
  version: '2.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: { module: '@kn/blocks', name: 'WizardStep' },
  propsSchema: {
    type: 'object',
    required: ['key', 'title'],
    additionalProperties: false,
    properties: {
      key: {
        type: 'string',
        title: 'Key',
        description: 'Names the step, unique in its wizard.',
        pattern: '^[a-z][a-z0-9-]*$',
        maxLength: 64,
        'x-kn-order': 0,
      },
      title: { type: 'string', title: 'Title', maxLength: 200, 'x-kn-bindable': true, 'x-kn-order': 1 },
      description: { type: 'string', title: 'Description', maxLength: 500, 'x-kn-bindable': true, 'x-kn-order': 2 },
      valid: {
        type: 'boolean',
        title: 'Valid',
        description: 'A boolean binding ($state, $source or $formula): Next waits until it is true.',
        'x-kn-bindable': true,
        'x-kn-order': 3,
      },
    },
  },
  events: [],
  slots: [{ name: 'children', description: "The step's inputs and content.", multiple: true }],
  testIds: { root: 'kn-wizard-step', parts: [] },
  a11y: {
    pattern: 'none',
    keyboard: [],
    notes: "A section headed by the step's title; only the current step is mounted.",
  },
};
