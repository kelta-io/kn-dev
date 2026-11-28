/**
 * A slot's nodes as `SectionChild` data (kn-dev spec ops/ui-portability R18): what
 * `sectionContent` decides from, for `kn.record-section` and `kn.record-detail`'s rail. A node the
 * view hides (its `visible` rule false, or failed) is left out, as the page leaves it out; a node
 * that cannot render, or whose props are still loading, shows a placeholder, so it is a block.
 */
import type { ViewDefinitionNode } from '@kn/sdk';
import type { SectionChild } from '../section-content.ts';

/** What the mapping reads of the running view: the controller's answers and the registry's. */
export interface SectionReader {
  visibility(node: ViewDefinitionNode): 'show' | 'hide' | 'pending' | 'error';
  resolve(value: unknown): { readonly kind: string; readonly value?: unknown };
  /** The node renders its component (known, compatible, its contract holds). */
  renders(node: ViewDefinitionNode): boolean;
}

/** The kinds of child whose showing depends on more than being there. */
const DECIDING = new Set(['kn.record-field', 'kn.record-control', 'kn.related-list', 'kn.record-section']);

function text(reader: SectionReader, value: unknown): string | null {
  const result = reader.resolve(value);
  return result.kind === 'value' && typeof result.value === 'string' ? result.value : null;
}

function childOf(node: ViewDefinitionNode, reader: SectionReader): SectionChild | null {
  const visibility = reader.visibility(node);
  if (visibility === 'hide' || visibility === 'error') {
    return null;
  }
  if (visibility === 'pending' || node.kind !== 'component' || !DECIDING.has(node.type) || !reader.renders(node)) {
    return { kind: 'block' };
  }
  if (node.type === 'kn.record-section') {
    return { kind: 'section', children: sectionChildren(node.slots.children ?? [], reader) };
  }
  const field = text(reader, node.props.field);
  if (field === null) {
    return { kind: 'block' };
  }
  if (node.type === 'kn.record-field') {
    return { kind: 'field', field };
  }
  if (node.type === 'kn.record-control') {
    const readOnly = reader.resolve(node.props.readOnly);
    return { kind: 'control', field, readOnly: readOnly.kind === 'value' && readOnly.value === true };
  }
  const collection = text(reader, node.props.collection);
  return collection === null ? { kind: 'block' } : { kind: 'related-list', collection, field };
}

/** The children of `nodes` that the view shows, as data. */
export function sectionChildren(nodes: readonly ViewDefinitionNode[], reader: SectionReader): SectionChild[] {
  return nodes.flatMap((node) => {
    const child = childOf(node, reader);
    return child === null ? [] : [child];
  });
}
