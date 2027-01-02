import { ApiError } from '@kn/sdk';
import { act, fireEvent, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import type { BlocksEditing, LeavingProps } from '../context.tsx';
import { renderBlock } from '../testing/render.tsx';
import { EditSessionParts, UndoRedo, useEditSession } from './EditSession.tsx';
import { EditSession, type SessionPort } from './session.ts';

interface Item {
  readonly title: string;
  readonly note: string;
}
const ITEM: Item = { title: 'One', note: '' };
const stale = () => new ApiError({ kind: 'http', status: 412 });

const leaving: { props?: LeavingProps } = {};
const Leaving = (props: LeavingProps) => {
  leaving.props = props;
  return null;
};

function Editor({
  session,
  onSave,
  note,
  onCopy,
}: {
  readonly session: EditSession<Item>;
  readonly onSave: () => void;
  readonly note: string | undefined;
  readonly onCopy: (() => void) | undefined;
}) {
  useEditSession(session);
  return (
    <>
      <EditSessionParts session={session} onSave={onSave} note={note} onCopy={onCopy} />
      <UndoRedo of={session} />
      <input
        aria-label="Title"
        value={session.present.title}
        onChange={(event) => session.edit((now) => ({ ...now, title: event.target.value }))}
      />
      <input type="checkbox" aria-label="Check" />
    </>
  );
}

function setUp(
  options: {
    readonly port?: Partial<SessionPort<Item>>;
    readonly kept?: string;
    readonly full?: boolean;
    readonly note?: string;
    readonly onCopy?: () => void;
  } = {},
) {
  const drafts = new Map<string, string>(options.kept === undefined ? [] : [['k', options.kept]]);
  const editing: BlocksEditing = {
    drafts: {
      getItem: (key) => drafts.get(key) ?? null,
      setItem: (key, value) => {
        if (options.full === true) throw new Error('full');
        drafts.set(key, value);
      },
      removeItem: (key) => void drafts.delete(key),
    },
    Leaving,
  };
  const session = new EditSession<Item>(
    {
      port: {
        load: async () => ({ value: { title: 'Theirs', note: 'n' }, etag: '"2"' }),
        save: async ({ value }) => ({ value, etag: '"3"' }),
        ...options.port,
      },
      storage: editing.drafts,
      now: () => Date.now(),
    },
    { value: ITEM, etag: '"1"' },
    { key: 'k' },
  );
  const onSave = vi.fn(() => void session.save());
  renderBlock(<Editor session={session} onSave={onSave} note={options.note} onCopy={options.onCopy} />, { editing });
  return { session, drafts, onSave };
}
const edit = (session: EditSession<Item>, title: string) => act(() => session.edit((now) => ({ ...now, title }), true));

describe('the parts every editor draws of its session (p8/45)', () => {
  it('undo and redo work by button and by key, and a text field undoes itself (R2)', async () => {
    const user = userEvent.setup();
    const { session, onSave } = setUp();
    expect(screen.getByTestId('kn-edit-undo')).toBeDisabled();
    edit(session, 'Two');
    await user.click(screen.getByTestId('kn-edit-undo'));
    expect(session.present.title).toBe('One');
    await user.click(screen.getByTestId('kn-edit-redo'));
    expect(session.present.title).toBe('Two');
    fireEvent.keyDown(document.body, { key: 'z', metaKey: true });
    expect(session.present.title).toBe('One');
    fireEvent.keyDown(screen.getByLabelText('Check'), { key: 'z', ctrlKey: true, shiftKey: true });
    expect(session.present.title).toBe('Two');
    fireEvent.keyDown(screen.getByLabelText('Title'), { key: 'z', ctrlKey: true });
    expect(session.present.title).toBe('Two');
    fireEvent.keyDown(screen.getByLabelText('Title'), { key: 's', ctrlKey: true });
    expect(onSave).toHaveBeenCalledOnce();
  });

  it('offers the kept draft: restored, discarded, and restored when the question is closed (R3)', async () => {
    const user = userEvent.setup();
    const kept = JSON.stringify({ changes: { title: 'Kept' }, etag: '"0"' });
    const first = setUp({ kept });
    expect(screen.getByTestId('kn-edit-draft')).toHaveTextContent('Another version was saved since');
    await user.keyboard('{Escape}');
    expect(first.session.present.title).toBe('Kept');
  });

  it('discards the kept draft on request', async () => {
    const user = userEvent.setup();
    const { session, drafts } = setUp({ kept: JSON.stringify({ changes: { title: 'Kept' }, etag: '"1"' }) });
    await user.click(screen.getByTestId('kn-edit-draft-discard'));
    expect([session.present.title, drafts.size]).toEqual(['One', 0]);
    expect(screen.queryByTestId('kn-edit-draft')).toBeNull();
  });

  it('says when the tab keeps no draft', () => {
    const { session } = setUp({ full: true });
    expect(screen.queryByTestId('kn-edit-unkept')).toBeNull();
    edit(session, 'Two');
    expect(screen.getByTestId('kn-edit-unkept')).toHaveRole('status');
  });

  it('asks before leaving, and drops the draft of what is discarded (R5)', () => {
    const { session, drafts } = setUp();
    expect(leaving.props?.when()).toBe(false);
    edit(session, 'Two');
    expect(leaving.props?.when()).toBe(true);
    leaving.props?.onAnswer?.(false);
    expect(drafts.size).toBe(1);
    leaving.props?.onAnswer?.(true);
    expect(drafts.size).toBe(0);
  });

  it('a conflict offers theirs, mine and neither, and says where the replaced version is (R7)', async () => {
    const user = userEvent.setup();
    const saves: unknown[] = [];
    const save: SessionPort<Item>['save'] = async ({ value, changes, etag }) => {
      saves.push([changes, etag]);
      if (etag === '"1"') throw stale();
      return { value, etag: '"3"' };
    };
    const { session } = setUp({ port: { save }, note: 'The words are saved.' });
    edit(session, 'Mine');
    await act(async () => void (await session.save()));
    const dialog = screen.getByTestId('kn-edit-conflict');
    expect(dialog).toHaveTextContent('stays in the history');
    expect(screen.getByTestId('kn-edit-conflict-note')).toHaveTextContent('The words are saved.');
    await user.click(screen.getByTestId('kn-edit-conflict-keep'));
    expect(session.present.title).toBe('Mine');
    await act(async () => void (await session.save()));
    await user.click(screen.getByTestId('kn-edit-conflict-mine'));
    expect(saves.at(-1)).toEqual([{ title: 'Mine' }, '"2"']);
    expect(session.present).toEqual({ title: 'Mine', note: 'n' });
  });

  it('an editor may offer a copy in place of saving mine (R8)', async () => {
    const user = userEvent.setup();
    const onCopy = vi.fn();
    const { session } = setUp({ port: { save: () => Promise.reject(stale()) }, onCopy });
    edit(session, 'Mine');
    await act(async () => void (await session.save()));
    await user.click(screen.getByRole('button', { name: 'Save a copy' }));
    expect(onCopy).toHaveBeenCalledOnce();
    await user.click(screen.getByTestId('kn-edit-conflict-theirs'));
    expect([session.present.title, session.canUndo]).toEqual(['Theirs', true]);
  });
});
