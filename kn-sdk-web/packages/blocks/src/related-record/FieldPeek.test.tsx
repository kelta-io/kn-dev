/** A reference value in a record detail's field list, and a `kn.record-field`, offers the peek (kn-dev spec p8/29 R11). */
import type { RenderModelRecordDetailField } from '@kn/protocol';
import { act, fireEvent, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { InlineFieldView } from '../RecordField.tsx';
import { renderBlock } from '../testing/render.tsx';
import type { PeekModel } from './model.ts';

const PEEK: PeekModel = {
  status: 'ready',
  title: 'Person',
  value: { text: 'Ada Lovelace', icon: 'user' },
  rows: [{ field: 'email', label: 'Email', value: { text: 'ada@example.test' } }],
  open: { route: 'record', params: { collection: 'people', id: 'p1' } },
};

const field = (editable: boolean, peek?: PeekModel): RenderModelRecordDetailField =>
  ({
    field: 'person',
    label: 'Person',
    value: {
      text: 'Ada Lovelace',
      icon: 'user',
      link: { route: 'record', params: { collection: 'people', id: 'p1' } },
    },
    editable,
    ...(peek === undefined ? {} : { peek }),
  }) as unknown as RenderModelRecordDetailField;

describe('a reference value with a peek', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  for (const editable of [false, true]) {
    it(`opens the target's card on hover and asks the core for the read (${editable ? 'editable' : 'read-only'})`, () => {
      const dispatch = vi.fn();
      renderBlock(<InlineFieldView field={field(editable, { ...PEEK, status: 'loading' })} dispatch={dispatch} />);
      fireEvent.pointerEnter(screen.getByTestId('related-record-chip'), { pointerType: 'mouse' });
      act(() => vi.advanceTimersByTime(400));
      expect(screen.getByRole('dialog', { name: 'Ada Lovelace' })).toBeInTheDocument();
      expect(dispatch).toHaveBeenCalledWith('peek', { field: 'person' });
      fireEvent.pointerLeave(screen.getByTestId('related-record-chip'), { pointerType: 'mouse' });
      act(() => vi.advanceTimersByTime(150));
      expect(screen.queryByRole('dialog')).toBeNull();
      expect(dispatch).toHaveBeenLastCalledWith('peekClose', { field: 'person' });
    });
  }

  it('a reference with no peek is the plain link', () => {
    renderBlock(<InlineFieldView field={field(false)} dispatch={vi.fn()} />);
    expect(screen.getByRole('link', { name: /Ada Lovelace/ })).toBeInTheDocument();
    expect(screen.queryByTestId('related-record-chip')).toBeNull();
  });
});
