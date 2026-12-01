/**
 * P2.42 — a large tree (kn-dev spec specs/p2/42-tree.md → R17, R18, R27). Kelta Next suite.
 * 10,000 root folders, seeded by one bulk job (spec p6/09). The tree reads one level a page at a
 * time (`page[size]` is the block's `pageSize`), "Show more" reads the next page only, and the
 * DOM holds only the rows in view plus the overscan, however many are loaded. The timings of
 * R27's budget go to this case's annotations, which the performance report reads
 * (reports/p2-42-tree-performance.md).
 */
import { api, expect, isRecord, requireSlices, test } from '../../support/ui';
import { forSlice } from '../../support/slices';
import { dropView, recordReads, treeOf, type TreeView, viewPath } from '../../support/tree';

const COUNT = 10_000;
const PAGE = 200;

test.describe('P2.42 tree scale', forSlice('p2/42'), () => {
  requireSlices();
  let view: TreeView | null = null;
  let hierarchyId: string | null = null;
  test.afterEach(async ({ page }) => {
    await dropView(page.request, view);
    if (hierarchyId !== null) await api(page.request, 'DELETE', `/api/ui-hierarchies/${hierarchyId}`);
    view = null;
    hierarchyId = null;
  });

  // It seeds through a bulk job, so it also waits for p6/09: a later-phase case at an earlier gate.
  test('10k nodes: one level per request, bounded DOM rows', forSlice('p6/09'), async ({ page, data }) => {
    test.setTimeout(600_000);
    const folders = await data.defineCollection(
      { displayField: 'name', fields: [{ name: 'name', type: 'STRING', required: true }] },
      { recordAccess: { canRead: true, canCreate: true } },
    );
    const field = await api(page.request, 'POST', '/api/fields', {
      data: {
        type: 'fields',
        attributes: { name: 'parentFolder', displayName: 'Parent', fieldType: 'LOOKUP', relationshipName: 'Parent', hierarchical: true },
        relationships: {
          collectionId: { data: { type: 'collections', id: folders.id } },
          referenceCollectionId: { data: { type: 'collections', id: folders.id } },
        },
      },
    });
    expect(field.status, field.text.slice(0, 300)).toBe(201);
    const csv = ['name', ...Array.from({ length: COUNT }, (_, i) => `Folder ${String(i + 1).padStart(5, '0')}`)].join('\n');
    const job = await api(page.request, 'POST', '/api/bulk-jobs', {
      data: {
        type: 'bulk-jobs',
        attributes: {
          operation: 'insert',
          collection: folders.name,
          file: { name: 'folders.csv', mediaType: 'text/csv', content: Buffer.from(csv, 'utf8').toString('base64') },
        },
      },
    });
    expect(job.status, job.text.slice(0, 300)).toBe(201);
    const jobId = String(isRecord(job.body.data) ? job.body.data.id : '');
    await expect
      .poll(async () => {
        const read = await api(page.request, 'GET', `/api/bulk-jobs/${jobId}`);
        return isRecord(read.body.data) && isRecord(read.body.data.attributes) ? read.body.data.attributes.status : null;
      }, { timeout: 480_000, intervals: [2_000] })
      .toBe('COMPLETED');

    const name = `acc-scale-${Date.now().toString(36)}`;
    const made = await api(page.request, 'POST', '/api/ui-hierarchies', {
      data: {
        type: 'ui-hierarchies',
        attributes: {
          name,
          displayName: 'Scale',
          levels: [{ key: 'folder', collection: folders.name, recursive: 'parentFolder', label: 'name', sort: 'name' }],
        },
      },
    });
    expect(made.status, made.text.slice(0, 300)).toBe(201);
    hierarchyId = String(isRecord(made.body.data) ? made.body.data.id : '');
    const created = await api(page.request, 'POST', '/api/ui-views', {
      data: {
        type: 'ui-views',
        attributes: {
          name: `acc.${name}`,
          displayName: 'Scale',
          active: true,
          published: true,
          requiredPermission: null,
          definition: {
            schemaVersion: 1,
            state: {},
            sources: {},
            actions: {},
            nodes: [{ kind: 'component', id: 'library', type: 'kn.tree', componentVersion: '1.0.0', props: { hierarchy: name, persistKey: '', pageSize: PAGE }, slots: {}, events: {} }],
          },
        },
      },
    });
    expect(created.status, created.text.slice(0, 300)).toBe(201);
    view = { id: String(isRecord(created.body.data) ? created.body.data.id : ''), name: `acc.${name}` };

    const reads = recordReads(page, folders.name);
    const answered: number[] = [];
    page.on('response', (response) => {
      if (new URL(response.url()).pathname.endsWith(`/api/${folders.name}`)) answered.push(Date.now());
    });
    await page.goto(viewPath(view));
    const items = treeOf(page).getByRole('treeitem');
    await expect(items.first()).toHaveText(/Folder 00001/);
    const painted = Date.now();
    test.info().annotations.push({ type: 'root-paint-ms', description: String(painted - (answered[0] ?? painted)) });
    // R17: the root read is one level, one page.
    expect(reads).toHaveLength(1);
    expect(new URL(reads[0].url()).searchParams.get('page[size]')).toBe(String(PAGE));
    expect(new URL(reads[0].url()).searchParams.get('filter[parentFolder][isnull]')).toBe('true');
    // Show more reads the next page only: one request each.
    for (let more = 1; more <= 4; more += 1) {
      await page.getByTestId('view-node-library-tree-more').scrollIntoViewIfNeeded();
      await page.getByTestId('view-node-library-tree-more').click();
      await expect.poll(() => reads.length).toBe(more + 1);
      expect(new URL(reads[more].url()).searchParams.get('page[number]')).toBe(String(more + 1));
    }
    // R18: 1,000 loaded, but only the rows in view plus the overscan are in the DOM.
    await expect(page.getByTestId('view-node-library-tree-more')).toHaveCount(1);
    const rendered = await items.count();
    test.info().annotations.push({ type: 'dom-rows', description: String(rendered) });
    expect(rendered).toBeGreaterThan(0);
    expect(rendered).toBeLessThan(100);
  });
});
