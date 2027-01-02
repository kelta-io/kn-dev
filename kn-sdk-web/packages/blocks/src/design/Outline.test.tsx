import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { renderBlock } from '../testing/render.tsx';
import { NODE_DRAG } from './edits.ts';
import type { StageHost } from './host.ts';
import { Outline, type OutlineExtras, type OutlineTestIds } from './Outline.tsx';
import { type BuilderNode, type ComponentNode, locate, type StageTree } from './tree.ts';

const node = (id: string, children?: readonly BuilderNode[], props: object = {}): BuilderNode =>
  ({
    kind: 'component',
    id,
    type: children === undefined ? 'kn.text' : 'kn.section',
    componentVersion: '1.0.0',
    props,
    slots: children === undefined ? {} : { children },
    events: {},
  }) as unknown as BuilderNode;

class Host implements StageHost {
  private readonly listeners = new Set<() => void>();
  selected: string | null = null;
  readonly said: string[] = [];

  constructor(public definition: StageTree) {}

  readonly subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => void this.listeners.delete(listener);
  };
  private changed(): void {
    for (const listener of this.listeners) listener();
  }
  component(key: string) {
    return key === 'kn.section'
      ? { key, displayName: 'Section', version: '1.0.0', slots: [{ name: 'children', multiple: true }] }
      : { key, displayName: 'Text', version: '1.0.0', slots: [] };
  }
  nameOf(one: BuilderNode) {
    const { title } = (one as ComponentNode).props;
    return typeof title === 'string' ? title : undefined;
  }
  select(id: string | null): void {
    this.selected = id;
    this.changed();
  }
  edit(change: <T extends StageTree>(tree: T) => T, announcement = ''): void {
    this.definition = change(this.definition);
    this.said.push(announcement);
    this.changed();
  }
  text(key: string, params: Readonly<Record<string, string>> = {}): string {
    return [key, ...Object.values(params)].join(' ');
  }
  refuse(message: string): void {
    this.said.push(message);
  }
  /** The tree as its ids, a holder's in brackets. */
  get shape(): string {
    const ids = (nodes: readonly BuilderNode[]): string =>
      nodes
        .map((one) =>
          one.kind === 'component' && one.type === 'kn.section'
            ? `${one.id}[${ids(one.slots.children ?? [])}]`
            : one.id,
        )
        .join(' ');
    return ids(this.definition.nodes);
  }
}

type Of = { readonly node: BuilderNode };
const drawn: string[] = [];
const Wrong = ({ node: one }: Of) => (one.id === 'a' ? <b>{'wrong'}</b> : null);
const Mend = ({ node: one }: Of) => (one.id === 'a' ? <button type="button">{'mend'}</button> : null);
const Counted = ({ node: one }: Of) => {
  drawn.push(one.id);
  return null;
};

const TEST_IDS: OutlineTestIds = { list: 'outline', row: (id) => `row-${id}`, menu: 'menu' };

function shown(nodes: readonly BuilderNode[], extras?: OutlineExtras) {
  const host = new Host({ nodes });
  renderBlock(
    <Outline
      host={host}
      label="Outline"
      empty="Nothing here"
      testIds={TEST_IDS}
      {...(extras === undefined ? {} : { extras })}
    />,
  );
  return host;
}

const row = (id: string) => screen.getByTestId(`row-${id}`);
const press = (id: string, key: string, altKey = false) => fireEvent.keyDown(row(id), { key, altKey });

describe('the outline by keyboard', () => {
  it('selects, and lets go of a selection', async () => {
    const user = userEvent.setup();
    const host = shown([node('a'), node('b')]);
    act(() => row('b').focus());
    await user.keyboard('{Enter}');
    expect(host.selected).toBe('b');
    expect(row('b')).toHaveAttribute('aria-pressed', 'true');
    press('b', 'Escape');
    expect(host.selected).toBeNull();
  });

  it('moves a node among its siblings, into one and out again, and the focus goes with it', async () => {
    const host = shown([node('a'), node('box', [node('c')]), node('d')]);
    act(() => row('d').focus());
    press('d', 'ArrowRight', true);
    expect(host.shape).toBe('a box[c d]');
    await waitFor(() => expect(row('d')).toHaveFocus());
    press('d', 'ArrowUp', true);
    expect(host.shape).toBe('a box[d c]');
    press('d', 'ArrowLeft', true);
    expect(host.shape).toBe('a box[c] d');
    await waitFor(() => expect(row('d')).toHaveFocus());
    // Nowhere further down: nothing is written.
    press('d', 'ArrowDown', true);
    expect(host.said).toEqual(['moved Text', 'moved Text', 'moved Text']);
  });

  it('goes on from the row beside the one removed, with all it held, and last from the outline', async () => {
    const host = shown([node('a'), node('box', [node('c')]), node('d')]);
    press('box', 'Delete');
    expect(host.shape).toBe('a d');
    await waitFor(() => expect(row('d')).toHaveFocus());
    press('d', 'Backspace');
    await waitFor(() => expect(row('a')).toHaveFocus());
    press('a', 'Delete');
    await waitFor(() => expect(screen.getByTestId('outline')).toHaveFocus());
    expect(screen.getByText('Nothing here')).toBeInTheDocument();
  });

  it('a menu says what can be done now, however the page changed meanwhile', async () => {
    const user = userEvent.setup();
    const host = shown([node('a'), node('b')]);
    act(() => host.edit(<T extends StageTree>(tree: T) => ({ ...tree, nodes: tree.nodes.slice(0, 1) })));
    await user.click(within(screen.getByTestId('outline')).getByRole('button', { name: 'actions Text' }));
    expect(screen.getByRole('menuitem', { name: 'down' })).toHaveAttribute('aria-disabled', 'true');
    await user.click(screen.getByRole('menuitem', { name: 'duplicate' }));
    expect(host.definition.nodes).toHaveLength(2);
    expect(host.selected).toBe(host.definition.nodes[1]?.id);
  });
});

describe('a row of the outline', () => {
  it('has its own name before its component, and what the builder adds', async () => {
    const user = userEvent.setup();
    const extras: OutlineExtras = {
      Mark: Wrong,
      Beside: Mend,
      actions: (one, place) => [{ key: 'x', label: `more ${one.id} ${place.index}`, onSelect: () => undefined }],
    };
    shown([node('b'), node('a', undefined, { title: 'Prices' })], extras);
    expect(screen.getByRole('button', { name: /^Prices\s*Text\s*wrong$/ })).toBe(row('a'));
    expect(screen.getByRole('button', { name: 'mend' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'actions Prices' }));
    expect(screen.getByRole('menuitem', { name: 'more a 1' })).toBeInTheDocument();
  });

  it('takes a drop before itself, and the end of an empty holder takes one too', () => {
    const host = shown([node('box', []), node('a'), node('b')]);
    const data = { types: [NODE_DRAG], getData: (type: string) => (type === NODE_DRAG ? 'b' : '') };
    fireEvent.drop(row('a').parentElement as HTMLElement, { dataTransfer: data });
    expect(host.shape).toBe('box[] b a');
    const end = row('box').closest('li')?.querySelector(':scope > div:last-child > div') as HTMLElement;
    fireEvent.drop(end, { dataTransfer: data });
    expect(host.shape).toBe('box[b] a');
    expect(locate(host.definition, 'b')?.parent).toBe('box');
  });

  it('a selection draws two rows of five hundred', () => {
    const extras: OutlineExtras = { Mark: Counted };
    const host = new Host({ nodes: Array.from({ length: 500 }, (_, index) => node(`n${index}`)) });
    renderBlock(<Outline host={host} label="Outline" empty="" testIds={TEST_IDS} extras={extras} />);
    act(() => host.select('n1'));
    drawn.length = 0;
    act(() => host.select('n400'));
    expect(drawn.sort()).toEqual(['n1', 'n400']);
  });
});
