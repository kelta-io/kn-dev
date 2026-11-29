/**
 * The record page blocks outside a view and the slots of a host route (spec p2/34 R11–R13, R19–R21).
 * Record pages as views go through the core: `RecordPage.core.test.tsx`, `RecordForm.node.test.tsx`.
 */
import type { ViewDefinition, ViewDefinitionComponentNode } from '@kn/sdk';
import { screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it } from 'vitest';
import { ActionButton } from './ActionButton.tsx';
import { RecordDetail } from './RecordDetail.tsx';
import { RecordForm } from './RecordForm.tsx';
import { RecordList } from './RecordList.tsx';
import { RecordPageProvider } from './record-page.tsx';
import { defaultRecordView } from './record-view.ts';
import { createFakeServer } from './testing/fakeServer.ts';
import { FIELD_TYPES, id, PEOPLE, PEOPLE_RECORDS, TASK_RECORDS, TASKS } from './testing/fixtures.ts';
import { ROUTES } from './testing/harness.tsx';
import { renderBlock } from './testing/render.tsx';
import { structureProblems } from './view-runtime/check.ts';
import { VIEW_COMPONENT_KEYS } from './view-runtime/registry.tsx';

afterEach(() => {
  window.localStorage.clear();
});

describe('RelatedList', () => {
  const manyTasks = () =>
    createFakeServer({
      collections: [
        {
          schema: TASKS,
          records: Array.from(
            { length: 7 },
            (_, i) => ({ ...TASK_RECORDS[0], id: id(200 + i) }) as (typeof TASK_RECORDS)[number],
          ),
        },
        {
          schema: { ...PEOPLE, relatedLists: [{ collection: 'tasks', displayName: 'Their tasks', field: 'owner' }] },
          records: PEOPLE_RECORDS,
        },
      ],
      fieldTypes: FIELD_TYPES,
    });

  it('shows the default page one list per relatedLists entry, five rows each', async () => {
    renderBlock(<RecordDetail collection="people" id={id(101)} routes={ROUTES} />, { server: manyTasks() });
    expect(await screen.findByRole('heading', { name: 'Their tasks' })).toBeInTheDocument();
    expect(await screen.findAllByTestId(/^related-row-/)).toHaveLength(5);
    expect(screen.getByTestId('field-values')).toBeInTheDocument();
  });
});

describe('the slots of a host route', () => {
  it('adds More actions after the route record actions, by route name', async () => {
    const user = userEvent.setup();
    const { navigate } = renderBlock(
      <RecordPageProvider
        routes={ROUTES}
        slotActions={[
          { key: 'a', label: 'First', route: 'app.a', params: { id: id(1) } },
          { key: 'b', label: 'Second', route: 'app.b' },
          { key: 'c', label: 'Unknown component' },
        ]}
      >
        <RecordDetail collection="tasks" id={id(1)} />
      </RecordPageProvider>,
    );
    await user.click(await screen.findByRole('button', { name: /more actions/i }));
    const items = await screen.findAllByRole('menuitem');
    expect(items.map((item) => item.textContent)).toEqual(['Delete', 'First', 'Second', 'Unknown component']);
    expect(items[3]).toHaveAttribute('aria-disabled', 'true');
    await user.click(screen.getByRole('menuitem', { name: 'First' }));
    expect(navigate).toHaveBeenCalledWith('app.a', { id: id(1) });
  });

  it('opens the tab of the deep link', async () => {
    renderBlock(
      <RecordPageProvider
        routes={ROUTES}
        tab="extra"
        tabs={[{ name: 'extra', label: 'Extra', content: 'Extra content' }]}
      >
        <RecordDetail collection="tasks" id={id(1)} />
      </RecordPageProvider>,
    );
    expect(await screen.findByText('Extra content')).toBeVisible();
  });

  it('shows no tab list without tabs', async () => {
    renderBlock(<RecordDetail collection="tasks" id={id(1)} routes={ROUTES} />);
    await screen.findByTestId('field-values');
    expect(screen.queryByRole('tablist')).not.toBeInTheDocument();
  });

  it('stacks rail items beside the record', async () => {
    renderBlock(
      <RecordPageProvider routes={ROUTES} rail={<ActionButton label="Open" route="app.a" />}>
        <RecordDetail collection="tasks" id={id(1)} />
      </RecordPageProvider>,
    );
    await screen.findByTestId('field-values');
    expect(within(screen.getByTestId('record-rail')).getByRole('link', { name: 'Open' })).toBeVisible();
  });

  it('puts toolbar items in the list toolbar', async () => {
    renderBlock(
      <RecordPageProvider toolbar={<ActionButton label="Import" route="app.import" />}>
        <RecordList collection="readings" routes={ROUTES} />
      </RecordPageProvider>,
    );
    expect(
      within(await screen.findByRole('group', { name: /filters/i })).getByRole('link', { name: 'Import' }),
    ).toBeInTheDocument();
  });

  it('renders form sections after the fields', async () => {
    renderBlock(
      <RecordPageProvider routes={ROUTES} sections={<p>After the fields</p>}>
        <RecordForm collection="tasks" />
      </RecordPageProvider>,
    );
    const fields = await screen.findByTestId('form-fields');
    const after = screen.getByText('After the fields');
    expect(fields.compareDocumentPosition(after) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('gives a slot view no slots, so it cannot nest itself', async () => {
    renderBlock(
      <RecordPageProvider
        routes={ROUTES}
        tab="extra"
        tabs={[{ name: 'extra', label: 'Extra', content: <RecordDetail collection="people" id={id(101)} /> }]}
      >
        <RecordDetail collection="tasks" id={id(1)} />
      </RecordPageProvider>,
    );
    expect(await screen.findByRole('heading', { level: 2, name: 'Sam Rivera' })).toBeInTheDocument();
    expect(screen.getAllByRole('tablist')).toHaveLength(1);
  });

  it('renders the action button as a route link', async () => {
    renderBlock(<ActionButton label="Go" icon="link" route="app.go" params={{ id: 'x' }} />);
    expect(screen.getByRole('link', { name: 'Go' })).toHaveAttribute('href', '/app.go/x');
  });
});

describe('defaultRecordView', () => {
  const schema = { ...TASKS, relatedLists: [{ collection: 'people', field: 'manager' }] };

  it('is a valid definition of compiled components, audit fields last', () => {
    const definition = defaultRecordView(schema);
    expect(structureProblems(definition)).toEqual([]);
    const root = definition.nodes[0] as ViewDefinitionComponentNode;
    expect(root.type).toBe('kn.record-detail');
    expect(root.props).toEqual({ collection: 'tasks', id: { $route: 'id' } });
    const walk = (nodes: ViewDefinition['nodes']): string[] =>
      nodes.flatMap((item) => {
        const component = item as ViewDefinitionComponentNode;
        return [component.type, ...Object.values(component.slots).flatMap(walk)];
      });
    expect(walk(definition.nodes).every((key) => VIEW_COMPONENT_KEYS.includes(key))).toBe(true);
    const body = root.slots.body as ViewDefinitionComponentNode[];
    const fields = (body[0]?.slots.children ?? []) as ViewDefinitionComponentNode[];
    expect(fields.map((field) => field.props.field).slice(0, 2)).toEqual(['title', 'notes']);
    expect(fields.at(-1)?.props.field).toBe('updatedBy');
    expect(body.at(-1)?.props).toEqual({ collection: 'people', field: 'manager' });
  });
});
