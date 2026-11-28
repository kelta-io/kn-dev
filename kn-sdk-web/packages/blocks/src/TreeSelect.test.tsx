/** `kn.tree-select` over the fake server (kn-dev spec p2/42 R24). */
import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { FieldControl } from './FieldControl.tsx';
import { TreeSelect } from './TreeSelect.tsx';
import { renderBlock } from './testing/render.tsx';
import { FOLDERS, treeServer } from './testing/treeFixtures.ts';

const parentFolder = FOLDERS.fields.find((each) => each.name === 'parentFolder');

function Holder({ onChange }: { readonly onChange: (value: string | null) => void }) {
  const [value, setValue] = useState<string | null>('f2');
  return (
    <TreeSelect
      collection="folders"
      field="parentFolder"
      label="name"
      value={value}
      fieldLabel="Parent"
      onChange={(next) => {
        onChange(next);
        setValue(next);
      }}
    />
  );
}

describe('kn.tree-select', () => {
  it("shows the value's path and never offers the edited record or its subtree (R24)", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const server = treeServer();
    renderBlock(
      <TreeSelect
        collection="folders"
        field="parentFolder"
        label="name"
        value="f3"
        recordId="f3"
        fieldLabel="Parent folder"
        onChange={onChange}
      />,
      { server },
    );
    // The path reads the ancestors through `ancestorsOf`, then the record itself.
    await waitFor(() => expect(screen.getByTestId('tree-select-path')).toHaveTextContent('Projects / Alpha'));
    const path = server.requests.find((request) => request.url.searchParams.has('filter[parentFolder][ancestorsOf]'));
    expect(path?.url.searchParams.get('filter[parentFolder][ancestorsOf]')).toBe('f3');
    await user.click(screen.getByTestId('tree-select-open'));
    const dialog = await screen.findByRole('dialog', { name: 'Choose Parent folder' });
    const tree = await within(dialog).findByRole('tree');
    // No ui-hierarchies read: the levels are the field's own.
    expect(server.requests.some((request) => request.path === '/api/ui-hierarchies')).toBe(false);
    const projects = await within(tree).findByRole('treeitem', { name: /Projects/ });
    await waitFor(() => expect(projects).toHaveAttribute('aria-expanded', 'false'));
    await user.click(screen.getByTestId('tree-select-tree-toggle-node/f2'));
    // Projects holds only Alpha, the record being edited: it is hidden, so nothing shows under it.
    await waitFor(() => expect(projects).toHaveAttribute('aria-expanded', 'true'));
    expect(within(tree).queryByRole('treeitem', { name: /Alpha/ })).toBeNull();
    await user.click(within(tree).getByRole('treeitem', { name: /Archive/ }));
    await user.click(screen.getByTestId('tree-select-confirm'));
    expect(onChange).toHaveBeenCalledWith('f1');
  });

  it('clears the value, and shows None without one', async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    renderBlock(<Holder onChange={onChange} />, { server: treeServer() });
    await waitFor(() => expect(screen.getByTestId('tree-select-path')).toHaveTextContent('Projects'));
    await user.click(screen.getByTestId('tree-select-clear'));
    expect(onChange).toHaveBeenCalledWith(null);
    expect(screen.getByTestId('tree-select-path')).toHaveTextContent('None');
    expect(screen.queryByTestId('tree-select-clear')).toBeNull();
  });

  it('is the control of a hierarchical lookup (R24)', async () => {
    if (parentFolder === undefined) throw new Error('fixture');
    renderBlock(<FieldControl id="parent" field={parentFolder} value="f2" recordId="f3" onChange={vi.fn()} />, {
      server: treeServer(),
    });
    expect(await screen.findByTestId('field-parentFolder-tree-select')).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.getByTestId('field-parentFolder-tree-select-path')).toHaveTextContent('Projects'),
    );
  });
});
