import { Button, Input } from '@kn/ui';
import type { Story, StoryDefault } from '@ladle/react';
import { type ReactNode, useState } from 'react';
import { ConflictDialog, EditSessionParts, UndoRedo, useEditSession } from './design/EditSession.tsx';
import type { StageHost, StageText } from './design/host.ts';
import { Outline, type OutlineTestIds } from './design/Outline.tsx';
import { PagePreview } from './design/PagePreview.tsx';
import { NO_PICTURES, type Pictures, type PicturesState } from './design/pages.ts';
import { EditSession } from './design/session.ts';
import type { BuilderNode, ComponentNode, StageTree } from './design/tree.ts';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** What every editor of a whole item shares (kn-dev spec p8/45): no blocks of the catalog, parts of editors. */
export default { title: 'blocks/Design', meta: { components: [] } } satisfies StoryDefault;

const Frame = ({ children }: { readonly children: ReactNode }) => (
  <FakeBlocks server={sampleServer()}>
    <div className="flex max-w-3xl flex-col gap-4 p-4 text-fg">{children}</div>
  </FakeBlocks>
);

// ---- the edit session ----

interface Item {
  readonly title: string;
}

function Editor({ kept }: { readonly kept?: Item }) {
  const [session] = useState(() => {
    const drafts = new Map<string, string>(
      kept === undefined ? [] : [['item', JSON.stringify({ changes: kept, etag: '"1"' })]],
    );
    return new EditSession<Item>(
      {
        port: {
          load: async () => ({ value: { title: 'Invoice' }, etag: '"1"' }),
          save: async ({ value }) => ({ value, etag: '"2"' }),
        },
        storage: {
          getItem: (key) => drafts.get(key) ?? null,
          setItem: (key, value) => void drafts.set(key, value),
          removeItem: (key) => void drafts.delete(key),
        },
        now: () => 0,
      },
      { value: { title: 'Invoice' }, etag: '"1"' },
      { key: 'item' },
    );
  });
  useEditSession(session);
  return (
    <div className="flex items-center gap-2">
      <Input
        aria-label="Title"
        value={session.present.title}
        onChange={(event) => session.edit(() => ({ title: event.target.value }))}
      />
      <UndoRedo of={session} />
      <Button disabled={!session.dirty} onClick={() => void session.save()}>
        Save
      </Button>
      <EditSessionParts session={session} onSave={() => void session.save()} />
    </div>
  );
}

export const Editing: Story = () => (
  <Frame>
    <Editor />
  </Frame>
);

/** A draft the tab kept from before is offered. */
export const DraftOffered: Story = () => (
  <Frame>
    <Editor kept={{ title: 'Invoice, second edition' }} />
  </Frame>
);

const nothing = () => undefined;

/** Somebody else saved meanwhile, after part of this person's work was saved. */
export const Conflict: Story = () => (
  <Frame>
    <ConflictDialog
      open
      note="The words you changed are saved."
      onUseTheirs={nothing}
      onSaveMine={nothing}
      onKeepEditing={nothing}
    />
  </Frame>
);

/** An item this person may not write offers a copy; a form without undo says that the edits are lost. */
export const ConflictWithCopy: Story = () => (
  <Frame>
    <ConflictDialog
      open
      undoable={false}
      onCopy={nothing}
      onUseTheirs={nothing}
      onSaveMine={nothing}
      onKeepEditing={nothing}
    />
  </Frame>
);

// ---- the pages of a preview ----

/** One white pixel, stretched to the page. */
const WHITE =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=';
const DRAWN: PicturesState<Pictures> = {
  ...NO_PICTURES,
  shown: {
    pageCount: 7,
    pages: [1, 2].map((number) => ({ number, width: 595, height: 842, image: WHITE })),
  },
  first: 1,
  current: true,
};
const Pages = (state: Partial<PicturesState<Pictures>>) => (
  <Frame>
    <PagePreview state={{ ...DRAWN, ...state }} turn={nothing} again={nothing} atOnce={2} testIds="story" />
  </Frame>
);

export const PagesDrawn: Story = () => Pages({});
/** The last pages stay while the next are drawn. */
export const PagesDrawing: Story = () => Pages({ drawing: true, current: false });
export const PagesFailed: Story = () => Pages({ failure: new Error('failed'), current: false });

// ---- the outline ----

const node = (id: string, title: string, children?: readonly BuilderNode[]): BuilderNode =>
  ({
    kind: 'component',
    id,
    type: children === undefined ? 'kn.text' : 'kn.section',
    componentVersion: '1.0.0',
    props: { title },
    slots: children === undefined ? {} : { children },
    events: {},
  }) as unknown as BuilderNode;

/** The words the outline asks for; the rest are the stage's. */
const WORDS: Partial<Record<StageText, string>> = {
  actions: 'Actions of {name}',
  delete: 'Delete',
  down: 'Move down',
  drag: 'Move {name}',
  duplicate: 'Duplicate',
  in: 'Move into the one above',
  out: 'Move out',
  up: 'Move up',
};

class Stage implements StageHost {
  private readonly listeners = new Set<() => void>();
  selected: string | null = null;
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
  edit(change: <T extends StageTree>(tree: T) => T): void {
    this.definition = change(this.definition);
    this.changed();
  }
  text(key: StageText, params: Readonly<Record<string, string>> = {}): string {
    return (WORDS[key] ?? key).replace('{name}', Object.values(params)[0] ?? '');
  }
  refuse(): void {}
}

const OUTLINE: OutlineTestIds = {
  list: 'story-outline',
  row: (id) => `story-outline-${id}`,
  menu: 'story-outline-menu',
};

const OfPage = ({ nodes }: { readonly nodes: readonly BuilderNode[] }) => {
  const [host] = useState(() => new Stage({ nodes }));
  return <Outline host={host} label="Page" empty="Nothing on this page yet." testIds={OUTLINE} />;
};

export const OutlineOfPage: Story = () => (
  <Frame>
    <OfPage nodes={[node('a', 'Title'), node('b', 'Totals', [node('c', 'This month'), node('d', 'Last month')])]} />
  </Frame>
);

export const OutlineEmpty: Story = () => (
  <Frame>
    <OfPage nodes={[]} />
  </Frame>
);
