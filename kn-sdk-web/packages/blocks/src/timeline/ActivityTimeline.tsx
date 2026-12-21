/**
 * `kn.timeline` with `activity: true` (kn-dev spec p8/25 R20–R22): a renderer of the core's model
 * (`render-models/kn.timeline.v1`). The core reads and merges the record's sources, words every
 * entry, decides what the caller may do and runs the writes; this draws and sends events.
 */
import type { RenderModelRecordFormControl, RenderModelTimeline } from '@kn/protocol';
import { AlertDialog, Button, cn, ErrorMessage, Skeleton, useT } from '@kn/ui';
import { type MouseEvent, type ReactNode, useContext } from 'react';
import { CoreFieldControl } from '../CoreFieldControl.tsx';
import { RichTextView } from '../RichTextView.tsx';
import { RecordVersion } from '../record-version.ts';
import { isRichTextDocument } from '../richText.ts';

type Activity = Extract<RenderModelTimeline, { mode: 'activity'; data: 'pending' | 'ready' }>;
type Entry = Activity['entries'][number];
type Note = NonNullable<Entry['note']>;
type Dispatch = (name: string, payload?: unknown) => void;

/** An entry's title: a link to the History tab for a version, else plain text. */
function Title({ entry }: { readonly entry: Entry }): ReactNode {
  const selection = useContext(RecordVersion);
  const { version } = entry;
  if (entry.title === null) {
    return null;
  }
  if (version === null) {
    return <span className={entry.note?.task?.done === true ? 'line-through' : undefined}>{entry.title}</span>;
  }
  function open(event: MouseEvent<HTMLAnchorElement>): void {
    if (version !== null && selection !== null) {
      event.preventDefault();
      selection.open(version.number);
    }
  }
  return (
    <a href={`?tab=history&version=${version.number}`} onClick={open} className="text-primary hover:underline">
      {entry.title}
    </a>
  );
}

function Editing({
  editing,
  dispatch,
}: {
  readonly editing: NonNullable<Note['editing']>;
  readonly dispatch: Dispatch;
}): ReactNode {
  return (
    <form
      data-testid="activity-edit"
      className="flex flex-col gap-2"
      onSubmit={(event) => {
        event.preventDefault();
        if (editing.canSave) dispatch('save');
      }}
    >
      {editing.fields.map((control) => (
        <CoreFieldControl
          key={control.field}
          control={control as unknown as RenderModelRecordFormControl}
          dispatch={dispatch}
        />
      ))}
      {editing.failure === null ? null : (
        <p role="alert" className="m-0 text-danger text-sm">
          {editing.failure}
        </p>
      )}
      <div className="flex gap-2">
        <Button type="submit" size="sm" disabled={!editing.canSave} aria-busy={editing.busy || undefined}>
          {editing.saveLabel}
        </Button>
        <Button type="button" size="sm" variant="secondary" onClick={() => dispatch('cancel')}>
          {editing.cancelLabel}
        </Button>
      </div>
    </form>
  );
}

function NoteParts({
  entry,
  note,
  dispatch,
}: {
  readonly entry: Entry;
  readonly note: Note;
  readonly dispatch: Dispatch;
}): ReactNode {
  const { actions, task, confirm } = note;
  const key = { key: entry.key };
  const act = (label: string | null, event: string, testId: string): ReactNode =>
    label === null ? null : (
      <Button testId={testId} size="sm" variant="secondary" disabled={note.busy} onClick={() => dispatch(event, key)}>
        {label}
      </Button>
    );
  return (
    <>
      {note.editing !== null ? (
        <Editing editing={note.editing} dispatch={dispatch} />
      ) : (
        <>
          <Title entry={entry} />
          {isRichTextDocument(note.body) ? <RichTextView document={note.body} links /> : null}
        </>
      )}
      {task === null || (task.assignee === null && task.dueText === null) ? null : (
        <span className="flex flex-wrap gap-x-2 text-muted-fg text-xs">
          {task.assignee === null ? null : <span data-testid="activity-assignee">{task.assignee}</span>}
          {task.dueText === null ? null : (
            <span data-testid="activity-due" className={cn(task.overdue && 'text-danger')}>
              {task.dueText}
            </span>
          )}
        </span>
      )}
      {note.editing !== null || (actions.toggleDone === null && actions.edit === null) ? null : (
        <span className="flex flex-wrap gap-2">
          {act(actions.toggleDone, 'toggleDone', 'activity-toggle-done')}
          {act(actions.edit, 'edit', 'activity-edit-button')}
          {act(actions.remove, 'remove', 'activity-remove')}
        </span>
      )}
      {confirm === null ? null : (
        <AlertDialog
          open
          onOpenChange={(open) => {
            if (!open) dispatch('cancelRemove');
          }}
          title={confirm.title}
          description=""
          confirmLabel={confirm.confirm}
          cancelLabel={confirm.cancel}
          confirmTestId="confirm-dialog-confirm"
          onConfirm={() => dispatch('confirmRemove', key)}
        />
      )}
    </>
  );
}

function Line({ entry, dispatch }: { readonly entry: Entry; readonly dispatch: Dispatch }): ReactNode {
  const { note, download } = entry;
  return (
    <li data-testid="activity-entry" data-kind={entry.kind} className="flex flex-col gap-0.5 text-sm">
      {note === null ? <Title entry={entry} /> : <NoteParts entry={entry} note={note} dispatch={dispatch} />}
      {entry.detail === null ? null : <span className="whitespace-pre-line break-words">{entry.detail}</span>}
      {download === null ? null : (
        <span>
          <Button
            testId="activity-download"
            size="sm"
            variant="secondary"
            onClick={() => dispatch('download', { key: entry.key })}
          >
            {download.label}
          </Button>
        </span>
      )}
      <span className="text-muted-fg text-xs">
        {[entry.actor, entry.timeText, note?.editedText ?? null].filter(Boolean).join(' · ')}
      </span>
    </li>
  );
}

/** The record's activity, drawn from the core's model. */
export function ActivityTimeline({
  model,
  dispatch,
}: {
  readonly model: Activity;
  readonly dispatch: Dispatch;
}): ReactNode {
  const t = useT();
  return (
    <section
      data-testid="record-activity"
      aria-label={t('blocks.activity.title')}
      className="kn-record-activity flex flex-col gap-2"
    >
      <h2 className="m-0 font-medium text-sm">{t('blocks.activity.title')}</h2>
      {model.listFailed === null ? null : (
        <ErrorMessage
          testId="activity-failure"
          title={model.listFailed.text}
          retryLabel={model.listFailed.retryLabel}
          onRetry={() => dispatch('retry')}
        />
      )}
      {model.failures.map((failure) => (
        // p8/23 R24: the failing source is named, with its own Retry; the others' entries stay.
        <div key={failure.source} data-source={failure.source}>
          <ErrorMessage
            testId="activity-failure"
            title={failure.text}
            retryLabel={failure.retryLabel}
            onRetry={() => dispatch('retry', { source: failure.source })}
          />
        </div>
      ))}
      {model.data === 'pending' ? (
        <Skeleton className="h-16 w-full" />
      ) : model.empty ? (
        <p className="m-0 text-muted-fg text-sm">{model.emptyText}</p>
      ) : (
        <ol className="m-0 flex list-none flex-col gap-3 p-0">
          {model.entries.map((entry) => (
            <Line key={entry.key} entry={entry} dispatch={dispatch} />
          ))}
        </ol>
      )}
      {model.more ? (
        <div>
          <Button variant="secondary" onClick={() => dispatch('more')}>
            {model.moreLabel}
          </Button>
        </div>
      ) : null}
    </section>
  );
}
