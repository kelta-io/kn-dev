import type { ComponentDescriptor } from '@kn/sdk';
import { FIELD_DISPLAY } from './format-prop.ts';

/** `kn.field-display-editor`: a field's `display` for its type (kn-dev spec p8/14 R27). */
export const fieldDisplayEditorDescriptor: ComponentDescriptor = {
  key: 'kn.field-display-editor',
  displayName: 'Field display editor',
  description:
    "A field's display: the value format its type takes, a fixed icon, a country flag from the value, the alignment and up to 10 rules that set an icon and a tone, with a live preview of sample values.",
  category: 'data',
  icon: 'palette',
  version: '1.0.0',
  placements: [],
  codeExport: { module: '@kn/blocks', name: 'FieldDisplayEditor' },
  propsSchema: {
    type: 'object',
    required: ['value', 'fieldType', 'fieldSchema'],
    additionalProperties: false,
    properties: {
      value: { anyOf: [FIELD_DISPLAY, { type: 'null' }], title: 'Display', 'x-kn-order': 0 },
      fieldType: { type: 'string', title: 'Field type', maxLength: 100, 'x-kn-order': 1 },
      returnType: {
        type: 'string',
        title: 'Formula return type',
        description: 'A FORMULA that returns NUMBER takes the number formats.',
        'x-kn-order': 2,
      },
      collectionId: { type: 'string', title: 'Collection ID', 'x-kn-order': 3 },
      fieldSchema: { type: 'object', title: 'Current logical field schema', 'x-kn-order': 4 },
      computedFields: {
        type: 'array',
        items: { type: 'string' },
        title: 'Computed field names',
        default: [],
        'x-kn-order': 5,
      },
      disabled: { type: 'boolean', title: 'Disabled', default: false, 'x-kn-order': 6 },
      error: { type: 'string', title: 'Error', description: "The server's refusal, translated.", 'x-kn-order': 7 },
    },
  },
  events: [
    {
      name: 'change',
      description: 'The edited display, or null when nothing is left.',
      payloadSchema: { anyOf: [{ type: 'object' }, { type: 'null' }] },
    },
  ],
  slots: [],
  testIds: {
    root: 'field-display-editor',
    parts: [
      { id: 'field-display-editor-add-rule', description: 'Adds a rule.' },
      { id: 'field-display-editor-align', description: 'The alignment.' },
      { id: 'field-display-editor-flag', description: "Draws the value's country flag." },
      { id: 'field-display-editor-format', description: 'The format: its kind and members.' },
      { id: 'field-display-editor-icon', description: 'The fixed icon.' },
      { id: 'field-display-editor-kind', description: "The format's kind." },
      { id: 'field-display-editor-preview', description: 'The sample values as they show.' },
      {
        id: 'field-display-editor-rule-{index}',
        description: 'One rule, from 0, and its controls (`…-when`, `-tone`, `-icon`, `-problem`, `-remove`).',
      },
      { id: 'field-display-editor-rules', description: 'The rules, in order.' },
      {
        id: 'field-display-editor-{member}',
        description: "A format member's control, named by the member (currency, digits, notation, …).",
      },
    ],
  },
  a11y: {
    pattern: 'form',
    keyboard: [
      { keys: 'Tab', action: 'Moves through the format, icon, flag, alignment and each rule.' },
      { keys: 'Enter or Space', action: "Activates a rule's Move up, Move down or Remove button." },
    ],
    notes:
      "Every control has a label; a rule's buttons name its position. The preview is a polite live region, and a problem is an alert.",
  },
};
