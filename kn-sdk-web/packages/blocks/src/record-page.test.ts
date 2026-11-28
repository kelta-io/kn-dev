// Kn-dev spec ops/ui-portability R18: whether a record section shows is decided from data
// (`sectionContent` over the children `sectionChildren` maps from the view), never from the DOM.
import type { PrincipalPermissions, ViewDefinitionNode } from '@kn/sdk';
import { describe, expect, it } from 'vitest';
import { type SectionContext, type SectionFields, sectionContent } from './section-content.ts';
import { type SectionReader, sectionChildren } from './view-runtime/sections.ts';

const DETAIL: SectionFields = {
  collection: 'tasks',
  defined: ['title', 'notes', 'owner'],
  served: ['title', 'notes', 'owner'],
};

function context(
  fieldPermissions: PrincipalPermissions['fieldPermissions'] = {},
  objectPermissions: PrincipalPermissions['objectPermissions'] = {},
  detail: SectionFields | null = DETAIL,
): SectionContext {
  const hidden = Object.entries(fieldPermissions.tasks ?? {}).flatMap(([name, value]) =>
    value === 'HIDDEN' ? [name] : [],
  );
  return {
    permissions: { systemPermissions: {}, objectPermissions, fieldPermissions },
    detail: detail === null ? null : { ...detail, served: detail.served.filter((name) => !hidden.includes(name)) },
    form: null,
  };
}

const node = (id: string, type: string, props: Record<string, unknown>, visible?: unknown): ViewDefinitionNode =>
  ({
    kind: 'component',
    id,
    type,
    componentVersion: '1.0.0',
    props,
    slots: {},
    events: {},
    ...(visible === undefined ? {} : { visible }),
  }) as ViewDefinitionNode;

/** A view whose state `open` is `open`: a `visible: {$state: 'open'}` rule reads it. */
function reader(open: boolean): SectionReader {
  const resolve = (value: unknown) =>
    typeof value === 'object' && value !== null && '$state' in value
      ? { kind: 'value', value: open }
      : { kind: 'value', value };
  return {
    visibility: (child) => {
      if (child.visible === undefined) return 'show';
      return resolve(child.visible).value === true ? 'show' : 'hide';
    },
    resolve,
    renders: () => true,
  };
}

describe('record-page', () => {
  it('sectionContent: hidden when every field is unreadable', () => {
    const children = sectionChildren(
      [node('a', 'kn.record-field', { field: 'title' }), node('b', 'kn.record-field', { field: 'notes' })],
      reader(true),
    );
    expect(sectionContent({ children }, context())).toBe(true);
    expect(sectionContent({ children }, context({ tasks: { title: 'HIDDEN', notes: 'HIDDEN' } }))).toBe(false);
    // One readable field is enough.
    expect(sectionContent({ children }, context({ tasks: { title: 'HIDDEN' } }))).toBe(true);
    // A field the record does not serve the caller hides as an unreadable one.
    expect(sectionContent({ children }, context({}, {}, { ...DETAIL, served: ['owner'] }))).toBe(false);
  });

  it("hidden when the only field's rule is false", () => {
    const nodes = [node('a', 'kn.record-field', { field: 'title' }, { $state: 'open' })];
    expect(sectionContent({ children: sectionChildren(nodes, reader(false)) }, context())).toBe(false);
    // The rule becomes true: the section shows.
    expect(sectionContent({ children: sectionChildren(nodes, reader(true)) }, context())).toBe(true);
  });

  it('shown for a readable related list with no rows', () => {
    const children = sectionChildren(
      [node('people', 'kn.related-list', { collection: 'people', field: 'owner' })],
      reader(true),
    );
    // Rows are never read to decide: an empty list shows its empty state.
    expect(sectionContent({ children }, context())).toBe(true);
    const unreadable = { people: { canCreate: false, canRead: false, canEdit: false, canDelete: false } };
    expect(sectionContent({ children }, context({}, unreadable))).toBe(false);
    expect(sectionContent({ children }, context({ people: { owner: 'HIDDEN' } }))).toBe(false);
  });

  it('any other block shows, and a nested section shows when its children do', () => {
    const nested = {
      ...node('inner', 'kn.record-section', { title: 'Inner' }),
      slots: { children: [node('a', 'kn.record-field', { field: 'title' })] },
    } as ViewDefinitionNode;
    const children = sectionChildren([nested], reader(true));
    expect(sectionContent({ children }, context())).toBe(true);
    expect(sectionContent({ children }, context({ tasks: { title: 'HIDDEN' } }))).toBe(false);
    expect(sectionContent({ children: sectionChildren([node('b', 'kn.button', {})], reader(true)) }, context())).toBe(
      true,
    );
    expect(sectionContent({ children: [] }, context())).toBe(false);
  });
});
