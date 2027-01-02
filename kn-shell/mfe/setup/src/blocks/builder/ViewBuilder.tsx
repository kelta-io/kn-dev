// `kn.view-builder` (spec p2/35): the root block. It owns the store and the toolbar, keeps the
// unsaved guard, and lays out the blocks in its slot, which the seeded view places and an admin may
// rearrange. The view being edited is an ordinary `ui-views` row, this block's own view included
// (R24): no view is special here.
import { useBlocks } from '@kn/blocks';
import { EditSessionParts, UndoRedo, useEditSession } from '@kn/blocks/design';
import { CoreRuntimeContext, type ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import { useFullPage } from '@kn/shell-api/setup';
import { Button, Dialog, ErrorMessage, LiveRegion, Skeleton, toast, useT } from '@kn/ui';
import { type ReactNode, useContext, useEffect, useState } from 'react';
import { VIEWS } from '../../api.ts';
import { ConfigHistory } from '../config/ConfigHistory.tsx';
import { AssignOffer, UsageButton } from './AssignOffer.tsx';
import { BuilderContext, useBuilder, useBuilderStore } from './context.tsx';
import { PageDrawer } from './PageDrawer.tsx';
import { corePage, startingDefinition } from './RecordPageStart.tsx';
import { FORM_PAGE } from './recordPage.ts';
import { BuilderStore } from './store.ts';
import { UpgradeDialog } from './Upgrade.tsx';

/** Undo and redo, the kept draft, the leave question and another version (spec p8/45), and the title's `*` (R13). */
function Session(): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const dirty = useBuilder((state) => state.dirty);
  const wordsSaved = useBuilder((state) => state.wordsSaved);
  useEffect(() => {
    if (!dirty) {
      return;
    }
    const base = document.title;
    document.title = `* ${base}`;
    return () => {
      document.title = base;
    };
  }, [dirty]);
  const { session } = store;
  return session === null ? null : (
    <EditSessionParts
      session={session}
      onSave={() => void store.save()}
      note={wordsSaved ? t('core.builder.wordsSaved') : undefined}
      onSavedMine={(outcome) => void store.ended(outcome)}
    />
  );
}

/** The view's versions (R17), as every config item shows them. */
function HistoryPanel(): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const open = useBuilder((state) => state.panel === 'history');
  const dirty = useBuilder((state) => state.dirty);
  const id = useBuilder((state) => state.row?.id);
  return (
    <Dialog
      open={open && id !== undefined}
      onOpenChange={(next) => store.setPanel(next ? 'history' : null)}
      title={t('core.builder.history')}
      className="max-w-4xl"
    >
      {dirty ? <p className="text-sm text-warning">{t('core.flows.revertReplaces')}</p> : null}
      {id === undefined ? null : (
        <ConfigHistory
          configType={VIEWS}
          id={id}
          readOnly={false}
          onReverted={() => {
            store.setPanel(null);
            void store.session?.reload();
          }}
        />
      )}
    </Dialog>
  );
}

function Toolbar({ open, addRoute }: { readonly open: string | null; readonly addRoute: string | null }): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const navigation = useNavigation();
  const row = useBuilder((state) => state.row);
  const dirty = useBuilder((state) => state.dirty);
  const saving = useBuilder((state) => state.saving);
  const publishable = useBuilder((state) => store.publishable(state));
  const justPublished = useBuilder((state) => state.published);
  const previewing = useBuilder((state) => state.previewing);
  const live = row?.published === true;
  return (
    <div className="flex flex-wrap items-center gap-2">
      <h1 className="flex-1 text-base font-semibold">{row?.displayName}</h1>
      {store.session === null ? null : <Undoing of={store.session} />}
      <UsageButton />
      <StartFromDetail />
      <Button variant="secondary" size="sm" onClick={() => store.setPanel('page')}>
        {t('core.builder.pageSettings')}
      </Button>
      <Button variant="secondary" size="sm" data-testid="builder-history" onClick={() => store.setPanel('history')}>
        {t('core.builder.history')}
      </Button>
      <Button variant="secondary" size="sm" aria-pressed={!previewing} onClick={() => store.setPreviewing(false)}>
        {t('core.flows.tab.design')}
      </Button>
      <Button
        variant="secondary"
        size="sm"
        data-testid="builder-preview"
        aria-pressed={previewing}
        onClick={() => store.setPreviewing(true)}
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

function Undoing({ of }: { readonly of: NonNullable<ReturnType<typeof useBuilderStore>['session']> }): ReactNode {
  useEditSession(of);
  return <UndoRedo of={of} />;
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
  const area = useBuilder((state) => state.row?.area ?? 'app');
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
      (schema) => startingDefinition(api, schema, FORM_PAGE, area, corePage(runtime)),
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
  const previewing = useBuilder((state) => state.previewing);
  const selected = useBuilder((state) => state.selected);
  // The Outline and the Palette open when the author asks: the stage is never blank (R26).
  const [tool, setTool] = useState<string | null>(null);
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
      data-layout-editor
      data-preview={previewing}
      data-tool={tool}
      data-selection={selected !== null}
    >
      <Toolbar open={open} addRoute={addRoute} />
      {!previewing && (
        <div className="flex gap-2">
          {(['outline', 'insert'] as const).map((name) => (
            <Button
              key={name}
              variant="secondary"
              size="sm"
              aria-expanded={tool === name}
              onClick={() => setTool(tool === name ? null : name)}
            >
              {t(name === 'outline' ? 'core.flows.outlineToggle' : 'core.builder.palette')}
            </Button>
          ))}
        </div>
      )}
      <div className="layout-workspace">{children}</div>
      <PageDrawer />
      <HistoryPanel />
      <UpgradeDialog />
      <Session />
      <Refusals />
      <Announcer />
    </div>
  );
}

export function ViewBuilder({ props, slots }: ViewComponentProps): ReactNode {
  const api = useApi();
  const view = String(props.view ?? '');
  const { editing, userId } = useBlocks();
  const [store] = useState(
    () => new BuilderStore(api, view, undefined, { storage: editing?.drafts ?? null, user: userId ?? '' }),
  );
  useFullPage();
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
