/**
 * `kn.record-header` 1.2.0 outside a view (kn-dev spec ops/ui-ledger R22): the status badge beside
 * the title, the key fields strip, the header's actions, and the 1.1.0 props unchanged.
 */

import type { RenderModelRecordHeader } from '@kn/protocol';
import { screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import type { RecordAction } from './context.tsx';
import { RecordDetail } from './RecordDetail.tsx';
import { RecordHeader, RecordHeaderNode } from './RecordHeader.tsx';
import { createFakeServer } from './testing/fakeServer.ts';
import { DEAL_RECORDS, DEALS, FIELD_TYPES, id, TASK_RECORDS, TASKS } from './testing/fixtures.ts';
import { renderBlock } from './testing/render.tsx';
import type { ViewComponentProps } from './view-runtime/registry.tsx';

const TONED = {
  ...DEALS,
  fields: DEALS.fields.map((field) =>
    field.name === 'stage'
      ? {
          ...field,
          picklist: {
            stage: true,
            values: [
              { value: 'open', label: 'Open', tone: 'info' as const },
              { value: 'won', label: 'Won', tone: 'success' as const },
            ],
          },
        }
      : field,
  ),
};

/** The records a test action's dialog opened for. */
const OPENED: string[] = [];

/** A record action's dialog that only notes the record it opened for. */
function NoteOpened({ record }: { readonly record: { readonly id: string } }): null {
  OPENED.push(record.id);
  return null;
}

function deals() {
  return createFakeServer({ fieldTypes: FIELD_TYPES, collections: [{ schema: TONED, records: DEAL_RECORDS }] });
}

describe('RecordHeader 1.2.0', () => {
  it('statusField draws a badge', async () => {
    renderBlock(<RecordDetail collection="deals" id={id(301)} header={<RecordHeader statusField="stage" />} />, {
      server: deals(),
    });
    const status = await screen.findByTestId('record-header-status');
    expect(status).toHaveTextContent('Open');
    expect(within(status).getByText('Open').closest('[data-tone]')).toHaveAttribute('data-tone', 'info');
    // The badge sits beside the heading, never inside it: the h1's name stays the title.
    expect(screen.getByRole('heading', { level: 1, name: 'Alpha' })).toBeInTheDocument();
  });

  it('highlightFields draw a labelled strip', async () => {
    renderBlock(
      <RecordDetail
        collection="deals"
        id={id(303)}
        header={<RecordHeader highlightFields={['amount', 'stage', 'dueAt', 'coverUrl']} />}
      />,
      { server: deals() },
    );
    const strip = await screen.findByTestId('record-header-highlights');
    const terms = within(strip)
      .getAllByRole('term')
      .map((term) => term.textContent);
    // An empty field drops (Gamma has no due time and no cover).
    expect(terms).toEqual(['Amount', 'Stage']);
    expect(within(strip).getByText('30')).toBeInTheDocument();
  });

  it('the first action is primary and opens its dialog', async () => {
    OPENED.length = 0;
    const action = (key: string): RecordAction => ({ key, labelKey: `test.${key}`, Dialog: NoteOpened });
    renderBlock(
      <RecordDetail collection="deals" id={id(301)} header={<RecordHeader actions={['win', 'lose', 'gone']} />} />,
      {
        server: deals(),
        recordActions: { win: action('win'), lose: action('lose') },
        messages: { 'test.win': 'Mark won', 'test.lose': 'Mark lost' },
      },
    );
    const buttons = await screen.findAllByTestId('record-header-action');
    // An action the host has no dialog for is not drawn.
    expect(buttons.map((button) => button.getAttribute('data-key'))).toEqual(['win', 'lose']);
    expect(buttons[0]).toHaveTextContent('Mark won');
    expect(buttons[0]?.className).toContain('bg-primary');
    expect(buttons[1]?.className).not.toContain('bg-primary');
    await userEvent.click(buttons[0] as HTMLElement);
    expect(OPENED).toEqual([id(301)]);
  });

  it('old props unchanged', async () => {
    renderBlock(
      <RecordDetail
        collection="tasks"
        id={id(1)}
        header={<RecordHeader titleFields={['title']} metaFields={['estimate', 'dueOn']} />}
      />,
    );
    const header = await screen.findByTestId('record-header');
    expect(within(header).getByRole('heading', { level: 1 })).toHaveTextContent(
      String(TASK_RECORDS[0]?.attributes.title),
    );
    expect(within(header).queryByTestId('record-header-status')).toBeNull();
    expect(within(header).queryByTestId('record-header-highlights')).toBeNull();
    expect(within(header).queryByTestId('record-header-action')).toBeNull();
    expect(within(header).getAllByRole('listitem').length).toBeGreaterThan(0);
    expect(TASKS.name).toBe('tasks');
  });
});

/** `kn.record-header` 1.3.0 (kn-dev spec p8/23 R16, R18, R19, R21): the core's data-defined items. */
describe('RecordHeader data-defined actions', () => {
  function drawn(
    actions: NonNullable<Extract<RenderModelRecordHeader, { status: 'ready' }>['actions']>,
    more: object = {},
  ) {
    const dispatch = vi.fn();
    const model = {
      status: 'ready',
      title: 'Alpha',
      avatar: null,
      meta: [],
      actions,
      ...more,
    } as RenderModelRecordHeader;
    const props = {
      testId: 'view-node-h',
      nodeId: 'h',
      props: {},
      model,
      slots: {},
      slotIds: {},
      on: {},
      dispatch,
      pending: false,
    } satisfies ViewComponentProps<RenderModelRecordHeader>;
    const view = renderBlock(<RecordHeaderNode {...props} />);
    return { dispatch, ...view };
  }

  it('meta and key fields draw one field twice (p8/40 R23)', () => {
    const errors = vi.spyOn(console, 'error').mockImplementation(() => {});
    const twice = [
      { field: 'region', label: 'Region', value: { text: 'North' } },
      { field: 'region', label: 'Where', value: { text: 'North' } },
    ];
    drawn([], { meta: twice, highlights: twice });
    expect(screen.getAllByRole('listitem')).toHaveLength(2);
    expect(screen.getByText('Region')).toBeInTheDocument();
    expect(screen.getByText('Where')).toBeInTheDocument();
    expect(errors).not.toHaveBeenCalled();
    errors.mockRestore();
  });

  it('a press sends action {key}; the first is primary; a link is followed with its query', async () => {
    const { dispatch, navigate } = drawn([
      { key: 'publish', label: 'Publish', tone: 'primary', busy: false, icon: 'send' },
      { key: 'cover', label: 'Mark covered', tone: 'neutral', busy: false },
      {
        key: 'add-shift',
        label: 'Add shift',
        tone: 'neutral',
        busy: false,
        link: { route: 'records.new', params: { collection: 'shifts' }, query: { values: '{"week":"w1"}' } },
      },
    ]);
    const buttons = screen.getAllByTestId('record-header-action');
    expect(buttons.map((button) => button.getAttribute('data-key'))).toEqual(['publish', 'cover', 'add-shift']);
    expect(buttons[0]?.className).toContain('bg-primary');
    expect(buttons[1]?.className).not.toContain('bg-primary');
    await userEvent.click(buttons[0] as HTMLElement);
    expect(dispatch).toHaveBeenCalledWith('action', { key: 'publish' });
    await userEvent.click(buttons[2] as HTMLElement);
    expect(dispatch).toHaveBeenCalledTimes(1);
    expect(navigate).toHaveBeenCalledWith(
      'records.new',
      { collection: 'shifts' },
      { query: { values: '{"week":"w1"}' } },
    );
  });

  it('a busy item is busy and a disabled one shows its reason; neither sends', async () => {
    const { dispatch } = drawn([
      { key: 'publish', label: 'Publish', tone: 'primary', busy: true },
      {
        key: 'cover',
        label: 'Mark covered',
        tone: 'neutral',
        busy: false,
        disabled: { reason: 'Locked while pending' },
      },
    ]);
    const [busy, locked] = screen.getAllByTestId('record-header-action');
    expect(busy).toHaveAttribute('aria-busy', 'true');
    expect(busy).toBeDisabled();
    expect(locked).toBeDisabled();
    expect(locked).toHaveAttribute('title', 'Locked while pending');
    await userEvent.click(locked as HTMLElement);
    expect(dispatch).not.toHaveBeenCalled();
  });
});
