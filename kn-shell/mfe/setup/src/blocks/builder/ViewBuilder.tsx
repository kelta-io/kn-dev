// `kn.view-builder` (spec p2/35): the root block. It owns the store and the toolbar, keeps the
// unsaved guard, and lays out the blocks in its slot, which the seeded view places and an admin may
// rearrange. The view being edited is an ordinary `ui-views` row, this block's own view included
// (R24): no view is special here.
import { RecordConflictDialog } from '@kn/blocks';
import { CoreRuntimeContext, type ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import { AlertDialog, Button, ErrorMessage, LiveRegion, Skeleton, toast, useT } from '@kn/ui';
import { type ReactNode, useContext, useEffect, useState } from 'react';
import { useBlocker } from 'react-router';
import { BuilderContext, useBuilder, useBuilderStore, useLiveDesign } from './context.tsx';
import { HistoryPanel } from './History.tsx';
import { PageDrawer } from './PageDrawer.tsx';
import { corePage, startingDefinition } from './RecordPageStart.tsx';
import { FORM_PAGE } from './recordPage.ts';
import { BuilderStore } from './store.ts';
import { UpgradeDialog } from './Upgrade.tsx';

const isEditable = (target: EventTarget | null): boolean =>
  target instanceof HTMLElement &&
  (target.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(target.tagName));

/** Cmd/Ctrl+Z, Shift+Z and S (R11, R12). Undo stays out of inputs, which have their own. */
function useShortcuts(store: BuilderStore): void {
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (!(event.metaKey || event.ctrlKey)) {
        return;
      }
      const key = event.key.toLowerCase();
      if (key === 's') {
        event.preventDefault();
        void store.save();
      } else if (key === 'z' && !isEditable(event.target)) {
        event.preventDefault();
        if (event.shiftKey) {
          store.redo();
        } else {
          store.undo();
        }
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [store]);
}

/** The title's `*`, the unload prompt and the in-app prompt (R13). */
function UnsavedGuard(): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const dirty = useBuilder((state) => store.dirty(state));
  const blocker = useBlocker(dirty);
  useEffect(() => {
    if (!dirty) {
      return;
    }
    const base = document.title;
    document.title = `* ${base}`;
    const onUnload = (event: BeforeUnloadEvent) => event.preventDefault();
    window.addEventListener('beforeunload', onUnload);
    return () => {
      document.title = base;
      window.removeEventListener('beforeunload', onUnload);
    };
  }, [dirty]);
  return (
    <AlertDialog
      open={blocker.state === 'blocked'}
      onOpenChange={(open) => {
        if (!open) {
          blocker.reset?.();
        }
      }}
      title={t('core.builder.unsavedTitle')}
      description={t('core.builder.unsavedDescription')}
      confirmLabel={t('core.builder.leave')}
      cancelLabel={t('core.builder.stay')}
      tone="danger"
      onConfirm={() => blocker.proceed?.()}
    />
  );
}

function Toolbar({ open, addRoute }: { readonly open: string | null; readonly addRoute: string | null }): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const navigation = useNavigation();
  const row = useBuilder((state) => state.row);
  const dirty = useBuilder((state) => store.dirty(state));
  const saving = useBuilder((state) => state.saving);
  const publishable = useBuilder((state) => store.publishable(state));
  const justPublished = useBuilder((state) => state.published);
  const previewing = useBuilder((state) => state.previewing);
  const liveDesign = useLiveDesign();
  const canUndo = useBuilder((state) => state.history.past.length > 0);
  const canRedo = useBuilder((state) => state.history.future.length > 0);
  const live = row?.published === true;
  return (
    <div className="flex flex-wrap items-center gap-2">
      <h1 className="flex-1 text-base font-semibold">{row?.displayName}</h1>
      <Button variant="secondary" size="sm" disabled={!canUndo} onClick={() => store.undo()}>
        {t('core.builder.undo')}
      </Button>
      <Button variant="secondary" size="sm" disabled={!canRedo} onClick={() => store.redo()}>
        {t('core.builder.redo')}
      </Button>
      <StartFromDetail />
      <Button variant="secondary" size="sm" onClick={() => store.setPanel('page')}>
        {t('core.builder.pageSettings')}
      </Button>
      <Button variant="secondary" size="sm" data-testid="builder-history" onClick={() => store.setPanel('history')}>
        {t('core.builder.history')}
      </Button>
      {liveDesign && (
        <Button variant="secondary" size="sm" aria-pressed={!previewing} onClick={() => store.setPreviewing(false)}>
          {t('core.flows.tab.design')}
        </Button>
      )}
      <Button
        variant="secondary"
        size="sm"
        data-testid="builder-preview"
        aria-pressed={previewing}
        onClick={() => store.setPreviewing(liveDesign || !previewing)}
      >
        {t('core.builder.preview')}
      </Button>
      <Button
        variant="secondary"
        size="sm"
        data-testid="builder-save"
        disabled={!dirty || saving}
        onClick={() => void store.save()}
      >
        {t('core.builder.save')}
      </Button>
      <Button
        size="sm"
        data-testid="builder-publish"
        disabled={saving || (!live && !publishable)}
        onClick={() => void store.save(!live)}
      >
        {t(live ? 'core.builder.unpublish' : 'core.builder.publish')}
      </Button>
      {justPublished && row !== null ? (
        <>
          {open !== null && navigation.has(open) ? (
            <a className="text-sm underline" href={navigation.href(open, { view: row.name })}>
              {t('core.builder.open')}
            </a>
          ) : null}
          {addRoute !== null && navigation.has(addRoute) ? (
            <a className="text-sm underline" href={navigation.href(addRoute)}>
              {t('core.builder.addRoute')}
            </a>
          ) : null}
        </>
      ) : null}
      <AssignOffer />
    </div>
  );
}

/** The copy of each record view kind's offer. */
const ASSIGN_COPY = {
  'detail.page': {
    offer: 'core.builder.assignOffer',
    done: 'core.builder.assigned',
    failed: 'core.builder.assignFailed',
  },
  'form.page': {
    offer: 'core.builder.assignFormOffer',
    done: 'core.builder.assignedForm',
    failed: 'core.builder.assignFormFailed',
  },
} as const;

/**
 * A record page's or form's assignment, offered after publish (R16): Assign makes it the
 * collection's page or form for every profile. A refusal says the view is published but not
 * assigned, and Assign stays.
 */
function AssignOffer(): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const assigning = useBuilder((state) => state.assigning);
  const collection = useBuilder((state) => state.recordCollection);
  const kind = useBuilder((state) => state.recordKind);
  const label = useBuilder((state) => state.schema?.displayName ?? state.recordCollection);
  if (collection === null || kind === null || assigning === 'none' || assigning === 'assigned') {
    return null;
  }
  const copy = ASSIGN_COPY[kind.slot];
  const values = { collection: label ?? collection };
  const assign = async () => {
    const done = await store.assign();
    toast(t(done ? copy.done : copy.failed, values), done ? 'success' : 'danger');
  };
  return (
    <div className="flex basis-full items-center gap-2 text-sm" data-testid="builder-assign">
      <span className={assigning === 'failed' ? 'text-danger' : undefined}>
        {t(assigning === 'failed' ? copy.failed : copy.offer, values)}
      </span>
      <Button size="sm" disabled={assigning === 'assigning'} onClick={() => void assign()}>
        {t('core.builder.assign')}
      </Button>
    </div>
  );
}

/**
 * "Start from the detail page" on a record form (spec p2/34 Q1, p2/35 R16): the draft becomes the
 * form derived from the collection's detail page, as one edit that undo reverts.
 */
function StartFromDetail(): ReactNode {
  const t = useT();
  const api = useApi();
  const store = useBuilderStore();
  const kind = useBuilder((state) => state.recordKind);
  const ready = useBuilder((state) => state.schema !== null);
  // The generated detail page is the workspace's core's (kn-dev spec ops/ui-ledger R23).
  const runtime = useContext(CoreRuntimeContext);
  const [busy, setBusy] = useState(false);
  if (kind?.slot !== FORM_PAGE) {
    return null;
  }
  const start = async () => {
    if (runtime === null) {
      return;
    }
    setBusy(true);
    const done = await store.startFromDetail(
      (schema) => startingDefinition(api, schema, FORM_PAGE, corePage(runtime)),
      t('core.builder.startedFromDetail'),
    );
    setBusy(false);
    if (!done) {
      toast(t('core.builder.startFromDetailFailed'), 'danger');
    }
  };
  return (
    <Button variant="secondary" size="sm" disabled={!ready || busy || runtime === null} onClick={() => void start()}>
      {t('core.builder.startFromDetail')}
    </Button>
  );
}

function Refusals(): null {
  const t = useT();
  const store = useBuilderStore();
  const refusal = useBuilder((state) => state.refusal);
  useEffect(() => {
    if (refusal !== null) {
      toast(t(refusal), 'danger');
      store.clearRefusal();
    }
  }, [refusal, store, t]);
  return null;
}

function Conflict(): ReactNode {
  const store = useBuilderStore();
  const open = useBuilder((state) => state.conflict);
  return (
    <RecordConflictDialog open={open} onReload={() => void store.reload()} onKeepEditing={() => store.keepDraft()} />
  );
}

function Announcer(): ReactNode {
  const announcement = useBuilder((state) => state.announcement);
  return <LiveRegion message={announcement} />;
}

function Loaded({
  children,
  open,
  addRoute,
}: {
  readonly children: ReactNode;
  readonly open: string | null;
  readonly addRoute: string | null;
}): ReactNode {
  const t = useT();
  const liveDesign = useLiveDesign();
  const previewing = useBuilder((state) => state.previewing);
  const selected = useBuilder((state) => state.selected);
  // `undefined` until the author picks a tool: the outline then follows a blank stage (R4).
  const [picked, setPicked] = useState<string | null | undefined>(undefined);
  const stageBlank = useBuilder((state) => state.stageBlank);
  const tool = picked === undefined ? (stageBlank ? 'outline' : null) : picked;
  const phase = useBuilder((state) => state.phase);
  if (phase === 'loading') {
    return <Skeleton />;
  }
  if (phase !== 'ready') {
    return <ErrorMessage>{t(phase === 'missing' ? 'core.builder.missing' : 'core.builder.failed')}</ErrorMessage>;
  }
  return (
    <div
      className="grid gap-3"
      data-layout-editor={liveDesign || undefined}
      data-preview={previewing}
      data-tool={tool}
      data-selection={selected !== null}
    >
      <Toolbar open={open} addRoute={addRoute} />
      {liveDesign && !previewing && (
        <div className="flex gap-2">
          {(['outline', 'insert'] as const).map((name) => (
            <Button
              key={name}
              variant="secondary"
              size="sm"
              aria-expanded={tool === name}
              onClick={() => setPicked(tool === name ? null : name)}
            >
              {t(name === 'outline' ? 'core.flows.outlineToggle' : 'core.builder.palette')}
            </Button>
          ))}
        </div>
      )}
      <div className={liveDesign ? 'layout-workspace' : 'grid grid-cols-[14rem_minmax(0,1fr)_20rem] gap-3'}>
        {children}
      </div>
      <PageDrawer />
      <HistoryPanel />
      <UpgradeDialog />
      <Conflict />
      <UnsavedGuard />
      <Refusals />
      <Announcer />
    </div>
  );
}

export function ViewBuilder({ props, slots }: ViewComponentProps): ReactNode {
  const api = useApi();
  const view = String(props.view ?? '');
  const [store] = useState(() => new BuilderStore(api, view));
  useShortcuts(store);
  useEffect(() => {
    void store.load();
    return () => store.dispose();
  }, [store]);
  return (
    <BuilderContext.Provider value={store}>
      <Loaded
        open={typeof props.openRoute === 'string' ? props.openRoute : null}
        addRoute={typeof props.addRouteRoute === 'string' ? props.addRouteRoute : null}
      >
        {slots.children}
      </Loaded>
    </BuilderContext.Provider>
  );
}
