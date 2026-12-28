// `kn.record-page-start` (kn-dev spec p2/35 R16, p2/34): a collection's "Record page" and "Record
// form" steps, by `slot` (`detail.page`, the default, or `form.page`). It opens the builder (the
// route `editRoute`, with `{name}`) on the view assigned to that slot of the collection for every
// profile in area `app`; a setup row or view never answers (spec p8/38 C3). With none, it opens the collection's own unassigned view of that kind if an earlier start
// made one, else it creates one, unpublished, area `app`: the default record page the workspace's
// core builds of the definition (kn-dev spec ops/ui-ledger R23, `CoreRuntime.defaultRecordView`: the
// one copy every renderer opens), named `tenant.record-page.<collection>`; a form from the detail page (its assigned view, else the
// generated one), named `tenant.record-form.<collection>` (spec p2/34 Q1, "start from the detail
// page"). Opening it again never makes a second view. The builder offers the assignment after publish.
// With an active `detail.page` view template, a new record page asks first (kn-dev spec p8/33 R13):
// Generated page (preselected) or a template.
import { CoreRuntimeContext, createViewRegistry, type ViewComponentProps } from '@kn/blocks/view-runtime';
import {
  type ApiClient,
  type CollectionSchema,
  fetchCollectionDefinition,
  isApiError,
  records,
  type ViewDefinition,
} from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import { Button, ErrorMessage, Skeleton, type Translate, useT } from '@kn/ui';
import { type ContextType, type ReactNode, useCallback, useContext, useEffect, useRef, useState } from 'react';
import { COLLECTIONS, VIEWS } from '../../api.ts';
import { routeOf, text } from '../pages/props.ts';
import {
  type Area,
  assignmentFor,
  assignmentsOf,
  DETAIL_PAGE,
  detailPageOf,
  formFromDetail,
  type PageSlot,
  pageSlotOf,
  recordPageCollection,
  recordPageName,
  viewOf,
} from './recordPage.ts';
import { Omissions, TemplatePicker, templateOptions, useCopy } from './TemplatePicker.tsx';
import { filledDefinition, type Template, templatesOf, type ViewTemplateFill } from './templates.ts';

/** The area of the pages these steps open and create. */
const AREA: Area = 'app';

/** The record blocks' versions, as this build's runtime has them. */
const REGISTRY = createViewRegistry();
const versionOf = (key: string): string | undefined => REGISTRY.get(key)?.version;

/** The default record page of a definition, each field placed for an author to arrange. */
export type GeneratedPage = (schema: CollectionSchema) => ViewDefinition;

/**
 * The default record page as the workspace's core builds it (kn-dev spec ops/ui-ledger R23), with
 * its `fields` body: the page builder's start, the same page a collection with no view opens.
 */
export function corePage(runtime: NonNullable<ContextType<typeof CoreRuntimeContext>>): GeneratedPage {
  return (schema) => runtime.defaultRecordView(schema, 'fields') as unknown as ViewDefinition;
}

/** The starting definition of `slot`'s view of `schema`'s collection in `area`. */
export async function startingDefinition(
  api: ApiClient,
  schema: CollectionSchema,
  slot: PageSlot,
  area: Area,
  generated: GeneratedPage,
): Promise<ViewDefinition> {
  return slot === DETAIL_PAGE
    ? generated(schema)
    : formFromDetail(await detailPageOf(api, schema, area, generated), schema, versionOf);
}

const VIEW_NAME = { 'detail.page': 'core.recordPage.viewName', 'form.page': 'core.recordPage.formViewName' } as const;

/** The view the step opens, else the free name a new one takes and what it is built of. */
export type RecordPageTarget =
  | { readonly view: string }
  | { readonly create: string; readonly collection: string; readonly displayName: string };

/** How many names a collection's own view tries. */
const VIEW_TRIES = 9;

/**
 * The lookup done before anything is offered (spec p2/35 R16): the active assignment for everyone,
 * else the collection's own view. A view one profile already has is not that one: editing it would
 * change that profile's page (spec p8/38 R13).
 */
export async function recordPageTarget(
  api: ApiClient,
  id: string,
  slot: PageSlot = DETAIL_PAGE,
): Promise<RecordPageTarget> {
  const collection = await records(api, COLLECTIONS).get(id);
  const attributes = collection.data.attributes;
  const name = attributes.name;
  const active = (await assignmentsOf(api, name, { area: AREA, slot })).filter((row) => row.active);
  const assigned = viewOf(assignmentFor(active, null));
  if (assigned !== null) {
    return { view: assigned };
  }
  const taken = new Set(active.map(viewOf));
  const base = recordPageName(name, slot);
  // A view of that name that is not this collection's app view of this kind belongs to someone else.
  for (let n = 1; n <= VIEW_TRIES; n += 1) {
    const candidate = n === 1 ? base : recordPageName(name, slot, `-${n}`);
    if (taken.has(candidate)) {
      continue;
    }
    const found = await records(api, VIEWS).list({ filter: { name: { eq: candidate } } });
    const [row] = found.data;
    if (row === undefined) {
      return { create: candidate, collection: name, displayName: text(attributes.displayName) ?? name };
    }
    if (row.attributes.area !== 'setup' && recordPageCollection(row.attributes.definition, slot) === name) {
      return { view: candidate };
    }
  }
  throw new Error(`no free ${slot} view name for ${name}`);
}

/** Creates `target`'s unpublished view holding `definition`, and answers its name. */
export async function createRecordPage(
  api: ApiClient,
  target: Exclude<RecordPageTarget, { readonly view: string }>,
  t: Translate,
  definition: ViewDefinition,
  slot: PageSlot = DETAIL_PAGE,
): Promise<string> {
  await records(api, VIEWS).create({
    attributes: {
      name: target.create,
      displayName: t(VIEW_NAME[slot], { collection: target.displayName }),
      area: AREA,
      published: false,
      definition,
    },
  });
  return target.create;
}

/** The step's next move: open a view, or ask which of `templates` (and Generated) to create. */
interface Choosing {
  readonly target: Exclude<RecordPageTarget, { readonly view: string }>;
  readonly templates: readonly Template[];
  readonly fills: ReadonlyMap<string, ViewTemplateFill>;
  readonly schema: CollectionSchema;
}

type Runtime = NonNullable<ContextType<typeof CoreRuntimeContext>>;

async function prepare(
  api: ApiClient,
  id: string,
  t: Translate,
  runtime: Runtime,
  slot: PageSlot,
): Promise<{ readonly view: string } | Choosing> {
  const target = await recordPageTarget(api, id, slot);
  if ('view' in target) {
    return target;
  }
  const schema = await fetchCollectionDefinition(api, target.collection);
  // A failed template read leaves the generated page, as New view leaves Blank.
  const templates = slot === DETAIL_PAGE ? await templatesOf(api, 'detail.page').catch(() => []) : [];
  if (templates.length === 0) {
    const definition = await startingDefinition(api, schema, slot, AREA, corePage(runtime));
    return { view: await createRecordPage(api, target, t, definition, slot) };
  }
  const fills = new Map(
    templates.map((item) => [item.name, runtime.fillViewTemplate(item.definition, 'detail.page', schema)]),
  );
  return { target, templates, fills, schema };
}

export function RecordPageStart({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const copy = useCopy();
  const api = useApi();
  const navigation = useNavigation();
  // The block is drawn inside a view, so the workspace's core is loaded; the step waits until it is.
  const runtime = useContext(CoreRuntimeContext);
  const id = text(props.collection) ?? '';
  const editRoute = routeOf(props.editRoute);
  const collectionRoute = routeOf(props.collectionRoute);
  const slot = pageSlotOf(props.slot);
  const [failed, setFailed] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [choosing, setChoosing] = useState<Choosing | null>(null);
  const [template, setTemplate] = useState('');
  const [busy, setBusy] = useState(false);
  // The step runs once per collection and attempt: a new translator or navigation never starts a
  // second create.
  const deps = useRef({ navigation, t });
  deps.current = { navigation, t };
  const running = useRef<{ readonly key: string; readonly next: ReturnType<typeof prepare> } | null>(null);
  const failureText = slot === DETAIL_PAGE ? 'core.recordPage.failed' : 'core.recordPage.formFailed';
  const open = useCallback(
    (name: string) => {
      // Replace: Back from the builder returns to the collection, not to this step.
      if (editRoute !== undefined) deps.current.navigation.navigate(editRoute, { name }, { replace: true });
    },
    [editRoute],
  );
  useEffect(() => {
    if (id === '' || editRoute === undefined || runtime === null || attempt < 0) {
      return;
    }
    let live = true;
    setFailed(null);
    setChoosing(null);
    // A remounted effect (React's strict mode) joins the step in flight instead of starting another.
    const key = `${id}:${slot}:${attempt}`;
    if (running.current?.key !== key) {
      running.current = { key, next: prepare(api, id, deps.current.t, runtime, slot) };
    }
    running.current.next.then(
      (next) => {
        if (live) {
          if ('view' in next) open(next.view);
          else setChoosing(next);
        }
      },
      () => {
        if (live) {
          setFailed('');
        }
      },
    );
    return () => {
      live = false;
    };
  }, [api, id, editRoute, slot, attempt, runtime, open]);

  const create = async () => {
    if (choosing === null || runtime === null) return;
    setBusy(true);
    setFailed(null);
    try {
      const fill = choosing.fills.get(template);
      const definition =
        fill === undefined
          ? await startingDefinition(api, choosing.schema, slot, AREA, corePage(runtime))
          : filledDefinition(fill);
      if (definition !== null) {
        open(await createRecordPage(api, choosing.target, t, definition, slot));
      }
    } catch (error) {
      // The server's diagnostic (R14); nothing was created.
      setFailed((isApiError(error) ? error.detail : null) ?? '');
      setBusy(false);
    }
  };

  if (choosing !== null) {
    const fill = choosing.fills.get(template);
    return (
      <div className="grid max-w-md gap-3">
        <TemplatePicker
          name="record-page-template"
          legend={t('core.templateStart.startFrom')}
          value={template}
          onChange={setTemplate}
          options={[
            { value: '', label: t('core.templateStart.generated'), description: t('core.templateStart.generatedHelp') },
            ...templateOptions(choosing.templates, copy, choosing.fills),
          ]}
        />
        <Omissions
          fill={fill}
          collection={collectionRoute === undefined ? undefined : { route: collectionRoute, id }}
        />
        {failed === null ? null : <ErrorMessage>{failed === '' ? t(failureText) : failed}</ErrorMessage>}
        <Button onClick={() => void create()} disabled={busy || fill?.unavailable !== undefined}>
          {t('core.templateStart.createRecordPage')}
        </Button>
      </div>
    );
  }
  if (failed !== null) {
    return (
      <ErrorMessage onRetry={() => setAttempt((n) => n + 1)} retryLabel={t('ui.error.retry')}>
        {failed === '' ? t(failureText) : failed}
      </ErrorMessage>
    );
  }
  return (
    <div className="grid gap-2" aria-busy="true">
      <p className="text-sm text-muted-fg">
        {t(slot === DETAIL_PAGE ? 'core.recordPage.starting' : 'core.recordPage.formStarting')}
      </p>
      <Skeleton className="h-64" />
    </div>
  );
}
