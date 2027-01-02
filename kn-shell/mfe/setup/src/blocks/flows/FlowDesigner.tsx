// `kn.flow-designer` (kn-dev spec p3/13 C3–C15, C20): one flow's draft, edited in place.
//
// - New (`mode: new`, C3): name, display name and trigger; posts the flow inactive with the
//   smallest valid definition and opens it.
// - The draft (C4, C6 g, C11, D9): the flow's editable attributes and canvas positions, with undo
//   and redo, kept in the tab's `sessionStorage` and offered back after a reload.
// - Save (C11): one `PATCH` of the changed attributes with `If-Match`; the server is the only
//   validator, and its errors mark their state and field. `409` asks before replacing the other
//   version.
// - The header: unsaved marker, the Active switch (C12), Test (C15), More (copy, delete).
// - Tabs: Design, Settings, JSON (C13), Runs (C17), History (C14).
// - Keyboard (C20): Ctrl/Cmd+Z, Shift+Z or Y, S, C and V.
import { RecordList, type RecordListProps } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi, useCollectionDefinition } from '@kn/sdk/react';
import { useNavigation, useWorkspace } from '@kn/shell-api';
import { useFullPage } from '@kn/shell-api/setup';
import {
  AlertDialog,
  Badge,
  Button,
  Dialog,
  ErrorMessage,
  Field,
  Input,
  Menu,
  NativeSelect,
  Page,
  PageHeader,
  Skeleton,
  TabList,
  TabsPanel,
  useT,
} from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type FormEvent, type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useBlocker } from 'react-router';
import { FLOW_RUNS, FLOWS } from '../../api.ts';
import { ConfigHistory } from '../config/ConfigHistory.tsx';
import { routeOf, text } from '../pages/props.ts';
import { Design } from './Design.tsx';
import {
  addState,
  type Clip,
  connect,
  copyStates,
  deleteStates,
  everyState,
  type Handle,
  isObject,
  type JsonObject,
  type MachinePath,
  machineAt,
  type Positions,
  pasteStates,
  predecessors,
  renameState,
  setStart,
  statePointer,
} from './document.ts';
import {
  canonical,
  change,
  changedAttributes,
  clearDraft,
  type Draft,
  draftKey,
  EDITABLE,
  type History,
  historyOf,
  readDraft,
  redo,
  sameDraft,
  storeDraft,
  undo,
} from './draft.ts';
import { editorOf } from './editors.ts';
import { JsonField } from './JsonField.tsx';
import { layoutForSave, NODE_HEIGHT, NODE_WIDTH, placeMachine, positionAfter, positionsOf } from './layout.ts';
import {
  detailOf,
  errorsOf,
  type Loaded,
  loadFlow,
  loadFlowSummaries,
  loadTools,
  loadTriggerTypes,
  objectOr,
  type Row,
  statusOf,
} from './model.ts';
import { usableFrom } from './parameters.ts';
import { suggestions as pathSuggestions, recordCollectionOf } from './paths.ts';
import { banners, type Problem, problemStates, problemsOf } from './problems.ts';
import { Settings } from './Settings.tsx';
import { TestDialog } from './TestDialog.tsx';

/** The smallest valid definition a new flow starts with (C3). */
const FIRST_DEFINITION: JsonObject = { startAt: 'Done', states: { Done: { type: 'succeed' } } };

interface Routes {
  readonly list: string | undefined;
  readonly flow: string | undefined;
  readonly run: string | undefined;
  readonly runs: string | undefined;
  readonly scheduledJob: string | undefined;
}

const isEditable = (target: EventTarget | null): boolean =>
  target instanceof HTMLElement &&
  (target.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(target.tagName));

const draftOf = (attributes: JsonObject): Draft => ({
  attributes: Object.fromEntries(
    EDITABLE.filter((name) => attributes[name] !== undefined).map((name) => [name, attributes[name]]),
  ),
  positions: positionsOf(attributes.layout ?? null),
});

/** The session storage of the tab, or undefined where the browser blocks it. */
function tabStorage(): Storage | undefined {
  try {
    return window.sessionStorage;
  } catch {
    return undefined;
  }
}

function NewFlow({ routes }: { readonly routes: Routes }): ReactNode {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  const triggerTypes = useQuery({
    queryKey: ['flow-designer', 'trigger-types'],
    queryFn: ({ signal }) => loadTriggerTypes(api, signal),
  });
  const [name, setName] = useState('');
  const [displayName, setDisplayName] = useState('');
  const [trigger, setTrigger] = useState('');
  const [busy, setBusy] = useState(false);
  const [problems, setProblems] = useState<readonly Problem[]>([]);
  const chosen = trigger === '' ? (triggerTypes.data?.[0]?.key ?? '') : trigger;
  const errorAt = (attribute: string) => problems.find((problem) => problem.attribute === attribute)?.message;
  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setBusy(true);
    setProblems([]);
    try {
      const answer = await api.post<{ readonly data: Row }>(`/api/${FLOWS}`, {
        data: {
          type: FLOWS,
          attributes: {
            name: name.trim(),
            displayName: displayName.trim(),
            active: false,
            trigger: { type: chosen, config: {} },
            definition: FIRST_DEFINITION,
          },
        },
      });
      if (routes.flow !== undefined) navigation.navigate(routes.flow, { id: answer.data.data.id }, { replace: true });
    } catch (error) {
      setProblems(problemsOf(errorsOf(error), null));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Page>
      <PageHeader title={t('core.flows.newTitle')} />
      <form
        className="grid max-w-xl gap-3"
        data-testid="flow-new"
        onSubmit={(event) => void submit(event)}
        autoComplete="off"
      >
        <Field
          id="flow-new-name"
          label={t('core.flows.name')}
          description={t('core.flows.nameHint')}
          error={errorAt('name')}
          required
        >
          {(aria) => <Input {...aria} value={name} onChange={(event) => setName(event.target.value)} />}
        </Field>
        <Field id="flow-new-display-name" label={t('core.flows.displayName')} error={errorAt('displayName')} required>
          {(aria) => <Input {...aria} value={displayName} onChange={(event) => setDisplayName(event.target.value)} />}
        </Field>
        <Field id="flow-new-trigger" label={t('core.flows.triggerType')} error={errorAt('trigger')} required>
          {(aria) => (
            <NativeSelect {...aria} value={chosen} onChange={(event) => setTrigger(event.target.value)}>
              {(triggerTypes.data ?? []).map((type) => (
                <option key={type.key} value={type.key}>
                  {type.displayName}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
        {banners(problems).map((problem) => (
          <ErrorMessage key={`${problem.code}-${problem.message}`} title={problem.message} />
        ))}
        <div className="flex gap-2">
          <Button
            type="submit"
            disabled={busy || name.trim() === '' || displayName.trim() === '' || chosen === ''}
            testId="flow-new-create"
          >
            {t('core.flows.create')}
          </Button>
          {routes.list === undefined ? null : (
            <Button
              type="button"
              variant="secondary"
              onClick={() => routes.list !== undefined && navigation.navigate(routes.list)}
            >
              {t('core.flows.cancel')}
            </Button>
          )}
        </div>
      </form>
    </Page>
  );
}

function LeaveGuard({ dirty }: { readonly dirty: boolean }): ReactNode {
  const t = useT();
  const blocker = useBlocker(dirty);
  useEffect(() => {
    if (!dirty) return;
    const onUnload = (event: BeforeUnloadEvent) => event.preventDefault();
    window.addEventListener('beforeunload', onUnload);
    return () => window.removeEventListener('beforeunload', onUnload);
  }, [dirty]);
  return (
    <AlertDialog
      open={blocker.state === 'blocked'}
      onOpenChange={(open) => {
        if (!open) blocker.reset?.();
      }}
      title={t('core.flows.leaveTitle')}
      description={t('core.flows.leaveBody')}
      confirmLabel={t('core.flows.leave')}
      cancelLabel={t('core.flows.stay')}
      onConfirm={() => blocker.proceed?.()}
    />
  );
}

interface Selection {
  readonly path: MachinePath;
  readonly name: string | null;
}

function Editor({
  flowId,
  routes,
  initial,
  user,
}: {
  readonly flowId: string;
  readonly routes: Routes;
  readonly initial: Loaded;
  readonly user: string;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  const { slug } = useWorkspace();
  const storage = tabStorage();
  const key = draftKey(slug, flowId, user);
  const [saved, setSaved] = useState<Loaded>(initial);
  const [history, setHistory] = useState<History>(() => historyOf(draftOf(initial.attributes)));
  const [offer, setOffer] = useState<Draft | null>(() => {
    const stored = readDraft(storage, key);
    return stored !== null && !sameDraft(stored.draft, draftOf(initial.attributes)) ? stored.draft : null;
  });
  const [selection, setSelection] = useState<Selection>({ path: [], name: null });
  const [tab, setTab] = useState('design');
  const [problems, setProblems] = useState<readonly Problem[]>([]);
  const [busy, setBusy] = useState(false);
  const [conflict, setConflict] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState<readonly string[] | null>(null);
  const [deletingFlow, setDeletingFlow] = useState(false);
  const [copying, setCopying] = useState(false);
  const [copyName, setCopyName] = useState('');
  const [refusal, setRefusal] = useState<string | null>(null);
  const [testing, setTesting] = useState(false);
  const clip = useRef<Clip | null>(null);
  const draft = history.present;
  const definition = objectOr(draft.attributes.definition, FIRST_DEFINITION);
  const savedDraft = useMemo(() => draftOf(saved.attributes), [saved]);
  const dirty = !sameDraft(draft, savedDraft);
  const machine = machineAt(definition, selection.path);
  const tools = useQuery({ queryKey: ['flow-designer', 'tools'], queryFn: ({ signal }) => loadTools(api, signal) });
  const triggerTypes = useQuery({
    queryKey: ['flow-designer', 'trigger-types'],
    queryFn: ({ signal }) => loadTriggerTypes(api, signal),
  });
  const flows = useQuery({
    queryKey: ['flow-designer', 'flows'],
    queryFn: ({ signal }) => loadFlowSummaries(api, signal),
  });
  const trigger = objectOr(draft.attributes.trigger);
  const triggerKey = typeof trigger.type === 'string' ? trigger.type : '';
  const triggerType = (triggerTypes.data ?? []).find((type) => type.key === triggerKey);
  // A record trigger's collection, when its config names one: its fields are in the run's state.
  const watched = recordCollectionOf(trigger, triggerType?.runState);
  const watchedSchema = useCollectionDefinition(watched ?? '', { enabled: watched !== null });
  const recordFields = watched === null ? null : (watchedSchema.data?.fields ?? []).map((field) => field.name);
  const usable = useMemo(
    () => (tools.data ?? []).filter((tool) => usableFrom(tool, triggerKey)),
    [tools.data, triggerKey],
  );
  const problemPointers = useMemo(() => problemStates(problems), [problems]);

  // The draft stays in the tab while it differs from the saved version (C11, D9).
  useEffect(() => {
    if (offer !== null) return;
    if (dirty) storeDraft(storage, key, draft, saved.etag);
    else clearDraft(storage, key);
  }, [dirty, draft, key, offer, saved.etag, storage]);

  const edit = useCallback(
    (next: Draft, typing?: string) => setHistory((current) => change(current, next, typing)),
    [],
  );
  const setDefinition = (next: JsonObject, typing?: string, positions: Positions = draft.positions) =>
    edit({ attributes: { ...draft.attributes, definition: next }, positions }, typing);
  const setAttribute = (name: string, value: unknown, typing?: string) => {
    const { [name]: _old, ...rest } = draft.attributes;
    edit({ attributes: value === undefined ? rest : { ...rest, [name]: value }, positions: draft.positions }, typing);
  };
  const reset = (loaded: Loaded) => {
    setSaved(loaded);
    setHistory(historyOf(draftOf(loaded.attributes)));
    setProblems([]);
    setSelection((current) => ({ path: [], name: current.path.length === 0 ? current.name : null }));
    clearDraft(storage, key);
  };

  const save = async (etag: string | null = saved.etag) => {
    if (busy) return;
    const attributes: Record<string, unknown> = { ...changedAttributes(draft.attributes, saved.attributes) };
    const layout = layoutForSave(definition, draft.positions);
    if (canonical(layout) !== canonical(saved.attributes.layout ?? null) && Object.keys(layout.positions).length > 0) {
      attributes.layout = layout;
    }
    if (Object.keys(attributes).length === 0) return;
    setBusy(true);
    setProblems([]);
    try {
      const answer = await api.patch<{ readonly data: Row }>(
        `/api/${FLOWS}/${encodeURIComponent(flowId)}`,
        { data: { type: FLOWS, id: flowId, attributes } },
        etag === null ? {} : { ifMatch: etag },
      );
      const loaded = { id: flowId, attributes: answer.data.data.attributes, etag: answer.etag };
      setSaved(loaded);
      // The draft equals what was saved; undo keeps its steps.
      setHistory((current) => ({ ...current, present: draftOf(loaded.attributes) }));
      setConflict(false);
      clearDraft(storage, key);
    } catch (error) {
      if (statusOf(error) === 409) {
        setConflict(true);
      } else {
        setProblems(problemsOf(errorsOf(error), definition));
      }
    } finally {
      setBusy(false);
    }
  };

  const overwrite = async () => {
    try {
      const current = await loadFlow(api, flowId);
      await save(current.etag);
    } catch (error) {
      setRefusal(detailOf(error));
    }
  };

  const reload = async () => {
    setConflict(false);
    try {
      reset(await loadFlow(api, flowId));
    } catch (error) {
      setRefusal(detailOf(error));
    }
  };

  const toggleActive = async () => {
    setBusy(true);
    setProblems([]);
    try {
      const answer = await api.patch<{ readonly data: Row }>(
        `/api/${FLOWS}/${encodeURIComponent(flowId)}`,
        { data: { type: FLOWS, id: flowId, attributes: { active: saved.attributes.active !== true } } },
        saved.etag === null ? {} : { ifMatch: saved.etag },
      );
      setSaved({ id: flowId, attributes: answer.data.data.attributes, etag: answer.etag });
    } catch (error) {
      if (statusOf(error) === 409) setConflict(true);
      else setProblems(problemsOf(errorsOf(error), definition));
    } finally {
      setBusy(false);
    }
  };

  const add = (type: string, tool?: string, exit?: Handle) => {
    const after = selection.name !== null && machine.states[selection.name] !== undefined ? selection.name : undefined;
    const added = addState(definition, selection.path, type, {
      after,
      tool,
      exit,
      start: editorOf((tools.data ?? []).find((candidate) => candidate.key === tool))?.start,
    });
    const placed = placeMachine(machine, selection.path, draft.positions);
    const position = positionAfter(placed, after);
    // Let automatic layout make room when inserting into an automatically placed path.
    const autoInsert =
      exit && !Object.keys(machine.states).some((name) => draft.positions[statePointer(selection.path, name)]);
    if (!autoInsert) {
      while (
        Object.values(placed).some(
          (at) => Math.abs(position.x - at.x) < NODE_WIDTH && Math.abs(position.y - at.y) < NODE_HEIGHT,
        )
      )
        position.x += NODE_WIDTH + 40;
    }
    setDefinition(added.definition, undefined, {
      ...draft.positions,
      ...(!autoInsert && { [statePointer(selection.path, added.name)]: position }),
    });
    setSelection({ path: selection.path, name: added.name });
  };

  const askDelete = (name: string) => {
    if (machine.startAt === name) return;
    setConfirmDelete([name]);
  };

  const remove = (names: readonly string[]) => {
    const next = deleteStates({ definition, positions: draft.positions }, selection.path, names);
    edit({ attributes: { ...draft.attributes, definition: next.definition }, positions: next.positions });
    setSelection({ path: selection.path, name: null });
    setConfirmDelete(null);
  };

  const rename = (from: string, to: string) => {
    const next = renameState({ definition, positions: draft.positions }, selection.path, from, to);
    edit({ attributes: { ...draft.attributes, definition: next.definition }, positions: next.positions });
    setSelection({ path: selection.path, name: to });
  };

  const focusProblem = (problem: Problem) => {
    if (problem.state !== null) {
      setTab('design');
      setSelection({ path: problem.state.path, name: problem.state.name });
      const member = problem.member.split('/').filter((part) => part !== '')[0] ?? '';
      const suffix = member.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`);
      window.setTimeout(() => {
        const field = document.querySelector<HTMLElement>(`[data-testid="flow-inspector"] [id$="-${suffix}"]`);
        field?.focus();
      }, 0);
    } else if (problem.attribute !== null && problem.attribute !== 'definition') {
      setTab('settings');
    }
  };

  const onKeyDown = (event: globalThis.KeyboardEvent) => {
    if (!(event.metaKey || event.ctrlKey) || event.altKey) return;
    if (event.target instanceof Element && event.target.closest('[role="dialog"],[role="alertdialog"]') !== null)
      return;
    const key = event.key.toLowerCase();
    if (key === 's') {
      event.preventDefault();
      void save();
    } else if (key === 'z') {
      event.preventDefault();
      setHistory((current) => (event.shiftKey ? redo(current) : undo(current)));
    } else if (key === 'y') {
      event.preventDefault();
      setHistory(redo);
    } else if (key === 'c' && !isEditable(event.target) && selection.name !== null && tab === 'design') {
      clip.current = copyStates(machine, [selection.name]);
    } else if (key === 'v' && !isEditable(event.target) && clip.current !== null && tab === 'design') {
      event.preventDefault();
      const pasted = pasteStates(definition, selection.path, clip.current);
      const placed = placeMachine(machine, selection.path, draft.positions);
      let positions: Positions = draft.positions;
      let below = positionAfter(placed, selection.name ?? undefined);
      for (const name of pasted.names) {
        positions = { ...positions, [statePointer(selection.path, name)]: below };
        below = { x: below.x + 40, y: below.y + 40 };
      }
      setDefinition(pasted.definition, undefined, positions);
      setSelection({ path: selection.path, name: pasted.names[0] ?? null });
    }
  };

  // The shortcuts listen on the window: focus may be on the page after a dialog closes (C20).
  const shortcuts = useRef(onKeyDown);
  shortcuts.current = onKeyDown;
  useEffect(() => {
    const listener = (event: globalThis.KeyboardEvent) => shortcuts.current(event);
    window.addEventListener('keydown', listener);
    return () => window.removeEventListener('keydown', listener);
  }, []);

  const copy = async () => {
    setBusy(true);
    setRefusal(null);
    try {
      const { name: _name, active: _active, ...rest } = saved.attributes;
      const attributes = Object.fromEntries(
        Object.entries(rest).filter(([key]) => [...EDITABLE, 'layout'].includes(key as (typeof EDITABLE)[number])),
      );
      const answer = await api.post<{ readonly data: Row }>(`/api/${FLOWS}`, {
        data: { type: FLOWS, attributes: { ...attributes, name: copyName.trim(), active: false } },
      });
      setCopying(false);
      if (routes.flow !== undefined) navigation.navigate(routes.flow, { id: answer.data.data.id });
    } catch (error) {
      setRefusal(detailOf(error));
    } finally {
      setBusy(false);
    }
  };

  const deleteFlow = async () => {
    setBusy(true);
    setRefusal(null);
    try {
      await api.delete(
        `/api/${FLOWS}/${encodeURIComponent(flowId)}`,
        saved.etag === null ? {} : { ifMatch: saved.etag },
      );
      clearDraft(storage, key);
      setDeletingFlow(false);
      if (routes.list !== undefined) navigation.navigate(routes.list);
    } catch (error) {
      setDeletingFlow(false);
      setRefusal(detailOf(error));
    } finally {
      setBusy(false);
    }
  };

  const savedName = String(saved.attributes.name ?? '');
  const displayName = typeof draft.attributes.displayName === 'string' ? draft.attributes.displayName : savedName;
  const suggestions =
    selection.name === null
      ? []
      : pathSuggestions({
          definition,
          path: selection.path,
          state: selection.name,
          inputSchema: isObject(draft.attributes.inputSchema) ? draft.attributes.inputSchema : null,
          runState: isObject(triggerType?.runState) ? triggerType.runState : null,
          recordFields,
          tools: tools.data ?? [],
          flows: flows.data ?? [],
        });
  const fixed: RecordListProps['fixedFilters'] = [{ field: 'flow', op: 'eq', value: flowId }];
  const pending = confirmDelete === null ? [] : predecessors(machine, confirmDelete);
  const allBanners = banners(problems);
  return (
    <div className="grid gap-4" data-testid="flow-designer">
      <LeaveGuard dirty={dirty} />
      <PageHeader
        title={displayName}
        actions={
          <div className="flex flex-wrap items-center gap-3">
            {dirty ? (
              <Badge testId="flow-designer-dirty">
                {t(saved.attributes.active === true ? 'core.flows.unsavedActive' : 'core.flows.unsaved')}
              </Badge>
            ) : null}
            <span className="flow-status" data-active={saved.attributes.active === true}>
              {t(saved.attributes.active === true ? 'core.flows.active' : 'core.flows.inactive')}
            </span>
            <Button
              type="button"
              variant="secondary"
              disabled={dirty}
              title={dirty ? t('core.flows.saveToTest') : undefined}
              testId="flow-designer-test"
              onClick={() => setTesting(true)}
            >
              {t('core.flows.test')}
            </Button>
            {dirty ? (
              <Button type="button" variant="secondary" onClick={() => reset(saved)}>
                {t('core.flows.discard')}
              </Button>
            ) : null}
            <Button type="button" disabled={!dirty || busy} testId="flow-designer-save" onClick={() => void save()}>
              {t('core.flows.save')}
            </Button>
            <Menu
              trigger={
                <Button type="button" variant="ghost" aria-label={t('core.flows.more')} testId="flow-designer-more">
                  {t('core.flows.more')}
                </Button>
              }
              items={[
                {
                  key: 'activation',
                  label: t(saved.attributes.active === true ? 'core.flows.deactivate' : 'core.flows.activate'),
                  disabled: dirty || busy,
                  testId: 'flow-designer-active',
                  onSelect: () => void toggleActive(),
                },
                {
                  key: 'copy',
                  label: t('core.flows.copy'),
                  testId: 'flow-designer-copy',
                  onSelect: () => {
                    setCopyName(`${savedName}-copy`.slice(0, 63));
                    setCopying(true);
                  },
                },
                {
                  key: 'delete',
                  label: t('core.flows.deleteFlow'),
                  tone: 'danger',
                  testId: 'flow-designer-delete',
                  onSelect: () => setDeletingFlow(true),
                },
              ]}
            />
          </div>
        }
      />
      {offer === null ? null : (
        <section
          aria-label={t('core.flows.restoreTitle')}
          className="flex flex-wrap items-center gap-3 rounded-md border border-warning p-3 text-sm"
          data-testid="flow-draft-restore"
        >
          <span>{t('core.flows.restoreBody')}</span>
          <Button
            type="button"
            size="sm"
            onClick={() => {
              edit(offer);
              setOffer(null);
            }}
          >
            {t('core.flows.restore')}
          </Button>
          <Button
            type="button"
            size="sm"
            variant="secondary"
            onClick={() => {
              clearDraft(storage, key);
              setOffer(null);
            }}
          >
            {t('core.flows.discardDraft')}
          </Button>
        </section>
      )}
      {refusal === null ? null : <ErrorMessage title={refusal} testId="flow-designer-error" />}
      {allBanners.map((problem) => (
        <ErrorMessage key={`${problem.code}-${problem.message}`} title={problem.message} />
      ))}
      <TabList
        value={tab}
        onValueChange={setTab}
        label={t('core.flows.tabs')}
        tabs={[
          { value: 'design', label: t('core.flows.tab.design'), testId: 'flow-designer-tab-design' },
          { value: 'settings', label: t('core.flows.tab.settings'), testId: 'flow-designer-tab-settings' },
          { value: 'json', label: t('core.flows.tab.json'), testId: 'flow-designer-tab-json' },
          { value: 'runs', label: t('core.flows.tab.runs'), testId: 'flow-designer-tab-runs' },
          { value: 'history', label: t('core.flows.tab.history'), testId: 'flow-designer-tab-history' },
        ]}
      >
        <TabsPanel value="design">
          <Design
            definition={definition}
            positions={draft.positions}
            path={selection.path}
            machine={machine}
            selected={selection.name}
            tools={usable}
            flows={flows.data ?? []}
            suggestions={suggestions}
            problems={problems}
            problemPointers={problemPointers}
            onPath={(path) => setSelection({ path, name: null })}
            onSelect={(name) => setSelection({ path: selection.path, name })}
            onAdd={add}
            onDefinition={setDefinition}
            onMove={(name, position) =>
              edit(
                {
                  attributes: draft.attributes,
                  positions: { ...draft.positions, [statePointer(selection.path, name)]: position },
                },
                `move:${statePointer(selection.path, name)}`,
              )
            }
            onConnect={(from, handle, to) => setDefinition(connect(definition, selection.path, from, handle, to))}
            onRename={rename}
            onSetStart={(name) => setDefinition(setStart(definition, selection.path, name))}
            onDelete={askDelete}
            onProblem={focusProblem}
          />
        </TabsPanel>
        <TabsPanel value="settings">
          <Settings
            attributes={draft.attributes}
            savedName={savedName}
            saved
            triggerTypes={triggerTypes.data ?? []}
            problems={problems}
            flowRunRoute={routes.run}
            scheduledJobRoute={routes.scheduledJob}
            onChange={setAttribute}
          />
        </TabsPanel>
        <TabsPanel value="json">
          <JsonTab
            definition={definition}
            onApply={(next) => {
              const kept = new Set(everyState(next).map(({ path, name }) => statePointer(path, name)));
              const positions = Object.fromEntries(
                Object.entries(draft.positions).filter(([pointer]) => kept.has(pointer)),
              );
              setDefinition(next, undefined, positions);
              setSelection({ path: [], name: null });
            }}
          />
        </TabsPanel>
        <TabsPanel value="runs">
          {routes.run === undefined ? null : (
            <RecordList
              collection={FLOW_RUNS}
              title={t('core.flows.runsTitle')}
              routes={{ list: routes.runs ?? routes.run, detail: routes.run }}
              columns={['status', 'test', 'flowVersion', 'actorSource', 'queuedAt', 'finishedAt', 'stepCount']}
              defaultSort="-queuedAt"
              fixedFilters={fixed}
            />
          )}
        </TabsPanel>
        <TabsPanel value="history">
          {dirty ? <p className="text-warning text-sm">{t('core.flows.revertReplaces')}</p> : null}
          <ConfigHistory configType={FLOWS} id={flowId} readOnly={false} onReverted={() => void reload()} />
        </TabsPanel>
      </TabList>
      <AlertDialog
        open={confirmDelete !== null}
        onOpenChange={(open) => {
          if (!open) setConfirmDelete(null);
        }}
        title={t('core.flows.deleteStatesTitle', { names: (confirmDelete ?? []).join(', ') })}
        description={
          pending.length === 0
            ? t('core.flows.deleteStatesBody')
            : t('core.flows.deleteStatesFrom', { names: pending.join(', ') })
        }
        confirmLabel={t('core.flows.deleteStates')}
        testId="flow-confirm"
        onConfirm={() => confirmDelete !== null && remove(confirmDelete)}
      />
      <Dialog
        open={conflict}
        onOpenChange={setConflict}
        title={t('core.flows.conflictTitle')}
        description={t('core.flows.conflictBody')}
        testId="flow-conflict"
        footer={
          <>
            <Button type="button" variant="secondary" testId="flow-conflict-load" onClick={() => void reload()}>
              {t('core.flows.conflictLoad')}
            </Button>
            <Button
              type="button"
              variant="danger"
              disabled={busy}
              testId="flow-conflict-overwrite"
              onClick={() => void overwrite()}
            >
              {t('core.flows.conflictOverwrite')}
            </Button>
          </>
        }
      >
        <JsonField
          id="flow-conflict-draft"
          label={t('core.flows.conflictDraft')}
          value={definition}
          readOnly
          rows={8}
          onChange={() => undefined}
        />
      </Dialog>
      <AlertDialog
        open={deletingFlow}
        onOpenChange={setDeletingFlow}
        title={t('core.flows.deleteFlowTitle', { name: displayName })}
        description={t('core.flows.deleteFlowBody', { name: displayName })}
        confirmLabel={t('core.flows.deleteFlow')}
        busy={busy}
        onConfirm={() => void deleteFlow()}
      />
      <Dialog
        open={copying}
        onOpenChange={setCopying}
        title={t('core.flows.copyTitle')}
        description={t('core.flows.copyBody')}
        footer={
          <Button type="button" disabled={busy || copyName.trim() === ''} onClick={() => void copy()}>
            {t('core.flows.copy')}
          </Button>
        }
      >
        <Field id="flow-copy-name" label={t('core.flows.name')} description={t('core.flows.nameHint')}>
          {(aria) => <Input {...aria} value={copyName} onChange={(event) => setCopyName(event.target.value)} />}
        </Field>
      </Dialog>
      <TestDialog
        open={testing}
        onOpenChange={setTesting}
        flowId={flowId}
        inputSchema={saved.attributes.inputSchema}
        onStarted={(runId) => routes.run !== undefined && navigation.navigate(routes.run, { id: runId })}
      />
    </div>
  );
}

function JsonTab({
  definition,
  onApply,
}: {
  readonly definition: JsonObject;
  readonly onApply: (definition: JsonObject) => void;
}): ReactNode {
  const t = useT();
  const [value, setValue] = useState<unknown>(definition);
  useEffect(() => setValue(definition), [definition]);
  const applicable = isObject(value) && canonical(value) !== canonical(definition);
  return (
    <div className="grid gap-2">
      <JsonField
        id="flow-json-text"
        label={t('core.flows.definitionJson')}
        value={value}
        rows={24}
        testId="flow-json"
        onChange={setValue}
      />
      <div>
        <Button
          type="button"
          disabled={!applicable}
          testId="flow-json-apply"
          onClick={() => isObject(value) && onApply(value)}
        >
          {t('core.flows.applyJson')}
        </Button>
      </div>
    </div>
  );
}

export function FlowDesigner({ props }: ViewComponentProps): ReactNode {
  useFullPage();
  const t = useT();
  const api = useApi();
  const flowId = text(props.flow);
  const routes: Routes = {
    list: routeOf(props.listRoute),
    flow: routeOf(props.flowRoute),
    run: routeOf(props.runRoute),
    runs: routeOf(props.runsRoute),
    scheduledJob: routeOf(props.scheduledJobRoute),
  };
  const loaded = useQuery({
    queryKey: ['flow-designer', 'flow', flowId],
    enabled: props.mode !== 'new' && flowId !== null,
    queryFn: ({ signal }) => loadFlow(api, flowId as string, signal),
    gcTime: 0,
    refetchOnWindowFocus: false,
  });
  const me = useQuery({
    queryKey: ['flow-designer', 'me'],
    enabled: props.mode !== 'new',
    queryFn: async ({ signal }) =>
      (await api.get<{ readonly data: { readonly id: string } }>('/api/me', { signal })).data.data.id,
    staleTime: Number.POSITIVE_INFINITY,
  });
  if (props.mode === 'new' || flowId === null) return <NewFlow routes={routes} />;
  if (loaded.isPending || me.isPending) return <Skeleton />;
  if (loaded.isError || loaded.data === undefined) {
    return <ErrorMessage title={t('core.flows.loadError')} onRetry={() => void loaded.refetch()} />;
  }
  return <Editor key={flowId} flowId={flowId} routes={routes} initial={loaded.data} user={me.data ?? 'unknown'} />;
}
