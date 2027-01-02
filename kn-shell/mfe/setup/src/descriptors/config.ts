import type { ComponentDescriptor } from '@kn/sdk';
import { COMPONENTS } from '../api.ts';
import { settingColumns, settingFilters } from '../blocks/config/settingsLayout.ts';

const COMMON: Pick<
  ComponentDescriptor,
  'category' | 'version' | 'placements' | 'codeExport' | 'events' | 'testIds' | 'slots'
> = {
  category: 'setup',
  version: '1.0.0',
  placements: ['view'],
  codeExport: null,
  events: [],
  testIds: { root: null, parts: [] },
  slots: [],
};

const routeRef = { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' } as const;

const TABLE_A11Y: ComponentDescriptor['a11y'] = {
  pattern: 'table',
  keyboard: [{ keys: 'Tab', action: 'Moves through the filters, rows and their actions.' }],
  notes: 'A labelled table; loading, empty and error states are distinct, and an error has Retry.',
};

/** A list filter, as `kn.record-list`'s `filters` takes it. */
const LIST_FILTER: NonNullable<ComponentDescriptor['propsSchema']['properties']>[string] = {
  type: 'object',
  properties: {
    control: { enum: ['select', 'text', 'toggle'] },
    field: { type: 'string' },
    filterValue: { description: 'The value the filter sends (any JSON value).' },
    label: { type: 'string' },
    op: { type: 'string', description: "A query operator the field's type accepts." },
    options: {
      type: 'array',
      description: "A select's options; the first is the default.",
      items: {
        type: 'object',
        properties: {
          filterValue: { description: 'The value this option sends; an option without one adds no filter.' },
          label: { type: 'string' },
          value: { type: 'string' },
        },
        additionalProperties: false,
        required: ['label', 'value'],
      },
    },
    whenOff: { description: "A toggle's value when off; on adds no filter." },
  },
  additionalProperties: false,
  required: ['control', 'field', 'label', 'op'],
};

/**
 * `kn.config-editor`: the list, form and history of any config type (spec p2/19 R1–R6, R12), with
 * each item's provenance and "Modified" mark (kn-dev spec p2/33 R32, R33).
 */
export const configEditorDescriptor: ComponentDescriptor = {
  ...COMMON,
  version: '1.4.0',
  key: 'kn.config-editor',
  icon: 'settings',
  displayName: 'Config editor',
  description:
    "Lists, creates and edits the items of one config type from the type's schema, with each item's provenance and history.",
  propsSchema: {
    type: 'object',
    properties: {
      configType: {
        type: 'string',
        title: 'Config type',
        description: 'The config type; a route binds it to its path parameter.',
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      id: {
        type: 'string',
        title: 'Item',
        description: "The item's id; empty lists the type.",
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
      mode: {
        type: 'string',
        title: 'Mode',
        description: '`new` shows the create form.',
        'x-kn-bindable': true,
        'x-kn-order': 2,
      },
      listRoute: { type: 'string', title: 'List route', 'x-kn-ref': routeRef, 'x-kn-order': 3 },
      recordRoute: { type: 'string', title: 'Item route', 'x-kn-ref': routeRef, 'x-kn-order': 4 },
      newRoute: { type: 'string', title: 'New item route', 'x-kn-ref': routeRef, 'x-kn-order': 5 },
      actions: {
        type: 'array',
        title: 'Record actions',
        description: "Record action keys shown as buttons above an item's form.",
        items: {
          type: 'string',
          'x-kn-ref': { type: COMPONENTS, by: 'key', scope: 'tenant', onDelete: 'restrict' },
        },
        uniqueItems: true,
        'x-kn-order': 6,
      },
      readOnlyFields: {
        type: 'array',
        title: 'Read-only fields',
        description: "Fields shown as values above an item's form, such as a system-maintained id.",
        items: { type: 'string' },
        uniqueItems: true,
        'x-kn-order': 7,
      },
      fieldEditors: {
        type: 'object',
        title: 'Field editors',
        description:
          "Per field, the component that edits it in place of its generic control, such as a sign-in method's MFA rule.",
        additionalProperties: {
          type: 'string',
          'x-kn-ref': { type: COMPONENTS, by: 'key', scope: 'tenant', onDelete: 'restrict' },
        },
        'x-kn-order': 8,
      },
      columnLayout: {
        type: 'array',
        title: 'Column layout',
        description: "The list's fields in order, each with an optional heading; the provenance column follows them.",
        items: {
          type: 'object',
          properties: { field: { type: 'string', title: 'Field' }, label: { type: 'string', title: 'Heading' } },
          required: ['field'],
          additionalProperties: false,
        },
        'x-kn-order': 9,
      },
      filters: { type: 'array', title: 'Filters', items: LIST_FILTER, 'x-kn-order': 10 },
      defaultSort: {
        type: 'string',
        title: 'Default sort',
        description: 'One field, `-` first for descending; used until the user sorts.',
        pattern: '^-?[a-zA-Z][a-zA-Z0-9_]*$',
        'x-kn-order': 11,
      },
      startValues: {
        type: 'object',
        title: 'Start values',
        description: "A new item's starting text per field, such as a name's prefix; the admin may change each.",
        additionalProperties: { type: 'string' },
        'x-kn-order': 12,
      },
      newTitle: {
        type: 'string',
        title: 'Create heading',
        description: 'The heading of the create form, such as "New lifecycle". Without it: "New item in {collection}".',
        'x-kn-order': 13,
      },
    },
    required: ['configType', 'listRoute', 'recordRoute'],
    additionalProperties: false,
  },
  a11y: {
    pattern: 'form',
    keyboard: [{ keys: 'Tab', action: 'Moves through the list, the fields and the history.' }],
    notes: 'Generated from the type schema: labelled fields, errors at their fields, a confirmed revert.',
  },
};

/** `kn.config-audit`: the setup audit trail (spec p2/19 R7, C1). */
export const configAuditDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.config-audit',
  version: '1.1.0',
  slots: [
    { name: 'columns', description: 'Audit columns in display order.', multiple: true },
    { name: 'filters', description: 'Search filters in display order.', multiple: true },
  ],
  icon: 'history',
  displayName: 'Setup audit trail',
  description: 'Every change to the config this admin may read, newest first, filtered by type, item, actor and time.',
  propsSchema: {
    type: 'object',
    properties: {
      pageSize: {
        type: 'integer',
        title: 'Page size',
        enum: [1, 10, 25, 50, 100],
        default: 25,
        'x-kn-order': 0,
      },
    },
    additionalProperties: false,
  },
  a11y: TABLE_A11Y,
};

function auditPart(
  key: string,
  displayName: string,
  description: string,
  fields: string[],
  labelTitle: string,
): ComponentDescriptor {
  return {
    ...COMMON,
    key,
    displayName,
    description,
    icon: 'history',
    propsSchema: {
      type: 'object',
      properties: {
        field: { type: 'string', title: 'Audit field', enum: fields },
        label: { type: 'string', title: labelTitle, 'x-kn-bindable': true },
      },
      required: ['field'],
      additionalProperties: false,
    },
    a11y: TABLE_A11Y,
  };
}
export const auditColumnDescriptor = auditPart(
  'kn.audit-column',
  'Audit column',
  'Displays a field of an audit entry.',
  ['changedAt', 'configType', 'recordId', 'operation', 'actorId', 'changedFields'],
  'Column heading',
);
export const auditFilterDescriptor = auditPart(
  'kn.audit-filter',
  'Audit filter',
  'Filters audit entries by a supported query field.',
  ['configType', 'recordId', 'actorId', 'since', 'until'],
  'Filter label',
);

/** `kn.config-dictionary`: config types and the dependency graph (spec p2/19 R11). */
export const configDictionaryDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.config-dictionary',
  icon: 'book',
  displayName: 'Data dictionary',
  description: 'The config types, and what each item depends on and what depends on it.',
  propsSchema: {
    type: 'object',
    properties: {
      editorRoute: {
        type: 'string',
        title: 'Editor route',
        description: "Each type links here, with the type as the route's `collection` parameter.",
        'x-kn-ref': routeRef,
        'x-kn-order': 0,
      },
    },
    additionalProperties: false,
  },
  a11y: TABLE_A11Y,
};

function layoutItems(
  title: string,
  fields: readonly string[],
): ComponentDescriptor['propsSchema']['properties'][string] {
  return {
    type: 'array',
    title,
    items: {
      type: 'object',
      properties: { field: { type: 'string', enum: [...fields] }, label: { type: 'string', title: 'Label' } },
      required: ['field'],
      additionalProperties: false,
    },
  };
}

/** `kn.settings`: settings by their definitions (spec p2/19 R9). */
export const settingsDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.settings',
  version: '1.1.0',
  icon: 'sliders',
  displayName: 'Settings',
  description: "Each setting's effective value and source, and this tenant's override, edited by its schema.",
  propsSchema: {
    type: 'object',
    properties: {
      title: { type: 'string', title: 'Page title' },
      columnLayout: { ...layoutItems('Column layout', settingColumns), minItems: 1 },
      filters: layoutItems('Filters', settingFilters),
      category: {
        type: 'string',
        title: 'Category',
        description: 'Shows only the settings of this category; empty shows all.',
        'x-kn-order': 0,
      },
    },
    additionalProperties: false,
  },
  a11y: TABLE_A11Y,
};

/** `kn.quotas`: quota usage and limits (spec p2/19 R10). */
export const quotasDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.quotas',
  version: '1.1.0',
  slots: [
    { name: 'columns', description: 'Quota columns in display order.', multiple: true },
    { name: 'heading', description: 'The table heading.', multiple: false },
  ],
  icon: 'gauge',
  displayName: 'Quotas',
  description: "Each quota's usage, limit, state and source; unknown usage is never shown as zero.",
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  a11y: TABLE_A11Y,
};

export const quotaColumnDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.quota-column',
  slots: [{ name: 'actions', description: 'Controls of an actions column.', multiple: true }],
  displayName: 'Quota column',
  description: 'One column of the quota table.',
  icon: 'columns',
  propsSchema: {
    type: 'object',
    properties: {
      field: { type: 'string', title: 'Quota field', enum: ['quota', 'used', 'limit', 'status', 'source', 'actions'] },
      label: {
        type: 'string',
        title: 'Column heading',
        description: 'Overrides the default heading.',
        'x-kn-bindable': true,
      },
    },
    required: ['field'],
    additionalProperties: false,
  },
  a11y: TABLE_A11Y,
};

export const quotaActionDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.quota-action',
  displayName: 'Quota action',
  icon: 'settings',
  description: 'Sets a tenant limit or restores the inherited limit for a writable quota.',
  propsSchema: {
    type: 'object',
    properties: { operation: { type: 'string', title: 'Operation', enum: ['set', 'reset'] } },
    required: ['operation'],
    additionalProperties: false,
  },
  a11y: TABLE_A11Y,
};

/** `kn.tenants`: platform tenant management (spec p2/19 R13). */
export const tenantsDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.tenants',
  icon: 'building',
  displayName: 'Tenants',
  description: 'Lists, creates and edits tenants and moves their status; a disruptive move is confirmed.',
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  a11y: TABLE_A11Y,
};
