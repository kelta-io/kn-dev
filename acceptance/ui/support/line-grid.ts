/**
 * The line grid's data (kn-dev spec p8/15): a quote, its lines (name, quantity, a numeric
 * `position`, the `quote` reference and a self `parent` reference for bundles) and a published view
 * of the quote's `kn.record-detail` with one `kn.related-list` over the lines. Not a test file.
 */
import { type APIRequestContext, type Page } from '@playwright/test';
import { api, type Collection, type DataFactory, expect, tenantPath, uniqueName } from './ui';

export interface LineGrid {
  readonly quotes: Collection;
  readonly lines: Collection;
  readonly quote: string;
  readonly view: { readonly id: string; readonly name: string };
}

const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true, canDelete: true } };

/** A line of `grid.quote`, at `position`, under `parent` when given. */
export async function addLine(
  request: APIRequestContext,
  grid: Pick<LineGrid, 'quotes' | 'lines' | 'quote'>,
  attributes: Record<string, unknown>,
  parent?: string,
): Promise<string> {
  const relationships: Record<string, unknown> = { quote: { data: { type: grid.quotes.name, id: grid.quote } } };
  if (parent !== undefined) relationships.parent = { data: { type: grid.lines.name, id: parent } };
  const made = await api(request, 'POST', `/api/${grid.lines.name}`, {
    data: { type: grid.lines.name, attributes, relationships },
  });
  expect(made.status, `line: ${made.text.slice(0, 300)}`).toBe(201);
  return String((made.body.data as { id: unknown }).id);
}

/** The quote, its lines collection and a view whose related list takes `props` over the defaults. */
export async function lineGrid(
  request: APIRequestContext,
  data: DataFactory,
  props: Record<string, unknown> = {},
): Promise<LineGrid> {
  const quotes = await data.defineCollection(
    { displayField: 'title', fields: [{ name: 'title', displayName: 'Title', type: 'STRING', required: true }] },
    ACCESS,
  );
  const lines = await data.defineCollection(
    {
      displayField: 'name',
      fields: [
        { name: 'name', displayName: 'Name', type: 'STRING', required: true },
        { name: 'quantity', displayName: 'Quantity', type: 'INTEGER' },
        { name: 'position', displayName: 'Position', type: 'DOUBLE' },
        { name: 'quote', displayName: 'Quote', type: 'LOOKUP', referenceTarget: quotes.name },
      ],
    },
    ACCESS,
  );
  await data.addField(lines, { name: 'parent', displayName: 'Parent', type: 'LOOKUP', referenceTarget: lines.name });
  const made = await api(request, 'POST', `/api/${quotes.name}`, {
    data: { type: quotes.name, attributes: { title: uniqueName('Quote') } },
  });
  expect(made.status, made.text.slice(0, 300)).toBe(201);
  const quote = String((made.body.data as { id: unknown }).id);
  const name = `acc.grid-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
  const view = await api(request, 'POST', '/api/ui-views', {
    data: {
      type: 'ui-views',
      attributes: {
        name,
        displayName: 'Line grid',
        active: true,
        published: true,
        requiredPermission: null,
        definition: {
          schemaVersion: 1,
          state: {},
          sources: {},
          actions: {},
          nodes: [
            {
              kind: 'component',
              id: 'quote',
              type: 'kn.record-detail',
              componentVersion: '1.5.0',
              props: { collection: quotes.name, id: quote },
              events: {},
              slots: {
                body: [
                  {
                    kind: 'component',
                    id: 'lines',
                    type: 'kn.related-list',
                    componentVersion: '1.2.0',
                    props: {
                      collection: lines.name,
                      field: 'quote',
                      columns: ['name', 'quantity'],
                      edit: true,
                      create: true,
                      delete: true,
                      orderField: 'position',
                      ...props,
                    },
                    slots: {},
                    events: {},
                  },
                ],
              },
            },
          ],
        },
      },
    },
  });
  expect(view.status, `line grid view: ${view.text.slice(0, 300)}`).toBe(201);
  return { quotes, lines, quote, view: { id: String((view.body.data as { id: unknown }).id), name } };
}

export async function dropLineGrid(request: APIRequestContext, grid: LineGrid | null): Promise<void> {
  if (grid === null) return;
  const removed = await api(request, 'DELETE', `/api/ui-views/${grid.view.id}`);
  expect([204, 404], 'owned view cleanup').toContain(removed.status);
}

/** Opens the view and waits for the grid. */
export async function openGrid(page: Page, grid: LineGrid): Promise<void> {
  await page.goto(tenantPath(`/app/views/${encodeURIComponent(grid.view.name)}`));
  await expect(page.getByRole('grid').or(page.getByRole('treegrid'))).toBeVisible();
}

/** The cell `<row index>-<field>` of the grid (descriptor part `related-cell-{cell}`). */
export function cell(page: Page, row: number, field: string) {
  return page.getByTestId(`related-cell-${row}-${field}`);
}
