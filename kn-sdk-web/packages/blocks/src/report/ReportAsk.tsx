/**
 * The question that becomes a draft report (kn-dev spec p11/03 R40–R43): the library's block
 * `kn.report-ask`, and the same input on a report's page and a draft's. The core keeps the text,
 * sends it and says what the model sees; this draws the model and sends the events back.
 */
import type { RenderModelReportAsk, RenderModelReportPageAsk } from '@kn/protocol';
import { Button, Field, Icon, Textarea } from '@kn/ui';
import { type ReactNode, type Ref, useId } from 'react';
import { RouteLink } from '../context.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

type Dispatch = ViewComponentProps['dispatch'];

export function AskForm({
  ask,
  dispatch,
  inputRef,
}: {
  readonly ask: RenderModelReportPageAsk;
  readonly dispatch: Dispatch;
  /** The conversation puts the reader into the input after `Change`. */
  readonly inputRef?: Ref<HTMLTextAreaElement> | undefined;
}): ReactNode {
  const id = useId();
  const ready = ask.status === 'ready';
  const send = (): void => {
    if (ready) dispatch('ask');
  };
  return (
    <form
      data-testid="kn-report-ask"
      data-status={ask.status}
      aria-label={ask.label}
      className="flex flex-col gap-2 rounded-lg border border-border bg-surface p-3"
      onSubmit={(event) => {
        event.preventDefault();
        send();
      }}
    >
      <Field
        id={id}
        label={ask.label}
        description={ask.note.join(' ')}
        {...(ask.error === null ? {} : { error: ask.error })}
      >
        {(aria) => (
          <Textarea
            {...aria}
            {...(inputRef === undefined ? {} : { ref: inputRef })}
            testId="kn-report-ask-input"
            rows={2}
            className="min-h-16"
            value={ask.value}
            maxLength={ask.maxLength}
            onChange={(event) => dispatch('question', { value: event.target.value })}
            onKeyDown={(event) => {
              // Enter also ends an input method's word: that one is not the reader's "send".
              if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
                event.preventDefault();
                send();
              }
            }}
          />
        )}
      </Field>
      <div className="flex justify-end">
        <Button
          type="submit"
          testId="kn-report-ask-submit"
          disabled={ask.status === 'waiting'}
          aria-busy={ask.status === 'sending' ? true : undefined}
        >
          {ask.submit}
        </Button>
      </div>
    </form>
  );
}

/** `kn.report-ask`, above the library's list: the question, and the builder's own start (kn-dev spec p11/04 R1). */
export function ReportAskNode({ model, dispatch }: ViewComponentProps<RenderModelReportAsk>): ReactNode {
  if (model === undefined || model === null) return null;
  const { ask, setup, create } = model;
  if (ask === null && setup === null && create === null) return null;
  return (
    <div data-testid="kn-report-ask-block" className="flex flex-col gap-3">
      {create === null ? null : (
        <div className="flex justify-end">
          <Button asChild testId="kn-report-create" variant={ask === null ? 'primary' : 'secondary'}>
            <RouteLink route={create.link.route} params={create.link.params} query={create.link.query}>
              <Icon name="plus" />
              {create.label}
            </RouteLink>
          </Button>
        </div>
      )}
      {ask === null ? null : <AskForm ask={ask} dispatch={dispatch} />}
      {setup === null ? null : (
        <p data-testid="kn-report-ask-setup" className="m-0 text-muted-fg text-sm">
          {setup}
        </p>
      )}
    </div>
  );
}
