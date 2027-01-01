/**
 * `kn.report-builder` (kn-dev spec p11/04): makes a report, or changes one. The data on one screen,
 * the page on the other, both of one definition the server's checker judges. What is written lives in
 * `BuilderStore`; these parts draw it.
 */
import { useApi } from '@kn/sdk/react';
import { Button, Dialog, EmptyState, ErrorMessage, Field, Input, LiveRegion, Skeleton, Textarea } from '@kn/ui';
import { type ReactNode, useEffect, useId, useRef, useState } from 'react';
import { RouteLink, useBlocks } from '../context.tsx';
import { RecordConflictDialog } from '../RecordConflictDialog.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { REPORT_BUILDER_WIDTH, useViewportAtLeast } from '../web/viewport.ts';
import { AskPanel, useAsk } from './AskPanel.tsx';
import { BuilderProvider, useBuilder, useBuilderT, useStore } from './context.tsx';
import { DataScreen } from './DataScreen.tsx';
import { Header } from './Header.tsx';
import { HANDED_QUERY, takeHanded } from './handover.ts';
import { LayoutScreen } from './LayoutScreen.tsx';
import { PdfScreen } from './PdfScreen.tsx';
import { type BuilderPort, builderPort } from './port.ts';
import { Start } from './Start.tsx';
import { BuilderStore } from './store.ts';
import type { Report } from './types.ts';
import { Versions } from './Versions.tsx';

const TIMERS = {
  now: () => Date.now(),
  set: (run: () => void, ms: number) => setTimeout(run, ms),
  clear: (handle: unknown) => clearTimeout(handle as ReturnType<typeof setTimeout>),
};

/**
 * A first save gives the report an address, which is another page: the store goes along, so the undo
 * steps and the open screen stay.
 */
let handed: { readonly id: string; readonly store: BuilderStore } | null = null;

interface Opened {
  readonly store: BuilderStore;
  readonly port: BuilderPort;
}

function useOpened(report: string | undefined, given: BuilderPort | undefined): Opened | null {
  const api = useApi();
  const t = useBuilderT();
  const { navigation, editing, userId, settings } = useBlocks();
  const [opened, setOpened] = useState<Opened | null>(null);
  const host = { t, navigation };
  const latest = useRef(host);
  latest.current = host;
  const drafts = editing?.drafts ?? null;
  const zone = editing?.timeZone;
  const depth = settings['reports.max-path-depth'];
  // The store holds what the person wrote: only another report makes another one.
  const first = useRef({ drafts, userId, depth });
  const handedOver = useRef<Report | null | undefined>(undefined);
  useEffect(() => {
    const port = given ?? builderPort(api, zone);
    const taken = handed !== null && handed.id === report ? handed.store : null;
    handed = null;
    const store =
      taken ??
      new BuilderStore({
        port,
        timers: TIMERS,
        storage: first.current.drafts,
        user: first.current.userId ?? '',
        depth: first.current.depth,
        text: (key, params) => latest.current.t(key, params),
        onSaved: (id) => {
          handed = { id, store };
          latest.current.navigation.navigate('core.app.report-edit', { id }, { replace: true });
        },
      });
    setOpened({ store, port });
    if (taken === null) {
      const query = (name: string): string | null => latest.current.navigation.query?.(name) ?? null;
      // Read once, and kept for an effect that runs again: the tab no longer has it.
      if (handedOver.current === undefined && report === undefined && query('from') === HANDED_QUERY.from) {
        handedOver.current = takeHanded(first.current.drafts, first.current.userId ?? '');
      }
      void begin(store, port, report, query, report === undefined ? (handedOver.current ?? null) : null);
    }
    return () => {
      if (handed?.store !== store) store.close();
    };
  }, [api, given, report, zone]);
  return opened;
}

/** What the address asks for: a report, a draft of the model's, or something to begin with (R1, R2, R5). */
async function begin(
  store: BuilderStore,
  port: BuilderPort,
  report: string | undefined,
  query: (name: string) => string | null,
  begun: Report | null,
): Promise<void> {
  const [draft, collection, metric] = [query('draft'), query('collection'), query('metric')];
  if (report !== undefined) await store.open(report);
  if (begun !== null) store.begin({ title: '', description: null, definition: begun });
  else if (draft !== null) await store.takeDraft(draft);
  else if (report === undefined && (collection !== null || metric !== null)) {
    await store.startFrom(async (signal) => {
      const named =
        collection ?? (await port.sources(signal)).find((one) => one.metrics.some(({ name }) => name === metric))?.name;
      if (named === undefined) return null;
      const card = await port.card(named);
      const start = metric === null ? card.start : card.metrics.find(({ name }) => name === metric)?.start;
      return (start ?? null) as Report | null;
    });
  }
}

export interface ReportBuilderProps {
  /** The report to change; none makes a new one. */
  readonly report?: string | undefined;
  /** What answers the builder's questions; the workspace's API when absent. */
  readonly port?: BuilderPort | undefined;
}

export function ReportBuilder({ report, port }: ReportBuilderProps): ReactNode {
  const opened = useOpened(report, port);
  const wide = useViewportAtLeast(REPORT_BUILDER_WIDTH);
  const t = useBuilderT();
  if (!wide) {
    return (
      <EmptyState
        testId="kn-report-builder-narrow"
        title={t('blocks.reportBuilder.narrow')}
        description={t('blocks.reportBuilder.narrowHint')}
        action={<Back report={report} />}
      />
    );
  }
  if (opened === null) return <Skeleton className="h-96 w-full" />;
  return (
    <BuilderProvider value={opened.store}>
      <Body port={opened.port} report={report} />
    </BuilderProvider>
  );
}

function Back({ report }: { readonly report: string | undefined }): ReactNode {
  const t = useBuilderT();
  return (
    <Button asChild variant="secondary">
      {report === undefined ? (
        <RouteLink route="core.app.reports">{t('blocks.reportBuilder.toLibrary')}</RouteLink>
      ) : (
        <RouteLink route="core.app.report" params={{ id: report }}>
          {t('blocks.reportBuilder.toReport')}
        </RouteLink>
      )}
    </Button>
  );
}

function Body({ port, report }: { readonly port: BuilderPort; readonly report: string | undefined }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const { phase } = store.state;
  if (phase === 'start') return <Start port={port} />;
  if (phase === 'loading') return <Skeleton className="h-96 w-full" />;
  if (phase === 'ready') return <Editor port={port} />;
  if (phase === 'failed') {
    return (
      <ErrorMessage
        testId="kn-report-builder-failed"
        title={t('blocks.reportBuilder.phase.failed')}
        retryLabel={t('blocks.reportBuilder.retry')}
        {...(report === undefined ? {} : { onRetry: () => void store.open(report) })}
      />
    );
  }
  return (
    <EmptyState
      testId={`kn-report-builder-${phase}`}
      title={t(`blocks.reportBuilder.phase.${phase}`)}
      action={<Back report={phase === 'missing' ? undefined : report} />}
    />
  );
}

/** Text fields undo what is typed in them themselves. */
const isTyping = (target: EventTarget | null): boolean =>
  target instanceof HTMLElement && target.closest('input,textarea,select,[contenteditable="true"]') !== null;

function useKeys(): void {
  const store = useStore();
  useEffect(() => {
    const press = (event: KeyboardEvent): void => {
      if (!(event.metaKey || event.ctrlKey) || event.altKey) return;
      const key = event.key.toLowerCase();
      if (key === 's') {
        event.preventDefault();
        void store.save();
      } else if ((key === 'z' || key === 'y') && !isTyping(event.target)) {
        event.preventDefault();
        if (key === 'y' || event.shiftKey) store.redo();
        else store.undo();
      }
    };
    document.addEventListener('keydown', press);
    return () => document.removeEventListener('keydown', press);
  }, [store]);
}

function Editor({ port }: { readonly port: BuilderPort }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const Leaving = useBlocks().editing?.Leaving;
  const ask = useAsk(port);
  const [side, setSide] = useState<'versions' | 'ask' | null>(null);
  useKeys();
  const { said, notice, screen } = store.state;
  return (
    <section
      data-testid="kn-report-builder"
      data-screen={screen}
      aria-label={t('blocks.reportBuilder.label')}
      className="flex min-w-0 flex-col gap-3"
    >
      <Header
        mayAsk={ask.may}
        onAsk={() => setSide('ask')}
        onVersions={() => setSide('versions')}
        data={<DataScreen port={port} />}
        layout={<LayoutScreen />}
        pdf={<PdfScreen />}
        notice={
          notice === null ? null : (
            <div
              data-testid="kn-report-builder-notice"
              data-tone={notice.tone}
              className={`flex items-center justify-between gap-3 rounded-md border px-3 py-2 text-sm ${
                notice.tone === 'danger' ? 'border-danger text-danger' : 'border-border bg-muted'
              }`}
            >
              <span>{notice.text}</span>
              <Button size="sm" variant="ghost" onClick={() => store.dismiss()}>
                {t('blocks.reportBuilder.dismiss')}
              </Button>
            </div>
          )
        }
      />
      <LiveRegion key={said.n} message={said.text} testId="kn-report-builder-said" />
      {Leaving === undefined ? null : <Leaving when={() => store.atRisk} />}
      <Resume />
      <Naming />
      <Conflict />
      <Versions port={port} open={side === 'versions'} onClose={() => setSide(null)} />
      <AskPanel ask={ask} open={side === 'ask'} onClose={() => setSide(null)} />
    </section>
  );
}

/** A draft this tab kept from before is offered, never taken (R4). */
function Resume(): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const { offered } = store.state;
  return (
    <Dialog
      open={offered !== null}
      onOpenChange={(open) => {
        if (!open) store.resume(false);
      }}
      testId="kn-report-builder-resume"
      title={t('blocks.reportBuilder.resume.title')}
      description={t('blocks.reportBuilder.resume.description')}
      footer={
        <>
          <Button variant="secondary" onClick={() => store.resume(false)}>
            {t('blocks.reportBuilder.resume.leave')}
          </Button>
          <Button onClick={() => store.resume(true)}>{t('blocks.reportBuilder.resume.take')}</Button>
        </>
      }
    />
  );
}

/** What a report is called: asked at the first save, and of a copy. */
function TitleDialog({
  open,
  heading,
  note,
  start,
  onClose,
}: {
  readonly open: boolean;
  readonly heading: string;
  readonly note: string;
  readonly start: string;
  readonly onClose: () => void;
}): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const id = useId();
  const [title, setTitle] = useState(start);
  const [description, setDescription] = useState(store.written?.description ?? '');
  const { saving } = store.state;
  const save = (): void => {
    if (title.trim() !== '') void store.create(title.trim(), description.trim() === '' ? null : description.trim());
  };
  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next) onClose();
      }}
      testId="kn-report-builder-naming"
      title={heading}
      description={note}
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>
            {t('blocks.reportBuilder.cancel')}
          </Button>
          <Button
            testId="kn-report-builder-naming-save"
            onClick={save}
            disabled={title.trim() === '' || saving}
            aria-busy={saving || undefined}
          >
            {t('blocks.reportBuilder.save')}
          </Button>
        </>
      }
    >
      <form
        className="flex flex-col gap-3"
        onSubmit={(event) => {
          event.preventDefault();
          save();
        }}
      >
        <Field id={`${id}-title`} label={t('blocks.reportBuilder.title')} required>
          {(aria) => (
            <Input
              {...aria}
              testId="kn-report-builder-naming-title"
              value={title}
              maxLength={200}
              onChange={(event) => setTitle(event.target.value)}
            />
          )}
        </Field>
        <Field id={`${id}-description`} label={t('blocks.reportBuilder.description')}>
          {(aria) => (
            <Textarea {...aria} rows={2} value={description} onChange={(event) => setDescription(event.target.value)} />
          )}
        </Field>
      </form>
    </Dialog>
  );
}

function Naming(): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const { naming } = store.state;
  return naming ? (
    <TitleDialog
      open
      heading={t('blocks.reportBuilder.naming.title')}
      note={t('blocks.reportBuilder.naming.description')}
      start={store.written?.title ?? ''}
      onClose={() => store.cancelNaming()}
    />
  ) : null;
}

/** Somebody else saved meanwhile (R3): take theirs, or keep mine as a copy. */
function Conflict(): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const [copying, setCopying] = useState(false);
  const { conflict } = store.state;
  if (conflict === null) return null;
  if (copying) {
    return (
      <TitleDialog
        open
        heading={t('blocks.reportBuilder.copy.title')}
        note={t('blocks.reportBuilder.naming.description')}
        start={t('blocks.reportBuilder.copy.name', { title: store.written?.title ?? '' })}
        onClose={() => setCopying(false)}
      />
    );
  }
  return (
    <RecordConflictDialog
      open
      onReload={() => store.takeTheirs()}
      onKeepEditing={() => setCopying(true)}
      copy={{
        title: t('blocks.reportBuilder.conflict.title'),
        description: t('blocks.reportBuilder.conflict.description'),
        keepEditing: t('blocks.reportBuilder.conflict.mine'),
        reload: t('blocks.reportBuilder.conflict.theirs'),
      }}
    />
  );
}

/** The library's block: `report` names the report it changes. */
export const ReportBuilderNode = ({ props }: ViewComponentProps): ReactNode => (
  <ReportBuilder report={typeof props.report === 'string' && props.report !== '' ? props.report : undefined} />
);
