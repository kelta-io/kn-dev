/** Earlier versions of a report, for its owner (kn-dev spec p11/04 R9): what changed, in words, and the page itself. */
import { Button, Dialog, ErrorMessage, Skeleton, useLocale } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useEffect, useState } from 'react';
import { useBlocks } from '../context.tsx';
import { CoreView } from '../view-runtime/CoreView.tsx';
import { useBuilder, useBuilderT } from './context.tsx';
import type { Written } from './draft.ts';
import { type BuilderPort, isGone } from './port.ts';
import { errorsOf } from './problems.ts';
import type { Checked } from './types.ts';
import { differing } from './words.ts';

export interface VersionsProps {
  readonly port: BuilderPort;
  readonly open: boolean;
  readonly onClose: () => void;
}

export function Versions({ port, open, onClose }: VersionsProps): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const locale = useLocale();
  const { id } = store.state;
  const etag = store.session?.state.etag ?? null;
  const [chosen, setChosen] = useState<string | null>(null);
  useEffect(() => {
    if (!open) setChosen(null);
  }, [open]);
  const versions = useQuery({
    queryKey: ['report-builder', 'versions', id, etag],
    queryFn: ({ signal }) => port.versions(id ?? '', signal),
    enabled: open && id !== null,
    retry: false,
  });
  const timeZone = useBlocks().editing?.timeZone;
  const when = new Intl.DateTimeFormat(locale, { dateStyle: 'medium', timeStyle: 'short', timeZone });
  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next) onClose();
      }}
      presentation="drawer"
      size="lg"
      testId="kn-report-builder-versions-panel"
      title={t('blocks.reportBuilder.versions.title')}
      description={t('blocks.reportBuilder.versions.description')}
    >
      {versions.isPending ? <Skeleton className="h-48 w-full" /> : null}
      {versions.isError ? (
        isGone(versions.error) ? (
          <p className="m-0 text-muted-fg text-sm">{t('blocks.reportBuilder.versions.ownerOnly')}</p>
        ) : (
          <ErrorMessage
            title={t('blocks.reportBuilder.versions.failed')}
            retryLabel={t('blocks.reportBuilder.retry')}
            onRetry={() => void versions.refetch()}
          />
        )
      ) : null}
      <ol className="m-0 flex list-none flex-col gap-2 p-0">
        {versions.data?.map((version) => (
          <li key={version.id} className="rounded-md border border-border">
            <button
              type="button"
              data-testid="kn-report-builder-version"
              data-number={version.number}
              aria-expanded={chosen === version.id}
              className="flex w-full items-center justify-between gap-3 px-3 py-2 text-left text-sm hover:bg-accent"
              onClick={() => setChosen(chosen === version.id ? null : version.id)}
            >
              <span className="font-medium">{when.format(new Date(version.savedAt))}</span>
              <span className="text-muted-fg">
                {version.present
                  ? t('blocks.reportBuilder.versions.present')
                  : (version.savedByName ?? t('blocks.reportBuilder.versions.someone'))}
              </span>
            </button>
            {chosen === version.id ? <Chosen id={version.id} port={port} onUsed={onClose} /> : null}
          </li>
        ))}
      </ol>
    </Dialog>
  );
}

interface Seen {
  readonly written: Written;
  readonly checked: Checked;
}

function Chosen({
  id,
  port,
  onUsed,
}: {
  readonly id: string;
  readonly port: BuilderPort;
  readonly onUsed: () => void;
}): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const seen = useQuery({
    queryKey: ['report-builder', 'version', id],
    queryFn: async ({ signal }): Promise<Seen> => {
      const written = await port.version(id);
      return { written, checked: await store.judge(written.definition, signal) };
    },
    retry: false,
  });
  if (seen.isPending) return <Skeleton className="m-3 h-24" />;
  if (seen.isError) {
    return <p className="m-0 p-3 text-danger text-sm">{t('blocks.reportBuilder.versions.failed')}</p>;
  }
  const { written, checked } = seen.data;
  const { only, gone } = differing(store.lastChecked?.reading, checked.reading);
  const errors = errorsOf(checked.problems);
  const now = store.written;
  const titled = now !== null && now.title !== written.title;
  const lines = (kind: 'then' | 'now', list: typeof only): ReactNode =>
    list.length === 0 ? null : (
      <div data-testid={`kn-report-builder-${kind}`}>
        <h4 className="m-0 font-medium text-sm">{t(`blocks.reportBuilder.versions.${kind}`)}</h4>
        <ul className="m-0 ps-5 text-sm">
          {list.map(({ dataset, text }) => (
            <li key={`${dataset}:${text}`}>
              {checked.datasets.length > 1 ? t('blocks.reportBuilder.versions.line', { dataset, text }) : text}
            </li>
          ))}
        </ul>
      </div>
    );
  return (
    <div data-testid="kn-report-builder-version-open" className="flex flex-col gap-3 border-border border-t p-3">
      {titled ? (
        <p className="m-0 text-sm">{t('blocks.reportBuilder.versions.titled', { title: written.title })}</p>
      ) : null}
      {lines('then', only)}
      {lines('now', gone)}
      {!titled && only.length === 0 && gone.length === 0 && errors.length === 0 ? (
        <p className="m-0 text-muted-fg text-sm">{t('blocks.reportBuilder.versions.same')}</p>
      ) : null}
      {errors.length === 0 ? null : (
        <div data-testid="kn-report-builder-version-problems">
          <h4 className="m-0 font-medium text-danger text-sm">{t('blocks.reportBuilder.versions.problems')}</h4>
          <ul className="m-0 ps-5 text-sm">
            {errors.map(({ pointer, code, detail }) => (
              <li key={`${pointer}:${code}`}>{detail}</li>
            ))}
          </ul>
        </div>
      )}
      <div>
        <Button
          testId="kn-report-builder-use-version"
          onClick={() => {
            store.replace(written, t('blocks.reportBuilder.versions.used'));
            onUsed();
          }}
        >
          {t('blocks.reportBuilder.versions.use')}
        </Button>
      </div>
      {checked.page === undefined ? null : (
        <div className="max-h-[32rem] overflow-auto rounded-md border border-border p-3">
          <CoreView
            target={
              {
                reportPage: {
                  given: {
                    page: {
                      ...(checked.page as object),
                      title: written.title,
                      description: written.description,
                      actions: [],
                    },
                    definition: written.definition,
                  },
                },
              } as never
            }
            options={{ preview: true, page: true, readOnly: true }}
          />
        </div>
      )}
    </div>
  );
}
