/**
 * "Change with AI" (kn-dev spec p11/04 R5): one question about the report as it stands. The model's own
 * questions are answered here, and what it writes comes in as one step that Undo takes back.
 */
import { ApiError } from '@kn/sdk';
import { Button, Dialog, Field, Icon, Textarea } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useEffect, useId, useRef, useState } from 'react';
import { canonical } from '../design/session.ts';
import { useBuilder, useBuilderT } from './context.tsx';
import { sendable } from './filters.ts';
import type { BuilderPort, Draft } from './port.ts';

const POLL_MS = 1_000;
const POLL_MAX_MS = 4_000;
/** What a question takes at most. */
const MOST = 2_000;

export interface Ask {
  /** Ask is on for this person. */
  readonly may: boolean;
  /** What was asked here, the latest last. */
  readonly drafts: readonly Draft[];
  /** What keeps a question from being sent or answered, in words. */
  readonly problem: string | null;
  readonly sending: boolean;
  /** The report changed while the model wrote: its answer waits to be taken. */
  readonly waiting: boolean;
  send(question: string): void;
  take(): void;
  stop(): void;
}

const isOpen = (draft: Draft | undefined): boolean => draft?.status === 'queued' || draft?.status === 'running';

/** Kept above the panel, so a question goes on while it is closed. */
export function useAsk(port: BuilderPort): Ask {
  const t = useBuilderT();
  const store = useBuilder();
  const may = useQuery({
    queryKey: ['report-builder', 'may-ask'],
    queryFn: ({ signal }) => port.mayAsk(signal),
    retry: false,
  });
  const [drafts, setDrafts] = useState<readonly Draft[]>([]);
  const [problem, setProblem] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const [waiting, setWaiting] = useState(false);
  /** The report the open question is about. */
  const about = useRef('');
  const latest = useRef({ t, store });
  latest.current = { t, store };
  const last = drafts.at(-1);
  const open = isOpen(last) ? last?.id : undefined;

  const fail = (error: unknown): void => {
    const code = error instanceof ApiError ? error.status : 0;
    const key = code === 429 ? 'limit' : code === 404 ? 'gone' : code === 403 ? 'off' : 'failed';
    setProblem(latest.current.t(`blocks.reportBuilder.ask.${key}`));
  };
  const use = (draft: Draft): void => {
    const now = latest.current.store.written;
    if (draft.definition === undefined || now === null) return;
    latest.current.store.replace(
      { ...now, title: now.title === '' ? (draft.title ?? '') : now.title, definition: draft.definition },
      latest.current.t('blocks.reportBuilder.ask.done'),
    );
    setWaiting(false);
  };
  const useIt = useRef(use);
  useIt.current = use;
  const failed = useRef(fail);
  failed.current = fail;

  useEffect(() => {
    if (open === undefined) return;
    const control = new AbortController();
    let wait = POLL_MS;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async (): Promise<void> => {
      try {
        const draft = await port.draft(open, control.signal);
        if (control.signal.aborted) return;
        setDrafts((all) => all.map((one) => (one.id === draft.id ? draft : one)));
        if (isOpen(draft)) {
          wait = Math.min(POLL_MAX_MS, wait * 1.5);
          timer = setTimeout(() => void poll(), wait);
        } else if (draft.status === 'completed') {
          const { report } = latest.current.store;
          if (report !== null && canonical(sendable(report)) === about.current) useIt.current(draft);
          else setWaiting(true);
        }
      } catch (error) {
        if (!control.signal.aborted) {
          failed.current(error);
          setDrafts((all) => all.map((one) => (one.id === open ? { ...one, status: 'failed' } : one)));
        }
      }
    };
    timer = setTimeout(() => void poll(), wait);
    return () => {
      clearTimeout(timer);
      control.abort();
    };
  }, [open, port]);

  return {
    may: may.data === true,
    drafts,
    problem,
    sending,
    waiting,
    send: (question) => {
      const { report } = store;
      if (report === null || sending) return;
      const definition = sendable(report);
      const previous = last?.status === 'needsAnswer' ? last.id : undefined;
      if (previous === undefined) about.current = canonical(definition);
      setSending(true);
      setProblem(null);
      setWaiting(false);
      port
        .ask(question, previous === undefined ? { definition } : { previous })
        .then((draft) => setDrafts((all) => [...all, draft]), fail)
        .finally(() => setSending(false));
    },
    take: () => {
      if (last !== undefined) use(last);
    },
    stop: () => {
      if (open === undefined) return;
      setDrafts((all) => all.map((one) => (one.id === open ? { ...one, status: 'cancelled' } : one)));
      // It has stopped here whatever the server answers.
      port.stop(open).catch(() => undefined);
    },
  };
}

export interface AskPanelProps {
  readonly ask: Ask;
  readonly open: boolean;
  readonly onClose: () => void;
}

export function AskPanel({ ask, open, onClose }: AskPanelProps): ReactNode {
  const t = useBuilderT();
  const id = useId();
  const [question, setQuestion] = useState('');
  const [answers, setAnswers] = useState<readonly string[]>([]);
  const last = ask.drafts.at(-1);
  const busy = ask.sending || isOpen(last);
  const asked = last?.status === 'needsAnswer' ? (last.questions ?? []) : [];
  // The chosen answers go as one question, each beside what it answers, as the draft's own page sends them.
  const chosen = asked.flatMap(({ question: what }, index) =>
    answers[index] === undefined ? [] : [`${what} ${answers[index]}`],
  );
  const text = [...chosen, question.trim()].filter((line) => line !== '').join('\n');
  const send = (): void => {
    if (busy || text === '') return;
    ask.send(text);
    setQuestion('');
    setAnswers([]);
  };
  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next) onClose();
      }}
      presentation="drawer"
      testId="kn-report-builder-ask-panel"
      title={t('blocks.reportBuilder.ask.open')}
      description={t('blocks.reportBuilder.ask.description')}
    >
      <div className="flex flex-col gap-4">
        <ol aria-live="polite" className="m-0 flex list-none flex-col gap-3 p-0">
          {ask.drafts.map((draft) => (
            <li
              key={draft.id}
              data-testid="kn-report-builder-asked"
              data-status={draft.status}
              className="flex flex-col gap-1"
            >
              <p className="m-0 whitespace-pre-line break-words rounded-lg bg-accent px-3 py-2 text-sm">
                {draft.question}
              </p>
              <p className="m-0 text-muted-fg text-sm">
                {draft.status === 'failed'
                  ? t(`blocks.report.draft.reason.${draft.reason ?? 'unavailable'}`)
                  : draft.status === 'completed' && !(draft === last && ask.waiting)
                    ? t('blocks.reportBuilder.ask.done')
                    : t(`blocks.reportBuilder.ask.status.${draft.status}`)}
              </p>
            </li>
          ))}
        </ol>
        {isOpen(last) ? (
          <Button
            size="sm"
            variant="secondary"
            className="self-start"
            testId="kn-report-builder-ask-stop"
            onClick={ask.stop}
          >
            {t('blocks.report.draft.stop')}
          </Button>
        ) : null}
        {ask.waiting ? (
          <div className="flex flex-col items-start gap-2 rounded-md border border-border p-3 text-sm">
            <span>{t('blocks.reportBuilder.ask.changed')}</span>
            <Button size="sm" testId="kn-report-builder-ask-take" onClick={ask.take}>
              {t('blocks.reportBuilder.ask.take')}
            </Button>
          </div>
        ) : null}
        {asked.map(({ question: what, answers: offered }, at) => (
          <fieldset key={what} className="m-0 flex flex-col gap-2 border-0 p-0">
            <legend className="p-0 pb-2 text-sm">{what}</legend>
            <div className="flex flex-wrap gap-2">
              {offered.map((answer) => (
                <Button
                  key={answer}
                  size="sm"
                  testId="kn-report-builder-answer"
                  variant={answers[at] === answer ? 'primary' : 'secondary'}
                  aria-pressed={answers[at] === answer}
                  onClick={() =>
                    setAnswers(asked.map((_, index) => (index === at ? answer : answers[index])) as string[])
                  }
                >
                  {answer}
                </Button>
              ))}
            </div>
          </fieldset>
        ))}
        <form
          className="flex flex-col gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            send();
          }}
        >
          <Field
            id={id}
            label={t(asked.length > 0 ? 'blocks.reportBuilder.ask.answer' : 'blocks.reportBuilder.ask.label')}
            description={t('blocks.report.ask.sentReport')}
            {...(ask.problem === null ? {} : { error: ask.problem })}
          >
            {(aria) => (
              <Textarea
                {...aria}
                rows={3}
                testId="kn-report-builder-question"
                maxLength={MOST - chosen.join('\n').length}
                value={question}
                onChange={(event) => setQuestion(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
                    event.preventDefault();
                    send();
                  }
                }}
              />
            )}
          </Field>
          <Button type="submit" className="self-end" testId="kn-report-builder-ask-send" disabled={busy || text === ''}>
            <Icon name="sparkles" />
            {t('blocks.report.ask.draftSubmit')}
          </Button>
        </form>
      </div>
    </Dialog>
  );
}
