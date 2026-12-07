import type { SetupDescriptor } from './types.ts';

/**
 * `core.fields.display` (kn-dev spec p8/14 R27): a `fields` item's `display` in a config editor,
 * named by its `fieldEditors`; the setup bundle's `FIELD_EDITORS` draws it through `@kn/blocks`'
 * `FieldDisplayEditor`.
 */
export const fieldsDisplayDescriptor: SetupDescriptor = {
  authorPermission: 'CUSTOMIZE_APPLICATION',
  key: 'core.fields.display',
  displayName: 'Field display',
  description:
    "Edits a field's display: the value format its type takes, a fixed icon, a country flag from the value, the alignment and the rules that set an icon and a tone, with a live preview. Named by a config editor's fieldEditors.",
  category: 'setup',
  icon: 'palette',
  version: '1.0.0',
  placements: [],
  codeExport: null,
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: { root: null, parts: [] },
  a11y: {
    pattern: 'form',
    keyboard: [{ keys: 'Tab', action: 'Moves through the format, icon, flag, alignment and each rule.' }],
    notes: "@kn/blocks' FieldDisplayEditor: every control labelled, the preview a polite live region.",
  },
};
