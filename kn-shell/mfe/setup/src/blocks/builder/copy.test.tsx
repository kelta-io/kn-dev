// Spec p2/41 → Copy, "In a view" (X16 amending p2/35 R6): the `$message` binding kind, the inline
// copy editor and the order of a save that writes copy and the view.
import { type ApiClient, ApiError, type ViewDefinition } from '@kn/sdk';
import { I18nProvider } from '@kn/ui';
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import type { ReactNode } from 'react';
import { describe, expect, it } from 'vitest';
import { SETUP_MESSAGES } from '../../i18n.ts';
import { BINDING_KINDS, BindingEditor, emptyBinding, isMessage } from './Binding.tsx';
import { Outline } from './Canvas.tsx';
import { BuilderContext } from './context.tsx';
import { Inspector } from './Inspector.tsx';
import type { BuilderNode } from './model.ts';
import { BuilderStore, type Descriptor } from './store.ts';

const HEADER: Descriptor = {
  key: 'kn.page-header',
  displayName: 'Page header',
  category: 'layout',
  version: '1.0.0',
  placements: ['view'],
  propsSchema: {
    type: 'object',
    properties: { title: { type: 'string', title: 'Title', 'x-kn-bindable': true } },
  },
  slots: [],
  events: [],
};

const header = (title: unknown): BuilderNode =>
  ({
    kind: 'component',
    id: 'heading',
    type: 'kn.page-header',
    componentVersion: '1.0.0',
    props: { title },
    slots: {},
    events: {},
  }) as unknown as BuilderNode;

const definitionOf = (nodes: readonly BuilderNode[]): ViewDefinition =>
  ({ schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes }) as unknown as ViewDefinition;

interface Options {
  readonly area?: string;
  readonly locale?: string;
  /** The `ui-messages` rows the filtered list answers, by key. */
  readonly rows?: Readonly<Record<string, { readonly id: string; readonly text: unknown }>>;
  readonly catalog?: Readonly<Record<string, unknown>> | null;
  readonly refuseMessage?: ApiError;
}

interface Call {
  readonly method: string;
  readonly path: string;
  readonly query?: Readonly<Record<string, string>> | undefined;
  readonly body?: unknown;
}

/** A fake API that logs every call in order; validations never answer, so no check interferes. */
function harness(definition: ViewDefinition, options: Options = {}) {
  const calls: Call[] = [];
  const attributes = {
    name: 'core.setup',
    displayName: 'Setup',
    area: options.area ?? 'setup',
    published: true,
    definition,
  };
  const api = {
    get: async (path: string, read?: { query?: Record<string, string> | readonly [string, string][] }) => {
      // The SDK's record API passes its query as pairs; the builder's own reads pass an object.
      const raw = read?.query;
      const query = Array.isArray(raw) ? Object.fromEntries(raw) : (raw as Record<string, string> | undefined);
      const request = { query };
      calls.push({ method: 'GET', path, query });
      if (path === '/api/components') {
        return { data: { data: [{ id: 'c', attributes: HEADER }] }, etag: null };
      }
      if (path === '/api/ui/messages') {
        if (options.catalog === null) {
          throw new ApiError({ kind: 'http', status: 500 });
        }
        return {
          data: {
            data: {
              type: 'ui-message-catalogs',
              id: options.locale ?? 'en',
              attributes: {
                locale: options.locale ?? 'en',
                messages: options.catalog ?? { 'shell.setup.title': 'Setup' },
              },
            },
          },
          etag: null,
        };
      }
      if (path === '/api/ui-messages') {
        const row = options.rows?.[request?.query?.['filter[key][eq]'] ?? ''];
        return {
          data: {
            data: row === undefined ? [] : [{ type: 'ui-messages', id: row.id, attributes: { text: row.text } }],
          },
          etag: null,
        };
      }
      return request?.query?.['filter[name][eq]'] === 'core.setup'
        ? { data: { data: [{ id: 'v1', attributes }] }, etag: null }
        : { data: { data: { id: 'v1', attributes } }, etag: '"1"' };
    },
    post: async (path: string, body: unknown) => {
      calls.push({ method: 'POST', path, body });
      if (path === '/api/ui-view-validations') {
        return new Promise(() => {});
      }
      if (options.refuseMessage !== undefined) {
        throw options.refuseMessage;
      }
      return { data: { data: { id: 'm2', ...(body as { data: object }).data } }, etag: '"1"' };
    },
    patch: async (path: string, body: { data: { attributes: Record<string, unknown> } }) => {
      calls.push({ method: 'PATCH', path, body });
      if (path.startsWith('/api/ui-messages/') && options.refuseMessage !== undefined) {
        throw options.refuseMessage;
      }
      return { data: { data: { id: 'v1', attributes: { ...attributes, ...body.data.attributes } } }, etag: '"2"' };
    },
  } as unknown as ApiClient;
  const store = new BuilderStore(api, 'core.setup', {
    setTimeout: () => undefined,
    clearTimeout: () => {},
    now: () => 0,
  });
  const writes = () => calls.filter((call) => call.method !== 'GET' && call.path !== '/api/ui-view-validations');
  return { store, calls, writes };
}

const shown = (store: BuilderStore, children: ReactNode) =>
  render(
    <I18nProvider messages={SETUP_MESSAGES}>
      <BuilderContext.Provider value={store}>{children}</BuilderContext.Provider>
    </I18nProvider>,
  );

describe('the $message binding', () => {
  it('message_is_a_binding_kind', () => {
    expect(BINDING_KINDS).toContain('$message');
    expect(emptyBinding('$message')).toEqual({ $message: '' });
    expect(isMessage({ $message: 'shell.setup.title' })).toBe(true);
    expect(isMessage({ $route: 'id' })).toBe(false);
    expect(isMessage('Setup')).toBe(false);
  });

  it('message_editor_sets_the_key_and_values_without_formulas', async () => {
    const { store } = harness(definitionOf([]));
    await store.load();
    let value: Readonly<Record<string, unknown>> = { $message: '' };
    const view = shown(store, <BindingEditor value={value} onChange={(next) => (value = next)} />);
    fireEvent.change(screen.getByLabelText('Message key'), { target: { value: 'tenant.greeting' } });
    expect(value).toEqual({ $message: 'tenant.greeting' });
    view.rerender(
      <I18nProvider messages={SETUP_MESSAGES}>
        <BuilderContext.Provider value={store}>
          <BindingEditor value={value} onChange={(next) => (value = next)} />
        </BuilderContext.Provider>
      </I18nProvider>,
    );
    fireEvent.change(screen.getByLabelText('New value name'), { target: { value: 'who' } });
    fireEvent.click(screen.getByRole('button', { name: 'Add value' }));
    expect(value).toEqual({ $message: 'tenant.greeting', values: { who: { $state: '' } } });
    view.rerender(
      <I18nProvider messages={SETUP_MESSAGES}>
        <BuilderContext.Provider value={store}>
          <BindingEditor value={value} onChange={(next) => (value = next)} />
        </BuilderContext.Provider>
      </I18nProvider>,
    );
    const [, valueKind] = screen.getAllByLabelText('Binding kind') as HTMLSelectElement[];
    const offered = [...(valueKind?.options ?? [])].map((option) => option.value);
    expect(offered).toEqual(['$route', '$state', '$source']);
    fireEvent.click(screen.getByRole('button', { name: 'Remove who' }));
    expect(value).toEqual({ $message: 'tenant.greeting' });
  });
});

describe('the inline copy editor', () => {
  it('copy_field_reads_the_catalog_and_patches_the_row_before_the_view', async () => {
    const { store, writes } = harness(definitionOf([header({ $message: 'shell.setup.title' })]), {
      rows: { 'shell.setup.title': { id: 'm1', text: 'Setup' } },
    });
    await store.load();
    act(() => store.select('heading'));
    shown(store, <Inspector />);
    const field = within(screen.getByTestId('builder-inspector')).getByLabelText('Title') as HTMLInputElement;
    expect(field.value).toBe('Setup');
    fireEvent.change(field, { target: { value: 'Administration' } });
    expect(store.get().dirty).toBe(true);
    // The binding is untouched: the edit is copy, not structure.
    expect(store.definition.nodes[0]).toEqual(header({ $message: 'shell.setup.title' }));
    act(() => store.edit((now) => ({ ...now, nodes: [...now.nodes, { ...header('Second'), id: 'second' }] }), 'added'));
    await act(() => store.save());
    expect(writes().map((call) => `${call.method} ${call.path}`)).toEqual([
      'PATCH /api/ui-messages/m1',
      'PATCH /api/ui-views/v1',
    ]);
    expect(writes()[0]?.body).toEqual({
      data: { type: 'ui-messages', id: 'm1', attributes: { text: 'Administration' } },
    });
    expect(store.get().dirty).toBe(false);
    expect(store.copyText('shell.setup.title')).toBe('Administration');
  });

  it('copy_field_finds_the_row_by_key_and_locale', async () => {
    const { store, calls } = harness(definitionOf([header({ $message: 'shell.setup.title' })]), {
      locale: 'nl',
      rows: { 'shell.setup.title': { id: 'm1', text: 'Instellingen' } },
    });
    await store.load();
    act(() => store.setCopy('shell.setup.title', 'Beheer'));
    await act(() => store.save());
    expect(calls.find((call) => call.path === '/api/ui-messages')?.query).toEqual({
      'filter[key][eq]': 'shell.setup.title',
      'filter[locale][eq]': 'nl',
    });
  });

  it('copy_without_a_row_in_the_locale_posts_a_variant_in_the_views_area', async () => {
    const { store, writes } = harness(definitionOf([header({ $message: 'shell.setup.title' })]), {
      locale: 'nl',
    });
    await store.load();
    act(() => store.setCopy('shell.setup.title', 'Beheer'));
    await act(() => store.save());
    expect(writes().map((call) => `${call.method} ${call.path}`)).toEqual(['POST /api/ui-messages']);
    expect(writes()[0]?.body).toEqual({
      data: {
        type: 'ui-messages',
        attributes: { key: 'shell.setup.title', locale: 'nl', area: 'setup', text: 'Beheer' },
      },
    });
  });

  it('copy_of_a_plural_message_edits_its_other_form', async () => {
    const plural = { one: '{count} item', other: '{count} items' };
    const { store, writes } = harness(definitionOf([header({ $message: 'tenant.items' })]), {
      catalog: { 'tenant.items': plural },
      rows: { 'tenant.items': { id: 'm3', text: plural } },
    });
    await store.load();
    expect(store.copyText('tenant.items')).toBe('{count} items');
    act(() => store.setCopy('tenant.items', '{count} things'));
    await act(() => store.save());
    expect(writes()[0]?.body).toMatchObject({
      data: { attributes: { text: { one: '{count} item', other: '{count} things' } } },
    });
  });

  it('a_refused_copy_write_shows_at_the_field_and_stops_the_view_patch', async () => {
    const refusal = new ApiError({
      kind: 'http',
      status: 422,
      errors: [
        {
          status: '422',
          code: 'message_placeholders',
          detail: 'Keep the placeholders {count}',
          source: { pointer: '/data/attributes/text' },
        },
      ],
    });
    const { store, writes } = harness(definitionOf([header({ $message: 'shell.setup.title' })]), {
      rows: { 'shell.setup.title': { id: 'm1', text: 'Setup' } },
      refuseMessage: refusal,
    });
    await store.load();
    act(() => store.select('heading'));
    shown(store, <Inspector />);
    const field = screen.getByLabelText('Title');
    fireEvent.change(field, { target: { value: 'Broken' } });
    await act(() => store.save());
    expect(writes().map((call) => `${call.method} ${call.path}`)).toEqual(['PATCH /api/ui-messages/m1']);
    expect(screen.getByText('Keep the placeholders {count}')).toBeTruthy();
    expect(field.getAttribute('aria-invalid')).toBe('true');
    expect(store.get().dirty).toBe(true);
    expect(store.get().saving).toBe(false);
    // Typing again clears the refusal.
    fireEvent.change(field, { target: { value: 'Broken again' } });
    expect(screen.queryByText('Keep the placeholders {count}')).toBeNull();
  });

  it('a_literal_prop_stays_a_literal', async () => {
    const { store, writes } = harness(definitionOf([header('Setup')]));
    await store.load();
    act(() => store.select('heading'));
    shown(store, <Inspector />);
    const field = screen.getByLabelText('Title') as HTMLInputElement;
    fireEvent.change(field, { target: { value: 'Administration' } });
    await act(() => store.save());
    expect(writes().map((call) => `${call.method} ${call.path}`)).toEqual(['PATCH /api/ui-views/v1']);
    expect(store.definition.nodes[0]).toEqual(header('Administration'));
  });

  it('without_a_catalog_the_copy_is_not_editable', async () => {
    const { store } = harness(definitionOf([header({ $message: 'shell.setup.title' })]), { catalog: null });
    await store.load();
    expect(store.get().phase).toBe('ready');
    act(() => store.select('heading'));
    shown(store, <Inspector />);
    expect(screen.queryByLabelText('Title')).toBeNull();
    expect((screen.getByLabelText('Message key') as HTMLInputElement).value).toBe('shell.setup.title');
  });
});

describe('the canvas', () => {
  it('canvas_shows_message_copy_and_a_missing_key_visibly', async () => {
    const text = (id: string, key: string) =>
      ({ kind: 'text', id, value: { $message: key } }) as unknown as BuilderNode;
    const { store } = harness(definitionOf([text('known', 'shell.setup.title'), text('missing', 'tenant.absent')]), {
      area: 'app',
    });
    await store.load();
    shown(store, <Outline />);
    expect(screen.getByTestId('builder-node-known')).toHaveTextContent('Setup');
    expect(screen.getByTestId('builder-node-missing')).toHaveTextContent('tenant.absent');
    act(() => store.setCopy('shell.setup.title', 'Administration'));
    expect(screen.getByTestId('builder-node-known')).toHaveTextContent('Administration');
  });
});
