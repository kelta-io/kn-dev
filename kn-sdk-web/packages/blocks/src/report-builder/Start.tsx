/** "What is it about?" (kn-dev spec p11/04 R2): one search over what a report may be made of. */
import { Button, EmptyState, ErrorMessage, Field, Icon, Input, Skeleton } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useId, useState } from 'react';
import { useBuilder, useBuilderT } from './context.tsx';
import type { BuilderPort, SourceChoice } from './port.ts';
import type { Report } from './types.ts';

export interface Choice {
  readonly id: string;
  readonly collection: string;
  readonly metric?: string;
  readonly label: string;
  readonly description?: string | undefined;
  /** The collection a metric is of. */
  readonly of?: string;
}

/** More choices than this are found by searching. */
const SHOWN = 60;

export function choicesOf(sources: readonly SourceChoice[], search: string): readonly Choice[] {
  const wanted = search.trim().toLocaleLowerCase();
  const fits = (...texts: readonly (string | undefined)[]): boolean =>
    wanted === '' || texts.some((text) => text?.toLocaleLowerCase().includes(wanted) === true);
  const collections = sources
    .filter(({ label, description, name }) => fits(label, description, name))
    .map(({ name, label, description }) => ({ id: name, collection: name, label, description }));
  const metrics = sources.flatMap((source) =>
    source.metrics
      .filter(({ label, description }) => fits(label, description))
      .map(({ name, label, description }) => ({
        id: `${source.name}/${name}`,
        collection: source.name,
        metric: name,
        label,
        description,
        of: source.label,
      })),
  );
  return [...collections, ...metrics];
}

/** What a choice begins with; null when there is nothing for this person. */
async function startOf(port: BuilderPort, { collection, metric }: Choice): Promise<Report | null> {
  const card = await port.card(collection);
  const start = metric === undefined ? card.start : card.metrics.find(({ name }) => name === metric)?.start;
  return (start ?? null) as Report | null;
}

export function Start({ port }: { readonly port: BuilderPort }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const { notice } = store.state;
  return (
    <section
      data-testid="kn-report-builder-start"
      aria-label={t('blocks.reportBuilder.start.title')}
      className="mx-auto flex w-full max-w-3xl flex-col gap-4"
    >
      <h1 className="m-0 font-semibold text-xl">{t('blocks.reportBuilder.start.title')}</h1>
      {notice === null ? null : (
        <p role="alert" className="m-0 text-danger text-sm">
          {notice.text}
        </p>
      )}
      {store.keptNew() === null ? null : (
        <div className="flex items-center justify-between gap-3 rounded-md border border-border bg-muted px-3 py-2 text-sm">
          <span>{t('blocks.reportBuilder.start.kept')}</span>
          <Button size="sm" variant="secondary" testId="kn-report-builder-continue" onClick={() => store.continueNew()}>
            {t('blocks.reportBuilder.start.continue')}
          </Button>
        </div>
      )}
      <Choices port={port} onChoose={(_, start) => void store.startFrom(start)} />
    </section>
  );
}

export interface ChoicesProps {
  readonly port: BuilderPort;
  readonly onChoose: (choice: Choice, start: () => Promise<Report | null>) => void;
}

/** The search itself: a new report's question, and another data set's (R17). */
export function Choices({ port, onChoose }: ChoicesProps): ReactNode {
  const t = useBuilderT();
  const id = useId();
  const [search, setSearch] = useState('');
  const sources = useQuery({
    queryKey: ['report-builder', 'sources'],
    queryFn: ({ signal }) => port.sources(signal),
    retry: false,
  });
  const choices = choicesOf(sources.data ?? [], search);
  const groups = (['collections', 'metrics'] as const).map(
    (kind) => [kind, choices.filter(({ metric }) => (metric !== undefined) === (kind === 'metrics'))] as const,
  );
  return (
    <div className="flex flex-col gap-4">
      <Field id={id} label={t('blocks.reportBuilder.start.search')} labelHidden>
        {(aria) => (
          <Input
            {...aria}
            type="search"
            testId="kn-report-builder-search"
            placeholder={t('blocks.reportBuilder.start.search')}
            value={search}
            onChange={(event) => setSearch(event.target.value)}
          />
        )}
      </Field>
      {sources.isPending ? <Skeleton className="h-48 w-full" /> : null}
      {sources.isError ? (
        <ErrorMessage
          title={t('blocks.reportBuilder.start.failed')}
          retryLabel={t('blocks.reportBuilder.retry')}
          onRetry={() => void sources.refetch()}
        />
      ) : null}
      {sources.isSuccess && choices.length === 0 ? (
        <EmptyState
          title={t(
            sources.data.length === 0 ? 'blocks.reportBuilder.start.none' : 'blocks.reportBuilder.start.noMatch',
          )}
        />
      ) : null}
      {groups.map(([kind, found]) =>
        found.length === 0 ? null : (
          <section key={kind} className="flex flex-col gap-2">
            <h2 className="m-0 font-medium text-muted-fg text-sm">{t(`blocks.reportBuilder.start.${kind}`)}</h2>
            <ul className="m-0 grid list-none grid-cols-2 gap-2 p-0">
              {found.slice(0, SHOWN).map((choice) => (
                <li key={choice.id}>
                  <button
                    type="button"
                    data-testid="kn-report-builder-source"
                    data-source={choice.id}
                    className="flex h-full w-full items-start gap-3 rounded-md border border-border bg-surface p-3 text-left hover:bg-accent"
                    onClick={() => onChoose(choice, () => startOf(port, choice))}
                  >
                    <Icon name={choice.metric === undefined ? 'database' : 'sigma'} />
                    <span className="flex min-w-0 flex-col gap-1">
                      <span className="font-medium">{choice.label}</span>
                      {choice.of === undefined ? null : <span className="text-muted-fg text-xs">{choice.of}</span>}
                      {choice.description === undefined ? null : (
                        <span className="text-muted-fg text-sm">{choice.description}</span>
                      )}
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          </section>
        ),
      )}
    </div>
  );
}
