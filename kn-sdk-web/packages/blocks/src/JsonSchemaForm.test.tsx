import { focusManager } from '@tanstack/react-query';
import { act, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { type ReactNode, useState } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { type FormSchema, JsonSchemaForm, type JsonSchemaFormProps } from './JsonSchemaForm.tsx';
import { errorResponse, FAKE_SLUG, type FakeRequest, jsonResponse } from './testing/fakeServer.ts';
import { sampleServer } from './testing/harness.tsx';
import { renderBlock } from './testing/render.tsx';
// The component loads these as lazy chunks: loaded here, a query's wait never spends its time on them.
import './field-binder/FieldBinder.tsx';
import './field-binder/FieldPicker.tsx';
import './formula/FormulaEditor.tsx';
import './icon-picker/IconPicker.tsx';
import './schema-form/FieldMapControl.tsx';
import './schema-form/FieldRefControls.tsx';

const SCHEMA: FormSchema = {
  type: 'object',
  required: ['title'],
  properties: {
    zeta: { type: 'string', title: 'Zeta', 'x-kn-order': 2 },
    title: { type: 'string', title: 'Title', 'x-kn-order': 0 },
    size: { enum: ['sm', 'md'], title: 'Size', default: 'md', 'x-kn-order': 1 },
    gap: { type: 'number', title: 'Gap', default: 4 },
    open: { type: 'boolean', title: 'Open' },
    notes: { type: 'string', title: 'Notes', 'x-kn-widget': 'textarea' },
    nested: { type: 'object', title: 'Nested', properties: { label: { type: 'string', title: 'Label' } } },
    tags: { type: 'array', title: 'Tags', items: { type: 'string' } },
    free: { title: 'Free' },
  },
};

function Harness({
  initial = {},
  onValue,
  ...rest
}: {
  readonly initial?: Readonly<Record<string, unknown>>;
  readonly onValue: (value: Readonly<Record<string, unknown>>) => void;
} & Partial<JsonSchemaFormProps>): ReactNode {
  const [value, setValue] = useState(initial);
  return (
    <JsonSchemaForm
      schema={SCHEMA}
      idPrefix="form"
      value={value}
      onChange={(next) => {
        setValue(next);
        onValue(next);
      }}
      {...rest}
    />
  );
}

it('moves an array item one position in an editable layout', async () => {
  const onValue = vi.fn();
  renderBlock(<Harness initial={{ tags: ['first', 'second'] }} reorderableArrays onValue={onValue} />);
  expect(screen.getByRole('button', { name: 'Move Tags 1 up' })).toBeDisabled();
  await userEvent.setup().click(screen.getByRole('button', { name: 'Move Tags 2 up' }));
  expect(onValue).toHaveBeenLastCalledWith({ tags: ['second', 'first'] });
});

interface TemplateRow {
  readonly key: string;
  readonly locale: string;
  readonly name: string;
  readonly variables: FormSchema;
}

const NUMBER = (title: string): FormSchema => ({
  type: 'object',
  required: ['number'],
  additionalProperties: false,
  properties: { number: { type: 'string', title } },
});

/** Variants of three keys; the tenant's default `de_CH` chooses `de`, then the module's `en`. */
const TEMPLATES: readonly TemplateRow[] = [
  { key: 'case.opened', locale: 'en', name: 'Case opened', variables: NUMBER('Number') },
  { key: 'case.opened', locale: 'de', name: 'Fall eröffnet', variables: NUMBER('Nummer') },
  {
    key: 'case.closed',
    locale: 'en',
    name: 'Case closed',
    variables: { type: 'object', properties: { reason: { type: 'string', title: 'Reason' } } },
  },
  { key: 'welcome', locale: 'fr', name: 'Bienvenue', variables: { type: 'object' } },
];

/** A server whose `message-templates` are `rows` (read at each request) and whose defaults are `de_CH`, `en`. */
function templatesServer(rows: () => readonly TemplateRow[], fail = false) {
  return sampleServer({
    intercept: (request: FakeRequest) => {
      if (request.path === '/api/message-templates') {
        if (fail) {
          return errorResponse(403, 'FORBIDDEN', 'No access');
        }
        const data = rows().map((row, index) => ({
          type: 'message-templates',
          id: `t${index}`,
          attributes: row,
          links: { self: `/${FAKE_SLUG}/api/message-templates/t${index}` },
        }));
        return jsonResponse(200, { data, links: { next: null } });
      }
      if (request.path === '/api/admin/settings') {
        const data = [
          ['users.locale.default', 'de_CH'],
          ['notify.templates.default-locale', 'en'],
        ].map(([key, value]) => ({
          type: 'effective-settings',
          id: key,
          attributes: { key, value, source: 'TENANT' },
        }));
        return jsonResponse(200, { data });
      }
      return undefined;
    },
  });
}

const KEY: FormSchema = { type: 'string', title: 'Template', 'x-kn-widget': 'template-key' };
const VARIABLES: FormSchema = {
  type: 'object',
  title: 'Variables',
  'x-kn-widget': 'template-variables',
  'x-kn-template-from': 'templateKey',
};

afterEach(() => focusManager.setFocused(undefined));

describe('JsonSchemaForm', () => {
  it('edits a formula.boolean value in the formula editor, with BOOLEAN fixed', async () => {
    const onValue = vi.fn();
    const schema: FormSchema = {
      type: 'object',
      properties: { condition: { type: 'string', title: 'Condition', 'x-kn-widget': 'formula.boolean' } },
    };
    renderBlock(<Harness schema={schema} initial={{ condition: 'a' }} onValue={onValue} />);
    expect(await screen.findByTestId('formula-editor')).toBeInTheDocument();
    const select = screen.getByRole('combobox');
    expect(select).toHaveValue('BOOLEAN');
    expect(select).toBeDisabled();
    await userEvent.type(screen.getByRole('textbox'), 'b');
    expect(onValue).toHaveBeenLastCalledWith({ condition: 'ab' });
  });

  it('orders fields by x-kn-order and marks a required one', () => {
    renderBlock(<Harness onValue={() => {}} />);
    const labels = screen.getAllByRole('textbox').map((box) => box.getAttribute('id'));
    expect(labels.slice(0, 2)).toEqual(['form-title', 'form-zeta']);
    expect(screen.getByLabelText(/Title/)).toHaveAttribute('aria-required', 'true');
  });

  it('shows a default without writing it, and an emptied value removes its key', async () => {
    const user = userEvent.setup();
    const onValue = vi.fn();
    renderBlock(<Harness onValue={onValue} />);
    expect(screen.getByLabelText('Gap')).toHaveAttribute('placeholder', '4');
    expect(onValue).not.toHaveBeenCalled();
    await user.type(screen.getByLabelText('Gap'), '8');
    expect(onValue).toHaveBeenLastCalledWith({ gap: 8 });
    await user.clear(screen.getByLabelText('Gap'));
    expect(onValue).toHaveBeenLastCalledWith({});
  });

  it('edits enums, booleans, nested objects and lists', async () => {
    const user = userEvent.setup();
    const onValue = vi.fn();
    renderBlock(<Harness onValue={onValue} />);
    await user.selectOptions(screen.getByLabelText('Size'), 'sm');
    await user.click(screen.getByLabelText('Open'));
    await user.type(screen.getByLabelText('Label'), 'x');
    await user.click(screen.getByRole('button', { name: 'Add Tags' }));
    await user.type(screen.getByLabelText('Tags 1'), 'y');
    expect(onValue).toHaveBeenLastCalledWith({ size: 'sm', open: true, nested: { label: 'x' }, tags: ['y'] });
    await user.click(screen.getByRole('button', { name: 'Remove Tags 1' }));
    expect(onValue).toHaveBeenLastCalledWith({ size: 'sm', open: true, nested: { label: 'x' } });
  });

  it('keeps JSON text that does not parse, with an error, and writes nothing', async () => {
    const user = userEvent.setup();
    const onValue = vi.fn();
    renderBlock(<Harness onValue={onValue} />);
    await user.type(screen.getByLabelText('Free'), '[[1');
    expect(screen.getByRole('alert')).toHaveTextContent('valid JSON');
    expect(onValue).not.toHaveBeenCalled();
  });

  it('shows errors at their pointers and lets a host wrap a field', () => {
    renderBlock(
      <Harness
        onValue={() => {}}
        errors={{ '/title': 'Too short' }}
        renderField={(field) => (
          <div key={field.name} data-testid={`wrapped${field.pointer.replaceAll('/', '-')}`}>
            {field.control}
          </div>
        )}
      />,
    );
    expect(screen.getByRole('alert')).toHaveTextContent('Too short');
    expect(screen.getByTestId('wrapped-nested-label')).toBeInTheDocument();
  });

  it("field-names offers the context collection's fields", async () => {
    const user = userEvent.setup();
    const onValue = vi.fn();
    const schema: FormSchema = {
      type: 'object',
      properties: {
        fields: { type: 'array', title: 'Fields', items: { type: 'string' }, 'x-kn-widget': 'field-names' },
      },
    };
    const { server } = renderBlock(<Harness schema={schema} collection="tasks" onValue={onValue} />);
    const group = await screen.findByRole('group', { name: 'Fields' });
    expect(within(group).getByRole('checkbox', { name: 'Title' })).toBeInTheDocument();
    expect(within(group).getByRole('checkbox', { name: 'Estimate (hours)' })).toBeInTheDocument();
    expect(server.requests.map((request) => request.path)).toContain('/api/collection-definitions/tasks');
    await user.click(within(group).getByRole('checkbox', { name: 'Done' }));
    await user.click(within(group).getByRole('checkbox', { name: 'Title' }));
    expect(onValue).toHaveBeenLastCalledWith({ fields: ['title', 'done'] });
    await user.click(within(group).getByRole('checkbox', { name: 'Title' }));
    await user.click(within(group).getByRole('checkbox', { name: 'Done' }));
    expect(onValue).toHaveBeenLastCalledWith({});
  });

  it("field-map keys are the context collection's fields", async () => {
    const user = userEvent.setup();
    const onValue = vi.fn();
    const schema: FormSchema = {
      type: 'object',
      properties: { attributes: { type: 'object', title: 'Attributes', 'x-kn-widget': 'field-map' } },
    };
    renderBlock(<Harness schema={schema} collection="tasks" onValue={onValue} />);
    const open = async () =>
      user.click(await screen.findByRole('button', { name: /^Add a field to Attributes, Choose a field/ }));
    const add = async (name: string) => {
      await open();
      await user.click(await screen.findByTestId(`field-binder-row-${name}`));
    };
    const offered = () =>
      screen.getAllByRole('treeitem').map((row) => row.dataset.testid?.replace('field-binder-row-', ''));
    await open();
    await screen.findByTestId('field-binder-row-title');
    expect(offered()).toEqual([
      'title',
      'notes',
      'estimate',
      'budget',
      'done',
      'dueOn',
      'remindAt',
      'details',
      'owner',
    ]);
    await user.click(screen.getByTestId('field-binder-row-title'));
    await user.type(await screen.findByRole('textbox', { name: 'Title' }), 'x');
    await add('done');
    await user.click(await screen.findByRole('checkbox', { name: 'Done' }));
    await add('estimate');
    await user.type(await screen.findByRole('spinbutton', { name: 'Estimate (hours)' }), '3');
    expect(onValue).toHaveBeenLastCalledWith({ attributes: { title: 'x', done: true, estimate: 3 } });
    await open();
    await screen.findByTestId('field-binder-row-notes');
    expect(offered()).not.toContain('title');
    await user.keyboard('{Escape}');
    await user.click(screen.getByRole('button', { name: 'Remove Title' }));
    await user.click(screen.getByRole('button', { name: 'Remove Done' }));
    await user.click(screen.getByRole('button', { name: 'Remove Estimate (hours)' }));
    expect(onValue).toHaveBeenLastCalledWith({});
  });

  it('x-kn-record-from lets a field-map entry read a field of the record', async () => {
    const user = userEvent.setup();
    const onValue = vi.fn();
    const schema: FormSchema = {
      type: 'object',
      properties: {
        set: { type: 'object', title: 'Set', 'x-kn-widget': 'field-map', 'x-kn-record-from': 'collection' },
      },
    };
    const initial = { set: { title: { $record: 'notes' }, done: true } };
    renderBlock(
      <Harness
        schema={schema}
        collection="tasks"
        attributes={{ collection: 'tasks' }}
        initial={initial}
        onValue={onValue}
      />,
    );
    await user.click(await screen.findByRole('button', { name: /^Title from the record, Notes/ }));
    await user.click(await screen.findByTestId('field-binder-row-details'));
    expect(onValue).toHaveBeenLastCalledWith({ set: { title: { $record: 'details' }, done: true } });
    await user.click(screen.getByRole('button', { name: /^Done from the record, Choose a field/ }));
    await user.click(await screen.findByTestId('field-binder-row-done'));
    expect(onValue).toHaveBeenLastCalledWith({ set: { title: { $record: 'details' }, done: { $record: 'done' } } });
    // The picker keeps its place, so focus stays on it when the value becomes a field of the record.
    await waitFor(() => expect(screen.getByRole('button', { name: /^Done from the record, Done/ })).toHaveFocus());
    expect(screen.getAllByText('From the record')).toHaveLength(2);
  });

  it('x-kn-collection-from lists the fields of the collection its sibling names', async () => {
    const schema: FormSchema = {
      type: 'object',
      properties: {
        collection: { type: 'string', title: 'Collection' },
        attributes: {
          type: 'object',
          title: 'Attributes',
          'x-kn-widget': 'field-map',
          'x-kn-collection-from': 'collection',
        },
      },
    };
    const { server } = renderBlock(
      <Harness schema={schema} collection="tasks" initial={{ collection: 'people' }} onValue={() => {}} />,
    );
    await userEvent.click(await screen.findByRole('button', { name: /^Add a field to Attributes, Choose a field/ }));
    expect(await screen.findByTestId('field-binder-row-name')).toBeInTheDocument();
    expect(screen.queryByTestId('field-binder-row-title')).not.toBeInTheDocument();
    expect(server.requests.map((request) => request.path)).not.toContain('/api/collection-definitions/tasks');
  });

  it('a widget whose sibling names no plain collection is JSON text, and says why', async () => {
    const user = userEvent.setup();
    const onValue = vi.fn();
    const schema: FormSchema = {
      type: 'object',
      properties: {
        attributes: {
          type: 'object',
          title: 'Attributes',
          'x-kn-widget': 'field-map',
          'x-kn-collection-from': 'collection',
        },
      },
    };
    const { server } = renderBlock(
      <Harness schema={schema} collection="tasks" initial={{ 'collection.$': '$.input.target' }} onValue={onValue} />,
    );
    const box = screen.getByRole('textbox', { name: 'Attributes' });
    expect(box).toHaveAccessibleDescription(/No collection to list fields from/);
    await user.click(box);
    await user.paste('{"title":"x"}');
    expect(onValue).toHaveBeenLastCalledWith({ 'collection.$': '$.input.target', attributes: { title: 'x' } });
    expect(server.requests.some((request) => request.path.startsWith('/api/collection-definitions'))).toBe(false);
  });

  it('a collection whose definition cannot be read leaves field-names as JSON text', async () => {
    const schema: FormSchema = {
      type: 'object',
      properties: {
        fields: { type: 'array', title: 'Fields', items: { type: 'string' }, 'x-kn-widget': 'field-names' },
      },
    };
    renderBlock(<Harness schema={schema} collection="missing" initial={{ fields: ['a'] }} onValue={() => {}} />);
    const box = await screen.findByRole('textbox', { name: 'Fields' });
    expect(box).toHaveAccessibleDescription(/The fields of missing could not be read/);
    expect(box).toHaveValue(JSON.stringify(['a'], null, 2));
  });

  it('template-key lists each key once with its default-locale name', async () => {
    const user = userEvent.setup();
    const onValue = vi.fn();
    let rows = TEMPLATES;
    const server = templatesServer(() => rows);
    const schema: FormSchema = { type: 'object', properties: { templateKey: KEY } };
    renderBlock(<Harness schema={schema} onValue={onValue} />, { server });
    const select = await screen.findByRole('combobox', { name: 'Template' });
    expect(
      within(select)
        .getAllByRole('option')
        .map((option) => [option.getAttribute('value'), option.textContent]),
    ).toEqual([
      ['', 'Choose a template…'],
      ['case.closed', 'Case closed'],
      ['case.opened', 'Fall eröffnet'],
      ['welcome', 'welcome'],
    ]);
    const read = server.requests.find((request) => request.path === '/api/message-templates');
    expect(read?.url.searchParams.get('fields[message-templates]')).toBe('key,locale,name,variables');
    await user.selectOptions(select, 'case.opened');
    expect(onValue).toHaveBeenLastCalledWith({ templateKey: 'case.opened' });
    const link = screen.getByRole('link', { name: 'New template' });
    expect(link).toHaveAttribute('href', '/core.config.new/message-templates');
    expect(link).toHaveAttribute('target', '_blank');
    rows = [...TEMPLATES, { key: 'case.reopened', locale: 'en', name: 'Case reopened', variables: { type: 'object' } }];
    act(() => {
      focusManager.setFocused(false);
      focusManager.setFocused(true);
    });
    expect(await screen.findByRole('option', { name: 'Case reopened' })).toBeInTheDocument();
    expect(screen.getByRole('combobox', { name: 'Template' })).toHaveValue('case.opened');
  });

  it('template-key keeps a key the tenant lacks, and is text when the templates cannot be read', async () => {
    const schema: FormSchema = { type: 'object', properties: { templateKey: KEY } };
    const { unmount } = renderBlock(<Harness schema={schema} initial={{ templateKey: 'gone' }} onValue={() => {}} />, {
      server: templatesServer(() => TEMPLATES),
    });
    expect(await screen.findByRole('option', { name: 'gone' })).toBeInTheDocument();
    expect(screen.getByRole('combobox', { name: 'Template' })).toHaveValue('gone');
    unmount();
    renderBlock(<Harness schema={schema} initial={{ templateKey: 'gone' }} onValue={() => {}} />, {
      server: templatesServer(() => TEMPLATES, true),
    });
    const box = await screen.findByRole('textbox', { name: 'Template' });
    expect(box).toHaveValue('gone');
    expect(box).toHaveAccessibleDescription(/The templates could not be read/);
  });

  it('template-variables follows the sibling key', async () => {
    const user = userEvent.setup();
    const onValue = vi.fn();
    const schema: FormSchema = { type: 'object', properties: { templateKey: KEY, variables: VARIABLES } };
    renderBlock(
      <Harness
        schema={schema}
        initial={{ templateKey: 'case.opened' }}
        onValue={onValue}
        renderField={(field) => (
          <div key={field.pointer} data-testid={`wrapped${field.pointer.replaceAll('/', '-')}`}>
            {field.control}
          </div>
        )}
      />,
      { server: templatesServer(() => TEMPLATES) },
    );
    const group = await screen.findByRole('group', { name: 'Variables' });
    const number = within(group).getByRole('textbox', { name: /Nummer/ });
    expect(number).toHaveAttribute('aria-required', 'true');
    expect(screen.getByTestId('wrapped-variables-number')).toBeInTheDocument();
    await user.type(number, 'C-1');
    expect(onValue).toHaveBeenLastCalledWith({ templateKey: 'case.opened', variables: { number: 'C-1' } });
    await user.selectOptions(screen.getByRole('combobox', { name: 'Template' }), 'case.closed');
    expect(within(group).getByRole('textbox', { name: 'Reason' })).toBeInTheDocument();
    expect(within(group).queryByRole('textbox', { name: /Nummer/ })).not.toBeInTheDocument();
    await user.selectOptions(screen.getByRole('combobox', { name: 'Template' }), 'welcome');
    expect(await screen.findByRole('textbox', { name: 'Variables' })).toHaveAccessibleDescription(
      /No variant of welcome for the default locale/,
    );
  });

  it('a dynamic key gives a JSON editor', async () => {
    const user = userEvent.setup();
    const onValue = vi.fn();
    const schema: FormSchema = {
      type: 'object',
      properties: { templateKey: { type: 'string' }, variables: VARIABLES },
    };
    const server = templatesServer(() => TEMPLATES);
    renderBlock(
      <Harness schema={schema} initial={{ 'templateKey.$': '$.record.attributes.template' }} onValue={onValue} />,
      { server },
    );
    const box = screen.getByRole('textbox', { name: 'Variables' });
    expect(box).toHaveAccessibleDescription(/No template key to read variables from/);
    await user.click(box);
    await user.paste('{"number":"C-1"}');
    expect(onValue).toHaveBeenLastCalledWith({
      'templateKey.$': '$.record.attributes.template',
      variables: { number: 'C-1' },
    });
    expect(server.requests.some((request) => request.path === '/api/message-templates')).toBe(false);
  });
});

// Kn-dev spec p8/14 R13: every member marked `x-kn-icon` gets the icon picker, loaded lazily.
it('x-kn-icon draws the picker', async () => {
  const user = userEvent.setup();
  const onValue = vi.fn();
  renderBlock(
    <Harness
      schema={{
        type: 'object',
        properties: {
          icon: { type: 'string', title: 'Icon', maxLength: 50, 'x-kn-icon': true },
          plain: { type: 'string', title: 'Plain' },
        },
      }}
      initial={{ icon: 'house' }}
      onValue={onValue}
    />,
  );
  const trigger = await screen.findByTestId('kn-icon-picker-trigger');
  // The Field's label names the picker's trigger; a plain string stays a text input.
  expect(screen.getByLabelText('Icon')).toBe(trigger);
  expect(trigger).toHaveTextContent('house');
  expect(screen.getByLabelText('Plain').tagName).toBe('INPUT');
  await user.click(trigger);
  // The search renders before the lazy icon list loads.
  await screen.findByTestId('kn-icon-picker-grid', {}, { timeout: 4000 });
  await user.type(screen.getByTestId('kn-icon-picker-search'), 'rocket');
  await user.click(await screen.findByRole('button', { name: 'rocket' }));
  expect(onValue).toHaveBeenLastCalledWith({ icon: 'rocket' });
  await user.click(screen.getByTestId('kn-icon-picker-clear'));
  expect(onValue).toHaveBeenLastCalledWith({});
});

// kn-dev spec p8/43 R3.
it('a unique list of enum values is checkboxes', async () => {
  const user = userEvent.setup();
  const onValue = vi.fn();
  const grants = { type: 'array', uniqueItems: true, items: { enum: ['code', 'refresh', 'machine'] } };
  renderBlock(
    <Harness
      schema={{
        type: 'object',
        required: ['needed'],
        properties: { needed: { ...grants, title: 'Needed' }, spare: { ...grants, title: 'Spare' } },
      }}
      onValue={onValue}
    />,
  );
  const needed = within(await screen.findByRole('group', { name: /^Needed/ }));
  await user.click(needed.getByRole('checkbox', { name: 'refresh' }));
  await user.click(needed.getByRole('checkbox', { name: 'code' }));
  // In the schema's order, whatever the order they were ticked in.
  expect(onValue).toHaveBeenLastCalledWith({ needed: ['code', 'refresh'] });
  const spare = within(screen.getByRole('group', { name: 'Spare' })).getByRole('checkbox', { name: 'machine' });
  await user.click(spare);
  await user.click(spare);
  expect(onValue).toHaveBeenLastCalledWith({ needed: ['code', 'refresh'] });
  await user.click(needed.getByRole('checkbox', { name: 'code' }));
  await user.click(needed.getByRole('checkbox', { name: 'refresh' }));
  expect(onValue).toHaveBeenLastCalledWith({ needed: [] });
});

it("a list item's JSON text moves and goes with it", async () => {
  const user = userEvent.setup();
  const onValue = vi.fn();
  renderBlock(
    <Harness
      reorderableArrays
      initial={{ rows: [{ body: { a: 1 } }, { body: { b: 2 } }] }}
      schema={{
        type: 'object',
        properties: {
          rows: {
            type: 'array',
            title: 'Rows',
            items: { type: 'object', properties: { body: { type: 'object', title: 'Body' } } },
          },
        },
      }}
      onValue={onValue}
    />,
  );
  const texts = () => screen.getAllByRole('textbox', { name: 'Body' }).map((box) => (box as HTMLTextAreaElement).value);
  await user.click(await screen.findByRole('button', { name: 'Move Rows 2 up' }));
  expect(texts().map((text) => JSON.parse(text))).toEqual([{ b: 2 }, { a: 1 }]);
  await user.click(screen.getByRole('button', { name: 'Remove Rows 1' }));
  expect(texts().map((text) => JSON.parse(text))).toEqual([{ a: 1 }]);
  expect(onValue).toHaveBeenLastCalledWith({ rows: [{ body: { a: 1 } }] });
});

it('a required checkbox answers false before it is ticked', async () => {
  const user = userEvent.setup();
  const onValue = vi.fn();
  renderBlock(
    <Harness
      schema={{
        type: 'object',
        required: ['create', 'name'],
        properties: { create: { type: 'boolean', title: 'Create' }, name: { type: 'string', title: 'Name' } },
      }}
      onValue={onValue}
    />,
  );
  await user.type(await screen.findByRole('textbox', { name: /^Name/ }), 'x');
  expect(onValue).toHaveBeenLastCalledWith({ create: false, name: 'x' });
});

it('x-kn-ref finds any row by its natural key', async () => {
  const user = userEvent.setup();
  const onValue = vi.fn();
  // Two pages: a row past the first is found too.
  const pages = [['core.app.home', 'core.views'], ['core.app']];
  const server = sampleServer({
    intercept: (request: FakeRequest) => {
      if (request.path !== '/api/ui-routes') {
        return undefined;
      }
      const second = request.url.searchParams.get('page[number]') === '2';
      return jsonResponse(200, {
        data: (pages[second ? 1 : 0] ?? []).map((name) => ({
          type: 'ui-routes',
          id: name,
          attributes: { name },
          links: { self: `/${FAKE_SLUG}/api/ui-routes/${name}` },
        })),
        links: { next: second ? null : `/${FAKE_SLUG}/api/ui-routes?page[number]=2&page[size]=200` },
      });
    },
  });
  renderBlock(
    <Harness
      schema={{
        type: 'object',
        properties: { route: { type: 'string', title: 'Route', 'x-kn-ref': { type: 'ui-routes' } } },
      }}
      onValue={onValue}
    />,
    { server },
  );
  await user.type(await screen.findByRole('combobox', { name: 'Route' }), 'core.app');
  // Opening lists every row; typing narrows them.
  await waitFor(() =>
    expect(screen.queryAllByRole('option').map((option) => option.textContent)).toEqual(['core.app', 'core.app.home']),
  );
  await user.click(screen.getByRole('option', { name: 'core.app.home' }));
  expect(onValue).toHaveBeenLastCalledWith({ route: 'core.app.home' });
});

function Bound({
  initial = {},
  schema,
  ...props
}: { readonly initial?: Readonly<Record<string, unknown>> } & Pick<JsonSchemaFormProps, 'schema'> &
  Partial<JsonSchemaFormProps>) {
  const [value, setValue] = useState(initial);
  return (
    <>
      <JsonSchemaForm schema={schema} idPrefix="bound" value={value} onChange={setValue} {...props} />
      <output data-testid="value">{JSON.stringify(value)}</output>
    </>
  );
}

/** Kn-dev spec p8/40 R2, R4, R8, R31. */
describe('values that name fields', () => {
  const refTo = (within: unknown): FormSchema => ({
    type: 'string',
    'x-kn-ref': { type: 'fields', by: 'key', within },
  });
  const open = async (user: ReturnType<typeof userEvent.setup>, name: RegExp) => {
    await user.click(await screen.findByRole('button', { name }));
    return screen.findByRole('tree');
  };
  const value = (): unknown => JSON.parse(screen.getByTestId('value').textContent ?? '');

  it('a fields reference lists its own collection only', async () => {
    const user = userEvent.setup();
    const { server } = renderBlock(
      <Bound
        record="tasks"
        attributes={{ collection: 'people' }}
        initial={{ childCollection: 'people' }}
        schema={{
          type: 'object',
          properties: {
            own: { ...refTo('self'), title: 'Own' },
            other: { ...refTo({ attribute: 'collection' }), title: 'Other' },
            childCollection: { type: 'string', title: 'Child' },
            nested: {
              type: 'object',
              title: 'Nested',
              properties: { field: { ...refTo({ member: 'childCollection' }), title: 'Member' } },
            },
          },
        }}
      />,
    );
    await open(user, /^Own/);
    expect(await screen.findByTestId('field-binder-row-title')).toBeInTheDocument();
    // `hops: 0`: a relationship is a plain field.
    expect(screen.queryByTestId('field-binder-toggle-owner')).not.toBeInTheDocument();
    await user.keyboard('{Escape}');
    await open(user, /^Other/);
    expect(await screen.findByTestId('field-binder-row-email')).toBeInTheDocument();
    expect(screen.queryByTestId('field-binder-row-title')).not.toBeInTheDocument();
    await user.keyboard('{Escape}');
    await open(user, /^Member/);
    await user.click(await screen.findByTestId('field-binder-row-email'));
    expect(value()).toEqual({ childCollection: 'people', nested: { field: 'email' } });
    expect(server.requests.filter((request) => request.path === '/api/fields')).toEqual([]);
  });

  it('a list of fields is one binder, and a binding in its place stays', async () => {
    const user = userEvent.setup();
    const list: FormSchema = { type: 'array', maxItems: 2, uniqueItems: true, items: refTo('self') };
    renderBlock(
      <Bound
        record="tasks"
        initial={{ columns: ['title'], bound: { $state: 'columns' } }}
        schema={{
          type: 'object',
          properties: { columns: { ...list, title: 'Columns' }, bound: { ...list, title: 'Bound' } },
        }}
      />,
    );
    await user.click(await screen.findByTestId('field-binder-add'));
    await user.click(await screen.findByTestId('field-binder-row-notes'));
    expect(value()).toEqual({ columns: ['title', 'notes'], bound: { $state: 'columns' } });
    expect(screen.getByRole('textbox', { name: 'Bound' })).toHaveValue('{\n  "$state": "columns"\n}');
  });

  it('a filter is rows, stored in the shape its schema has', async () => {
    const user = userEvent.setup();
    renderBlock(
      <Bound
        record="tasks"
        initial={{ map: { title: { eq: 'A' }, estimate: { gt: { $state: 'least' } } } }}
        schema={{
          type: 'object',
          properties: {
            map: {
              type: 'object',
              title: 'Map',
              propertyNames: refTo('self'),
              additionalProperties: { type: 'object', additionalProperties: { type: ['string', 'integer'] } },
            },
            rows: {
              type: 'array',
              title: 'Rows',
              items: { type: 'object', properties: { field: refTo('self'), op: { type: 'string' }, value: {} } },
            },
          },
        }}
      />,
    );
    await waitFor(() => expect(screen.getAllByTestId('filter-add')[0]).toBeEnabled());
    const [map, rows] = screen.getAllByTestId('filter-builder') as [HTMLElement, HTMLElement];
    const text = within(within(map).getByTestId('filter-row-0')).getByLabelText('Value');
    await user.clear(text);
    await user.type(text, 'B');
    // The other row's binding is untouched.
    expect(value()).toEqual({ map: { title: { eq: 'B' }, estimate: { gt: { $state: 'least' } } } });
    await user.click(within(rows).getByTestId('filter-add'));
    await user.click(within(rows).getByTestId('filter-field-0'));
    await user.click(await screen.findByTestId('field-binder-row-estimate'));
    await user.type(within(rows).getByLabelText('Value'), '3');
    expect(value()).toMatchObject({ rows: [{ field: 'estimate', op: 'eq', value: 3 }] });
  });

  it('sort keys keep their direction', async () => {
    const user = userEvent.setup();
    renderBlock(
      <Bound
        record="tasks"
        initial={{ sort: ['-title'] }}
        schema={{
          type: 'object',
          properties: { sort: { type: 'array', title: 'Sort', 'x-kn-widget': 'sort-keys', items: refTo('self') } },
        }}
      />,
    );
    await open(user, /^Sort 1, Title/);
    await user.click(await screen.findByTestId('field-binder-row-notes'));
    expect(value()).toEqual({ sort: ['-notes'] });
    await user.selectOptions(screen.getByLabelText('Direction of Sort 1'), 'asc');
    await open(user, /^Add Sort/);
    await user.click(await screen.findByTestId('field-binder-row-title'));
    expect(value()).toEqual({ sort: ['notes', 'title'] });
  });

  it('a oneOf edits the branch its value is in, or the one the item kind names', async () => {
    const user = userEvent.setup();
    const branches: readonly FormSchema[] = [
      { type: 'object', title: 'count', required: ['kind'], properties: { kind: { const: 'count' } } },
      {
        type: 'object',
        title: 'sum',
        required: ['kind', 'field'],
        properties: { kind: { const: 'sum' }, field: { ...refTo('self'), title: 'Field' } },
      },
    ];
    const schema: FormSchema = { type: 'object', properties: { measure: { title: 'Measure', oneOf: branches } } };
    const first = renderBlock(
      <Bound record="tasks" initial={{ measure: { kind: 'sum', field: 'estimate' } }} schema={schema} />,
    );
    expect(screen.getByLabelText('Measure')).toHaveDisplayValue('sum');
    expect(await screen.findByRole('button', { name: 'Field, Estimate (hours)' })).toBeInTheDocument();
    await user.selectOptions(screen.getByLabelText('Measure'), 'count');
    expect(value()).toEqual({ measure: { kind: 'count' } });
    first.unmount();
    renderBlock(<Bound record="tasks" attributes={{ kind: 'sum' }} schema={schema} />);
    expect(screen.queryByRole('combobox', { name: 'Measure' })).not.toBeInTheDocument();
    expect(await screen.findByRole('button', { name: /^Field, Choose/ })).toBeInTheDocument();
  });
});
