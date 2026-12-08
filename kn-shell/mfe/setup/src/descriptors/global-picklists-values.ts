import type { SetupDescriptor } from './types.ts';

/**
 * `core.global-picklists.values` (kn-dev spec p8/14 R28): a global picklist's `values` in a config
 * editor, named by its `fieldEditors`; the setup bundle's `FIELD_EDITORS` draws it as the picklist
 * rows a field's own values use, with Add countries.
 */
export const globalPicklistsValuesDescriptor: SetupDescriptor = {
  authorPermission: 'CUSTOMIZE_APPLICATION',
  key: 'core.global-picklists.values',
  displayName: 'Global picklist values',
  description:
    "Edits a global picklist's values as rows: value, label, color, icon and active, with Add countries, which fills the country list merged by value. Named by a config editor's fieldEditors.",
  category: 'setup',
  icon: 'list',
  version: '1.0.0',
  placements: [],
  codeExport: null,
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: { root: null, parts: [] },
  a11y: {
    pattern: 'form',
    keyboard: [{ keys: 'Tab', action: "Moves through each row's controls, then Add and Add countries." }],
    notes: "Every control labelled; Add countries merges kn-protocol's country list by value.",
  },
};
