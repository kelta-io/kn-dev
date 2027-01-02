import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { describe, expect, it } from 'vitest';
import type { FakeServer } from '../testing/fakeServer.ts';
import { ALL_ALLOWED, field, PEOPLE_RECORDS, TASK_RECORDS, TASKS } from '../testing/fixtures.ts';
import { sampleServer } from '../testing/harness.tsx';
import { renderBlock } from '../testing/render.tsx';
import type { FieldBinderProps } from './FieldBinder.tsx';
import { FieldBinder } from './LazyFieldBinder.tsx';
// The component loads these as lazy chunks: loaded here, a query's wait never spends its time on them.
import './FieldBinder.tsx';
import './FieldPicker.tsx';
import './ValueEditor.tsx';

function Host({ initial, ...props }: { readonly initial?: unknown } & Partial<FieldBinderProps>) {
  const [value, setValue] = useState<unknown>(initial);
  return (
    <>
      <FieldBinder label="Field" collection="tasks" value={value} onChange={setValue} {...props} />
      <output data-testid="stored">{JSON.stringify(value) ?? 'nothing'}</output>
    </>
  );
}
const stored = () => screen.getByTestId('stored').textContent;
const reads = (server: FakeServer, path: string) => server.requests.filter((request) => request.path === path);
const rows = () => screen.getAllByRole('treeitem').map((row) => row.dataset.testid?.replace('field-binder-row-', ''));
const highlighted = () => screen.getAllByRole('treeitem').find((row) => row.getAttribute('aria-selected') === 'true');
const RECORD = TASK_RECORDS.find((record) => record.relationships?.owner?.data != null) ?? TASK_RECORDS[0];

describe('FieldBinder (kn-dev spec p8/40)', () => {
  it('chip, list rows, limit, duplicate, unknown name kept', async () => {
    const user = userEvent.setup();
    renderBlock(<Host multiple uniqueItems maxItems={3} hops={2} initial={['owner.email', 'removed_field']} />);
    // A path shows its labels and keeps its stored name in the tooltip (R6).
    const first = await screen.findByRole('button', { name: 'Field, Owner › Email' });
    expect(first).toHaveAttribute('title', 'owner.email');
    // A name the collection lacks stays as it is stored (R8).
    expect(screen.getByRole('button', { name: 'Field, removed_field, not a known field' })).toBeInTheDocument();
    expect(stored()).toBe('["owner.email","removed_field"]');

    // The row menu reorders and removes without a pointer (R7).
    await user.click(screen.getByRole('button', { name: 'Actions for removed_field' }));
    expect(screen.getByRole('menuitem', { name: 'Move down' })).toHaveAttribute('aria-disabled', 'true');
    expect(screen.queryByRole('menuitem', { name: 'Format' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('menuitem', { name: 'Move up' }));
    expect(stored()).toBe('["removed_field","owner.email"]');

    await user.click(screen.getByTestId('field-binder-add'));
    await user.click(await screen.findByTestId('field-binder-row-title'));
    expect(stored()).toBe('["removed_field","owner.email","title"]');
    // At the limit the button says why it is off.
    expect(screen.getByTestId('field-binder-add')).toBeDisabled();
    expect(screen.getByText('At most 3 fields')).toBeInTheDocument();

    // A field already in the list is shown as chosen and cannot be added twice.
    await user.click(screen.getByRole('button', { name: /removed_field, not/ }));
    const taken = await screen.findByTestId('field-binder-row-title');
    expect(taken).toHaveAttribute('aria-disabled', 'true');
    expect(taken).toHaveAccessibleName(/Already chosen/);
    await user.click(taken);
    expect(stored()).toBe('["removed_field","owner.email","title"]');
    await user.click(screen.getByTestId('field-binder-row-notes'));
    expect(stored()).toBe('["notes","owner.email","title"]');

    await user.click(screen.getByRole('button', { name: 'Actions for Notes' }));
    await user.click(screen.getByRole('menuitem', { name: 'Remove' }));
    expect(stored()).toBe('["owner.email","title"]');
  });

  it('moves a row by its handle', async () => {
    renderBlock(<Host multiple initial={['title', 'notes', 'done']} />);
    const handle = await screen.findByTestId('field-binder-drag-0');
    fireEvent.dragStart(handle);
    fireEvent.dragOver(screen.getByTestId('field-binder-item-2'));
    fireEvent.drop(screen.getByTestId('field-binder-item-2'));
    expect(stored()).toBe('["notes","done","title"]');
  });

  it('opening an editor changes nothing', async () => {
    const user = userEvent.setup();
    renderBlock(<Host initial={{ strange: true }} />);
    await user.click(await screen.findByTestId('field-binder-chip'));
    await screen.findByRole('tree');
    await user.keyboard('{Escape}');
    expect(stored()).toBe('{"strange":true}');
  });

  it('says which prop to fill first and keeps the value', async () => {
    renderBlock(<Host collection={undefined} fillFirst="Collection" initial="title" />);
    expect(await screen.findByText('Fill in “Collection” first.')).toBeInTheDocument();
    expect(screen.getByText('title')).toBeInTheDocument();
    expect(stored()).toBe('"title"');
  });

  it('offers the target of a reference', async () => {
    const user = userEvent.setup();
    renderBlock(<Host through="owner" />);
    await user.click(await screen.findByRole('button', { name: 'Field, Choose a field' }));
    await screen.findByTestId('field-binder-row-email');
    expect(screen.queryByTestId('field-binder-row-title')).not.toBeInTheDocument();
  });

  it('reads a target once, on expand', async () => {
    const user = userEvent.setup();
    const { server } = renderBlock(<Host hops={2} />);
    await user.click(await screen.findByTestId('field-binder-chip'));
    await screen.findByTestId('field-binder-row-owner');
    expect(reads(server, '/api/collection-definitions/people')).toHaveLength(0);
    for (let times = 0; times < 3; times += 1) await user.click(screen.getByTestId('field-binder-toggle-owner'));
    await screen.findByTestId('field-binder-row-owner.email');
    expect(screen.getByRole('treeitem', { name: /^Owner \(link\)/ })).toBeInTheDocument();
    expect(reads(server, '/api/collection-definitions/people')).toHaveLength(1);
    await user.click(screen.getByTestId('field-binder-row-owner.email'));
    expect(stored()).toBe('"owner.email"');
  });

  it('a hidden field and a write-only field are absent', async () => {
    const user = userEvent.setup();
    const server = sampleServer({
      collections: [{ schema: { ...TASKS, fields: [...TASKS.fields, field('pin', 'STRING', { writeOnly: true })] } }],
    });
    const permissions = { ...ALL_ALLOWED, fieldPermissions: { tasks: { budget: 'HIDDEN' as const } } };
    renderBlock(<Host />, { server, permissions });
    await user.click(await screen.findByTestId('field-binder-chip'));
    await screen.findByTestId('field-binder-row-title');
    expect(rows()).not.toContain('budget');
    expect(rows()).not.toContain('pin');
  });

  it('a reference to an unreadable collection has nothing to open', async () => {
    const user = userEvent.setup();
    const none = {
      canCreate: false,
      canRead: false,
      canEdit: false,
      canDelete: false,
      canViewAll: false,
      canModifyAll: false,
    };
    renderBlock(<Host hops={2} />, { permissions: { ...ALL_ALLOWED, objectPermissions: { people: none } } });
    await user.click(await screen.findByTestId('field-binder-chip'));
    await screen.findByTestId('field-binder-row-owner');
    expect(screen.queryByTestId('field-binder-toggle-owner')).not.toBeInTheDocument();
  });

  it('no sample request without a record; one with include', async () => {
    const user = userEvent.setup();
    const without = renderBlock(<Host hops={2} />);
    await user.click(await screen.findByTestId('field-binder-chip'));
    await user.click(await screen.findByTestId('field-binder-toggle-owner'));
    await screen.findByTestId('field-binder-row-owner.email');
    expect(without.server.requests.filter(({ path }) => path.startsWith('/api/tasks'))).toHaveLength(0);
    without.unmount();

    if (RECORD === undefined) throw new Error('no sample task');
    const owner = PEOPLE_RECORDS.find((person) => {
      const data = RECORD.relationships?.owner?.data;
      return data != null && !Array.isArray(data) && person.id === (data as { id: string }).id;
    });
    const server = sampleServer({
      intercept: (request) =>
        request.path === `/api/tasks/${RECORD.id}`
          ? new Response(JSON.stringify({ data: RECORD, included: owner === undefined ? [] : [owner] }), {
              status: 200,
              headers: { 'Content-Type': 'application/vnd.api+json' },
            })
          : undefined,
    });
    renderBlock(<Host hops={2} sample={{ collection: 'tasks', record: RECORD }} />, { server });
    await user.click(await screen.findByTestId('field-binder-chip'));
    expect(await screen.findByTestId('field-binder-row-title')).toHaveTextContent(String(RECORD.attributes.title));
    expect(reads(server, `/api/tasks/${RECORD.id}`)).toHaveLength(0);
    await user.click(screen.getByTestId('field-binder-toggle-owner'));
    await waitFor(() =>
      expect(screen.getByTestId('field-binder-row-owner.name')).toHaveTextContent(String(owner?.attributes.name)),
    );
    const [request, ...more] = reads(server, `/api/tasks/${RECORD.id}`);
    expect(more).toHaveLength(0);
    expect(request?.url.searchParams.get('include')).toBe('owner');
  });

  it('keyboard', async () => {
    const user = userEvent.setup();
    renderBlock(<Host hops={2} />);
    const chip = await screen.findByTestId('field-binder-chip');
    chip.focus();
    await user.keyboard('{Enter}');
    const search = await screen.findByRole('combobox', { name: 'Search fields' });
    await waitFor(() => expect(search).toHaveFocus());
    const tree = await screen.findByRole('tree', { name: 'Fields' });
    expect(search).toHaveAttribute('aria-controls', tree.id);
    await waitFor(() => expect(rows()[0]).toBe('title'));
    await user.keyboard('{ArrowDown}');
    // A browser keeps the space jsdom trims.
    expect(highlighted()).toHaveAccessibleName(expect.stringMatching(/^Notes, Long text, ?notes$/));
    expect(search).toHaveAttribute('aria-activedescendant', highlighted()?.id);

    // Right opens a relationship, then enters it; Left goes back up and closes it.
    while (highlighted()?.dataset.testid !== 'field-binder-row-owner') await user.keyboard('{ArrowDown}');
    await user.keyboard('{ArrowRight}');
    await screen.findByTestId('field-binder-row-owner.email');
    expect(highlighted()).toHaveAttribute('aria-expanded', 'true');
    await user.keyboard('{ArrowRight}');
    expect(highlighted()).toHaveAccessibleName(/^Owner \(link\)/);
    expect(highlighted()).toHaveAttribute('aria-level', '2');
    await user.keyboard('{ArrowLeft}{ArrowLeft}');
    expect(highlighted()).toHaveAttribute('aria-expanded', 'false');

    // Escape closes and gives the focus back.
    await user.keyboard('{Escape}');
    await waitFor(() => expect(chip).toHaveFocus());
    expect(stored()).toBe('nothing');

    // Tab completes a relationship with its dot; Enter picks.
    await user.keyboard('{Enter}');
    await screen.findByTestId('field-binder-row-title');
    await user.keyboard('own');
    await waitFor(() => expect(highlighted()).toHaveAccessibleName(/^Owner/));
    await user.keyboard('{Tab}');
    expect(screen.getByTestId('field-binder-search')).toHaveValue('owner.');
    await screen.findByTestId('field-binder-row-owner.email');
    await user.keyboard('em');
    await waitFor(() => expect(screen.getByTestId('field-binder-matches')).toHaveTextContent('1 match'));
    await user.keyboard('{Enter}');
    expect(stored()).toBe('"owner.email"');
  });

  it('a field that does not fit says why and is not picked', async () => {
    const user = userEvent.setup();
    renderBlock(<Host types={['PICKLIST']} />);
    await user.click(await screen.findByTestId('field-binder-chip'));
    const row = await screen.findByTestId('field-binder-row-title');
    await waitFor(() => expect(row).toHaveAccessibleName(/Needs a field of type Picklist/));
    expect(row).toHaveAttribute('aria-disabled', 'true');
    await user.click(row);
    expect(stored()).toBe('nothing');
  });

  it('hides the stored names from people who do not edit setup', async () => {
    const user = userEvent.setup();
    renderBlock(<Host names={false} initial="dueOn" />);
    const chip = await screen.findByRole('button', { name: 'Field, Due on' });
    expect(chip).not.toHaveAttribute('title');
    await user.click(chip);
    const row = await screen.findByTestId('field-binder-row-dueOn');
    expect(row).not.toHaveTextContent('dueOn');
    expect(row).toHaveAccessibleName('Due on, Date');
  });

  it('is a sheet at the compact size class', async () => {
    const width = window.innerWidth;
    try {
      act(() => {
        window.innerWidth = 400;
      });
      const user = userEvent.setup();
      renderBlock(<Host />);
      await user.click(await screen.findByTestId('field-binder-chip'));
      const sheet = await screen.findByTestId('field-binder-sheet');
      await user.click(await within(sheet).findByTestId('field-binder-row-title'));
      expect(stored()).toBe('"title"');
    } finally {
      window.innerWidth = width;
    }
  });

  it('no formula entry without CUSTOMIZE_APPLICATION', async () => {
    const user = userEvent.setup();
    renderBlock(<Host takesValues />, { permissions: { ...ALL_ALLOWED, systemPermissions: {} } });
    await user.click(await screen.findByTestId('field-binder-chip'));
    expect(await screen.findByTestId('field-binder-format')).toBeInTheDocument();
    expect(screen.queryByTestId('field-binder-use-formula')).not.toBeInTheDocument();
  });
});
