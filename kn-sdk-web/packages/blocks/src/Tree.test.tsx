/** `kn.tree` over the fake server (kn-dev spec p2/42 R1–R8, R16–R22, R25). */
import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { Tree } from './Tree.tsx';
import { renderBlock } from './testing/render.tsx';
import { fakeStatePort, WithState } from './testing/statePort.tsx';
import { manyFolders, treeServer } from './testing/treeFixtures.ts';

const lists = (server: ReturnType<typeof treeServer>, collection: string) =>
  server.requests.filter((request) => request.method === 'GET' && request.path === `/api/${collection}`);

describe('kn.tree', () => {
  it('reads the root level, then a node only when expanded, with counts (R1, R2, R16, R17)', async () => {
    const user = userEvent.setup();
    const server = treeServer();
    renderBlock(<Tree hierarchy="library" persistKey="" />, { server });
    const tree = await screen.findByRole('tree', { name: 'Library' });
    const archive = await within(tree).findByRole('treeitem', { name: /Archive/ });
    const projects = within(tree).getByRole('treeitem', { name: /Projects/ });
    // Sorted by label; the root read asks for roots only, sparse, paged.
    const root = lists(server, 'folders')[0];
    expect(root?.url.searchParams.get('filter[parentFolder][isnull]')).toBe('true');
    expect(root?.url.searchParams.get('sort')).toBe('name');
    expect(root?.url.searchParams.get('page[size]')).toBe('50');
    expect(root?.url.searchParams.get('fields[folders]')).toBe('name,state,parentFolder');
    await waitFor(() => expect(projects).toHaveAttribute('aria-expanded', 'false'));
    // Counts: Archive has nothing under it, so no expander.
    expect(archive).not.toHaveAttribute('aria-expanded');
    expect(server.requests.some((request) => request.path === '/api/folders/_aggregate')).toBe(true);
    expect(server.requests.some((request) => request.path === '/api/documents/_aggregate')).toBe(true);
    expect(lists(server, 'documents')).toHaveLength(0);
    expect(projects).toHaveAttribute('aria-level', '1');
    expect(projects).toHaveAttribute('aria-setsize', '2');
    expect(projects).toHaveAttribute('aria-posinset', '2');
    await user.click(screen.getByTestId('tree-toggle-folder/f2'));
    const alpha = await within(tree).findByRole('treeitem', { name: /Alpha/ });
    expect(alpha).toHaveAttribute('aria-level', '2');
    expect(within(tree).getByRole('treeitem', { name: /Notes/ })).toHaveAttribute('aria-level', '2');
    // One read per level under the node: the folder's own children and its documents.
    expect(lists(server, 'folders').at(-1)?.url.searchParams.get('filter[parentFolder][eq]')).toBe('f2');
    expect(lists(server, 'documents').at(-1)?.url.searchParams.get('filter[folder][eq]')).toBe('f2');
    expect(lists(server, 'documents').at(-1)?.url.searchParams.get('fields[documents]')).toBe('title,folder');
  });

  it('follows the tree pattern from the keyboard (R19)', async () => {
    const user = userEvent.setup();
    renderBlock(<Tree hierarchy="library" persistKey="" search={false} />, { server: treeServer() });
    const tree = await screen.findByRole('tree');
    await within(tree).findByRole('treeitem', { name: /Projects/ });
    await waitFor(() => expect(screen.getByTestId('tree-node-folder/f2')).toHaveAttribute('aria-expanded', 'false'));
    tree.focus();
    const active = () => document.getElementById(tree.getAttribute('aria-activedescendant') ?? '');
    expect(active()).toHaveTextContent('Archive');
    await user.keyboard('{ArrowDown}');
    expect(active()).toHaveTextContent('Projects');
    await user.keyboard('{ArrowRight}');
    await within(tree).findByRole('treeitem', { name: /Alpha/ });
    expect(screen.getByTestId('tree-node-folder/f2')).toHaveAttribute('aria-expanded', 'true');
    await user.keyboard('{ArrowRight}');
    expect(active()).toHaveTextContent('Alpha');
    await user.keyboard('{ArrowLeft}');
    expect(active()).toHaveTextContent('Projects');
    await user.keyboard('{ArrowLeft}');
    expect(screen.getByTestId('tree-node-folder/f2')).toHaveAttribute('aria-expanded', 'false');
    await user.keyboard('{End}');
    expect(active()).toHaveTextContent('Projects');
    await user.keyboard('{Home}');
    expect(active()).toHaveTextContent('Archive');
    await user.keyboard('p');
    expect(active()).toHaveTextContent('Projects');
  });

  it('writes the selection to view state (R4, R21)', async () => {
    const user = userEvent.setup();
    const port = fakeStatePort({
      node: { schema: { type: ['string', 'null'], maxLength: 64 }, default: null },
      level: { schema: { type: ['string', 'null'], maxLength: 64 }, default: null },
      collection: { schema: { type: ['string', 'null'], maxLength: 64 }, default: null },
    });
    const onSelect = vi.fn();
    renderBlock(
      <WithState port={port}>
        <Tree
          hierarchy="library"
          persistKey=""
          state="node"
          levelState="level"
          collectionState="collection"
          onSelect={onSelect}
        />
      </WithState>,
      { server: treeServer() },
    );
    await user.click(await screen.findByRole('treeitem', { name: /Projects/ }));
    expect(port.values()).toMatchObject({ node: 'f2', level: 'folder', collection: 'folders' });
    expect(onSelect).toHaveBeenLastCalledWith({
      level: 'folder',
      collection: 'folders',
      id: 'f2',
      ids: ['f2'],
      partial: false,
    });
    expect(screen.getByTestId('tree-node-folder/f2')).toHaveAttribute('aria-selected', 'true');
  });

  it('checkbox selection says partial when descendants are not loaded (R21)', async () => {
    const user = userEvent.setup();
    const onSelect = vi.fn();
    renderBlock(<Tree hierarchy="library" persistKey="" selection="checkbox" onSelect={onSelect} />, {
      server: treeServer(),
    });
    const projects = await screen.findByRole('treeitem', { name: /Projects/ });
    await waitFor(() => expect(projects).toHaveAttribute('aria-expanded', 'false'));
    await user.click(projects);
    expect(onSelect).toHaveBeenLastCalledWith(expect.objectContaining({ ids: ['f2'], partial: true }));
    expect(projects).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByRole('tree')).toHaveAttribute('aria-multiselectable', 'true');
  });

  it('searches on the server and shows each match with its path (R3, R20)', async () => {
    const user = userEvent.setup();
    const server = treeServer();
    renderBlock(<Tree hierarchy="library" persistKey="" searchLimit={1} />, { server });
    await screen.findByRole('treeitem', { name: /Projects/ });
    await user.type(screen.getByRole('searchbox'), 'bud');
    const hit = await screen.findByRole('treeitem', { name: /Budget/ });
    expect(hit).toHaveAttribute('aria-level', '4');
    for (const name of [/Projects/, /Alpha/, /Beta/]) {
      expect(screen.getByRole('treeitem', { name })).toHaveAttribute('aria-expanded', 'true');
    }
    expect(screen.queryByRole('treeitem', { name: /Archive/ })).toBeNull();
    const searches = server.requests.filter((request) => request.url.searchParams.has('filter[title][icontains]'));
    expect(searches[0]?.url.searchParams.get('page[size]')).toBe('1');
    expect(server.requests.some((request) => request.url.searchParams.get('filter[code][icontains]') === 'bud')).toBe(
      true,
    );
    // The hit's folder path: its parent by id, then that folder's ancestors.
    expect(
      server.requests.some((request) => request.url.searchParams.get('filter[parentFolder][ancestorsOf]') === 'f4'),
    ).toBe(true);
    expect(
      server.requests.some(
        (request) =>
          request.path === '/api/folders' &&
          !request.url.searchParams.has('filter[parentFolder][isnull]') &&
          request.url.searchParams.has('filter[name][icontains]') === false &&
          request.url.searchParams.get('filter[id][in]') === 'f4',
      ),
    ).toBe(true);
  });

  it('says when search read only the first matches (R20)', async () => {
    const user = userEvent.setup();
    renderBlock(<Tree hierarchy="library" persistKey="" searchLimit={1} />, { server: treeServer() });
    await screen.findByRole('treeitem', { name: /Projects/ });
    await user.type(screen.getByRole('searchbox'), 'a');
    expect(await screen.findByTestId('tree-truncated')).toHaveTextContent('Showing the first 1 matches');
  });

  it('a level the caller may not read is empty (R6) and hidden fields are never asked for (R7)', async () => {
    const server = treeServer({
      intercept: (request) =>
        request.path === '/api/documents'
          ? new Response(JSON.stringify({ errors: [{ status: '403', code: 'FORBIDDEN', title: 'Forbidden' }] }), {
              status: 403,
              headers: { 'Content-Type': 'application/vnd.api+json' },
            })
          : undefined,
    });
    const user = userEvent.setup();
    renderBlock(<Tree hierarchy="library" persistKey="" />, {
      server,
      permissions: {
        objectPermissions: {},
        fieldPermissions: { folders: { state: 'HIDDEN' } },
        systemPermissions: [],
      } as never,
    });
    await user.click(await screen.findByTestId('tree-toggle-folder/f2'));
    await screen.findByRole('treeitem', { name: /Alpha/ });
    expect(screen.queryByRole('treeitem', { name: /Notes/ })).toBeNull();
    expect(lists(server, 'folders')[0]?.url.searchParams.get('fields[folders]')).toBe('name,parentFolder');
  });

  it('pages a level and draws only the rows in view (R17, R18)', async () => {
    const user = userEvent.setup();
    const server = treeServer({ folders: manyFolders(120), documents: [] });
    renderBlock(<Tree hierarchy="library" persistKey="" height={320} />, { server });
    await screen.findByRole('treeitem', { name: /Folder 00001/ });
    const first = screen.getByTestId('tree-node-folder/m1');
    expect(first).toHaveAttribute('aria-setsize', '120');
    // 50 loaded, 10 in view plus the overscan: far fewer rows in the DOM than loaded.
    expect(screen.getAllByRole('treeitem').length).toBeLessThanOrEqual(30);
    const rows = screen.getByTestId('tree-rows');
    rows.scrollTop = 50 * 32;
    rows.dispatchEvent(new Event('scroll'));
    await user.click(await screen.findByTestId('tree-more'));
    await waitFor(() =>
      expect(lists(server, 'folders').some((request) => request.url.searchParams.get('page[number]') === '2')).toBe(
        true,
      ),
    );
  });

  it('drag and Move to… write the lookup; a refused cycle puts the node back (R22)', async () => {
    const user = userEvent.setup();
    const server = treeServer({
      intercept: (request) =>
        request.method === 'PATCH' && request.path === '/api/folders/f3'
          ? new Response(
              JSON.stringify({
                errors: [
                  {
                    status: '422',
                    code: 'HIERARCHY_CYCLE',
                    title: 'Cycle',
                    detail: 'cycle',
                    source: { pointer: '/data/relationships/parentFolder' },
                  },
                ],
              }),
              { status: 422, headers: { 'Content-Type': 'application/vnd.api+json' } },
            )
          : undefined,
    });
    renderBlock(<Tree hierarchy="library" persistKey="" reparent />, { server });
    await user.click(await screen.findByTestId('tree-toggle-folder/f2'));
    const notes = await screen.findByRole('treeitem', { name: /Notes/ });
    // Move to…: the focused node, a new parent picked in the dialog's tree.
    const tree = screen.getByRole('tree', { name: 'Library' });
    tree.focus();
    await user.keyboard('{ArrowDown}{ArrowDown}{ArrowDown}');
    expect(document.getElementById(tree.getAttribute('aria-activedescendant') ?? '')).toBe(notes);
    await user.click(screen.getByTestId('tree-move'));
    const dialog = await screen.findByTestId('tree-move-dialog');
    await user.click(await within(dialog).findByRole('treeitem', { name: /Archive/ }));
    await user.click(within(dialog).getByTestId('tree-move-dialog-confirm'));
    await waitFor(() => {
      const patch = server.requests.find(
        (request) => request.method === 'PATCH' && request.path === '/api/documents/d2',
      );
      expect(patch?.body).toEqual({
        data: {
          type: 'documents',
          id: 'd2',
          attributes: {},
          relationships: { folder: { data: { type: 'folders', id: 'f1' } } },
        },
      });
    });
    // A refused move (here the server's cycle check) puts the node back and says why.
    const alpha = screen.getByTestId('tree-node-folder/f3');
    const transfer = { setData: () => {}, effectAllowed: '' };
    fireEvent.dragStart(alpha, { dataTransfer: transfer });
    const target = screen.getByTestId('tree-node-folder/f1');
    fireEvent.dragOver(target, { dataTransfer: transfer });
    fireEvent.drop(target, { dataTransfer: transfer });
    expect(await screen.findByTestId('tree-move-error')).toHaveTextContent('cannot be moved under itself');
    expect(screen.getByTestId('tree-node-folder/f3')).toHaveAttribute('aria-level', '2');
  });

  it('keeps expansion and selection in the user setting, not browser storage (R25)', async () => {
    const user = userEvent.setup();
    const server = treeServer();
    const setItem = vi.spyOn(Storage.prototype, 'setItem');
    renderBlock(<Tree hierarchy="library" />, { server });
    await user.click(await screen.findByTestId('tree-toggle-folder/f2'));
    await user.click(await screen.findByRole('treeitem', { name: /Alpha/ }));
    await waitFor(
      () => {
        const write = server.requests.find(
          (request) => request.path === '/api/me/setting-values' && request.method === 'POST',
        );
        expect(write?.body).toMatchObject({
          data: {
            attributes: {
              key: 'ui.tree.state',
              value: { library: { expanded: ['folder/f2'], selected: 'folder/f3' } },
            },
          },
        });
      },
      { timeout: 3000 },
    );
    expect(setItem).not.toHaveBeenCalled();
    setItem.mockRestore();
  });

  it('restores the stored state from the boot settings (R25)', async () => {
    const server = treeServer();
    renderBlock(<Tree hierarchy="library" breadcrumbs />, {
      server,
      settings: {
        'ui.tree.state': { library: { expanded: ['folder/f2', 'folder/f3'], selected: 'folder/f4', scroll: 0 } },
      },
    });
    expect(await screen.findByRole('treeitem', { name: /Beta/ })).toHaveAttribute('aria-selected', 'true');
    const crumbs = screen.getByTestId('tree-breadcrumbs');
    expect(
      within(crumbs)
        .getAllByRole('listitem')
        .map((item) => item.textContent),
    ).toEqual(['Projects', 'Alpha', 'Beta']);
    // R5: choosing an ancestor selects it.
    await userEvent.setup().click(within(crumbs).getByRole('button', { name: 'Alpha' }));
    expect(screen.getByRole('treeitem', { name: /Alpha/ })).toHaveAttribute('aria-selected', 'true');
  });

  it('a preset shows the matching nodes with their paths (R8)', async () => {
    const user = userEvent.setup();
    const server = treeServer();
    renderBlock(
      <Tree
        hierarchy="library"
        persistKey=""
        presets={[{ key: 'closed', label: 'Closed', level: 'folder', statuses: ['closed'] }]}
      />,
      { server },
    );
    await screen.findByRole('treeitem', { name: /Projects/ });
    await user.click(screen.getByTestId('tree-preset'));
    await user.click(await screen.findByRole('option', { name: 'Closed' }));
    await screen.findByRole('treeitem', { name: /Beta/ });
    expect(screen.getByRole('treeitem', { name: /Archive/ })).toBeInTheDocument();
    expect(server.requests.some((request) => request.url.searchParams.get('filter[state][in]') === 'closed')).toBe(
      true,
    );
  });

  it('names a missing tree', async () => {
    renderBlock(<Tree hierarchy="nope" />, { server: treeServer() });
    expect(await screen.findByTestId('tree-missing')).toHaveTextContent('No tree is named nope');
  });
});
