/**
 * The conversation of a draft report (kn-dev spec p11/03 R41): the question, what is being done, how
 * the core reads the definition that came out, what was assumed, what is still open. The draft
 * report itself is the page's own body, beside it.
 */
import type { RenderModelReportPageAsk, RenderModelReportPageDraft } from '@kn/protocol';
import { Button, cn, Icon } from '@kn/ui';
import { type ReactNode, useRef } from 'react';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { AskForm } from './ReportAsk.tsx';

type Dispatch = ViewComponentProps['dispatch'];

const HEADING = 'm-0 font-semibold text-sm';

function Reading({
  reading,
  onChange,
}: {
  readonly reading: NonNullable<RenderModelReportPageDraft['reading']>;
  readonly onChange: (dataset: number, row: number) => void;
}): ReactNode {
  return (
    <section data-testid="kn-report-reading" aria-label={reading.title} className="flex flex-col gap-3">
      <h2 className={HEADING}>{reading.title}</h2>
      {reading.datasets.map((dataset, at) => (
        // biome-ignore lint/suspicious/noArrayIndexKey: a data set is its place
        <div key={at} className="flex flex-col gap-1">
          <h3 className="m-0 text-muted-fg text-xs">{dataset.title}</h3>
          <ul className="m-0 flex list-none flex-col gap-1 p-0">
            {dataset.rows.map((row, index) => (
              // biome-ignore lint/suspicious/noArrayIndexKey: a row is its place
              <li key={index} className="flex items-start justify-between gap-2 text-sm">
                <span className="min-w-0 break-words">
                  <span className="text-muted-fg">{row.label}</span> {row.text}
                </span>
                <Button
                  testId="kn-report-change"
                  variant="ghost"
                  size="sm"
                  aria-label={`${reading.change}: ${row.label} ${row.text}`}
                  onClick={() => onChange(at, index)}
                >
                  {reading.change}
                </Button>
              </li>
            ))}
          </ul>
        </div>
      ))}
    </section>
  );
}

export function DraftConversation({
  draft,
  ask,
  dispatch,
}: {
  readonly draft: RenderModelReportPageDraft;
  readonly ask: RenderModelReportPageAsk | null;
  readonly dispatch: Dispatch;
}): ReactNode {
  const input = useRef<HTMLTextAreaElement>(null);
  return (
    <section
      data-testid="kn-report-draft"
      data-status={draft.status}
      aria-label={draft.label}
      className="flex min-w-0 flex-col gap-4"
    >
      {draft.earlier.length === 0 && draft.question === null ? null : (
        <ol className="m-0 flex list-none flex-col gap-2 p-0">
          {draft.earlier.map((question, index) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: a question is its place
            <li key={index} className="whitespace-pre-line break-words text-muted-fg text-sm">
              {question}
            </li>
          ))}
          {draft.question === null ? null : (
            <li
              data-testid="kn-report-draft-question"
              className="whitespace-pre-line break-words rounded-lg bg-accent px-3 py-2 text-sm"
            >
              {draft.question}
            </li>
          )}
        </ol>
      )}
      {draft.progress === null ? null : (
        <div className="flex items-center justify-between gap-2">
          <p data-testid="kn-report-draft-progress" className="m-0 flex items-center gap-2 text-sm">
            <Icon name="loader-circle" className="motion-safe:animate-spin" />
            {draft.progress}
          </p>
          {draft.stop === null ? null : (
            <Button testId="kn-report-draft-stop" variant="secondary" size="sm" onClick={() => dispatch('stop')}>
              {draft.stop}
            </Button>
          )}
        </div>
      )}
      {draft.message === null ? null : (
        <p
          data-testid="kn-report-draft-message"
          data-tone={draft.message.tone}
          className={cn('m-0 text-sm', draft.message.tone === 'danger' && 'text-danger')}
        >
          {draft.message.text}
        </p>
      )}
      {draft.questions.map((question, at) => (
        // biome-ignore lint/suspicious/noArrayIndexKey: a question is its place
        <fieldset key={at} className="m-0 flex min-w-0 flex-col gap-2 border-0 p-0">
          <legend className="p-0 pb-2 text-sm">{question.question}</legend>
          <div className="flex flex-wrap gap-2">
            {question.answers.map((answer, index) => (
              <Button
                // biome-ignore lint/suspicious/noArrayIndexKey: an answer is its place
                key={index}
                testId="kn-report-answer"
                variant={answer.chosen ? 'primary' : 'secondary'}
                size="sm"
                aria-pressed={answer.chosen}
                onClick={() => dispatch('answer', { question: at, answer: index })}
              >
                {answer.text}
              </Button>
            ))}
          </div>
        </fieldset>
      ))}
      {draft.reading === null ? null : (
        <Reading
          reading={draft.reading}
          onChange={(dataset, row) => {
            dispatch('change', { dataset, row });
            input.current?.focus();
          }}
        />
      )}
      {draft.assumptions === null ? null : (
        <section aria-label={draft.assumptions.title} className="flex flex-col gap-1">
          <h2 className={HEADING}>{draft.assumptions.title}</h2>
          <ul className="m-0 flex flex-col gap-1 ps-5 text-sm">
            {draft.assumptions.items.map((item, index) => (
              // biome-ignore lint/suspicious/noArrayIndexKey: a sentence is its place
              <li key={index}>{item}</li>
            ))}
          </ul>
        </section>
      )}
      {draft.personal === null ? null : <p className="m-0 text-muted-fg text-sm">{draft.personal}</p>}
      {draft.suggestions === null ? null : (
        <section aria-label={draft.suggestions.title} className="flex flex-col gap-2">
          <h2 className={HEADING}>{draft.suggestions.title}</h2>
          <div className="flex flex-wrap gap-2">
            {draft.suggestions.items.map((item, index) => (
              <Button
                // biome-ignore lint/suspicious/noArrayIndexKey: a suggestion is its place
                key={index}
                testId="kn-report-suggestion"
                variant="secondary"
                size="sm"
                className="h-auto whitespace-normal py-1 text-start"
                onClick={() => dispatch('suggest', { index })}
              >
                {item}
              </Button>
            ))}
          </div>
        </section>
      )}
      {ask === null ? null : <AskForm ask={ask} dispatch={dispatch} inputRef={input} />}
    </section>
  );
}
