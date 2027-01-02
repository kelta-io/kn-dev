/**
 * What every editor of a whole item draws of its session (kn-dev spec p8/45 R2–R7): undo and redo by
 * button and key, the question before leaving, the kept draft's offer and the answer to a conflict.
 */
import { Button, Dialog, Icon, useT } from '@kn/ui';
import { type ReactNode, useEffect, useRef, useSyncExternalStore } from 'react';
import { useBlocks } from '../context.tsx';
import type { EditSession, Outcome, SessionState } from './session.ts';

/** The session's state, drawn again with each change of it. */
export const useEditSession = <T extends object>(session: EditSession<T>): SessionState<T> =>
  useSyncExternalStore(session.subscribe, () => session.state);

const TEXT_INPUTS = new Set(['text', 'search', 'url', 'tel', 'email', 'password', 'number', 'date', 'time']);

/** Text fields undo what is typed in them themselves, and the session follows. */
const undoesItself = (target: EventTarget | null): boolean =>
  target instanceof HTMLTextAreaElement ||
  (target instanceof HTMLInputElement && TEXT_INPUTS.has(target.type)) ||
  (target instanceof HTMLElement && target.closest('[contenteditable="true"]') !== null);

/** `Mod+Z`, `Mod+Shift+Z` (and `Mod+Y`) and `Mod+S`, wherever the page has the focus but in a dialog. */
function useKeys(session: Pick<EditSession<object>, 'undo' | 'redo'>, onSave: () => void): void {
  const latest = useRef({ session, onSave });
  latest.current = { session, onSave };
  useEffect(() => {
    const press = (event: KeyboardEvent): void => {
      if (!(event.metaKey || event.ctrlKey) || event.altKey || event.defaultPrevented) return;
      if (event.target instanceof Element && event.target.closest('[role="dialog"],[role="alertdialog"]')) return;
      const key = event.key.toLowerCase();
      if (key === 's') {
        event.preventDefault();
        latest.current.onSave();
      } else if ((key === 'z' || key === 'y') && !undoesItself(event.target)) {
        event.preventDefault();
        if (key === 'y' || event.shiftKey) latest.current.session.redo();
        else latest.current.session.undo();
      }
    };
    document.addEventListener('keydown', press);
    return () => document.removeEventListener('keydown', press);
  }, []);
}

/** What draws the two buttons: the session, or the builder that says what was undone. */
export interface Undoable {
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  undo(): void;
  redo(): void;
}

export function UndoRedo({
  of,
  testIds = 'kn-edit',
}: {
  readonly of: Undoable;
  /** The start of the buttons' test ids: `<testIds>-undo` and `<testIds>-redo`. */
  readonly testIds?: string | undefined;
}): ReactNode {
  const t = useT();
  return (
    <>
      <Button
        type="button"
        variant="ghost"
        size="icon"
        testId={`${testIds}-undo`}
        aria-label={t('blocks.edit.undo')}
        disabled={!of.canUndo}
        onClick={() => of.undo()}
      >
        <Icon name="undo" />
      </Button>
      <Button
        type="button"
        variant="ghost"
        size="icon"
        testId={`${testIds}-redo`}
        aria-label={t('blocks.edit.redo')}
        disabled={!of.canRedo}
        onClick={() => of.redo()}
      >
        <Icon name="redo" />
      </Button>
    </>
  );
}

export interface ConflictDialogProps {
  readonly open: boolean;
  readonly busy?: boolean | undefined;
  /** What else the person should know: that part of it is saved. */
  readonly note?: string | undefined;
  /** Taking theirs can be undone; a form with no undo says that the edits are lost. */
  readonly undoable?: boolean | undefined;
  /** In place of saving mine: a copy of this person's own (R8). */
  readonly onCopy?: (() => void) | undefined;
  readonly onUseTheirs: () => void;
  readonly onSaveMine: () => void;
  readonly onKeepEditing: () => void;
}

/** Somebody saved another version meanwhile (R7). */
export function ConflictDialog({
  open,
  busy = false,
  note,
  undoable = true,
  onCopy,
  onUseTheirs,
  onSaveMine,
  onKeepEditing,
}: ConflictDialogProps): ReactNode {
  const t = useT();
  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next) onKeepEditing();
      }}
      testId="kn-edit-conflict"
      title={t('blocks.edit.conflict.title')}
      description={t('blocks.edit.conflict.description')}
      footer={
        <>
          <Button type="button" variant="ghost" testId="kn-edit-conflict-keep" onClick={onKeepEditing}>
            {t('blocks.edit.conflict.keep')}
          </Button>
          <Button
            type="button"
            variant="secondary"
            testId="kn-edit-conflict-theirs"
            disabled={busy}
            onClick={onUseTheirs}
          >
            {t('blocks.edit.conflict.theirs')}
          </Button>
          <Button type="button" testId="kn-edit-conflict-mine" disabled={busy} onClick={onCopy ?? onSaveMine}>
            {t(onCopy === undefined ? 'blocks.edit.conflict.mine' : 'blocks.edit.conflict.copy')}
          </Button>
        </>
      }
    >
      <ul className="m-0 flex list-disc flex-col gap-1 ps-5 text-sm">
        <li>{t(undoable ? 'blocks.edit.conflict.theirsHint' : 'blocks.edit.conflict.theirsLoses')}</li>
        <li>{t(onCopy === undefined ? 'blocks.edit.conflict.mineHint' : 'blocks.edit.conflict.copyHint')}</li>
      </ul>
      {note === undefined ? null : (
        <p data-testid="kn-edit-conflict-note" className="m-0 text-sm">
          {note}
        </p>
      )}
    </Dialog>
  );
}

/** A draft this tab kept is offered, never taken (R3). Closing the question restores it, which loses nothing. */
function DraftOffer<T extends object>({ session }: { readonly session: EditSession<T> }): ReactNode {
  const t = useT();
  const { offered } = useEditSession(session);
  return (
    <Dialog
      open={offered !== null}
      onOpenChange={(open) => {
        if (!open) session.restore();
      }}
      testId="kn-edit-draft"
      title={t('blocks.edit.draft.title')}
      description={t(offered?.older === true ? 'blocks.edit.draft.older' : 'blocks.edit.draft.description')}
      footer={
        <>
          <Button
            type="button"
            variant="secondary"
            testId="kn-edit-draft-discard"
            onClick={() => session.discardDraft()}
          >
            {t('blocks.edit.draft.discard')}
          </Button>
          <Button type="button" testId="kn-edit-draft-restore" onClick={() => session.restore()}>
            {t('blocks.edit.draft.restore')}
          </Button>
        </>
      }
    />
  );
}

export interface EditSessionPartsProps<T extends object> {
  readonly session: EditSession<T>;
  /** Saves as the editor's own button does: `Mod+S`. */
  readonly onSave: () => void;
  /** What undoes, when the editor does more than the session: `Mod+Z`. */
  readonly undoable?: Pick<Undoable, 'undo' | 'redo'> | undefined;
  readonly note?: string | undefined;
  readonly onCopy?: (() => void) | undefined;
  /** After the person chose to save theirs over, and how that ended. */
  readonly onSavedMine?: ((outcome: Outcome) => void) | undefined;
}

/** An editor draws it once, above what is edited: it takes no room but for a draft that is not kept. */
export function EditSessionParts<T extends object>({
  session,
  onSave,
  undoable,
  note,
  onCopy,
  onSavedMine,
}: EditSessionPartsProps<T>): ReactNode {
  const t = useT();
  const Leaving = useBlocks().editing?.Leaving;
  const { conflict, unkept } = useEditSession(session);
  useKeys(undoable ?? session, onSave);
  return (
    <>
      {Leaving === undefined ? null : (
        <Leaving
          when={() => session.atRisk}
          onAnswer={(discard) => {
            if (discard) session.abandon();
          }}
        />
      )}
      <DraftOffer session={session} />
      <ConflictDialog
        open={conflict !== null}
        note={note}
        onCopy={onCopy}
        onUseTheirs={() => session.takeTheirs()}
        onSaveMine={() => void session.saveMine().then(onSavedMine)}
        onKeepEditing={() => session.keepEditing()}
      />
      {unkept ? (
        <p role="status" data-testid="kn-edit-unkept" className="m-0 rounded-md border border-warning p-2 text-sm">
          {t('blocks.edit.unkept')}
        </p>
      ) : null}
    </>
  );
}
