/** The list's bodies from the core's model: the board's moves (kn-dev spec p8/31 R9, R10). */
import type { RenderModelRecordList } from '@kn/protocol';
import { I18nProvider } from '@kn/ui';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { MESSAGES } from '../testing/render.tsx';
import { KanbanBody } from './ModelBodies.tsx';

type Board = Extract<NonNullable<RenderModelRecordList['body']>, { kind: 'kanban' }>;

const card = (key: string, movable: boolean) => ({ key, title: key, link: null, fields: [], movable });

const BOARD = {
  kind: 'kanban',
  fetching: false,
  canMove: true,
  lanes: [
    { key: 'open', label: 'Open', count: 2, cards: [card('Beta', true), card('Locked', false)] },
    { key: 'closed', label: 'Closed', count: 0, cards: [] },
    { key: null, label: '—', count: 0, cards: [] },
  ],
} as unknown as Board;

function board(body: Board = BOARD) {
  const dispatch = vi.fn();
  render(
    <I18nProvider messages={MESSAGES}>
      <KanbanBody body={body} moveLabel="Move…" drag pager={undefined} dispatch={dispatch} />
    </I18nProvider>,
  );
  return dispatch;
}

describe('the board', () => {
  it("the board's menu", async () => {
    const user = userEvent.setup();
    const dispatch = board();
    await user.click(screen.getByTestId('kanban-move-Beta'));
    expect(screen.getAllByRole('menuitem').map((item) => item.textContent)).toEqual(['Closed', '—', 'Move…']);
    await user.click(screen.getByRole('menuitem', { name: 'Closed' }));
    expect(dispatch).toHaveBeenLastCalledWith('move', { key: 'Beta', to: { lane: 'closed' } });
    await user.click(screen.getByTestId('kanban-move-Beta'));
    await user.click(screen.getByRole('menuitem', { name: 'Move…' }));
    expect(dispatch).toHaveBeenLastCalledWith('moveOpen', { key: 'Beta' });
  });

  it('a card that is not movable has no menu and does not drag', () => {
    board();
    expect(screen.queryByTestId('kanban-move-Locked')).toBeNull();
    expect(screen.getByTestId('kanban-card-Locked').dataset.draggable).toBeUndefined();
    expect(screen.getByTestId('kanban-card-Beta').dataset.draggable).toBe('true');
  });
});
