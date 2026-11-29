import type { RenderModelRecordDetail } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { useState } from 'react';
import { RecordDetail, RecordDetailNode } from './RecordDetail.tsx';
import { COMPUTED, COMPUTED_RECORD } from './testing/computed.ts';
import { createFakeServer } from './testing/fakeServer.ts';
import { FIELD_TYPES, id } from './testing/fixtures.ts';
import { FakeBlocks, ROUTES, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/RecordDetail',
  meta: { components: ['kn.record-detail', 'kn.related-list', 'kn.field-control'] },
} satisfies StoryDefault;

export const Default: Story = () => {
  const [server] = useState(() => sampleServer());
  return (
    <FakeBlocks server={server}>
      <RecordDetail collection="tasks" id={id(1)} routes={ROUTES} />
    </FakeBlocks>
  );
};

export const Loading: Story = () => {
  const [server] = useState(() => sampleServer({ hang: true }));
  return (
    <FakeBlocks server={server}>
      <RecordDetail collection="tasks" id={id(1)} routes={ROUTES} />
    </FakeBlocks>
  );
};

/** A record that is not there: the shell's not-found page in place. */
export const NotFound: Story = () => {
  const [server] = useState(() => sampleServer());
  return (
    <FakeBlocks server={server}>
      <RecordDetail collection="tasks" id={id(404)} routes={ROUTES} />
    </FakeBlocks>
  );
};

/** A read-only collection: no Edit, no inline edit, no Delete. */
export const ReadOnly: Story = () => {
  const [server] = useState(() => sampleServer());
  return (
    <FakeBlocks
      server={server}
      permissions={{
        systemPermissions: {},
        objectPermissions: { tasks: { canCreate: false, canRead: true, canEdit: false, canDelete: false } },
        fieldPermissions: {},
      }}
    >
      <RecordDetail collection="tasks" id={id(2)} routes={ROUTES} />
    </FakeBlocks>
  );
};

export const ComputedValues: Story = () => {
  const [server] = useState(() =>
    createFakeServer({ collections: [{ schema: COMPUTED, records: [COMPUTED_RECORD] }], fieldTypes: FIELD_TYPES }),
  );
  return (
    <FakeBlocks server={server}>
      <RecordDetail collection="computations" id="sample-computed" routes={ROUTES} />
    </FakeBlocks>
  );
};

// The view path: `RecordDetailNode` drawn from a fixed core model, so nothing is read.
const node = {
  testId: 'view-node-detail',
  nodeId: 'detail',
  props: {},
  slots: {},
  slotIds: {},
  on: {},
  pending: false,
};
const dispatch = () => {};
const READY: RenderModelRecordDetail = {
  status: 'ready',
  title: 'Write the release notes',
  edit: { label: 'Edit', link: { route: 'app.record-edit', params: { collection: 'tasks', id: id(1) } } },
  menu: [{ key: 'delete', label: 'Delete', tone: 'danger' }],
  menuLabel: 'More actions',
  fields: [
    {
      field: 'title',
      label: 'Title',
      value: { text: 'Write the release notes' },
      editable: true,
      editLabel: 'Edit Title',
    },
    {
      field: 'notes',
      label: 'Notes',
      value: { text: 'Cover the new list filters.', multiline: true },
      editable: true,
      editLabel: 'Edit Notes',
    },
    {
      field: 'owner',
      label: 'Owner',
      value: { text: 'Sam Rivera', link: { route: 'app.record', params: { collection: 'people', id: id(101) } } },
      editable: false,
    },
    { field: 'createdAt', label: 'Created at', value: { text: 'Jan 15, 2026, 9:00 AM' }, editable: false },
  ],
  relatedLists: [
    {
      status: 'ready',
      list: 0,
      title: 'Subtasks',
      columns: [{ field: 'title', label: 'Title' }],
      rows: [
        {
          key: id(7),
          link: { route: 'app.record', params: { collection: 'tasks', id: id(7) } },
          cells: [{ text: 'Draft' }],
        },
      ],
    },
  ],
  rail: false,
  railLabel: 'Record context',
};

export const ModelReady: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <RecordDetailNode {...node} dispatch={dispatch} model={READY} />
  </FakeBlocks>
);

export const ModelEditing: Story = () => {
  const [first, ...rest] = READY.fields ?? [];
  const editing =
    first === undefined
      ? []
      : [
          {
            ...first,
            editing: { renderer: 'text', value: 'Write the notes', error: null, busy: false, multiline: false },
          },
        ];
  return (
    <FakeBlocks server={sampleServer()}>
      <RecordDetailNode {...node} dispatch={dispatch} model={{ ...READY, fields: [...editing, ...rest] }} />
    </FakeBlocks>
  );
};

export const ModelLoading: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <RecordDetailNode {...node} dispatch={dispatch} model={{ status: 'loading', loadingText: 'Loading record' }} />
  </FakeBlocks>
);

export const ModelError: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <RecordDetailNode
      {...node}
      dispatch={dispatch}
      model={{ status: 'error', error: { status: 500, detail: 'Failed', requestId: 'req-1' } }}
    />
  </FakeBlocks>
);
