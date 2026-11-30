// `kn.document-template-editor` (kn-dev spec p6/12 C32, C33): one `document-templates` item,
// edited in place.
//
// - Design: the page setup, the header, body and footer on a page-sized canvas, the palette, the
//   selected block's form, and the live preview against a sample record.
// - Settings: the label, description, active flag, permission, theme, locale and time zone.
// - History: the config type's versions and revert.
// - Save: one `PATCH` of the changed members with `If-Match`. The server is the only validator
//   (C6): a `400` shows at its blocks, a `409` offers reload or overwrite.
//
// The draft is the stored tree (model.ts): a member the editor has no control for is saved as it
// was loaded.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import {
  Badge,
  Button,
  ErrorMessage,
  Input,
  NativeSelect,
  Page,
  PageHeader,
  Skeleton,
  TabList,
  TabsPanel,
  Textarea,
  useT,
} from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useCallback, useMemo, useState } from 'react';
import { DOCUMENT_TEMPLATES } from '../../api.ts';
import { ConfigHistory } from '../config/ConfigHistory.tsx';
import { detailOf, statusOf } from '../flows/model.ts';
import { routeOf, text } from '../pages/props.ts';
import { Canvas, Palette } from './Canvas.tsx';
import { EditorContext, type EditorContextValue, ProblemsAt } from './editors.tsx';
import { useCollectionPaths } from './fields.tsx';
import { BlockInspector, PageSetup } from './Inspector.tsx';
import { CheckField, Labeled } from './labels.tsx';
import {
  type BlockType,
  changedMembers,
  getAt,
  insertAt,
  isObject,
  type Json,
  type JsonObject,
  moveAt,
  newBlock,
  type Path,
  pointerOf,
  removeAt,
  setAt,
  within,
} from './model.ts';
import { Preview, type Problem, problemsOfError } from './Preview.tsx';

interface Loaded {
  readonly id: string;
  readonly attributes: JsonObject;
  readonly etag: string | null;
}

async function loadTemplate(api: ReturnType<typeof useApi>, id: string, signal?: AbortSignal): Promise<Loaded> {
  const answer = await api.get<{ readonly data: { readonly id: string; readonly attributes: JsonObject } }>(
    `/api/${DOCUMENT_TEMPLATES}/${encodeURIComponent(id)}`,
    signal === undefined ? {} : { signal },
  );
  return { id: answer.data.data.id, attributes: answer.data.data.attributes, etag: answer.etag };
}

const SOURCES = ['tenant', 'generator', 'field', 'fixed'] as const;

function PlaceSource({
  member,
  item,
  update,
  fields,
}: {
  readonly member: 'locale' | 'timeZone';
  readonly item: JsonObject;
  readonly update: (path: Path, value: Json | undefined) => void;
  readonly fields: readonly { readonly path: string; readonly label: string }[];
}): ReactNode {
  const t = useT();
  const value = isObject(item[member]) ? (item[member] as JsonObject) : {};
  const source = typeof value.source === 'string' ? value.source : '';
  return (
    <div className="flex flex-wrap gap-2">
      <Labeled label={t(`setup.documents.${member}`)}>
        <NativeSelect
          value={source}
          onChange={(event) => {
            const next = event.target.value;
            update(
              [member],
              next === ''
                ? undefined
                : next === 'field'
                  ? { source: next, field: '' }
                  : next === 'fixed'
                    ? { source: next, value: '' }
                    : { source: next },
            );
          }}
        >
          <option value="">{t('setup.documents.formatDefault')}</option>
          {SOURCES.map((option) => (
            <option key={option} value={option}>
              {t(`setup.documents.source.${option}`)}
            </option>
          ))}
        </NativeSelect>
      </Labeled>
      {source === 'field' ? (
        <Labeled label={t('setup.documents.field')}>
          <NativeSelect
            value={String(value.field ?? '')}
            onChange={(event) => update([member, 'field'], event.target.value)}
          >
            <option value="">{t('setup.documents.choose')}</option>
            {fields.map((option) => (
              <option key={option.path} value={option.path}>
                {option.label}
              </option>
            ))}
          </NativeSelect>
        </Labeled>
      ) : null}
      {source === 'fixed' ? (
        <Labeled label={t('setup.documents.value')}>
          <Input
            value={String(value.value ?? '')}
            onChange={(event) => update([member, 'value'], event.target.value)}
          />
        </Labeled>
      ) : null}
    </div>
  );
}

function Settings({
  item,
  update,
  fields,
}: {
  readonly item: JsonObject;
  readonly update: (path: Path, value: Json | undefined) => void;
  readonly fields: readonly { readonly path: string; readonly label: string }[];
}): ReactNode {
  const t = useT();
  const optional = (member: string, value: string) => update([member], value === '' ? null : value);
  return (
    <div className="flex max-w-xl flex-col gap-3" data-testid="document-editor-settings">
      <Labeled label={t('setup.documents.label')}>
        <Input
          value={String(item.label ?? '')}
          maxLength={100}
          onChange={(event) => update(['label'], event.target.value)}
        />
      </Labeled>
      <Labeled label={t('setup.documents.description')}>
        <Textarea
          value={typeof item.description === 'string' ? item.description : ''}
          maxLength={500}
          onChange={(event) => optional('description', event.target.value)}
        />
      </Labeled>
      <CheckField
        label={t('setup.documents.active')}
        checked={item.active === true}
        onCheckedChange={(checked) => update(['active'], checked === true)}
      />
      <Labeled label={t('setup.documents.permission')}>
        <Input
          value={typeof item.permission === 'string' ? item.permission : ''}
          onChange={(event) => optional('permission', event.target.value.toUpperCase())}
        />
      </Labeled>
      <Labeled label={t('setup.documents.theme')}>
        <Input
          value={typeof item.theme === 'string' ? item.theme : ''}
          onChange={(event) => optional('theme', event.target.value)}
        />
      </Labeled>
      <PlaceSource member="locale" item={item} update={update} fields={fields} />
      <PlaceSource member="timeZone" item={item} update={update} fields={fields} />
      {['label', 'description', 'active', 'permission', 'theme', 'locale', 'timeZone'].map((member) => (
        <ProblemsAt key={member} path={[member]} />
      ))}
    </div>
  );
}

function Editor({
  initial,
  listRoute,
}: {
  readonly initial: Loaded;
  readonly listRoute: string | undefined;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  const [saved, setSaved] = useState<Loaded>(initial);
  const [draft, setDraft] = useState<JsonObject>(initial.attributes);
  const [selected, setSelected] = useState<Path | null>(null);
  const [target, setTarget] = useState<Path>(['body']);
  const [tab, setTab] = useState('design');
  const [saveProblems, setSaveProblems] = useState<readonly Problem[]>([]);
  const [previewProblems, setPreviewProblems] = useState<readonly Problem[]>([]);
  const [values, setValues] = useState<ReadonlyMap<string, string>>(new Map());
  const [conflict, setConflict] = useState(false);
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const collection = typeof draft.collection === 'string' ? draft.collection : '';
  const paths = useCollectionPaths(collection);
  const changed = useMemo(() => changedMembers(draft, saved.attributes), [draft, saved]);
  const dirty = Object.keys(changed).length > 0;

  const update = useCallback(
    (path: Path, value: Json | undefined) => setDraft((current) => setAt(current, path, value) as JsonObject),
    [],
  );
  const problems = useMemo(() => [...saveProblems, ...previewProblems], [saveProblems, previewProblems]);
  const context: EditorContextValue = useMemo(() => ({ update, problems, values }), [update, problems, values]);

  const add = (type: BlockType) => {
    const list = getAt(draft, target);
    const length = Array.isArray(list) ? list.length : 0;
    // After the selected block when it is in the targeted list, else at the list's end.
    const parent = selected === null ? null : selected.slice(0, -1);
    const index =
      selected !== null && parent !== null && pointerOf(parent) === pointerOf(target)
        ? Number(selected[selected.length - 1]) + 1
        : length;
    setDraft((current) => insertAt(current, target, newBlock(type), index) as JsonObject);
    setSelected([...target, index]);
  };
  const remove = (path: Path) => {
    setDraft((current) => removeAt(current, path) as JsonObject);
    if (selected !== null && within(pointerOf(selected), path)) setSelected(null);
    if (within(pointerOf(target), path)) setTarget(['body']);
  };
  const move = (path: Path, delta: number) => {
    setDraft((current) => moveAt(current, path, delta) as JsonObject);
    if (selected !== null && pointerOf(selected) === pointerOf(path)) {
      setSelected([...path.slice(0, -1), Number(path[path.length - 1]) + delta]);
    }
  };
  const select = (path: Path | null) => {
    setSelected(path);
    if (path !== null) {
      const block = getAt(draft, path);
      // A block that holds blocks targets its first list, so the palette adds inside it.
      if (isObject(block) && block.type === 'columns') setTarget([...path, 'columns', 0, 'blocks']);
      else if (isObject(block) && block.type === 'if') setTarget([...path, 'then']);
    }
  };

  const save = async (etag: string | null = saved.etag) => {
    if (busy || !dirty) return;
    setBusy(true);
    setSaveProblems([]);
    setRefusal(null);
    try {
      const answer = await api.patch<{ readonly data: { readonly id: string; readonly attributes: JsonObject } }>(
        `/api/${DOCUMENT_TEMPLATES}/${encodeURIComponent(saved.id)}`,
        { data: { type: DOCUMENT_TEMPLATES, id: saved.id, attributes: changedMembers(draft, saved.attributes) } },
        etag === null ? {} : { ifMatch: etag },
      );
      const next = { id: saved.id, attributes: answer.data.data.attributes, etag: answer.etag };
      setSaved(next);
      setDraft(next.attributes);
      setConflict(false);
    } catch (error) {
      if (statusOf(error) === 409) setConflict(true);
      else {
        const found = problemsOfError(error);
        setSaveProblems(found);
        if (found.length === 0) setRefusal(detailOf(error));
      }
    } finally {
      setBusy(false);
    }
  };
  const reload = async () => {
    setConflict(false);
    try {
      const next = await loadTemplate(api, saved.id);
      setSaved(next);
      setDraft(next.attributes);
      setSelected(null);
      setSaveProblems([]);
    } catch (error) {
      setRefusal(detailOf(error));
    }
  };
  const overwrite = async () => {
    try {
      const current = await loadTemplate(api, saved.id);
      setSaved((before) => ({ ...before, etag: current.etag }));
      await save(current.etag);
    } catch (error) {
      setRefusal(detailOf(error));
    }
  };

  const block = selected === null ? undefined : getAt(draft, selected);
  const label = typeof draft.label === 'string' && draft.label !== '' ? draft.label : String(draft.key ?? '');
  return (
    <EditorContext.Provider value={context}>
      <Page testId="document-editor">
        <PageHeader
          title={label}
          description={collection}
          actions={
            <div className="flex items-center gap-2">
              {dirty ? <Badge testId="document-editor-dirty">{t('setup.documents.unsaved')}</Badge> : null}
              {listRoute === undefined ? null : (
                <Button variant="ghost" onClick={() => navigation.navigate(listRoute)}>
                  {t('setup.documents.back')}
                </Button>
              )}
              <Button onClick={() => void save()} disabled={!dirty || busy} testId="document-editor-save">
                {t('setup.documents.save')}
              </Button>
            </div>
          }
        />
        {conflict ? (
          <div
            role="alert"
            className="flex flex-wrap items-center gap-2 rounded border border-warning p-2 text-sm"
            data-testid="document-editor-conflict"
          >
            {t('setup.documents.conflict')}
            <Button variant="secondary" size="sm" onClick={() => void reload()} testId="document-editor-reload">
              {t('setup.documents.reload')}
            </Button>
            <Button variant="secondary" size="sm" onClick={() => void overwrite()} testId="document-editor-overwrite">
              {t('setup.documents.overwrite')}
            </Button>
          </div>
        ) : null}
        {refusal === null ? null : <ErrorMessage detail={refusal} />}
        {problems.length === 0 ? null : (
          <p role="status" className="text-danger text-sm" data-testid="document-editor-problem-count">
            {t('setup.documents.problemCount', { count: problems.length })}
          </p>
        )}
        <ProblemsAt path={[]} exact />
        <TabList
          value={tab}
          onValueChange={setTab}
          label={t('setup.documents.tabs')}
          tabs={[
            { value: 'design', label: t('setup.documents.design') },
            { value: 'settings', label: t('setup.documents.settings') },
            { value: 'history', label: t('setup.documents.history') },
          ]}
        >
          <TabsPanel value="design">
            <div className="grid grid-cols-1 gap-4 lg:grid-cols-[10rem_minmax(0,1fr)_22rem]">
              <Palette onAdd={add} />
              <div className="flex flex-col gap-4">
                <Canvas
                  item={draft}
                  selected={selected}
                  target={target}
                  onSelect={select}
                  onTarget={(list) => {
                    setTarget(list);
                    setSelected(null);
                  }}
                  onMove={move}
                  onRemove={remove}
                />
                <Preview
                  definition={draft}
                  collection={collection}
                  onProblems={setPreviewProblems}
                  onValues={setValues}
                />
              </div>
              <div className="flex flex-col gap-4">
                {selected !== null && isObject(block) ? (
                  <>
                    <Button variant="ghost" size="sm" onClick={() => setSelected(null)}>
                      {t('setup.documents.pageSetup')}
                    </Button>
                    <BlockInspector
                      block={block}
                      path={selected}
                      fields={paths.values}
                      many={paths.many}
                      childOf={paths.childOf}
                    />
                  </>
                ) : (
                  <PageSetup item={draft} fields={paths.values} />
                )}
              </div>
            </div>
          </TabsPanel>
          <TabsPanel value="settings">
            <Settings item={draft} update={update} fields={paths.values} />
          </TabsPanel>
          <TabsPanel value="history">
            <ConfigHistory
              configType={DOCUMENT_TEMPLATES}
              id={saved.id}
              readOnly={false}
              onReverted={() => void reload()}
            />
          </TabsPanel>
        </TabList>
      </Page>
    </EditorContext.Provider>
  );
}

export function DocumentTemplateEditor({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const id = text(props.template);
  const loaded = useQuery({
    queryKey: ['document-editor', 'template', id],
    enabled: id !== null,
    queryFn: ({ signal }) => loadTemplate(api, id as string, signal),
    gcTime: 0,
    refetchOnWindowFocus: false,
  });
  if (id === null) return <ErrorMessage title={t('setup.documents.loadError')} />;
  if (loaded.isPending) return <Skeleton />;
  if (loaded.isError || loaded.data === undefined) {
    return <ErrorMessage title={t('setup.documents.loadError')} onRetry={() => void loaded.refetch()} />;
  }
  return <Editor key={id} initial={loaded.data} listRoute={routeOf(props.listRoute)} />;
}
