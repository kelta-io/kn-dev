/**
 * `kn.record-header` 1.2.0 outside a view (kn-dev spec ops/ui-ledger R22): the status badge beside
 * the title, the key fields strip, the header's actions, and the 1.1.0 props unchanged.
 */
import { screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import type { RecordAction } from './context.tsx';
import { RecordDetail } from './RecordDetail.tsx';
import { RecordHeader } from './RecordHeader.tsx';
import { createFakeServer } from './testing/fakeServer.ts';
import { DEAL_RECORDS, DEALS, FIELD_TYPES, id, TASK_RECORDS, TASKS } from './testing/fixtures.ts';
import { renderBlock } from './testing/render.tsx';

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
