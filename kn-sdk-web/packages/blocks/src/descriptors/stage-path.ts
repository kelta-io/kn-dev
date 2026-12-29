import type { ComponentDescriptor } from '@kn/sdk';

/**
 * view.v1's field-name rule (kn-dev spec p8/18 R17): a field name may hold underscores. `links`
 * and `relationships` are never field names (the props dialect has no `not`; no field matches).
 */
const FIELD_NAME = { type: 'string', pattern: '^[a-zA-Z][a-zA-Z0-9_]*$', maxLength: 100 } as const;

/** `kn.stage-path`: where a record is in its stages, and the move to another (kn-dev spec p2/44 R25–R31). */
export const stagePathDescriptor: ComponentDescriptor = {
  key: 'kn.stage-path',
  displayName: 'Stage path',
  description:
    "Where the record in context is in an ordered set of stages: a picklist's options or a lookup's rows. With edit, it moves the record to another stage.",
  category: 'data',
  icon: 'list-ordered',
  version: '1.2.1',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'StagePath' },
  propsSchema: {
    type: 'object',
    required: ['field'],
    additionalProperties: false,
    properties: {
      field: {
        ...FIELD_NAME,
        title: 'Field',
        description: 'A picklist or lookup field of the record in context.',
        'x-kn-order': 0,
        'x-kn-field': { of: 'record', types: ['PICKLIST', 'LOOKUP', 'MASTER_DETAIL'] },
      },
      stageSort: {
        ...FIELD_NAME,
        title: 'Stage order',
        description: "A lookup's stages are sorted by this field of the stage rows.",
        'x-kn-order': 1,
        'x-kn-field': { of: { target: 'field' } },
      },
      stageFilter: {
        type: 'object',
        title: 'Stage filter',
        description:
          "A lookup's stage rows: the list grammar's fixed filters by field, then operator, such as `{process: {eq: …}}`.",
        additionalProperties: {
          type: 'object',
          additionalProperties: {
            description: 'The operand: a scalar, a list of strings for a list operator, or a binding.',
            'x-kn-bindable': true,
          },
        },
        'x-kn-order': 2,
      },
      terminal: {
        type: 'array',
        title: 'Terminal stages',
        description: 'Stage values that end the path, shown after the others.',
        maxItems: 10,
        uniqueItems: true,
        items: { type: 'string', maxLength: 200 },
        'x-kn-order': 3,
      },
      editable: { type: 'boolean', title: 'Editable', default: true, 'x-kn-order': 4 },
      confirm: { type: 'boolean', title: 'Confirm a move', default: false, 'x-kn-order': 5 },
      guidance: {
        ...FIELD_NAME,
        title: 'Guidance',
        description: 'A text field of the stage rows shown under the path for the selected stage.',
        'x-kn-order': 6,
      },
    },
  },
  events: [{ name: 'change', description: 'The record moved to another stage.', payloadSchema: null }],
  slots: [],
  testIds: {
    root: 'kn-stage-path',
    parts: [
      { id: 'kn-stage-path-error', description: 'The stages could not be read: the error with Retry.' },
      { id: 'kn-stage-path-guidance', description: "The selected stage's guidance." },
      { id: 'kn-stage-path-loading', description: 'The placeholder while the stages read.' },
      { id: 'kn-stage-path-move', description: 'Move to the selected stage.' },
      {
        id: 'kn-stage-path-step',
        description: 'A step: data-key its value, data-status complete, current, upcoming or terminal.',
      },
    ],
  },
  a11y: {
    pattern: 'navigation',
    keyboard: [{ keys: 'Left, Right', action: 'Move between steps when it can edit (mirrored in RTL).' }],
    notes:
      'A nav holding an ordered list; the current step has aria-current step, and each status is text. The move result is announced politely.',
  },
};
