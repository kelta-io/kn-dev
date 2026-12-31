/**
 * The questions of a report's page (kn-dev spec p11/02 R35, R40): one question at a time (rename,
 * move, publish, take back, delete), and the share dialog, each change of which saves at once.
 */
import type { RenderModelReportPageDialog, RenderModelReportPageShare } from '@kn/protocol';
import { Button, Dialog, Field, Input, NativeSelect, Skeleton } from '@kn/ui';
import { type ReactNode, useId } from 'react';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

type Dispatch = ViewComponentProps['dispatch'];

function Failure({ text }: { readonly text: string | null }): ReactNode {
  return text === null ? null : (
    <p role="alert" className="m-0 text-danger text-sm">
      {text}
    </p>
  );
}

function Warnings({ texts }: { readonly texts: readonly string[] }): ReactNode {
  return texts.length === 0 ? null : (
    <ul data-testid="kn-report-warnings" className="m-0 flex flex-col gap-1 ps-5 text-sm">
      {texts.map((text) => (
        <li key={text}>{text}</li>
      ))}
    </ul>
  );
}

export function QuestionDialog({
  dialog,
  dispatch,
}: {
  readonly dialog: RenderModelReportPageDialog;
  readonly dispatch: Dispatch;
}): ReactNode {
  const id = useId();
  const { input, choices } = dialog;
  const busy = dialog.status === 'saving';
  return (
    <Dialog
      open
      testId="kn-report-dialog"
      title={dialog.title}
      onOpenChange={(open) => {
        if (!open) dispatch('close');
      }}
    >
      <form
        data-kind={dialog.kind}
        className="flex flex-col gap-3"
        onSubmit={(event) => {
          event.preventDefault();
          if (dialog.status === 'ready') dispatch('submit');
        }}
      >
        {dialog.text.map((text) => (
          <p key={text} className="m-0 text-sm">
            {text}
          </p>
        ))}
        {input === null ? null : (
          <Field id={id} label={input.label}>
            {(aria) => (
              <Input
                {...aria}
                testId="kn-report-dialog-input"
                value={input.value}
                maxLength={input.maxLength}
                onChange={(event) => dispatch('input', { value: event.target.value })}
              />
            )}
          </Field>
        )}
        {choices === null ? null : (
          <Field id={id} label={choices.label}>
            {(aria) => (
              <NativeSelect
                {...aria}
                testId="kn-report-dialog-choice"
                value={choices.value}
                onChange={(event) => dispatch('choose', { value: event.target.value })}
              >
                {choices.options.map((option) => (
                  <option key={option.value} value={option.value}>
                    {option.label}
                  </option>
                ))}
              </NativeSelect>
            )}
          </Field>
        )}
        {dialog.status === 'loading' ? <Skeleton className="h-8 w-full" /> : null}
        <Warnings texts={dialog.warnings} />
        <Failure text={dialog.error} />
        <div className="flex justify-end gap-2">
          <Button variant="secondary" onClick={() => dispatch('close')}>
            {dialog.cancel}
          </Button>
          {dialog.status === 'error' ? null : (
            <Button
              type="submit"
              testId="kn-report-dialog-submit"
              variant={dialog.submit.danger ? 'danger' : 'primary'}
              disabled={dialog.status === 'loading'}
              aria-busy={busy ? true : undefined}
            >
              {dialog.submit.label}
            </Button>
          )}
        </div>
      </form>
    </Dialog>
  );
}

function Search({
  search,
  dispatch,
}: {
  readonly search: NonNullable<RenderModelReportPageShare['search']>;
  readonly dispatch: Dispatch;
}): ReactNode {
  const id = useId();
  return (
    <div className="flex flex-col gap-2">
      <Field id={id} label={search.label}>
        {(aria) => (
          <Input
            {...aria}
            type="search"
            testId="kn-report-share-search"
            autoComplete="off"
            value={search.text}
            onChange={(event) => dispatch('search', { text: event.target.value })}
          />
        )}
      </Field>
      <div role="status">
        {search.status === 'loading' ? <Skeleton className="h-8 w-full" /> : null}
        {search.message === null ? null : <p className="m-0 text-muted-fg text-sm">{search.message}</p>}
      </div>
      {search.results.length === 0 ? null : (
        <ul aria-label={search.label} className="m-0 flex list-none flex-col p-0">
          {search.results.map((result) => (
            <li key={result.id}>
              <button
                type="button"
                data-testid="kn-report-share-result"
                data-id={result.id}
                disabled={result.added}
                className="flex min-h-11 w-full flex-col items-start justify-center rounded-md px-2 text-start text-sm hover:bg-accent disabled:opacity-60"
                onClick={() => dispatch('add', { id: result.id })}
              >
                <span className="font-medium">{result.name}</span>
                <span className="text-muted-fg text-xs">{result.detail}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function People({
  share,
  dispatch,
}: {
  readonly share: RenderModelReportPageShare;
  readonly dispatch: Dispatch;
}): ReactNode {
  if (share.peopleEmpty !== null) return <p className="m-0 text-muted-fg text-sm">{share.peopleEmpty}</p>;
  return (
    <ul className="m-0 flex list-none flex-col gap-1 p-0">
      {share.people.map((person) => (
        <li
          key={person.id}
          data-testid="kn-report-share-person"
          data-id={person.id}
          aria-busy={person.busy}
          className="flex flex-wrap items-center justify-between gap-2 border-accent border-b py-1 text-sm"
        >
          <span className="flex min-w-0 flex-1 flex-col">
            <span className="break-words font-medium">{person.name}</span>
            <span className="text-muted-fg text-xs">{person.detail}</span>
          </span>
          <NativeSelect
            aria-label={person.name}
            className="w-auto"
            disabled={person.busy}
            value={person.access}
            onChange={(event) => dispatch('access', { id: person.id, access: event.target.value })}
          >
            {share.accessOptions.map((option) => (
              <option key={option.value} value={option.value}>
                {option.label}
              </option>
            ))}
          </NativeSelect>
          <Button
            variant="ghost"
            size="sm"
            disabled={person.busy}
            aria-label={`${share.removeLabel} ${person.name}`}
            onClick={() => dispatch('remove', { id: person.id })}
          >
            {share.removeLabel}
          </Button>
        </li>
      ))}
    </ul>
  );
}

export function ShareDialog({
  share,
  dispatch,
  onCopy,
}: {
  readonly share: RenderModelReportPageShare;
  readonly dispatch: Dispatch;
  readonly onCopy: () => void;
}): ReactNode {
  const name = useId();
  const { confirm } = share;
  return (
    <Dialog
      open
      testId="kn-report-share"
      title={share.title}
      onOpenChange={(open) => {
        if (!open) dispatch('close');
      }}
      footer={
        <>
          <Button variant="secondary" testId="kn-report-share-copy" onClick={onCopy}>
            {share.copyLabel}
          </Button>
          <Button onClick={() => dispatch('close')}>{share.closeLabel}</Button>
        </>
      }
    >
      <div className="flex flex-col gap-4">
        {share.status === 'loading' ? <Skeleton testId="kn-report-share-loading" className="h-24 w-full" /> : null}
        <Failure text={share.error} />
        <fieldset className="m-0 flex flex-col gap-1 border-0 p-0">
          <legend className="sr-only">{share.title}</legend>
          {share.modes.map((mode) => (
            <label
              key={mode.key}
              data-testid="kn-report-share-mode"
              data-key={mode.key}
              className="flex min-h-11 items-start gap-2 rounded-md p-2 text-sm hover:bg-accent"
            >
              <input
                type="radio"
                name={name}
                className="mt-1"
                checked={share.mode === mode.key}
                disabled={share.status !== 'ready' || confirm !== null}
                onChange={() => dispatch('mode', { key: mode.key })}
              />
              <span className="flex flex-col">
                <span className="font-medium">{mode.label}</span>
                <span className="text-muted-fg text-xs">{mode.hint}</span>
              </span>
            </label>
          ))}
        </fieldset>
        {confirm === null ? null : (
          <div
            role="alert"
            data-testid="kn-report-share-confirm"
            className="flex flex-col gap-2 rounded-md border border-warning p-3"
          >
            {confirm.text.map((text) => (
              <p key={text} className="m-0 text-sm">
                {text}
              </p>
            ))}
            {confirm.status === 'loading' ? <Skeleton className="h-6 w-full" /> : null}
            <Warnings texts={confirm.warnings} />
            <div className="flex justify-end gap-2">
              <Button variant="secondary" size="sm" onClick={() => dispatch('cancel')}>
                {confirm.cancel}
              </Button>
              <Button
                size="sm"
                testId="kn-report-share-confirm-submit"
                variant={confirm.submit.danger ? 'danger' : 'primary'}
                disabled={confirm.status === 'loading'}
                aria-busy={confirm.status === 'saving' ? true : undefined}
                onClick={() => dispatch('submit')}
              >
                {confirm.submit.label}
              </Button>
            </div>
          </div>
        )}
        {share.search === null ? null : <Search search={share.search} dispatch={dispatch} />}
        {share.search === null && share.people.length === 0 ? null : <People share={share} dispatch={dispatch} />}
        <p data-testid="kn-report-share-note" className="m-0 text-muted-fg text-sm">
          {share.note}
        </p>
      </div>
    </Dialog>
  );
}
