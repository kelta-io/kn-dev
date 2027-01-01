/** The builder's head: what is edited, how it stands, and Save (kn-dev spec p11/04 R3–R5). */
import { Button, Icon, Input, TabList, TabsPanel, useLocale } from '@kn/ui';
import type { ReactNode } from 'react';
import { RouteLink, useBlocks } from '../context.tsx';
import { useBuilder, useBuilderT } from './context.tsx';
import { errorsOf } from './problems.ts';
import type { Screen } from './store.ts';

export interface HeaderProps {
  readonly mayAsk: boolean;
  readonly onAsk: () => void;
  readonly onVersions: () => void;
  readonly data: ReactNode;
  readonly layout: ReactNode;
  readonly pdf: ReactNode;
  readonly notice: ReactNode;
}

export function Header({ mayAsk, onAsk, onVersions, data, layout, pdf, notice }: HeaderProps): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const { id, saving, shared, screen } = store.state;
  const errors = errorsOf(store.checked?.problems ?? []).length;
  return (
    <>
      <div className="flex flex-wrap items-center gap-2">
        <Button asChild variant="ghost" size="icon">
          {id === null ? (
            <RouteLink route="core.app.reports" aria-label={t('blocks.reportBuilder.toLibrary')}>
              <Icon name="arrow-left" />
            </RouteLink>
          ) : (
            <RouteLink route="core.app.report" params={{ id }} aria-label={t('blocks.reportBuilder.toReport')}>
              <Icon name="arrow-left" />
            </RouteLink>
          )}
        </Button>
        <h1 className="sr-only">{store.written?.title || t('blocks.reportBuilder.untitled')}</h1>
        <Input
          testId="kn-report-builder-title"
          aria-label={t('blocks.reportBuilder.title')}
          className="w-80 border-transparent bg-transparent font-semibold text-base hover:border-input-border"
          placeholder={t('blocks.reportBuilder.untitled')}
          maxLength={200}
          value={store.written?.title ?? ''}
          onChange={(event) => store.rename(event.target.value)}
        />
        <Status />
        <div className="ml-auto flex flex-wrap items-center gap-2">
          <Button
            variant="ghost"
            size="icon"
            testId="kn-report-builder-undo"
            aria-label={t('blocks.reportBuilder.undo')}
            disabled={!store.canUndo}
            onClick={() => store.undo()}
          >
            <Icon name="undo" />
          </Button>
          <Button
            variant="ghost"
            size="icon"
            testId="kn-report-builder-redo"
            aria-label={t('blocks.reportBuilder.redo')}
            disabled={!store.canRedo}
            onClick={() => store.redo()}
          >
            <Icon name="redo" />
          </Button>
          {id === null ? null : (
            <Button variant="secondary" testId="kn-report-builder-versions" onClick={onVersions}>
              <Icon name="history" />
              {t('blocks.reportBuilder.versions.open')}
            </Button>
          )}
          {mayAsk ? (
            <Button variant="secondary" testId="kn-report-builder-ask" onClick={onAsk}>
              <Icon name="sparkles" />
              {t('blocks.reportBuilder.ask.open')}
            </Button>
          ) : null}
          <Button
            testId="kn-report-builder-save"
            disabled={saving || !store.dirty}
            aria-busy={saving || undefined}
            onClick={() => void store.save()}
            {...(shared ? { 'aria-describedby': 'kn-report-builder-shared' } : {})}
          >
            {errors > 0
              ? t('blocks.reportBuilder.toFix', { count: errors })
              : t(saving ? 'blocks.reportBuilder.saving' : 'blocks.reportBuilder.save')}
          </Button>
        </div>
      </div>
      {shared ? (
        <p id="kn-report-builder-shared" className="m-0 text-right text-muted-fg text-xs">
          {t('blocks.reportBuilder.sharedNote')}
        </p>
      ) : null}
      <TabList
        label={t('blocks.reportBuilder.screens')}
        value={screen}
        onValueChange={(next) => store.go(next as Screen)}
        tabs={(['data', 'layout', 'pdf'] as const).map((value) => ({
          value,
          label: t(`blocks.reportBuilder.screen.${value}`),
          testId: `kn-report-builder-${value}`,
        }))}
      >
        {notice === null ? null : <div className="mt-3">{notice}</div>}
        <TabsPanel value="data">{screen === 'data' ? data : null}</TabsPanel>
        <TabsPanel value="layout">{screen === 'layout' ? layout : null}</TabsPanel>
        <TabsPanel value="pdf">{screen === 'pdf' ? pdf : null}</TabsPanel>
      </TabList>
    </>
  );
}

/** "Not saved yet", "Unsaved changes" or "Saved 14:02", in the person's own time zone. */
function Status(): ReactNode {
  const t = useBuilderT();
  const locale = useLocale();
  const store = useBuilder();
  const { id, savedAt } = store.state;
  const timeZone = useBlocks().editing?.timeZone;
  const text =
    id === null
      ? t('blocks.reportBuilder.status.new')
      : store.dirty
        ? t('blocks.reportBuilder.status.dirty')
        : savedAt === null
          ? t('blocks.reportBuilder.status.saved')
          : t('blocks.reportBuilder.status.savedAt', {
              time: new Intl.DateTimeFormat(locale, { hour: '2-digit', minute: '2-digit', timeZone }).format(savedAt),
            });
  return (
    <span data-testid="kn-report-builder-status" className="text-muted-fg text-sm">
      {text}
    </span>
  );
}
