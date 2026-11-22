/** The view inputs in a mounted view and in the checker (kn-dev spec p6/06 C17). */
import type {
  ViewDefinition,
  ViewDefinitionComponentNode,
  ViewDefinitionNode,
  ViewRenderDocumentEffectiveLimits,
} from '@kn/sdk';
import { act, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { sampleServer } from '../testing/harness.tsx';
import { renderBlock } from '../testing/render.tsx';
import { catalogProblems, structureProblems } from './check.ts';
import type { ViewAdapters } from './controller.ts';
import { createViewRegistry } from './registry.tsx';
import type { AdmittedView } from './render.ts';
import { ViewRuntime } from './ViewRuntime.tsx';

const LIMITS: ViewRenderDocumentEffectiveLimits = {
  maxBytes: 262144,
  maxNodes: 500,
  maxDepth: 32,
  maxSources: 12,
  maxActions: 64,
  maxSourceConcurrency: 4,
  maxSourcePageSize: 200,
  maxBindingSegments: 16,
  sourceTimeoutMs: 5000,
  maxActionsPerEvent: 8,
};

function view(definition: Partial<ViewDefinition>): AdmittedView {
  return {
    name: 'core.sample',
    area: 'app',
    contentHash: 'a'.repeat(64),
    definition: { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes: [], ...definition },
    limits: LIMITS,
    subjectId: 'subject',
    tenantId: 'tenant',
  };
}

const text = (id: string, value: unknown): ViewDefinitionNode => ({ kind: 'text', id, value }) as ViewDefinitionNode;

function component(
  id: string,
  type: string,
  over: Partial<ViewDefinitionComponentNode> = {},
): ViewDefinitionComponentNode {
  return { kind: 'component', id, type, componentVersion: '1.0.0', props: {}, slots: {}, events: {}, ...over };
}

const button = (id: string, label: string, actions: readonly string[]) =>
  component(id, 'kn.button', { slots: { children: [text(`${id}Label`, label)] }, events: { click: [...actions] } });

const settled = () =>
  act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0));
  });

const registry = createViewRegistry();
const contractOf = (key: string) => registry.get(key);

describe('view inputs in a view (kn-dev spec p6/06 C17)', () => {
  it('a dialog input feeds an invoke input; setState clears it and closeDialog closes it', async () => {
    const user = userEvent.setup();
    const reply = vi.fn<(input: Readonly<Record<string, unknown>>) => Promise<void>>(async () => {});
    const adapters: ViewAdapters = { module: (operation) => (operation === 'support.reply' ? reply : undefined) };
    const definition = view({
      state: { replyBody: { schema: { type: 'string', maxLength: 4000 }, default: '' } },
      actions: {
        open: { kind: 'openDialog', nodeId: 'replyDialog' },
        send: {
          kind: 'invoke',
          adapter: 'module',
          operation: 'support.reply',
          input: { body: { $state: 'replyBody' } },
        },
        clear: { kind: 'setState', name: 'replyBody', value: '' },
        close: { kind: 'closeDialog', nodeId: 'replyDialog' },
      },
      nodes: [
        button('opener', 'Reply', ['open']),
        component('replyDialog', 'kn.section', {
          props: { title: 'Reply to the customer' },
          slots: {
            children: [
              component('body', 'kn.text-input', { props: { state: 'replyBody', label: 'Message', multiline: true } }),
              button('sender', 'Send', ['send', 'clear', 'close']),
            ],
          },
        }),
      ],
    });
    expect(structureProblems(definition.definition)).toEqual([]);
    expect(catalogProblems(definition.definition, contractOf)).toEqual([]);
    renderBlock(<ViewRuntime view={definition} routeParams={{}} principalKey="tenant:one" adapters={adapters} />, {
      server: sampleServer(),
    });
    await settled();
    await user.click(screen.getByRole('button', { name: 'Reply' }));
    await settled();
    const dialog = screen.getByRole('dialog');
    const box = within(dialog).getByRole('textbox', { name: 'Message' });
    expect(box).toHaveAttribute('data-testid', 'view-node-body-field-control');
    await user.type(box, 'Thanks, fixed.');
    await user.click(within(dialog).getByRole('button', { name: 'Send' }));
    await settled();
    expect(reply).toHaveBeenCalledOnce();
    expect(reply).toHaveBeenCalledWith({ body: 'Thanks, fixed.' }, expect.anything());
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    // Opened again, the entry was cleared by setState.
    await user.click(screen.getByRole('button', { name: 'Reply' }));
    await settled();
    expect(within(screen.getByRole('dialog')).getByRole('textbox', { name: 'Message' })).toHaveValue('');
  });

  it('a preview edits inputs and invokes nothing', async () => {
    const user = userEvent.setup();
    const onInert = vi.fn();
    const choose = vi.fn();
    const definition = view({
      state: { pick: { schema: { type: ['string', 'null'], maxLength: 10 }, default: null } },
      actions: {
        run: { kind: 'invoke', adapter: 'module', operation: 'demo.run', input: { pick: { $state: 'pick' } } },
      },
      nodes: [
        component('choice', 'kn.choice-input', {
          props: { state: 'pick', label: 'Pick', options: [{ value: 'a', label: 'A' }] },
        }),
        text('shown', { $state: 'pick' }),
        button('go', 'Go', ['run']),
      ],
    });
    renderBlock(
      <ViewRuntime
        view={definition}
        routeParams={{}}
        principalKey="tenant:one"
        adapters={{ module: () => choose }}
        preview={{ onInert }}
      />,
      { server: sampleServer() },
    );
    await settled();
    await user.selectOptions(screen.getByRole('combobox', { name: 'Pick' }), 'A');
    await settled();
    expect(screen.getByTestId('view-node-shown')).toHaveTextContent('a');
    await user.click(screen.getByRole('button', { name: 'Go' }));
    await settled();
    expect(choose).not.toHaveBeenCalled();
    expect(onInert).toHaveBeenCalledWith('invoke');
  });

  it('an input whose entry is undeclared or not a string is a node-local error', async () => {
    const definition = view({
      state: { flag: { schema: { type: 'boolean' }, default: false } },
      nodes: [
        component('missing', 'kn.text-input', { props: { state: 'nothing', label: 'Missing' } }),
        component('wrong', 'kn.text-input', { props: { state: 'flag', label: 'Wrong' } }),
        text('fine', 'still here'),
      ],
    });
    renderBlock(<ViewRuntime view={definition} routeParams={{}} principalKey="tenant:one" />, {
      server: sampleServer(),
    });
    await settled();
    expect(screen.getByTestId('view-node-missing-error')).toBeInTheDocument();
    expect(screen.getByTestId('view-node-wrong-error')).toBeInTheDocument();
    expect(screen.queryByRole('textbox')).not.toBeInTheDocument();
    expect(screen.getByText('still here')).toBeInTheDocument();
  });
});

describe('the checker (kn-dev spec p6/06 C17)', () => {
  const input = (type: string, state: string, more: Readonly<Record<string, unknown>> = {}) =>
    component('field', type, { props: { state, label: 'Field', ...more } });
  const definition = (state: Readonly<Record<string, unknown>>, node: ViewDefinitionComponentNode) => ({
    schemaVersion: 1,
    state,
    sources: {},
    actions: {},
    nodes: [node],
  });
  const at = '/nodes/0/props/state';
  const record = { collection: 'people', displayFields: ['name'] };
  const choice = { options: [{ value: 'a', label: 'A' }] };

  it.each([
    ['kn.text-input', {}],
    ['kn.choice-input', choice],
    ['kn.record-input', record],
  ])('%s needs a declared string entry', (type, more) => {
    const strings = {
      text: { schema: { type: 'string', maxLength: 10 }, default: '' },
      maybe: { schema: { type: ['string', 'null'], maxLength: 10 }, default: null },
      count: { schema: { type: 'integer', minimum: 0, maximum: 9 }, default: 0 },
      flag: { schema: { type: ['boolean', 'null'] }, default: null },
    };
    for (const name of ['text', 'maybe']) {
      const good = definition(strings, input(type, name, more));
      expect(structureProblems(good)).toEqual([]);
      expect(catalogProblems(good, contractOf)).toEqual([]);
    }
    expect(catalogProblems(definition(strings, input(type, 'absent', more)), contractOf)).toEqual([
      { code: 'VIEW_STATE_UNRESOLVED', pointer: at },
    ]);
    for (const name of ['count', 'flag']) {
      expect(catalogProblems(definition(strings, input(type, name, more)), contractOf)).toEqual([
        { code: 'VIEW_STATE_ASSIGNMENT', pointer: at },
      ]);
    }
  });

  it('takes the entry literally: a binding is no state name', () => {
    const bound = definition({}, input('kn.text-input', '', { state: { $route: 'x' } }));
    expect(catalogProblems(bound, contractOf)).toContainEqual({ code: 'VIEW_BINDING_POSITION', pointer: at });
  });
});
