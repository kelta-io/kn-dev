import type { RenderModelRecordForm } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { useState } from 'react';
import { RecordForm, RecordFormNode } from './RecordForm.tsx';
import { errorResponse } from './testing/fakeServer.ts';
import { id } from './testing/fixtures.ts';
import { FakeBlocks, ROUTES, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/RecordForm',
  meta: { components: ['kn.record-form', 'kn.record-conflict-dialog'] },
} satisfies StoryDefault;

export const Default: Story = () => {
  const [server] = useState(() => sampleServer());
  return (
    <FakeBlocks server={server}>
      <RecordForm collection="tasks" routes={ROUTES} />
    </FakeBlocks>
  );
};

export const Edit: Story = () => {
  const [server] = useState(() => sampleServer());
  return (
    <FakeBlocks server={server}>
      <RecordForm collection="tasks" id={id(1)} routes={ROUTES} />
    </FakeBlocks>
  );
};

export const Loading: Story = () => {
  const [server] = useState(() => sampleServer({ hang: true }));
  return (
    <FakeBlocks server={server}>
      <RecordForm collection="tasks" id={id(1)} routes={ROUTES} />
    </FakeBlocks>
  );
};

export const LoadError: Story = () => {
  const [server] = useState(() =>
    sampleServer({
      intercept: (request) =>
        request.path === '/api/collection-definitions/tasks'
          ? errorResponse(503, 'DATABASE_BUSY', 'The database is busy', {}, 'req-story')
          : undefined,
    }),
  );
  return (
    <FakeBlocks server={server}>
      <RecordForm collection="tasks" routes={ROUTES} />
    </FakeBlocks>
  );
};

/** The view path: `RecordFormNode` drawn from a fixed core model, so nothing is read. */
const MODEL: RenderModelRecordForm = {
  status: 'ready',
  title: 'New Tasks',
  saving: false,
  saveLabel: 'Save',
  cancel: { label: 'Cancel', link: { route: ROUTES.list, params: { collection: 'tasks' } } },
  summary: { title: 'Fix these problems and save again:', items: [{ field: 'title', text: 'Title is required' }] },
  fields: [
    {
      field: 'title',
      label: 'Title',
      renderer: 'text',
      value: '',
      error: 'Title is required',
      required: true,
      help: 'What needs doing',
      disabled: false,
    },
    {
      field: 'done',
      label: 'Done',
      renderer: 'checkbox',
      value: false,
      error: null,
      required: false,
      help: null,
      disabled: false,
    },
    {
      field: 'state',
      label: 'State',
      renderer: 'picklist',
      value: 'open',
      error: null,
      required: false,
      help: null,
      disabled: false,
      free: false,
      options: [
        { value: 'open', label: 'Open', disabled: false },
        { value: 'closed', label: 'Closed', disabled: false },
      ],
    },
    {
      field: 'owner',
      label: 'Owner',
      renderer: 'reference',
      value: null,
      error: null,
      required: false,
      help: null,
      disabled: false,
      reference: {
        collection: 'people',
        selectedLabel: null,
        placeholder: 'Search People',
        status: 'idle',
        options: [],
      },
    },
  ],
};

function node(model: RenderModelRecordForm) {
  return (
    <RecordFormNode
      testId="view-node-form"
      nodeId="form"
      props={{}}
      model={model}
      slots={{}}
      slotIds={{}}
      on={{}}
      dispatch={() => {}}
      pending={false}
    />
  );
}

export const InView: Story = () => {
  const [server] = useState(() => sampleServer());
  return <FakeBlocks server={server}>{node(MODEL)}</FakeBlocks>;
};

const { summary: _summary, ...WITHOUT_SUMMARY } = MODEL;

export const InViewConflict: Story = () => {
  const [server] = useState(() => sampleServer());
  return (
    <FakeBlocks server={server}>
      {node({
        ...WITHOUT_SUMMARY,
        conflict: {
          title: 'Someone else changed this record',
          description: 'Reload the latest version, or keep editing yours.',
          keepEditing: 'Keep editing',
          reload: 'Reload latest',
          busy: false,
        },
      })}
    </FakeBlocks>
  );
};

export const InViewLoading: Story = () => {
  const [server] = useState(() => sampleServer());
  return <FakeBlocks server={server}>{node({ status: 'loading', loadingText: 'Loading the form' })}</FakeBlocks>;
};
