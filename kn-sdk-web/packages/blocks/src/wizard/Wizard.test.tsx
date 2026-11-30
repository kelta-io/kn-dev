/**
 * `kn.wizard` 2.0.0 through the shared core (kn-dev spec p2/45 R32–R36): a wizard over a record
 * form. The core keeps the step, runs Next's checks (the form's field checks, a required view input,
 * a step's `valid`), mounts only the current step and runs the submit's actions; the renderer moves
 * focus to the new step's heading and announces it. The step model's vectors are the core's
 * (`kn-protocol/ui/conformance/wizard/state.json`).
 */
import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReactNode } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { type BlocksNavigation, BlocksProvider } from '../context.tsx';
import { NO_FILES } from '../files.ts';
import { component, renderCoreView } from '../testing/coreView.tsx';
import { ALL_ALLOWED, FIELD_TYPES, PEOPLE, PEOPLE_RECORDS, TASK_RECORDS, TASKS } from '../testing/fixtures.ts';
import { FALLBACKS } from '../testing/harness.tsx';
import { MESSAGES } from '../testing/render.tsx';
import { focusControl } from '../web/focus.ts';

const MANIFEST = {
  messages: Object.fromEntries(Object.entries(MESSAGES).filter(([, value]) => typeof value === 'string')),
  routes: [
    {
      area: 'app',
      name: 'core.app',
      path: '/app',
      permissions: [],
      target: { kind: 'component', ref: 'kn.page', params: {} },
    },
  ],
};

const NAVIGATION: BlocksNavigation = {
  href: (name) => `/${name}`,
  navigate: () => {},
  openExternal: () => {},
};

function step(id: string, key: string, title: string, children: unknown[], props: Record<string, unknown> = {}) {
  return component(id, 'kn.wizard-step', { key, title, ...props }, { slots: { children } });
}

/** A wizard over a new task's form: Basics (the title, required), Details (the estimate). */
function definition(extra: { readonly steps?: unknown[]; readonly state?: Record<string, unknown> } = {}) {
  const steps = extra.steps ?? [
    step('s1', 'basics', 'Basics', [component('c-title', 'kn.record-control', { field: 'title', required: true })]),
    step('s2', 'details', 'Details', [component('c-estimate', 'kn.record-control', { field: 'estimate' })]),
  ];
  const wizard = component(
    'wiz',
    'kn.wizard',
    { label: 'New task' },
    { slots: { steps }, events: { submit: ['save'], done: ['home'] } },
  );
  const section = component('sec', 'kn.record-section', { title: 'Task' }, { slots: { children: [wizard] } });
  return {
    nodes: [component('form', 'kn.record-form', { collection: 'tasks' }, { slots: { sections: [section] } })],
    actions: { save: { kind: 'submitForm', nodeId: 'form' }, home: { kind: 'navigate', routeId: 'core.app' } },
    state: extra.state ?? {},
  };
}

async function open(extra: Parameters<typeof definition>[0] = {}) {
  const focus = vi.fn((node: string, field: string | undefined) => {
    queueMicrotask(() =>
      focusControl(screen.queryByTestId(`view-node-${node}`), field === undefined ? '' : `record-field-${field}`),
    );
  });
  const harness = await renderCoreView({
    definition: definition(extra),
    server: {
      collections: [
        { schema: TASKS, records: TASK_RECORDS },
        { schema: PEOPLE, records: PEOPLE_RECORDS },
      ],
      fieldTypes: FIELD_TYPES,
    },
    manifest: MANIFEST,
    host: { focus },
    wrap: (children: ReactNode) => (
      <BlocksProvider navigation={NAVIGATION} permissions={ALL_ALLOWED} fallbacks={FALLBACKS} files={NO_FILES}>
        {children}
      </BlocksProvider>
    ),
  });
  await screen.findByTestId('kn-wizard');
  return harness;
}

const wizard = () => screen.getByTestId('kn-wizard');
const current = () => within(wizard()).getByRole('navigation').querySelector('[aria-current="step"]');

describe('kn.wizard', () => {
  it('a step change moves focus to its heading and announces it', async () => {
    const user = userEvent.setup();
    const harness = await open();
    expect(current()).toHaveTextContent('Basics');
    // Only the current step is mounted.
    expect(screen.queryByTestId('field-estimate')).not.toBeInTheDocument();
    await user.click(screen.getByTestId('kn-wizard-next'));
    // R33: the required title blocks Next and takes focus.
    await waitFor(() => expect(harness.host.focus).toHaveBeenCalledWith('form', 'title'));
    expect(current()).toHaveTextContent('Basics');
    await waitFor(() => expect(screen.getByTestId('field-title')).toHaveFocus());
    expect(screen.getByTestId('kn-wizard-problem')).toBeInTheDocument();
    await user.type(screen.getByTestId('field-title'), 'Plan the launch');
    await user.click(screen.getByTestId('kn-wizard-next'));
    await waitFor(() => expect(current()).toHaveTextContent('Details'));
    expect(screen.getByRole('heading', { name: 'Details' })).toHaveFocus();
    expect(within(wizard()).getByRole('status')).toHaveTextContent('Step 2 of 2: Details');
    expect(screen.getByTestId('kn-wizard-step')).toHaveAttribute('data-key', 'details');
    expect(screen.queryByTestId('field-title')).not.toBeInTheDocument();
    // Back never checks and keeps the value in the form's draft.
    await user.click(screen.getByTestId('kn-wizard-back'));
    await waitFor(() => expect(screen.getByTestId('field-title')).toHaveValue('Plan the launch'));
    expect(screen.getByRole('heading', { name: 'Basics' })).toHaveFocus();
  });

  it('Enter in a text input submits nothing; Submit saves the form, then runs done', async () => {
    const user = userEvent.setup();
    const harness = await open();
    await user.type(screen.getByTestId('field-title'), 'Plan the launch{Enter}');
    expect(harness.server.requests.filter((request) => request.method === 'POST')).toHaveLength(0);
    expect(current()).toHaveTextContent('Basics');
    await user.click(screen.getByTestId('kn-wizard-next'));
    await waitFor(() => expect(current()).toHaveTextContent('Details'));
    await user.type(screen.getByTestId('field-estimate'), '5');
    await user.click(screen.getByTestId('kn-wizard-submit'));
    await waitFor(() => expect(harness.host.navigate).toHaveBeenCalled());
    const posts = harness.server.requests.filter(
      (request) => request.method === 'POST' && request.path === '/api/tasks',
    );
    expect(posts).toHaveLength(1);
    expect(posts[0]?.body).toMatchObject({
      data: { attributes: { title: 'Plan the launch', estimate: 5 } },
    });
  });

  it("a required view input and a step's valid binding hold Next", async () => {
    const user = userEvent.setup();
    await open({
      state: { agreed: { schema: { type: 'boolean' }, default: false } },
      steps: [step('s1', 'why', 'Why', [], { valid: { $state: 'agreed' } }), step('s2', 'done', 'Done', [])],
    });
    await user.click(screen.getByTestId('kn-wizard-next'));
    await waitFor(() =>
      expect(screen.getByTestId('kn-wizard-problem')).toHaveTextContent('This step is not complete yet'),
    );
    expect(current()).toHaveTextContent('Why');
  });
});
